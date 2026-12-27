//! Seat a scanned rock face at the recessed boundary authored in
//! scripts/range_rocks.py::fit_face. The projected contour is irregular.
//! A rectangular probe at the lip misses notches where a gully crosses it.
use super::{pack, roll, EulerRot, Mesh, Quat, Vec2, Vec3};
use bevy::mesh::VertexAttributeValues;

pub(super) struct Profile {
    points: Vec<Vec3>,
    pub(super) extent: Vec3,
    pub(super) contacts: [Vec3; 8],
    pub(super) lips: [Vec3; 3],
}

impl Profile {
    pub(super) fn load(lib: &pack::Library, kind: usize) -> Self {
        let mut points = Vec::new();
        let mut extent = Vec3::ZERO;
        let mut lips = [Vec3::NEG_Y; 3];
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
                extent = extent.max(Vec3::new(x, y, z).abs());
                if lod == 1 {
                    // Three exposed vertices on the actual low-detail mesh.
                    let bin = if x < -0.14 {
                        0
                    } else if x > 0.14 {
                        2
                    } else {
                        1
                    };
                    if y + z > lips[bin].y + lips[bin].z {
                        lips[bin] = Vec3::new(x, y, z);
                    }
                }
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
        // Cache 8 extremal vertices of the buried skirt in (strike, dip).
        // Both LODs contribute. Sampling an axis-aligned footprint here would
        // reject well-seated scans in gullies before the first terrain edit.
        let contacts = std::array::from_fn(|i| {
            let (s, c) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
            let projection = |p: &Vec3| c * p.x + s * (p.y - p.z) * 0.5;
            *points
                .iter()
                .max_by(|a, b| projection(a).total_cmp(&projection(b)))
                .expect("non-empty buried contour")
        });
        Self {
            points,
            extent,
            contacts,
            lips,
        }
    }

    pub(super) fn exposed(
        &self,
        centre: Vec3,
        rotation: Quat,
        scale: Vec3,
        floor: impl Fn(Vec3) -> f32,
    ) -> bool {
        scale.x >= 31. && self.lips.iter().any(|&lip| {
            let p = centre + rotation * (scale * lip);
            p.y - floor(p) >= scale.y * 0.035
        })
    }

    /// Both the editable rim and the outer valley use the same scans.
    /// Their backing surfaces differ: solid columns versus continuous triangles.
    pub(super) fn ledge(
        &self,
        centre: &mut Vec3,
        slope: Vec2,
        length: f32,
        seed: u32,
        kind: usize,
        ground: impl FnMut(Vec3) -> f32,
    ) -> Option<(Quat, Vec3)> {
        let r = |i| roll(seed, i);
        let steep = slope.length();
        // The scans face local +Z, the lip towards -Z. Fit the
        // vertical fall to the backing slope and overlap the edges.
        if steep < 0.48 {
            return None;
        }
        // A broad fractured sill and a narrower band of dipping beds.
        // Fit dimensions along the slope rather than pulling a flat
        // patch vertically across the top of the cliff.
        let span = if kind == 0 { 0.89 } else { 0.52 };
        let depth = length * span * (0.91 + r(7) * 0.24) / (1. + steep * steep).sqrt();
        let height = (depth * steep).clamp(length * 0.22, length * 1.05);
        let yaw = slope.x.atan2(slope.y) + (r(8) - 0.5) * 0.14;
        // Open scans have no underside. Require a solid back at both
        // shoulders so they never cantilever across a summit or gully.
        let forward = Vec2::new(yaw.sin(), yaw.cos());
        let roll = (r(5) - 0.5) * 0.12;
        let pitch = (steep.atan() - (height / depth).atan()).clamp(-0.25, 0.44);
        let rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll);
        let scale = Vec3::new(length, height, depth);
        centre.y -= height * (0.007 + r(9) * 0.018);
        *centre += Vec3::new(forward.x, 0., forward.y) * depth * 0.018;
        self.fit(centre, rotation, scale, ground)
            .map(|s| (rotation, s))
    }

    // Try the full scan first. A gully just outside the fitted shelf
    // can still support a narrower block or a smaller plate. Keep the
    // local pitch and anchor and change both LODs as one formation.
    fn fit(
        &self,
        centre: &mut Vec3,
        rotation: Quat,
        scale: Vec3,
        mut ground: impl FnMut(Vec3) -> f32,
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
        mut ground: impl FnMut(Vec3) -> f32,
    ) -> bool {
        let mut sink = 0.0f32;
        // Never pull an unsupported flap vertically across a void.
        // Sink the whole plate a little or leave the face bare.
        for &local in &self.points {
            let p = *centre + rotation * (scale * local);
            let floor = ground(p);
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
            assert!((200..1000).contains(&rim.points.len()));
            for contact in rim.contacts {
                assert!(rim.points.contains(&contact));
            }
            assert!(rim.contacts[0].x > rim.contacts[4].x);
            assert!(rim.contacts[2].y - rim.contacts[2].z > rim.contacts[6].y - rim.contacts[6].z);
            let mut centre = Vec3::new(0.5, 30., 0.5);
            let scale = Vec3::splat(35.);
            let mut slope = |p: Vec3| 30. - p.z.floor();
            assert!(rim.seat(&mut centre, Quat::IDENTITY, scale, &mut slope));
            let original = centre;
            // Cut the right edge rather than the top where a rectangular
            // lip test would detect missing backing.
            let notch = |x: i32, z: i32| 30 - z - if x > 12 && z > 1 { 25 } else { 0 };
            assert!(!rim.seat(&mut centre, Quat::IDENTITY, scale, |p| notch(
                p.x.floor() as i32,
                p.z.floor() as i32
            ) as f32));
            assert_eq!(centre, original);
            let mut landing = original;
            let fit = rim
                .fit(&mut landing, Quat::IDENTITY, scale, |p| {
                    notch(p.x.floor() as i32, p.z.floor() as i32) as f32
                })
                .unwrap();
            assert!(fit.x < scale.x && fit.x > scale.x * 0.6);
            assert_eq!(fit.y, fit.z);
            for &p in &rim.points {
                let v = landing + p * fit;
                assert!(v.y + 0.64 <= notch(v.x.floor() as i32, v.z.floor() as i32) as f32);
            }
            let surface = |x: i32, z: i32| 30 - z - if x > 12 && z > 1 { 10 } else { 0 };
            assert!(rim.seat(&mut centre, Quat::IDENTITY, scale, |p| surface(
                p.x.floor() as i32,
                p.z.floor() as i32
            ) as f32));
            assert!(centre.y < original.y);
            for &p in &rim.points {
                let v = centre + p * scale;
                assert!(v.y + 0.64 <= surface(v.x.floor() as i32, v.z.floor() as i32) as f32);
            }
        }
    }
}
