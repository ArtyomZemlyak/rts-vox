//! The mining tool and the moving camera both query a horizontal column,
//! regardless of the grade of the track. A point query must not walk every
//! bridge, tunnel and rail section on the map. Rebuild with the rail caches
//! and share immutably with a published frame. No save or network data.
use super::{RailEdge, RailSection, SectionKind};

use std::collections::BTreeMap;

pub(crate) const PAD: i32 = 32;
const CELL: i32 = 256;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Footprint {
    pub lo: [i32; 2],
    pub hi: [i32; 2],
    allied: bool,
    slot: usize,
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
    passages: Vec<usize>,
    bins: BTreeMap<[i32; 2], Vec<usize>>,
}

impl Index {
    pub(crate) fn build(sections: &[Option<RailSection>], edges: &[Option<RailEdge>]) -> Self {
        let mut index = Self::default();
        for (slot, section) in sections.iter().enumerate() {
            let Some(sec) = section else { continue };
            if let Some(Some(edge)) = edges.get(usize::from(sec.edge)) {
                index.add_section(slot, sec, edge.allied);
            }
        }
        index
    }

    fn add_section(&mut self, slot: usize, sec: &RailSection, allied: bool) {
        if matches!(sec.kind, SectionKind::Bridge | SectionKind::Tunnel) {
            self.passages.push(self.bounds.len());
        }
        self.add(
            [sec.bbox_min[0], sec.bbox_min[2]],
            [sec.bbox_max[0], sec.bbox_max[2]],
            allied,
            slot,
        );
    }

    fn add(&mut self, min: [i32; 2], max: [i32; 2], allied: bool, slot: usize) {
        let lo = min.map(|v| v.saturating_sub(PAD));
        let hi = max.map(|v| v.saturating_add(PAD));
        let id = self.bounds.len();
        self.bounds.push(Footprint {
            lo,
            hi,
            allied,
            slot,
        });
        for z in lo[1].div_euclid(CELL)..=hi[1].div_euclid(CELL) {
            for x in lo[0].div_euclid(CELL)..=hi[0].div_euclid(CELL) {
                self.bins.entry([x, z]).or_default().push(id);
            }
        }
    }

    /// Share the immutable section geometry with the mining tool. The
    /// horizontal box includes the pending destination (even between ticks).
    /// Read the live integrity of the section so a collapsed bridge stops
    /// providing an alternate floor without rebuilding any spatial data.
    pub(crate) fn has_passage(
        &self,
        sections: &[Option<RailSection>],
        [x, y, z]: [i32; 3],
        dest: Option<[i32; 2]>,
    ) -> bool {
        if self.passages.is_empty() {
            return false;
        }
        let [gx, gz] = dest.unwrap_or([x, z]);
        // Section boxes in this index already include the excavation pad.
        const EXTRA: i32 = 120 - PAD;
        let lo = [x.min(gx), z.min(gz)].map(|v| v.saturating_sub(EXTRA));
        let hi = [x.max(gx), z.max(gz)].map(|v| v.saturating_add(EXTRA));
        let usable = |&id: &usize| {
            let b = &self.bounds[id];
            if b.lo[0] > hi[0] || b.lo[1] > hi[1] || b.hi[0] < lo[0] || b.hi[1] < lo[1] {
                return false;
            }
            let Some(Some(s)) = sections.get(b.slot) else {
                return false;
            };
            s.state.passable()
                && match s.kind {
                    SectionKind::Bridge => y < s.bbox_min[1],
                    SectionKind::Tunnel => y >= s.bbox_min[1] - 12 && y < s.bbox_max[1],
                    _ => false,
                }
        };
        let [x0, z0] = lo.map(|v| v.div_euclid(CELL));
        let [x1, z1] = hi.map(|v| v.div_euclid(CELL));
        // Long diagonal routes may cover the whole map. Visit the shorter
        // linear list there, and also bound work for off-map orders.
        if i64::from(x1 - x0 + 1) * i64::from(z1 - z0 + 1) >= self.passages.len() as i64 {
            return self.passages.iter().any(usable);
        }
        (z0..=z1).any(|j| {
            (x0..=x1).any(|i| {
                self.bins
                    .get(&[i, j])
                    .is_some_and(|ids| ids.iter().any(usable))
            })
        })
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = Footprint> + '_ {
        self.bounds.iter().copied()
    }

    pub(crate) fn sections_near(&self, x: i32, z: i32) -> impl Iterator<Item = usize> + '_ {
        let key = [x.div_euclid(CELL), z.div_euclid(CELL)];
        self.bins.get(&key).into_iter().flatten().filter_map(move |&i| {
            let b = &self.bounds[i];
            b.contains(x, z).then_some(b.slot)
        })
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
    fn route_boxes_match_passage_sweep_in_both_directions_across_damage() {
        use super::super::SectionState::{Broken, Damaged, Flooded, Operational, Planned};
        let mut sections = vec![None];
        let mut index = Index::default();
        for n in 0..79 {
            let x = n * 117 + 160;
            let z = n * 499 % 1200 + 300;
            let kind = [
                SectionKind::Surface,
                SectionKind::Bridge,
                SectionKind::Tunnel,
            ][n as usize % 3];
            let slot = sections.len();
            let sec = RailSection {
                edge: 0,
                s0: fx::Fx::ZERO,
                s1: fx::Fx::from_int(160),
                lanes: 1,
                kind,
                state: [Operational, Damaged, Flooded, Broken, Planned][n as usize % 5],
                bbox_min: [x, 50, z],
                bbox_max: [x + 159, 87, z + 42],
                target_cells: 0,
                placed_cells: 0,
                intact_cells: 0,
                paid_matter: 0,
                total_cost: 0,
                water_depth: 0,
                trench_depth: 0,
                has_roof: kind == SectionKind::Tunnel,
                build_cursor: 0,
            };
            index.add_section(slot, &sec, n % 2 == 0);
            sections.push(Some(sec));
            if n % 7 == 0 {
                sections.push(None);
            }
        }
        for after in [false, true] {
            if after {
                for s in sections.iter_mut().flatten() {
                    s.state = if s.state.passable() {
                        Broken
                    } else {
                        Operational
                    };
                }
            }
            for b in index.entries() {
                let x = b.lo[0] + PAD;
                let z = b.lo[1] + PAD;
                for u in [x - 121, x - 120, x, x + 279, x + 280] {
                    for y in [37, 38, 49, 50, 86, 87] {
                        for dest in [
                            None,
                            Some([u, z + 56]),
                            Some([1, 2000]),
                            Some([i32::MAX, i32::MIN]),
                        ] {
                            let [v, w] = dest.unwrap_or([u, z]);
                            let expected = sections.iter().flatten().any(|s| {
                                let below = match s.kind {
                                    SectionKind::Bridge => y < s.bbox_min[1],
                                    SectionKind::Tunnel => {
                                        y >= s.bbox_min[1] - 12 && y < s.bbox_max[1]
                                    }
                                    _ => false,
                                };
                                below
                                    && matches!(s.state, Operational | Damaged | Flooded)
                                    && u.max(v) >= s.bbox_min[0] - 120
                                    && u.min(v) <= s.bbox_max[0] + 120
                                    && z.max(w) >= s.bbox_min[2] - 120
                                    && z.min(w) <= s.bbox_max[2] + 120
                            });
                            assert_eq!(index.has_passage(&sections, [u, y, z], dest), expected);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn padded_track_index_matches_section_sweep_for_overlaps_and_edge_cells() {
        let mut index = Index::default();
        for i in 0..127 {
            let at = [i * 121 % 4457 - 67, i * 843 % 3680 - 21];
            index.add(
                at,
                [at[0] + 30 + i % 7 * 41, at[1] + 13 + 40 * (i % 9)],
                i % 2 == 0,
                i as usize,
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
