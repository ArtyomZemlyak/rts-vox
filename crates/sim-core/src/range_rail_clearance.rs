//! The mining tool and the moving camera both query a horizontal column,
//! regardless of the grade of the track. A point query must not walk every
//! bridge, tunnel and rail section on the map. Rebuild with the rail caches
//! and share immutably with a published frame. No save or network data.
use super::{RailEdge, RailSection};

use std::collections::BTreeMap;

pub(crate) const PAD: i32 = 32;
const CELL: i32 = 256;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Footprint {
    pub lo: [i32; 2],
    pub hi: [i32; 2],
    allied: bool,
}

impl Footprint {
    fn contains(&self, x: i32, z: i32) -> bool {
        self.lo[0] <= x && self.hi[0] >= x && self.lo[1] <= z && self.hi[1] >= z
    }
}

#[derive(Default, Debug)]
pub(crate) struct Index {
    // The survey compares its previous list in section order, including
    // tracks crossing from a neighbouring cell. No duplicate footprints.
    bounds: Vec<Footprint>,
    bins: BTreeMap<[i32; 2], Vec<usize>>,
}

impl Index {
    pub(crate) fn build(sections: &[Option<RailSection>], edges: &[Option<RailEdge>]) -> Self {
        let mut index = Self::default();
        for sec in sections.iter().flatten() {
            if let Some(Some(edge)) = edges.get(usize::from(sec.edge)) {
                index.add(
                    [sec.bbox_min[0], sec.bbox_min[2]],
                    [sec.bbox_max[0], sec.bbox_max[2]],
                    edge.allied,
                );
            }
        }
        index
    }

    fn add(&mut self, min: [i32; 2], max: [i32; 2], allied: bool) {
        let lo = min.map(|v| v.saturating_sub(PAD));
        let hi = max.map(|v| v.saturating_add(PAD));
        let id = self.bounds.len();
        self.bounds.push(Footprint { lo, hi, allied });
        for z in lo[1].div_euclid(CELL)..=hi[1].div_euclid(CELL) {
            for x in lo[0].div_euclid(CELL)..=hi[0].div_euclid(CELL) {
                self.bins.entry([x, z]).or_default().push(id);
            }
        }
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = Footprint> + '_ {
        self.bounds.iter().copied()
    }

    pub(crate) fn protects(&self, x: i32, z: i32, side: Option<bool>) -> bool {
        let key = [x.div_euclid(CELL), z.div_euclid(CELL)];
        self.bins.get(&key).is_some_and(|ids| {
            ids.iter().any(|&i| {
                let b = &self.bounds[i];
                side.is_none_or(|s| b.allied == s) && b.contains(x, z)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_track_index_matches_section_sweep_for_overlaps_and_edge_cells() {
        let mut index = Index::default();
        for i in 0..127 {
            let at = [i * 121 % 4457 - 67, i * 843 % 3680 - 21];
            index.add(
                at,
                [at[0] + 30 + i % 7 * 41, at[1] + 13 + 40 * (i % 9)],
                i % 2 == 0,
            );
        }
        assert_eq!(index.entries().count(), 127);
        for b in index.entries() {
            for x in [b.lo[0] - 1, b.lo[0], b.hi[0], b.hi[0] + 1, 0, 256, 511] {
                for z in [b.lo[1] - 1, b.lo[1], b.hi[1], b.hi[1] + 1, -1, 0, 512] {
                    for side in [None, Some(true), Some(false)] {
                        let expect = index
                            .entries()
                            .any(|f| f.contains(x, z) && side.is_none_or(|s| f.allied == s));
                        assert_eq!(index.protects(x, z, side), expect, "{x} {z} {side:?}");
                    }
                }
            }
        }
    }
}
