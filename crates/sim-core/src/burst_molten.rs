//! Conserved finite-volume body melt. The existing debris slot/container owns
//! each drop; liquid has no parked/support/merge state until it freezes.
use super::*;
use modding::heat::HeatTuning;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) cells: BTreeMap<u64, u32>,
    cursor: Option<u64>,
    pub(crate) drain_cursor: Option<u64>,
    /// Derived O(1) `id -> fragments` slot cache; never serialized or hashed,
    /// always verified against `fragments.get(slot).is_some_and(|f| f.id == id)`.
    pub(crate) slots: FxLookup<u64, usize>,
    /// Diagnostic count of candidate IDs inspected by the most recent drain call.
    pub(crate) last_drain_checks: usize,
}
impl State {
    #[inline]
    pub(crate) fn reset_cursors_if_empty(&mut self) {
        if self.cells.is_empty() {
            self.cursor = None;
            self.drain_cursor = None;
        }
    }
    pub(crate) fn save(&self, b: &mut Blob) {
        b.usize(self.cells.len());
        for (&id, &heat) in &self.cells {
            b.u64(id);
            b.u32(heat);
        }
        b.bool(self.cursor.is_some());
        if let Some(cursor) = self.cursor {
            b.u64(cursor);
        }
    }
    pub(crate) fn load(s: &mut Scan) -> Option<Self> {
        let n = s.usize();
        if n == 0 || n > s.left() / 12 {
            return None;
        }
        let mut cells = BTreeMap::new();
        let mut previous = 0;
        for _ in 0..n {
            let id = s.u64();
            let heat = s.u32();
            if id <= previous || heat == 0 || heat > crate::heat::HEAT_CAP {
                return None;
            }
            cells.insert(id, heat);
            previous = id;
        }
        let cursor = if s.bool() { Some(s.u64()) } else { None };
        s.ok().then_some(Self {
            cells,
            cursor,
            drain_cursor: None,
            slots: FxLookup::default(),
            last_drain_checks: 0,
        })
    }
    pub(crate) fn validate(&self, debris: &Bursts, t: &HeatTuning) -> Option<()> {
        let pieces: BTreeMap<_, _> = debris.fragments.iter().map(|f| (f.id, f)).collect();
        for id in self.cells.keys() {
            let f = pieces.get(id)?;
            if f.resting
                || f.chunk.is_some()
                || f.count != 1
                || f.side != 1
                || f.shape != 1
                || f.paint.is_none()
                || !t.melt_flow.iter().flatten().any(|p| p.liquid == f.material)
            {
                return None;
            }
        }
        if self.cursor.is_some_and(|id| id > debris.next_id)
            || self
                .drain_cursor
                .is_some_and(|id| id == 0 || id > debris.next_id)
        {
            return None;
        }
        Some(())
    }
    pub(crate) fn hash(&self, h: &mut u64) {
        if self.cells.is_empty() {
            return;
        }
        mix(h, 81);
        mix(h, self.cursor.unwrap_or(0));
        if let Some(dc) = self.drain_cursor {
            mix(h, 87);
            mix(h, dc);
        }
        for (&id, &heat) in &self.cells {
            mix(h, id);
            mix(h, u64::from(heat));
        }
    }
}

/// Closed phase-local batch of laser-vaporised molten droplets.
///
/// Each hit immediately sinks its `held` matter (`0` remaining) and removes `id`
/// from `molten.cells` + `molten.slots` (including logical empty-cursor reset),
/// while holding `held` unretired until `flush` so no `Ledger::create` can
/// reuse a container ID before `e.wrecks` and `fragments` are compacted.
#[derive(Default)]
pub(crate) struct MoltenVaporBatch {
    entries: Vec<(usize, u64, u32)>,
}

impl MoltenVaporBatch {
    pub(crate) fn flush(&mut self, debris: &mut Bursts, e: &mut Economy) {
        if self.entries.is_empty() {
            return;
        }
        if self.entries.len() == 1 {
            let (slot, id, held) = self.entries.pop().expect("single");
            e.wrecks.retain(|w| w.held != held);
            assert!(e.ledger.retire_empty_debris(held));
            debris.remove_sorted_molten_slots(&[(slot, id)]);
            return;
        }
        let mut retired_held: FxLookup<u32, ()> = FxLookup::with_capacity(self.entries.len());
        let mut sorted_slots: Vec<(usize, u64)> = Vec::with_capacity(self.entries.len());
        for &(slot, id, held) in &self.entries {
            retired_held.insert(held, ());
            sorted_slots.push((slot, id));
        }
        e.wrecks.retain(|w| !retired_held.contains_key(&w.held));
        // Replay `Ledger` retirements in exact beam/contact order so `free_head`
        // and the container free-list bytes remain 100% bit-identical.
        for &(_, _, held) in &self.entries {
            assert!(e.ledger.retire_empty_debris(held));
        }
        self.entries.clear();
        sorted_slots.sort_unstable_by_key(|&(slot, _)| slot);
        sorted_slots.dedup_by_key(|&mut (slot, _)| slot);
        debris.remove_sorted_molten_slots(&sorted_slots);
    }
}

impl Drop for MoltenVaporBatch {
    fn drop(&mut self) {
        debug_assert!(
            self.entries.is_empty(),
            "MoltenVaporBatch dropped without flushing pending vaporisations"
        );
    }
}

impl Bursts {
    fn remove_sorted_molten_slots(&mut self, sorted_slots: &[(usize, u64)]) {
        if sorted_slots.is_empty() || self.fragments.is_empty() {
            return;
        }
        self.bump_render_seq();
        if !self.molten.cells.is_empty() && self.molten.slots.len() != self.molten.cells.len() {
            self.rebuild_molten_slots();
        }
        if self.index.initialized {
            self.index.remove_sorted_fragment_slots(
                &mut self.fragments,
                &mut self.molten.slots,
                sorted_slots,
            );
        } else {
            let first = sorted_slots[0].0;
            if first < self.fragments.len() {
                let has_molten = !self.molten.slots.is_empty();
                let mut cursor = 0usize;
                let mut write = first;
                for read in first..self.fragments.len() {
                    while cursor < sorted_slots.len() && sorted_slots[cursor].0 < read {
                        cursor += 1;
                    }
                    if cursor < sorted_slots.len()
                        && sorted_slots[cursor].0 == read
                        && self.fragments[read].id == sorted_slots[cursor].1
                    {
                        cursor += 1;
                        continue;
                    }
                    if has_molten {
                        if let Some(s) = self.molten.slots.get_mut(&self.fragments[read].id) {
                            *s = write;
                        }
                    }
                    if write != read {
                        self.fragments.swap(write, read);
                    }
                    write += 1;
                }
                self.fragments.truncate(write);
            }
        }
        if self.fragments.is_empty() {
            self.rebake_cursor_id = None;
        }
        #[cfg(debug_assertions)]
        {
            for &mid in self.molten.cells.keys() {
                assert!(
                    self.molten
                        .slots
                        .get(&mid)
                        .is_some_and(|&s| self.fragments.get(s).is_some_and(|f| f.id == mid)),
                    "molten.slots drifted after remove_sorted_molten_slots for id={mid}"
                );
            }
        }
    }
}
/// Hard per-tick ceiling on candidate droplets inspected by `drain_settled_world_melt`.
#[inline]
pub(crate) fn drain_check_cap(heat: &HeatTuning) -> usize {
    heat.melt_moves_per_tick.saturating_mul(4).clamp(16, 256)
}

impl Bursts {
    pub fn molten_heat(&self, id: u64) -> Option<u32> {
        self.molten.cells.get(&id).copied()
    }

    pub fn last_molten_drain_checks(&self) -> usize {
        self.molten.last_drain_checks
    }

    #[inline]
    pub(crate) fn register_molten_fragment(&mut self, slot: usize, id: u64, heat: u32) {
        self.bump_render_seq();
        let was_complete = self.molten.slots.len() == self.molten.cells.len();
        let existed = self.molten.cells.insert(id, heat).is_some();
        if was_complete || existed {
            self.molten.slots.insert(id, slot);
        } else {
            self.molten.slots.clear();
        }
    }

    pub(crate) fn rebuild_molten_slots(&mut self) {
        self.molten.slots.clear();
        if self.molten.cells.is_empty() {
            return;
        }
        let target = self.molten.cells.len();
        let mut found = 0usize;
        for (i, f) in self.fragments.iter().enumerate() {
            if self.molten.cells.contains_key(&f.id) {
                self.molten.slots.insert(f.id, i);
                found += 1;
                if found == target {
                    break;
                }
            }
        }
    }

    fn resolve_molten_slot(&mut self, id: u64) -> Option<usize> {
        if self.molten.slots.len() == self.molten.cells.len() {
            if let Some(&slot) = self.molten.slots.get(&id) {
                if self.fragments.get(slot).is_some_and(|f| f.id == id) {
                    return Some(slot);
                }
            }
        }
        self.rebuild_molten_slots();
        self.molten
            .slots
            .get(&id)
            .copied()
            .filter(|&slot| self.fragments.get(slot).is_some_and(|f| f.id == id))
    }

    /// Sparse droplet state only. Geometry and settled contacts are the frozen
    /// beginning-of-phase snapshot already prepared by the ordinary debris pass.
    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn step_molten(
        &mut self,
        world: &voxel::World,
        e: &mut Economy,
        t: &Blast,
        heat: &HeatTuning,
        gravity: Fx,
        tick: u64,
        hulls: &[Hull],
    ) {
        self.step_molten_interacting(
            world,
            e,
            t,
            heat,
            gravity,
            tick,
            hulls,
            |_, _, _| 0,
            |_, _| {},
        );
    }

    /// `water_op(lo, hi, energy)`: when `energy == 0`, returns non-zero iff any
    /// liquid water exists in `[lo..=hi]`; when `energy > 0` (`lo == hi == p`),
    /// quenches up to `energy` against water at `p` and returns absorbed heat.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step_molten_interacting(
        &mut self,
        world: &voxel::World,
        _e: &mut Economy,
        t: &Blast,
        heat: &HeatTuning,
        gravity: Fx,
        tick: u64,
        hulls: &[Hull],
        mut water_op: impl FnMut([u32; 3], [u32; 3], u32) -> u32,
        mut heat_terrain: impl FnMut([u32; 3], u32),
    ) {
        if self.molten.cells.is_empty() {
            self.molten.cursor = None;
            self.molten.drain_cursor = None;
            if self.index.initialized {
                self.index.flush_post_step(&self.fragments);
            }
            return;
        }
        self.bump_render_seq();
        if self.index.initialized && !self.index.debris_phase_open {
            self.index.ensure_synced(&self.fragments, t.pile_cell);
            let _ = self.index.prepare_debris_phase(
                &self.fragments,
                hulls,
                tick,
                t,
                false,
                false,
                false,
                0,
                &|_, _| {},
            );
        }
        let cursor = self.molten.cursor.unwrap_or(0);
        let batch: Vec<_> = self
            .molten
            .cells
            .range((
                std::ops::Bound::Excluded(cursor),
                std::ops::Bound::Unbounded,
            ))
            .chain(self.molten.cells.range(..=cursor))
            .map(|(&id, &h)| (id, h))
            .take(heat.cells_per_tick)
            .collect();
        self.molten.cursor = batch.last().map(|p| p.0);
        let divisor = self
            .molten
            .cells
            .len()
            .div_ceil(heat.melt_moves_per_tick.max(1))
            .max(2) as u64;
        let mut moves = 0;
        let mut motion = FragmentMotion::new(t);
        motion.bounce = Fx::ZERO;
        motion.friction = Fx::ZERO;
        motion.liquid = true;
        let cell_in_bounds = |c: [i32; 3]| {
            c[0] >= 0
                && c[1] >= 0
                && c[2] >= 0
                && (c[0] as u32) < world.nx
                && (c[1] as u32) < world.ny
                && (c[2] as u32) < world.nz
        };
        let hull_queries = HullQueries::new(hulls);
        let mut hull_cand_buf = Vec::new();
        let mut touched_molten = Vec::new();
        for (id, energy) in batch {
            let Some(i) = self.resolve_molten_slot(id) else {
                self.molten.cells.remove(&id);
                self.molten.slots.remove(&id);
                continue;
            };
            touched_molten.push(i);
            let f = &mut self.fragments[i];
            let Some(flow) = heat
                .melt_flow
                .iter()
                .flatten()
                .find(|p| p.liquid == f.material)
            else {
                self.molten.cells.remove(&id);
                self.molten.slots.remove(&id);
                continue;
            };
            let lost = (u64::from(energy) * u64::from(heat.cooling_milli) / 1000).max(1) as u32;
            let mut energy = energy.saturating_sub(lost);
            // Quench immediately when a molten droplet starts in water, transferring
            // its remaining thermal energy into conserved steam.
            let start_cell = [
                f.position.x.to_int_trunc(),
                f.position.y.to_int_trunc(),
                f.position.z.to_int_trunc(),
            ];
            if cell_in_bounds(start_cell) && energy > 0 {
                let p = [
                    start_cell[0] as u32,
                    start_cell[1] as u32,
                    start_cell[2] as u32,
                ];
                if water_op(p, p, 0) != 0 {
                    let quenched = water_op(p, p, energy).min(energy);
                    energy = energy.saturating_sub(quenched);
                }
            }
            if crate::blast::thermal::temperature(energy, f.mm) < flow.freeze {
                f.material = flow.solid;
                self.molten.cells.remove(&id);
                self.molten.slots.remove(&id);
                if self.index.initialized {
                    let view = settled_grid::SettledPhaseView {
                        state: &self.index,
                        carried_words: &self.index.phase_carried_words,
                        bounds_override: None,
                        tuning: Some(t),
                    };
                    advance_fragment_with_queries(
                        f,
                        world,
                        t,
                        &motion,
                        gravity,
                        &hull_queries,
                        &view,
                        u32::MAX,
                        false,
                        &mut hull_cand_buf,
                    );
                } else {
                    advance_fragment_with_queries(
                        f,
                        world,
                        t,
                        &motion,
                        gravity,
                        &hull_queries,
                        &self.settled_scratch,
                        u32::MAX,
                        false,
                        &mut hull_cand_buf,
                    );
                }
                f.resting = false;
                continue;
            }
            self.molten.cells.insert(id, energy);
            let pos_before = f.position;
            // Inelastic contact and no tumbling: a liquid drop cannot bounce,
            // become a rigid support or be merged as a solid resting pile.
            // Airborne ballistic fall integrates every tick at full 20 Hz gravity
            // (ADR-173, ADR-658); only supported downhill creep below is throttled
            // by `melt_moves_per_tick`.
            if self.index.initialized {
                let view = settled_grid::SettledPhaseView {
                    state: &self.index,
                    carried_words: &self.index.phase_carried_words,
                    bounds_override: None,
                    tuning: Some(t),
                };
                advance_fragment_with_queries(
                    f,
                    world,
                    t,
                    &motion,
                    gravity,
                    &hull_queries,
                    &view,
                    u32::MAX,
                    false,
                    &mut hull_cand_buf,
                );
            } else {
                advance_fragment_with_queries(
                    f,
                    world,
                    t,
                    &motion,
                    gravity,
                    &hull_queries,
                    &self.settled_scratch,
                    u32::MAX,
                    false,
                    &mut hull_cand_buf,
                );
            }
            let landed = f.resting;
            f.resting = false;
            let pos_after = f.position;
            // Sweep the accepted ballistic segment against occupied liquid water
            // before any contact heat transfer into a dry landing substrate: a fast
            // droplet crossing a 1-voxel water sheet must quench on that first wet
            // cell rather than skipping it. Dry regions skip sampling in O(1) via
            // `has_water_in_box`.
            if energy > 0 && pos_before != pos_after && world.nx > 0 && world.ny > 0 && world.nz > 0
            {
                let end_cell = [
                    pos_after.x.to_int_trunc(),
                    pos_after.y.to_int_trunc(),
                    pos_after.z.to_int_trunc(),
                ];
                let raw_lo = [0, 1, 2].map(|a| start_cell[a].min(end_cell[a]));
                let raw_hi = [0, 1, 2].map(|a| start_cell[a].max(end_cell[a]));
                let max_bound = [
                    world.nx as i32 - 1,
                    world.ny as i32 - 1,
                    world.nz as i32 - 1,
                ];
                if (0..3).all(|a| raw_hi[a] >= 0 && raw_lo[a] <= max_bound[a]) {
                    let box_lo = [0, 1, 2].map(|a| raw_lo[a].max(0) as u32);
                    let box_hi = [0, 1, 2].map(|a| raw_hi[a].min(max_bound[a]) as u32);
                    if water_op(box_lo, box_hi, 0) != 0 {
                        let dx = pos_after.x.sub(pos_before.x);
                        let dy = pos_after.y.sub(pos_before.y);
                        let dz = pos_after.z.sub(pos_before.z);
                        let max_span = dx.abs().max(dy.abs()).max(dz.abs());
                        let steps = max_span
                            .mul(Fx::from_int(4))
                            .to_int_trunc()
                            .clamp(1, 256);
                        let mut last_cell = start_cell;
                        for step_i in 1..=steps {
                            let frac = Fx::from_ratio(step_i, steps);
                            let sample = [
                                pos_before.x.add(dx.mul(frac)).to_int_trunc(),
                                pos_before.y.add(dy.mul(frac)).to_int_trunc(),
                                pos_before.z.add(dz.mul(frac)).to_int_trunc(),
                            ];
                            if sample == last_cell {
                                continue;
                            }
                            last_cell = sample;
                            if !cell_in_bounds(sample) {
                                continue;
                            }
                            let cu = [sample[0] as u32, sample[1] as u32, sample[2] as u32];
                            let quenched = water_op(cu, cu, energy).min(energy);
                            if quenched > 0 {
                                energy = energy.saturating_sub(quenched);
                                break;
                            }
                        }
                        if crate::blast::thermal::temperature(energy, f.mm) < flow.freeze {
                            f.material = flow.solid;
                            self.molten.cells.remove(&id);
                            self.molten.slots.remove(&id);
                            continue;
                        }
                        self.molten.cells.insert(id, energy);
                    }
                }
            }
            if !landed {
                continue;
            }
            // A landed molten droplet transfers contact heat into the supporting
            // terrain cell below it (igniting dry grass/wood under burning units).
            let post = [
                f.position.x.to_int_trunc(),
                f.position.y.to_int_trunc(),
                f.position.z.to_int_trunc(),
            ];
            if post[0] >= 0
                && post[1] > 0
                && post[2] >= 0
                && (post[0] as u32) < world.nx
                && (post[1] as u32) < world.ny
                && (post[2] as u32) < world.nz
            {
                let below = [post[0] as u32, (post[1] - 1) as u32, post[2] as u32];
                if world.solid(below[0], below[1], below[2]) {
                    let transfer = (lost.saturating_mul(2)).min(energy);
                    if transfer > 0 {
                        heat_terrain(below, transfer);
                        energy = energy.saturating_sub(transfer);
                        if crate::blast::thermal::temperature(energy, f.mm) < flow.freeze {
                            f.material = flow.solid;
                            self.molten.cells.remove(&id);
                            self.molten.slots.remove(&id);
                            continue;
                        }
                        self.molten.cells.insert(id, energy);
                    }
                }
            }
            if heat.melt_moves_per_tick == 0
                || moves >= heat.melt_moves_per_tick
                || id.wrapping_add(tick) % divisor != 0
            {
                continue;
            }
            moves += 1;
            let (low, high) = f.bounds();
            let from = arr(f.position);
            let step = Fx::ONE.min(Fx::from_ratio(
                i32::from(f.mm),
                i32::from(voxel::unit::WORLD_MM),
            ));
            for offset in 0..4 {
                let direction =
                    [[-1, 0], [1, 0], [0, -1], [0, 1]][((id + tick + offset) % 4) as usize];
                let side = [
                    from[0].add(step.mul(Fx::from_int(direction[0]))),
                    from[1],
                    from[2].add(step.mul(Fx::from_int(direction[1]))),
                ];
                let down = [side[0], side[1].sub(step), side[2]];
                let clear = |from: [Fx; 3], to: [Fx; 3]| {
                    let lo = [0, 1, 2].map(|a| from[a].min(to[a]).add(low[a]));
                    let hi = [0, 1, 2].map(|a| from[a].max(to[a]).add(high[a]));
                    let hit_settled = if self.index.initialized {
                        let view = settled_grid::SettledPhaseView {
                            state: &self.index,
                            carried_words: &self.index.phase_carried_words,
                            bounds_override: None,
                            tuning: Some(t),
                        };
                        settled_grid::SettledRead::hit(&view, lo, hi, u32::MAX, None)
                    } else {
                        self.settled_scratch.hit(lo, hi, u32::MAX, None)
                    };
                    !box_contact(world, [Fx::ZERO; 3], lo, hi, [world.nx, world.ny, world.nz])
                        && !hulls.iter().any(|h| h.meets_piece([Fx::ZERO; 3], lo, hi))
                        && !hit_settled
                };
                // Like terrain melt, a lone supported drop only runs downhill;
                // it never random-walks across a level floor before freezing.
                if clear(from, side) && clear(side, down) {
                    f.position = v3(down);
                    break;
                }
            }
        }
        if self.index.initialized {
            for i in touched_molten {
                if let Some(f) = self.fragments.get(i) {
                    self.index.sync_flying_fragment(i, f);
                }
            }
            self.index.flush_post_step(&self.fragments);
        }
        if self.molten.cells.is_empty() {
            self.molten.cursor = None;
            self.molten.drain_cursor = None;
        }
    }

    pub(crate) fn has_molten(&self) -> bool {
        !self.molten.cells.is_empty()
    }
    /// Merge settled full-voxel molten droplets back into cellular world melt
    /// (`heat_melt_flow.rs`), returning `(world_pos, liquid_material, energy)`
    /// while transferring their exact matter container back into `e.ground`.
    ///
    /// Candidate inspection is bounded by `drain_check_cap(heat)` per tick and
    /// resumes round-robin from `self.molten.drain_cursor` so a large airborne
    /// droplet cloud never forces an unbounded full-map scan every tick.
    ///
    /// Commits via two-phase `Edit::replace_if(x, y, z, AIR, mat)` + `flush_transfers()`,
    /// reconciling container transfer, `Ledger::unreveal_ground`, and retirement strictly
    /// against applied entries in `world.edits()[begin..]` (never `world.completed()`).
    pub(crate) fn drain_settled_world_melt(
        &mut self,
        world: &mut voxel::World,
        e: &mut Economy,
        blast_tuning: &Blast,
        heat: &HeatTuning,
        reclaim_busy: &std::collections::BTreeSet<u64>,
        occupied: impl Fn([u32; 3]) -> bool,
    ) -> Vec<([u32; 3], u16, u32)> {
        self.molten.last_drain_checks = 0;
        if self.molten.cells.is_empty() || heat.melt_moves_per_tick == 0 {
            if self.molten.cells.is_empty() {
                self.molten.drain_cursor = None;
            }
            return Vec::new();
        }
        self.index.ensure_synced(&self.fragments, blast_tuning.pile_cell);
        let unique_held = self.index.has_unique_held;
        let mut pending_transfers = std::collections::BTreeSet::new();
        if world.transfers_queued() > 0 {
            for tr in world.transfers() {
                pending_transfers.insert([tr.x, tr.y, tr.z]);
            }
        }
        let check_cap = drain_check_cap(heat);
        let total_candidates = self.molten.cells.len();
        let cursor = self.molten.drain_cursor.unwrap_or(0);
        let candidates: Vec<(u64, u32)> = self
            .molten
            .cells
            .range((
                std::ops::Bound::Excluded(cursor),
                std::ops::Bound::Unbounded,
            ))
            .chain(self.molten.cells.range(..=cursor))
            .map(|(&id, &energy)| (id, energy))
            .take(check_cap)
            .collect();
        let mut merged = Vec::new();
        let mut claimed_targets = std::collections::BTreeSet::new();
        let mut staged: Vec<(usize, u64, u32, [u32; 3], u16, u32)> = Vec::new();
        let mut staged_ground_total = 0u64;
        let mut inspected = 0usize;
        let mut last_checked_id = None;
        for (id, energy) in candidates {
            if staged.len() >= heat.melt_moves_per_tick {
                break;
            }
            inspected += 1;
            last_checked_id = Some(id);
            if reclaim_busy.contains(&id) {
                continue;
            }
            let Some(i) = self.resolve_molten_slot(id) else {
                continue;
            };
            let f = &self.fragments[i];
            if f.mm != voxel::unit::WORLD_MM || f.count != 1 || f.velocity != phys::V3::ZERO {
                continue;
            }
            if !unique_held
                && self
                    .fragments
                    .iter()
                    .filter(|other| other.held == f.held)
                    .take(2)
                    .count()
                    != 1
            {
                continue;
            }
            let Some(flow) = heat
                .melt_flow
                .iter()
                .flatten()
                .find(|p| p.liquid == f.material)
            else {
                continue;
            };
            // Match `range_ground_melt.rs`: only merge into world terrain when
            // solid and liquid share exact density so mining liquid conserves
            // `e.ground` identically.
            if !e
                .mats
                .get(flow.solid)
                .zip(e.mats.get(flow.liquid))
                .is_some_and(|(a, b)| a.density == b.density)
            {
                continue;
            }
            if crate::blast::thermal::temperature(energy, f.mm) < flow.freeze {
                continue;
            }
            let cell = [
                f.position.x.to_int_trunc(),
                f.position.y.to_int_trunc(),
                f.position.z.to_int_trunc(),
            ];
            if cell[0] < 1
                || cell[1] < 2
                || cell[2] < 1
                || (cell[0] as u32) + 1 >= world.nx
                || (cell[1] as u32) + 1 >= world.ny
                || (cell[2] as u32) + 1 >= world.nz
            {
                continue;
            }
            let p = [cell[0] as u32, cell[1] as u32, cell[2] as u32];
            let below = [p[0], p[1] - 1, p[2]];
            if world.solid(p[0], p[1], p[2])
                || !world.solid(below[0], below[1], below[2])
                || world.on_frame(p[0], p[1], p[2])
                || world.has_pending_dig(p[0], p[1], p[2])
                || pending_transfers.contains(&p)
                || self.claimed(p)
                || self.index.cell_has_other_settled(p, i as u32)
                || occupied(p)
                || claimed_targets.contains(&p)
            {
                continue;
            }
            let expected = e.per_voxel(flow.solid);
            let Some(next_ground_total) = staged_ground_total.checked_add(expected) else {
                continue;
            };
            if expected == 0
                || e.ledger.held(f.held) != expected
                || !e.ledger.can_deposit_ground(e.ground, next_ground_total)
            {
                continue;
            }
            staged_ground_total = next_ground_total;
            claimed_targets.insert(p);
            staged.push((i, id, f.held, p, f.material, energy));
        }
        self.molten.last_drain_checks = inspected;
        // Persist a round-robin cursor only when this tick stopped before
        // inspecting every live molten droplet; small droplets that fit within
        // `check_cap` without hitting `melt_moves_per_tick` keep `None` (0 extra
        // snapshot bytes).
        let partial_sweep = inspected < total_candidates;
        if staged.is_empty() {
            self.molten.drain_cursor = if partial_sweep { last_checked_id } else { None };
            return merged;
        }
        // Canonical ascending-`id` order for both `World` transfer order and
        // `Ledger` container retirement even when `drain_cursor` wrapped around.
        staged.sort_unstable_by_key(|&(_, id, _, _, _, _)| id);
        let mut seen_held = std::collections::BTreeSet::new();
        staged.retain(|&(_, _, held, _, _, _)| seen_held.insert(held));

        let applied_begin = world.edits().len();
        for &(_, _, _, p, mat, _) in &staged {
            world.queue_transfer(voxel::Edit::replace_if(
                p[0],
                p[1],
                p[2],
                voxel::store::AIR,
                mat,
            ));
        }
        world.flush_transfers();
        let applied_slice = &world.edits()[applied_begin..];
        self.index.notify_world_edits(applied_slice);
        let mut applied_cells = std::collections::BTreeSet::new();
        for ed in applied_slice {
            if ed.mat != voxel::store::AIR {
                applied_cells.insert([ed.x, ed.y, ed.z]);
            }
        }

        let mut retired_held = std::collections::BTreeSet::new();
        let mut sorted_slots = Vec::with_capacity(staged.len());
        for (i, id, held, p, mat, energy) in staged {
            if !applied_cells.contains(&p) {
                continue;
            }
            let amount = e.ledger.held(held);
            assert_eq!(e.ledger.transfer(held, e.ground, amount), amount);
            assert!(
                e.ledger.unreveal_ground(e.ground, amount),
                "world melt unreveals exact ground quantum"
            );
            assert!(e.ledger.retire_empty_debris(held));
            retired_held.insert(held);
            sorted_slots.push((i, id));
            self.molten.cells.remove(&id);
            self.molten.slots.remove(&id);
            merged.push((p, mat, energy));
        }
        if !retired_held.is_empty() {
            e.wrecks.retain(|w| !retired_held.contains(&w.held));
        }
        sorted_slots.sort_unstable_by_key(|&(slot, _)| slot);
        sorted_slots.dedup_by_key(|&mut (slot, _)| slot);
        self.remove_sorted_molten_slots(&sorted_slots);
        if self.molten.cells.is_empty() {
            self.molten.cursor = None;
            self.molten.drain_cursor = None;
        } else {
            self.molten.drain_cursor = if partial_sweep { last_checked_id } else { None };
        }
        merged
    }

    /// Exact slab entry distances, sorted by distance and persistent piece ID.
    /// The list is built once per beam, not once per ray-march sample.
    pub(crate) fn molten_ray_contacts(
        &self,
        from: [Fx; 3],
        direction: [Fx; 3],
        range: Fx,
    ) -> Vec<(Fx, u64)> {
        if self.molten.cells.is_empty() {
            return Vec::new();
        }
        let test_slab = |f: &Fragment| -> Option<(Fx, u64)> {
            let (low, high) = f.bounds();
            let centre = arr(f.position);
            let mut entry = Fx::ZERO;
            let mut exit = range;
            for a in 0..3 {
                let lo = centre[a].add(low[a]);
                let hi = centre[a].add(high[a]);
                if direction[a] == Fx::ZERO {
                    if from[a] < lo || from[a] >= hi {
                        exit = Fx::from_int(-1);
                        break;
                    }
                } else {
                    let first = lo.sub(from[a]).div(direction[a]);
                    let last = hi.sub(from[a]).div(direction[a]);
                    entry = entry.max(first.min(last));
                    exit = exit.min(first.max(last));
                }
            }
            (entry <= exit).then_some((entry, f.id))
        };

        let mut hits = Vec::new();
        let mut used_fast = false;
        if self.molten.slots.len() >= self.molten.cells.len() {
            let mut all_valid = true;
            for &id in self.molten.cells.keys() {
                if let Some(&slot) = self.molten.slots.get(&id) {
                    if let Some(f) = self.fragments.get(slot) {
                        if f.id == id {
                            if let Some(hit) = test_slab(f) {
                                hits.push(hit);
                            }
                            continue;
                        }
                    }
                }
                all_valid = false;
                break;
            }
            if all_valid {
                used_fast = true;
            } else {
                hits.clear();
            }
        }
        if !used_fast {
            for f in &self.fragments {
                if !self.molten.cells.contains_key(&f.id) {
                    continue;
                }
                if let Some(hit) = test_slab(f) {
                    hits.push(hit);
                }
            }
        }
        hits.sort_by_key(|&(distance, id)| (distance, id));
        hits
    }

    /// Absorb only the outstanding vaporisation energy. The original container
    /// is sunk and retired exactly once; the surplus remains in the beam.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn heat_molten(
        &mut self,
        id: u64,
        offered: u32,
        t: &HeatTuning,
        e: &mut Economy,
    ) -> (u32, bool) {
        self.heat_molten_batched(id, offered, t, e, None)
    }

    pub(crate) fn heat_molten_batched(
        &mut self,
        id: u64,
        offered: u32,
        t: &HeatTuning,
        e: &mut Economy,
        batch: Option<&mut MoltenVaporBatch>,
    ) -> (u32, bool) {
        let Some(&energy) = self.molten.cells.get(&id) else {
            return (0, true);
        };
        let Some(i) = self.resolve_molten_slot(id) else {
            return (0, true);
        };
        let f = &self.fragments[i];
        let Some(flow) = t
            .melt_flow
            .iter()
            .flatten()
            .find(|p| p.liquid == f.material)
        else {
            return (0, false);
        };
        let base = e
            .mats
            .get(flow.solid)
            .map_or(flow.freeze, |m| m.melt.max(flow.freeze));
        let base = base.saturating_mul(t.vapor_heat_multiple);
        let threshold = (u128::from(base) * u128::from(f.mm).pow(3)
            / u128::from(voxel::unit::WORLD_MM).pow(3))
        .min(u128::from(u32::MAX)) as u32;
        let used = offered.min(threshold.saturating_sub(energy));
        let total = energy.saturating_add(used).min(crate::heat::HEAT_CAP);
        if total < threshold {
            self.molten.cells.insert(id, total);
            self.bump_render_seq();
            return (used, false);
        }
        let held = f.held;
        e.ledger
            .sink(held, u64::MAX, crate::matter::Sink::Pulverised);
        self.molten.cells.remove(&id);
        self.molten.slots.remove(&id);
        if self.molten.cells.is_empty() {
            self.molten.cursor = None;
            self.molten.drain_cursor = None;
        }
        if let Some(b) = batch {
            b.entries.push((i, id, held));
        } else {
            e.wrecks.retain(|w| w.held != held);
            assert!(e.ledger.retire_empty_debris(held));
            self.remove_sorted_molten_slots(&[(i, id)]);
        }
        (used, true)
    }
}
