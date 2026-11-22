//! Conserved finite-volume body melt. The existing debris slot/container owns
//! each drop; liquid has no parked/support/merge state until it freezes.
use super::*;
use modding::heat::HeatTuning;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) cells: BTreeMap<u64, u32>,
    cursor: Option<u64>,
}
impl State {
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
        s.ok().then_some(Self { cells, cursor })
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
        if self.cursor.is_some_and(|id| id > debris.next_id) {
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
        for (&id, &heat) in &self.cells {
            mix(h, id);
            mix(h, u64::from(heat));
        }
    }
}

impl Bursts {
    pub fn molten_heat(&self, id: u64) -> Option<u32> {
        self.molten.cells.get(&id).copied()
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
            |_, _| 0,
            |_, _| {},
        );
    }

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
        mut quench_water: impl FnMut([u32; 3], u32) -> u32,
        mut heat_terrain: impl FnMut([u32; 3], u32),
    ) {
        if self.molten.cells.is_empty() {
            return;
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
        // `fragments` is not guaranteed to be sorted by `id` (loaded snapshots
        // may carry arbitrary order with unique IDs). Collect slots only for
        // the active molten batch in one linear pass without building a full
        // BTreeMap over every solid fragment.
        let mut indices = FxLookup::with_capacity(batch.len());
        for &(id, _) in &batch {
            indices.insert(id, usize::MAX);
        }
        let target = indices.len();
        let mut found = 0usize;
        for (i, f) in self.fragments.iter().enumerate() {
            if let Some(slot) = indices.get_mut(&f.id) {
                if *slot == usize::MAX {
                    *slot = i;
                    found += 1;
                    if found == target {
                        break;
                    }
                }
            }
        }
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
        for (id, energy) in batch {
            let Some(&i) = indices.get(&id).filter(|&&slot| slot != usize::MAX) else {
                self.molten.cells.remove(&id);
                continue;
            };
            let f = &mut self.fragments[i];
            let Some(flow) = heat
                .melt_flow
                .iter()
                .flatten()
                .find(|p| p.liquid == f.material)
            else {
                self.molten.cells.remove(&id);
                continue;
            };
            let lost = (u64::from(energy) * u64::from(heat.cooling_milli) / 1000).max(1) as u32;
            let mut energy = energy.saturating_sub(lost);
            // Quench immediately when a molten droplet enters water, transferring
            // its remaining thermal energy into conserved steam.
            let cell = [
                f.position.x.to_int_trunc(),
                f.position.y.to_int_trunc(),
                f.position.z.to_int_trunc(),
            ];
            let in_bounds = cell[0] >= 0
                && cell[1] >= 0
                && cell[2] >= 0
                && (cell[0] as u32) < world.nx
                && (cell[1] as u32) < world.ny
                && (cell[2] as u32) < world.nz;
            if in_bounds && energy > 0 {
                let p = [cell[0] as u32, cell[1] as u32, cell[2] as u32];
                let quenched = quench_water(p, energy).min(energy);
                energy = energy.saturating_sub(quenched);
            }
            if crate::blast::thermal::temperature(energy, f.mm) < flow.freeze {
                f.material = flow.solid;
                self.molten.cells.remove(&id);
                continue;
            }
            self.molten.cells.insert(id, energy);
            if heat.melt_moves_per_tick == 0
                || moves >= heat.melt_moves_per_tick
                || id.wrapping_add(tick) % divisor != 0
            {
                continue;
            }
            moves += 1;
            // Inelastic contact and no tumbling: a liquid drop cannot bounce,
            // become a rigid support or be merged as a solid resting pile.
            advance_fragment(
                f,
                world,
                t,
                &motion,
                gravity,
                hulls,
                &self.settled_scratch,
                u32::MAX,
                false,
            );
            let landed = f.resting;
            f.resting = false;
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
                            continue;
                        }
                        self.molten.cells.insert(id, energy);
                    }
                }
            }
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
                    !box_contact(world, [Fx::ZERO; 3], lo, hi, [world.nx, world.ny, world.nz])
                        && !hulls.iter().any(|h| h.meets_piece([Fx::ZERO; 3], lo, hi))
                        && !self.settled_scratch.hit(lo, hi, u32::MAX, None)
                };
                // Like terrain melt, a lone supported drop only runs downhill;
                // it never random-walks across a level floor before freezing.
                if clear(from, side) && clear(side, down) {
                    f.position = v3(down);
                    break;
                }
            }
        }
        if self.molten.cells.is_empty() {
            self.molten.cursor = None;
        }
    }

    pub(crate) fn has_molten(&self) -> bool {
        !self.molten.cells.is_empty()
    }
    /// Merge settled full-voxel molten droplets back into cellular world melt
    /// (`heat_melt_flow.rs`), returning `(world_pos, liquid_material, energy)`
    /// while transferring their exact matter container back into `e.ground`.
    pub(crate) fn drain_settled_world_melt(
        &mut self,
        world: &voxel::World,
        e: &mut Economy,
        heat: &HeatTuning,
        occupied: impl Fn([u32; 3]) -> bool,
    ) -> Vec<([u32; 3], u16, u32)> {
        if self.molten.cells.is_empty() || heat.melt_moves_per_tick == 0 {
            return Vec::new();
        }
        // Resolve live fragment slots for all molten ids in one O(M + N) linear
        // scan instead of O(M * N) repeated `fragments.iter().position(...)`.
        let mut indices = FxLookup::with_capacity(self.molten.cells.len());
        for &id in self.molten.cells.keys() {
            indices.insert(id, usize::MAX);
        }
        let target_count = indices.len();
        let mut found = 0usize;
        for (i, f) in self.fragments.iter().enumerate() {
            if let Some(slot) = indices.get_mut(&f.id) {
                if *slot == usize::MAX {
                    *slot = i;
                    found += 1;
                    if found == target_count {
                        break;
                    }
                }
            }
        }
        let mut merged = Vec::new();
        let mut claimed_targets = std::collections::BTreeSet::new();
        let mut retire_slots: Vec<(usize, u64, [u32; 3], u16, u32)> = Vec::new();
        for (&id, &energy) in &self.molten.cells {
            if retire_slots.len() >= heat.melt_moves_per_tick {
                break;
            }
            let Some(&i) = indices.get(&id).filter(|&&slot| slot != usize::MAX) else {
                continue;
            };
            let f = &self.fragments[i];
            if f.mm != voxel::unit::WORLD_MM || f.count != 1 || f.velocity != phys::V3::ZERO {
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
                || self.claimed(p)
                || occupied(p)
                || !claimed_targets.insert(p)
            {
                continue;
            }
            let expected = e.per_voxel(flow.solid);
            if e.ledger.held(f.held) != expected {
                continue;
            }
            retire_slots.push((i, id, p, f.material, energy));
        }
        if retire_slots.is_empty() {
            return merged;
        }
        // Retire `Ledger` containers in canonical ascending-`id` order so
        // `Ledger::free_head` never depends on `self.fragments` physical order,
        // then compact `self.fragments` in a single O(N) pass.
        let mut retired = vec![false; self.fragments.len()];
        for (i, id, p, mat, energy) in retire_slots {
            let held = self.fragments[i].held;
            let amount = e.ledger.held(held);
            assert_eq!(e.ledger.transfer(held, e.ground, amount), amount);
            assert!(e.ledger.retire_empty_debris(held));
            e.wrecks.retain(|w| w.held != held);
            retired[i] = true;
            self.molten.cells.remove(&id);
            merged.push((p, mat, energy));
        }
        let mut idx = 0usize;
        self.fragments.retain(|_| {
            let keep = !retired[idx];
            idx += 1;
            keep
        });
        if self.molten.cells.is_empty() {
            self.molten.cursor = None;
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
        let mut hits = Vec::new();
        for f in &self.fragments {
            if !self.molten.cells.contains_key(&f.id) {
                continue;
            }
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
            if entry <= exit {
                hits.push((entry, f.id));
            }
        }
        hits.sort_by_key(|&(distance, id)| (distance, id));
        hits
    }

    /// Absorb only the outstanding vaporisation energy. The original container
    /// is sunk and retired exactly once; the surplus remains in the beam.
    pub(crate) fn heat_molten(
        &mut self,
        id: u64,
        offered: u32,
        t: &HeatTuning,
        e: &mut Economy,
    ) -> (u32, bool) {
        let Some(&energy) = self.molten.cells.get(&id) else {
            return (0, true);
        };
        let Some(i) = self.fragments.iter().position(|f| f.id == id) else {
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
            return (used, false);
        }
        let held = f.held;
        e.ledger
            .sink(held, u64::MAX, crate::matter::Sink::Pulverised);
        assert!(e.ledger.retire_empty_debris(held));
        e.wrecks.retain(|w| w.held != held);
        self.fragments.remove(i);
        self.molten.cells.remove(&id);
        if self.molten.cells.is_empty() {
            self.molten.cursor = None;
        }
        (used, true)
    }
}
