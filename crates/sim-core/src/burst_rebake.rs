//! Deterministic ground re-baking of settled natural mineral debris (ADR-914).
//!
//! When the resting fragment pool exceeds `rebake_resting_threshold`, settled,
//! unpainted, world-scale natural mineral chips (`rebake_materials`) whose
//! target cells are unobstructed `AIR` with direct vertical support bake back
//! into `World` terrain. Their container matter transfers back to `e.ground`
//! and is reverse-revealed via [`crate::matter::Ledger::unreveal_ground`], so
//! `Ledger::balanced()` holds without sink loss and without inflating
//! `Ledger::initial` across repeated `blast -> rebake -> dig/blast` cycles.
use super::*;
use std::collections::{BTreeSet, VecDeque};

struct RebakeCandidate {
    id: u64,
    held: u32,
    material: u16,
    amount: u64,
    cells: Vec<[u32; 3]>,
}

impl Bursts {
    /// Count settled (`parkable()`) pieces that [`Self::drain_settled_natural_rebake`]
    /// cannot rebake without an external event under `(cell_budget, allowed_materials)`
    /// in the current `world`. Checks intrinsic eligibility, ledger ground deposit
    /// headroom, fixed-pose voxel projection off the immutable world frame, solid/pending-fill
    /// collisions, settled-fragment cell overlaps, stationary external blockers, and
    /// bottom-up vertical support closure.
    pub(crate) fn non_rebakeable_parkable_count(
        &mut self,
        world: &voxel::World,
        e: &Economy,
        blast_tuning: &Blast,
        cell_budget: usize,
        allowed_materials: &[u16],
        permanently_blocked: impl Fn([u32; 3]) -> bool,
    ) -> usize {
        if self.fragments.is_empty() {
            return 0;
        }
        if cell_budget == 0 || allowed_materials.is_empty() {
            return self.total_parkable();
        }
        self.index.ensure_synced(&self.fragments, blast_tuning.pile_cell);
        let mut mat_bits = 0u64;
        let mut has_wide_mat = false;
        for &m in allowed_materials {
            if m < 64 {
                mat_bits |= 1u64 << m;
            } else {
                has_wide_mat = true;
            }
        }
        let material_allowed = |mat: u16| -> bool {
            if matches!(mat, 0 | 2 | 3 | 4 | 5 | 9 | 11 | 13 | 14 | 16) {
                return false;
            }
            let in_list = if mat < 64 {
                (mat_bits & (1u64 << mat)) != 0
            } else {
                has_wide_mat && allowed_materials.contains(&mat)
            };
            in_list
                && e.mats
                    .get(mat)
                    .is_some_and(|d| d.fuel == 0 && !d.harmful && d.density > 0)
        };
        let max_held = self.fragments.iter().map(|f| f.held).max().unwrap_or(0);
        let all_synced_unique = self.index.has_unique_held
            && self
                .index
                .synced_prefix_if_valid(&self.fragments)
                .is_ok_and(|(len, _)| len == self.fragments.len());
        let (dense_held, sparse_held) = if all_synced_unique {
            (None, None)
        } else if max_held < 262_144 {
            let mut dense = vec![0u8; max_held as usize + 1];
            for other in &self.fragments {
                let slot = &mut dense[other.held as usize];
                *slot = slot.saturating_add(1).min(2);
            }
            (Some(dense), None)
        } else {
            let mut counts = std::collections::BTreeMap::new();
            for other in &self.fragments {
                let entry = counts.entry(other.held).or_insert(0u8);
                *entry = (*entry).saturating_add(1).min(2);
            }
            (None, Some(counts))
        };
        let held_is_unique = |id: u32| -> bool {
            if let Some(d) = &dense_held {
                d.get(id as usize).copied() == Some(1)
            } else if let Some(s) = &sparse_held {
                s.get(&id).copied() == Some(1)
            } else {
                true
            }
        };
        struct PlacementCand {
            frag_idx: usize,
            min_y: u32,
            id: u64,
            amount: u64,
            cells: Vec<[u32; 3]>,
        }
        let mut parkable_total = 0usize;
        let mut candidates: Vec<PlacementCand> = Vec::new();
        let mut local_cells = [[0u32; 3]; 64];

        for (frag_idx, f) in self.fragments.iter().enumerate() {
            if !f.parkable() {
                continue;
            }
            parkable_total += 1;
            let count = f.count as usize;
            let per = e.per_voxel(f.material);
            let expected_amount = u64::from(f.count).saturating_mul(per);
            if !(f.paint.is_none()
                && f.mm == voxel::unit::WORLD_MM
                && f.shape != 0
                && f.count > 0
                && f.count <= 64
                && count <= cell_budget
                && f.count == f.shape.count_ones()
                && material_allowed(f.material)
                && !self.molten.cells.contains_key(&f.id)
                && per > 0
                && held_is_unique(f.held)
                && e.ledger.held(f.held) == expected_amount
                && e.ledger.can_deposit_ground(e.ground, expected_amount))
            {
                continue;
            }
            let side = usize::from(f.side.clamp(1, 4));
            let centre = arr(shape_centre(f.shape, f.side));
            let mut mask = f.shape;
            let mut out_len = 0usize;
            let mut valid = true;
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if bit >= side * side * side || out_len >= 64 {
                    valid = false;
                    break;
                }
                let local = ijk(bit, side);
                let world_centre = f
                    .position
                    .add(f.basis[0].scale(Fx::from_int(local[0]).sub(centre[0])))
                    .add(f.basis[1].scale(Fx::from_int(local[1]).sub(centre[1])))
                    .add(f.basis[2].scale(Fx::from_int(local[2]).sub(centre[2])));
                let iq = [
                    world_centre.x.to_int_trunc(),
                    world_centre.y.to_int_trunc(),
                    world_centre.z.to_int_trunc(),
                ];
                if iq[0] < 1
                    || iq[1] < 1
                    || iq[2] < 1
                    || (iq[0] as u32) + 1 >= world.nx
                    || (iq[1] as u32) + 1 >= world.ny
                    || (iq[2] as u32) + 1 >= world.nz
                {
                    valid = false;
                    break;
                }
                let p = [iq[0] as u32, iq[1] as u32, iq[2] as u32];
                if local_cells[..out_len].contains(&p)
                    || world.on_frame(p[0], p[1], p[2])
                    || world.projected_solid(p[0], p[1], p[2])
                    || permanently_blocked(p)
                {
                    valid = false;
                    break;
                }
                local_cells[out_len] = p;
                out_len += 1;
            }
            if !valid || out_len != count {
                continue;
            }
            let slice = &mut local_cells[..out_len];
            slice.sort_unstable_by_key(|&q| (q[1], q[2], q[0]));
            candidates.push(PlacementCand {
                frag_idx,
                min_y: slice[0][1],
                id: f.id,
                amount: expected_amount,
                cells: slice.to_vec(),
            });
        }

        // Deterministic `O(N + C log K)` cell-refcounted dependency worklist (no upfront
        // candidate sort, no `Θ(K²)` pairwise fragment edges, and no `Vec::contains` scans):
        // - `candidates` stays in deterministic `self.fragments` order (`O(K)`); ordering by
        //   `(min_y, amount, id)` happens ONLY inside `ready_heap` for non-overlapped ready
        //   candidates, so `K` fragments sharing one cell reject in `O(K)` even with arbitrary
        //   uncorrelated IDs.
        // - Each distinct candidate target cell `pid` has either a single owner `ci` or
        //   `MULTI_OWNER` (`>= 2` candidates claiming the same target voxel mutually deadlock
        //   each other and are marked `permanently_overlapped` in `O(1)` without scanning).
        // - For each singly-owned target cell `pid`, `for_each_settled_hitting_cell` runs
        //   at most once on `p`, short-circuiting immediately if any non-candidate or already
        //   `permanently_overlapped` candidate hits `p`, and deduplicating grazing candidates
        //   in `O(1)` via `seen_pid_stamp`.
        let k = candidates.len();
        if k == 0 {
            return parkable_total;
        }
        let max_slot = candidates
            .iter()
            .filter_map(|c| self.index.settled_slot_of(c.frag_idx))
            .max()
            .unwrap_or(0) as usize;
        let mut slot_to_cand = vec![u32::MAX; max_slot + 1];
        for (ci, cand) in candidates.iter().enumerate() {
            if let Some(slot) = self.index.settled_slot_of(cand.frag_idx) {
                slot_to_cand[slot as usize] = ci as u32;
            }
        }

        const MULTI_OWNER: usize = usize::MAX;
        let mut cell_to_pid: std::collections::BTreeMap<[u32; 3], usize> =
            std::collections::BTreeMap::new();
        let mut pid_coords: Vec<[u32; 3]> = Vec::new();
        let mut pid_owner: Vec<usize> = Vec::new();
        let mut permanently_overlapped: Vec<bool> = vec![false; k];

        for (ci, cand) in candidates.iter().enumerate() {
            for &p in &cand.cells {
                match cell_to_pid.get(&p).copied() {
                    Some(existing_pid) => {
                        let prev_owner = pid_owner[existing_pid];
                        if prev_owner != MULTI_OWNER {
                            permanently_overlapped[prev_owner] = true;
                            pid_owner[existing_pid] = MULTI_OWNER;
                        }
                        permanently_overlapped[ci] = true;
                    }
                    None => {
                        let new_pid = pid_coords.len();
                        cell_to_pid.insert(p, new_pid);
                        pid_coords.push(p);
                        pid_owner.push(ci);
                    }
                }
            }
        }

        let num_pids = pid_coords.len();
        let mut pid_other_hitters: Vec<u32> = vec![0; num_pids];
        let mut cand_grazed_pids: Vec<Vec<usize>> = vec![Vec::new(); k];
        let mut seen_pid_stamp: Vec<usize> = vec![0; k];
        let mut pending_blockers: Vec<u32> = vec![0; k];
        let mut support_cursor: Vec<usize> = vec![0; k];
        let mut wait_support: std::collections::BTreeMap<[u32; 3], Vec<usize>> =
            std::collections::BTreeMap::new();

        for pid in 0..num_pids {
            let owner_ci = pid_owner[pid];
            if owner_ci == MULTI_OWNER || permanently_overlapped[owner_ci] {
                continue;
            }
            let p = pid_coords[pid];
            let owner_frag_idx = candidates[owner_ci].frag_idx as u32;
            let stamp = pid + 1;
            let mut hard_blocked = false;
            let mut grazers = 0u32;
            self.index
                .for_each_settled_hitting_cell(p, owner_frag_idx, |other_slot| {
                    let other_ci = slot_to_cand
                        .get(other_slot as usize)
                        .copied()
                        .unwrap_or(u32::MAX);
                    if other_ci == u32::MAX || permanently_overlapped[other_ci as usize] {
                        hard_blocked = true;
                        return false;
                    }
                    let oci = other_ci as usize;
                    if oci != owner_ci && seen_pid_stamp[oci] != stamp {
                        seen_pid_stamp[oci] = stamp;
                        cand_grazed_pids[oci].push(pid);
                        grazers += 1;
                    }
                    true
                });
            if hard_blocked {
                permanently_overlapped[owner_ci] = true;
            } else if grazers > 0 {
                pid_other_hitters[pid] = grazers;
                pending_blockers[owner_ci] += 1;
            }
        }

        for (ci, cand) in candidates.iter().enumerate() {
            if permanently_overlapped[ci] {
                continue;
            }
            let mut idx = 0usize;
            while idx < cand.cells.len() {
                let q = cand.cells[idx];
                let supported = q[1] == 1 || {
                    let below = [q[0], q[1] - 1, q[2]];
                    world.projected_solid(below[0], below[1], below[2])
                        || cand.cells[..idx].contains(&below)
                };
                if !supported {
                    break;
                }
                idx += 1;
            }
            support_cursor[ci] = idx;
            if idx < cand.cells.len() {
                let q = cand.cells[idx];
                pending_blockers[ci] += 1;
                wait_support
                    .entry([q[0], q[1] - 1, q[2]])
                    .or_default()
                    .push(ci);
            }
        }

        let mut ready_heap: std::collections::BinaryHeap<std::cmp::Reverse<(u32, u64, u64, usize)>> =
            std::collections::BinaryHeap::new();
        for (ci, cand) in candidates.iter().enumerate() {
            if !permanently_overlapped[ci] && pending_blockers[ci] == 0 {
                ready_heap.push(std::cmp::Reverse((cand.min_y, cand.amount, cand.id, ci)));
            }
        }

        let mut supported_cells: BTreeSet<[u32; 3]> = BTreeSet::new();
        let mut staged_ground_total = 0u64;
        let mut rebakeable_count = 0usize;
        while let Some(std::cmp::Reverse((_, _, _, ci))) = ready_heap.pop() {
            let cand = &candidates[ci];
            if cand.cells.iter().any(|q| supported_cells.contains(q)) {
                continue;
            }
            let Some(next_ground_total) = staged_ground_total.checked_add(cand.amount) else {
                continue;
            };
            if !e.ledger.can_deposit_ground(e.ground, next_ground_total) {
                continue;
            }
            staged_ground_total = next_ground_total;
            rebakeable_count += 1;

            for &gpid in &cand_grazed_pids[ci] {
                let owner = pid_owner[gpid];
                if owner == MULTI_OWNER || permanently_overlapped[owner] {
                    continue;
                }
                pid_other_hitters[gpid] -= 1;
                if pid_other_hitters[gpid] == 0 {
                    pending_blockers[owner] -= 1;
                    if pending_blockers[owner] == 0 {
                        let dc = &candidates[owner];
                        ready_heap.push(std::cmp::Reverse((dc.min_y, dc.amount, dc.id, owner)));
                    }
                }
            }

            for &q in &cand.cells {
                supported_cells.insert(q);
            }
            for &q in &cand.cells {
                let Some(waiters) = wait_support.remove(&q) else {
                    continue;
                };
                for dep in waiters {
                    if permanently_overlapped[dep] {
                        continue;
                    }
                    let dc = &candidates[dep];
                    let mut idx = support_cursor[dep];
                    while idx < dc.cells.len() {
                        let dq = dc.cells[idx];
                        let supported = dq[1] == 1 || {
                            let below = [dq[0], dq[1] - 1, dq[2]];
                            world.projected_solid(below[0], below[1], below[2])
                                || dc.cells[..idx].contains(&below)
                                || supported_cells.contains(&below)
                        };
                        if !supported {
                            break;
                        }
                        idx += 1;
                    }
                    support_cursor[dep] = idx;
                    if idx < dc.cells.len() {
                        let dq = dc.cells[idx];
                        wait_support
                            .entry([dq[0], dq[1] - 1, dq[2]])
                            .or_default()
                            .push(dep);
                    } else {
                        pending_blockers[dep] -= 1;
                        if pending_blockers[dep] == 0 {
                            ready_heap.push(std::cmp::Reverse((dc.min_y, dc.amount, dc.id, dep)));
                        }
                    }
                }
            }
        }
        parkable_total.saturating_sub(rebakeable_count)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn drain_settled_natural_rebake(
        &mut self,
        world: &mut voxel::World,
        e: &mut Economy,
        blast_tuning: &Blast,
        resting_threshold: usize,
        batch_hysteresis: usize,
        cell_budget: usize,
        allowed_materials: &[u16],
        reclaim_busy: &BTreeSet<u64>,
        blocked: impl Fn([u32; 3]) -> bool,
    ) -> Vec<([u32; 3], u16)> {
        if self.fragments.is_empty() {
            self.rebake_cursor_id = None;
            return Vec::new();
        }
        let min_parked = resting_threshold.saturating_add(batch_hysteresis.max(1));
        if cell_budget == 0
            || allowed_materials.is_empty()
            || self.fragments.len() < min_parked
        {
            return Vec::new();
        }
        let pools = self.fragment_pools(blast_tuning);
        if pools.parked < min_parked {
            return Vec::new();
        }
        let max_pieces = pools.parked - resting_threshold;
        let mut mat_bits = 0u64;
        let mut has_wide_mat = false;
        for &m in allowed_materials {
            if m < 64 {
                mat_bits |= 1u64 << m;
            } else {
                has_wide_mat = true;
            }
        }
        let material_allowed = |mat: u16| -> bool {
            if matches!(mat, 0 | 2 | 3 | 4 | 5 | 9 | 11 | 13 | 14 | 16) {
                return false;
            }
            let in_list = if mat < 64 {
                (mat_bits & (1u64 << mat)) != 0
            } else {
                has_wide_mat && allowed_materials.contains(&mat)
            };
            in_list
                && e.mats
                    .get(mat)
                    .is_some_and(|d| d.fuel == 0 && !d.harmful && d.density > 0)
        };

        self.index.ensure_synced(&self.fragments, blast_tuning.pile_cell);
        let unique_held = self.index.has_unique_held;
        enum HeldCounts {
            Dense(Vec<u8>),
            Sparse(std::collections::BTreeMap<u32, u8>),
        }
        impl HeldCounts {
            #[inline]
            fn is_unique(&self, id: u32) -> bool {
                match self {
                    Self::Dense(v) => v.get(id as usize).copied() == Some(1),
                    Self::Sparse(m) => m.get(&id).copied() == Some(1),
                }
            }
        }
        let held_counts: Option<HeldCounts> = (!unique_held).then(|| {
            let max_held = self.fragments.iter().map(|f| f.held).max().unwrap_or(0);
            if max_held < 262_144 {
                let mut dense = vec![0u8; max_held as usize + 1];
                for other in &self.fragments {
                    let slot = &mut dense[other.held as usize];
                    *slot = slot.saturating_add(1).min(2);
                }
                HeldCounts::Dense(dense)
            } else {
                let mut counts = std::collections::BTreeMap::new();
                for other in &self.fragments {
                    let entry = counts.entry(other.held).or_insert(0u8);
                    *entry = (*entry).saturating_add(1).min(2);
                }
                HeldCounts::Sparse(counts)
            }
        });
        let mut pending_transfers: BTreeSet<[u32; 3]> = BTreeSet::new();
        if world.transfers_queued() > 0 {
            for tr in world.transfers() {
                pending_transfers.insert([tr.x, tr.y, tr.z]);
            }
        }
        let n = self.fragments.len();
        let inspect_cap = cell_budget.saturating_mul(8).max(512).min(n);
        let unsorted_order: Option<Vec<usize>> =
            if !self.fragments.windows(2).all(|w| w[0].id < w[1].id) {
                let mut order: Vec<usize> = (0..n).collect();
                order.sort_by_key(|&idx| (self.fragments[idx].id, idx));
                Some(order)
            } else {
                None
            };
        let start = match (&unsorted_order, self.rebake_cursor_id) {
            (_, None) => 0,
            (Some(order), Some(cursor)) => {
                order.partition_point(|&idx| self.fragments[idx].id <= cursor) % n
            }
            (None, Some(cursor)) => {
                self.fragments.partition_point(|f| f.id <= cursor) % n
            }
        };
        let mut next_cursor: Option<u64> = None;
        let mut staged_targets: BTreeSet<[u32; 3]> = BTreeSet::new();
        let mut selected: Vec<RebakeCandidate> = Vec::new();
        let mut staged_ground_total = 0u64;
        let mut used_cells = 0usize;
        let mut local_cells = [[0u32; 3]; 64];

        for step in 0..inspect_cap {
            if used_cells >= cell_budget || selected.len() >= max_pieces {
                break;
            }
            let pos = (start + step) % n;
            let frag_idx = unsorted_order.as_ref().map_or(pos, |order| order[pos]);
            let f = &self.fragments[frag_idx];
            next_cursor = Some(f.id);
            if !f.resting
                || f.velocity != V3::ZERO
                || f.paint.is_some()
                || f.chunk.is_some()
                || f.mm != voxel::unit::WORLD_MM
                || f.shape == 0
                || f.count == 0
                || f.count > 64
                || f.count != f.shape.count_ones()
                || !material_allowed(f.material)
                || self.molten.cells.contains_key(&f.id)
                || reclaim_busy.contains(&f.id)
            {
                continue;
            }
            let count = f.count as usize;
            if used_cells + count > cell_budget {
                continue;
            }
            if let Some(counts) = &held_counts {
                if !counts.is_unique(f.held) {
                    continue;
                }
            }
            let per = e.per_voxel(f.material);
            if per == 0 {
                continue;
            }
            let expected_amount = u64::from(f.count).saturating_mul(per);
            let Some(next_ground_total) = staged_ground_total.checked_add(expected_amount) else {
                continue;
            };
            if e.ledger.held(f.held) != expected_amount
                || !e.ledger.can_deposit_ground(e.ground, next_ground_total)
            {
                continue;
            }
            let side = usize::from(f.side.clamp(1, 4));
            let centre = arr(shape_centre(f.shape, f.side));
            let mut mask = f.shape;
            let mut out_len = 0usize;
            let mut valid = true;
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if bit >= side * side * side || out_len >= 64 {
                    valid = false;
                    break;
                }
                let local = ijk(bit, side);
                let world_centre = f
                    .position
                    .add(f.basis[0].scale(Fx::from_int(local[0]).sub(centre[0])))
                    .add(f.basis[1].scale(Fx::from_int(local[1]).sub(centre[1])))
                    .add(f.basis[2].scale(Fx::from_int(local[2]).sub(centre[2])));
                let iq = [
                    world_centre.x.to_int_trunc(),
                    world_centre.y.to_int_trunc(),
                    world_centre.z.to_int_trunc(),
                ];
                if iq[0] < 1
                    || iq[1] < 1
                    || iq[2] < 1
                    || (iq[0] as u32) + 1 >= world.nx
                    || (iq[1] as u32) + 1 >= world.ny
                    || (iq[2] as u32) + 1 >= world.nz
                {
                    valid = false;
                    break;
                }
                let p = [iq[0] as u32, iq[1] as u32, iq[2] as u32];
                if local_cells[..out_len].contains(&p)
                    || staged_targets.contains(&p)
                    || world.solid(p[0], p[1], p[2])
                    || world.on_frame(p[0], p[1], p[2])
                    || world.has_pending_dig(p[0], p[1], p[2])
                    || pending_transfers.contains(&p)
                    || self.claimed(p)
                    || self.index.cell_has_other_settled(p, frag_idx as u32)
                    || blocked(p)
                {
                    valid = false;
                    break;
                }
                local_cells[out_len] = p;
                out_len += 1;
            }
            if !valid || out_len != count {
                continue;
            }
            let slice = &mut local_cells[..out_len];
            slice.sort_unstable_by_key(|&q| (q[1], q[2], q[0]));
            let mut all_supported = true;
            for idx in 0..slice.len() {
                let q = slice[idx];
                let supported = q[1] == 1 || {
                    let below = [q[0], q[1] - 1, q[2]];
                    world.solid(below[0], below[1], below[2]) || slice[..idx].contains(&below)
                };
                if !supported {
                    all_supported = false;
                    break;
                }
            }
            if !all_supported {
                continue;
            }
            for &q in slice.iter() {
                staged_targets.insert(q);
            }
            staged_ground_total = next_ground_total;
            used_cells += out_len;
            selected.push(RebakeCandidate {
                id: f.id,
                held: f.held,
                material: f.material,
                amount: expected_amount,
                cells: slice.to_vec(),
            });
        }

        if selected.is_empty() {
            self.rebake_cursor_id = if self.fragments.is_empty() {
                None
            } else {
                next_cursor.or(self.rebake_cursor_id)
            };
            return Vec::new();
        }

        // Canonical ascending piece-ID order keeps container retirement and
        // `World` transfers independent of the tick-rotated inspection start.
        selected.sort_unstable_by_key(|c| c.id);
        let mut seen_held = BTreeSet::new();
        selected.retain(|cand| seen_held.insert(cand.held));

        let applied_begin = world.edits().len();
        for cand in &selected {
            for &p in &cand.cells {
                world.queue_transfer(voxel::Edit::replace_if(
                    p[0],
                    p[1],
                    p[2],
                    voxel::store::AIR,
                    cand.material,
                ));
            }
        }
        world.flush_transfers();
        let applied_slice = &world.edits()[applied_begin..];
        self.index.notify_world_edits(applied_slice);
        let mut applied_cells: BTreeSet<[u32; 3]> = BTreeSet::new();
        for ed in applied_slice {
            if ed.mat != voxel::store::AIR {
                applied_cells.insert([ed.x, ed.y, ed.z]);
            }
        }

        let mut taken = BTreeSet::new();
        let mut edits = Vec::with_capacity(used_cells);
        for cand in selected {
            let applied_count = cand
                .cells
                .iter()
                .filter(|p| applied_cells.contains(*p))
                .count();
            debug_assert!(
                applied_count == 0 || applied_count == cand.cells.len(),
                "multi-cell rebake candidate partially applied ({applied_count}/{})",
                cand.cells.len()
            );
            if applied_count != cand.cells.len() {
                continue;
            }
            taken.insert(cand.held);
            let moved = e.ledger.transfer(cand.held, e.ground, cand.amount);
            assert_eq!(moved, cand.amount, "rebake transfers exact debris quantum");
            assert!(
                e.ledger.unreveal_ground(e.ground, cand.amount),
                "rebake unreveals exact natural ground quantum"
            );
            for p in cand.cells {
                edits.push((p, cand.material));
            }
        }
        if !taken.is_empty() {
            self.retire_reclaimed(e, &taken);
        }
        self.rebake_cursor_id = if self.fragments.is_empty() {
            None
        } else {
            next_cursor.or(self.rebake_cursor_id)
        };
        let _ = VecDeque::<u8>::new;
        edits
    }

    /// Weather oldest settled non-reclaim-busy small fragments (`wood / slag / armor chips`)
    /// into `Sink::Pulverised` ONLY when parkable sleepers actually overflow the hard
    /// `autonomous_pool_caps` resting ceiling (`total_parkable > max_resting_fragments`
    /// once `max_resting_fragments` has reached `cap_resting`), so every retired piece
    /// directly frees one `working` slot without ever destroying parked rubble when
    /// `parked` is still below its ceiling.
    pub(crate) fn drain_settled_autonomous_overflow(
        &mut self,
        e: &mut Economy,
        blast_tuning: &Blast,
        autonomous_pool_caps: [u32; 4],
        reclaim_busy: &BTreeSet<u64>,
    ) -> usize {
        if self.fragments.is_empty() {
            return 0;
        }
        let [_cap_flying, _cap_working, cap_resting, _cap_claims] = autonomous_pool_caps;
        let max_resting_limit =
            cap_resting.min(u32::MAX.saturating_sub(blast_tuning.max_fragments));
        if blast_tuning.max_resting_fragments < max_resting_limit {
            return 0;
        }
        let max_resting = blast_tuning.max_resting_fragments as usize;
        let total_parkable = self.total_parkable();
        let overflow = total_parkable.saturating_sub(max_resting);
        if overflow == 0 {
            return 0;
        }
        let retire_budget = overflow.min(256);

        self.index.ensure_synced(&self.fragments, blast_tuning.pile_cell);
        let unique_held = self.index.has_unique_held;
        enum HeldCounts {
            Dense(Vec<u8>),
            Sparse(std::collections::BTreeMap<u32, u8>),
        }
        impl HeldCounts {
            #[inline]
            fn is_unique(&self, id: u32) -> bool {
                match self {
                    Self::Dense(v) => v.get(id as usize).copied() == Some(1),
                    Self::Sparse(m) => m.get(&id).copied() == Some(1),
                }
            }
        }
        let held_counts: Option<HeldCounts> = (!unique_held).then(|| {
            let max_held = self.fragments.iter().map(|f| f.held).max().unwrap_or(0);
            if max_held < 262_144 {
                let mut dense = vec![0u8; max_held as usize + 1];
                for other in &self.fragments {
                    let slot = &mut dense[other.held as usize];
                    *slot = slot.saturating_add(1).min(2);
                }
                HeldCounts::Dense(dense)
            } else {
                let mut counts = std::collections::BTreeMap::new();
                for other in &self.fragments {
                    let entry = counts.entry(other.held).or_insert(0u8);
                    *entry = (*entry).saturating_add(1).min(2);
                }
                HeldCounts::Sparse(counts)
            }
        });

        let mut candidates: Vec<(u64, u32)> = Vec::new();
        for f in &self.fragments {
            if !f.resting
                || f.velocity != V3::ZERO
                || f.chunk.is_some()
                || self.molten.cells.contains_key(&f.id)
                || reclaim_busy.contains(&f.id)
            {
                continue;
            }
            if let Some(counts) = &held_counts {
                if !counts.is_unique(f.held) {
                    continue;
                }
            }
            if e.ledger.held(f.held) == 0 {
                continue;
            }
            candidates.push((f.id, f.held));
            if candidates.len() >= 1024 {
                break;
            }
        }
        if candidates.is_empty() {
            return 0;
        }
        candidates.sort_unstable_by_key(|&(id, _)| id);
        let mut taken = BTreeSet::new();
        for &(_id, held) in candidates.iter().take(retire_budget) {
            if taken.insert(held) {
                e.ledger
                    .sink(held, u64::MAX, crate::matter::Sink::Pulverised);
            }
        }
        let retired = taken.len();
        if retired > 0 {
            self.retire_reclaimed(e, &taken);
        }
        retired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FlatGround;
    impl voxel::Generator for FlatGround {
        fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
            if y < 12 { 1 } else { 0 }
        }
    }

    fn test_tuning() -> crate::Tuning {
        crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap()
    }

    fn test_economy() -> Economy {
        let mats = modding::data::materials_from_ron(include_str!(
            "../../../data/range-materials.ron"
        ))
        .unwrap();
        Economy::new(modding::Kinds::new(), mats, 2, &test_tuning())
    }

    fn test_world() -> voxel::World {
        voxel::World::new(64, 32, 64, 4096, Box::new(FlatGround))
    }

    #[test]
    fn natural_debris_rebake_conserves_ledger_across_repeated_blast_and_dig_cycles() {
        let mut w = test_world();
        w.flush();
        let mut e = test_economy();
        let t = test_tuning().blast;
        let mut b = Bursts::default();
        let hauler = e.ledger.create(matter::Kind::Hauler, 0, u64::MAX);
        let baseline_initial = e.ledger.sunk_and_initial().1;
        let baseline_containers = e.ledger.container_len();
        let cell = [24u32, 12u32, 24u32];
        // Ensure a solid floor at y = 11 and air at y = 12.
        w.queue_transfer(voxel::Edit::put(cell[0], cell[1] - 1, cell[2], 6));
        w.queue_transfer(voxel::Edit::put(cell[0], cell[1], cell[2], 0));
        w.flush_transfers();

        for cycle in 0..10u64 {
            assert_eq!(w.material(cell[0], cell[1], cell[2]), 0);
            let held = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amount = e.per_voxel(1);
            e.ledger.reveal(e.ground, amount);
            e.ledger.transfer(e.ground, held, amount);
            b.fragments.push(Fragment {
                id: cycle + 1,
                position: centre(cell),
                velocity: V3::ZERO,
                material: 1,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
            e.wrecks.push(Wreck {
                held,
                x: cell[0] as i32,
                y: cell[1] as i32,
                z: cell[2] as i32,
            });
            assert!(e.balanced());

            let edits = b.drain_settled_natural_rebake(
                &mut w,
                &mut e,
                &t,
                0,
                0,
                16,
                &[1, 6, 7, 8, 10, 12],
                &BTreeSet::new(),
                |_| false,
            );
            assert_eq!(edits, vec![(cell, 1)]);
            assert_eq!(w.material(cell[0], cell[1], cell[2]), 1);
            assert!(b.fragments.is_empty());
            assert!(e.wrecks.is_empty());
            assert_eq!(e.ledger.held(e.ground), 0);
            assert_eq!(
                e.ledger.sunk_and_initial().1,
                baseline_initial + cycle * amount,
                "rebake must not inflate Ledger::initial"
            );
            assert!(
                e.ledger.container_len() <= baseline_containers + 1,
                "retired debris container slot must be recycled"
            );
            assert!(e.balanced());

            // Simulate mining the re-baked voxel into a hauler (`credit_digs`),
            // then resetting the air cell for the next cycle.
            w.queue_transfer(voxel::Edit::put(cell[0], cell[1], cell[2], 0));
            w.flush_transfers();
            e.ledger.reveal(e.ground, amount);
            assert_eq!(e.ledger.transfer(e.ground, hauler, amount), amount);
            assert!(e.balanced());
        }
    }

    #[test]
    fn rebake_rejects_painted_non_natural_reclaimed_and_unsupported_pieces() {
        let mut w = test_world();
        w.flush();
        let mut e = test_economy();
        let t = test_tuning().blast;
        let mut b = Bursts::default();
        w.queue_transfer(voxel::Edit::put(20, 11, 20, 6));
        w.queue_transfer(voxel::Edit::put(20, 12, 20, 0));
        w.queue_transfer(voxel::Edit::put(22, 11, 20, 6));
        w.queue_transfer(voxel::Edit::put(22, 12, 20, 0));
        w.queue_transfer(voxel::Edit::put(24, 11, 20, 6));
        w.queue_transfer(voxel::Edit::put(24, 12, 20, 0));
        w.queue_transfer(voxel::Edit::put(26, 11, 20, 0));
        w.queue_transfer(voxel::Edit::put(26, 12, 20, 0));
        w.flush_transfers();

        let mut push_frag = |id: u64, x: u32, mat: u16, paint: Option<[u8; 3]>| {
            let held = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amount = e.per_voxel(mat);
            e.ledger.reveal(e.ground, amount);
            e.ledger.transfer(e.ground, held, amount);
            b.fragments.push(Fragment {
                id,
                position: centre([x, 12, 20]),
                velocity: V3::ZERO,
                material: mat,
                paint,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
        };
        // 1: painted unit shard on soil material -> rejected
        push_frag(1, 20, 1, Some([0, 1, 0]));
        // 2: steel shard (`mat == 3`, not in `allowed_materials`) -> rejected
        push_frag(2, 22, 3, None);
        // 3: natural soil shard actively targeted by reclaim -> rejected
        push_frag(3, 24, 1, None);
        // 4: natural soil shard with air below (`y = 11` is air) -> rejected
        push_frag(4, 26, 1, None);

        let busy = BTreeSet::from([3u64]);
        let edits = b.drain_settled_natural_rebake(
            &mut w,
            &mut e,
            &t,
            0,
            0,
            64,
            &[1, 6, 7, 8, 10, 12],
            &busy,
            |_| false,
        );
        assert!(edits.is_empty());
        assert_eq!(b.fragments.len(), 4);
        assert!(e.balanced());
    }

    #[test]
    fn c2_p0a_rebake_and_melt_reject_pending_transfers_and_settled_occupants() {
        let mut w = test_world();
        w.flush();
        let mut e = test_economy();
        let t = test_tuning().blast;
        let mut b = Bursts::default();
        for x in [20u32, 22, 24] {
            w.queue_transfer(voxel::Edit::put(x, 11, 20, 6));
            w.queue_transfer(voxel::Edit::put(x, 12, 20, 0));
        }
        w.flush_transfers();

        // Cell [20, 12, 20]: natural soil chip + a second resting painted unit shard in the same cell!
        let held_soil = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
        let amt_soil = e.per_voxel(1);
        e.ledger.reveal(e.ground, amt_soil);
        e.ledger.transfer(e.ground, held_soil, amt_soil);
        b.fragments.push(Fragment {
            id: 1,
            position: centre([20, 12, 20]),
            velocity: V3::ZERO,
            material: 1,
            paint: None,
            mm: voxel::unit::WORLD_MM,
            basis: IDENTITY,
            mass_g: 1200,
            count: 1,
            shape: 1,
            side: 1,
            chunk: None,
            held: held_soil,
            resting: true,
        });
        let held_shard = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
        let amt_shard = e.per_voxel(3);
        e.ledger.reveal(e.ground, amt_shard);
        e.ledger.transfer(e.ground, held_shard, amt_shard);
        b.fragments.push(Fragment {
            id: 2,
            position: centre([20, 12, 20]),
            velocity: V3::ZERO,
            material: 3,
            paint: Some([1, 1, 0]),
            mm: voxel::unit::WORLD_MM,
            basis: IDENTITY,
            mass_g: 1200,
            count: 1,
            shape: 1,
            side: 1,
            chunk: None,
            held: held_shard,
            resting: true,
        });

        // Cell [22, 12, 20]: natural soil chip blocked by a pre-existing transfer fill!
        let held_blocked = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
        e.ledger.reveal(e.ground, amt_soil);
        e.ledger.transfer(e.ground, held_blocked, amt_soil);
        b.fragments.push(Fragment {
            id: 3,
            position: centre([22, 12, 20]),
            velocity: V3::ZERO,
            material: 1,
            paint: None,
            mm: voxel::unit::WORLD_MM,
            basis: IDENTITY,
            mass_g: 1200,
            count: 1,
            shape: 1,
            side: 1,
            chunk: None,
            held: held_blocked,
            resting: true,
        });
        w.queue_transfer(voxel::Edit::put(22, 12, 20, 6));

        let edits = b.drain_settled_natural_rebake(
            &mut w,
            &mut e,
            &t,
            0,
            0,
            64,
            &[1, 6, 7, 8, 10, 12],
            &BTreeSet::new(),
            |_| false,
        );
        assert!(
            edits.is_empty(),
            "settled occupant and pending transfer must block rebake"
        );
        w.flush_transfers();
        assert_eq!(b.fragments.len(), 3);
        assert_eq!(e.ledger.held(e.ground), 0);
        assert!(e.balanced());
    }

    #[test]
    fn autonomous_overflow_retires_settled_wood_and_slag_preserving_ledger_and_reclaim_busy() {
        let mut e = test_economy();
        let mut t = test_tuning().blast;
        t.max_resting_fragments = 2;
        t.max_fragments = 4;
        t.max_flying = 4;
        let mut b = Bursts::default();
        // 4 settled parkable pieces with `max_resting_fragments == cap_resting == 2`:
        // `parked == 2`, `overflow == 2` spilling directly into `working == 2`!
        for (id, mat) in [(1u64, 5u16), (2, 3), (3, 5), (4, 5)] {
            let held = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amt = e.per_voxel(mat);
            e.ledger.reveal(e.ground, amt);
            e.ledger.transfer(e.ground, held, amt);
            b.fragments.push(Fragment {
                id,
                position: centre([10 + id as u32 * 2, 12, 10]),
                velocity: V3::ZERO,
                material: mat,
                paint: (mat == 3).then_some([1, 1, 0]),
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
        }
        assert_eq!(b.fragment_pools(&t).working, 2);
        let mut busy = BTreeSet::new();
        busy.insert(2);
        let retired =
            b.drain_settled_autonomous_overflow(&mut e, &t, [4, 4, 2, 8], &busy);
        assert_eq!(
            retired, 2,
            "exactly the 2 overflowing parkable pieces must retire, freeing 2 working slots"
        );
        assert_eq!(b.fragments.len(), 2);
        assert_eq!(b.fragments[0].id, 2, "reclaim-busy painted shard must be preserved");
        assert_eq!(b.fragments[1].id, 4, "parked piece within cap_resting must stay intact");
        assert_eq!(b.fragment_pools(&t).working, 0);
        b.index.ensure_synced(&b.fragments, t.pile_cell);
        assert_eq!(
            b.index.total_parkable_fast(&b.fragments),
            Ok(2),
            "synced index must report exact uncapped parkable count in O(1)"
        );

        // Now saturate `working` with 4 non-parkable flying pieces (`fragment_room == 0`)
        // while `parked == 2 == max_resting_fragments` (`overflow == 0`): drain must retire 0!
        for id in 10..14u64 {
            let held = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amt = e.per_voxel(5);
            e.ledger.reveal(e.ground, amt);
            e.ledger.transfer(e.ground, held, amt);
            b.fragments.push(Fragment {
                id,
                position: centre([30 + id as u32 * 2, 18, 10]),
                velocity: V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
                material: 5,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: false,
            });
        }
        assert_eq!(b.fragment_room(&t), 0);
        assert_eq!(
            b.drain_settled_autonomous_overflow(&mut e, &t, [4, 4, 2, 8], &busy),
            0,
            "must never destroy non-overflowing parked rubble when working is full of flying pieces"
        );
        assert!(e.balanced());
    }

    #[test]
    fn max_admissible_crumb_room_excludes_rebakeable_settled_overflow_when_rebake_active() {
        struct FlatFloor;
        impl voxel::world::Generator for FlatFloor {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
                if y <= 5 { 1 } else { 0 }
            }
        }
        let mut world = voxel::World::new(96, 32, 96, 16_384, Box::new(FlatFloor));
        let mut m = crate::blast::matter::Matter::new(&[]);
        m.tuning.max_flying = 16;
        m.tuning.max_fragments = 16;
        m.tuning.max_resting_fragments = 4;

        // Spawn 16 settled pieces (`total_parkable = 16`, 12 overflowing `max_resting_fragments = 4`):
        // - id = 1 (idx 0): 3-cell L-shaped natural rock (`side = 2`, `shape = 0b1101 = 13` occupying
        //   `[10,6,10]`, `[10,7,10]`, and overhanging `[11,7,10]` — `min_y = 6`, lower ID than its
        //   support!) + id = 2 (idx 1): 1-cell natural rock at `[11,6,10]` (`min_y = 6`, higher ID!)
        //   that supports `[11,7,10]` once rebaked in batch 1!
        // - idx 2..8: 6 more valid interior supported natural rock pieces (`Mat 1` at `y = 6`) -> REBAKEABLE (8 total!)
        // - idx 8..11: natural rock mapped onto the immutable world frame (`x = 0`, `z = 0`, `x = 95`) -> NON-REBAKEABLE (3)
        // - idx 11..13: natural rock suspended unsupported in mid-air (`y = 12`) -> NON-REBAKEABLE (2)
        // - idx 13..16: painted hull shards at valid interior `y = 6` -> NON-REBAKEABLE (3)
        // Total permanently non-rebakeable settled pieces = 3 + 2 + 3 = 8!
        {
            // id = 1: lower-ID 3-cell L-shape at `[10,6,10], [10,7,10], [11,7,10]` (`min_y = 6`, `count = 3`)
            let mat = 1u16;
            let l_shape = 0b1101u64;
            let held = m.economy.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amt = m.economy.per_voxel(mat) * 3;
            m.economy.ledger.reveal(m.economy.ground, amt);
            m.economy.ledger.transfer(m.economy.ground, held, amt);
            m.debris.fragments.push(Fragment {
                id: 1,
                position: centre([10, 6, 10]).add(shape_centre(l_shape, 2)),
                velocity: V3::ZERO,
                material: mat,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 7200,
                count: 3,
                shape: l_shape,
                side: 2,
                chunk: None,
                held,
                resting: true,
            });
            // id = 2: higher-ID 3-cell (`count = 3`, EQUAL matter & same `min_y = 6`, so `(6, 3*per, 1)`
            // strictly precedes `(6, 3*per, 2)` in candidate sort order!) horizontal bar at
            // `[11,6,10], [12,6,10], [13,6,10]` (`side = 4`, `shape = 0b0111 = 7`) supporting `[11,7,10]`!
            let bar_shape = 0b0111u64;
            let held2 = m.economy.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            m.economy.ledger.reveal(m.economy.ground, amt);
            m.economy.ledger.transfer(m.economy.ground, held2, amt);
            m.debris.fragments.push(Fragment {
                id: 2,
                position: centre([11, 6, 10]).add(shape_centre(bar_shape, 4)),
                velocity: V3::ZERO,
                material: mat,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 7200,
                count: 3,
                shape: bar_shape,
                side: 4,
                chunk: None,
                held: held2,
                resting: true,
            });
        }
        let placements: [([u32; 3], Option<[u8; 3]>); 14] = [
            ([16, 6, 10], None),
            ([18, 6, 10], None),
            ([22, 6, 10], None),
            ([26, 6, 10], None),
            ([30, 6, 10], None),
            ([34, 6, 10], None),
            ([0, 6, 10], None),
            ([10, 6, 0], None),
            ([95, 6, 10], None),
            ([42, 12, 10], None),
            ([46, 12, 10], None),
            ([50, 6, 10], Some([200, 80, 40])),
            ([54, 6, 10], Some([200, 80, 40])),
            ([58, 6, 10], Some([200, 80, 40])),
        ];
        for (offset, (cell, paint)) in placements.into_iter().enumerate() {
            let mat = 1u16;
            let held = m.economy.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amt = m.economy.per_voxel(mat);
            m.economy.ledger.reveal(m.economy.ground, amt);
            m.economy.ledger.transfer(m.economy.ground, held, amt);
            m.debris.fragments.push(Fragment {
                id: offset as u64 + 3,
                position: centre(cell),
                velocity: V3::ZERO,
                material: mat,
                paint,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 2400,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
        }
        assert!(m.economy.balanced());

        // Without weathering or rebake, all 12 overflow pieces stay in `working`: `16 - 12 = 4`.
        assert_eq!(
            m.max_admissible_ground_crumb_room(&world, false, None, || |_| false),
            4
        );

        // When `min_parked > max_resting_fragments` (`4 + 1 = 5 > 4`), rebake cannot trigger,
        // so all 12 overflow pieces remain permanent (`16 - 12 = 4`).
        let inactive_rb = crate::blast::matter::RebakeAllowance {
            resting_threshold: 4,
            batch_hysteresis: 1,
            cell_budget: 32,
            materials: &[1, 6, 7, 8],
        };
        assert_eq!(
            m.max_admissible_ground_crumb_room(&world, false, Some(inactive_rb), || |_| false),
            4
        );

        // When rebake IS active (`min_parked = 2 + 2 = 4 <= max_resting_fragments = 4`),
        // all 8 valid interior natural pieces (including lower-ID L-shape `id = 1` supported by
        // higher-ID `id = 2`) can rebake; the 3 frame pieces, 2 unsupported air pieces, and
        // 3 painted pieces (8 total) remain (`8 - 4 = 4` permanent working overflow -> `16 - 4 = 12`)!
        let active_rb = crate::blast::matter::RebakeAllowance {
            resting_threshold: 2,
            batch_hysteresis: 2,
            cell_budget: 32,
            materials: &[1, 6, 7, 8],
        };
        let predicted_room =
            m.max_admissible_ground_crumb_room(&world, false, Some(active_rb), || |_| false);
        assert_eq!(predicted_room, 12);

        // Conditional no-op fills and fill-then-dig pairs on a rebake target cell must not
        // undercount `max_admissible_ground_crumb_room` (exact `projected_solid` projection).
        world.queue_edit(Edit::replace_if(11, 6, 10, 5, 6));
        world.queue_edit(Edit::put(12, 6, 10, 6));
        world.queue_edit(Edit::dig(12, 6, 10));
        assert_eq!(
            m.max_admissible_ground_crumb_room(&world, false, Some(active_rb), || |_| false),
            12
        );
        world.flush();
        assert!(!world.solid(11, 6, 10) && !world.solid(12, 6, 10));

        // Now actually run `drain_settled_natural_rebake` across batches to completion and verify
        // both `id = 2` and `id = 1` (10 total voxel edits across the 8 pieces) bake into `world`
        // and the real post-rebake `ground_crumb_room()` matches `predicted_room` (`12`)!
        let busy = BTreeSet::new();
        let mut total_rebaked_cells = 0usize;
        for _ in 0..16 {
            let edits = m.debris.drain_settled_natural_rebake(
                &mut world,
                &mut m.economy,
                &m.tuning,
                active_rb.resting_threshold,
                active_rb.batch_hysteresis,
                active_rb.cell_budget,
                active_rb.materials,
                &busy,
                |_| false,
            );
            world.flush();
            if edits.is_empty() {
                break;
            }
            total_rebaked_cells += edits.len();
        }
        assert_eq!(total_rebaked_cells, 12);
        assert!(world.solid(11, 6, 10) && world.solid(12, 6, 10) && world.solid(11, 7, 10));
        assert_eq!(m.debris.fragments.len(), 8);
        assert_eq!(m.ground_crumb_room() as usize, predicted_room);
        assert!(m.economy.balanced());

        // Also verify a 24-link reverse-ID chain of equal-mass (`count = 4`), same-`min_y` (`y = 6`)
        // 3D overhangs (`id = 1..=24`, where each `id = k + 1` at `(10 + k, 6, 40 + k)` occupies
        // `(k,6,k), (k+1,6,k), (k+1,7,k), (k+1,7,k+1)` — 100% pairwise cell-disjoint — and overhangs
        // `(11 + k, 6, 41 + k)` owned by `id = k + 2`, anchored by 4-cell slab `id = 25` at `(34, 6, 64)`):
        // the dependency worklist unlocks all 25 pieces without quadratic rescans!
        let mut chain_world = voxel::World::new(96, 32, 96, 16_384, Box::new(FlatFloor));
        let mut cm = crate::blast::matter::Matter::new(&[]);
        cm.tuning.max_flying = 32;
        cm.tuning.max_fragments = 32;
        cm.tuning.max_resting_fragments = 2;
        let step_shape = (1u64 << 0) | (1u64 << 1) | (1u64 << 3) | (1u64 << 7);
        for k in 0..24u32 {
            let held = cm.economy.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amt = cm.economy.per_voxel(1) * 4;
            cm.economy.ledger.reveal(cm.economy.ground, amt);
            cm.economy.ledger.transfer(cm.economy.ground, held, amt);
            cm.debris.fragments.push(Fragment {
                id: u64::from(k) + 1,
                position: centre([10 + k, 6, 40 + k]).add(shape_centre(step_shape, 2)),
                velocity: V3::ZERO,
                material: 1,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 9600,
                count: 4,
                shape: step_shape,
                side: 2,
                chunk: None,
                held,
                resting: true,
            });
        }
        let slab_shape = (1u64 << 0) | (1u64 << 1) | (1u64 << 4) | (1u64 << 5);
        let held_anchor = cm.economy.ledger.create(matter::Kind::Debris, 0, u64::MAX);
        let amt_anchor = cm.economy.per_voxel(1) * 4;
        cm.economy.ledger.reveal(cm.economy.ground, amt_anchor);
        cm.economy.ledger.transfer(cm.economy.ground, held_anchor, amt_anchor);
        cm.debris.fragments.push(Fragment {
            id: 25,
            position: centre([34, 6, 64]).add(shape_centre(slab_shape, 2)),
            velocity: V3::ZERO,
            material: 1,
            paint: None,
            mm: voxel::unit::WORLD_MM,
            basis: IDENTITY,
            mass_g: 9600,
            count: 4,
            shape: slab_shape,
            side: 2,
            chunk: None,
            held: held_anchor,
            resting: true,
        });
        let chain_rb = crate::blast::matter::RebakeAllowance {
            resting_threshold: 1,
            batch_hysteresis: 1,
            cell_budget: 32,
            materials: &[1],
        };
        assert_eq!(
            cm.debris.non_rebakeable_parkable_count(
                &chain_world,
                &cm.economy,
                &cm.tuning,
                chain_rb.cell_budget,
                chain_rb.materials,
                |_| false,
            ),
            0,
            "all 25 links in the reverse-ID equal-mass overhang chain must be classified as rebakeable"
        );
        assert_eq!(
            cm.max_admissible_ground_crumb_room(&chain_world, false, Some(chain_rb), || |_| false),
            32
        );
        for _ in 0..32 {
            let edits = cm.debris.drain_settled_natural_rebake(
                &mut chain_world,
                &mut cm.economy,
                &cm.tuning,
                chain_rb.resting_threshold,
                chain_rb.batch_hysteresis,
                chain_rb.cell_budget,
                chain_rb.materials,
                &busy,
                |_| false,
            );
            chain_world.flush();
            if edits.is_empty() {
                break;
            }
        }
        assert!(cm.debris.fragments.len() <= 2);
        assert_eq!(cm.ground_crumb_room(), 32);
        assert!(cm.economy.balanced());

        // Finally, verify `K = 256` eligible one-cell fragments occupying the exact same
        // cell `[20, 6, 20]` with scrambled non-monotonic IDs (as accepted by snapshot load)
        // classify all 256 as mutually deadlocked (`non_rebakeable == 256`) in `O(K)` without
        // sorting `candidates` or building `Θ(K²)` edges!
        let mut pile_m = crate::blast::matter::Matter::new(&[]);
        for k in 0..256u64 {
            let scrambled_id = ((255 - k) ^ 0x5a) + 1;
            let held = pile_m.economy.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amt = pile_m.economy.per_voxel(1);
            pile_m.economy.ledger.reveal(pile_m.economy.ground, amt);
            pile_m.economy.ledger.transfer(pile_m.economy.ground, held, amt);
            pile_m.debris.fragments.push(Fragment {
                id: scrambled_id,
                position: centre([20, 6, 20]),
                velocity: V3::ZERO,
                material: 1,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 2400,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
        }
        assert_eq!(
            pile_m.debris.non_rebakeable_parkable_count(
                &chain_world,
                &pile_m.economy,
                &pile_m.tuning,
                32,
                &[1],
                |_| false,
            ),
            256
        );
    }
}
