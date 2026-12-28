//! Position the existing vertical terrain window on the visible part of a ridge.
//! The generator is a stable reference: a cut through the crest must not
//! immediately move the high resolution volume away from the impact.
use super::{
    BlastRange, Quat, Transform, Vec3, PERSPECTIVE_FORWARD_LEAD, PREFETCH_STAGE_ROWS,
    TERRAIN_WINDOW, WINDOW_STEP,
};

const BAND: i32 = WINDOW_STEP * 8;
const FIRST_RISE: i32 = BAND;
const MAX_STEPS: i32 = 160;

/// Estimate the position just beyond a staged load. Only continuous
/// orthographic translation qualifies. Travel along the view ray does not
/// pan the map. Reject cuts, zoom, orbit and NaNs before extrapolating.
pub(super) fn lead_eye(
    previous: Option<(Vec3, Quat, f32)>,
    pose: &Transform,
    ray: Vec3,
    height: f32,
) -> Option<Vec3> {
    let (eye, rotation, scale) = previous?;
    if !height.is_finite()
        || height <= 0.
        || scale != -height
        || rotation.dot(pose.rotation).abs() < 0.999_999_8
    {
        return None;
    }
    let move_by = pose.translation - eye;
    let slide = move_by - ray * move_by.dot(ray);
    if !slide.is_finite() || slide.length_squared() < 0.01 || slide.length() > height * 0.03 {
        return None;
    }
    // Ten stages at map scale plus two frames for a direction change.
    // Bound the look-ahead to an eighth of the viewport, including
    // after a dropped frame. Only Y can use the forecast.
    let frames = TERRAIN_WINDOW[2] as f32 / PREFETCH_STAGE_ROWS as f32 + 2.;
    let step = (slide * frames).clamp_length_max(0.125 * height);
    // Sliding the orthographic view downhill can put the predicted ray
    // origin inside the mountain. Extend that same ray back to eye level
    // so the leading slope is still eligible. Keep the screen-space cap.
    let lift = if step.y < 0. && ray.y <= -0.15 {
        -ray * (step.y / ray.y)
    } else {
        Vec3::ZERO
    };
    Some(pose.translation + step + lift)
}

/// Begin staging a little early only if two samples agree on the
/// direction and the first one is just one band away. The window
/// containing the current ray is still the target for readiness.
pub(super) fn plan(live: i32, wanted: i32, sample: impl Fn(f32) -> i32) -> (i32, i32) {
    let later = sample(1.);
    if wanted == live && later != live {
        let near = sample(1. / 3.);
        let first = near - live;
        if first.abs() == BAND && first.signum() == (later - live).signum() {
            return (near, later);
        }
    }
    (wanted, later)
}

/// Drop an advance after two consecutive contrary observations. A
/// single paused frame must not spend the one permitted retarget.
/// A load already overtaken by the camera can still reduce the lag.
pub(super) fn braking(misses: &mut u8, live: i32, queued: i32, wanted: i32, forecast: i32) -> bool {
    let ahead = (queued - wanted).signum();
    let wrong =
        ahead != 0 && ahead == (queued - live).signum() && ahead != (forecast - wanted).signum();
    *misses = if wrong { misses.saturating_add(1) } else { 0 };
    *misses >= 2
}

/// An early transfer can be in flight while the requested band still
/// equals the live one. On an identical frame, keep (but do not publish)
/// that job once. A real cut or a second stationary frame cancels it.
pub(super) fn hold_early(misses: &mut u8, same_view: bool, queued: i32, live: i32) -> bool {
    if !same_view || queued == live || *misses > 0 {
        return false;
    }
    *misses = 1;
    true
}

/// A replacement already in progress may cross another band before it
/// becomes visible. Never take more than one extra step, or reverse a pan.
pub(super) fn landing(current: i32, requested: i32, later: i32) -> i32 {
    let direction = (requested - current).signum();
    let extra = later - requested;
    if extra.abs() == BAND && extra.signum() == direction {
        later
    } else {
        requested
    }
}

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
    let under_eye = || {
        // A grazing first-person ray can skim right above a high plateau.
        // Keep the ground under the camera in that case, without following
        // distant mountains or discarding the horizontal look-ahead. Limit
        // the gap so both eye and ground fit even after quantization.
        if perspective {
            if let Some(h) = height(eye) {
                let room = (TERRAIN_WINDOW[1] as i32 - BAND) / 2;
                if h >= low && (0.0..room as f32).contains(&(eye.y - h)) {
                    let rise = h.round() as i32 - base;
                    return [plain[0], base + (rise + BAND / 2) / BAND * BAND, plain[2]];
                }
            }
        }
        plain
    };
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
        return under_eye();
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
    under_eye()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn pan_lead_ignores_zoom_orbit_dolly_and_large_cuts() {
        let eye = Vec3::new(600., 800., 400.);
        let prior = Some((eye, Quat::IDENTITY, -720.));
        let shift = |v| Transform::from_translation(eye + v);
        let ahead = |v| lead_eye(prior, &shift(v), Vec3::NEG_Z, 720.);
        assert_eq!(ahead(Vec3::ZERO), None);
        assert_eq!(ahead(Vec3::Z * 20.), None);
        assert_eq!(ahead(Vec3::X * 100.), None);
        assert_eq!(ahead(Vec3::NAN), None);
        let pan = shift(Vec3::X * 8.);
        assert_eq!(lead_eye(None, &pan, Vec3::NEG_Z, 720.), None);
        assert_eq!(lead_eye(prior, &pan, Vec3::NEG_Z, 740.), None);
        let turn = pan.with_rotation(Quat::from_rotation_y(0.1));
        assert_eq!(lead_eye(prior, &turn, Vec3::NEG_Z, 720.), None);
        let p = ahead(Vec3::new(5., 0., 10.)).unwrap();
        assert_eq!(p, eye + Vec3::new(65., 0., 10.));
        assert_eq!(ahead(Vec3::X * 20.).unwrap(), eye + Vec3::X * 110.);
    }

    #[test]
    fn only_a_near_crossing_confirmed_further_ahead_starts_a_load() {
        for d in [-64, 64] {
            let y = 304;
            let sample = |t: f32| if t < 0.5 { y + d } else { y + 2 * d };
            let (request, later) = plan(y, y, sample);
            assert_eq!(request, y + d);
            assert_eq!(landing(y, request, later), y + 2 * d);
            assert_eq!(plan(y, y, |_| y + 2 * d).0, y);
            assert_eq!(plan(y, y, |t| if t < 0.5 { y + d } else { y - d }).0, y);
            assert_eq!(plan(y, y - d, sample).0, y - d);
        }
        let same = plan(304, 304, |t| {
            assert_eq!(t, 1.);
            304
        });
        assert_eq!(same, (304, 304));
    }

    #[test]
    fn retarget_only_an_advance_after_sustained_braking_or_reversal() {
        for d in [-64, 64] {
            let live = 304;
            let queued = live + 2 * d;
            let wanted = live + d;
            let mut misses = 0;
            assert!(!braking(&mut misses, live, queued, wanted, wanted));
            assert!(!braking(&mut misses, live, queued, wanted, queued));
            assert_eq!(misses, 0);
            assert!(!braking(&mut misses, live, queued, wanted, live));
            assert!(braking(&mut misses, live, queued, wanted, wanted));
            assert!(!braking(&mut misses, live, queued, queued, live));
            assert_eq!(misses, 0);
            // Do not restart a slow load to chase an accelerating camera.
            for _ in 0..10 {
                assert!(!braking(
                    &mut misses,
                    live,
                    queued,
                    queued + d,
                    queued + 2 * d
                ));
            }
        }
    }

    #[test]
    fn landing_can_advance_once_without_chasing_a_reversal() {
        assert_eq!(landing(432, 368, 304), 304);
        assert_eq!(landing(304, 368, 432), 432);
        assert_eq!(landing(432, 368, 432), 368);
        assert_eq!(landing(432, 368, 240), 368);
        assert_eq!(landing(432, 432, 496), 432);
        assert_eq!(landing(432, 368, 368), 368);
    }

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
    fn one_stationary_frame_can_hold_an_early_job_but_never_a_cut() {
        let mut n = 0;
        assert!(!hold_early(&mut n, false, 304, 432));
        assert!(!hold_early(&mut n, true, 432, 432));
        assert!(hold_early(&mut n, true, 304, 432));
        assert!(!hold_early(&mut n, true, 304, 432));
        assert!(!braking(&mut n, 432, 304, 432, 304));
        assert!(hold_early(&mut n, true, 304, 432));
    }

    #[test]
    fn grazing_ray_above_the_map_ceiling_misses_before_its_first_sample() {
        let eye = Vec3::new(900., 620., 340.);
        let plain = [1320, 272, 340];
        let ray = Vec3::new(1., -0.015, 0.).normalize();
        let at = over_relief(eye, ray, true, plain, 610, |_| Some(600.));
        assert_eq!(at, [1320, 592, 340]);
    }

    #[test]
    fn horizon_above_a_plateau_keeps_its_floor_until_the_eye_is_clear() {
        let eye = Vec3::new(900., 620., 340.);
        let plain = [1320, 272, 340];
        for pitch in [-0.015, 0., 0.04] {
            let ray = Vec3::new(1., pitch, 0.).normalize();
            let at = over_relief(eye, ray, true, plain, 1024, |_| Some(600.));
            assert_eq!(at, [1320, 592, 340]);
            assert_eq!(
                over_relief(eye, ray, true, plain, 1024, |_| Some(500.)),
                plain
            );
            assert_eq!(
                over_relief(eye, ray, false, plain, 1024, |_| Some(600.)),
                plain
            );
        }
    }

    #[test]
    fn projected_descent_traces_the_same_ray_from_above_the_crest() {
        let current = Vec3::new(900., 1000., 500.);
        let ray = Vec3::new(3_f32.sqrt(), -1., 0.).normalize();
        let pan = Transform::from_translation(current);
        let last = Some((current + Vec3::X * 80., Quat::IDENTITY, -4000.));
        let next = lead_eye(last, &pan, ray, 4000.).unwrap();
        assert!((next.y - current.y).abs() < 0.001);
        assert!(next.distance(current - Vec3::X * 960.) < 0.001);
        let target = over_relief(next, ray, false, [0, 272, 0], 1024, |_| Some(760.));
        assert_eq!(target[1], 784);
        assert!((target[0] - 356).abs() <= 2);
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
