//! Deterministic 2D hull footprint grid and unbounded hull skip masks.
//! Derived per-phase broad phase only; exact rotated/voxel predicates stay authoritative.
use super::{FxLookup, Hull};
use fx::Fx;

const CELL_SHIFT: u32 = 5; // 32x32 world-unit cells (matches nav PAGE_SIDE).
const FAST_SIDE: i32 = 256; // Covers 0..8192 x 0..8192 (full 5120x4608 1-km battle map).
const FAST_WORDS: usize = (FAST_SIDE as usize * FAST_SIDE as usize) / 64; // 1024 words = 8 KiB.
const MAX_CELL_SPAN: i64 = 64;

/// Inline `u128` bitmask for `<= 128` hulls plus heap extension above `128`,
/// preventing silent self-collision when more than 128 live units exist.
#[derive(Clone, Default)]
pub(super) struct HullMask {
    inline: u128,
    extra: Vec<u64>,
}

impl HullMask {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            inline: 0,
            extra: Vec::new(),
        }
    }

    #[inline]
    pub fn full(len: usize) -> Self {
        if len == 0 {
            return Self::empty();
        }
        if len <= 128 {
            let inline = if len == 128 {
                u128::MAX
            } else {
                (1u128 << len) - 1
            };
            return Self {
                inline,
                extra: Vec::new(),
            };
        }
        let ext = len - 128;
        let full_words = ext / 64;
        let rem = ext % 64;
        let mut extra = vec![u64::MAX; full_words];
        if rem > 0 {
            extra.push((1u64 << rem) - 1);
        }
        Self {
            inline: u128::MAX,
            extra,
        }
    }

    #[inline]
    pub fn clear_bit(&mut self, index: usize) {
        if index < 128 {
            self.inline &= !(1u128 << index);
        } else {
            let ext = index - 128;
            if let Some(w) = self.extra.get_mut(ext / 64) {
                *w &= !(1u64 << (ext % 64));
            }
        }
    }

    #[inline]
    pub const fn from_u64(mask: u64) -> Self {
        Self {
            inline: mask as u128,
            extra: Vec::new(),
        }
    }

    #[cfg(test)]
    #[inline]
    pub const fn from_u128(mask: u128) -> Self {
        Self {
            inline: mask,
            extra: Vec::new(),
        }
    }

    #[inline]
    pub fn set(&mut self, index: usize) {
        if index < 128 {
            self.inline |= 1u128 << index;
        } else {
            let ext = index - 128;
            let word = ext / 64;
            if self.extra.len() <= word {
                self.extra.resize(word + 1, 0);
            }
            self.extra[word] |= 1u64 << (ext % 64);
        }
    }

    #[inline]
    pub fn contains(&self, index: usize) -> bool {
        if index < 128 {
            self.inline & (1u128 << index) != 0
        } else {
            let ext = index - 128;
            self.extra
                .get(ext / 64)
                .is_some_and(|&w| w & (1u64 << (ext % 64)) != 0)
        }
    }

    #[inline]
    pub fn for_each_set(&self, mut visit: impl FnMut(usize)) {
        let mut lo = self.inline as u64;
        while lo != 0 {
            let b = lo.trailing_zeros() as usize;
            visit(b);
            lo &= lo - 1;
        }
        let mut hi = (self.inline >> 64) as u64;
        while hi != 0 {
            let b = hi.trailing_zeros() as usize;
            visit(64 + b);
            hi &= hi - 1;
        }
        for (word_idx, &word) in self.extra.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                visit(128 + word_idx * 64 + b);
                bits &= bits - 1;
            }
        }
    }
}

/// Lightweight deterministic 2D spatial grid over `Hull::footprint_box`es.
/// Supports up to `65,534` indexed hulls; hulls beyond `u16::MAX - 1` or with
/// extreme/wrapping test coordinates fall into `unindexed` / `wide` safely.
pub(super) struct HullFootprintGrid {
    empty: bool,
    fast_bits: Vec<u64>,
    fast_ranges: FxLookup<u16, (u32, u16)>,
    oob_ranges: FxLookup<[i32; 2], (u32, u16)>,
    items: Vec<u16>,
    wide: Vec<u16>,
}

impl HullFootprintGrid {
    pub fn new(hulls: &[Hull<'_>], reach: &[([Fx; 2], [Fx; 2])]) -> Self {
        debug_assert_eq!(hulls.len(), reach.len());
        if hulls.is_empty() || hulls.len() > usize::from(u16::MAX - 1) {
            return Self {
                empty: hulls.is_empty(),
                fast_bits: Vec::new(),
                fast_ranges: FxLookup::default(),
                oob_ranges: FxLookup::default(),
                items: Vec::new(),
                wide: (0..hulls.len().min(usize::from(u16::MAX)))
                    .map(|i| i as u16)
                    .collect(),
            };
        }
        let mut fast_bits = vec![0u64; FAST_WORDS];
        let mut fast_lists: Vec<(u16, Vec<u16>)> = Vec::new();
        let mut fast_slot: FxLookup<u16, usize> = FxLookup::with_capacity(hulls.len() * 2);
        let mut oob_lists: Vec<([i32; 2], Vec<u16>)> = Vec::new();
        let mut oob_slot: FxLookup<[i32; 2], usize> = FxLookup::default();
        let mut wide = Vec::new();

        let safe_limit = 1i64 << 52;
        for (id, (h, &(b0, b1))) in hulls.iter().zip(reach).enumerate() {
            let id16 = id as u16;
            let safe = h.half.iter().all(|&v| v >= Fx::ZERO && v <= Fx::from_int(4096))
                && h.pos[0].raw().abs() <= safe_limit
                && h.pos[2].raw().abs() <= safe_limit
                && b0[0] <= b1[0]
                && b0[1] <= b1[1];
            if !safe {
                wide.push(id16);
                continue;
            }
            // Widen by 1 cell unit on both sides so `Fx::from_int(hi + 1) >= b0`
            // and `Fx::from_int(lo) <= b1` are conservatively covered.
            let x0 = ((b0[0].raw() >> 32) as i32).saturating_sub(1) >> CELL_SHIFT;
            let x1 = ((b1[0].raw() >> 32) as i32).saturating_add(1) >> CELL_SHIFT;
            let z0 = ((b0[1].raw() >> 32) as i32).saturating_sub(1) >> CELL_SHIFT;
            let z1 = ((b1[1].raw() >> 32) as i32).saturating_add(1) >> CELL_SHIFT;
            let span = (i64::from(x1) - i64::from(x0) + 1)
                .saturating_mul(i64::from(z1) - i64::from(z0) + 1);
            if span <= 0 || span > MAX_CELL_SPAN {
                wide.push(id16);
                continue;
            }
            for gz in z0..=z1 {
                for gx in x0..=x1 {
                    if (0..FAST_SIDE).contains(&gx) && (0..FAST_SIDE).contains(&gz) {
                        let flat = ((gz as usize) << 8) | (gx as usize);
                        fast_bits[flat >> 6] |= 1u64 << (flat & 63);
                        let key = flat as u16;
                        if let Some(&idx) = fast_slot.get(&key) {
                            fast_lists[idx].1.push(id16);
                        } else {
                            let idx = fast_lists.len();
                            fast_slot.insert(key, idx);
                            fast_lists.push((key, vec![id16]));
                        }
                    } else {
                        let key = [gx, gz];
                        if let Some(&idx) = oob_slot.get(&key) {
                            oob_lists[idx].1.push(id16);
                        } else {
                            let idx = oob_lists.len();
                            oob_slot.insert(key, idx);
                            oob_lists.push((key, vec![id16]));
                        }
                    }
                }
            }
        }

        let total_items: usize = fast_lists.iter().map(|(_, v)| v.len()).sum::<usize>()
            + oob_lists.iter().map(|(_, v)| v.len()).sum::<usize>();
        let mut items = Vec::with_capacity(total_items);
        let mut fast_ranges = FxLookup::with_capacity(fast_lists.len());
        for (key, list) in fast_lists {
            let start = items.len() as u32;
            let len = list.len() as u16;
            items.extend_from_slice(&list);
            fast_ranges.insert(key, (start, len));
        }
        let mut oob_ranges = FxLookup::with_capacity(oob_lists.len());
        for (key, list) in oob_lists {
            let start = items.len() as u32;
            let len = list.len() as u16;
            items.extend_from_slice(&list);
            oob_ranges.insert(key, (start, len));
        }

        Self {
            empty: false,
            fast_bits,
            fast_ranges,
            oob_ranges,
            items,
            wide,
        }
    }

    #[inline]
    fn cell_slice(&self, gx: i32, gz: i32) -> &[u16] {
        if (0..FAST_SIDE).contains(&gx) && (0..FAST_SIDE).contains(&gz) {
            let flat = ((gz as usize) << 8) | (gx as usize);
            if self.fast_bits[flat >> 6] & (1u64 << (flat & 63)) == 0 {
                return &[];
            }
            let &(start, len) = self
                .fast_ranges
                .get(&(flat as u16))
                .expect("occupied fast hull cell");
            &self.items[start as usize..start as usize + usize::from(len)]
        } else if let Some(&(start, len)) = self.oob_ranges.get(&[gx, gz]) {
            &self.items[start as usize..start as usize + usize::from(len)]
        } else {
            &[]
        }
    }

    /// Candidate hull indices (in strictly ascending order) whose `footprint_box`
    /// may contain point `(px, pz)`.
    #[inline]
    pub fn point_candidates<'a>(
        &'a self,
        px: Fx,
        pz: Fx,
        scratch: &'a mut Vec<u16>,
    ) -> &'a [u16] {
        if self.empty {
            return &[];
        }
        let gx = ((px.raw() >> 32) as i32) >> CELL_SHIFT;
        let gz = ((pz.raw() >> 32) as i32) >> CELL_SHIFT;
        let cell = self.cell_slice(gx, gz);
        if self.wide.is_empty() {
            return cell;
        }
        if cell.is_empty() {
            return &self.wide;
        }
        scratch.clear();
        scratch.extend_from_slice(cell);
        scratch.extend_from_slice(&self.wide);
        scratch.sort_unstable();
        scratch.dedup();
        scratch.as_slice()
    }

    /// Candidate hull indices (in strictly ascending order) whose `footprint_box`
    /// may satisfy `Fx::from_int(lo[a]) <= b1[a] && Fx::from_int(hi[a] + 1) >= b0[a]`.
    #[inline]
    pub fn box_candidates<'a>(
        &'a self,
        lo: [i32; 2],
        hi: [i32; 2],
        scratch: &'a mut Vec<u16>,
    ) -> &'a [u16] {
        if self.empty || lo[0] > hi[0] || lo[1] > hi[1] {
            return &[];
        }
        // Extreme coordinates where `Fx::from_int(hi + 1)` can saturate/wrap
        // are conservatively unioned with all hulls.
        let extreme = lo
            .iter()
            .chain(&hi)
            .any(|&v| !(i32::MIN / 2..=i32::MAX / 2).contains(&v));
        if extreme {
            scratch.clear();
            for (_, &(start, len)) in self.fast_ranges.sorted_entries() {
                scratch.extend_from_slice(&self.items[start as usize..start as usize + usize::from(len)]);
            }
            for (_, &(start, len)) in self.oob_ranges.sorted_entries() {
                scratch.extend_from_slice(&self.items[start as usize..start as usize + usize::from(len)]);
            }
            scratch.extend_from_slice(&self.wide);
            scratch.sort_unstable();
            scratch.dedup();
            return scratch.as_slice();
        }
        let gx0 = lo[0] >> CELL_SHIFT;
        let gx1 = hi[0] >> CELL_SHIFT;
        let gz0 = lo[1] >> CELL_SHIFT;
        let gz1 = hi[1] >> CELL_SHIFT;
        if gx0 == gx1 && gz0 == gz1 {
            let cell = self.cell_slice(gx0, gz0);
            if self.wide.is_empty() {
                return cell;
            }
            if cell.is_empty() {
                return &self.wide;
            }
            scratch.clear();
            scratch.extend_from_slice(cell);
            scratch.extend_from_slice(&self.wide);
            scratch.sort_unstable();
            scratch.dedup();
            return scratch.as_slice();
        }
        let span = (i64::from(gx1) - i64::from(gx0) + 1)
            .saturating_mul(i64::from(gz1) - i64::from(gz0) + 1);
        scratch.clear();
        if span > MAX_CELL_SPAN {
            for (_, &(start, len)) in self.fast_ranges.sorted_entries() {
                scratch.extend_from_slice(&self.items[start as usize..start as usize + usize::from(len)]);
            }
            for (_, &(start, len)) in self.oob_ranges.sorted_entries() {
                scratch.extend_from_slice(&self.items[start as usize..start as usize + usize::from(len)]);
            }
            scratch.extend_from_slice(&self.wide);
            scratch.sort_unstable();
            scratch.dedup();
            return scratch.as_slice();
        }
        for gz in gz0..=gz1 {
            for gx in gx0..=gx1 {
                scratch.extend_from_slice(self.cell_slice(gx, gz));
            }
        }
        if !self.wide.is_empty() {
            scratch.extend_from_slice(&self.wide);
        }
        if scratch.len() > 1 {
            scratch.sort_unstable();
            scratch.dedup();
        }
        scratch.as_slice()
    }
}
