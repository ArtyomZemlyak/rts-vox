//! World-space coverage of tree meshes. The two bits are independent:
//! glass may have the leaf palette index and timber walls the trunk index.
//! The collision grid, unit occupancy and unmodified tree voxels stay intact.
use super::distant;
use std::sync::Arc;

pub(super) const BASE: usize = crate::world_props::damage::BASE + crate::world_props::damage::CAP;
pub(super) const WORDS: usize = 3 + (distant::MAX_SIDE as usize).pow(2) / 16;

/// Same 40 cm cell as the overview on a kilometre map. Three header
/// words give the shift, width and height. Zero shift means no replacements.
#[derive(Clone, Default)]
pub struct CanopyGrid(Arc<Vec<u32>>);

impl CanopyGrid {
    pub fn new(size: [u32; 3]) -> Self {
        let mut shift = 2;
        while size[0].max(size[2]).div_ceil(1 << shift) > distant::MAX_SIDE {
            shift += 1;
        }
        let w = size[0].div_ceil(1 << shift);
        let h = size[2].div_ceil(1 << shift);
        let mut words = vec![0; 3 + (w * h).div_ceil(16) as usize];
        words[..3].copy_from_slice(&[shift, w, h]);
        Self(Arc::new(words))
    }

    /// The bounds are half-open in physical world coordinates. Authored
    /// walls and glazing are subtracted after the forest is marked. At
    /// overlaps, preserve the solid even if it shares a cell with a tree.
    pub fn paint(&mut self, lo: [i32; 2], hi: [i32; 2], material: u16, covered: bool) {
        if !matches!(material, 4 | 5) || self.0.is_empty() || lo[0] >= hi[0] || lo[1] >= hi[1] {
            return;
        }
        let words = Arc::make_mut(&mut self.0);
        let (shift, w, h) = (words[0], words[1], words[2]);
        let [x0, z0] = lo.map(|v| (v.max(0) as u32) >> shift);
        let [x1, z1] = hi.map(|v| (v.max(0) as u32).div_ceil(1 << shift));
        for z in z0..z1.min(h) {
            for x in x0..x1.min(w) {
                let idx = x + w * z;
                let bit = 1u32 << (2 * (idx & 15) + u32::from(material - 4));
                let dst = &mut words[3 + (idx >> 4) as usize];
                if covered {
                    *dst |= bit;
                } else {
                    *dst &= !bit;
                }
            }
        }
    }

    pub(super) fn same_upload(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || (self.0.is_empty() && other.0.is_empty())
    }

    pub(super) fn upload(&self) -> &[u32] {
        if self.0.is_empty() {
            &[0; 3]
        } else {
            &self.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canopy_blocks_only_its_material_and_has_no_wrap() {
        let mut grid = CanopyGrid::new([67, 400, 40]);
        grid.paint([-7, -3], [68, 23], 4, true);
        grid.paint([60, 0], [65, 12], 5, true);
        let saved = grid.clone();
        grid.paint([60, 0], [64, 4], 4, false);
        let at = |g: &CanopyGrid, i: usize| (g.upload()[3 + i / 16] >> (2 * (i % 16))) & 3;
        assert_eq!(at(&grid, 0), 1);
        assert_eq!(at(&grid, 15), 2);
        assert_eq!(at(&grid, 16), 3);
        assert_eq!(at(&grid, 17), 1);
        assert_eq!(at(&grid, 17 * 6), 0);
        assert_eq!(at(&saved, 15), 3);
        assert!(!saved.same_upload(&grid));
        assert!(saved.same_upload(&saved.clone()));
        assert!(CanopyGrid::new([65535, 1024, 65535]).upload().len() <= WORDS);
        assert_eq!(CanopyGrid::default().upload(), [0; 3]);
    }

    #[test]
    fn relief_visibility_matches_camera_and_sun_queries() {
        let draw = include_str!("../terrain_common.wgsl");
        let fit = include_str!("../terrain_relief.wgsl");
        let function = |s: &'static str| {
            s.split_once("fn canopy_cell(")
                .unwrap()
                .1
                .split_once("\n}")
                .unwrap()
                .0
        };
        assert_eq!(function(draw), function(fit));
        assert!(function(draw).contains(&format!("let base={}u;", BASE)));
    }
}
