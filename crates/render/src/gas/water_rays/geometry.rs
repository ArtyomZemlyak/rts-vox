//! Capture opaque surfaces and alpha-tested geometry. The simulation owns no handles and
//! the ray scene is never used for hits, visibility of enemies or movement.

use bevy::{mesh::VertexAttributeValues, prelude::*, render::render_resource::PrimitiveTopology};
use bevy::{platform::collections::HashMap, render::render_resource::IndexFormat};
use std::sync::Arc;

// Shared by the water and opaque transport passes. A bounded envelope keeps
// BLAS construction predictable, including during simultaneous disassembly.
pub const MAX_FACES: usize = 1_048_576; // per BLAS

// Preserve the former worst case for the total input (three XYZ
// positions, one material row and one coverage row per triangle).
// Also cap total primitives independently of how well they compress.
pub const MAX_SCENE_BYTES: usize = 52 * MAX_FACES;
pub const MAX_SCENE_FACES: usize = 2 * MAX_FACES;
// Full-map views include the survey's 12,000-stone budget, bank rocks,
// crown pages, actors and damage fragments. Count repeated placements
// separately from unique geometry. At most 2 MiB of Vulkan instance
// records and 256 KiB of shader headers, allocated for the live count only.
pub const MAX_INSTANCES: usize = 32_768;
const _: () = assert!(MAX_INSTANCES < 1 << 24); // Vulkan custom index
pub const REACH: f32 = 600.0; // dm, shared with water_objects.wgsl

// Lossless weld of positions only. UV, normal and colour discontinuities
// belong to the per-primitive records. Never reorder surviving triangles.
pub(super) enum Corners {
    Direct,
    Small(Vec<u16>),
    Large(Vec<u32>),
}

impl Corners {
    pub(super) fn data(&self) -> Option<(&[u8], IndexFormat)> {
        match self {
            Self::Direct => None,
            Self::Small(v) => Some((bytemuck::cast_slice(v), IndexFormat::Uint16)),
            Self::Large(v) => Some((bytemuck::cast_slice(v), IndexFormat::Uint32)),
        }
    }

    fn compact(vertices: &mut Vec<[f32; 3]>, indices: Vec<u32>) -> Self {
        let small = vertices.len() <= u16::MAX as usize + 1;
        let size = (indices.len() * if small { 2 } else { 4 }).next_multiple_of(4);
        if vertices.len() * 12 + size >= indices.len() * 12 {
            // Isolated triangles can be cheaper without an index stream.
            if vertices.len() != indices.len() {
                *vertices = indices.iter().map(|&i| vertices[i as usize]).collect();
            }
            return Self::Direct;
        }
        if small {
            Self::Small(indices.into_iter().map(|i| i as u16).collect())
        } else {
            Self::Large(indices)
        }
    }
}

pub struct Surface {
    pub(super) corners: Corners,
    pub(super) vertices: Vec<[f32; 3]>,
    pub(super) faces: Vec<[u32; 2]>,
    // Populated only on cutout meshes. Sequence follows surviving BLAS primitives.
    pub(super) masks: Vec<[u32; 2]>,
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

    /// GPU input size, including the upload padding for odd u16 triples.
    /// The driver allocates additional memory for BVH nodes and scratch.
    pub fn payload_bytes(&self) -> usize {
        self.vertices.len() * 12
            + self
                .corners
                .data()
                .map_or(0, |(s, _)| s.len().next_multiple_of(4))
            + (self.faces.len() + self.masks.len()) * 8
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
        Self::triangles(mesh, constant, sample, None)
    }

    /// Approximate the real alpha test on 64 equal-area cells per triangle.
    /// This is a compact shader mask, not a dependency on vendor OMM support.
    /// Fully transparent faces never enter the BVH.
    pub fn read_cutout(
        mesh: &Mesh,
        threshold: f32,
        sample: impl Fn(Vec2) -> Coating,
        alpha: impl Fn(Vec2) -> f32,
    ) -> Option<Arc<Self>> {
        if !threshold.is_finite() || !(0.0..=1.0).contains(&threshold) {
            return None;
        }
        Self::triangles(
            mesh,
            Coating::diffuse(Vec3::ONE),
            sample,
            Some((threshold, &alpha)),
        )
    }

    fn triangles(
        mesh: &Mesh,
        constant: Coating,
        sample: impl Fn(Vec2) -> Coating,
        cut: Option<(f32, &dyn Fn(Vec2) -> f32)>,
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
        let opacity = |i: usize| -> Option<f32> {
            Some(match colors {
                Some(VertexAttributeValues::Float32x4(v)) => v.get(i)?[3],
                Some(VertexAttributeValues::Unorm8x4(v)) => f32::from(v.get(i)?[3]) / 255.,
                _ => 1.,
            })
        };
        if cut.is_some() && uv.is_none() {
            return None;
        }
        let indices = mesh.try_indices_option().ok()?;
        let mut vertices = Vec::with_capacity(v.len().min(n / 3));
        let mut corners = Vec::with_capacity(n);
        let mut weld = HashMap::<[u32; 3], u32>::with_capacity(v.len().min(n / 3));
        let mut faces = Vec::with_capacity(n / 3);
        let mut masks = Vec::new();
        let mut sampled_cutout = false;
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
            let mut rgb = (color(a)? + color(b)? + color(c)?) / 3.;
            let mut coat = constant;
            if let Some(uv) = uv {
                let ua = Vec2::from(*uv.get(a)?);
                let ub = Vec2::from(*uv.get(b)?);
                let uc = Vec2::from(*uv.get(c)?);
                let mid = (ua + ub + uc) / 3.;
                if !mid.is_finite() {
                    return None;
                }
                if let Some((threshold, alpha)) = cut {
                    let va = Vec3::new(opacity(a)?, opacity(b)?, opacity(c)?);
                    if !va.is_finite() {
                        return None;
                    }
                    let (ca, cb, cc) = (color(a)?, color(b)?, color(c)?);
                    let mut mask = [0u32; 2];
                    let mut lit = Vec3::ZERO;
                    let mut hits = 0u32;
                    // Rows hold 15,13,11,...,1 triangles. Interleave upright
                    // and inverted centroids exactly as in ray_surface.wgsl.
                    for y in 0..8 {
                        for i in 0..(15 - 2 * y) {
                            // Keep exact integer weights out of 24 until the last
                            // divide. Rounded thirds can lose an opaque sample
                            // exactly on the threshold, even with unit vertex alpha.
                            let d = 1 + (i & 1);
                            let u = (3 * (i / 2) + d) as f32;
                            let v = (3 * y + d) as f32;
                            let w = 24. - u - v;
                            let p = (ua * w + ub * u + uc * v) / 24.;
                            if !p.is_finite() {
                                return None;
                            }
                            let a = alpha(p) * (va.dot(Vec3::new(w, u, v)) / 24.);
                            if !a.is_finite() {
                                return None;
                            }
                            if a < threshold {
                                continue;
                            }
                            let bit = y * (16 - y) + i;
                            mask[bit >> 5] |= 1u32 << (bit & 31);
                            hits += 1;
                            lit += sample(p).rgb * ((ca * w + cb * u + cc * v) / 24.);
                        }
                    }
                    sampled_cutout = true;
                    if hits == 0 {
                        return Some(());
                    }
                    masks.push(mask);
                    rgb = lit / hits as f32;
                    coat = sample(mid);
                    coat.rgb = Vec3::ONE;
                } else {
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
            }
            if !rgb.is_finite() {
                return None;
            }
            for pt in [p, q, r] {
                let xyz = pt.to_array();
                let key = xyz.map(|x| if x == 0. { 0 } else { x.to_bits() });
                let id = *weld.entry(key).or_insert_with(|| {
                    let i = vertices.len() as u32;
                    vertices.push(xyz);
                    i
                });
                corners.push(id);
            }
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
        // A fully transparent, valid image has no geometry. Keep it
        // distinct from a missing texture or malformed triangle stream.
        (sampled_cutout || !faces.is_empty()).then(|| {
            drop(weld);
            let corners = Corners::compact(&mut vertices, corners);
            vertices.shrink_to_fit();
            faces.shrink_to_fit();
            masks.shrink_to_fit();
            Arc::new(Self {
                corners,
                vertices,
                faces,
                masks,
            })
        })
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
        if surface.is_empty()
            || !albedo.is_finite()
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
