//! Ordered (position, seed) frontier. Pending hull contacts share spatial
//! bitmap words; nearby propagation seeds share a bounded inline word.
//! Transient chunk-epoch-verified masks avoid repeating voxel reads across
//! both pristine and battle-edited chunks without changing saved bytes or order.
use std::collections::{BTreeMap, BTreeSet};

type Pair = (u64, u64);

const _: () = assert!(std::mem::size_of::<(u128, u64, u8)>() == 32);

#[derive(Default)]
pub(super) struct Cursor {
    synced: bool,
    word: Option<(u64, u64, u64, u64)>,
    nearby: Option<(u64, u128, u64, u8, u8)>,
    branch: Option<Pair>,
}

impl Cursor {
    #[inline]
    pub fn invalidate(&mut self) {
        self.synced = false;
    }
}

#[derive(Clone, Default)]
pub(super) struct Front {
    words: BTreeMap<u64, (u64, u64, u64)>,
    contacts: usize,
    nearby: BTreeMap<u64, (u128, u64, u8)>,
    nearby_len: usize,
    branches: BTreeSet<Pair>,
    verified_profile: Option<([u32; 3], [u16; 4], u8, [u16; 4], u8)>,
    #[cfg(test)]
    reference: Option<BTreeSet<Pair>>,
}

impl Front {
    pub fn len(&self) -> usize {
        #[cfg(test)]
        if let Some(reference) = &self.reference {
            return reference.len();
        }
        self.contacts + self.nearby_len + self.branches.len()
    }
    pub fn words(&self) -> usize {
        self.words.len() + self.nearby.len() + self.branches.len()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    #[inline]
    pub(super) fn has_reference(&self) -> bool {
        #[cfg(test)]
        {
            self.reference.is_some()
        }
        #[cfg(not(test))]
        {
            false
        }
    }
    /// Bind transient verified masks to `(world_dims, f.materials, f.dust_materials)`.
    /// Any change in world dimensions, yielding set, or dust subset clears hints so
    /// every `verified` bit strictly denotes a non-dust physical yielding cell.
    pub(super) fn sync_profile(&mut self, dims: [u32; 3], materials: &[u16], dust: &[u16]) {
        let next = (materials.len() <= 4 && dust.len() <= 4).then(|| {
            let mut mats = [0u16; 4];
            mats[..materials.len()].copy_from_slice(materials);
            mats[..materials.len()].sort_unstable();
            let mut dmats = [0u16; 4];
            dmats[..dust.len()].copy_from_slice(dust);
            dmats[..dust.len()].sort_unstable();
            (dims, mats, materials.len() as u8, dmats, dust.len() as u8)
        });
        if self.verified_profile != next {
            for (_, verified, epoch) in self.words.values_mut() {
                *verified = 0;
                *epoch = 0;
            }
            for (_, epoch, verified) in self.nearby.values_mut() {
                *verified = 0;
                *epoch = 0;
            }
            self.verified_profile = next;
        }
    }
    #[inline]
    pub(super) fn verified_contact_word(&self, word_key: u64, expected_epoch: Option<u64>) -> u64 {
        let Some(ep) = expected_epoch.filter(|&ep| ep != 0 && self.verified_profile.is_some()) else {
            return 0;
        };
        self.words.get(&word_key).map_or(0, |&(mask, verified, w_ep)| {
            if w_ep == ep {
                mask & verified
            } else {
                0
            }
        })
    }
    #[inline]
    pub(super) fn contact_word(&self, word_key: u64) -> u64 {
        self.words.get(&word_key).map_or(0, |&(mask, _, _)| mask)
    }
    #[inline]
    pub(super) fn insert_contact(&mut self, p: u64, ver_epoch: Option<u64>) -> (bool, u64) {
        #[cfg(test)]
        if let Some(reference) = &mut self.reference {
            return (reference.insert((p, p)), 0);
        }
        let (key, bit) = Self::word(p);
        let (mask, verified, epoch) = self.words.entry(key).or_default();
        let fresh = *mask & bit == 0;
        *mask |= bit;
        if let Some(ep) = ver_epoch.filter(|&ep| ep != 0 && self.verified_profile.is_some()) {
            if *epoch != ep {
                *verified = 0;
                *epoch = ep;
            }
            *verified |= bit;
        }
        self.contacts += usize::from(fresh);
        (fresh, *mask)
    }
    #[inline]
    pub(super) fn mark_verified(&mut self, pair: &Pair, ver_epoch: u64, cursor: &mut Cursor) {
        #[cfg(test)]
        if self.reference.is_some() {
            return;
        }
        if ver_epoch == 0 || self.verified_profile.is_none() {
            return;
        }
        if pair.0 == pair.1 {
            let (key, bit) = Self::word(pair.0);
            if let Some((mask, verified, epoch)) = self.words.get_mut(&key) {
                if *mask & bit != 0 {
                    if *epoch != ver_epoch {
                        *verified = 0;
                        *epoch = ver_epoch;
                    }
                    *verified |= bit;
                    if let Some((cw, _, cv, ce)) = &mut cursor.word {
                        if *cw == key {
                            if *ce != ver_epoch {
                                *cv = 0;
                                *ce = ver_epoch;
                            }
                            *cv |= bit;
                        }
                    }
                }
            }
        } else if let Some(code) = Self::relative(*pair) {
            if let Some((word, epoch, verified)) = self.nearby.get_mut(&pair.0) {
                let (index, present) = Self::locate(*word, code);
                if present {
                    if *epoch != ver_epoch {
                        *verified = 0;
                        *epoch = ver_epoch;
                    }
                    *verified |= 1u8 << index;
                    if let Some((cp, _, ce, cv, _)) = &mut cursor.nearby {
                        if *cp == pair.0 {
                            if *ce != ver_epoch {
                                *cv = 0;
                                *ce = ver_epoch;
                            }
                            *cv |= 1u8 << index;
                        }
                    }
                }
            }
        }
    }
    #[inline]
    pub(super) fn clear_word_verified(&mut self, w_key: u64, cursor: &mut Cursor) {
        if let Some((_, verified, epoch)) = self.words.get_mut(&w_key) {
            *verified = 0;
            *epoch = 0;
        }
        if let Some((cw, _, cv, ce)) = &mut cursor.word {
            if *cw == w_key {
                *cv = 0;
                *ce = 0;
            }
        }
    }
    #[inline]
    pub(super) fn clear_nearby_verified(&mut self, p: u64, cursor: &mut Cursor) {
        if let Some((_, epoch, verified)) = self.nearby.get_mut(&p) {
            *verified = 0;
            *epoch = 0;
        }
        if let Some((cp, _, ce, cv, _)) = &mut cursor.nearby {
            if *cp == p {
                *cv = 0;
                *ce = 0;
            }
        }
    }
    fn word(p: u64) -> (u64, u64) {
        (p >> 6, 1 << (p & 63))
    }
    // Storage only, independent of the configured propagation radius. Eight
    // sorted nonzero u16 lanes fit one word. Far seeds and a ninth nearby
    // seed retain their full identity in `branches`; nothing is discarded.
    fn relative((p, seed): Pair) -> Option<u16> {
        if (p | seed) >> 63 != 0 {
            return None;
        }
        let delta = std::array::from_fn::<_, 3, _>(|a| {
            let shift = [42, 21, 0][a];
            ((seed >> shift) & super::FELL_MASK) as i32 - ((p >> shift) & super::FELL_MASK) as i32
        });
        if delta.iter().any(|&v| !(-16..16).contains(&v)) {
            return None;
        }
        Some(
            delta
                .into_iter()
                .fold(0u16, |key, v| (key << 5) | (v + 16) as u16)
                + 1,
        )
    }
    fn absolute(p: u64, relative: u16) -> Pair {
        let code = relative - 1;
        let cell = super::fell_cell(p);
        let seed = std::array::from_fn(|a| cell[a] + i32::from((code >> [10, 5, 0][a]) & 31) - 16);
        (p, super::fell_key(seed))
    }
    fn lane(word: u128, index: usize) -> u16 {
        (word >> (index * 16)) as u16
    }
    fn locate(word: u128, code: u16) -> (usize, bool) {
        for i in 0..8 {
            let lane = Self::lane(word, i);
            if lane == 0 || lane >= code {
                return (i, lane == code);
            }
        }
        (8, false)
    }
    pub fn contains(&self, pair: &Pair) -> bool {
        #[cfg(test)]
        if let Some(reference) = &self.reference {
            return reference.contains(pair);
        }
        if pair.0 != pair.1 {
            if let Some(code) = Self::relative(*pair) {
                if self
                    .nearby
                    .get(&pair.0)
                    .is_some_and(|&(word, _, _)| Self::locate(word, code).1)
                {
                    return true;
                }
            }
            return self.branches.contains(pair);
        }
        let (key, bit) = Self::word(pair.0);
        self.words
            .get(&key)
            .is_some_and(|&(mask, _, _)| mask & bit != 0)
    }
    pub fn insert(&mut self, pair: Pair) -> bool {
        #[cfg(test)]
        if let Some(reference) = &mut self.reference {
            return reference.insert(pair);
        }
        if pair.0 != pair.1 {
            if let Some(code) = Self::relative(pair) {
                // Overflow records stay there even when inline room opens.
                if self.branches.contains(&pair) {
                    return false;
                }
                let (word, _epoch, verified) = self.nearby.entry(pair.0).or_default();
                let (index, present) = Self::locate(*word, code);
                if present {
                    return false;
                }
                if Self::lane(*word, 7) == 0 {
                    let shift = index * 16;
                    let low = *word & ((1u128 << shift) - 1);
                    *word = low
                        | (u128::from(code) << shift)
                        | ((*word & !((1u128 << shift) - 1)) << 16);
                    let v_mask = (1u8 << index) - 1;
                    *verified = (*verified & v_mask) | ((*verified & !v_mask) << 1);
                    self.nearby_len += 1;
                    return true;
                }
            }
            return self.branches.insert(pair);
        }
        self.insert_contact(pair.0, None).0
    }
    pub fn remove(&mut self, pair: &Pair) -> bool {
        #[cfg(test)]
        if let Some(reference) = &mut self.reference {
            return reference.remove(pair);
        }
        if pair.0 != pair.1 {
            if let Some(code) = Self::relative(*pair) {
                if let std::collections::btree_map::Entry::Occupied(mut entry) =
                    self.nearby.entry(pair.0)
                {
                    let (word, ver_epoch, verified) = *entry.get();
                    let (index, present) = Self::locate(word, code);
                    if present {
                        let shift = index * 16;
                        let low = word & ((1u128 << shift) - 1);
                        let high = if index == 7 {
                            0
                        } else {
                            (word >> (shift + 16)) << shift
                        };
                        let next_word = low | high;
                        if next_word == 0 {
                            entry.remove();
                        } else {
                            let v_low = verified & ((1u8 << index) - 1);
                            let v_high = if index == 7 {
                                0
                            } else {
                                (verified >> (index + 1)) << index
                            };
                            let next_v = v_low | v_high;
                            *entry.get_mut() = (
                                next_word,
                                if next_v == 0 { 0 } else { ver_epoch },
                                next_v,
                            );
                        }
                        self.nearby_len -= 1;
                        return true;
                    }
                }
            }
            return self.branches.remove(pair);
        }
        let (key, bit) = Self::word(pair.0);
        let std::collections::btree_map::Entry::Occupied(mut entry) = self.words.entry(key) else {
            return false;
        };
        if entry.get().0 & bit == 0 {
            return false;
        }
        {
            let (mask, verified, epoch) = entry.get_mut();
            *mask &= !bit;
            *verified &= !bit;
            if *verified == 0 {
                *epoch = 0;
            }
        }
        if entry.get().0 == 0 {
            entry.remove();
        }
        self.contacts -= 1;
        true
    }
    /// Remove a pair just yielded by `next_verified` while keeping `cursor`
    /// synchronized in place (avoiding 3-stream `BTreeMap::range` re-seeks on
    /// air/stump/claimed frontier pruning).
    pub(super) fn remove_popped(
        &mut self,
        pair: &Pair,
        next_after: Option<Pair>,
        cursor: &mut Cursor,
    ) -> bool {
        use std::ops::Bound::{Excluded, Unbounded};
        let removed = self.remove(pair);
        #[cfg(test)]
        if self.reference.is_some() {
            cursor.invalidate();
            return removed;
        }
        if !cursor.synced || !removed {
            return removed;
        }
        if pair.0 == pair.1 {
            let w = pair.0 >> 6;
            if let Some((cw, _, cv, ce)) = &mut cursor.word {
                if *cw == w {
                    if let Some(&(_, nv, ne)) = self.words.get(&w) {
                        *cv = nv;
                        *ce = ne;
                    } else {
                        cursor.word = w.checked_add(1).and_then(|nw| {
                            self.words
                                .range(nw..)
                                .next()
                                .map(|(&nw, &(nb, nv, ne))| (nw, nb, nv, ne))
                        });
                    }
                }
            }
        } else if Self::relative(*pair).is_some()
            && cursor.nearby.is_some_and(|(cp, _, _, _, _)| cp == pair.0)
        {
            let p0 = pair.0;
            let same_p = self.nearby.get(&p0).and_then(|&(word, epoch, verified)| {
                for i in 0..8 {
                    let lane = Self::lane(word, i);
                    if lane == 0 {
                        break;
                    }
                    if next_after.is_none_or(|prev| Self::absolute(p0, lane) > prev) {
                        return Some((p0, word, epoch, verified, i as u8));
                    }
                }
                None
            });
            cursor.nearby = same_p.or_else(|| {
                self.nearby
                    .range((Excluded(p0), Unbounded))
                    .find_map(|(&p, &(word, epoch, verified))| {
                        for i in 0..8 {
                            let lane = Self::lane(word, i);
                            if lane == 0 {
                                break;
                            }
                            if next_after.is_none_or(|prev| Self::absolute(p, lane) > prev) {
                                return Some((p, word, epoch, verified, i as u8));
                            }
                        }
                        None
                    })
            });
        }
        #[cfg(debug_assertions)]
        {
            let mut expected = Cursor::default();
            self.sync_cursor(next_after, &mut expected);
            debug_assert_eq!(cursor.word, expected.word);
            debug_assert_eq!(cursor.nearby, expected.nearby);
            debug_assert_eq!(cursor.branch, expected.branch);
        }
        removed
    }
    fn first_contact(&self) -> Option<Pair> {
        let (&word, &(mask, _, _)) = self.words.first_key_value()?;
        let p = (word << 6) | u64::from(mask.trailing_zeros());
        Some((p, p))
    }
    pub fn first(&self) -> Option<Pair> {
        #[cfg(test)]
        if let Some(reference) = &self.reference {
            return reference.first().copied();
        }
        [
            self.first_contact(),
            self.nearby
                .first_key_value()
                .map(|(&p, &(word, _, _))| Self::absolute(p, word as u16)),
            self.branches.first().copied(),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    #[cfg(test)]
    pub fn pop_first(&mut self) -> Option<Pair> {
        #[cfg(test)]
        if let Some(reference) = &mut self.reference {
            return reference.pop_first();
        }
        let pair = self.first()?;
        if pair.0 != pair.1 {
            if let Some(mut entry) = self.nearby.first_entry() {
                if Self::absolute(*entry.key(), entry.get().0 as u16) == pair {
                    {
                        let (word, epoch, verified) = entry.get_mut();
                        *word >>= 16;
                        *verified >>= 1;
                        if *verified == 0 {
                            *epoch = 0;
                        }
                    }
                    if entry.get().0 == 0 {
                        entry.remove();
                    }
                    self.nearby_len -= 1;
                    return Some(pair);
                }
            }
            return self.branches.pop_first();
        }
        let mut entry = self.words.first_entry().expect("contact head");
        let (mask, verified, epoch) = entry.get_mut();
        let lowest = *mask & mask.wrapping_neg();
        *mask &= !lowest;
        *verified &= !lowest;
        if *verified == 0 {
            *epoch = 0;
        }
        if *mask == 0 {
            entry.remove();
        }
        self.contacts -= 1;
        Some(pair)
    }
    /// Ordered successor without walking the prefix of a million-entry
    /// frontier. Used only after a capacity refusal within an atomic phase.
    #[cfg(test)]
    pub fn after(&self, pair: Pair) -> Option<Pair> {
        use std::ops::Bound::{Excluded, Unbounded};
        #[cfg(test)]
        if let Some(reference) = &self.reference {
            return reference.range((Excluded(pair), Unbounded)).next().copied();
        }
        let contact = self
            .words
            .range((pair.0 >> 6)..)
            .find_map(|(&word, &(bits, _, _))| {
                let mut bits = bits;
                while bits != 0 {
                    let p = (word << 6) | u64::from(bits.trailing_zeros());
                    bits &= bits - 1;
                    if (p, p) > pair {
                        return Some((p, p));
                    }
                }
                None
            });
        let nearby = self
            .nearby
            .range(pair.0..)
            .find_map(|(&p, &(word, _, _))| {
                (0..8)
                    .map(|i| Self::lane(word, i))
                    .take_while(|&lane| lane != 0)
                    .map(|lane| Self::absolute(p, lane))
                    .find(|&next| next > pair)
            });
        let branch = self
            .branches
            .range((Excluded(pair), Unbounded))
            .next()
            .copied();
        [contact, nearby, branch].into_iter().flatten().min()
    }
    fn sync_cursor(&self, after: Option<Pair>, cursor: &mut Cursor) {
        use std::ops::Bound::{Excluded, Unbounded};
        if cursor.synced {
            return;
        }
        let start_word = after.map_or(0, |prev| prev.0 >> 6);
        cursor.word = self
            .words
            .range(start_word..)
            .find_map(|(&w, &(mask, verified, epoch))| {
                let valid = if let Some(prev) = after.filter(|prev| (prev.0 >> 6) == w) {
                    let low = prev.0 & 63;
                    if prev.0 > prev.1 {
                        mask & (u64::MAX << low)
                    } else if low == 63 {
                        0
                    } else {
                        mask & (u64::MAX << (low + 1))
                    }
                } else {
                    mask
                };
                (valid != 0).then_some((w, valid, verified, epoch))
            });
        let start_p = after.map_or(0, |prev| prev.0);
        cursor.nearby = self
            .nearby
            .range(start_p..)
            .find_map(|(&p, &(word, epoch, verified))| {
                for i in 0..8 {
                    let lane = Self::lane(word, i);
                    if lane == 0 {
                        break;
                    }
                    if after.is_none_or(|prev| Self::absolute(p, lane) > prev) {
                        return Some((p, word, epoch, verified, i as u8));
                    }
                }
                None
            });
        cursor.branch = match after {
            Some(prev) => self.branches.range((Excluded(prev), Unbounded)).next().copied(),
            None => self.branches.first().copied(),
        };
        cursor.synced = true;
    }
    /// Peek a contiguous run of verified contact bits inside the current word
    /// that strictly precedes any nearby/branch record and fits `max_take`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn peek_verified_contact_run(
        &self,
        after: Option<Pair>,
        max_take: u32,
        cursor: &mut Cursor,
    ) -> Option<(u64, u64, u64, u32, u64, u64, u64)> {
        self.peek_verified_contact_run_bounded(after, max_take, None, cursor)
    }

    pub(super) fn peek_verified_contact_run_bounded(
        &self,
        after: Option<Pair>,
        max_take: u32,
        upper_inclusive: Option<Pair>,
        cursor: &mut Cursor,
    ) -> Option<(u64, u64, u64, u32, u64, u64, u64)> {
        #[cfg(test)]
        if self.reference.is_some() {
            return None;
        }
        if max_take == 0 || self.verified_profile.is_none() {
            return None;
        }
        self.sync_cursor(after, cursor);
        let (w, bits, verified, ver_epoch) = cursor.word?;
        if ver_epoch == 0 {
            return None;
        }
        let bound_mask = if let Some(lim) = upper_inclusive {
            let base_p = w << 6;
            if lim.0 < base_p {
                return None;
            }
            if lim.0 > base_p + 63 {
                u64::MAX
            } else {
                let k = (lim.0 - base_p) as u32;
                if lim.0 <= lim.1 {
                    if k == 63 {
                        u64::MAX
                    } else {
                        (1u64 << (k + 1)) - 1
                    }
                } else if k == 0 {
                    return None;
                } else {
                    (1u64 << k) - 1
                }
            }
        } else {
            u64::MAX
        };
        let unverified = bits & !verified;
        let prefix_mask = if unverified == 0 {
            u64::MAX
        } else {
            (1u64 << unverified.trailing_zeros()) - 1
        };
        let verified_prefix = bits & prefix_mask & bound_mask;
        let avail = verified_prefix.count_ones();
        if avail < 2 {
            return None;
        }
        let (take_bits, take_n) = if avail <= max_take {
            (verified_prefix, avail)
        } else {
            let mut rem = verified_prefix;
            let mut keep = 0u64;
            for _ in 0..max_take {
                let b = rem & rem.wrapping_neg();
                keep |= b;
                rem &= !b;
            }
            (keep, max_take)
        };
        let first_p = (w << 6) | u64::from(take_bits.trailing_zeros());
        let last_p = (w << 6) | (63 - u64::from(take_bits.leading_zeros()));
        let head_nearby = cursor
            .nearby
            .map(|(p, word, _, _, i)| Self::absolute(p, Self::lane(word, usize::from(i))));
        if head_nearby.is_some_and(|hn| hn <= (last_p, last_p))
            || cursor.branch.is_some_and(|hb| hb <= (last_p, last_p))
        {
            return None;
        }
        Some((
            w,
            first_p,
            last_p,
            take_n,
            bits & !take_bits,
            verified,
            ver_epoch,
        ))
    }
    #[inline]
    pub(super) fn advance_contact_word(
        &self,
        w: u64,
        rem_after: u64,
        verified: u64,
        ver_epoch: u64,
        cursor: &mut Cursor,
    ) {
        cursor.word = if rem_after != 0 {
            Some((w, rem_after, verified, ver_epoch))
        } else {
            w.checked_add(1).and_then(|nw| {
                self.words
                    .range(nw..)
                    .next()
                    .map(|(&nw, &(nb, nv, ne))| (nw, nb, nv, ne))
            })
        };
    }
    /// Advance across a contiguous run of verified nearby propagation pairs
    /// starting at `cursor.nearby` (across lanes of `p0` and, when `chunk_claim_free`
    /// holds, consecutive entries in the same `32³` chunk sharing `ep0`), strictly
    /// bounded below `head_word` and `cursor.branch` so 3-way merge order is exact.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn peek_verified_nearby_run(
        &mut self,
        after: Option<Pair>,
        max_take: u32,
        cursor: &mut Cursor,
        dims: [u32; 3],
        check_head: impl FnOnce([i32; 3], u64) -> (bool, bool, bool),
    ) -> Option<(Pair, u32)> {
        self.peek_verified_nearby_run_bounded(after, max_take, None, cursor, dims, check_head)
    }

    pub(super) fn peek_verified_nearby_run_bounded(
        &mut self,
        after: Option<Pair>,
        max_take: u32,
        upper_inclusive: Option<Pair>,
        cursor: &mut Cursor,
        dims: [u32; 3],
        check_head: impl FnOnce([i32; 3], u64) -> (bool, bool, bool),
    ) -> Option<(Pair, u32)> {
        use std::ops::Bound::{Excluded, Unbounded};
        #[cfg(test)]
        if self.reference.is_some() {
            return None;
        }
        if max_take == 0 || self.verified_profile.is_none() {
            return None;
        }
        self.sync_cursor(after, cursor);
        let (p0, word0, ep0, ver0, i0) = cursor.nearby?;
        if ep0 == 0 || (ver0 & (1u8 << i0)) == 0 {
            return None;
        }
        let first_lane = Self::lane(word0, usize::from(i0));
        if first_lane == 0 {
            return None;
        }
        let head_word = cursor.word.map(|(w, bits, _, _)| {
            let wp = (w << 6) | u64::from(bits.trailing_zeros());
            (wp, wp)
        });
        let limit_pair = match (head_word, cursor.branch) {
            (Some(hw), Some(hb)) => Some(hw.min(hb)),
            (Some(hw), None) => Some(hw),
            (None, Some(hb)) => Some(hb),
            (None, None) => None,
        };
        let first_pair = Self::absolute(p0, first_lane);
        if limit_pair.is_some_and(|lim| first_pair >= lim)
            || upper_inclusive.is_some_and(|up| first_pair > up)
        {
            return None;
        }
        let cell0 = super::fell_cell(p0);
        if cell0[0] <= 0
            || cell0[1] <= 0
            || cell0[2] <= 0
            || (cell0[0] as u32) + 1 >= dims[0]
            || (cell0[1] as u32) >= dims[1]
            || (cell0[2] as u32) + 1 >= dims[2]
        {
            self.clear_nearby_verified(p0, cursor);
            return None;
        }
        let (valid_q0, epoch_stale, chunk_claim_free) = check_head(cell0, ep0);
        if epoch_stale {
            self.clear_nearby_verified(p0, cursor);
            return None;
        }
        if !valid_q0 {
            return None;
        }
        let mut last_pair = first_pair;
        let mut take_n = 1u32;
        let mut idx = i0 + 1;
        while idx < 8 && take_n < max_take {
            let lane = Self::lane(word0, usize::from(idx));
            if lane == 0 {
                idx = 8;
                break;
            }
            if (ver0 & (1u8 << idx)) == 0 {
                cursor.nearby = Some((p0, word0, ep0, ver0, idx));
                return Some((last_pair, take_n));
            }
            let pair = Self::absolute(p0, lane);
            if limit_pair.is_some_and(|lim| pair >= lim)
                || upper_inclusive.is_some_and(|up| pair > up)
            {
                cursor.nearby = Some((p0, word0, ep0, ver0, idx));
                return Some((last_pair, take_n));
            }
            last_pair = pair;
            take_n += 1;
            idx += 1;
        }
        if idx < 8 && Self::lane(word0, usize::from(idx)) != 0 {
            cursor.nearby = Some((p0, word0, ep0, ver0, idx));
            return Some((last_pair, take_n));
        }
        let cs = voxel::store::CS as u32;
        let chunk_coord = [
            cell0[0] as u32 / cs,
            cell0[1] as u32 / cs,
            cell0[2] as u32 / cs,
        ];
        let mut iter = self.nearby.range((Excluded(p0), Unbounded));
        if !chunk_claim_free || take_n == max_take {
            cursor.nearby = iter.next().map(|(&np, &(nw, ne, nv))| (np, nw, ne, nv, 0));
            return Some((last_pair, take_n));
        }
        while let Some((&np, &(nword, nep, nver))) = iter.next() {
            let lane0 = Self::lane(nword, 0);
            if lane0 == 0 || nep != ep0 || (nver & 1) == 0 {
                cursor.nearby = Some((np, nword, nep, nver, 0));
                return Some((last_pair, take_n));
            }
            let pair0 = Self::absolute(np, lane0);
            if limit_pair.is_some_and(|lim| pair0 >= lim)
                || upper_inclusive.is_some_and(|up| pair0 > up)
            {
                cursor.nearby = Some((np, nword, nep, nver, 0));
                return Some((last_pair, take_n));
            }
            let ncell = super::fell_cell(np);
            if ncell[0] <= 0
                || ncell[1] <= 0
                || ncell[2] <= 0
                || (ncell[0] as u32) + 1 >= dims[0]
                || (ncell[1] as u32) >= dims[1]
                || (ncell[2] as u32) + 1 >= dims[2]
                || [
                    ncell[0] as u32 / cs,
                    ncell[1] as u32 / cs,
                    ncell[2] as u32 / cs,
                ] != chunk_coord
            {
                cursor.nearby = Some((np, nword, nep, nver, 0));
                return Some((last_pair, take_n));
            }
            last_pair = pair0;
            take_n += 1;
            let mut n_idx = 1u8;
            while n_idx < 8 && take_n < max_take {
                let lane = Self::lane(nword, usize::from(n_idx));
                if lane == 0 {
                    n_idx = 8;
                    break;
                }
                if (nver & (1u8 << n_idx)) == 0 {
                    cursor.nearby = Some((np, nword, nep, nver, n_idx));
                    return Some((last_pair, take_n));
                }
                let pair = Self::absolute(np, lane);
                if limit_pair.is_some_and(|lim| pair >= lim)
                    || upper_inclusive.is_some_and(|up| pair > up)
                {
                    cursor.nearby = Some((np, nword, nep, nver, n_idx));
                    return Some((last_pair, take_n));
                }
                last_pair = pair;
                take_n += 1;
                n_idx += 1;
            }
            if n_idx < 8 && Self::lane(nword, usize::from(n_idx)) != 0 {
                cursor.nearby = Some((np, nword, nep, nver, n_idx));
                return Some((last_pair, take_n));
            }
            if take_n == max_take {
                cursor.nearby = iter.next().map(|(&xp, &(xw, xe, xv))| (xp, xw, xe, xv, 0));
                return Some((last_pair, take_n));
            }
        }
        cursor.nearby = None;
        Some((last_pair, take_n))
    }
    /// Read-only successor returning `(pair, verified_epoch_or_zero)`.
    pub(super) fn next_verified(
        &self,
        after: Option<Pair>,
        cursor: &mut Cursor,
    ) -> Option<(Pair, u64)> {
        use std::ops::Bound::{Excluded, Unbounded};
        #[cfg(test)]
        if self.reference.is_some() {
            let next = match after {
                Some(prev) => self.after(prev),
                None => self.first(),
            };
            return next.map(|p| (p, 0));
        }
        self.sync_cursor(after, cursor);
        let head_word = cursor.word.map(|(w, bits, _, _)| {
            let p = (w << 6) | u64::from(bits.trailing_zeros());
            (p, p)
        });
        let head_nearby = cursor
            .nearby
            .map(|(p, word, _, _, i)| Self::absolute(p, Self::lane(word, usize::from(i))));
        let head_branch = cursor.branch;
        let best = [head_word, head_nearby, head_branch]
            .into_iter()
            .flatten()
            .min()?;
        let ver_epoch = if head_word == Some(best) {
            let (w, mut bits, verified, ep) = cursor.word.unwrap();
            let lowest = bits & bits.wrapping_neg();
            let v = if self.verified_profile.is_some() && (verified & lowest != 0) {
                ep
            } else {
                0
            };
            bits &= !lowest;
            cursor.word = if bits != 0 {
                Some((w, bits, verified, ep))
            } else {
                w.checked_add(1).and_then(|nw| {
                    self.words
                        .range(nw..)
                        .next()
                        .map(|(&nw, &(nb, nv, ne))| (nw, nb, nv, ne))
                })
            };
            v
        } else if head_nearby == Some(best) {
            let (p, word, ep, verified, i) = cursor.nearby.unwrap();
            let v = if self.verified_profile.is_some() && (verified & (1u8 << i) != 0) {
                ep
            } else {
                0
            };
            let next_i = i + 1;
            cursor.nearby = if next_i < 8 && Self::lane(word, usize::from(next_i)) != 0 {
                Some((p, word, ep, verified, next_i))
            } else {
                p.checked_add(1).and_then(|np| {
                    self.nearby
                        .range(np..)
                        .next()
                        .map(|(&np, &(nw, ne, nv))| (np, nw, ne, nv, 0))
                })
            };
            v
        } else {
            cursor.branch = self
                .branches
                .range((Excluded(best), Unbounded))
                .next()
                .copied();
            0
        };
        Some((best, ver_epoch))
    }
    /// Read-only successor using cached per-stream heads inside an atomic call.
    /// Call `cursor.invalidate()` whenever `Front` is mutated (`insert`/`remove`).
    #[cfg(test)]
    pub(super) fn next(&self, after: Option<Pair>, cursor: &mut Cursor) -> Option<Pair> {
        self.next_verified(after, cursor).map(|(pair, _)| pair)
    }
    pub fn iter(&self) -> impl Iterator<Item = Pair> + '_ {
        let mut words = self.words.iter();
        let (mut key, mut mask) = (0, 0u64);
        let mut contacts = std::iter::from_fn(move || {
            if mask == 0 {
                let (&next_key, &(next_mask, _, _)) = words.next()?;
                key = next_key;
                mask = next_mask;
            }
            let p = (key << 6) | u64::from(mask.trailing_zeros());
            mask &= mask - 1;
            Some((p, p))
        })
        .peekable();
        let mut branches = self.branches.iter().copied().peekable();
        let mut nearby = self
            .nearby
            .iter()
            .flat_map(|(&p, &(word, _, _))| {
                (0..8)
                    .map(move |i| Self::lane(word, i))
                    .take_while(|&code| code != 0)
                    .map(move |code| Self::absolute(p, code))
            })
            .peekable();
        #[cfg(test)]
        let mut reference = self.reference.as_ref().map(|r| r.iter());
        std::iter::from_fn(move || {
            #[cfg(test)]
            if let Some(reference) = &mut reference {
                return reference.next().copied();
            }
            let next = [contacts.peek(), nearby.peek(), branches.peek()]
                .into_iter()
                .flatten()
                .min()
                .copied()?;
            if contacts.peek() == Some(&next) {
                contacts.next()
            } else if nearby.peek() == Some(&next) {
                nearby.next()
            } else {
                branches.next()
            }
        })
    }
    #[cfg(test)]
    pub fn reference(pairs: impl IntoIterator<Item = Pair>) -> Self {
        let mut reference = BTreeSet::new();
        for pair in pairs {
            reference.insert(pair);
        }
        Self {
            reference: Some(reference),
            ..Self::default()
        }
    }
}
impl FromIterator<Pair> for Front {
    fn from_iter<T: IntoIterator<Item = Pair>>(iter: T) -> Self {
        let mut result = Self::default();
        for pair in iter {
            result.insert(pair);
        }
        result
    }
}
#[cfg(test)]
#[path = "range_felling_front_tests.rs"]
mod tests;
