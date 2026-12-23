//! Rock skins on the two small sandstone ridges behind the deployments.
//! Plan the fall from the actual slope. Final poses and anchor lifetimes
//! go through the same checks as the quarry, including after a blast.
use super::{hash, roll, Vec2};

/// Distances in dm. Restrict both the source and the fans to natural ground
/// outside the level deployment zone, including the entire rock footprint.
fn outside_pad(x: i32, z: i32, extent: f32) -> bool {
    let edge = x.min(z);
    let extent = extent.ceil() as i32;
    edge > 100 + extent && edge < 550 - extent && x.max(z) < 2090 - extent
}

pub(super) fn scatter(
    mut terrain: impl FnMut(i32, i32) -> (i32, Vec2),
    mut place: impl FnMut(i32, i32, f32, u32, bool),
) {
    // The ground profiles are related by a half turn. Keep the same
    // jitter in local coordinates so the visual weight also matches.
    const STEP: i32 = 27;
    for z in (136..2050).step_by(STEP as usize) {
        for x in (136..2050).step_by(STEP as usize) {
            if x.min(z) >= 530 {
                continue;
            }
            let seed = hash((x as u32) << 16 | z as u32);
            let u = x + (seed % STEP as u32) as i32;
            let v = z + ((seed >> 13) % STEP as u32) as i32;
            if !outside_pad(u, v, 12.) {
                continue;
            }
            for (origin, dir) in [(0, 1), (10_000, -1)] {
                let (du, dv) = (origin + dir * u, origin + dir * v);
                let (rise, fall) = terrain(du, dv);
                let steep = fall.length();
                if rise < 6 || steep < 0.39 || roll(seed, 81) > steep * 0.84 {
                    continue;
                }
                let span = 23. + 36. * roll(seed, 13);
                if steep > 0.62 && outside_pad(u, v, span) {
                    place(du, dv, span, seed, true);
                }
                // Failed rock leaves the face in the direction of fall.
                // Coarser fragments run out further than chips.
                let axis = fall / steep * dir as f32;
                let stride = ((rise as f32 - 3.) / steep).clamp(7., 49.);
                let size = 9. + roll(seed, 61) * 15.;
                for i in 0..3 + seed % 4 {
                    let key = hash(seed ^ (i + 93));
                    let ratio = if i == 0 {
                        1.
                    } else {
                        0.17 + roll(key, 33).powi(2) * 0.49
                    };
                    let reach = stride + size * (ratio + roll(key, 34) * 1.7);
                    let width = (roll(key, 35) - 0.5) * size * 2.7;
                    let delta = axis * reach + axis.perp() * width;
                    let a = u + delta.x.round() as i32;
                    let b = v + delta.y.round() as i32;
                    if outside_pad(a, b, size * ratio) {
                        place(origin + dir * a, origin + dir * b, size * ratio, key, false);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn both_corners_get_matching_downhill_fans_with_clear_pads() {
        let mut sides = [BTreeSet::new(), BTreeSet::new()];
        scatter(
            |x, _| (27, if x < 5000 { Vec2::X } else { -Vec2::X }),
            |x, z, size, seed, wall| {
                let side = usize::from(x > 5000);
                let u = x.min(10_000 - x);
                let v = z.min(10_000 - z);
                assert!(u.min(v) as f32 + size < 550.);
                assert!(u.min(v) as f32 - size > 100.);
                assert!(u.max(v) as f32 + size < 2090.);
                sides[side].insert((u, v, size.to_bits(), seed, wall));
            },
        );
        assert_eq!(sides[0], sides[1]);
        assert!(sides[0].iter().any(|entry| entry.4));
        assert!(sides[0].iter().any(|entry| !entry.4));
    }

    #[test]
    fn no_stones_on_the_original_level_surface() {
        scatter(|_, _| (0, Vec2::ZERO), |_, _, _, _, _| panic!("flat pad"));
    }
}
