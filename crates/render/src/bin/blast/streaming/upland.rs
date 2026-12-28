//! Position the existing vertical terrain window on the visible part of a ridge.
//! The generator is a stable reference: a cut through the crest must not
//! immediately move the high resolution volume away from the impact.
use super::{BlastRange, Vec3, PERSPECTIVE_FORWARD_LEAD, TERRAIN_WINDOW, WINDOW_STEP};

const BAND: i32 = WINDOW_STEP * 8;
const FIRST_RISE: i32 = BAND;
const MAX_STEPS: i32 = 160;

pub(super) fn focus(
    sim: &BlastRange,
    eye: Vec3,
    ray: Vec3,
    perspective: bool,
    plain: [i32; 3],
) -> [i32; 3] {
    let size = sim.size();
    let height = |p: Vec3| {
        if p.x < 0. || p.z < 0. || p.x >= size[0] as f32 || p.z >= size[2] as f32 {
            return None;
        }
        sim.world
            .soil_height(p.x as u32, p.z as u32)
            .map(|h| h as f32)
    };
    over_relief(eye, ray, perspective, plain, size[1], height)
}

fn over_relief(
    eye: Vec3,
    ray: Vec3,
    perspective: bool,
    plain: [i32; 3],
    world_height: u32,
    height: impl Fn(Vec3) -> Option<f32>,
) -> [i32; 3] {
    let base = plain[1];
    let low = (base + FIRST_RISE) as f32;
    if world_height <= TERRAIN_WINDOW[1]
        || !eye.is_finite()
        || !ray.is_finite()
        || eye.y < low
        || (!perspective && ray.y > -0.15)
    {
        return plain;
    }
    let down = -ray.y;
    let (near, far) = if down > 0.01 {
        let start = ((eye.y - world_height as f32) / down).max(0.);
        let end = (eye.y - low) / down;
        (
            start,
            if perspective {
                end.min(PERSPECTIVE_FORWARD_LEAD)
            } else {
                end
            },
        )
    } else {
        (0., PERSPECTIVE_FORWARD_LEAD)
    };
    if far < near || !far.is_finite() {
        return plain;
    }
    // A long ray crosses roughly one survey cell per step. Only the
    // first sign change needs refinement; these are generator reads,
    // with no collision query, mutable chunk or GPU readback.
    let steps = (((far - near) / 12.).ceil() as i32).clamp(1, MAX_STEPS);
    let at = |t: f32| eye + ray * t;
    let below = |t| {
        let p = at(t);
        height(p).is_some_and(|h| p.y <= h)
    };
    let mut lo = near;
    for i in 0..=steps {
        let mut hi = if i == steps {
            far
        } else {
            near + (far - near) * (i as f32 / steps as f32)
        };
        if below(hi) {
            for _ in 0..5 {
                let t = (lo + hi) * 0.5;
                if below(t) {
                    hi = t;
                } else {
                    lo = t;
                }
            }
            let hit = at(hi);
            // Y changes request a staged replacement. Keep the same
            // band over a 6.4 m rise and 12.8 m of vertical overlap.
            let rise = (hit.y.round() as i32 - base).max(0);
            if rise < FIRST_RISE {
                return plain;
            }
            let y = base + (rise + BAND / 2) / BAND * BAND;
            // Preserve the horizontal first-person focus. It leads by
            // at most 42 m and so still contains the eye in plan.
            return if perspective {
                [plain[0], y, plain[2]]
            } else {
                [hit.x as i32, y, hit.z as i32]
            };
        }
        lo = hi;
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn resolves_the_crest_before_the_plain_and_preserves_a_deep_cut() {
        let eye = Vec3::new(6572., 989., 7408.);
        let point = Vec3::new(6440., 513., 7960.);
        let ray = (point - eye).normalize();
        let plain = [6373, 272, 8239];
        let calls = Cell::new(0);
        let selected = over_relief(eye, ray, false, plain, 1024, |p| {
            calls.set(calls.get() + 1);
            Some(if (7870.0..8030.0).contains(&p.z) {
                513.
            } else {
                272.
            })
        });
        assert!((selected[0] - 6440).abs() <= 1 && (selected[2] - 7960).abs() <= 1);
        assert!(calls.get() <= MAX_STEPS + 6);
        let contains = |y: i32| (selected[1] - 96..selected[1] + 96).contains(&y);
        assert!(contains(513) && contains(469) && contains(558));
        assert_eq!((selected[1] - 272) % BAND, 0);
    }

    #[test]
    fn a_band_does_not_follow_every_voxel_or_a_second_ridge() {
        let eye = Vec3::new(300., 2000., 200.);
        let ray = Vec3::new(0., -1., 1.).normalize();
        let plain = [300, 272, 1928];
        let mut bands = std::collections::BTreeSet::new();
        for y in 336..900 {
            let at = over_relief(eye, ray, false, plain, 1024, |_| Some(y as f32));
            assert!((at[1] - y).abs() <= BAND / 2 + 1);
            bands.insert(at[1]);
        }
        assert!(bands.len() <= 10);
        let peak = over_relief(eye, ray, false, plain, 1024, |p| {
            Some(if p.z < 1550. { 724. } else { 440. })
        });
        assert!((peak[1] - 724).abs() <= BAND / 2 + 1);
        assert!((peak[2] - 1476).abs() <= 1);
    }

    #[test]
    fn preserves_grade_water_sky_and_small_maps() {
        let eye = Vec3::new(74., 830., 120.);
        let ray = -Vec3::Y;
        let old = [74, 272, 120];
        for height in [None, Some(221.), Some(272.), Some(300.), Some(335.)] {
            assert_eq!(over_relief(eye, ray, false, old, 1024, |_| height), old);
        }
        assert_eq!(
            over_relief(eye, Vec3::X, false, old, 1024, |_| panic!()),
            old
        );
        assert_eq!(over_relief(eye, ray, false, old, 192, |_| panic!()), old);
        assert_eq!(over_relief(eye, ray, true, old, 1024, |_| Some(390.)), old);
        assert_eq!(
            over_relief(eye, ray, true, old, 1024, |_| Some(600.)),
            [74, 592, 120]
        );
    }

    #[test]
    fn first_person_preserves_lead_and_rejects_out_of_reach_distant_peaks() {
        let eye = Vec3::new(900., 552., 340.);
        let old = [1320, 272, 340];
        let near = over_relief(eye, Vec3::X, true, old, 1024, |p| {
            (p.x >= 1210.).then_some(610.)
        });
        assert_eq!(near, [1320, 528, 340]);
        let far = over_relief(eye, Vec3::X, true, old, 1024, |p| {
            (p.x >= 1400.).then_some(610.)
        });
        assert_eq!(far, old);
    }
}
