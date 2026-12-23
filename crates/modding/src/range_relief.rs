//! Local, signed, decimetre residuals over a baked map. Their coordinates
//! denote nodes (including a zero ring), not the centres of coarse cells.
use super::{RangeHeightfield, MAX_PACKED_HEIGHT_SAMPLES};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

const MAX_PATCHES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "PackedPatch")]
pub struct ReliefPatch {
    origin: [i32; 2],
    last: [i32; 2],
    size: [u32; 2],
    cell: i32,
    offsets: Vec<i8>,
    low: i32,
    high: i32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PackedPatch {
    origin: [i32; 2],
    size: [u32; 2],
    cell: i32,
    offsets: String,
}

impl TryFrom<PackedPatch> for ReliefPatch {
    type Error = &'static str;

    fn try_from(raw: PackedPatch) -> Result<Self, Self::Error> {
        let n = u64::from(raw.size[0]) * u64::from(raw.size[1]);
        if n > MAX_PACKED_HEIGHT_SAMPLES || n * 2 != raw.offsets.len() as u64 {
            return Err("invalid relief offset count");
        }
        let digit = |byte: u8| char::from(byte).to_digit(16).ok_or("invalid relief digit");
        let mut offsets = Vec::with_capacity(n as usize);
        for b in raw.offsets.as_bytes().chunks_exact(2) {
            offsets.push(((digit(b[0])? << 4) | digit(b[1])?) as i8);
        }
        Self::new(raw.origin, raw.size, raw.cell, offsets)
    }
}

impl Serialize for ReliefPatch {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut offsets = String::with_capacity(2 * self.offsets.len());
        for v in &self.offsets {
            write!(offsets, "{v:02x}").expect("write to string");
        }
        PackedPatch {
            origin: self.origin,
            size: self.size,
            cell: self.cell,
            offsets,
        }
        .serialize(serializer)
    }
}

impl ReliefPatch {
    /// First and last nodes in world space, both inclusive.
    pub fn node_bounds(&self) -> [[i32; 2]; 2] {
        [self.origin, self.last]
    }

    /// Samples are row-major along X. The outer ring must taper to zero.
    pub fn new(
        origin: [i32; 2],
        size: [u32; 2],
        cell: i32,
        offsets: Vec<i8>,
    ) -> Result<Self, &'static str> {
        let count = u64::from(size[0]) * u64::from(size[1]);
        if !matches!(cell, 1 | 2 | 4 | 8)
            || size.iter().any(|&n| n < 3)
            || count > MAX_PACKED_HEIGHT_SAMPLES
            || count != offsets.len() as u64
        {
            return Err("invalid relief dimensions");
        }
        let mut last = origin;
        for a in 0..2 {
            if origin[a] < 0 {
                return Err("negative relief origin");
            }
            last[a] = origin[a]
                .checked_add((size[a] - 1) as i32 * cell)
                .ok_or("relief overflows world")?;
        }
        let w = size[0] as usize;
        let edge = |row: &[i8]| row.iter().any(|&n| n != 0);
        if edge(&offsets[..w])
            || edge(&offsets[offsets.len() - w..])
            || offsets
                .chunks_exact(w)
                .any(|row| row[0] != 0 || row[w - 1] != 0)
        {
            return Err("nonzero relief boundary");
        }
        let low = i32::from(*offsets.iter().min().unwrap());
        let high = i32::from(*offsets.iter().max().unwrap());
        Ok(Self {
            origin,
            last,
            size,
            cell,
            offsets,
            low,
            high,
        })
    }

    /// Remove detail nodes covered by an editor erase or flatten stroke.
    /// Drop empty patches and update the solid chunk bound after an edit.
    pub(crate) fn retain_outside(&mut self, covers: impl Fn([i32; 2]) -> bool) -> bool {
        let w = self.size[0] as usize;
        let mut changed = false;
        for (i, v) in self.offsets.iter_mut().enumerate() {
            if *v != 0
                && covers([
                    self.origin[0] + (i % w) as i32 * self.cell,
                    self.origin[1] + (i / w) as i32 * self.cell,
                ])
            {
                *v = 0;
                changed = true;
            }
        }
        if changed {
            self.low = i32::from(*self.offsets.iter().min().unwrap());
            self.high = i32::from(*self.offsets.iter().max().unwrap());
        }
        self.low != 0 || self.high != 0
    }

    /// Maximum possible downward change in [min, max), for solid chunk proofs.
    pub fn depression_in(&self, min: [i32; 2], max: [i32; 2]) -> i32 {
        if (0..2).all(|a| self.origin[a] < max[a] && self.last[a] > min[a]) {
            -self.low
        } else {
            0
        }
    }

    #[inline]
    fn sample(&self, x: i32, z: i32) -> Option<i32> {
        if x <= self.origin[0] || x >= self.last[0] || z <= self.origin[1] || z >= self.last[1] {
            return None;
        }
        let (u, v) = (x - self.origin[0], z - self.origin[1]);
        let w = self.size[0] as usize;
        let i = (v / self.cell) as usize * w + (u / self.cell) as usize;
        let (du, dv) = (u % self.cell, v % self.cell);
        let row = |j: usize| {
            i32::from(self.offsets[j]) * (self.cell - du) + i32::from(self.offsets[j + 1]) * du
        };
        let value = row(i) * (self.cell - dv) + row(i + w) * dv;
        let area = self.cell * self.cell;
        // Truncate towards zero after biasing both signs away from zero.
        Some((value + value.signum() * (area / 2)) / area)
    }
}

pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<ReliefPatch>, D::Error> {
    struct Patches;
    impl<'de> serde::de::Visitor<'de> for Patches {
        type Value = Vec<ReliefPatch>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a bounded list of local relief patches")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            let mut total = 0;
            while let Some(patch) = seq.next_element::<ReliefPatch>()? {
                total += patch.offsets.len() as u64;
                if out.len() == MAX_PATCHES || total > MAX_PACKED_HEIGHT_SAMPLES {
                    return Err(serde::de::Error::custom("too much local relief"));
                }
                out.push(patch);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Patches)
}

impl RangeHeightfield {
    #[inline]
    pub(super) fn residual(&self, x: i32, z: i32) -> i32 {
        self.relief
            .iter()
            .find_map(|p| p.sample(x, z))
            .unwrap_or_default()
    }

    /// Base dimensions and sample counts have already been checked. Bound
    /// the sum locally using both interpolation footprints, including the
    /// half-cell neighbours. Touching zero borders are allowed.
    pub(super) fn valid_relief(&self, size: [i32; 3]) -> bool {
        if self.relief.is_empty() {
            return true;
        }
        if !self.interpolated
            || self.relief.len() > MAX_PATCHES
            || self
                .relief
                .iter()
                .map(|p| p.offsets.len() as u64)
                .sum::<u64>()
                > MAX_PACKED_HEIGHT_SAMPLES
        {
            return false;
        }
        let width = self.size[0] as usize;
        for (i, p) in self.relief.iter().enumerate() {
            if p.cell >= self.cell
                || (0..2).any(|a| {
                    p.origin[a] < self.origin[a]
                        || p.last[a] >= size[2 * a]
                        || (p.last[a] - self.origin[a]) / self.cell >= self.size[a] as i32
                })
                || self.relief[..i].iter().any(|other| {
                    (0..2).all(|a| p.origin[a] < other.last[a] && p.last[a] > other.origin[a])
                })
            {
                return false;
            }
            let span = |axis: usize| {
                let first =
                    ((p.origin[axis] - self.origin[axis] - self.cell / 2) / self.cell).max(0);
                let last =
                    (p.last[axis] - self.origin[axis] - self.cell / 2).div_euclid(self.cell) + 1;
                first as usize..=last.min(self.size[axis] as i32 - 1) as usize
            };
            for z in span(1) {
                if span(0).any(|x| {
                    let h = self.heights[z * width + x];
                    h + p.low <= 0 || h + p.high >= size[1]
                }) {
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground_survey::terrain_key;
    use crate::range::RangeLayout;

    fn patch(origin: [i32; 2], value: i8) -> ReliefPatch {
        let mut offsets = vec![0; 9];
        offsets[4] = value;
        ReliefPatch::new(origin, [3, 3], 4, offsets).unwrap()
    }

    fn flat() -> RangeHeightfield {
        let mut f = RangeHeightfield::new(192, 100);
        f.interpolated = true;
        f
    }

    #[test]
    fn signs_and_subcell_rounding_leave_outer_ring_unchanged() {
        let mut field = flat();
        let mut offsets = vec![0; 4 * 3];
        offsets[5] = 7;
        offsets[6] = -7;
        field.relief = vec![ReliefPatch::new([67, 25], [4, 3], 4, offsets).unwrap()];
        for (x, z, expected) in [
            (71, 29, 107),
            (75, 29, 93),
            (72, 29, 104),
            (74, 29, 96),
            (73, 29, 100),
            (71, 27, 104),
            (75, 27, 96),
            (69, 27, 102),
            (77, 27, 98),
            (71, 25, 100),
            (71, 33, 100),
            (67, 29, 100),
            (79, 29, 100),
            (66, 28, 100),
            (80, 28, 100),
        ] {
            assert_eq!(field.height(x, z), Some(expected), "at {x},{z}");
        }
        field.relief = vec![patch([1, 1], -128), patch([9, 1], 127)];
        assert_eq!(field.height(5, 5), Some(-28));
        assert_eq!(field.height(13, 5), Some(227));
        let copy: RangeHeightfield = ron::from_str(&ron::to_string(&field).unwrap()).unwrap();
        assert_eq!(field, copy);
    }

    #[test]
    fn rejects_bad_bounds_shape_payload_and_nonzero_borders() {
        let mut offsets = vec![0; 9];
        for i in [0, 1, 2, 3, 5, 6, 7, 8] {
            offsets[i] = -1;
            assert!(ReliefPatch::new([3, 5], [3, 3], 1, offsets.clone()).is_err());
            offsets[i] = 0;
        }
        for (origin, size, cell) in [
            ([0, 0], [3, 3], 3),
            ([-1, 0], [3, 3], 1),
            ([i32::MAX, 0], [3, 3], 1),
            ([1, 1], [3, 4], 2),
            ([0, 0], [u32::MAX, u32::MAX], 8),
            ([0, 0], [9, 1], 4),
        ] {
            assert!(ReliefPatch::new(origin, size, cell, offsets.clone()).is_err());
        }
        for bytes in [
            "",
            "00000000000000000",
            "000000zz0000000000",
            "00000000000000000000",
        ] {
            let input = format!("(origin:(0,0),size:(3,3),cell:1,offsets:\"{bytes}\")");
            assert!(ron::from_str::<ReliefPatch>(&input).is_err());
        }
        let mut field = flat();
        field.relief = vec![patch([12, 12], 7); MAX_PATCHES + 1];
        assert!(ron::from_str::<RangeHeightfield>(&ron::to_string(&field).unwrap()).is_err());
    }

    #[test]
    fn layout_guards_overlaps_height_limits_world_and_coarse_domain() {
        let mut f = flat();
        f.relief = vec![patch([16, 16], 30), patch([24, 16], -30)];
        assert!(f.valid_relief([192, 131, 192]));
        assert!(!f.valid_relief([192, 130, 192]));
        f.heights[0] = 30;
        assert!(!f.valid_relief([192, 131, 192]));
        f.heights[0] = 100;
        f.relief[0] = patch([17, 16], 5);
        assert!(!f.valid_relief([192, 131, 192]));
        f.relief = vec![patch([184, 160], -3)];
        assert!(!f.valid_relief([256, 131, 256]));
        f.relief[0] = patch([183, 160], -3);
        assert!(!f.valid_relief([190, 131, 256]));
        assert!(f.valid_relief([192, 131, 192]));
        f.interpolated = false;
        assert!(!f.valid_relief([192, 131, 192]));
    }

    #[test]
    fn legacy_bytes_survive_and_local_edits_change_the_survey_identity() {
        let source = r#"(origin:(100,200),cell:10,size:(2,2),packed:"0646078708c80a0a")"#;
        let mut f: RangeHeightfield = ron::from_str(source).unwrap();
        assert_eq!(ron::to_string(&f).unwrap(), source);
        let mut scene = RangeLayout::from_ron(include_str!(
            "../../../data/asset-studio/fleet/meridian/scene.ron"
        ))
        .unwrap();
        scene.heightfield = Some(f.clone());
        let key = terrain_key(&scene);
        f.relief.push(patch([106, 206], -21));
        assert_eq!(f.height(110, 210), Some(109));
        assert_eq!(f.material(110, 210), Some(10));
        scene.heightfield = Some(f);
        assert_ne!(key, terrain_key(&scene));
        assert!(scene.validate().is_ok());
        let scene2 = RangeLayout::from_ron(&ron::to_string(&scene).unwrap()).unwrap();
        assert_eq!(terrain_key(&scene), terrain_key(&scene2));
        scene
            .heightfield
            .as_mut()
            .unwrap()
            .relief
            .push(patch([106, 206], 3));
        assert!(scene.validate().is_err());
    }
}
