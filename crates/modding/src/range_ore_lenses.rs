//! Authored mineral envelopes in integer world cells. One interval per
//! column, shared by point queries, column runs, surveys and spatial hints.
use super::{feature_seed, mix, RangeBlock, RangeLayout};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OreLenses {
    pub seed: u32,
    /// How strongly to retain the host block, 0..=100. This controls the
    /// erosion of each bank, roof and sole, not a promised fraction of IU.
    #[serde(default, skip_serializing_if = "zero", deserialize_with = "checked_retention")]
    retention: u8,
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
        Self { seed, retention: 0 }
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

    /// Half-open physical Y interval of one authored block. Absence exposes
    /// the next lower-priority layer, which can itself be an air cut.
    #[inline]
    pub fn block_span(&self, b: &RangeBlock, x: i32, z: i32) -> Option<(i32, i32, u16)> {
        if x < b.min[0] || x >= b.max[0] || z < b.min[2] || z >= b.max[2] {
            return None;
        }
        if let Some(shape) = self.ore_lenses {
            if matches!(b.material, 17..=19) {
                let (lo, hi, mat) = shape.span(b, x, z)?;
                return Some((lo.min(self.ground_level.max(b.min[1])), hi, mat));
            }
        }
        Some((b.min[1], b.max[1], b.material))
    }

    /// Candidate only. Callers must still check sensor reach, live material,
    /// cover and exposure. Probe at most six columns along the inward ray.
    pub fn block_top_toward(&self, b: &RangeBlock, x: i32, z: i32) -> [i32; 3] {
        let x = x.clamp(b.min[0], b.max[0] - 1);
        let z = z.clamp(b.min[2], b.max[2] - 1);
        if !self.is_ore_lens(b) {
            return [x, b.max[1] - 1, z];
        }
        let cx = (b.min[0] + b.max[0]) / 2;
        let cz = (b.min[2] + b.max[2]) / 2;
        let probe = |step| {
            let i = x + (cx - x) * step / 16;
            let j = z + (cz - z) * step / 16;
            self.block_span(b, i, j)
                .filter(|&(_, hi, _)| hi >= b.max[1].min(self.ground_level))
                .map(|(_, hi, _)| [i, hi - 1, j])
        };
        if let Some(p) = probe(0) {
            return p;
        }
        let mut hit = probe(16).expect("validated lens always covers its centre");
        let (mut lo, mut hi) = (0, 16);
        for _ in 0..4 {
            let mid = (lo + hi) / 2;
            if let Some(p) = probe(mid) {
                hi = mid;
                hit = p;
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
