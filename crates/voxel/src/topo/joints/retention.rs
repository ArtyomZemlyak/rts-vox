//! Pure-occupancy thresholded intra-grid load-bearing seams.
//!
//! Each thresholded seam (`min_live_pins > 1`) is evaluated strictly from
//! `UnitVol` occupancy without persistent state. When `0 < live < min_live_pins`,
//! only child-side fastener studs that currently have at least one live parent
//! pin are isolated (retaining their seam pin face(s) while blocking every
//! other open incident face). Studs without a live parent pin remain physically
//! linked to the child member; once zero live pins remain, the seam adds no
//! stops so the entire child detaches together.

use std::collections::{BTreeMap, BTreeSet};

use super::Joints;
use crate::impact::Cell;
use crate::topo::unit::UnitVol;

#[derive(Clone, Debug)]
struct StudWord {
    word: u32,
    // Seam pin masks per axis (0=X, 1=Y, 2=Z) indexed by stud bit in `word`:
    // `pin_neg[a]` has a parent endpoint at `stud - e_a`, `pin_pos[a]` at `stud + e_a`.
    pin_neg: [u64; 3],
    pin_pos: [u64; 3],
    // Open non-seam incident face masks per axis indexed by stud bit in `word`:
    // `stop_neg[a]` blocks `(stud - e_a, stud)`, `stop_pos[a]` blocks `(stud, stud + e_a)`.
    stop_neg: [u64; 3],
    stop_pos: [u64; 3],
}

impl StudWord {
    fn new(word: u32) -> Self {
        Self {
            word,
            pin_neg: [0; 3],
            pin_pos: [0; 3],
            stop_neg: [0; 3],
            stop_pos: [0; 3],
        }
    }

    #[inline]
    fn engaged_mask(&self, cols: &[u64], words: usize, plane: usize) -> u64 {
        let w = self.word as usize;
        let cur = cols[w];
        if cur == 0 {
            return 0;
        }
        let mut engaged = 0u64;
        if self.pin_neg[0] != 0 {
            let p = (cur << 1)
                | if self.pin_neg[0] & 1 != 0 {
                    cols[w - 1] >> 63
                } else {
                    0
                };
            engaged |= p & self.pin_neg[0];
        }
        if self.pin_pos[0] != 0 {
            let p = (cur >> 1)
                | if self.pin_pos[0] >> 63 != 0 {
                    cols[w + 1] << 63
                } else {
                    0
                };
            engaged |= p & self.pin_pos[0];
        }
        if self.pin_neg[1] != 0 {
            engaged |= cols[w - words] & self.pin_neg[1];
        }
        if self.pin_pos[1] != 0 {
            engaged |= cols[w + words] & self.pin_pos[1];
        }
        if self.pin_neg[2] != 0 {
            engaged |= cols[w - plane] & self.pin_neg[2];
        }
        if self.pin_pos[2] != 0 {
            engaged |= cols[w + plane] & self.pin_pos[2];
        }
        engaged & cur
    }
}

#[inline(always)]
fn set_stop(extra: &mut [Vec<u64>; 3], dirty: &mut Vec<(u8, u32)>, axis: usize, w: u32, mask: u64) {
    let slot = &mut extra[axis][w as usize];
    if *slot == 0 {
        dirty.push((axis as u8, w));
    }
    *slot |= mask;
}

#[derive(Clone, Debug)]
pub(super) struct SeamRule {
    min_pins: u16,
    // X-axis pins grouped by smaller-endpoint word. Bit 63 denotes a cross-word
    // pin bridging `(w, bit 63)` to `(w + 1, bit 0)`.
    x_pins: Vec<(u32, u64)>,
    // Y- and Z-axis pins grouped by `(lo_word, hi_word)`.
    yz_pins: Vec<(u32, u32, u64)>,
    // Per-stud-word pin and open non-seam stop masks, sorted by `word`.
    stud_words: Vec<StudWord>,
}

impl SeamRule {
    #[inline]
    fn is_weak(&self, cols: &[u64]) -> bool {
        let mut live = 0u32;
        for &(w, mask) in &self.x_pins {
            let idx = w as usize;
            let cur = cols[idx];
            let shifted = (cur >> 1)
                | if mask >> 63 != 0 {
                    cols[idx + 1] << 63
                } else {
                    0
                };
            live += (cur & shifted & mask).count_ones();
        }
        for &(wa, wb, mask) in &self.yz_pins {
            live += (cols[wa as usize] & cols[wb as usize] & mask).count_ones();
        }
        live > 0 && live < u32::from(self.min_pins)
    }

    #[inline]
    fn stops_face_conservative(
        &self,
        axis: usize,
        w_lo: u32,
        bit_lo: u64,
        w_hi: u32,
        bit_hi: u64,
    ) -> bool {
        if w_lo == w_hi {
            return match self.stud_words.binary_search_by_key(&w_lo, |e| e.word) {
                Ok(i) => {
                    let e = &self.stud_words[i];
                    (e.stop_pos[axis] & bit_lo) != 0 || (e.stop_neg[axis] & bit_hi) != 0
                }
                Err(_) => false,
            };
        }
        if let Ok(i) = self.stud_words.binary_search_by_key(&w_lo, |e| e.word) {
            if (self.stud_words[i].stop_pos[axis] & bit_lo) != 0 {
                return true;
            }
        }
        if let Ok(i) = self.stud_words.binary_search_by_key(&w_hi, |e| e.word) {
            if (self.stud_words[i].stop_neg[axis] & bit_hi) != 0 {
                return true;
            }
        }
        false
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn stops_face_in(
        &self,
        cols: &[u64],
        words: usize,
        plane: usize,
        axis: usize,
        w_lo: u32,
        bit_lo: u64,
        w_hi: u32,
        bit_hi: u64,
    ) -> bool {
        if w_lo == w_hi {
            return match self.stud_words.binary_search_by_key(&w_lo, |e| e.word) {
                Ok(i) => {
                    let e = &self.stud_words[i];
                    let check_lo = (e.stop_pos[axis] & bit_lo) != 0;
                    let check_hi = (e.stop_neg[axis] & bit_hi) != 0;
                    if !check_lo && !check_hi {
                        return false;
                    }
                    let engaged = e.engaged_mask(cols, words, plane);
                    (check_lo && (engaged & bit_lo) != 0) || (check_hi && (engaged & bit_hi) != 0)
                }
                Err(_) => false,
            };
        }
        if let Ok(i) = self.stud_words.binary_search_by_key(&w_lo, |e| e.word) {
            let e = &self.stud_words[i];
            if (e.stop_pos[axis] & bit_lo) != 0
                && (e.engaged_mask(cols, words, plane) & bit_lo) != 0
            {
                return true;
            }
        }
        if let Ok(i) = self.stud_words.binary_search_by_key(&w_hi, |e| e.word) {
            let e = &self.stud_words[i];
            if (e.stop_neg[axis] & bit_hi) != 0
                && (e.engaged_mask(cols, words, plane) & bit_hi) != 0
            {
                return true;
            }
        }
        false
    }

    #[inline]
    fn add_stops(
        &self,
        cols: &[u64],
        words: usize,
        plane: usize,
        extra: &mut [Vec<u64>; 3],
        dirty: &mut Vec<(u8, u32)>,
    ) {
        let words_u32 = words as u32;
        let plane_u32 = plane as u32;
        for entry in &self.stud_words {
            let engaged = entry.engaged_mask(cols, words, plane);
            if engaged == 0 {
                continue;
            }
            let w = entry.word;
            let m_px = engaged & entry.stop_pos[0];
            let m_nx = engaged & entry.stop_neg[0];
            let x_same = m_px | (m_nx >> 1);
            if x_same != 0 {
                set_stop(extra, dirty, 0, w, x_same);
            }
            if m_nx & 1 != 0 {
                set_stop(extra, dirty, 0, w - 1, 1u64 << 63);
            }
            let m_py = engaged & entry.stop_pos[1];
            if m_py != 0 {
                set_stop(extra, dirty, 1, w, m_py);
            }
            let m_ny = engaged & entry.stop_neg[1];
            if m_ny != 0 {
                set_stop(extra, dirty, 1, w - words_u32, m_ny);
            }
            let m_pz = engaged & entry.stop_pos[2];
            if m_pz != 0 {
                set_stop(extra, dirty, 2, w, m_pz);
            }
            let m_nz = engaged & entry.stop_neg[2];
            if m_nz != 0 {
                set_stop(extra, dirty, 2, w - plane_u32, m_nz);
            }
        }
    }
}

impl Joints {
    /// Bind pure-occupancy minimum live pin thresholds for intra-grid seams.
    ///
    /// Each `(parent_member_name, child_member_name, min_live_pins)` matches
    /// all authored pins between those two members. `min_live_pins == 1` is
    /// accepted as standard connectivity with zero dynamic entries; `> 1`
    /// isolates child studs when fewer than `min_live_pins` endpoint pairs are
    /// occupied in `UnitVol`. An empty slice clears all retention rules.
    pub fn bind_retention(
        &mut self,
        v: &UnitVol,
        rules: &[(String, String, u16)],
    ) -> Result<(), String> {
        if !self.matches(v) {
            return Err("invalid retention volume".into());
        }
        if rules.is_empty() {
            self.retention.clear();
            return Ok(());
        }
        if rules.len() > 64 {
            return Err("too many retention rules".into());
        }

        let mut seen_pairs: Vec<(u8, u8)> = Vec::with_capacity(rules.len());
        let mut claimed_studs: BTreeSet<Cell> = BTreeSet::new();
        let mut built: Vec<SeamRule> = Vec::new();

        for (parent_name, child_name, min_live_pins) in rules {
            let Some(parent_idx) = self.names.iter().position(|n| n == parent_name) else {
                return Err(format!("unknown retention parent {parent_name}"));
            };
            let Some(child_idx) = self.names.iter().position(|n| n == child_name) else {
                return Err(format!("unknown retention child {child_name}"));
            };
            if parent_idx == child_idx {
                return Err(format!("identical retention members {parent_name}"));
            }
            let (parent_id, child_id) = (parent_idx as u8, child_idx as u8);
            let pair = if parent_id < child_id {
                (parent_id, child_id)
            } else {
                (child_id, parent_id)
            };
            if seen_pairs.contains(&pair) {
                return Err(format!(
                    "duplicate or reversed retention pair {parent_name} -> {child_name}"
                ));
            }
            seen_pairs.push(pair);

            let mut seam_pins: Vec<(Cell, u8)> = Vec::new();
            let mut studs: Vec<Cell> = Vec::new();
            for &(at, axis) in &self.pins {
                let a = usize::from(axis);
                let mut hi = at;
                hi[a] += 1;
                let oa = self.owner(at);
                let ob = self.owner(hi);
                if oa == parent_id && ob == child_id {
                    seam_pins.push((at, axis));
                    studs.push(hi);
                } else if oa == child_id && ob == parent_id {
                    seam_pins.push((at, axis));
                    studs.push(at);
                }
            }

            let pin_count = seam_pins.len();
            if pin_count == 0 {
                return Err(format!(
                    "missing pin interface between {parent_name} and {child_name}"
                ));
            }
            let min_pins = *min_live_pins;
            if min_pins == 0 || usize::from(min_pins) > pin_count {
                return Err(format!(
                    "invalid retention minimum {min_pins} for {pin_count} pins on {parent_name} -> {child_name}"
                ));
            }
            if min_pins == 1 {
                continue;
            }

            // Multiple pin faces to the same parent on one stud are valid.
            studs.sort_unstable();
            studs.dedup();
            for &stud in &studs {
                if !claimed_studs.insert(stud) {
                    return Err(format!(
                        "ambiguous multi-role stud at {stud:?} in {child_name}"
                    ));
                }
            }

            built.push(self.build_seam_rule(parent_id, min_pins, &seam_pins, &studs));
        }

        built.shrink_to_fit();
        self.retention = built;
        Ok(())
    }

    /// Bitmask of thresholded seams that are currently actively weak in `v`
    /// (`0 < live < min_live_pins`). Returns `0` when no retention rules are
    /// active, all seams meet their threshold, or a seam has zero live pins
    /// left (no engaged studs to isolate).
    #[inline]
    pub fn weak_seams(&self, v: &UnitVol) -> u64 {
        assert!(self.matches(v));
        if self.retention.is_empty() {
            return 0;
        }
        let mut weak = 0u64;
        for (idx, rule) in self.retention.iter().enumerate() {
            if rule.is_weak(&v.cols) {
                weak |= 1u64 << idx;
            }
        }
        weak
    }

    /// Conservative bitmask-only face connectivity honoring `weak = self.weak_seams(v)`.
    ///
    /// For any seam set in `weak` (`0 < live < min_live_pins`), this blocks all
    /// non-seam faces of that seam's studs without inspecting per-stud occupancy
    /// in `UnitVol` (for example in callers that only hold the `weak` mask or
    /// want conservative repair gating). When `weak == 0` (including seams with
    /// zero live pins), no stud stops apply. Use [`Self::joins_in`] for the
    /// occupancy-exact per-face oracle matching `joint_connectivity`.
    #[inline]
    pub fn joins_with(&self, weak: u64, p: Cell, q: Cell, axis: usize) -> bool {
        let (lo, hi) = if p[axis] < q[axis] { (p, q) } else { (q, p) };
        if self.blocked(lo, axis) {
            return false;
        }
        if weak == 0 || self.retention.is_empty() {
            return true;
        }
        let mut bits = weak & self.retention_mask();
        let w_lo = self.word(lo) as u32;
        let bit_lo = 1u64 << (lo[0] % 64);
        let w_hi = self.word(hi) as u32;
        let bit_hi = 1u64 << (hi[0] % 64);
        while bits != 0 {
            let s = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if self.retention[s].stops_face_conservative(axis, w_lo, bit_lo, w_hi, bit_hi) {
                return false;
            }
        }
        true
    }

    /// Occupancy-exact face connectivity honoring active weak-seam stops from
    /// `weak = self.weak_seams(v)` against current occupancy `v`.
    ///
    /// Matches `joint_connectivity` face-for-face: only studs that currently
    /// have at least one live parent pin on a weak seam block their non-seam
    /// incident faces, while missing-anchor studs stay linked to their member.
    #[inline]
    pub fn joins_in(&self, v: &UnitVol, weak: u64, p: Cell, q: Cell, axis: usize) -> bool {
        assert!(self.matches(v));
        let (lo, hi) = if p[axis] < q[axis] { (p, q) } else { (q, p) };
        if self.blocked(lo, axis) {
            return false;
        }
        if weak == 0 || self.retention.is_empty() {
            return true;
        }
        let mut bits = weak & self.retention_mask();
        let words = self.words;
        let plane = usize::from(self.size[1]) * words;
        let w_lo = self.word(lo) as u32;
        let bit_lo = 1u64 << (lo[0] % 64);
        let w_hi = self.word(hi) as u32;
        let bit_hi = 1u64 << (hi[0] % 64);
        while bits != 0 {
            let s = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if self.retention[s]
                .stops_face_in(&v.cols, words, plane, axis, w_lo, bit_lo, w_hi, bit_hi)
            {
                return false;
            }
        }
        true
    }

    #[inline]
    pub(in crate::topo) fn add_weak_stops(
        &self,
        v: &UnitVol,
        weak: u64,
        extra: &mut [Vec<u64>; 3],
        dirty: &mut Vec<(u8, u32)>,
    ) {
        debug_assert!(self.matches(v));
        let words = self.words;
        let plane = usize::from(self.size[1]) * words;
        let mut bits = weak & self.retention_mask();
        while bits != 0 {
            let s = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            self.retention[s].add_stops(&v.cols, words, plane, extra, dirty);
        }
    }

    #[inline]
    fn retention_mask(&self) -> u64 {
        let n = self.retention.len();
        if n >= 64 {
            !0u64
        } else {
            (1u64 << n) - 1
        }
    }

    fn build_seam_rule(
        &self,
        parent_id: u8,
        min_pins: u16,
        seam_pins: &[(Cell, u8)],
        studs: &[Cell],
    ) -> SeamRule {
        let mut x_raw: Vec<(u32, u64)> = Vec::new();
        let mut yz_raw: Vec<(u32, u32, u64)> = Vec::new();
        let mut stud_map: BTreeMap<u32, StudWord> = BTreeMap::new();
        for &(at, axis) in seam_pins {
            let a = usize::from(axis);
            let w_lo = self.word(at) as u32;
            let bit_lo = 1u64 << (at[0] % 64);
            let mut hi = at;
            hi[a] += 1;
            if a == 0 {
                x_raw.push((w_lo, bit_lo));
            } else {
                let w_hi = self.word(hi) as u32;
                yz_raw.push((w_lo, w_hi, bit_lo));
            }
            if self.owner(at) == parent_id {
                let w_stud = self.word(hi) as u32;
                let bit_stud = 1u64 << (hi[0] % 64);
                stud_map
                    .entry(w_stud)
                    .or_insert_with(|| StudWord::new(w_stud))
                    .pin_neg[a] |= bit_stud;
            } else {
                stud_map
                    .entry(w_lo)
                    .or_insert_with(|| StudWord::new(w_lo))
                    .pin_pos[a] |= bit_lo;
            }
        }

        let mut own_pins = seam_pins.to_vec();
        own_pins.sort_unstable();
        for &stud in studs {
            let w_stud = self.word(stud) as u32;
            let bit = 1u64 << (stud[0] % 64);
            let entry = stud_map
                .entry(w_stud)
                .or_insert_with(|| StudWord::new(w_stud));
            for axis in 0..3 {
                if stud[axis] > 0 {
                    let mut lo = stud;
                    lo[axis] -= 1;
                    if own_pins.binary_search(&(lo, axis as u8)).is_err() && !self.blocked(lo, axis)
                    {
                        entry.stop_neg[axis] |= bit;
                    }
                }
                if usize::from(stud[axis]) + 1 < usize::from(self.size[axis]) {
                    let lo = stud;
                    if own_pins.binary_search(&(lo, axis as u8)).is_err() && !self.blocked(lo, axis)
                    {
                        entry.stop_pos[axis] |= bit;
                    }
                }
            }
        }

        let mut stud_words: Vec<StudWord> = stud_map.into_values().collect();
        stud_words.shrink_to_fit();

        SeamRule {
            min_pins,
            x_pins: compact_word_masks(x_raw),
            yz_pins: compact_pair_masks(yz_raw),
            stud_words,
        }
    }
}

fn compact_word_masks(mut entries: Vec<(u32, u64)>) -> Vec<(u32, u64)> {
    entries.sort_unstable_by_key(|&(w, _)| w);
    let mut out: Vec<(u32, u64)> = Vec::new();
    for (w, mask) in entries {
        if mask == 0 {
            continue;
        }
        if let Some(last) = out.last_mut().filter(|last| last.0 == w) {
            last.1 |= mask;
        } else {
            out.push((w, mask));
        }
    }
    out.shrink_to_fit();
    out
}

fn compact_pair_masks(mut entries: Vec<(u32, u32, u64)>) -> Vec<(u32, u32, u64)> {
    entries.sort_unstable_by_key(|&(a, b, _)| (a, b));
    let mut out: Vec<(u32, u32, u64)> = Vec::new();
    for (a, b, mask) in entries {
        if mask == 0 {
            continue;
        }
        if let Some(last) = out.last_mut().filter(|last| last.0 == a && last.1 == b) {
            last.2 |= mask;
        } else {
            out.push((a, b, mask));
        }
    }
    out.shrink_to_fit();
    out
}

#[cfg(test)]
mod tests {
    use super::super::present;
    use super::*;
    use crate::topo::unit::{core_connectivity, joint_connectivity, CoreBufs};

    fn reference_bfs(
        v: &UnitVol,
        j: &Joints,
        core: (u8, u8, u8),
        core_size: u8,
        sockets: &[Cell],
    ) -> UnitVol {
        let weak = j.weak_seams(v);
        let mut expected = UnitVol::new(v.nx, v.ny, v.nz);
        let mut stack: Vec<Cell> = Vec::new();
        for dz in 0..usize::from(core_size) {
            for dy in 0..usize::from(core_size) {
                for dx in 0..usize::from(core_size) {
                    let (x, y, z) = (
                        usize::from(core.0) + dx,
                        usize::from(core.1) + dy,
                        usize::from(core.2) + dz,
                    );
                    if x < usize::from(v.nx)
                        && y < usize::from(v.ny)
                        && z < usize::from(v.nz)
                        && v.get(x, y, z)
                        && !expected.get(x, y, z)
                    {
                        expected.set(x, y, z, true);
                        stack.push([x as u8, y as u8, z as u8]);
                    }
                }
            }
        }
        for &c in sockets {
            if j.contains(c) && present(v, c) && !present(&expected, c) {
                expected.set(c[0] as usize, c[1] as usize, c[2] as usize, true);
                stack.push(c);
            }
        }
        while let Some(c) = stack.pop() {
            for axis in 0..3 {
                if c[axis] > 0 {
                    let mut q = c;
                    q[axis] -= 1;
                    if present(v, q) && !present(&expected, q) && j.joins_in(v, weak, c, q, axis) {
                        expected.set(q[0] as usize, q[1] as usize, q[2] as usize, true);
                        stack.push(q);
                    }
                }
                if usize::from(c[axis]) + 1 < usize::from(j.size[axis]) {
                    let mut q = c;
                    q[axis] += 1;
                    if present(v, q) && !present(&expected, q) && j.joins_in(v, weak, c, q, axis) {
                        expected.set(q[0] as usize, q[1] as usize, q[2] as usize, true);
                        stack.push(q);
                    }
                }
            }
        }
        expected
    }

    // Independent specification oracle: evaluates thresholds and per-stud
    // engagement directly from authored pins and occupancy without calling
    // `weak_seams` or `joins_in`.
    fn oracle_bfs(
        v: &UnitVol,
        j: &Joints,
        rules: &[(u8, u8, u16)],
        core: (u8, u8, u8),
        core_size: u8,
        sockets: &[Cell],
    ) -> UnitVol {
        let mut weak_studs: BTreeMap<Cell, Vec<(Cell, u8)>> = BTreeMap::new();
        for &(pid, cid, min_pins) in rules {
            if min_pins <= 1 {
                continue;
            }
            let mut seam_pins: Vec<(Cell, u8)> = Vec::new();
            let mut engaged_studs: Vec<Cell> = Vec::new();
            let mut live = 0u16;
            for &(at, axis) in j.pins() {
                let mut hi = at;
                hi[usize::from(axis)] += 1;
                let oa = j.owner(at);
                let ob = j.owner(hi);
                if oa == pid && ob == cid {
                    seam_pins.push((at, axis));
                    if present(v, at) && present(v, hi) {
                        live += 1;
                        engaged_studs.push(hi);
                    }
                } else if oa == cid && ob == pid {
                    seam_pins.push((at, axis));
                    if present(v, at) && present(v, hi) {
                        live += 1;
                        engaged_studs.push(at);
                    }
                }
            }
            if live > 0 && live < min_pins {
                for stud in engaged_studs {
                    weak_studs.entry(stud).or_insert_with(|| seam_pins.clone());
                }
            }
        }

        let oracle_joins = |a: Cell, b: Cell, axis: usize| -> bool {
            if !j.joins(a, b, axis) {
                return false;
            }
            let lo = if a[axis] < b[axis] { a } else { b };
            let face = (lo, axis as u8);
            if let Some(own) = weak_studs.get(&a) {
                if !own.contains(&face) {
                    return false;
                }
            }
            if let Some(own) = weak_studs.get(&b) {
                if !own.contains(&face) {
                    return false;
                }
            }
            true
        };

        let weak = j.weak_seams(v);
        let mut expected = UnitVol::new(v.nx, v.ny, v.nz);
        let mut stack: Vec<Cell> = Vec::new();
        for dz in 0..usize::from(core_size) {
            for dy in 0..usize::from(core_size) {
                for dx in 0..usize::from(core_size) {
                    let (x, y, z) = (
                        usize::from(core.0) + dx,
                        usize::from(core.1) + dy,
                        usize::from(core.2) + dz,
                    );
                    if x < usize::from(v.nx)
                        && y < usize::from(v.ny)
                        && z < usize::from(v.nz)
                        && v.get(x, y, z)
                        && !expected.get(x, y, z)
                    {
                        expected.set(x, y, z, true);
                        stack.push([x as u8, y as u8, z as u8]);
                    }
                }
            }
        }
        for &c in sockets {
            if j.contains(c) && present(v, c) && !present(&expected, c) {
                expected.set(c[0] as usize, c[1] as usize, c[2] as usize, true);
                stack.push(c);
            }
        }
        while let Some(c) = stack.pop() {
            for axis in 0..3 {
                if c[axis] > 0 {
                    let mut q = c;
                    q[axis] -= 1;
                    let allow = oracle_joins(c, q, axis);
                    assert_eq!(j.joins_in(v, weak, c, q, axis), allow);
                    if present(v, q) && !present(&expected, q) && allow {
                        expected.set(q[0] as usize, q[1] as usize, q[2] as usize, true);
                        stack.push(q);
                    }
                }
                if usize::from(c[axis]) + 1 < usize::from(j.size[axis]) {
                    let mut q = c;
                    q[axis] += 1;
                    let allow = oracle_joins(c, q, axis);
                    assert_eq!(j.joins_in(v, weak, c, q, axis), allow);
                    if present(v, q) && !present(&expected, q) && allow {
                        expected.set(q[0] as usize, q[1] as usize, q[2] as usize, true);
                        stack.push(q);
                    }
                }
            }
        }
        expected
    }

    fn detached_components(
        v: &UnitVol,
        reached: &[u64],
        j: &Joints,
        use_vol: bool,
    ) -> Vec<Vec<Cell>> {
        let weak = j.weak_seams(v);
        let is_detached = |c: Cell| {
            present(v, c) && (reached[j.word(c)] & (1u64 << (c[0] % 64))) == 0
        };
        let mut seen = UnitVol::new(v.nx, v.ny, v.nz);
        let mut comps = Vec::new();
        for z in 0..v.nz {
            for y in 0..v.ny {
                for x in 0..v.nx {
                    let start = [x, y, z];
                    if !is_detached(start) || present(&seen, start) {
                        continue;
                    }
                    seen.set(x as usize, y as usize, z as usize, true);
                    let mut stack = vec![start];
                    let mut comp = Vec::new();
                    while let Some(c) = stack.pop() {
                        comp.push(c);
                        for axis in 0..3 {
                            if c[axis] > 0 {
                                let mut q = c;
                                q[axis] -= 1;
                                let linked = if use_vol {
                                    j.joins_in(v, weak, c, q, axis)
                                } else {
                                    j.joins_with(weak, c, q, axis)
                                };
                                if is_detached(q) && !present(&seen, q) && linked {
                                    seen.set(q[0] as usize, q[1] as usize, q[2] as usize, true);
                                    stack.push(q);
                                }
                            }
                            if usize::from(c[axis]) + 1 < usize::from(j.size[axis]) {
                                let mut q = c;
                                q[axis] += 1;
                                let linked = if use_vol {
                                    j.joins_in(v, weak, c, q, axis)
                                } else {
                                    j.joins_with(weak, c, q, axis)
                                };
                                if is_detached(q) && !present(&seen, q) && linked {
                                    seen.set(q[0] as usize, q[1] as usize, q[2] as usize, true);
                                    stack.push(q);
                                }
                            }
                        }
                    }
                    comps.push(comp);
                }
            }
        }
        comps
    }

    fn is_subset(sub: &[u64], sup: &[u64]) -> bool {
        sub.len() == sup.len() && sub.iter().zip(sup).all(|(&a, &b)| (a & !b) == 0)
    }

    #[test]
    fn threshold_releases_child_holds_stud_reopens_on_repair_and_full_destruction() {
        let mut v = UnitVol::new(4, 4, 1);
        let mut owners = Vec::with_capacity(16);
        for y in 0..4u8 {
            for x in 0..4u8 {
                v.set(x as usize, y as usize, 0, true);
                owners.push(u8::from(y >= 2));
            }
        }
        let pins: Vec<(Cell, u8)> = (0..4u8).map(|x| ([x, 1, 0], 1)).collect();
        let mut j = Joints::bind(
            &v,
            vec!["parent".into(), "child".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();
        j.bind_retention(&v, &[("parent".into(), "child".into(), 3)])
            .unwrap();

        let mut b = CoreBufs::new();
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (16, 0));
        let mut prev = b.reached_cols().to_vec();

        // 3 of 4 pins live: still at threshold.
        v.set(3, 2, 0, false);
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (15, 0));
        assert!(is_subset(b.reached_cols(), &prev));
        prev = b.reached_cols().to_vec();

        // 2 of 4 pins live (< 3): child body released, both studs held, stud-stud blocked.
        v.set(2, 2, 0, false);
        let weak = j.weak_seams(&v);
        assert_eq!(weak, 1);
        assert!(j.joins_with(weak, [0, 1, 0], [0, 2, 0], 1));
        assert!(j.joins_with(weak, [2, 1, 0], [2, 2, 0], 1));
        assert!(!j.joins_with(weak, [0, 2, 0], [1, 2, 0], 0));
        assert!(!j.joins_with(weak, [0, 2, 0], [0, 3, 0], 1));
        assert!(j.joins([0, 2, 0], [0, 3, 0], 1));
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (10, 4));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (0, 0, 0), 1, &[]).cols
        );
        assert!(is_subset(b.reached_cols(), &prev));
        prev = b.reached_cols().to_vec();

        // 1 of 4 pins live: lone surviving stud held, child body released.
        v.set(1, 2, 0, false);
        assert_eq!(j.weak_seams(&v), 1);
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (9, 4));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (0, 0, 0), 1, &[]).cols
        );
        assert!(is_subset(b.reached_cols(), &prev));
        prev = b.reached_cols().to_vec();

        // Rebuild one stud (2 of 4): new stud attaches immediately, child stays closed.
        v.set(1, 2, 0, true);
        assert_eq!(j.weak_seams(&v), 1);
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (10, 4));
        assert!(is_subset(&prev, b.reached_cols()));
        prev = b.reached_cols().to_vec();

        // Rebuild third stud (3 of 4): reaches threshold and reopens child.
        v.set(2, 2, 0, true);
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (15, 0));
        assert!(is_subset(&prev, b.reached_cols()));

        // Destroy parent endpoints of two pins (only pin 0 remains live):
        // engaged stud 0 stays isolated, while missing-anchor studs 1 and 2
        // remain physically linked to the detaching child body as one piece.
        v.set(1, 1, 0, false);
        v.set(2, 1, 0, false);
        let weak = j.weak_seams(&v);
        assert_eq!(weak, 1);
        assert!(!j.joins_in(&v, weak, [0, 2, 0], [1, 2, 0], 0));
        assert!(j.joins_in(&v, weak, [1, 2, 0], [2, 2, 0], 0));
        assert!(j.joins_in(&v, weak, [1, 2, 0], [1, 3, 0], 1));
        assert!(j.joins_in(&v, weak, [2, 2, 0], [2, 3, 0], 1));
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (7, 6));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (0, 0, 0), 1, &[]).cols
        );
        let comps = detached_components(&v, b.reached_cols(), &j, true);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].len(), 6);

        // Destroy final parent endpoint (0 live pins): no engaged studs remain,
        // so all remaining child cells detach together as a single piece.
        v.set(0, 1, 0, false);
        assert_eq!(j.weak_seams(&v), 0);
        assert!(j.joins_in(&v, 0, [0, 2, 0], [0, 3, 0], 1));
        assert!(j.joins_with(0, [0, 2, 0], [0, 3, 0], 1));
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (5, 7));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (0, 0, 0), 1, &[]).cols
        );
        let comps_in = detached_components(&v, b.reached_cols(), &j, true);
        let comps_with = detached_components(&v, b.reached_cols(), &j, false);
        assert_eq!(comps_in.len(), 1);
        assert_eq!(comps_in[0].len(), 7);
        assert_eq!(comps_with.len(), 1);
        assert_eq!(comps_with[0].len(), 7);

        // Full child destruction leaves zero live pins and zero detached voxels.
        for y in 2..4 {
            for x in 0..4 {
                v.set(x, y, 0, false);
            }
        }
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (5, 0));

        // Empty rules revert to static 1-pin connectivity.
        v.set(0, 1, 0, true);
        v.set(0, 2, 0, true);
        v.set(0, 3, 0, true);
        assert_eq!(j.weak_seams(&v), 1);
        j.bind_retention(&v, &[]).unwrap();
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (8, 0));
    }

    #[test]
    fn x63_word_boundary_and_y_z_seams() {
        let mut b = CoreBufs::new();

        // X=63/64 seam, parent on x < 64, child on x >= 64.
        let mut vx = UnitVol::new(70, 3, 1);
        let mut owners = Vec::with_capacity(210);
        for y in 0..3u8 {
            for x in 0..70u8 {
                vx.set(x as usize, y as usize, 0, true);
                owners.push(u8::from(x >= 64));
            }
        }
        let pins = vec![([63, 0, 0], 0), ([63, 1, 0], 0), ([63, 2, 0], 0)];
        let mut jx = Joints::bind(
            &vx,
            vec!["parent".into(), "child".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();
        jx.bind_retention(&vx, &[("parent".into(), "child".into(), 2)])
            .unwrap();
        assert_eq!(
            joint_connectivity(&vx, &mut b, (0, 0, 0), 1, &[], &jx).attached,
            210
        );
        vx.set(64, 1, 0, false);
        assert_eq!(jx.weak_seams(&vx), 0);
        assert_eq!(
            joint_connectivity(&vx, &mut b, (0, 0, 0), 1, &[], &jx).attached,
            209
        );
        vx.set(64, 2, 0, false);
        let weak = jx.weak_seams(&vx);
        assert_eq!(weak, 1);
        assert!(jx.joins_with(weak, [63, 0, 0], [64, 0, 0], 0));
        assert!(!jx.joins_with(weak, [64, 0, 0], [65, 0, 0], 0));
        assert!(!jx.joins_with(weak, [64, 0, 0], [64, 1, 0], 1));
        let r = joint_connectivity(&vx, &mut b, (0, 0, 0), 1, &[], &jx);
        assert_eq!((r.attached, r.detached), (193, 15));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vx, &jx, (0, 0, 0), 1, &[]).cols
        );

        // Reversed X=63/64 seam: child studs sit at x=63, parent at x >= 64.
        let mut vxr = UnitVol::new(68, 3, 1);
        let mut owners = Vec::with_capacity(68 * 3);
        for y in 0..3u8 {
            for x in 0..68u8 {
                if x >= 60 {
                    vxr.set(x as usize, y as usize, 0, true);
                }
                owners.push(u8::from(x >= 64));
            }
        }
        let pins = vec![([63, 0, 0], 0), ([63, 1, 0], 0), ([63, 2, 0], 0)];
        let mut jxr = Joints::bind(
            &vxr,
            vec!["child".into(), "parent".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();
        jxr.bind_retention(&vxr, &[("parent".into(), "child".into(), 2)])
            .unwrap();
        assert_eq!(
            joint_connectivity(&vxr, &mut b, (67, 0, 0), 1, &[], &jxr).attached,
            24
        );
        vxr.set(64, 1, 0, false);
        vxr.set(64, 2, 0, false);
        let weak = jxr.weak_seams(&vxr);
        assert_eq!(weak, 1);
        assert!(jxr.joins_with(weak, [63, 0, 0], [64, 0, 0], 0));
        assert!(!jxr.joins_with(weak, [62, 0, 0], [63, 0, 0], 0));
        let r = joint_connectivity(&vxr, &mut b, (67, 0, 0), 1, &[], &jxr);
        assert_eq!((r.attached, r.detached), (11, 11));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vxr, &jxr, (67, 0, 0), 1, &[]).cols
        );

        // Z-axis seam.
        let mut vz = UnitVol::new(3, 2, 4);
        let mut owners = Vec::with_capacity(24);
        for z in 0..4u8 {
            for y in 0..2u8 {
                for x in 0..3u8 {
                    vz.set(x as usize, y as usize, z as usize, true);
                    owners.push(u8::from(z >= 2));
                }
            }
        }
        let pins = vec![([0, 0, 1], 2), ([1, 0, 1], 2), ([2, 0, 1], 2)];
        let mut jz = Joints::bind(
            &vz,
            vec!["parent".into(), "child".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();
        jz.bind_retention(&vz, &[("parent".into(), "child".into(), 2)])
            .unwrap();
        assert_eq!(
            joint_connectivity(&vz, &mut b, (0, 0, 0), 1, &[], &jz).attached,
            24
        );
        vz.set(1, 0, 2, false);
        vz.set(2, 0, 2, false);
        assert_eq!(jz.weak_seams(&vz), 1);
        let r = joint_connectivity(&vz, &mut b, (0, 0, 0), 1, &[], &jz);
        assert_eq!((r.attached, r.detached), (13, 9));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vz, &jz, (0, 0, 0), 1, &[]).cols
        );

        // Reversed Y-axis seam (parent above child).
        let mut vy = UnitVol::new(3, 4, 1);
        let mut owners = Vec::with_capacity(12);
        for y in 0..4u8 {
            for x in 0..3u8 {
                vy.set(x as usize, y as usize, 0, true);
                owners.push(u8::from(y >= 2));
            }
        }
        let pins = vec![([0, 1, 0], 1), ([1, 1, 0], 1), ([2, 1, 0], 1)];
        let mut jy = Joints::bind(
            &vy,
            vec!["child".into(), "parent".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();
        jy.bind_retention(&vy, &[("parent".into(), "child".into(), 2)])
            .unwrap();
        vy.set(1, 2, 0, false);
        vy.set(2, 2, 0, false);
        assert_eq!(jy.weak_seams(&vy), 1);
        let r = joint_connectivity(&vy, &mut b, (0, 3, 0), 1, &[], &jy);
        assert_eq!((r.attached, r.detached), (5, 5));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vy, &jy, (0, 3, 0), 1, &[]).cols
        );
    }

    #[test]
    fn malformed_retention_rules_and_limits() {
        let mut v = UnitVol::new(6, 2, 1);
        let mut owners = Vec::with_capacity(12);
        for y in 0..2u8 {
            for x in 0..6u8 {
                v.set(x as usize, y as usize, 0, true);
                owners.push(x / 2);
            }
        }
        let pins = vec![
            ([1, 0, 0], 0),
            ([1, 1, 0], 0),
            ([3, 0, 0], 0),
            ([3, 1, 0], 0),
        ];
        let mut j = Joints::bind(
            &v,
            vec!["a".into(), "b".into(), "c".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();

        let wrong_vol = UnitVol::new(7, 2, 1);
        assert!(j
            .bind_retention(&wrong_vol, &[("a".into(), "b".into(), 2)])
            .is_err());
        assert!(j.bind_retention(&wrong_vol, &[]).is_err());

        // Bind a valid rule first to verify failed calls do not mutate state.
        j.bind_retention(&v, &[("a".into(), "b".into(), 2)])
            .unwrap();
        for bad in [
            vec![("a".into(), "a".into(), 1)],
            vec![("missing".into(), "b".into(), 1)],
            vec![("a".into(), "missing".into(), 1)],
            vec![("a".into(), "c".into(), 1)],
            vec![("a".into(), "b".into(), 0)],
            vec![("a".into(), "b".into(), 3)],
            vec![("a".into(), "b".into(), 2), ("a".into(), "b".into(), 2)],
            vec![("a".into(), "b".into(), 1), ("a".into(), "b".into(), 2)],
            vec![("a".into(), "b".into(), 2), ("b".into(), "a".into(), 2)],
            vec![("a".into(), "b".into(), 1), ("b".into(), "a".into(), 1)],
        ] {
            assert!(
                j.bind_retention(&v, &bad).is_err(),
                "expected err for {bad:?}"
            );
        }
        let mut damaged = v.clone();
        damaged.set(2, 1, 0, false);
        assert_eq!(j.weak_seams(&damaged), 1);

        // min=1 rule is valid and adds no dynamic threshold.
        j.bind_retention(&v, &[("a".into(), "b".into(), 1)])
            .unwrap();
        assert_eq!(j.weak_seams(&damaged), 0);

        // Ambiguous multi-role stud: same child cell is stud of two thresholded seams.
        let mut vm = UnitVol::new(3, 2, 1);
        let mut om = Vec::with_capacity(6);
        for y in 0..2u8 {
            for x in 0..3u8 {
                vm.set(x as usize, y as usize, 0, true);
                om.push(x);
            }
        }
        let mut jm = Joints::bind(
            &vm,
            vec!["left".into(), "mid".into(), "right".into()],
            om,
            vec![
                ([0, 0, 0], 0),
                ([0, 1, 0], 0),
                ([1, 0, 0], 0),
                ([1, 1, 0], 0),
            ],
            vec![],
        )
        .unwrap();
        assert!(jm
            .bind_retention(
                &vm,
                &[
                    ("left".into(), "mid".into(), 2),
                    ("right".into(), "mid".into(), 2),
                ],
            )
            .is_err());

        // Multiple pin faces to the same parent on a single stud are allowed.
        let mut vc = UnitVol::new(3, 3, 1);
        let mut oc = vec![0u8; 9];
        for (c, owner) in [
            ([0, 0, 0], 0),
            ([1, 0, 0], 0),
            ([0, 1, 0], 0),
            ([0, 2, 0], 0),
            ([1, 1, 0], 1),
            ([2, 1, 0], 1),
            ([1, 2, 0], 1),
            ([2, 2, 0], 1),
        ] {
            vc.set(c[0] as usize, c[1] as usize, 0, true);
            oc[c[1] as usize * 3 + c[0] as usize] = owner;
        }
        let mut jc = Joints::bind(
            &vc,
            vec!["parent".into(), "child".into()],
            oc,
            vec![([0, 1, 0], 0), ([1, 0, 0], 1)],
            vec![],
        )
        .unwrap();
        jc.bind_retention(&vc, &[("parent".into(), "child".into(), 2)])
            .unwrap();
        let mut b = CoreBufs::new();
        assert_eq!(
            joint_connectivity(&vc, &mut b, (0, 0, 0), 1, &[], &jc).attached,
            8
        );
        vc.set(1, 0, 0, false);
        assert_eq!(jc.weak_seams(&vc), 1);
        let r = joint_connectivity(&vc, &mut b, (0, 0, 0), 1, &[], &jc);
        assert_eq!((r.attached, r.detached), (4, 3));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vc, &jc, (0, 0, 0), 1, &[]).cols
        );

        // 64 thresholded rules succeed (including bit 63); 65 rules are rejected.
        let mut v65 = UnitVol::new(130, 3, 1);
        let mut o65 = Vec::with_capacity(130 * 3);
        let mut names65 = vec!["hub".to_string()];
        for k in 0..65usize {
            names65.push(format!("m{k}"));
        }
        let mut pins65 = Vec::with_capacity(130);
        for y in 0..3u8 {
            for x in 0..130u8 {
                v65.set(x as usize, y as usize, 0, true);
                o65.push(if y == 0 { 0 } else { (x / 2) + 1 });
                if y == 0 {
                    pins65.push(([x, 0, 0], 1));
                }
            }
        }
        let mut j65 = Joints::bind(&v65, names65, o65, pins65, vec![]).unwrap();
        let rules65: Vec<(String, String, u16)> = (0..65)
            .map(|k| ("hub".to_string(), format!("m{k}"), 2))
            .collect();
        assert!(j65.bind_retention(&v65, &rules65).is_err());
        j65.bind_retention(&v65, &rules65[..64]).unwrap();
        v65.set(126, 1, 0, false);
        assert_eq!(j65.weak_seams(&v65), 1u64 << 63);
        let r = joint_connectivity(&v65, &mut b, (0, 0, 0), 1, &[], &j65);
        assert_eq!((r.attached, r.detached), (387, 2));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v65, &j65, (0, 0, 0), 1, &[]).cols
        );
    }

    #[test]
    fn no_leakage_across_scratch_reuse() {
        let mut v_big = UnitVol::new(130, 3, 1);
        let mut o_big = Vec::with_capacity(130 * 3);
        for y in 0..3u8 {
            for x in 0..130u8 {
                v_big.set(x as usize, y as usize, 0, true);
                o_big.push(u8::from(x >= 64));
            }
        }
        let mut j_big = Joints::bind(
            &v_big,
            vec!["p".into(), "c".into()],
            o_big,
            vec![([63, 0, 0], 0), ([63, 1, 0], 0), ([63, 2, 0], 0)],
            vec![],
        )
        .unwrap();
        j_big
            .bind_retention(&v_big, &[("p".into(), "c".into(), 2)])
            .unwrap();
        v_big.set(64, 1, 0, false);
        v_big.set(64, 2, 0, false);

        let mut v_small = UnitVol::new(10, 3, 1);
        let mut o_small = Vec::with_capacity(30);
        for y in 0..3u8 {
            for x in 0..10u8 {
                v_small.set(x as usize, y as usize, 0, true);
                o_small.push(u8::from(x >= 4));
            }
        }
        let j_small = Joints::bind(
            &v_small,
            vec!["p".into(), "c".into()],
            o_small,
            vec![([3, 0, 0], 0)],
            vec![],
        )
        .unwrap();

        let mut v_mid = UnitVol::new(68, 3, 1);
        let mut o_mid = Vec::with_capacity(68 * 3);
        for y in 0..3u8 {
            for x in 0..68u8 {
                v_mid.set(x as usize, y as usize, 0, true);
                o_mid.push(u8::from(y >= 1));
            }
        }
        let mut j_mid = Joints::bind(
            &v_mid,
            vec!["p".into(), "c".into()],
            o_mid,
            vec![([0, 0, 0], 1), ([64, 0, 0], 1), ([65, 0, 0], 1)],
            vec![],
        )
        .unwrap();
        j_mid
            .bind_retention(&v_mid, &[("p".into(), "c".into(), 2)])
            .unwrap();
        v_mid.set(64, 1, 0, false);
        v_mid.set(65, 1, 0, false);

        let mut shared = CoreBufs::new();
        let mut fresh = CoreBufs::new();

        // 1. Weak large 3-word body.
        let r1 = joint_connectivity(&v_big, &mut shared, (0, 0, 0), 1, &[], &j_big);
        let e1 = joint_connectivity(&v_big, &mut fresh, (0, 0, 0), 1, &[], &j_big);
        assert_eq!(r1, e1);
        assert_eq!(shared.reached_cols(), fresh.reached_cols());

        // 2. Unthresholded small 1-word body on same CoreBufs.
        let r2 = joint_connectivity(&v_small, &mut shared, (0, 0, 0), 1, &[], &j_small);
        let e2 = joint_connectivity(&v_small, &mut fresh, (0, 0, 0), 1, &[], &j_small);
        assert_eq!(r2, e2);
        assert_eq!(r2.attached, 30);
        assert_eq!(shared.reached_cols(), fresh.reached_cols());

        // 3. Weak 2-word body on same CoreBufs.
        let r3 = joint_connectivity(&v_mid, &mut shared, (0, 0, 0), 1, &[], &j_mid);
        let e3 = joint_connectivity(&v_mid, &mut fresh, (0, 0, 0), 1, &[], &j_mid);
        assert_eq!(r3, e3);
        assert_eq!(
            shared.reached_cols(),
            &reference_bfs(&v_mid, &j_mid, (0, 0, 0), 1, &[]).cols
        );

        // 4. Early-return dead core while weak != 0 must still clear extra stops.
        let mut v_dead = v_big.clone();
        v_dead.set(0, 0, 0, false);
        let r_dead = joint_connectivity(&v_dead, &mut shared, (0, 0, 0), 1, &[], &j_big);
        assert!(!r_dead.core_alive);
        assert_eq!(r_dead.attached, 0);

        // 5. Re-run small, restored mid, and core_connectivity on same CoreBufs.
        v_mid.set(64, 1, 0, true);
        assert_eq!(j_mid.weak_seams(&v_mid), 0);
        let r4 = joint_connectivity(&v_mid, &mut shared, (0, 0, 0), 1, &[], &j_mid);
        assert_eq!((r4.attached, r4.detached), (203, 0));
        let r5 = core_connectivity(&v_small, &mut shared, (0, 0, 0), 1);
        assert_eq!((r5.attached, r5.detached), (30, 0));
    }

    #[test]
    fn multilevel_chain_downstream_isolation_and_dual_parent_roof() {
        let mut b = CoreBufs::new();

        // 3-level Fumarole-like chain: fore -> bogie -> tread where the same
        // bogie cell is a child stud of fore->bogie and parent pin of bogie->tread.
        let mut v = UnitVol::new(4, 5, 1);
        let mut owners = Vec::with_capacity(20);
        for y in 0..5u8 {
            for x in 0..4u8 {
                v.set(x as usize, y as usize, 0, true);
                owners.push(if y >= 3 {
                    0
                } else if y == 2 {
                    1
                } else {
                    2
                });
            }
        }
        let pins = vec![
            ([0, 2, 0], 1),
            ([1, 2, 0], 1),
            ([0, 1, 0], 1),
            ([1, 1, 0], 1),
        ];
        let mut j = Joints::bind(
            &v,
            vec!["fore".into(), "bogie".into(), "tread".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();

        // Threshold only fore->bogie: weak bogie stud must NOT carry tread.
        j.bind_retention(&v, &[("fore".into(), "bogie".into(), 2)])
            .unwrap();
        assert_eq!(
            joint_connectivity(&v, &mut b, (0, 4, 0), 1, &[], &j).attached,
            20
        );
        v.set(1, 3, 0, false);
        let weak = j.weak_seams(&v);
        assert_eq!(weak, 1);
        assert!(!j.joins_with(weak, [0, 2, 0], [0, 1, 0], 1));
        let r = joint_connectivity(&v, &mut b, (0, 4, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (8, 11));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (0, 4, 0), 1, &[]).cols
        );

        // Threshold both fore->bogie and bogie->tread.
        j.bind_retention(
            &v,
            &[
                ("fore".into(), "bogie".into(), 2),
                ("bogie".into(), "tread".into(), 2),
            ],
        )
        .unwrap();
        assert_eq!(j.weak_seams(&v), 0b01);
        let r = joint_connectivity(&v, &mut b, (0, 4, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (8, 11));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (0, 4, 0), 1, &[]).cols
        );

        // Restore fore->bogie, break bogie->tread instead.
        v.set(1, 3, 0, true);
        v.set(1, 1, 0, false);
        assert_eq!(j.weak_seams(&v), 0b10);
        let r = joint_connectivity(&v, &mut b, (0, 4, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (13, 6));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (0, 4, 0), 1, &[]).cols
        );

        // Dual-parent roof (factory-style diamond with disjoint stud sets).
        let mut vr = UnitVol::new(5, 3, 2);
        let mut or = vec![0u8; 5 * 3 * 2];
        let mut set_cell = |x: u8, y: u8, z: u8, owner: u8| {
            vr.set(x as usize, y as usize, z as usize, true);
            or[(z as usize * 3 + y as usize) * 5 + x as usize] = owner;
        };
        for z in 0..2u8 {
            for x in 0..5u8 {
                set_cell(x, 0, z, 0);
            }
            for y in 1..3u8 {
                set_cell(0, y, z, 1);
                set_cell(4, y, z, 2);
            }
            for x in 1..4u8 {
                set_cell(x, 2, z, 3);
            }
        }
        let mut jr = Joints::bind(
            &vr,
            vec![
                "base".into(),
                "wall_l".into(),
                "wall_r".into(),
                "roof".into(),
            ],
            or,
            vec![
                ([0, 0, 0], 1),
                ([0, 0, 1], 1),
                ([4, 0, 0], 1),
                ([4, 0, 1], 1),
                ([0, 2, 0], 0),
                ([0, 2, 1], 0),
                ([3, 2, 0], 0),
                ([3, 2, 1], 0),
            ],
            vec![],
        )
        .unwrap();
        jr.bind_retention(
            &vr,
            &[
                ("wall_l".into(), "roof".into(), 2),
                ("wall_r".into(), "roof".into(), 2),
            ],
        )
        .unwrap();
        assert_eq!(
            joint_connectivity(&vr, &mut b, (2, 0, 0), 1, &[], &jr).attached,
            24
        );

        // Weakening wall_l->roof holds the live wall_l stud while the missing-anchor
        // stud at [1, 2, 1] stays physically linked to the roof carried by wall_r.
        vr.set(0, 2, 1, false);
        assert_eq!(jr.weak_seams(&vr), 0b01);
        let r = joint_connectivity(&vr, &mut b, (2, 0, 0), 1, &[], &jr);
        assert_eq!((r.attached, r.detached), (23, 0));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vr, &jr, (2, 0, 0), 1, &[]).cols
        );

        // Weakening wall_r->roof too detaches the roof span (including both
        // missing-anchor studs) as one connected piece while the 2 live studs hold.
        vr.set(4, 2, 1, false);
        assert_eq!(jr.weak_seams(&vr), 0b11);
        let r = joint_connectivity(&vr, &mut b, (2, 0, 0), 1, &[], &jr);
        assert_eq!((r.attached, r.detached), (18, 4));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vr, &jr, (2, 0, 0), 1, &[]).cols
        );
        let comps = detached_components(&vr, b.reached_cols(), &jr, true);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].len(), 4);

        // Removing the final wall pins leaves zero live pins on both walls, so the
        // entire 6-voxel roof detaches as one single piece under both oracles.
        vr.set(0, 2, 0, false);
        vr.set(4, 2, 0, false);
        assert_eq!(jr.weak_seams(&vr), 0);
        let r = joint_connectivity(&vr, &mut b, (2, 0, 0), 1, &[], &jr);
        assert_eq!((r.attached, r.detached), (14, 6));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&vr, &jr, (2, 0, 0), 1, &[]).cols
        );
        let comps_in = detached_components(&vr, b.reached_cols(), &jr, true);
        let comps_with = detached_components(&vr, b.reached_cols(), &jr, false);
        assert_eq!(comps_in.len(), 1);
        assert_eq!(comps_in[0].len(), 6);
        assert_eq!(comps_with.len(), 1);
        assert_eq!(comps_with[0].len(), 6);
    }

    #[test]
    fn factory_roof_dual_walls_zero_and_one_pin_single_piece() {
        let mut b = CoreBufs::new();
        let mut v = UnitVol::new(5, 3, 4);
        let mut owners = vec![0u8; 5 * 3 * 4];
        let mut set_cell = |x: u8, y: u8, z: u8, owner: u8| {
            v.set(x as usize, y as usize, z as usize, true);
            owners[(z as usize * 3 + y as usize) * 5 + x as usize] = owner;
        };
        for z in 0..4u8 {
            for x in 0..5u8 {
                set_cell(x, 0, z, 0);
            }
            for y in 1..3u8 {
                set_cell(0, y, z, 1);
                set_cell(4, y, z, 2);
            }
            for x in 1..4u8 {
                set_cell(x, 2, z, 3);
            }
        }
        let mut pins = Vec::new();
        for z in 0..4u8 {
            pins.push(([0, 0, z], 1));
            pins.push(([4, 0, z], 1));
            pins.push(([0, 2, z], 0));
            pins.push(([3, 2, z], 0));
        }
        let mut j = Joints::bind(
            &v,
            vec![
                "base".into(),
                "wall_l".into(),
                "wall_r".into(),
                "roof".into(),
            ],
            owners,
            pins,
            vec![],
        )
        .unwrap();
        j.bind_retention(
            &v,
            &[
                ("wall_l".into(), "roof".into(), 3),
                ("wall_r".into(), "roof".into(), 3),
            ],
        )
        .unwrap();
        assert_eq!(
            joint_connectivity(&v, &mut b, (2, 0, 0), 1, &[], &j).attached,
            48
        );

        // Sever all wall_l pins: wall_l->roof drops to 0 live pins, wall_r holds the
        // entire roof (including every wall_l-side roof stud) with zero detached cells.
        for z in 0..4usize {
            v.set(0, 2, z, false);
        }
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (2, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (44, 0));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (2, 0, 0), 1, &[]).cols
        );

        // Leave exactly 1 live pin on wall_r->roof: that 1 engaged stud stays as a
        // pinned stub with no support leak, while the other 11 roof voxels (including
        // all missing-anchor studs on both walls) detach as one single component.
        for z in 1..4usize {
            v.set(4, 2, z, false);
        }
        let weak = j.weak_seams(&v);
        assert_eq!(weak, 0b10);
        assert!(j.joins_in(&v, weak, [3, 2, 0], [4, 2, 0], 0));
        assert!(!j.joins_in(&v, weak, [3, 2, 0], [2, 2, 0], 0));
        assert!(!j.joins_in(&v, weak, [3, 2, 0], [3, 2, 1], 2));
        assert!(j.joins_in(&v, weak, [3, 2, 1], [2, 2, 1], 0));
        assert!(j.joins_in(&v, weak, [3, 2, 1], [3, 2, 2], 2));
        assert!(j.joins_in(&v, weak, [1, 2, 0], [2, 2, 0], 0));
        // Conservative joins_with still blocks weak engaged stud from roof body.
        assert!(!j.joins_with(weak, [3, 2, 0], [2, 2, 0], 0));
        let r = joint_connectivity(&v, &mut b, (2, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (30, 11));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (2, 0, 0), 1, &[]).cols
        );
        let comps = detached_components(&v, b.reached_cols(), &j, true);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].len(), 11);
        assert!(comps[0].iter().all(|&p| j.owner(p) == 3));
        assert!(comps[0].contains(&[1, 2, 0]));
        assert!(comps[0].contains(&[3, 2, 1]));
        assert!(!comps[0].contains(&[3, 2, 0]));

        // Sever the final wall_r pin (0 live pins total): all 12 roof voxels detach
        // together as one single piece under both joins_in and conservative joins_with.
        v.set(4, 2, 0, false);
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (2, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (28, 12));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (2, 0, 0), 1, &[]).cols
        );
        for use_vol in [true, false] {
            let comps = detached_components(&v, b.reached_cols(), &j, use_vol);
            assert_eq!(comps.len(), 1);
            assert_eq!(comps[0].len(), 12);
            assert!(comps[0].iter().all(|&p| j.owner(p) == 3));
        }
    }

    #[test]
    fn multi_pin_same_stud_all_orientations_and_64_boundaries() {
        let mut b = CoreBufs::new();

        // Case 1: -X (across 63/64), -Y, and -Z pins on stud A=[64,1,1] plus
        // -X pin on adjacent stud B=[64,2,1], min_pins=3.
        let mut v = UnitVol::new(68, 3, 3);
        let mut owners = vec![0u8; 68 * 3 * 3];
        let mut set_cell = |x: u8, y: u8, z: u8, owner: u8| {
            v.set(x as usize, y as usize, z as usize, true);
            owners[(z as usize * 3 + y as usize) * 68 + x as usize] = owner;
        };
        for z in 0..3u8 {
            for y in 0..3u8 {
                for x in 62..=63u8 {
                    set_cell(x, y, z, 0);
                }
            }
            for x in 64..=66u8 {
                set_cell(x, 0, z, 0);
            }
        }
        for y in 1..=2u8 {
            for x in 64..=66u8 {
                set_cell(x, y, 0, 0);
            }
        }
        for z in 1..=2u8 {
            for y in 1..=2u8 {
                for x in 64..=66u8 {
                    set_cell(x, y, z, 1);
                }
            }
        }
        let pins = vec![
            ([63, 1, 1], 0),
            ([64, 0, 1], 1),
            ([64, 1, 0], 2),
            ([63, 2, 1], 0),
        ];
        let mut j = Joints::bind(
            &v,
            vec!["parent".into(), "child".into()],
            owners,
            pins,
            vec![],
        )
        .unwrap();
        j.bind_retention(&v, &[("parent".into(), "child".into(), 3)])
            .unwrap();
        let init = joint_connectivity(&v, &mut b, (62, 0, 0), 1, &[], &j);
        assert_eq!((init.attached, init.detached), (45, 0));

        // Remove 2 of A's 3 parent pins: A still has 1 live -X pin across 63/64 and
        // B has 1 live -X pin -> both A and B remain isolated pinned stubs.
        v.set(64, 0, 1, false);
        v.set(64, 1, 0, false);
        let weak = j.weak_seams(&v);
        assert_eq!(weak, 1);
        assert!(!j.joins_in(&v, weak, [64, 1, 1], [65, 1, 1], 0));
        assert!(!j.joins_in(&v, weak, [64, 1, 1], [64, 2, 1], 1));
        assert!(j.joins_in(&v, weak, [64, 0, 1], [64, 1, 1], 1));
        assert!(j.joins_in(&v, weak, [64, 1, 0], [64, 1, 1], 2));
        let r = joint_connectivity(&v, &mut b, (62, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (33, 10));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (62, 0, 0), 1, &[]).cols
        );

        // Remove A's final parent pin across 63/64: only B stays engaged; A rejoins
        // the detaching child as one 11-voxel piece while B stays blocked from A.
        v.set(63, 1, 1, false);
        let weak = j.weak_seams(&v);
        assert_eq!(weak, 1);
        assert!(j.joins_in(&v, weak, [64, 1, 1], [65, 1, 1], 0));
        assert!(j.joins_in(&v, weak, [64, 1, 1], [64, 1, 2], 2));
        assert!(!j.joins_in(&v, weak, [64, 1, 1], [64, 2, 1], 1));
        let r = joint_connectivity(&v, &mut b, (62, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (31, 11));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v, &j, (62, 0, 0), 1, &[]).cols
        );
        let comps = detached_components(&v, b.reached_cols(), &j, true);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].len(), 11);
        assert!(comps[0].contains(&[64, 1, 1]));
        assert!(!comps[0].contains(&[64, 2, 1]));

        // Remove B's final pin: 0 live pins -> entire 12-voxel child is one piece.
        v.set(63, 2, 1, false);
        assert_eq!(j.weak_seams(&v), 0);
        let r = joint_connectivity(&v, &mut b, (62, 0, 0), 1, &[], &j);
        assert_eq!((r.attached, r.detached), (29, 12));
        let comps = detached_components(&v, b.reached_cols(), &j, false);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].len(), 12);

        // Case 2: +X (across 63/64), +Y, and +Z pins on stud A=[63,1,1] plus +X pin
        // on stud B=[63,0,1], min_pins=3.
        let mut v2 = UnitVol::new(68, 3, 3);
        let mut o2 = vec![0u8; 68 * 3 * 3];
        let mut set2 = |x: u8, y: u8, z: u8, owner: u8| {
            v2.set(x as usize, y as usize, z as usize, true);
            o2[(z as usize * 3 + y as usize) * 68 + x as usize] = owner;
        };
        for z in 0..3u8 {
            for y in 0..3u8 {
                for x in 64..=65u8 {
                    set2(x, y, z, 0);
                }
            }
            for x in 61..=63u8 {
                set2(x, 2, z, 0);
            }
        }
        for y in 0..=1u8 {
            for x in 61..=63u8 {
                set2(x, y, 2, 0);
            }
        }
        for z in 0..=1u8 {
            for y in 0..=1u8 {
                for x in 61..=63u8 {
                    set2(x, y, z, 1);
                }
            }
        }
        let pins2 = vec![
            ([63, 1, 1], 0),
            ([63, 1, 1], 1),
            ([63, 1, 1], 2),
            ([63, 0, 1], 0),
        ];
        let mut j2 = Joints::bind(
            &v2,
            vec!["parent".into(), "child".into()],
            o2,
            pins2,
            vec![],
        )
        .unwrap();
        j2.bind_retention(&v2, &[("parent".into(), "child".into(), 3)])
            .unwrap();
        assert_eq!(
            joint_connectivity(&v2, &mut b, (65, 2, 2), 1, &[], &j2).attached,
            45
        );
        v2.set(63, 2, 1, false);
        v2.set(63, 1, 2, false);
        assert_eq!(j2.weak_seams(&v2), 1);
        let r = joint_connectivity(&v2, &mut b, (65, 2, 2), 1, &[], &j2);
        assert_eq!((r.attached, r.detached), (33, 10));
        v2.set(64, 1, 1, false);
        let weak2 = j2.weak_seams(&v2);
        assert_eq!(weak2, 1);
        assert!(j2.joins_in(&v2, weak2, [62, 1, 1], [63, 1, 1], 0));
        assert!(!j2.joins_in(&v2, weak2, [63, 0, 1], [63, 1, 1], 1));
        let r = joint_connectivity(&v2, &mut b, (65, 2, 2), 1, &[], &j2);
        assert_eq!((r.attached, r.detached), (31, 11));
        let comps = detached_components(&v2, b.reached_cols(), &j2, true);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].len(), 11);
        assert!(comps[0].contains(&[63, 1, 1]));

        // Case 3: cross-word -X stop (`stop_neg[0]` bit 0 at x=64 blocking face to x=63).
        let mut v3 = UnitVol::new(66, 2, 1);
        let mut o3 = Vec::with_capacity(132);
        for y in 0..2u8 {
            for _ in 0..66u8 {
                o3.push(u8::from(y >= 1));
            }
        }
        for y in 0..2usize {
            for x in 63..=65usize {
                v3.set(x, y, 0, true);
            }
        }
        let mut j3 = Joints::bind(
            &v3,
            vec!["parent".into(), "child".into()],
            o3,
            vec![([64, 0, 0], 1), ([65, 0, 0], 1)],
            vec![],
        )
        .unwrap();
        j3.bind_retention(&v3, &[("parent".into(), "child".into(), 2)])
            .unwrap();
        assert_eq!(
            joint_connectivity(&v3, &mut b, (63, 0, 0), 1, &[], &j3).attached,
            6
        );
        v3.set(65, 0, 0, false);
        let weak3 = j3.weak_seams(&v3);
        assert_eq!(weak3, 1);
        assert!(!j3.joins_in(&v3, weak3, [63, 1, 0], [64, 1, 0], 0));
        assert!(!j3.joins_in(&v3, weak3, [64, 1, 0], [65, 1, 0], 0));
        let r = joint_connectivity(&v3, &mut b, (63, 0, 0), 1, &[], &j3);
        assert_eq!((r.attached, r.detached), (3, 2));
        assert_eq!(
            b.reached_cols(),
            &reference_bfs(&v3, &j3, (63, 0, 0), 1, &[]).cols
        );
        v3.set(64, 0, 0, false);
        assert_eq!(j3.weak_seams(&v3), 0);
        let r = joint_connectivity(&v3, &mut b, (63, 0, 0), 1, &[], &j3);
        assert_eq!((r.attached, r.detached), (1, 3));
        let comps = detached_components(&v3, b.reached_cols(), &j3, false);
        assert_eq!(comps.len(), 1);
        assert_eq!(comps[0].len(), 3);
    }

    #[test]
    fn randomized_multiword_matches_reference_and_oracle_bfs() {
        let mut b = CoreBufs::new();
        for nx in [11u8, 64, 65, 128, 130] {
            let (ny, nz) = (5u8, 4u8);
            let cut = if nx >= 129 {
                128
            } else if nx >= 65 {
                64
            } else {
                nx - 2
            };
            let mut v = UnitVol::new(nx, ny, nz);
            let mut owners =
                Vec::with_capacity(usize::from(nx) * usize::from(ny) * usize::from(nz));
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        v.set(x as usize, y as usize, z as usize, true);
                        let owner = if z >= 2 {
                            3
                        } else if y >= 2 {
                            2
                        } else if x >= cut {
                            1
                        } else {
                            0
                        };
                        owners.push(owner);
                    }
                }
            }
            let mut pins = Vec::new();
            for y in 0..2u8 {
                for z in 0..2u8 {
                    pins.push(([cut - 1, y, z], 0));
                }
            }
            for x in [0u8, 2, 4] {
                for z in 0..2u8 {
                    pins.push(([x, 1, z], 1));
                }
            }
            for x in [1u8, 3, 5] {
                for y in 0..2u8 {
                    pins.push(([x, y, 1], 2));
                }
            }
            for x in cut..nx.min(cut + 4) {
                for y in 0..2u8 {
                    pins.push(([x, y, 1], 2));
                }
            }
            for x in [0u8, 2, 4] {
                for y in 2..ny {
                    pins.push(([x, y, 1], 2));
                }
            }
            // Extra unthresholded pin touching a thresholded stud in wing_x.
            pins.push(([cut, 1, 0], 1));

            let mut j = Joints::bind(
                &v,
                vec![
                    "hull".into(),
                    "wing_x".into(),
                    "turret_y".into(),
                    "aft_z".into(),
                ],
                owners,
                pins,
                vec![],
            )
            .unwrap();
            let rules_named = vec![
                ("hull".into(), "wing_x".into(), 2),
                ("hull".into(), "turret_y".into(), 3),
                ("hull".into(), "aft_z".into(), 3),
                ("wing_x".into(), "aft_z".into(), 2),
                ("turret_y".into(), "aft_z".into(), 4),
            ];
            let rules_ids = [(0u8, 1u8, 2u16), (0, 2, 3), (0, 3, 3), (1, 3, 2), (2, 3, 4)];
            j.bind_retention(&v, &rules_named).unwrap();

            let mut rng = 0x51a7_9e31u32 ^ u32::from(nx);
            let mut deleted: Vec<Vec<Cell>> = Vec::new();
            let initial = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
            assert_eq!(initial.attached, v.solid_count());

            for step in 0..12 {
                let mut batch = Vec::new();
                for _ in 0..usize::from(nx) + 12 {
                    let mut pick = |n: u8| {
                        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                        ((rng >> 16) as usize % usize::from(n)) as u8
                    };
                    let c = [pick(nx), pick(ny), pick(nz)];
                    if c != [0, 0, 0] && present(&v, c) {
                        v.set(c[0] as usize, c[1] as usize, c[2] as usize, false);
                        batch.push(c);
                    }
                }
                deleted.push(batch);

                let report = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
                let ref_vol = reference_bfs(&v, &j, (0, 0, 0), 1, &[]);
                let orc_vol = oracle_bfs(&v, &j, &rules_ids, (0, 0, 0), 1, &[]);
                assert_eq!(b.reached_cols(), &ref_vol.cols, "nx {nx} del step {step}");
                assert_eq!(b.reached_cols(), &orc_vol.cols, "nx {nx} del step {step}");
                assert_eq!(report.attached, orc_vol.solid_count());
                assert_eq!(report.detached, v.solid_count() - orc_vol.solid_count());

                let sockets = [[0, 0, 0], [nx - 1, ny - 1, nz - 1]];
                let s_rep = joint_connectivity(&v, &mut b, (0, 0, 0), 0, &sockets, &j);
                let s_orc = oracle_bfs(&v, &j, &rules_ids, (0, 0, 0), 0, &sockets);
                assert_eq!(b.reached_cols(), &s_orc.cols, "nx {nx} sock step {step}");
                assert_eq!(s_rep.attached, s_orc.solid_count());
            }

            // Repair in reverse order and verify oracle parity across every step.
            for (step, batch) in deleted.into_iter().rev().enumerate() {
                for c in batch {
                    v.set(c[0] as usize, c[1] as usize, c[2] as usize, true);
                }
                let report = joint_connectivity(&v, &mut b, (0, 0, 0), 1, &[], &j);
                let ref_vol = reference_bfs(&v, &j, (0, 0, 0), 1, &[]);
                let orc_vol = oracle_bfs(&v, &j, &rules_ids, (0, 0, 0), 1, &[]);
                assert_eq!(b.reached_cols(), &ref_vol.cols, "nx {nx} rep step {step}");
                assert_eq!(b.reached_cols(), &orc_vol.cols, "nx {nx} rep step {step}");
                assert_eq!(report.attached, orc_vol.solid_count());
            }
        }
    }
}
