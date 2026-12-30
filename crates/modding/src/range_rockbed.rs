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
        let legacy = (i64::from(rise) * t * t / (Q * Q * Q * Q)) as i32;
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
            let level = massif(key, along, across, (t / Q) as i32);
            return Some(self.min[1] + (rise * level / 1024).max(1));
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

// Three intersecting roof planes form a scarp, a dip slope and a buttress.
// The same structure reaches down to the toe instead of fitting the top
// few decimetres to a smooth dome. Signed divisions round toward zero.
// u and v use half-spans in Q10, t is the remaining radial headroom.
fn massif(key: u32, u: i32, v: i32, t: i32) -> i32 {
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

    // Inclined contacts, continuous at each boundary. A shallow talus
    // apron keeps the original occupation mask without a vertical skirt.
    let pitch = (u * 127 + q * 107) / 1024;
    let bed = |d: i32, w: i32| (2 * d).clamp(-w, w) - d.clamp(-w, w);
    let rock = stone + bed(stone - 515 - byte(16) / 3 + pitch, 154)
        + bed(stone - 233 - pitch / 2, 94);
    rock.min((t - 72).max(0) * 2).max(t * t / 4096).min(1024)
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
}
