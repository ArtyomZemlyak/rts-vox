//! Capture only opaque render geometry. The simulation owns no handles and
//! the ray scene is never used for hits, visibility of enemies or movement.

use bevy::{mesh::VertexAttributeValues, prelude::*, render::render_resource::PrimitiveTopology};
use std::sync::Arc;

// Shared by the water and opaque transport passes. A bounded envelope keeps
// BLAS construction predictable, including during simultaneous disassembly.
pub const MAX_FACES: usize = 1_048_576;
// The proving ground alone can submit more than 512 shoreline stones.
pub const MAX_INSTANCES: usize = 4096;
pub const REACH: f32 = 600.0; // dm, shared with water_objects.wgsl

// One unindexed Float32x3 stream per mesh. Material colour is per instance,
// triangle colours and geometric normals are shared with the BLAS.
pub struct Surface {
    pub(super) vertices: Vec<[f32; 3]>,
    pub(super) faces: Vec<[u32; 2]>,
}

fn tint(v: Vec3) -> u32 {
    // Store sqrt(linear reflectance) to preserve precision on dark objects.
    let bytes = v
        .clamp(Vec3::ZERO, Vec3::ONE)
        .to_array()
        .map(|x| (x.sqrt() * 255.).round() as u8);
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
}

fn normal(v: Vec3) -> u32 {
    let n = v
        .to_array()
        .map(|x| (x.clamp(-1., 1.) * 127.).round() as i8 as u8);
    u32::from_le_bytes([n[0], n[1], n[2], 0])
}

/// Linear material values sampled before mesh upload. The two unused
/// bytes in the original reflection record also serve secondary paths.
#[derive(Clone, Copy, Debug)]
pub struct Coating {
    pub rgb: Vec3,
    pub roughness: f32,
    pub metallic: f32,
    pub emission: f32,
}

impl Coating {
    pub fn diffuse(rgb: Vec3) -> Self {
        Self {
            rgb,
            roughness: 0.64,
            metallic: 0.,
            emission: 0.,
        }
    }

    fn encode(self, n: Vec3, colour: Vec3) -> Option<[u32; 2]> {
        if !self.rgb.is_finite()
            || !self.roughness.is_finite()
            || !self.metallic.is_finite()
            || !self.emission.is_finite()
        {
            return None;
        }
        let rough = (31. * self.roughness.clamp(0., 1.)).round().max(1.) as u32;
        let metal = (7. * self.metallic.clamp(0., 1.)).round() as u32;
        let glow = (255. * (self.emission.clamp(0., 16.) / 16.).sqrt()).round() as u32;
        let rgb = self.rgb * colour;
        rgb.is_finite().then(|| {
            [
                normal(n) | ((rough | (metal << 5)) << 24),
                tint(rgb) | (glow << 24),
            ]
        })
    }
}

impl Surface {
    pub fn len(&self) -> usize {
        self.faces.len()
    }
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    /// Inspect the draw count without walking the vertex data. A busy
    /// shore can otherwise re-expand the same over-budget mesh every frame.
    pub fn face_capacity(mesh: &Mesh) -> Option<usize> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return None;
        }
        let count = if let Some(ix) = mesh.try_indices_option().ok()? {
            ix.len()
        } else {
            mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()?.len()
        };
        (count > 0 && count.is_multiple_of(3) && count <= 3 * MAX_FACES).then_some(count / 3)
    }

    pub fn read(mesh: &Mesh) -> Option<Arc<Self>> {
        Self::read_painted(mesh, |_| Vec3::ONE)
    }

    /// Take a few interior samples of the same low albedo mip as the shell.
    /// No texture resources or per-vertex UV buffers in the ray pipeline.
    pub fn read_painted(mesh: &Mesh, sample: impl Fn(Vec2) -> Vec3) -> Option<Arc<Self>> {
        Self::read_coated(mesh, Coating::diffuse(Vec3::ONE), |uv| {
            Coating::diffuse(sample(uv))
        })
    }

    pub fn read_coated(
        mesh: &Mesh,
        constant: Coating,
        sample: impl Fn(Vec2) -> Coating,
    ) -> Option<Arc<Self>> {
        let n = 3 * Self::face_capacity(mesh)?;
        let VertexAttributeValues::Float32x3(v) =
            mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()?
        else {
            return None;
        };
        let colors = mesh.try_attribute_option(Mesh::ATTRIBUTE_COLOR).ok()?;
        let color = |i: usize| -> Option<Vec3> {
            Some(match colors {
                Some(VertexAttributeValues::Float32x4(v)) => Vec4::from(*v.get(i)?).truncate(),
                Some(VertexAttributeValues::Float32x3(v)) => Vec3::from(*v.get(i)?),
                Some(VertexAttributeValues::Unorm8x4(v)) => {
                    Vec4::from(v.get(i)?.map(f32::from)).truncate() / 255.
                }
                _ => Vec3::ONE,
            })
        };
        let uv = match mesh.try_attribute_option(Mesh::ATTRIBUTE_UV_0).ok()? {
            Some(VertexAttributeValues::Float32x2(u)) => Some(u),
            _ => None,
        };
        let indices = mesh.try_indices_option().ok()?;
        let mut vertices = Vec::with_capacity(n);
        let mut faces = Vec::with_capacity(n / 3);
        let mut triangle = |a, b, c| -> Option<()> {
            let p = Vec3::from(*v.get(a)?);
            let q = Vec3::from(*v.get(b)?);
            let r = Vec3::from(*v.get(c)?);
            if [p, q, r]
                .into_iter()
                .any(|pt| !pt.is_finite() || pt.abs().max_element() > 1e6)
            {
                return None;
            }
            let Some(norm) = (q - p).cross(r - p).try_normalize() else {
                // Compact both streams together. primitive_index must stay aligned.
                return Some(());
            };
            let rgb = (color(a)? + color(b)? + color(c)?) / 3.;
            let mut coat = constant;
            if let Some(uv) = uv {
                let ua = Vec2::from(*uv.get(a)?);
                let ub = Vec2::from(*uv.get(b)?);
                let uc = Vec2::from(*uv.get(c)?);
                let mid = (ua + ub + uc) / 3.;
                if !mid.is_finite() {
                    return None;
                }
                let [r, s, t] = [ua, ub, uc].map(|p| sample(p.lerp(mid, 0.5)));
                let roughness2 = r.roughness * r.roughness
                    + s.roughness * s.roughness
                    + t.roughness * t.roughness;
                coat = Coating {
                    rgb: (r.rgb + s.rgb + t.rgb) / 3.,
                    roughness: (roughness2 / 3.).sqrt(),
                    metallic: (r.metallic + s.metallic + t.metallic) / 3.,
                    emission: (r.emission + s.emission + t.emission) / 3.,
                };
            }
            if !rgb.is_finite() {
                return None;
            }
            vertices.extend([p.to_array(), q.to_array(), r.to_array()]);
            faces.push(coat.encode(norm, rgb)?);
            Some(())
        };
        if let Some(ix) = indices {
            let mut ids = ix.iter();
            while let Some(a) = ids.next() {
                triangle(a, ids.next()?, ids.next()?)?;
            }
        } else {
            for a in (0..n).step_by(3) {
                triangle(a, a + 1, a + 2)?;
            }
        }
        (!faces.is_empty()).then(|| Arc::new(Self { vertices, faces }))
    }
}

#[derive(Clone)]
pub struct Object {
    pub(super) surface: Arc<Surface>,
    pub(super) transform: [f32; 12],
    pub(super) tint: u32,
}

impl Object {
    pub fn new(surface: Arc<Surface>, pose: &GlobalTransform, albedo: Vec3) -> Option<Self> {
        let m = pose.to_matrix();
        if !albedo.is_finite()
            || !m.is_finite()
            || m.determinant().abs() < 1e-8
            || m.to_cols_array().iter().any(|t| t.abs() > 1e6)
        {
            return None;
        }
        // Vulkan instances take three rows including the translation.
        let mut transform = [0.; 12];
        transform.copy_from_slice(&m.transpose().to_cols_array()[..12]);
        Some(Self {
            surface,
            transform,
            tint: tint(albedo),
        })
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.surface, &other.surface)
            && self.transform == other.transform
            && self.tint == other.tint
    }
}

#[derive(Default, Clone)]
pub struct Scene(pub(super) Arc<[Object]>, pub(super) bool);

impl Scene {
    // An empty but complete landscape must still receive traced terrain
    // lighting. Never accidentally interpret a rejected upload as empty.
    pub fn terrain_only(&mut self) {
        self.set(Vec::new());
        self.1 = true;
    }
    pub fn same_snapshot(&self, other: &Self) -> bool {
        self.1 == other.1 && Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn set(&mut self, objects: Vec<Object>) {
        self.1 = false;
        if objects.len() != self.0.len()
            || !objects.iter().zip(self.0.iter()).all(|(a, b)| a.same(b))
        {
            self.0 = objects.into();
        }
    }
}
