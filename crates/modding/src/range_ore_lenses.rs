//! Integer mineral envelopes shared by point queries, column runs, surveys
//! and spatial hints. Tabular deposits may also own a fractured stone roof.
use super::{feature_seed, mix, RangeBlock, RangeLayout};
use serde::{Deserialize, Serialize};

/// World-space direction shared by neighbouring mineral envelopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum OreStrike {
    X,
    Z,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OreLenses {
    pub seed: u32,
    /// How strongly to retain the host block, 0..=100. This controls the
    /// erosion of each bank, roof and sole, not a promised fraction of IU.
    #[serde(default, skip_serializing_if = "zero", deserialize_with = "checked_retention")]
    retention: u8,
    /// Optional joint set for multi-layer seams ending at the ground datum.
    /// Thin, hanging and wholly buried lenses retain the isolated profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strike: Option<OreStrike>,
}

fn zero(value: &u8) -> bool {
    *value == 0
}

fn checked_retention<'de, D: serde::Deserializer<'de>>(data: D) -> Result<u8, D::Error> {
    let value = u8::deserialize(data)?;
    if value > 100 {
        return Err(serde::de::Error::custom("ore lens retention must be 0..=100"));
    }
    Ok(value)
}

impl OreLenses {
    pub const fn new(seed: u32) -> Self {
        Self { seed, retention: 0, strike: None }
    }

    pub fn retaining(self, retention: u8) -> Result<Self, &'static str> {
        if retention > 100 {
            return Err("ore lens retention must be 0..=100");
        }
        Ok(Self { retention, ..self })
    }

    pub const fn retention(self) -> u8 {
        self.retention
    }

    /// A joint set in a tabular deposit at grade. World-space strike
    /// and fracture stations span material boundaries. The envelope
    /// places the local centre and limits the width and buried reserve.
    /// Return the metal first, then an optional weathered stone cap.
    fn joint(
        self,
        axis: OreStrike,
        b: &RangeBlock,
        x: i32,
        z: i32,
    ) -> [Option<(i32, i32, u16)>; 2] {
        let (i, j, u, v) = match axis {
            OreStrike::X => (0, 2, x, z),
            OreStrike::Z => (2, 0, z, x),
        };
        let n = b.max[i] - b.min[i];
        let m = b.max[j] - b.min[j];
        let h = b.max[1] - b.min[1];
        let mid = b.min[i] + n / 2;
        let centre = b.min[j] + m / 2;
        let du = u - mid;
        // Fixed-point cross section in sixteenths of a cell. Each bend
        // is measured from the central column, so a hint aimed at the
        // centre always finds the full-height ore, also on even spans.
        let knot = |p: i32, step: i32, factor: u32, salt: u32, offset: i32| {
            let k = (p / step) as u32;
            let r = p % step;
            let value = |q: u32| (mix(self.seed ^ salt ^ q.wrapping_mul(factor)) >> 24) as i32 - offset;
            (value(k) * (step - r) + value(k + 1) * r) / step
        };
        let bend = knot(u, 29, 0x9e3779b9, 0, 128) - knot(mid, 29, 0x9e3779b9, 0, 128);
        let drift = (-6 * du + bend * 3 / 4).clamp(-5 * m, 5 * m);
        let across = 16 * (v - centre) - drift;
        let bank = if across >= 0 { 0x42857321 } else { 0x395e781f };
        let lip = knot(u, 12, 0x85ebca6b, bank, 0);
        let fault = ((u + centre / 4 + (self.seed % 47) as i32) % 47 - 23).abs();
        let chip = (43 - 11 * fault).max(0);
        let half = (m.min(98) * (36 + lip / 3) / 32 - chip).max(16);
        let mut edge = across.abs() - half;
        // A transverse shoot diverges only where both banks can support
        // it. Bound its grade relative to its width so it stays continuous.
        if m > 2 * n && m >= 44 {
            let reach = (6 * m).min(22 * n).min(68 * 16);
            let cleft = (across + du * reach * 2 / n).abs();
            edge = edge.min(cleft - (m.min(82) * (128 + lip) / 490).max(38));
        }
        // Retention controls subsurface taper independently of exposure.
        // A common horizontal core connects all columns. Outside the
        // fracture halo the native cover (or an earlier overlay) survives.
        let loss = if edge <= 0 {
            0
        } else {
            (1 + edge * (100 - i32::from(self.retention)) / 2220).min(h / 2)
        };
        let sole = loss / 3;
        let roof = b.max[1] - (loss - sole);
        let metal = (b.min[1] + sole, roof, b.material);
        let stone = (loss > 0 && edge < (2 * m).min(182) + lip / 4 && (lip > 56 || edge < 19))
            .then_some((roof, b.max[1], 6));
        [Some(metal), stone]
    }

    // Keep identity independent of block order, overlay count and vertical
    // shifts of the ground datum. All arithmetic is bounded by the layout
    // validator (positive dimensions no larger than 16,384 cells).
    fn span(self, b: &RangeBlock, x: i32, z: i32) -> Option<(i32, i32, u16)> {
        let key = feature_seed(self.seed ^ u32::from(b.material), b.min);
        let w = b.max[0] - b.min[0];
        let d = b.max[2] - b.min[2];
        let (u, n, v, m) = if w > d || (w == d && key & 1 == 0) {
            (x - b.min[0], w, z - b.min[2], d)
        } else {
            (z - b.min[2], d, x - b.min[0], w)
        };
        // Normalised cell centres. The long axis follows strike. A slow
        // fault bend and independent broken banks vary over physical rows,
        // without a random hole mask or a second pass over the envelope.
        let a = (2 * u + 1) * 1024 / n - 1024;
        let t = (2 * v + 1) * 1024 / m - 1024;
        let phase = (a + 1024) * 5;
        let k = (phase / 2048) as u32;
        let f = phase % 2048;
        let knot = |i: u32| (mix(key ^ i.wrapping_mul(0x27d4eb2d)) >> 24) as i32 - 128;
        let bend = (knot(k) * (2048 - f) + knot(k + 1) * f) / 2048;
        let tilt = 248 + ((key >> 8) & 255) as i32;
        let drift = if key & 2 == 0 { tilt } else { -tilt };
        let centre = a * drift / 1024 + bend;
        let chips = mix(key ^ 0xd1b54a35 ^ ((a + 1024) as u32 / 73));
        let bank = if t < centre {
            chips & 255
        } else {
            (chips >> 8) & 255
        };
        let along = a * a / 1024;
        let calibre = 805 + ((key >> 16) & 127) as i32;
        let half = (calibre - (calibre - 77) * along / 1024 + bank as i32 - 128)
            .max(1024 / m + 2048 / n + 4);
        // Restore width towards the nearer envelope edge, independently on
        // each bank. Keep deeper notches where the existing fault turns and
        // the original chips thin the bank. No extra spatial noise or scan.
        let keep = i32::from(self.retention);
        let erode = 100 - keep;
        let half = if keep == 0 {
            half
        } else {
            let side = if t < centre { 1 } else { -1 };
            let shore = 1024 + side * centre;
            let notch = (128 + side * bend + 255 - bank as i32) / 2;
            let pressure = notch * notch / 32;
            let loss = (erode * (512 + (pressure - 512) * keep / 100)).min(51_200);
            let fill = 51_200 - loss * erode / 100;
            half + (shore - half).max(0) * fill / 51_200
        };
        let across = (t - centre).abs();
        if m >= 4 && across > half {
            return None;
        }
        // Keep a common solid core through the lens. Thin seams still have
        // a real exposed outline. A freestanding outcrop rests on its base.
        let spare = b.max[1] - b.min[1] - 1;
        if spare == 0 {
            return Some((b.min[1], b.max[1], b.material));
        }
        let edge = (across * 1024 / half).min(1024);
        let wear = (along + edge * edge / 1024 + ((chips >> 16) & 127) as i32).min(1792);
        // Keep the mass of the buried section before filling the crown.
        // In particular, a thin soil cap can still break a broad outcrop.
        let sole = if keep == 0 { wear } else { wear * erode * erode / 10_000 };
        let toe = (b.min[1] + spare * sole / 4096).min(b.max[1] - 1);
        let du = (u - n / 2) * 2048 / n;
        let dv = (v - m / 2) * 2048 / m;
        let crest = (wear + (a + 1024) / 5 - 420).clamp(0, (du * du + dv * dv) / 512);
        let crest = if keep == 0 {
            crest
        } else {
            (crest - keep * 1024 / 100).max(0) * erode / (100 - keep / 2)
        };
        let crown = b.max[1] - spare * crest / 4096;
        Some((toe, crown, b.material))
    }
}

impl RangeLayout {
    #[inline]
    pub fn is_ore_lens(&self, b: &RangeBlock) -> bool {
        self.ore_lenses.is_some() && matches!(b.material, 17..=19)
    }

    /// Primary block material only, excluding any overlying host rock.
    /// Useful for mineral accounting and physically situated sensor hints.
    #[inline]
    pub fn block_span(&self, b: &RangeBlock, x: i32, z: i32) -> Option<(i32, i32, u16)> {
        self.block_layers(b, x, z)[0]
    }

    /// All authored half-open Y intervals in a column, in owner priority.
    /// Outside them earlier overlays and the substrate keep their material.
    #[inline]
    pub fn block_runs(&self, b: &RangeBlock, x: i32, z: i32) -> impl Iterator<Item = (i32, i32, u16)> {
        self.block_layers(b, x, z).into_iter().flatten()
    }

    #[inline]
    fn block_layers(&self, b: &RangeBlock, x: i32, z: i32) -> [Option<(i32, i32, u16)>; 2] {
        if x < b.min[0] || x >= b.max[0] || z < b.min[2] || z >= b.max[2] {
            return [None; 2];
        }
        if let Some(shape) = self.ore_lenses.filter(|_| matches!(b.material, 17..=19)) {
            if let Some(axis) = shape.strike {
                if b.max[1] == self.ground_level && b.max[1] - b.min[1] >= 2 {
                    return shape.joint(axis, b, x, z);
                }
            }
            let metal = shape.span(b, x, z).map(|(lo, hi, mat)| {
                (lo.min(self.ground_level.max(b.min[1])), hi, mat)
            });
            return [metal, None];
        }
        [Some((b.min[1], b.max[1], b.material)), None]
    }

    /// Candidate only. Callers must still check sensor reach, live material,
    /// cover and exposure. Probe at most six columns along the inward ray.
    pub fn block_top_toward(&self, b: &RangeBlock, x: i32, z: i32) -> [i32; 3] {
        self.block_top_within(b, x, z, |_, _| true)
            .expect("validated lens always covers its centre")
    }

    /// Clip a convex sensor footprint before evaluating any column. An
    /// out-of-range midpoint shortens the ray, never proves an ore hit.
    pub fn block_top_within(
        &self,
        b: &RangeBlock,
        x: i32,
        z: i32,
        inside: impl Fn(i32, i32) -> bool,
    ) -> Option<[i32; 3]> {
        let x = x.clamp(b.min[0], b.max[0] - 1);
        let z = z.clamp(b.min[2], b.max[2] - 1);
        if !self.is_ore_lens(b) {
            return inside(x, z).then_some([x, b.max[1] - 1, z]);
        }
        let cx = (b.min[0] + b.max[0]) / 2;
        let cz = (b.min[2] + b.max[2]) / 2;
        let probe = |step| {
            let i = x + (cx - x) * step / 16;
            let j = z + (cz - z) * step / 16;
            if !inside(i, j) {
                return (true, None);
            }
            let hit = self.block_span(b, i, j)
                .filter(|&(_, hi, _)| hi >= b.max[1].min(self.ground_level))
                .map(|(_, hi, _)| [i, hi - 1, j]);
            (hit.is_some(), hit)
        };
        if let (true, hit) = probe(0) {
            return hit;
        }
        let mut hit = probe(16).1;
        let (mut lo, mut hi) = (0, 16);
        for _ in 0..4 {
            let mid = (lo + hi) / 2;
            let (inward, sample) = probe(mid);
            if inward {
                hi = mid;
                hit = sample.or(hit);
            } else {
                lo = mid;
            }
        }
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ore_lenses_strike_is_optional_and_reaches_the_tip_from_either_axis() {
        let mut map = crate::map_studio::plain(512, 48).unwrap();
        let mut lens: OreLenses = ron::from_str("(seed:39101,retention:70,strike:Some(X))").unwrap();
        assert_eq!(lens.strike, Some(OreStrike::X));
        assert_eq!(ron::from_str::<OreLenses>(&ron::to_string(&lens).unwrap()).unwrap(), lens);
        let b = RangeBlock { min: [64,20,64], max: [224,48,224], material: 18 };
        map.ore_lenses = Some(lens);
        assert_eq!(map.block_runs(&b, 64, 153).collect::<Vec<_>>(),
                   vec![(21,46,18), (46,48,6)]);
        assert_eq!(map.block_span(&b, 144, 144), Some((20,48,18)));
        assert_eq!(map.block_runs(&b, 224, 144).count(), 0);
        for (x,z) in [(0,0),(225,225),(180,70),(145,138)] {
            let [a,y,c] = map.block_top_toward(&b,x,z);
            assert_eq!(y,47);
            assert_eq!(map.block_span(&b,a,c).unwrap().1,48);
        }
        lens.strike = Some(OreStrike::Z);
        map.ore_lenses = Some(lens);
        assert_eq!(map.block_runs(&b, 153, 64).collect::<Vec<_>>(),
                   vec![(21,46,18), (46,48,6)]);
    }

    #[test]
    fn ore_lenses_strike_shares_a_core_and_ignores_overlay_order() {
        let mut map = crate::map_studio::plain(512, 48).unwrap();
        let b = RangeBlock { min: [70,13,82], max: [103,48,157], material: 17 };
        let mut lens = OreLenses::new(u32::MAX);
        lens.strike = Some(OreStrike::X);
        map.ore_lenses = Some(lens);
        for z in 82..157 {
            for x in 70..103 {
                let mut old = (48, 13);
                for keep in [0, 70, 100] {
                    map.ore_lenses = Some(lens.retaining(keep).unwrap());
                    let (lo,hi,mat) = map.block_span(&b,x,z).unwrap();
                    assert_eq!(mat,17);
                    assert!(lo >= 13 && hi <= 48 && (lo..hi).contains(&30));
                    assert!(lo <= old.0 && hi >= old.1);
                    old = (lo,hi);
                }
            }
        }
        // Material transitions along strike do not alter the outline.
        let mut rich = b.clone();
        rich.material = 19;
        for z in 82..157 {
            let heights = |block| map.block_span(block,84,z).map(|(lo,hi,_)| (lo,hi));
            assert_eq!(heights(&b),heights(&rich));
        }
        for (base,top) in [(47,48),(46,50),(17,34)] {
            let mut ordinary = b.clone();
            ordinary.min[1] = base;
            ordinary.max[1] = top;
            let mut isolated = lens;
            isolated.strike = None;
            map.ore_lenses = Some(isolated);
            let expected = map.block_span(&ordinary,85,119);
            map.ore_lenses = Some(lens);
            assert_eq!(map.block_span(&ordinary,85,119),expected);
        }
    }

    #[test]
    fn ore_lenses_retention_is_optional_and_bounded() {
        let old: OreLenses = ron::from_str("(seed:39101)").unwrap();
        assert_eq!(old, OreLenses::new(39101));
        assert_eq!(ron::to_string(&old).unwrap(), "(seed:39101)");
        let kept = old.retaining(70).unwrap();
        let saved = ron::to_string(&kept).unwrap();
        assert_eq!(saved, "(seed:39101,retention:70)");
        assert_eq!(ron::from_str::<OreLenses>(&saved).unwrap(), kept);
        assert!(ron::from_str::<OreLenses>("(seed:0,retention:101)").is_err());
        assert!(old.retaining(101).is_err());
    }

    #[test]
    fn ore_lenses_retention_only_restores_cells_inside_the_block() {
        let mut map = crate::map_studio::plain(512, 48).unwrap();
        for (w, d, bottom) in [(41, 25, 47), (24, 141, 8), (3, 9, 45), (18, 18, 17)] {
            let b = RangeBlock {
                min: [95, bottom, 84],
                max: [95 + w, 48, 84 + d],
                material: 18,
            };
            let lenses = OreLenses::new(39101);
            for z in 84..84 + d {
                for x in 95..95 + w {
                    let mut last = None;
                    for keep in [0, 1, 40, 60, 70, 80, 99, 100] {
                        map.ore_lenses = Some(lenses.retaining(keep).unwrap());
                        let now = map.block_span(&b, x, z);
                        if let Some((lo, hi, _)) = last {
                            let (a, c, material) = now.unwrap();
                            assert!(bottom <= a && a <= lo && lo < hi && hi <= c && c <= 48);
                            assert_eq!(material, b.material);
                        }
                        last = now;
                    }
                    assert_eq!(last, Some((bottom, 48, 18)));
                }
            }
            map.ore_lenses = Some(lenses.retaining(70).unwrap());
            assert_eq!(map.block_span(&b, b.max[0], b.min[2]), None);
            let [x, top, z] = map.block_top_toward(&b, 0, 0);
            assert_eq!(top, 47);
            assert_eq!(map.block_span(&b, x, z).unwrap().1, 48);
        }
    }

    #[test]
    fn ore_lenses_legacy_text_and_overlay_order_are_stable() {
        let mut map =
            RangeLayout::from_ron(include_str!("../../../data/range-mycelium-branches.ron"))
                .unwrap();
        // Keep the legacy 41 × 25 × 1 bed fixed when the playable map is repainted.
        map.blocks[0].min = [721, 47, 512];
        map.blocks[0].max = [762, 48, 537];
        map.ore_lenses = None;
        let stock = map.to_ron().unwrap();
        assert!(!stock.contains("ore_lenses"));
        let b = map.blocks[0].clone();
        let corner = [b.min[0], b.min[2]];
        assert_eq!(map.block_span(&b, corner[0], corner[1]), Some((47, 48, 17)));
        assert_eq!(map.block_top_toward(&b, 0, 0), [corner[0], 47, corner[1]]);
        map.ore_lenses = Some(OreLenses::new(39101));
        let round = RangeLayout::from_ron(&map.to_ron().unwrap()).unwrap();
        assert_eq!(round, map);
        let area = |r: &RangeLayout| {
            (b.min[2]..b.max[2])
                .map(|z| {
                    (b.min[0]..b.max[0])
                        .filter(|&x| r.block_span(&b, x, z).is_some())
                        .count()
                })
                .sum::<usize>()
        };
        assert_eq!(area(&map), 612);
        assert_eq!(map.block_span(&b, b.max[0], b.min[2]), None);
        assert_eq!(map.block_span(&b, b.min[0], b.max[2]), None);
        map.blocks.reverse();
        assert_eq!(area(&map), 612);
        map.blocks.reverse();
        map.ore_lenses = None;
        assert_eq!(map.to_ron().unwrap(), stock);
    }

    #[test]
    fn ore_lenses_share_a_connected_core_and_return_real_depth_hints() {
        let mut map = crate::map_studio::plain(512, 48).unwrap();
        for seed in [0, 39101, u32::MAX] {
            map.ore_lenses = Some(OreLenses::new(seed));
            for material in [0, 1, 11, 17, 18, 19] {
                let b = RangeBlock {
                    min: [90, 24, 82],
                    max: [129, 48, 111],
                    material,
                };
                let mut clipped = 0;
                let mut buried = 0;
                let mut prior = None;
                for x in 90..129 {
                    let mut row = Vec::new();
                    for z in 82..111 {
                        let span = map.block_span(&b, x, z);
                        if !matches!(material, 17..=19) {
                            assert_eq!(span, Some((24, 48, material)));
                        }
                        let Some((lo, hi, mat)) = span else {
                            clipped += 1;
                            continue;
                        };
                        assert_eq!(mat, material);
                        assert!(24 <= lo && lo <= 35 && 35 < hi && hi <= 48);
                        buried += usize::from(hi < 48);
                        row.push(z);
                    }
                    let first = row[0];
                    let last = row[row.len() - 1];
                    assert_eq!((last - first + 1) as usize, row.len());
                    if let Some((a, b)) = prior {
                        assert!(first <= b && last >= a);
                    }
                    prior = Some((first, last));
                }
                if matches!(material, 17..=19) {
                    assert!(clipped > 150 && buried > 50);
                }
                for (x, z) in [(0, 0), (500, 14), (3, 440), (500, 500), (104, 103)] {
                    let [i, y, j] = map.block_top_toward(&b, x, z);
                    assert_eq!(y, 47);
                    assert_eq!(map.block_span(&b, i, j).unwrap().1, y + 1);
                }
            }
        }
    }
}
