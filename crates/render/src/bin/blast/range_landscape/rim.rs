//! Seat a scanned rock face at the recessed boundary authored in
//! scripts/range_rocks.py::fit_face. The projected contour is irregular.
//! A rectangular probe at the lip misses notches where a gully crosses it.
use super::{ledge_tone, pack, roll, EulerRot, GroundSurvey, Mesh, Quat, Transform, Vec2, Vec3};
use bevy::mesh::VertexAttributeValues;
use modding::ground_survey::PITCH;

pub(super) struct Profile {
    points: Vec<Vec3>,
    pub(super) extent: Vec3,
    pub(super) contacts: [Vec3; 8],
    pub(super) lips: [Vec3; 3],
}

// Project the recessed contact polygon onto the bedding plane, where
// (x, t + r, r - t) has r = 0. The final transform has a constant area
// multiplier in this plane, so the local triangle areas suffice. Do not
// weight by the XZ projection, which can vanish on near-vertical faces.
fn bed_mean(
    contacts: [Vec3; 8],
    pose: &Transform,
    size: [u32; 2],
    mut texel: impl FnMut(i32, i32) -> Option<Vec2>,
) -> Option<Vec2> {
    let ring = contacts.map(|p| Vec2::new(p.x, (p.y - p.z) * 0.5));
    let limit = Vec2::new(size[0] as f32, size[1] as f32);
    let pitch = PITCH as f32;
    let mut sum = Vec2::ZERO;
    let mut weight = 0.;
    let mut total = 0.;
    let mut a = ring[7];
    for b in ring {
        let area = a.perp_dot(b).abs();
        // Two adjacent support directions can select the same vertex.
        if area > 0. {
            total += 3. * area;
            // Three interior quadrature points in triangle (0, a, b).
            // All weights share the same factor 1/6, cancelled below.
            for uv in [a + b, a * 4. + b, a + b * 4.] {
                let p = pose.transform_point(Vec3::new(uv.x, uv.y, -uv.y) / 6.);
                let xz = Vec2::new(p.x, p.z);
                if !xz.cmpge(Vec2::ZERO).all() || !xz.cmplt(limit).all() {
                    continue;
                }
                // Same texel centres as GroundSurvey::filtered. Drop holes
                // from both channels together, even inside a bilinear tap.
                let cell = xz / pitch - Vec2::splat(0.5);
                let lo = cell.floor();
                let f = cell - lo;
                for (dz, wz) in [(0, 1. - f.y), (1, f.y)] {
                    for (dx, wx) in [(0, 1. - f.x), (1, f.x)] {
                        let x = (lo.x as i32 + dx) * PITCH as i32;
                        let z = (lo.y as i32 + dz) * PITCH as i32;
                        if let Some(sample) = texel(x, z) {
                            let w = area * wx * wz;
                            sum += sample * w;
                            weight += w;
                        }
                    }
                }
            }
        }
        a = b;
    }
    // Do not extrapolate from a surviving corner over the entire scan.
    (weight > 0. && weight >= 0.25 * total).then(|| sum / weight)
}

// Zero oxidation is a valid pale surface. Zero openness with nonzero
// bounced light is a valid sheltered surface, too.
fn face_sample(land: [u8; 4], sky: [u8; 4]) -> Option<Vec2> {
    (sky != [0; 4]).then(|| Vec2::new(f32::from(land[3]), f32::from(sky[3])) / 255.)
}

impl Profile {
    pub(super) fn tone(&self, fields: &GroundSurvey, pose: &Transform) -> Option<usize> {
        let mean = bed_mean(self.contacts, pose, fields.size, |x, z| {
            face_sample(fields.cell(x, z, 5)?, fields.cell(x, z, 8)?)
        })?;
        Some(ledge_tone(mean.x, mean.y))
    }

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
        let span = if kind == 0 { 0.89 } else { 0.52 };
        self.ledge_dip(centre, slope, length, seed, span, ground)
    }

    pub(super) fn ledge_dip(
        &self,
        centre: &mut Vec3,
        slope: Vec2,
        length: f32,
        seed: u32,
        span: f32,
        mut ground: impl FnMut(Vec3) -> f32,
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
        let depth = length * span * (0.91 + r(7) * 0.24) / (1. + steep * steep).sqrt();
        let height = (depth * steep).clamp(length * 0.22, length * 1.05);
        let yaw = slope.x.atan2(slope.y) + (r(8) - 0.5) * 0.14;
        // Open scans have no underside. Require a solid back at both
        // shoulders so they never cantilever across a summit or gully.
        let forward = Vec2::new(yaw.sin(), yaw.cos());
        let jitter = (r(5) - 0.5) * 0.12;
        let pitch = (steep.atan() - (height / depth).atan()).clamp(-0.25, 0.44);
        let roll = if super::wall::enabled() {
            let right = Vec3::new(forward.y, 0., -forward.x);
            let base = *centre;
            super::wall::strike_roll(length, steep, pitch, jitter, |offset| {
                ground(base + right * offset)
            })
        } else {
            jitter
        };
        let rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll);
        let scale = Vec3::new(length, height, depth);
        centre.y -= height * (0.007 + r(9) * 0.018);
        *centre += Vec3::new(forward.x, 0., forward.y) * depth * 0.018;
        let mut original = *centre;
        let fitted = self.fit(centre, rotation, scale, &mut ground);
        // A notch can invalidate the tilt inferred from the shoulders. Keep
        // the original orientation if it supports a broader block. Start
        // both fits at the same datum so that sinking never accumulates.
        if roll != jitter && fitted != Some(scale) {
            let old = Quat::from_euler(EulerRot::YXZ, yaw, pitch, jitter);
            if let Some(prior) = self.fit(&mut original, old, scale, ground) {
                if fitted.is_none_or(|new| prior.x > new.x) {
                    *centre = original;
                    return Some((old, prior));
                }
            }
        }
        fitted.map(|s| (rotation, s))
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

    // An off-centre shelf with repeated extreme points and a recessed skirt.
    fn bed() -> [Vec3; 8] {
        let p = |x, t: f32| Vec3::new(x, t - 0.115, -t - 0.115);
        let [a, b, c, d] = [p(0.5, 0.5), p(-0.25, 0.5), p(-0.25, -0.5), p(0.5, -0.5)];
        [a, a, b, b, c, c, d, d]
    }

    #[test]
    fn rim_tone_integrates_the_fitted_plane_and_rotates_with_it() {
        let mut pose = Transform::from_xyz(136., 0., 136.).with_scale(Vec3::new(192., 64., 96.));
        let linear = |x: i32, z: i32| Some(Vec2::new(x as f32 + 8., z as f32 + 8.));
        // Real centroid is 24 dm right of the anchor. Equal triangle
        // weights or a world-axis square give the wrong answer here.
        let centre = bed_mean(bed(), &pose, [272; 2], linear).unwrap();
        assert!(centre.distance(Vec2::new(160., 136.)) < 0.001);
        pose.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let turned = bed_mean(bed(), &pose, [272; 2], linear).unwrap();
        assert!(turned.distance(Vec2::new(136., 112.)) < 0.001);
    }

    #[test]
    fn rim_tone_rejects_an_isolated_rust_spot_without_bleaching_a_rust_bed() {
        let pose = Transform::from_xyz(136., 0., 136.).with_scale(Vec3::splat(112.));
        for (anchor, adjacent, expected) in [(0.96, 0.18, 3), (0.18, 0.96, 1)] {
            let mean = bed_mean(bed(), &pose, [272; 2], |x, z| {
                Some(Vec2::new(if [x, z] == [128, 128] { anchor } else { adjacent }, 0.85))
            }).unwrap();
            assert_ne!(ledge_tone(anchor, 0.85), expected);
            assert_eq!(ledge_tone(mean.x, mean.y), expected);
        }
    }

    #[test]
    fn rim_tone_ignores_missing_taps_and_preserves_real_zero_channels() {
        assert_eq!(face_sample([255; 4], [0; 4]), None);
        assert_eq!(face_sample([0; 4], [0, 0, 0, 255]), Some(Vec2::Y));
        assert_eq!(face_sample([255; 4], [1, 1, 1, 0]), Some(Vec2::X));
        let mut pose = Transform::from_xyz(4., 0., 128.).with_scale(Vec3::splat(96.));
        let sample = |x, z| (x >= 0 && z >= 128).then_some(Vec2::new(0., 0.84));
        let edge = bed_mean(bed(), &pose, [256; 2], sample).unwrap();
        assert!(edge.distance(Vec2::new(0., 0.84)) < 0.0001);
        assert_eq!(bed_mean(bed(), &pose, [256; 2], |_, _| None), None);
        assert_eq!(bed_mean([Vec3::ZERO; 8], &pose, [256; 2], sample), None);
        // Only the two outermost probes on the right edge survive.
        pose.translation.x = -30.;
        assert_eq!(bed_mean(bed(), &pose, [256; 2], |_, _| Some(Vec2::ONE)), None);
        pose.translation.x = -128.;
        assert_eq!(bed_mean(bed(), &pose, [256; 2], |_, _| panic!("outside survey")), None);
    }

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
