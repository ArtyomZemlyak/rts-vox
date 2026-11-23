//! Derived broad phase shared by liquid displacement and granular contacts.
//! Giant boxes stay in a small fallback list instead of filling world bins.
//! Uses a single flat intrusive arena + query-only FxLookup (zero per-bin Vecs).
type BinLookup =
    fx::lookup::Lookup<[u32; 3], u32, std::hash::BuildHasherDefault<rustc_hash::FxHasher>>;

pub const TAG_BODY: u8 = 1;
pub const TAG_UNIT: u8 = 2;
pub const TAG_ALL: u8 = TAG_BODY | TAG_UNIT;

#[derive(Clone, Copy, Debug)]
pub struct Obstacle {
    pub min: [i64; 3],
    pub max: [i64; 3],
}
impl Obstacle {
    #[inline]
    fn contains(self, p: [u32; 3]) -> bool {
        (0..3).all(|a| i64::from(p[a]) >= self.min[a] && i64::from(p[a]) < self.max[a])
    }
}
pub struct Index {
    boxes: Vec<Obstacle>,
    tags: Vec<u8>,
    bins: BinLookup,
    /// Intrusive singly-linked bin lists: `(box_index, next_entry_or_max)`.
    entries: Vec<(u32, u32)>,
    wide: Vec<u32>,
}
impl Index {
    pub fn new(boxes: Vec<Obstacle>) -> Self {
        let tags = vec![TAG_ALL; boxes.len()];
        Self::new_tagged(boxes, tags)
    }
    pub fn new_tagged(boxes: Vec<Obstacle>, tags: Vec<u8>) -> Self {
        debug_assert_eq!(boxes.len(), tags.len());
        let mut out = Self {
            boxes,
            tags,
            bins: BinLookup::default(),
            entries: Vec::new(),
            wide: Vec::new(),
        };
        const MAX_CELL_COORD: i64 = (u32::MAX - 1) as i64;
        for (i, b) in out.boxes.iter().enumerate() {
            // `contains` only queries non-negative `[u32; 3]` coordinates.
            if (0..3).any(|a| b.max[a] <= 0 || b.min[a] >= b.max[a]) {
                continue;
            }
            if (0..3).any(|a| b.min[a] / 8 > MAX_CELL_COORD || (b.max[a] - 1) / 8 > MAX_CELL_COORD)
            {
                out.wide.push(i as u32);
                continue;
            }
            let lo = b.min.map(|v| (v.max(0) / 8) as u32);
            let hi = b.max.map(|v| ((v - 1) / 8) as u32);
            let count = (0..3)
                .map(|a| u64::from(hi[a] - lo[a] + 1))
                .fold(1u64, |v, n| v.saturating_mul(n));
            if count > 256 {
                out.wide.push(i as u32);
                continue;
            }
            for z in lo[2]..=hi[2] {
                for y in lo[1]..=hi[1] {
                    for x in lo[0]..=hi[0] {
                        let slot = out.entries.len() as u32;
                        let head = out.bins.entry([x, y, z]).or_insert(u32::MAX);
                        let prev = *head;
                        *head = slot;
                        out.entries.push((i as u32, prev));
                    }
                }
            }
        }
        out
    }
    #[inline]
    pub fn boxes(&self) -> &[Obstacle] {
        &self.boxes
    }
    #[inline]
    pub fn contains(&self, p: [u32; 3]) -> bool {
        self.contains_mask(p, TAG_ALL)
    }
    #[inline]
    pub fn contains_mask(&self, p: [u32; 3], mask: u8) -> bool {
        for &i in &self.wide {
            let idx = i as usize;
            if self.tags[idx] & mask != 0 && self.boxes[idx].contains(p) {
                return true;
            }
        }
        let Some(&mut_head) = self.bins.get(&[p[0] >> 3, p[1] >> 3, p[2] >> 3]) else {
            return false;
        };
        let mut cur = mut_head;
        while cur != u32::MAX {
            let (i, next) = self.entries[cur as usize];
            let idx = i as usize;
            if self.tags[idx] & mask != 0 && self.boxes[idx].contains(p) {
                return true;
            }
            cur = next;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flat_tagged_index_matches_naive_scan_with_negatives_and_wide_boxes() {
        let boxes = vec![
            Obstacle { min: [-12, -4, 0], max: [5, 9, 12] },
            Obstacle { min: [-20, 0, 0], max: [-1, 10, 10] },
            Obstacle { min: [10, 10, 10], max: [10, 12, 12] },
            Obstacle { min: [0, 0, 0], max: [120, 120, 120] }, // wide > 256 bins
            Obstacle { min: [16, 4, 24], max: [25, 11, 31] },
        ];
        let tags = vec![TAG_BODY, TAG_BODY, TAG_UNIT, TAG_UNIT, TAG_BODY];
        let index = Index::new_tagged(boxes.clone(), tags.clone());
        for z in [0, 11, 12, 24, 30, 31, 119, 120] {
            for y in [0, 4, 8, 9, 10, 11, 119, 120] {
                for x in [0, 4, 5, 16, 24, 25, 119, 120] {
                    let p = [x, y, z];
                    for mask in [TAG_BODY, TAG_UNIT, TAG_ALL] {
                        let expected = boxes
                            .iter()
                            .zip(&tags)
                            .any(|(b, &t)| (t & mask != 0) && b.contains(p));
                        assert_eq!(index.contains_mask(p, mask), expected, "p={p:?} mask={mask}");
                    }
                }
            }
        }
    }
}
