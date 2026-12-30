//! Sparse spatial ownership for network draw and ray pages. Always partition
//! the same live IDs, independently of camera, materials, history or traffic.
//! A batch number is only a reusable ECS handle. Its old membership must
//! never imply that the old geometry is still valid.
use super::{Cell, Mark, Page, PATCH};
use std::collections::BinaryHeap;

// Interleave all 32 signed bits of each coordinate, in world space. This
// does not scale allocations with map dimensions or clip tall galleries.
#[derive(Clone, Copy, PartialOrd, Ord, PartialEq, Eq)]
struct Entry {
    hi: u32,
    lo: u64,
    id: u32,
}

impl Entry {
    fn new(id: usize, at: Cell) -> Self {
        // Two 16-bit halves fit 48 bits each. Keep the sort record at
        // 16 bytes including the original ID, even on a 64-bit target.
        fn spread(n: u32) -> u64 {
            let mut v = u64::from(n & 0xffff);
            v = (v | v << 16) & 0x001f_0000_ff00_00ff;
            v = (v | v << 8) & 0x100f_00f0_0f00_f00f;
            v = (v | v << 4) & 0x10c3_0c30_c30c_30c3;
            (v | v << 2) & 0x1249_2492_4924_9249
        }
        let [x, y, z] = at.map(|n| (n as u32) ^ 0x8000_0000);
        let low = spread(x) | spread(z) << 1 | spread(y) << 2;
        let high = spread(x >> 16) | spread(z >> 16) << 1 | spread(y >> 16) << 2;
        Self {
            hi: (high >> 16) as u32,
            lo: high << 48 | low,
            id: id as u32,
        }
    }

    fn key(self) -> u128 {
        u128::from(self.hi) << 64 | u128::from(self.lo)
    }
}

#[derive(Default)]
pub(super) struct Layout {
    ordered: Vec<Entry>,
    scratch: Vec<Entry>,
    arrivals: Vec<Entry>,
    relocated: Vec<bool>,
    changed: bool,
    limit: usize,
    queue: BinaryHeap<(usize, usize)>,
    owners: Vec<usize>,
    occupied: Vec<bool>,
    votes: Vec<(usize, usize)>,
    unassigned: Vec<(usize, usize)>,
}

impl Layout {
    pub(super) fn begin(&mut self, count: usize) {
        self.arrivals.clear();
        self.relocated.clear();
        self.changed = self.owners.len() != count;
    }

    pub(super) fn observe(&mut self, id: usize, old: Mark, new: Mark) {
        let moved = old.at != new.at || (old.flags ^ new.flags) & 0x80 != 0;
        self.relocated.push(moved);
        if moved {
            self.changed = true;
            if let Some(was) = self.owners.get_mut(id) {
                *was = usize::MAX;
            }
            if new.flags & 0x80 != 0 {
                self.arrivals.push(Entry::new(id, new.at));
            }
        }
    }

    fn order(&mut self) {
        // Only sort new and relocated owners. A cut also drops the old
        // owner if its ID was immediately recycled on a distant terrace.
        self.arrivals.sort_unstable();
        self.scratch.clear();
        self.scratch
            .reserve(self.ordered.len().max(self.arrivals.len()));
        let mut arrivals = &self.arrivals[..];
        for &prior in &self.ordered {
            if self.relocated.get(prior.id as usize) != Some(&false) {
                continue;
            }
            while let Some(first) = arrivals.first().filter(|&&v| v < prior) {
                self.scratch.push(*first);
                arrivals = &arrivals[1..];
            }
            self.scratch.push(prior);
        }
        self.scratch.extend_from_slice(arrivals);
        std::mem::swap(&mut self.scratch, &mut self.ordered);
    }

    pub(super) fn finish(&mut self, pages: &mut [Page], limit: usize) {
        if !self.changed && self.limit == limit {
            return;
        }
        self.limit = limit;
        self.order();
        self.owners.resize(self.relocated.len(), usize::MAX);
        self.occupied.clear();
        self.occupied.resize(pages.len(), false);
        self.votes.clear();
        self.votes.resize(pages.len(), (0, 0));
        self.unassigned.clear();
        for page in &mut *pages {
            page.next.clear();
        }
        self.queue.clear();
        if self.ordered.is_empty() {
            return;
        }
        self.queue.push((self.ordered.len(), 0));
        while self.queue.len() < limit {
            let &(size, start) = self.queue.peek().unwrap();
            if size <= PATCH {
                break;
            }
            self.queue.pop();
            let span = &self.ordered[start..start + size];
            let a = span[0].key();
            let b = span[size - 1].key();
            let left = if a == b {
                // Coincident coordinates are still distinct owners.
                size / 2
            } else {
                // Split the largest remaining region along a fixed spatial
                // plane. Births at the boundary never renumber later tiles.
                let bit = 1u128 << (127 - (a ^ b).leading_zeros());
                span.partition_point(|entry| entry.key() & bit == 0)
            };
            debug_assert!((1..size).contains(&left));
            self.queue.push((left, start));
            self.queue.push((size - left, start + left));
        }

        // Keep a retained handle when possible. Prefer a continuing owner
        // over a recycled slot. Give unmatched regions the remaining slots
        // only after all continuing regions have reclaimed theirs.
        while let Some((size, start)) = self.queue.pop() {
            let group = &self.ordered[start..start + size];
            // On a merge keep the page with most surviving spans. The
            // first Morton sample can be a one-node outlier. Each disjoint
            // group has a distinct start, so reuse the tally without a clear.
            let mut old = None;
            let mut best = 0;
            for entry in group {
                let p = self.owners[entry.id as usize];
                if self.occupied.get(p) != Some(&false) {
                    continue;
                }
                let (stamp, count) = &mut self.votes[p];
                if *stamp != start + 1 {
                    *stamp = start + 1;
                    *count = 0;
                }
                *count += 1;
                if *count > best {
                    best = *count;
                    old = Some(p);
                }
            }
            if let Some(p) = old {
                self.occupied[p] = true;
                for entry in group {
                    self.owners[entry.id as usize] = p;
                }
            } else {
                self.unassigned.push((size, start));
            }
        }
        let mut free = self.occupied.iter().enumerate().filter(|(_, used)| !**used);
        for &(size, start) in &self.unassigned {
            let (p, _) = free.next().unwrap();
            for entry in &self.ordered[start..start + size] {
                self.owners[entry.id as usize] = p;
            }
        }

        // Draw in simulation ID order within each local region. Old and new
        // membership are separate until draw() has finished copying spans.
        for (id, &page) in self.owners.iter().enumerate() {
            if page != usize::MAX {
                pages[page].next.push(id as u32);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mycelium_cells_keep_the_larger_page_when_a_region_shrinks() {
        let mut cells = Layout::default();
        let mut pages = [Page::default(), Page::default()];
        let mut marks = vec![Mark::default(); PATCH + 1];
        for limit in [2, 1] {
            cells.begin(marks.len());
            for (id, mark) in marks.iter_mut().enumerate() {
                let at = if id == 0 { 0 } else { 1024 + id as i32 };
                let live = limit == 2 || id < PATCH;
                let new = Mark {
                    at: [at, 0, 0],
                    flags: if live { 0x80 } else { 0 },
                    ..Mark::default()
                };
                cells.observe(id, *mark, new);
                *mark = new;
            }
            cells.finish(&mut pages, limit);
            assert_eq!(pages[0].next.len(), PATCH);
            if limit == 2 {
                assert_eq!(pages[1].next, [0]);
            } else {
                assert!(pages[1].next.is_empty());
                assert_eq!(pages[0].next, (0..PATCH as u32).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn mycelium_cells_use_all_world_bits_and_only_occupied_regions() {
        for bit in 0..32 {
            for (axis, offset) in [(0, 0), (2, 1), (1, 2)] {
                let mut at = [i32::MIN; 3];
                at[axis] ^= 1i32 << bit;
                assert_eq!(Entry::new(0, at).key(), 1u128 << (bit * 3 + offset));
            }
        }
        let mut cells = Layout::default();
        let mut pages: Vec<_> = (0..3).map(|_| Page::default()).collect();
        let count = 3 * PATCH;
        let mut marks = vec![Mark::default(); count];
        for shrink in [false, true, false] {
            cells.begin(count);
            for (i, old) in marks.iter_mut().enumerate() {
                let at = match i % 3 {
                    0 => [i32::MIN + i as i32, 0, 0],
                    1 => [i32::MAX - i as i32, 0, 0],
                    _ => [0, i32::MAX - i as i32, 0],
                };
                let new = if shrink && i % 3 == 2 {
                    Mark::default()
                } else {
                    Mark {
                        at,
                        flags: 0x80,
                        ..Mark::default()
                    }
                };
                cells.observe(i, *old, new);
                *old = new;
            }
            let regions = if shrink { 2 } else { 3 };
            cells.finish(&mut pages, regions);
            assert_eq!(pages.iter().filter(|p| !p.next.is_empty()).count(), regions);
            assert_eq!(cells.ordered.len(), PATCH * regions);
            for page in &pages {
                if let Some(&id) = page.next.first() {
                    assert_eq!(page.next.len(), PATCH);
                    assert!(page.next.iter().all(|&i| i % 3 == id % 3));
                }
            }
        }
    }
}
