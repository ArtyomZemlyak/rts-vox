//! Seat a scanned rock face at the recessed boundary authored in
//! scripts/range_rocks.py::fit_face. The projected contour is irregular.
//! A rectangular probe at the lip misses notches where a gully crosses it.
use super::{pack, Mesh, Quat, Vec3};
use bevy::mesh::VertexAttributeValues;

pub(super) struct Profile(Vec<Vec3>);

impl Profile {
    pub(super) fn load(lib: &pack::Library, kind: usize) -> Self {
        let mut points = Vec::new();
        // Layers use the same local coordinates. Both LODs must fit
        // without changing the position when the camera moves.
        for lod in 0..2 {
            let shape = &lib[&format!("outcrop_{kind}_{lod}")].mesh;
            let Some(VertexAttributeValues::Float32x3(vertices)) =
                shape.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("Rock face with no positions");
            };
            for &[x, y, z] in vertices {
                // In the scan basis (x, t+r, r-t), the buried skirt
                // is at r = -0.115 before mesh simplification.
                if (y + z) * 0.5 < -0.098 {
                    points.push(Vec3::new(x, y, z));
                }
            }
        }
        points.sort_unstable_by(|a, b| {
            a.x.total_cmp(&b.x)
                .then(a.y.total_cmp(&b.y))
                .then(a.z.total_cmp(&b.z))
        });
        points.dedup();
        assert!(!points.is_empty());
        Self(points)
    }

    // Try the full scan first. A gully just outside the fitted shelf
    // can still support a narrower block or a smaller plate. Keep the
    // local pitch and anchor and change both LODs as one formation.
    pub(super) fn fit(
        &self,
        centre: &mut Vec3,
        rotation: Quat,
        scale: Vec3,
        mut ground: impl FnMut(i32, i32) -> i32,
    ) -> Option<Vec3> {
        for (strike, dip) in [(1., 1.), (0.74, 1.), (0.70, 0.74), (0.50, 0.54)] {
            let candidate = scale * Vec3::new(strike, dip, dip);
            if self.seat(centre, rotation, candidate, &mut ground) {
                return Some(candidate);
            }
        }
        None
    }

    fn seat(
        &self,
        centre: &mut Vec3,
        rotation: Quat,
        scale: Vec3,
        mut ground: impl FnMut(i32, i32) -> i32,
    ) -> bool {
        let mut sink = 0.0f32;
        // Never pull an unsupported flap vertically across a void.
        // Sink the whole plate a little or leave the face bare.
        for &local in &self.0 {
            let p = *centre + rotation * (scale * local);
            let floor = ground(p.x.floor() as i32, p.z.floor() as i32) as f32;
            sink = sink.max(p.y + 0.65 - floor);
            if sink > scale.y * 0.19 {
                return false;
            }
        }
        centre.y -= sink;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_scanned_profiles_are_supported_at_every_recessed_vertex() {
        let lib = pack::decode(super::super::STONE).unwrap();
        for kind in 0..2 {
            let rim = Profile::load(&lib, kind);
            assert!((200..1000).contains(&rim.0.len()));
            let mut centre = Vec3::new(0.5, 30., 0.5);
            let scale = Vec3::splat(35.);
            let mut slope = |_: i32, z: i32| 30 - z;
            assert!(rim.seat(&mut centre, Quat::IDENTITY, scale, &mut slope));
            let original = centre;
            // Cut the right edge rather than the top where a rectangular
            // lip test would detect missing backing.
            let notch = |x: i32, z: i32| 30 - z - if x > 12 && z > 1 { 25 } else { 0 };
            assert!(!rim.seat(&mut centre, Quat::IDENTITY, scale, notch));
            assert_eq!(centre, original);
            let mut landing = original;
            let fit = rim.fit(&mut landing, Quat::IDENTITY, scale, notch).unwrap();
            assert!(fit.x < scale.x && fit.x > scale.x * 0.6);
            assert_eq!(fit.y, fit.z);
            for &p in &rim.0 {
                let v = landing + p * fit;
                assert!(v.y + 0.64 <= notch(v.x.floor() as i32, v.z.floor() as i32) as f32);
            }
            let surface = |x: i32, z: i32| 30 - z - if x > 12 && z > 1 { 10 } else { 0 };
            assert!(rim.seat(&mut centre, Quat::IDENTITY, scale, surface));
            assert!(centre.y < original.y);
            for &p in &rim.0 {
                let v = centre + p * scale;
                assert!(v.y + 0.64 <= surface(v.x.floor() as i32, v.z.floor() as i32) as f32);
            }
        }
    }
}
