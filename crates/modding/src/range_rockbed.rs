//! A tilted resistant bed on designated rock mounds. Integer world cells,
//! one height for terrain, surface ownership, placement and presentation.
use super::{feature_seed, RangeLayout, RangeMound};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rockbed {
    pub seed: u32,
    /// Apply structural relief to the whole mound family. Rock membership
    /// still controls only the surface material of the selected mounds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub massifs: bool,
}

impl Rockbed {
    pub const fn new(seed: u32) -> Self {
        Self { seed, massifs: false }
    }
}

impl RangeLayout {
    /// Evaluate the authored mound at this column, including the optional
    /// rock formation. The index only selects membership, never the shape.
    #[inline]
    pub fn mound_height(&self, index: usize, x: i32, z: i32) -> Option<i32> {
        let mound = self.mounds.get(index)?;
        let profile = self
            .rockbed
            .filter(|bed| bed.massifs || self.rock_mounds.contains(&(index as u16)));
        mound.profiled_height(x, z, profile)
    }
}

impl RangeMound {
    #[inline]
    pub(crate) fn large_exposure(&self) -> bool {
        self.max[0].saturating_sub(self.min[0]) >= 96
            && self.max[2].saturating_sub(self.min[2]) >= 96
            && self.max[1].saturating_sub(self.min[1]) >= 32
    }

    /// Original isolated mound, without any layout-level rock selection.
    #[inline]
    pub fn height(&self, x: i32, z: i32) -> Option<i32> {
        self.profiled_height(x, z, None)
    }

    /// Sample an already selected profile on a detached copy of the mound.
    /// Layout owners should use RangeLayout::mound_height for membership.
    #[inline]
    pub fn profiled_height(&self, x: i32, z: i32, profile: Option<Rockbed>) -> Option<i32> {
        if x < self.min[0] || x >= self.max[0] || z < self.min[2] || z >= self.max[2] {
            return None;
        }
        // Signed division truncates toward zero. Squaring therefore gives
        // the exact legacy absolute ellipse, including on odd dimensions.
        const Q: i64 = 1024;
        let norm = |v: i32, axis: usize| {
            (2 * i64::from(v) - i64::from(self.min[axis]) - i64::from(self.max[axis])) * Q
                / i64::from(self.max[axis] - self.min[axis])
        };
        let nx = norm(x, 0);
        let nz = norm(z, 2);
        let t = (Q * Q - nx * nx - nz * nz).max(0);
        let rise = self.max[1] - self.min[1];
        // Keep the fractional legacy rise in Q10 dm until the toe has been
        // shaped. The integer quotient still selects exactly the old cells.
        let support = i64::from(rise) * t * t / (Q * Q * Q);
        let legacy = (support / Q) as i32;
        let width = self.max[0] - self.min[0];
        let depth = self.max[2] - self.min[2];
        let Some(profile) =
            profile.filter(|p| {
                legacy > 0 && (p.massifs || t / Q > 136) && width.min(depth) >= 12 && rise >= 5
            })
        else {
            return Some(self.min[1] + legacy);
        };
        // No new occupied footprint at the foot. The low outer skirt joins
        // the original surface before the edge of the authored ellipse.
        let core = (t * t / (Q * Q * Q)) as i32;
        let weight = (3 * ((t / Q) as i32 - 136)).min(1024);
        let key = feature_seed(profile.seed, self.min);
        let axis = |q: i64, span: i32| q.signum() as i32 * ((q.abs() as i32) - 1024 / span).max(0);
        let (x, z) = (axis(nx, width), axis(nz, depth));
        let (u, v) = if depth > width { (z, x) } else { (x, z) };
        let along = if key & 1 == 0 { u } else { -u };
        let across = if key & 2 == 0 { v } else { -v };
        if profile.massifs {
            // Use the same 9.6 m threshold as the open rock faces. Low
            // humps and small knock-outs retain the first profile.
            let large = self.large_exposure();
            let level = massif(key, along, across, (t / Q) as i32, large);
            let mut height = (rise * level / 1024).max(1);
            if large {
                // A plane can already be several cells high at the first
                // occupied column. Use s² for the first 2.5 dm of ellipse
                // rise s, then continue along its tangent (gain 5). The
                // tangent avoids moving the step a few cells uphill. Both
                // branches are >= 1 on occupied ground, and meet at C1.
                let u = support.min(5 * Q / 2);
                let toe = u * (2 * support - u) / (Q * Q);
                height = i64::from(height).min(toe) as i32;
            }
            return Some(self.min[1] + height);
        }
        let bed = section(key, along, across);
        let delta = (bed - core).clamp(-(core * 7 / 16).min(259), 264);
        let level = (core + weight * delta / 1024).clamp(0, 1024);
        Some(self.min[1] + (rise * level / 1024).max(1))
    }
}

// Local coordinates are fixed point in [-1024,1024]. A single structural
// orientation per outcrop keeps the inclined shelf visible between samples.
fn section(key: u32, u: i32, v: i32) -> i32 {
    let byte = |q: u32| ((key >> q) & 255) as i32;
    let bend = u * (92 + byte(3)) / 1024 - (u - 138).max(0) * (245 + byte(11)) / 1024;
    let t = v - bend;
    let plunge = (-u).max(0) * (415 + byte(19)) / 1024
        + u.max(0) * (103 + byte(15)) / 1024
        + (u - 217 - byte(5)).max(0) * 5 / 4;
    let scarp = t.max(0) * (830 + byte(11) * 2) / 1024 + (t - 188).max(0) * 3 / 4;
    let dip = (-t).max(0) * (322 + byte(21)) / 1024 + (-t - 330).max(0) * 8 / 9;
    let slab = 1024 - plunge - scarp - dip;
    let lateral = t - (u - 102).max(0) * 3 / 7;
    let spur = 908 - (u - 115).abs() * (719 + byte(12)) / 1024 - lateral.abs() * 1630 / 1024;

    // A joint breaks only the steep side. Widen the apron below the notch.
    let seam = (u + 218 + byte(9) + t * (370 - byte(18)) / 1024).abs();
    let cut = ((t + 93) / 2).clamp(0, 112 + byte(14) / 2);
    let notch = (196 - seam).clamp(0, cut);
    let scree = ((t - 286) / 3).min((396 - seam) / 4).max(0);
    let rock = slab.max(spur) - notch + scree;
    let contact = 389 + byte(20) + (u * 149 - t * 76) / 1024;
    let width = 142 + byte(4) / 3;
    let d = rock - contact;
    let ledge = (d * 3).clamp(-width, width) - d.clamp(-width, width);
    rock + ledge * 3 / 4
}

// Keep the small, scan-covered outcrops exactly as authored. Larger
// exposures have room for a second block, a dip slope or a branching rib.
// Q10 coordinates use the major and minor half-spans, independent of datum.
fn massif(key: u32, u: i32, v: i32, t: i32, large: bool) -> i32 {
    let byte = |k: u32| ((key >> k) & 255) as i32;
    let family = (key >> 29) & 3;
    let (q, stone) = if !large || family == 0 {
        jointed_slab(key, u, v)
    } else {
        let q = v - u * (byte(7) - 138) / 768 - (u - 174).max(0) * (86 + byte(11)) / 768;
        let face = (q.max(0) * (1060 + byte(20)) + (-q).max(0) * (492 + byte(4))) / 1024
            + (-q - 256).max(0) / 2;
        let plunge = |a: i32, b: i32, knee: i32| {
            (-u).max(0) * a / 1024 + u.max(0) * b / 1024 + (u - knee).max(0)
        };
        let rock = match family {
            1 => {
                // A cross joint opens a saddle towards a lower fault block.
                let fall = plunge(352 + byte(15), 258 + 3 * byte(19), 196 + byte(8));
                let ridge = 1024 - (fall + face / 3).max(face + fall / 3);
                let run = (u + 406 + byte(5) + q / 5).abs();
                let side = (q - 125 - byte(4) / 3).abs();
                let block = 576 + byte(12)
                    - (run * 5 / 4 + side / 3).max(side * 7 / 6 + run / 2);
                let joint = (u + 203 + byte(5) / 2 + q / 4).abs();
                let cut = (318 + byte(3) / 2 - 2 * joint).max(0);
                ridge.max(block) - cut.min((181 + byte(17) - q / 4).max(0))
            }
            2 => {
                // Cuesta. A broad dipping roof and a lower bench out of
                // line with the summit. A valley eats back into the scarp.
                let nose = (u + q / 4).abs();
                let fall = nose * (93 + byte(16)) / 1024
                    + (-u - 167 - byte(6)).max(0) * 4 / 3 + (u - 218 - byte(20)).max(0) * 5 / 4;
                let edge = (q - 114 - byte(17) / 3).max(0);
                let roof = 1024 - fall - q.abs() / 3 - edge * 5 / 4 - (-q - 240).max(0);
                let run = (u - 196).abs();
                let shelf = 501 + byte(8)
                    - (run * 4 / 5 + q.abs() / 6).max((q - 279).abs() + run / 3);
                let hollow = (185 - (u + 265 + q / 2).abs()).max(0);
                roof.max(shelf) - (q - 58).max(0).min(hollow)
            }
            _ => {
                // A diverging rib across the steep limb of the fold.
                let fall = plunge(402 + 2 * byte(10), 230 + 2 * byte(17), 194 + byte(21));
                let ridge = 1024 - (fall + face / 2).max(face + fall / 2);
                let fork = (q - 115 - u * 3 / 4).abs();
                let end = (u - 231 - byte(8)).abs();
                let rib = 635 + byte(5) - (fork * 5 / 4 + end / 4).max(end + fork / 4);
                let gully = (178 - (q - u / 3).abs()).max(0);
                ridge.max(rib) - gully.min((u - 116).max(0))
            }
        };
        (q, rock)
    };
    if !large {
        let pitch = (u * 127 + q * 107) / 1024;
        let bed = |d: i32, w: i32| (2 * d).clamp(-w, w) - d.clamp(-w, w);
        let rock = stone + bed(stone - 515 - byte(16) / 3 + pitch, 154)
            + bed(stone - 233 - pitch / 2, 94);
        return rock.min((t - 72).max(0) * 2).max(t * t / 4096).min(1024);
    }

    // Strong break on the exposed face only. The same inclined contact
    // becomes a shallow change of gradient across the dip slope.
    let pitch = (u * (byte(6) - 100) + q * 132) / 1024;
    let s = stone - 378 - byte(14) + pitch;
    let width = 108 + byte(3) / 3;
    let bed = |a: i32| (a * s).clamp(-width, width) - s.clamp(-width, width);
    let front = (144 + q + u / 6).clamp(0, 256);
    // Spread the step over a third of the contact half-width. A thinner
    // transition collapses to a single wall on tall, narrow outcrops.
    let rock = stone + ((256 - front) * bed(2) / 2 + front * bed(3)) / 256;

    // Let the planar buttresses spread into talus. The radial terms only
    // limit the toe inside the legacy support, never the summit footprint.
    let rim = u.abs().max(v.abs()).max((u.abs() + v.abs()) * 729 / 1024);
    let reach = (974 - rim).max(0);
    let apron = (reach * (192 + byte(5) / 2) / 1024).min(t * t / 3072);
    let roof = (2 * reach).min((t - 74).max(0) * 2);
    rock.min(roof).max(apron).clamp(1, 1024)
}

// Original three intersecting roof planes. Return the transverse position
// together with the rock to keep the geological contact in the same frame.
fn jointed_slab(key: u32, u: i32, v: i32) -> (i32, i32) {
    let byte = |k: u32| ((key >> k) & 255) as i32;
    let lead = u * (126 + byte(10)) / 1024 - (u - 100).max(0) * (210 + byte(17)) / 512;
    let q = v - lead;
    let plunge = ((-u).max(0) * (460 + byte(13)) + u.max(0) * (115 + byte(3))) / 1024
        + (u - 180 - byte(8)).max(0) * 7 / 5;
    let face = q.max(0) * (870 + 2 * byte(5)) / 1024 + (q - 126).max(0) * 3 / 4;
    let dip = (-q).max(0) * (415 + byte(21)) / 1024 + (-q - 226).max(0) / 2;
    let cut = face + dip;
    let mut slab = 1024 - (plunge + cut / 3).max(cut + plunge / 2);
    let limb = (u + 240 + byte(6) - q * (170 + byte(16)) / 1024).abs();
    let mut rib = 745 + byte(2) / 3
        - (limb * 5 / 2 + q.abs() / 3).max((q - 130).max(0) * 5 / 4 + limb / 2 + (-q).max(0));

    // A cross joint can split the summit, a different bed can turn away
    // from the main strike. Neither changes the authored crest at (0,0).
    if key & (1 << 22) != 0 {
        let joint = (u + 286 + byte(14) / 2 + q * (140 + byte(4)) / 1024).abs();
        let hollow = (273 - 2 * joint).max(0);
        slab -= hollow.min((198 - q / 2).max(0));
        rib -= hollow.min((170 - q / 2).max(0));
    }
    if key & (1 << 23) != 0 {
        let hook = (q - u * 3 / 5 - 87).abs() * 13 / 9;
        let run = (u - 358).abs();
        slab = slab.max(805 - (run + hook / 3).max(hook + run / 3));
    }
    let fault = (u - 85 - byte(4) + q * 3 / 5).abs();
    let stone = slab.max(rib) - (220 - fault).max(0).min(q.clamp(0, 164));
    (q, stone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground_survey::terrain_key;
    use crate::range::OreLenses;

    #[test]
    fn rockbed_keeps_legacy_ellipse_support_and_actual_odd_crest() {
        let mut map = crate::map_studio::plain(512, 48).unwrap();
        map.mounds = vec![
            RangeMound {
                min: [82, 48, 89],
                max: [223, 135, 192],
            },
            RangeMound {
                min: [240, 48, 89],
                max: [381, 135, 192],
            },
        ];
        map.rock_mounds = vec![0];
        let legacy = map.to_ron().unwrap();
        assert!(!legacy.contains("rockbed"));
        let key = terrain_key(&map);
        map.rockbed = Some(Rockbed::new(4101));
        let mut raised = 0;
        let mut incised = 0;
        for z in 88..=192 {
            for x in 81..=223 {
                let old = map.mounds[0].height(x, z);
                let new = map.mound_height(0, x, z);
                assert_eq!(old.is_some(), new.is_some());
                assert_eq!(map.mound_height(1, x + 158, z), old);
                if let (Some(a), Some(b)) = (old, new) {
                    let u = (2 * x - 305).abs() as i64 * 1024 / 141;
                    let v = (2 * z - 281).abs() as i64 * 1024 / 103;
                    let q = (1024_i64.pow(2) - u * u - v * v).max(0);
                    assert_eq!(a, 48 + (87 * q * q / 1024_i64.pow(4)) as i32);
                    assert_eq!(a > 48, b > 48);
                    assert!((48..=135).contains(&b));
                    raised += usize::from(b > a + 7);
                    incised += usize::from(a > b + 7);
                    assert_eq!(crate::map_studio::surface_height(&map, [x, z]), b);
                }
            }
        }
        assert!(raised > 150 && incised > 150);
        assert_eq!(map.mound_height(0, 152, 140), Some(135));
        assert_eq!(map.mound_height(2, 152, 140), None);
        let bed_key = terrain_key(&map);
        assert_ne!(key, bed_key);
        map.ore_lenses = Some(OreLenses::new(39101));
        let combined = terrain_key(&map);
        assert_ne!(bed_key, combined);
        assert_eq!(RangeLayout::from_ron(&map.to_ron().unwrap()).unwrap(), map);
        let shifted = map.clone().with_ground_level(112).unwrap();
        for x in 82..223 {
            assert_eq!(
                shifted.mound_height(0, x, 132),
                map.mound_height(0, x, 132).map(|y| y + 64)
            );
        }
        map.rockbed = Some(Rockbed::new(u32::MAX));
        assert_ne!(combined, terrain_key(&map));
        map.rockbed = None;
        assert_ne!(combined, terrain_key(&map));
        map.ore_lenses = None;
        assert_eq!(map.to_ron().unwrap(), legacy);
        assert_eq!(terrain_key(&map), key);
    }

    #[test]
    fn massif_is_opt_in_and_preserves_material_membership_support_and_datum() {
        let mut map = crate::map_studio::plain(512, 48).unwrap();
        map.mounds = vec![
            RangeMound { min: [70, 48, 80], max: [211, 135, 183] },
            RangeMound { min: [302, 48, 80], max: [406, 141, 224] },
        ];
        map.rock_mounds = vec![0];
        let stock = Rockbed::new(4101);
        assert_eq!(ron::to_string(&stock).unwrap(), "(seed:4101)");
        assert_eq!(ron::from_str::<Rockbed>("(seed:4101)").unwrap(), stock);
        map.rockbed = Some(stock);
        let prior = terrain_key(&map);
        let old = map.clone();
        map.rockbed = Some(Rockbed { massifs: true, ..stock });
        assert_ne!(prior, terrain_key(&map));
        assert_eq!(map.rock_mounds, old.rock_mounds);
        let round = RangeLayout::from_ron(&map.to_ron().unwrap()).unwrap();
        assert_eq!(round, map);
        let shifted = map.clone().with_ground_level(112).unwrap();
        for (i, m) in map.mounds.iter().enumerate() {
            let mut changed = 0;
            for z in m.min[2]-1..=m.max[2] {
                for x in m.min[0]-1..=m.max[0] {
                    let a = old.mound_height(i, x, z);
                    let b = map.mound_height(i, x, z);
                    assert_eq!(a.is_some(), b.is_some());
                    if let (Some(a), Some(b)) = (a, b) {
                        assert_eq!(a > 48, b > 48);
                        assert!((48..=m.max[1]).contains(&b));
                        assert_eq!(shifted.mound_height(i, x, z), Some(b + 64));
                        changed += usize::from(a.abs_diff(b) > 6);
                    }
                }
            }
            assert!(changed > 250);
            let c = |k: usize| (m.min[k] + m.max[k]) / 2;
            assert_eq!(map.mound_height(i, c(0), c(2)), Some(m.max[1]));
        }
    }

    #[test]
    fn massif_families_split_the_same_crest_only_on_large_exposures() {
        let samples = [(0, 0), (-304, -60), (-504, 64), (318, 468), (260, -478), (-672, -512)];
        let legacy = [1024, 863, 498, 535, 616, 510];
        // Same strike and joint parameters. Just the two family bits differ.
        let profiles = [
            [1024, 863, 584, 502, 596, 264],
            [1024, 663, 763, 550, 571, 264],
            [1024, 950, 706, 474, 562, 136],
            [1024, 768, 590, 753, 569, 264],
        ];
        for (family, expected) in profiles.into_iter().enumerate() {
            let key = 0x1283_75ad | ((family as u32) << 29);
            let section = |large| samples.map(|(u, v)| {
                let t = (1024 * 1024 - u * u - v * v) / 1024;
                massif(key, u, v, t, large)
            });
            assert_eq!(section(false), legacy);
            assert_eq!(section(true), expected);
        }
    }

    #[test]
    fn massif_toe_starts_inside_the_original_support_and_rejoins_the_face() {
        let m = RangeMound {
            min: [0, 48, 0],
            max: [330, 164, 211],
        };
        let bed = Some(Rockbed {
            massifs: true,
            ..Rockbed::new(0xf9ac_5b24)
        });
        let section: [i32; 12] = std::array::from_fn(|i| {
            let z = 6 + i as i32;
            let h = m.profiled_height(192, z, bed).unwrap() - 48;
            assert_eq!(h > 0, m.height(192, z).unwrap() > 48);
            h
        });
        // Retain sub-cell position along the slope. Squaring the integer
        // quotient instead produces another staircase a few cells inland.
        assert_eq!(section, [0, 1, 2, 4, 7, 10, 14, 18, 20, 21, 22, 23]);
    }

    #[test]
    fn massif_contact_spreads_across_a_steep_face_without_losing_the_ledge() {
        let m = RangeMound {
            min: [0, 48, 0],
            max: [722, 219, 220],
        };
        let bed = Some(Rockbed {
            massifs: true,
            ..Rockbed::new(0x2af2_e36f)
        });
        let heights = [66, 70, 74].map(|z| {
            [436, 440, 444].map(|x| m.profiled_height(x, z, bed).unwrap() - 48)
        });
        assert_eq!(heights, [[70, 67, 65], [92, 89, 87], [100, 100, 100]]);
        assert_eq!(m.profiled_height(361, 110, bed), Some(219));
    }

    #[test]
    fn massif_crosses_threshold_without_encroaching_on_the_lane() {
        // Opposite sides of both size gates, including an odd narrow axis.
        for (w, h, large) in [(95, 90, false), (96, 31, false), (96, 32, true), (137, 97, true)] {
            let m = RangeMound { min: [0, 48, 0], max: [w, 48 + h, 175] };
            assert_eq!(m.large_exposure(), large);
            for family in 0..4 {
                // Place the mound at the origin so the feature seed is mix(seed).
                let seed = (0..128).find(|&s| feature_seed(s, m.min) >> 29 & 3 == family).unwrap();
                let bed = Some(Rockbed { massifs: true, ..Rockbed::new(seed) });
                assert_eq!(m.profiled_height(w / 2, 87, bed), Some(48 + h));
                for x in (-1..=w).step_by(3) {
                    for z in (-1..=175).step_by(4) {
                        let old = m.height(x, z);
                        let now = m.profiled_height(x, z, bed);
                        assert_eq!(old.map(|y| y > 48), now.map(|y| y > 48));
                        if let Some(y) = now {
                            assert!((48..=48 + h).contains(&y));
                        }
                    }
                }
            }
        }
    }
}
