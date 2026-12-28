//! Capture only opaque render geometry. The simulation owns no handles and
//! the ray scene is never used for hits, visibility of enemies or movement.

use bevy::{mesh::VertexAttributeValues, prelude::*, render::render_resource::PrimitiveTopology};
use std::sync::Arc;

pub const MAX_FACES: usize = 262_144;
pub const MAX_INSTANCES: usize = 512;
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
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 255])
}

fn normal(v: Vec3) -> u32 {
    let n = v
        .to_array()
        .map(|x| (x.clamp(-1., 1.) * 127.).round() as i8 as u8);
    u32::from_le_bytes([n[0], n[1], n[2], 0])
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
            if !rgb.is_finite() {
                return None;
            }
            vertices.extend([p.to_array(), q.to_array(), r.to_array()]);
            faces.push([normal(norm), tint(rgb)]);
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
pub struct Scene(pub(super) Arc<[Object]>);

impl Scene {
    pub fn set(&mut self, objects: Vec<Object>) {
        if objects.len() != self.0.len()
            || !objects.iter().zip(self.0.iter()).all(|(a, b)| a.same(b))
        {
            self.0 = objects.into();
        }
    }
}
