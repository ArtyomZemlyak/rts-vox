//! Eroded shoulders and their aprons inside the playable field, in dm.
//! Keep the original formations. Fill only the gaps between their footprints.
use super::{beds, hash, roll, GroundSurvey, Vec2};
use modding::range::RangeLayout;
use render::ground_survey::SCREE_LAYERS;

const PLANE: u32 = SCREE_LAYERS - 1;
const BIN: i32 = 256;

// Purely a spacing check. The live support, exposed face and road checks
// run in the same placement path as the hand-selected beds.
#[derive(Default)]
pub(super) struct Cover {
    bins: std::collections::BTreeMap<(i32, i32), Vec<(Vec2, f32)>>,
}

impl Cover {
    pub(super) fn mark(&mut self, x: i32, z: i32, length: f32) {
        if length >= 12. {
            let at = Vec2::new(x as f32, z as f32);
            self.bins
                .entry((x.div_euclid(BIN), z.div_euclid(BIN)))
                .or_default()
                .push((at, length * 0.39));
        }
    }

    pub(super) fn clear(&self, x: i32, z: i32, length: f32) -> bool {
        let c = (x.div_euclid(BIN), z.div_euclid(BIN));
        let p = Vec2::new(x as f32, z as f32);
        for i in c.0 - 1..=c.0 + 1 {
            for j in c.1 - 1..=c.1 + 1 {
                if self.bins.get(&(i, j)).is_some_and(|group| {
                    group
                        .iter()
                        .any(|&(q, r)| p.distance_squared(q) < (r + length * 0.39).powi(2))
                }) {
                    return false;
                }
            }
        }
        true
    }
}

// One resistant crest and one coarse deposit can win in each 48 m patch.
// Rank from the original terrain. Loss of an anchor cannot promote the
// runner-up on an adjacent slope. Do not scatter along every contour.
pub(super) fn scatter(
    s: &GroundSurvey,
    map: &RangeLayout,
    mut place: impl FnMut(i32, i32, f32, u32, bool),
) {
    if s.size != [10000, 10000] || s.layers() < SCREE_LAYERS {
        return;
    }
    const PITCH: i32 = modding::ground_survey::PITCH as i32;
    const STRIDE: i32 = PITCH * 3;
    const SIDE: i32 = STRIDE * 10;
    for z0 in (0..10000).step_by(SIDE as usize) {
        for x0 in (0..10000).step_by(SIDE as usize) {
            let mut first = [None; 2];
            let mut best = [0.52, 0.44];
            for v in (z0..z0 + SIDE).step_by(STRIDE as usize) {
                for u in (x0..x0 + SIDE).step_by(STRIDE as usize) {
                    let seed = hash(((u as u32) << 16 | v as u32) ^ 0xe431_d8c9);
                    let x = u + PITCH * (seed % 3) as i32 + PITCH / 2;
                    let z = v + PITCH * ((seed >> 13) % 3) as i32 + PITCH / 2;
                    if !(130..9870).contains(&x) || !(130..9870).contains(&z) {
                        continue;
                    }
                    let [rock, fresh, blocks, silt] =
                        s.cell(x, z, PLANE).unwrap().map(|b| f32::from(b) / 255.);
                    if fresh.max(blocks) < 0.32 {
                        continue;
                    }
                    let down = beds::fall(s, x, z);
                    let grade = down.length();
                    let face = grade >= 0.76;
                    if !(0.18..=2.75).contains(&grade) || (!face && grade > 0.63) {
                        continue;
                    }
                    let band = usize::from(!face);
                    let strength = if face {
                        fresh * (0.6 + 0.4 * rock)
                    } else {
                        blocks * (1. - 0.52 * silt)
                    };
                    let score = strength * (0.62 + 0.47 * roll(seed, 7));
                    if score > best[band] {
                        best[band] = score;
                        first[band] =
                            Some((Vec2::new(x as f32, z as f32), down / grade, seed, face));
                    }
                }
            }
            for (p, axis, seed, face) in first.into_iter().flatten() {
                let lateral = axis.perp();
                let span = if face {
                    77. + 84. * roll(seed, 12)
                } else {
                    19. + 13. * roll(seed, 12)
                };
                // Split along strike. Smaller blocks travel downhill and
                // spread out. The fine tail is represented in the material.
                for k in 0..if face { 3 } else { 4 } {
                    let key = hash(seed ^ (k + 415));
                    let size = if k == 0 {
                        span
                    } else if face {
                        span * (0.40 + 0.39 * roll(key, 1))
                    } else {
                        12.2 + (span - 12.2) * roll(key, 1) * (1. - 0.22 * k as f32)
                    };
                    let offset = if k == 0 {
                        Vec2::ZERO
                    } else if face {
                        lateral * (if k == 1 { -0.65 } else { 0.65 })
                            + axis * (roll(key, 2) - 0.5) * 0.45
                    } else {
                        axis * (k as f32 * 0.69)
                            + lateral * (roll(key, 2) - 0.5) * (1. + k as f32 * 0.58)
                    };
                    let q = (p + offset * span).round();
                    let (x, z) = (q.x as i32, q.y as i32);
                    let g = beds::fall(s, x, z);
                    let supported = if face {
                        g.dot(axis) > 0.59 && s.filtered(x, z, PLANE, 0) > 0.46
                    } else {
                        (0.13..0.68).contains(&g.length())
                            && g.dot(axis) > 0.08
                            && s.filtered(x, z, PLANE, 2) > 0.19
                    };
                    if supported
                        && s.service_wear(x, z) < 0.03
                        && beds::unoccupied(s, q, axis, size)
                        && beds::clear_stems(map, x, z, size)
                    {
                        place(x, z, size, key, face);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::world_quality;
    use super::*;

    #[test]
    fn authored_footprints_exclude_emergent_rocks_across_tile_seams() {
        let mut cover = Cover::default();
        let x = 2 * BIN;
        let z = 5 * BIN;
        assert!(cover.clear(x, z, 82.));
        cover.mark(x - 1, z + 1, 85.);
        assert!(!cover.clear(x + 16, z - 13, 82.));
        assert!(cover.clear(x + 95, z - 13, 82.));
        cover.mark(x + 92, z - 13, 10.);
        assert!(cover.clear(x + 95, z - 13, 82.));
    }

    #[test]
    fn outlets_select_exposed_beds_and_coarse_deposits_away_from_roads_and_trees() {
        let s = world_quality::built_in();
        let map = RangeLayout::from_ron(include_str!(
            "../../../../../../data/range-proving-ground-v2.ron"
        ))
        .unwrap();
        let choices = || {
            let mut v = vec![];
            scatter(s, &map, |x, z, size, key, face| {
                v.push((x, z, size, key, face))
            });
            v
        };
        let groups = choices();
        if s.layers() < SCREE_LAYERS {
            assert!(groups.is_empty());
            return;
        }
        assert_eq!(groups, choices());
        let mut cover = Cover::default();
        let mut count = [0; 2];
        let mut quadrants = [0; 4];
        for (x, z, size, _, face) in groups {
            assert!(beds::clear_stems(&map, x, z, size));
            assert!(s.channel(x, z, 1, 0) >= 0.72);
            assert!(s.service_wear(x, z) < 0.03);
            assert!(size >= 12. && size <= 161.);
            if face {
                assert!(s.filtered(x, z, PLANE, 0) > 0.46);
            } else {
                assert!(s.filtered(x, z, PLANE, 2) > 0.19);
                assert!(size <= 32.);
            }
            if cover.clear(x, z, size) {
                cover.mark(x, z, size);
                quadrants[usize::from(x >= 5000) + 2 * usize::from(z >= 5000)] += 1;
                count[usize::from(!face)] += 1;
            }
        }
        assert!(quadrants.iter().all(|&n| n > 0), "{quadrants:?}");
        assert!(count[0] >= 25 && count[1] >= 25, "{count:?}");
        assert!(count[0] <= 441 * 3 && count[1] <= 441 * 4);
    }
}
