//! Authoritative heat and secondary combustion (ADR-277).
//!
//! Heat lives on fuel cells, in the wave units the weapons declare as
//! `energy`; without conduction, heat on anything that cannot burn would
//! be bookkeeping with no consequence, so stone and soil hold none. A burst
//! deposits heat on the fuel within its reach, most at the centre and none
//! at the edge; heat cools by a share per tick; a voxel that reaches its
//! kindling lights, feeds its neighbours for its burn time and is then
//! consumed. Work is bounded per tick and visited in cell order from a
//! cursor, so a large fire only burns slower, never faster than the budget.
//! The image of fire and smoke reads these events; it decides nothing.
use fx::blob::{Blob, Scan};
use modding::heat::HeatTuning;
use modding::Registry;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use voxel::{store::AIR, World};
#[path = "heat_melt_flow.rs"]
mod melt_flow;

/// The edit slot fire digs by: the ledger sends what it took to the
/// combustion sink instead of crediting a unit.
pub const FIRE: u32 = u32::MAX - 1;
/// Thermal ablation sends material into the existing dispersed-matter sink.
pub const VAPOR: u32 = u32::MAX - 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeatCell {
    pub heat: u32,
    /// Ticks of burning left; zero while the voxel merely stands hot.
    pub burn: u16,
}

#[derive(Clone, Debug, Default)]
pub struct Heat {
    cells: BTreeMap<[u32; 3], HeatCell>,
    cursor: Option<[u32; 3]>,
    // Rebuilt from saved heat and world material on load; never serialized.
    molten: BTreeSet<[u32; 3]>,
    /// Voxels lit this tick, for the image of fire; transient.
    pub ignited: Vec<[u32; 3]>,
    /// Voxels consumed this tick; the ledger sinks their matter. Transient.
    pub burned: BTreeSet<[u32; 3]>,
    /// Accumulating client/visual buffer of voxels consumed by fire; transient.
    pub burned_visual: Vec<[u32; 3]>,
    pub burned_total: u64,
    pub burned_by_material: [u64; 16],
    /// Voxels at their melting point this tick, for the range to turn into
    /// debris (ADR-290). Transient; a cell the pool cannot take stays hot.
    pub melting: Vec<[u32; 3]>,
    pub melted_total: u64,
    /// Derived diagnostic counter of conducted/fire heat clamped at `HEAT_CAP`.
    /// Omitted from saves and authoritative hashes.
    pub capped_heat: u64,
}

pub(crate) const HEAT_CAP: u32 = 640_000_000;

/// Transient neighbour sums are queried while cooling the source slice;
/// only the unconsumed gains are committed, in canonical cell order.
/// Lookup exposes no unordered iteration (analysis 239, P-74).
#[derive(Default)]
struct Gains {
    fast: fx::lookup::Lookup<[u32; 3], u32, std::hash::BuildHasherDefault<rustc_hash::FxHasher>>,
    #[cfg(test)]
    reference: Option<BTreeMap<[u32; 3], u32>>,
}
impl Gains {
    fn new(_parallel: bool) -> Self {
        Self {
            #[cfg(test)]
            reference: (!_parallel).then(BTreeMap::new),
            ..Self::default()
        }
    }
    fn add(&mut self, p: [u32; 3], heat: u32) {
        #[cfg(test)]
        if let Some(reference) = &mut self.reference {
            *reference.entry(p).or_default() += heat;
            return;
        }
        let entry = self.fast.entry(p).or_default();
        *entry += heat;
    }
    fn remove(&mut self, p: &[u32; 3]) -> Option<u32> {
        #[cfg(test)]
        if let Some(reference) = &mut self.reference {
            return reference.remove(p);
        }
        self.fast.remove(p)
    }
    fn remaining(mut self) -> Vec<([u32; 3], u32)> {
        #[cfg(test)]
        if let Some(reference) = self.reference {
            return reference.into_iter().collect();
        }
        self.fast
            .sorted_keys()
            .into_iter()
            .map(|p| {
                let heat = self.fast.remove(&p).expect("remaining gain");
                (p, heat)
            })
            .collect()
    }
}

impl Heat {
    /// Ordered bounded source slice for range contact heat. No full-map scan.
    pub(crate) fn batch_after(&self, cursor: Option<[u32; 3]>, limit: usize) -> Vec<[u32; 3]> {
        use std::ops::Bound::{Excluded, Unbounded};
        let mut out: Vec<_> = cursor.map_or_else(Vec::new, |c| {
            self.cells
                .range((Excluded(c), Unbounded))
                .map(|(p, _)| *p)
                .take(limit)
                .collect()
        });
        out.extend(
            self.cells
                .iter()
                .take_while(|(p, _)| cursor.is_none_or(|c| **p <= c))
                .map(|(p, _)| *p)
                .take(limit - out.len()),
        );
        out
    }
    /// Exchange spends stored heat, never burn time or fuel.
    pub(crate) fn take_heat(&mut self, p: [u32; 3], amount: u32) {
        if let Some(c) = self.cells.get_mut(&p) {
            c.heat = c.heat.saturating_sub(amount);
            if c.heat == 0 && c.burn == 0 && !self.molten.contains(&p) {
                self.cells.remove(&p);
            }
        }
    }
    pub(crate) fn quench(&mut self, p: [u32; 3], amount: u32, kindling: u32) {
        if let Some(c) = self.cells.get_mut(&p) {
            c.heat = c.heat.saturating_sub(amount);
            if kindling > 0 && c.heat < kindling {
                c.burn = 0;
            }
            if c.heat == 0 && c.burn == 0 && !self.molten.contains(&p) {
                self.cells.remove(&p);
            }
        }
    }
    pub fn hot(&self) -> usize {
        self.cells.len()
    }
    /// Forecast only this field's next bounded source slice, using saved heat
    /// rather than the transient `melting` list from a previous tick.
    pub(crate) fn melting_slots(
        &self,
        world: &World,
        mats: &Registry,
        work: usize,
        limit: usize,
        claimed: impl Fn([u32; 3]) -> bool,
    ) -> usize {
        if limit == 0 || self.cells.is_empty() {
            return 0;
        }
        let start = self.cursor.unwrap_or([u32::MAX; 3]);
        // Terrain heat's cursor is the next source, inclusive. Unit heat and
        // exchange instead save their last processed source.
        self.cells
            .range(start..)
            .chain(self.cells.range(..start))
            .take(work.max(1))
            .filter(|&(p, c)| {
                c.burn == 0
                    && !claimed(*p)
                    && !world.on_frame(p[0], p[1], p[2])
                    && mats
                        .get(world.material(p[0], p[1], p[2]))
                        .is_some_and(|m| m.melt > 0 && c.heat >= m.melt)
            })
            .take(limit)
            .count()
    }
    pub fn burning(&self) -> usize {
        self.cells.values().filter(|c| c.burn > 0).count()
    }
    /// Every voxel alight now, in the map's order: the picture draws a
    /// flame where the heat says one burns (P-22). Read-only.
    pub fn burning_cells(&self) -> impl Iterator<Item = [u32; 3]> + '_ {
        self.cells
            .iter()
            .filter(|(_, c)| c.burn > 0)
            .map(|(p, _)| *p)
    }
    /// Read-only active thermal cells for diagnostic rendering.
    pub fn diagnostic_cells(&self) -> impl Iterator<Item = ([u32; 3], HeatCell)> + '_ {
        self.cells.iter().map(|(&p, &cell)| (p, cell))
    }
    pub fn cell(&self, p: [u32; 3]) -> HeatCell {
        self.cells.get(&p).copied().unwrap_or_default()
    }
    pub fn hottest(&self) -> Option<([u32; 3], HeatCell)> {
        self.cells
            .iter()
            .max_by_key(|(p, c)| (c.heat, std::cmp::Reverse(**p)))
            .map(|(p, c)| (*p, *c))
    }
    /// Heat on one solid cell; air holds none.
    pub fn add(&mut self, w: &World, p: [u32; 3], heat: u32) {
        if heat == 0 || !inside(w, p) || !w.solid(p[0], p[1], p[2]) {
            return;
        }
        let c = self.cells.entry(p).or_default();
        c.heat = c.heat.saturating_add(heat).min(HEAT_CAP);
    }
    /// A burst: fuel within `radius` of `at` receives up to `per_cell`,
    /// falling off with the square of the distance to nothing at the edge.
    ///
    /// The shares are gathered in the map's own key order and join it in
    /// one merge (ADR-461). A shell over the concrete floor heats some
    /// forty thousand meltable cells, and inserting them one at a time
    /// cost seven milliseconds of the impact tick. Every cell still
    /// receives one share, so how they join decides nothing.
    pub fn deposit(
        &mut self,
        w: &World,
        mats: &Registry,
        at: [i32; 3],
        radius: i32,
        per_cell: u32,
    ) {
        if radius <= 0 || per_cell == 0 {
            return;
        }
        let r2 = radius * radius;
        let mut cursor = World::mat_cursor();
        let mut takes = (AIR, false);
        let mut shares: Vec<([u32; 3], u32)> = Vec::new();
        // The key orders by x, then y, then z: so does the walk.
        for x in (at[0] - radius).max(0)..(at[0] + radius + 1).min(w.nx as i32) {
            let x2 = (x - at[0]).pow(2);
            for y in (at[1] - radius).max(0)..(at[1] + radius + 1).min(w.ny as i32) {
                let xy2 = x2 + (y - at[1]).pow(2);
                if xy2 >= r2 {
                    continue;
                }
                let reach = (r2 - xy2 - 1).isqrt();
                for z in (at[2] - reach).max(0)..(at[2] + reach + 1).min(w.nz as i32) {
                    let p = [x as u32, y as u32, z as u32];
                    if !w.solid(p[0], p[1], p[2]) {
                        continue;
                    }
                    let m = w.material_cached(&mut cursor, p[0], p[1], p[2]);
                    if takes.0 != m {
                        takes = (
                            m,
                            m != AIR && mats.get(m).is_some_and(|d| d.kindling > 0 || d.melt > 0),
                        );
                    }
                    if !takes.1 {
                        continue;
                    }
                    let d2 = xy2 + (z - at[2]).pow(2);
                    let share = (u64::from(per_cell) * (r2 - d2) as u64 / r2 as u64) as u32;
                    if share > 0 {
                        shares.push((p, share));
                    }
                }
            }
        }
        // A few shares into a large ledger go one at a time; otherwise the
        // two ordered runs merge in one pass and the tree is built once.
        if shares.len().saturating_mul(8) < self.cells.len() {
            for (p, h) in shares {
                let c = self.cells.entry(p).or_default();
                c.heat = c.heat.saturating_add(h).min(HEAT_CAP);
            }
            return;
        }
        let cell = |heat: u32| HeatCell {
            heat: heat.min(HEAT_CAP),
            ..HeatCell::default()
        };
        let mut hot = std::mem::take(&mut self.cells).into_iter().peekable();
        let mut new = shares.into_iter().peekable();
        let mut merged = Vec::with_capacity(hot.len() + new.len());
        loop {
            let order = match (hot.peek(), new.peek()) {
                (Some((a, _)), Some((b, _))) => a.cmp(b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => break,
            };
            match order {
                std::cmp::Ordering::Less => merged.extend(hot.next()),
                std::cmp::Ordering::Greater => {
                    merged.extend(new.next().map(|(p, h)| (p, cell(h))));
                }
                std::cmp::Ordering::Equal => {
                    let (p, mut c) = hot.next().expect("peeked");
                    let (_, h) = new.next().expect("peeked");
                    c.heat = c.heat.saturating_add(h).min(HEAT_CAP);
                    merged.push((p, c));
                }
            }
        }
        self.cells = merged.into_iter().collect();
    }
    /// One tick over at most `cells_per_tick` hot cells. `claimed` names
    /// cells another process already owns; they wait untouched.
    pub fn step(
        &mut self,
        w: &mut World,
        mats: &Registry,
        t: &HeatTuning,
        claimed: impl Fn([u32; 3]) -> bool,
    ) {
        self.step_observed(w, mats, t, claimed, &|_, _| {});
    }
    /// Publish visual burnout coordinates only once `World::flush` confirms
    /// the `FIRE` dig actually removed solid terrain, so an edit-drain backlog
    /// can never display premature burnout embers on still-solid voxels.
    pub fn record_confirmed_burnouts(&mut self, completed: &[(voxel::Edit, voxel::store::Mat)]) {
        for &(edit, previous) in completed {
            if edit.mat == AIR && edit.by == FIRE && previous != AIR {
                if self.burned_visual.len() >= 256 {
                    break;
                }
                self.burned_visual.push([edit.x, edit.y, edit.z]);
            }
        }
    }
    pub(crate) fn step_observed(
        &mut self,
        w: &mut World,
        mats: &Registry,
        t: &HeatTuning,
        claimed: impl Fn([u32; 3]) -> bool,
        task: &(impl Fn(usize, &'static str) + Sync),
    ) {
        self.step_in_observed(w, mats, t, claimed, (true, task));
    }
    #[cfg(test)]
    fn step_in(
        &mut self,
        w: &mut World,
        mats: &Registry,
        t: &HeatTuning,
        claimed: impl Fn([u32; 3]) -> bool,
        parallel: bool,
    ) {
        self.step_in_observed(w, mats, t, claimed, (parallel, &|_, _| {}));
    }
    fn step_in_observed(
        &mut self,
        w: &mut World,
        mats: &Registry,
        t: &HeatTuning,
        claimed: impl Fn([u32; 3]) -> bool,
        observations: (bool, &(impl Fn(usize, &'static str) + Sync)),
    ) {
        let (parallel, task) = observations;
        let _total = crate::burst::PhysicsTask::new(
            task,
            "physics_ground_heat_begin",
            "physics_ground_heat_end",
        );
        self.ignited.clear();
        self.burned.clear();
        self.burned_visual.clear();
        self.melting.clear();
        if self.cells.is_empty() {
            self.cursor = None;
            return;
        }
        let budget = t.cells_per_tick.max(1);
        // Capture each old value during the ordered range walk instead of
        // looking it up in the tree again for both gain and cooling passes.
        // Gains are still committed after reading all burning sources.
        let mut batch: Vec<([u32; 3], HeatCell)> = match self.cursor {
            Some(c) => self
                .cells
                .range(c..)
                .map(|(k, c)| (*k, *c))
                .take(budget)
                .collect(),
            None => Vec::new(),
        };
        let first_len = batch.len();
        if batch.len() < budget {
            let bound = self.cursor.unwrap_or([u32::MAX; 3]);
            batch.extend(
                self.cells
                    .range(..bound)
                    .map(|(k, c)| (*k, *c))
                    .take(budget - batch.len()),
            );
        }
        let accepts_gain = |m: u16| -> bool {
            m != AIR
                && (mats.get(m).is_some_and(|d| d.kindling > 0 || d.melt > 0)
                    || t.melt_flow.iter().flatten().any(|f| f.liquid == m))
        };
        // The world is frozen throughout this phase: burning only queues
        // edits. Read each material and a burning/hot cell's thermally active
        // solid neighbours independently; inert stone and soil hold no heat
        // (ADR-277) so siege-laser conduction cannot flood `self.cells` with
        // hundreds of thousands of underground dirt voxels.
        let read = |&(p, c): &([u32; 3], HeatCell),
                    material: u16,
                    mat_at: &mut dyn FnMut([u32; 3]) -> u16| {
            let pending_dig = material != AIR && w.has_pending_dig(p[0], p[1], p[2]);
            let def = mats.get(material).copied();
            let mut faces = [0u32; 6];
            let mut conducted_out = 0u32;
            if c.burn > 0 {
                if !(pending_dig && c.burn == 1) {
                    let share = def.map_or(0, |d| d.fuel / u32::from(t.burn_ticks.max(1)));
                    if share > 0 {
                        for (bit, q) in neighbours(w, p) {
                            if w.solid(q[0], q[1], q[2]) && accepts_gain(mat_at(q)) {
                                faces[bit] = share;
                            }
                        }
                    }
                }
            } else if material != AIR
                && t.conduction_milli > 0
                && c.heat >= t.conduction_threshold
            {
                // Do not drain heat out of a cell that already reached its
                // ignition or melting point this tick (matches `range_thermal`).
                let pending_phase = def.is_some_and(|d| {
                    (!pending_dig && d.kindling > 0 && d.fuel > 0 && c.heat >= d.kindling)
                        || (d.melt > 0 && c.heat >= d.melt)
                });
                if !pending_phase {
                    for (bit, q) in neighbours(w, p) {
                        if !w.solid(q[0], q[1], q[2]) || !accepts_gain(mat_at(q)) {
                            continue;
                        }
                        let q_heat = self.cells.get(&q).map_or(0, |hc| hc.heat);
                        if q_heat >= c.heat {
                            continue;
                        }
                        // Exact discrete Fourier gradient conduction: since
                        // `conduction_milli <= 250`, 6-neighbour sum is at most
                        // `(HEAT_CAP - q_heat) / 4`, guaranteeing stability
                        // without oscillation or cap clipping.
                        let share = ((u64::from(c.heat - q_heat) * u64::from(t.conduction_milli))
                            / 6000) as u32;
                        if share > 0 {
                            faces[bit] = share;
                            conducted_out = conducted_out.saturating_add(share);
                        }
                    }
                }
            }
            (material, pending_dig, faces, conducted_out)
        };
        let reads: Vec<_> = if parallel && batch.len() >= 1024 {
            let mut reads = vec![(AIR, false, [0u32; 6], 0u32); batch.len()];
            // Each disjoint source/output block owns its chunk cursor.
            // Reuse never crosses a phase or observes edits queued below.
            batch
                .par_chunks(64)
                .zip(reads.par_chunks_mut(64))
                .for_each(|(sources, outputs)| {
                    let _task = crate::burst::PhysicsTask::new(
                        task,
                        "physics_ground_heat_read_begin",
                        "physics_ground_heat_read_end",
                    );
                    let mut cursor = World::mat_cursor();
                    for (source, output) in sources.iter().zip(outputs) {
                        let p = source.0;
                        let material = w.material_cached(&mut cursor, p[0], p[1], p[2]);
                        let mut mat_at =
                            |q: [u32; 3]| w.material_cached(&mut cursor, q[0], q[1], q[2]);
                        *output = read(source, material, &mut mat_at);
                    }
                });
            reads
        } else {
            let _task = crate::burst::PhysicsTask::new(
                task,
                "physics_ground_heat_read_begin",
                "physics_ground_heat_read_end",
            );
            let mut cursor = World::mat_cursor();
            batch
                .iter()
                .map(|source| {
                    let p = source.0;
                    let material = w.material_cached(&mut cursor, p[0], p[1], p[2]);
                    let mut mat_at =
                        |q: [u32; 3]| w.material_cached(&mut cursor, q[0], q[1], q[2]);
                    read(source, material, &mut mat_at)
                })
                .collect()
        };
        // Burning and hot cells feed their solid neighbours; gains are gathered
        // first so the order of the batch cannot favour a direction.
        let _commit = crate::burst::PhysicsTask::new(
            task,
            "physics_ground_heat_commit_begin",
            "physics_ground_heat_commit_end",
        );
        let mut gain = Gains::new(parallel);
        for (&(p, _), &(_, _, faces, conducted_out)) in batch.iter().zip(&reads) {
            if conducted_out > 0 && claimed(p) {
                continue;
            }
            for (bit, &share) in faces.iter().enumerate() {
                if share == 0 {
                    continue;
                }
                let mut q = p;
                if bit % 2 == 0 {
                    q[bit / 2] -= 1;
                } else {
                    q[bit / 2] += 1;
                }
                gain.add(q, share);
            }
        }
        // Preserve the former tree mutation order as an independent oracle.
        #[cfg(test)]
        if !parallel {
            let mut last = None;
            for ((p, mut c), (m, pending_dig, _, conducted_out)) in batch.into_iter().zip(reads) {
                last = Some(p);
                if m == AIR {
                    // Taken by something else: its heat went with it.
                    self.cells.remove(&p);
                    self.molten.remove(&p);
                    continue;
                }
                if claimed(p) {
                    continue;
                }
                c.heat = c.heat.saturating_sub(conducted_out);
                let g = gain.remove(&p).unwrap_or(0);
                let sum = u64::from(c.heat) + u64::from(g);
                if sum > u64::from(HEAT_CAP) {
                    self.capped_heat = self.capped_heat.saturating_add(sum - u64::from(HEAT_CAP));
                    c.heat = HEAT_CAP;
                } else {
                    c.heat = sum as u32;
                }
                let def = mats.get(m).copied();
                let hold_final_burn = pending_dig && c.burn == 1;
                if c.burn > 0 {
                    if !hold_final_burn {
                        c.burn -= 1;
                        if c.burn == 0 {
                            w.queue_dig_by(p[0], p[1], p[2], FIRE);
                            self.burned.insert(p);
                            self.burned_total += 1;
                            self.burned_by_material[usize::from(m) & 15] += 1;
                            if !t.melt_flow.iter().flatten().any(|f| f.liquid == m) {
                                self.cells.remove(&p);
                                continue;
                            }
                        }
                    }
                } else if let Some(d) = def {
                    // Judged on the heat reached, before this tick's cooling: a
                    // deposit equal to the kindling lights the voxel, unless a
                    // removal is already queued for this cell.
                    if !pending_dig && d.kindling > 0 && d.fuel > 0 && c.heat >= d.kindling {
                        c.burn = t.burn_ticks;
                        self.ignited.push(p);
                    }
                    // A meltable voxel at its point gives way (ADR-290); the
                    // range takes it as debris and forgets its heat.
                    if d.melt > 0 && c.heat >= d.melt {
                        self.melting.push(p);
                    }
                }
                if c.heat > 0 && !hold_final_burn {
                    let lost =
                        (u64::from(c.heat) * u64::from(t.cooling_milli) / 1000).max(1) as u32;
                    c.heat = c.heat.saturating_sub(lost);
                }
                if c.heat == 0
                    && c.burn == 0
                    && !t.melt_flow.iter().flatten().any(|f| f.liquid == m)
                {
                    self.cells.remove(&p);
                } else {
                    self.cells.insert(p, c);
                }
            }
            for (q, g) in gain.remaining() {
                let c = self.cells.entry(q).or_default();
                let sum = u64::from(c.heat) + u64::from(g);
                if sum > u64::from(HEAT_CAP) {
                    self.capped_heat = self.capped_heat.saturating_add(sum - u64::from(HEAT_CAP));
                    c.heat = HEAT_CAP;
                } else {
                    c.heat = sum as u32;
                }
            }
            self.cursor = last.and_then(|l| {
                self.cells
                    .range((std::ops::Bound::Excluded(l), std::ops::Bound::Unbounded))
                    .next()
                    .map(|(k, _)| *k)
            });
            return;
        }
        // The batch follows two disjoint key ranges. Mutate their existing
        // entries by one ordered walk, rather than searching the tree again
        // for every update. Deletions wait until both ranges have been visited;
        // neighbour gains are still admitted after the entire batch.
        let batch_len = batch.len();
        let Heat {
            cells,
            cursor,
            ignited,
            burned,
            burned_total,
            burned_by_material,
            melting,
            capped_heat,
            molten,
            ..
        } = self;
        let mut inputs = reads.into_iter();
        let mut removed = Vec::new();
        let mut removed_air = Vec::new();
        let mut last = None;
        let mut commit = |p: &[u32; 3], entry: &mut HeatCell| {
            let (m, pending_dig, _, conducted_out) = inputs.next().expect("one read per batch entry");
            let p = *p;
            last = Some(p);
            if m == AIR {
                removed.push(p);
                removed_air.push(p);
                return;
            }
            if claimed(p) {
                return;
            }
            let mut c = *entry;
            c.heat = c.heat.saturating_sub(conducted_out);
            let g = gain.remove(&p).unwrap_or(0);
            let sum = u64::from(c.heat) + u64::from(g);
            if sum > u64::from(HEAT_CAP) {
                *capped_heat = capped_heat.saturating_add(sum - u64::from(HEAT_CAP));
                c.heat = HEAT_CAP;
            } else {
                c.heat = sum as u32;
            }
            let def = mats.get(m).copied();
            let hold_final_burn = pending_dig && c.burn == 1;
            if c.burn > 0 {
                if !hold_final_burn {
                    c.burn -= 1;
                    if c.burn == 0 {
                        w.queue_dig_by(p[0], p[1], p[2], FIRE);
                        burned.insert(p);
                        *burned_total += 1;
                        burned_by_material[usize::from(m) & 15] += 1;
                        if !t.melt_flow.iter().flatten().any(|f| f.liquid == m) {
                            removed.push(p);
                            return;
                        }
                    }
                }
            } else if let Some(d) = def {
                if !pending_dig && d.kindling > 0 && d.fuel > 0 && c.heat >= d.kindling {
                    c.burn = t.burn_ticks;
                    ignited.push(p);
                }
                if d.melt > 0 && c.heat >= d.melt {
                    melting.push(p);
                }
            }
            if c.heat > 0 && !hold_final_burn {
                let lost = (u64::from(c.heat) * u64::from(t.cooling_milli) / 1000).max(1) as u32;
                c.heat = c.heat.saturating_sub(lost);
            }
            if c.heat == 0 && c.burn == 0 && !t.melt_flow.iter().flatten().any(|f| f.liquid == m) {
                removed.push(p);
            } else {
                *entry = c;
            }
        };
        if let Some(start) = *cursor {
            for (p, entry) in cells.range_mut(start..).take(first_len) {
                commit(p, entry);
            }
        }
        let bound = cursor.unwrap_or([u32::MAX; 3]);
        for (p, entry) in cells.range_mut(..bound).take(batch_len - first_len) {
            commit(p, entry);
        }
        debug_assert!(inputs.next().is_none());
        for p in removed {
            cells.remove(&p);
        }
        for p in removed_air {
            molten.remove(&p);
        }
        for (q, g) in gain.remaining() {
            let c = cells.entry(q).or_default();
            let sum = u64::from(c.heat) + u64::from(g);
            if sum > u64::from(HEAT_CAP) {
                *capped_heat = capped_heat.saturating_add(sum - u64::from(HEAT_CAP));
                c.heat = HEAT_CAP;
            } else {
                c.heat = sum as u32;
            }
        }
        *cursor = last.and_then(|l| {
            cells
                .range((std::ops::Bound::Excluded(l), std::ops::Bound::Unbounded))
                .next()
                .map(|(k, _)| *k)
        });
    }
    /// A voxel the range took: its heat went with it.
    pub fn forget(&mut self, p: [u32; 3]) {
        self.cells.remove(&p);
        self.molten.remove(&p);
    }
    pub fn save(&self, b: &mut Blob) {
        b.u32(self.cells.len() as u32);
        for (p, c) in &self.cells {
            for v in p {
                b.u32(*v);
            }
            b.u32(c.heat);
            b.u32(u32::from(c.burn));
        }
        b.bool(self.cursor.is_some());
        if let Some(c) = self.cursor {
            for v in c {
                b.u32(v);
            }
        }
        b.u64(self.burned_total);
        for n in self.burned_by_material {
            b.u64(n);
        }
        b.u64(self.melted_total);
    }
    pub fn load(s: &mut Scan, w: &World, t: &HeatTuning) -> Option<Self> {
        let mut h = Self::default();
        let n = s.u32() as usize;
        if n as u64 > cell_count(w.nx, w.ny, w.nz) {
            return None;
        }
        let mut previous = None;
        for _ in 0..n {
            let p = [s.u32(), s.u32(), s.u32()];
            let heat = s.u32();
            let burn = s.u32();
            if !inside(w, p)
                || heat > HEAT_CAP
                || burn > u32::from(t.burn_ticks)
                || (heat == 0
                    && burn == 0
                    && !t
                        .melt_flow
                        .iter()
                        .flatten()
                        .any(|f| f.liquid == w.material(p[0], p[1], p[2])))
                || previous.is_some_and(|q| q >= p)
            {
                return None;
            }
            previous = Some(p);
            h.cells.insert(
                p,
                HeatCell {
                    heat,
                    burn: burn as u16,
                },
            );
            if t.melt_flow
                .iter()
                .flatten()
                .any(|f| f.liquid == w.material(p[0], p[1], p[2]))
            {
                h.molten.insert(p);
            }
        }
        if s.bool() {
            let c = [s.u32(), s.u32(), s.u32()];
            if !inside(w, c) {
                return None;
            }
            h.cursor = Some(c);
        }
        h.burned_total = s.u64();
        h.burned_by_material = std::array::from_fn(|_| s.u64());
        h.melted_total = s.u64();
        s.ok().then_some(h)
    }
}

/// Число ячеек мира в `u64`: у километровой карты 10000×192×10000
/// оно за пределом `u32`, и произведение в `u32` паниковало при
/// загрузке любого её снимка — `overflow-checks` включены во всех
/// профилях.
fn cell_count(nx: u32, ny: u32, nz: u32) -> u64 {
    u64::from(nx) * u64::from(ny) * u64::from(nz)
}
fn inside(w: &World, p: [u32; 3]) -> bool {
    p[0] < w.nx && p[1] < w.ny && p[2] < w.nz
}
fn neighbours(w: &World, p: [u32; 3]) -> impl Iterator<Item = (usize, [u32; 3])> + '_ {
    (0..6).filter_map(move |bit| {
        let a = bit / 2;
        let mut q = p;
        if bit % 2 == 0 {
            if p[a] == 0 {
                return None;
            }
            q[a] -= 1;
        } else {
            q[a] += 1;
            if !inside(w, q) {
                return None;
            }
        }
        Some((bit, q))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neighbour_gains_preserve_large_sums_zero_presence_and_order() {
        for parallel in [false, true] {
            let mut gains = Gains::new(parallel);
            for (p, heat) in [
                ([3, 2, 1], u32::MAX - 1),
                ([1, 2, 3], 0),
                ([3, 2, 1], 1),
                ([2, 3, 1], 400),
                ([2, 3, 1], 500),
            ] {
                gains.add(p, heat);
            }
            assert_eq!(gains.remove(&[2, 3, 1]), Some(900));
            assert_eq!(gains.remove(&[2, 3, 1]), None);
            assert_eq!(
                gains.remaining(),
                vec![([1, 2, 3], 0), ([3, 2, 1], u32::MAX)]
            );
        }
    }
    #[test]
    #[should_panic]
    fn overflowing_neighbour_gains_keep_the_reference_overflow_check() {
        let mut gains = Gains::new(true);
        gains.add([1; 3], u32::MAX);
        gains.add([1; 3], 1);
    }
    /// Объём километровой карты не помещается в `u32`.
    #[test]
    fn the_kilometre_map_volume_is_counted_without_overflow() {
        assert_eq!(cell_count(10_000, 192, 10_000), 19_200_000_000);
        assert!(cell_count(10_000, 192, 10_000) > u64::from(u32::MAX));
    }
    #[test]
    fn occupied_rows_deposit_the_same_heat_as_the_voxel_reference() {
        let mut w = World::new(96, 64, 96, 100, Box::new(Flat));
        w.queue_dig(31, 18, 31);
        w.queue_edit(voxel::Edit::put(65, 21, 32, 3));
        w.flush();
        let registry = mats();
        // Bursts one after another into the same ledger: the first joins an
        // empty map, the rest merge with cells already hot (ADR-461).
        let mut reference = Heat::default();
        let mut actual = Heat::default();
        for at in [
            [32, 20, 32],
            [64, 20, 32],
            [-4, 8, 1],
            [92, 63, 94],
            [40, 18, 30],
        ] {
            let radius: i32 = 32;
            let r2 = radius * radius;
            for z in at[2] - radius..=at[2] + radius {
                for y in at[1] - radius..=at[1] + radius {
                    for x in at[0] - radius..=at[0] + radius {
                        let d2 = (x - at[0]).pow(2) + (y - at[1]).pow(2) + (z - at[2]).pow(2);
                        if d2 >= r2 || x < 0 || y < 0 || z < 0 {
                            continue;
                        }
                        let p = [x as u32, y as u32, z as u32];
                        if !inside(&w, p) {
                            continue;
                        }
                        let m = w.material(p[0], p[1], p[2]);
                        if m != AIR
                            && registry
                                .get(m)
                                .is_some_and(|d| d.kindling > 0 || d.melt > 0)
                        {
                            reference.add(&w, p, (800u64 * (r2 - d2) as u64 / r2 as u64) as u32);
                        }
                    }
                }
            }
            actual.deposit(&w, &registry, at, radius, 800);
            assert_eq!(actual.cells, reference.cells, "deposit at {at:?}");
        }
    }
    struct Flat;
    impl voxel::Generator for Flat {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if y < 16 {
                1
            } else if (30..34).contains(&x) && (30..34).contains(&z) && y < 20 {
                // A block of fuel on the ground.
                4
            } else {
                0
            }
        }
    }
    fn tuning() -> HeatTuning {
        HeatTuning::from_ron(include_str!("../../../data/heat.ron")).unwrap()
    }
    fn mats() -> Registry {
        modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
            .unwrap()
    }
    #[test]
    fn melt_reservation_forecast_uses_the_inclusive_saved_cursor_and_bounded_work() {
        let mut w = World::new(64, 64, 64, 100, Box::new(Flat));
        let mut heat = Heat::default();
        for x in 5..8 {
            w.queue_edit(voxel::Edit::put(x, 20, 5, 3));
        }
        w.flush();
        for x in 5..8 {
            heat.add(&w, [x, 20, 5], if x == 6 { 1000 } else { 1 });
        }
        heat.cursor = Some([6, 20, 5]);
        let registry = mats();
        assert_eq!(heat.melting_slots(&w, &registry, 1, 1, |_| false), 1);
        assert_eq!(heat.melting_slots(&w, &registry, 1, 1, |_| true), 0);
        assert_eq!(heat.melting_slots(&w, &registry, 1, 0, |_| false), 0);
        let mut saved = Blob::new();
        heat.save(&mut saved);
        let restored = Heat::load(&mut Scan::new(&saved.v), &w, &tuning()).unwrap();
        assert_eq!(restored.melting_slots(&w, &registry, 1, 1, |_| false), 1);
        let mut actual = heat.clone();
        let mut t = tuning();
        t.cells_per_tick = 1;
        actual.step(&mut w, &registry, &t, |_| false);
        assert_eq!(actual.melting, vec![[6, 20, 5]]);
        heat.cursor = Some([7, 20, 5]);
        assert_eq!(heat.melting_slots(&w, &registry, 2, 1, |_| false), 0);
        assert_eq!(heat.melting_slots(&w, &registry, 3, 1, |_| false), 1);
    }
    #[test]
    fn parallel_world_reads_and_ordered_commit_match_reference_across_workers() {
        struct Grid;
        impl voxel::Generator for Grid {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 15 {
                    1
                } else {
                    [0, 3, 4, 5, 4, 5, 17][((x + y + z) % 7) as usize]
                }
            }
        }
        let registry = mats();
        let mut initial = Heat::default();
        for x in 0..19 {
            for y in 15..30 {
                for z in 0..19 {
                    initial.cells.insert(
                        [x, y, z],
                        HeatCell {
                            heat: if (x + z) % 3 == 0 { HEAT_CAP } else { 120 },
                            burn: match (x + y + z) % 4 {
                                0 => 1,
                                1 => 2,
                                _ => 0,
                            },
                        },
                    );
                }
            }
        }
        initial.cursor = Some([8, 20, 3]);
        let snapshot = |h: &Heat, w: &World| {
            let mut b = Blob::new();
            h.save(&mut b);
            w.save(&mut b);
            (b.v, h.ignited.clone(), h.burned.clone(), h.melting.clone())
        };
        for workers in [1, 2, 4, 6, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            for budget in [0, 1, 31, 1023, 1024, 4096] {
                let mut t = tuning();
                t.cells_per_tick = budget;
                let mut serial = initial.clone();
                let mut parallel = initial.clone();
                let mut reference_world = World::new(64, 48, 64, 4096, Box::new(Grid));
                let mut world = World::new(64, 48, 64, 4096, Box::new(Grid));
                for tick in 0..8 {
                    if tick == 4 {
                        serial.cursor = None;
                        parallel.cursor = None;
                    }
                    let reference_calls = std::cell::RefCell::new(Vec::new());
                    let claimed = |p: [u32; 3]| {
                        let mut calls = reference_calls.borrow_mut();
                        let rank = calls.len() as u32;
                        calls.push(p);
                        (p[0] + rank) % 7 == tick % 7
                    };
                    serial.step_in(&mut reference_world, &registry, &t, claimed, false);
                    let trace = crate::task_trace::Trace::default();
                    let calls = pool.install(|| {
                        // A non-Sync callback stays on the ordered commit path.
                        let calls = std::cell::RefCell::new(Vec::new());
                        parallel.step_in_observed(
                            &mut world,
                            &registry,
                            &t,
                            |p| {
                                let mut calls = calls.borrow_mut();
                                let rank = calls.len() as u32;
                                calls.push(p);
                                (p[0] + rank) % 7 == tick % 7
                            },
                            (true, &|slot, event| trace.record(slot, event)),
                        );
                        calls.into_inner()
                    });
                    trace.balanced(&[
                        "physics_ground_heat",
                        "physics_ground_heat_read",
                        "physics_ground_heat_commit",
                    ]);
                    assert_eq!(calls, reference_calls.into_inner());
                    assert_eq!(
                        snapshot(&parallel, &world),
                        snapshot(&serial, &reference_world),
                        "workers={workers}, budget={budget}, tick={tick}"
                    );
                    if budget == 4096 && tick == 0 {
                        assert!(!parallel.ignited.is_empty());
                        assert!(!parallel.burned.is_empty());
                        assert!(!parallel.melting.is_empty());
                        assert!(world.queued() > 0);
                        assert!(parallel.burned_total > 0);
                    }
                    world.flush();
                    reference_world.flush();
                    assert_eq!(
                        snapshot(&parallel, &world),
                        snapshot(&serial, &reference_world)
                    );
                }
            }
        }
        let mut empty = Heat::default();
        empty.step_in(
            &mut World::new(64, 48, 64, 4096, Box::new(Grid)),
            &registry,
            &tuning(),
            |_| false,
            true,
        );
        assert!(empty.cells.is_empty() && empty.cursor.is_none());
    }
    #[test]
    fn bare_soil_cools_to_nothing_and_fuel_lights_spreads_and_burns_out() {
        let mut w = World::new(64, 32, 64, 4096, Box::new(Flat));
        let (t, mats) = (tuning(), mats());
        let mut h = Heat::default();
        // Bare soil holds no heat: nothing there can burn.
        h.deposit(&w, &mats, [10, 16, 10], 3, 60);
        assert_eq!((h.hot(), h.burning()), (0, 0));
        // A burst beside the block lights only the fuel it reaches, less
        // towards the edge of its reach.
        h.deposit(&w, &mats, [28, 16, 32], 6, 60);
        assert!(h.hot() > 0 && h.hot() < 64, "reach: {}", h.hot());
        assert!(h.cell([30, 16, 32]).heat > h.cell([33, 16, 32]).heat);
        h.deposit(&w, &mats, [10, 16, 10], 3, 0);
        let mut hot = Heat::default();
        hot.add(&w, [30, 16, 30], 30);
        let mut h = hot;
        let mut lit = 0;
        let (mut first, mut last) = (None, None);
        for tick in 0..900 {
            h.step(&mut w, &mats, &t, |_| false);
            w.flush();
            if !h.ignited.is_empty() {
                first.get_or_insert(tick);
                last = Some(tick);
                lit += h.ignited.len();
            }
            if lit > 0 && h.burning() == 0 && h.hot() == 0 {
                assert!(tick > 60, "the block burned out too fast");
                break;
            }
        }
        assert_eq!(
            h.burned_total, 64,
            "the whole block did not burn: lit {lit}"
        );
        assert_eq!(h.burned_by_material[4], 64);
        // A front, not a flash: the far corner lights well after the first cell.
        assert!(
            last.unwrap() - first.unwrap() >= 8,
            "the fire did not spread, it flashed: lit {first:?}..{last:?}"
        );
        assert_eq!((h.burning(), h.hot()), (0, 0));
        assert_eq!(w.material(31, 17, 31), AIR);
        assert_eq!(w.material(31, 15, 31), 1, "soil burned");
    }

    #[test]
    fn hot_terrain_conduction_ignites_adjacent_wood_and_conserves_energy() {
        let mut w = World::new(32, 32, 32, 1024, Box::new(Flat));
        let mats =
            modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
                .unwrap();
        let t = HeatTuning::from_ron(include_str!("../../../data/heat.ron")).unwrap();
        assert!(t.conduction_milli > 0);
        // Place molten steel (13) directly next to dry foliage (4, kindling=30).
        w.queue_transfer(voxel::Edit::put(16, 16, 16, 13));
        w.queue_transfer(voxel::Edit::put(17, 16, 16, 4));
        w.flush_transfers();
        let mut h_par = Heat::default();
        let mut h_ser = Heat::default();
        h_par.add(&w, [16, 16, 16], 2000);
        h_ser.add(&w, [16, 16, 16], 2000);
        let mut w_ser = World::new(32, 32, 32, 1024, Box::new(Flat));
        w_ser.queue_transfer(voxel::Edit::put(16, 16, 16, 13));
        w_ser.queue_transfer(voxel::Edit::put(17, 16, 16, 4));
        w_ser.flush_transfers();
        let mut ignited = false;
        for _ in 0..20 {
            h_par.step_in(&mut w, &mats, &t, |_| false, true);
            h_ser.step_in(&mut w_ser, &mats, &t, |_| false, false);
            assert_eq!(h_par.cells, h_ser.cells, "parallel/serial conduction mismatch");
            if h_par.ignited.contains(&[17, 16, 16]) {
                ignited = true;
                break;
            }
        }
        assert!(ignited, "molten steel must conduct enough heat to ignite adjacent foliage");
    }

    #[test]
    fn queued_fire_burnout_under_drain_backlog_never_reignites_or_queues_duplicate_dig() {
        let mats =
            modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
                .unwrap();
        let mut t = HeatTuning::from_ron(include_str!("../../../data/heat.ron")).unwrap();
        t.burn_ticks = 4;
        let mut w_par = World::new(16, 16, 16, 0, Box::new(Flat));
        let mut w_ser = World::new(16, 16, 16, 0, Box::new(Flat));
        for w in [&mut w_par, &mut w_ser] {
            w.queue_transfer(voxel::Edit::put(8, 8, 8, 4));
            w.queue_transfer(voxel::Edit::put(9, 8, 8, 5));
            w.flush_transfers();
        }
        let mut h_par = Heat::default();
        let mut h_ser = Heat::default();
        for (h, w) in [(&mut h_par, &w_par), (&mut h_ser, &w_ser)] {
            h.add(w, [8, 8, 8], 100);
            h.add(w, [9, 8, 8], 300);
        }
        // `max_edits_per_tick == 0` holds the queued `FIRE` burnout edit in `w.queue`
        // while `[9, 8, 8]` keeps burning right next to `[8, 8, 8]`.
        for _ in 0..24 {
            h_par.step_in(&mut w_par, &mats, &t, |_| false, true);
            h_ser.step_in(&mut w_ser, &mats, &t, |_| false, false);
            assert_eq!(h_par.cells, h_ser.cells);
            assert_eq!(h_par.burned_total, h_ser.burned_total);
        }
        assert_eq!(h_par.burned_total, 2, "each cell must burn out at most once");
        assert_eq!(w_par.queued(), 2, "must never queue duplicate FIRE digs under backlog");
        assert_eq!(h_par.burning(), 0);
        w_par.max_edits_per_tick = 16;
        w_par.flush();
        assert_eq!(w_par.material(8, 8, 8), AIR);
        assert_eq!(w_par.material(9, 8, 8), AIR);
        h_par.step_in(&mut w_par, &mats, &t, |_| false, true);
        assert_eq!(h_par.cell([8, 8, 8]), HeatCell::default());
        assert_eq!(h_par.cell([9, 8, 8]), HeatCell::default());
    }

    #[test]
    fn pending_noop_dig_on_molten_steel_preserves_save_restore_freeze_parity() {
        let mats =
            modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
                .unwrap();
        let t = HeatTuning::from_ron(include_str!("../../../data/heat.ron")).unwrap();
        let mut w_live = World::new(16, 24, 16, 16, Box::new(Flat));
        w_live.queue_transfer(voxel::Edit::put(8, 16, 8, 13));
        w_live.flush_transfers();
        let mut h_live = Heat::default();
        h_live.add(&w_live, [8, 16, 8], 100);
        h_live.mark_molten([8, 16, 8]);
        // Queue a conditional `dig_if` expecting wrong material `2` (will become a no-op on flush).
        w_live.queue_edit(voxel::Edit::dig_if(8, 16, 8, 2));
        assert!(w_live.has_pending_dig(8, 16, 8));
        h_live.step_in(&mut w_live, &mats, &t, |_| false, true);

        // Save/restore right after `Heat::step` while `dig_if` is still queued.
        let mut hb = Blob::new();
        h_live.save(&mut hb);
        let mut wb = Blob::new();
        w_live.save(&mut wb);
        let mut w_rest = World::new(16, 24, 16, 16, Box::new(Flat));
        assert!(w_rest.load(&mut Scan::new(&wb.v)));
        let mut h_rest = Heat::load(&mut Scan::new(&hb.v), &w_rest, &t).unwrap();

        w_live.flush();
        w_rest.flush();
        h_live.step_molten(&mut w_live, &t, 1, |_| false);
        h_rest.step_molten(&mut w_rest, &t, 1, |_| false);
        w_live.flush();
        w_rest.flush();
        assert_eq!(w_live.material(8, 16, 8), 3, "cooled molten steel must freeze to Mat 3");
        assert_eq!(w_rest.material(8, 16, 8), 3, "restored molten steel must match live freeze");
        assert_eq!(w_live.bits(), w_rest.bits());
    }

    #[test]
    fn siege_laser_heat_on_wood_and_molten_over_soil_never_floods_inert_ground() {
        let mats =
            modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
                .unwrap();
        let t = HeatTuning::from_ron(include_str!("../../../data/heat.ron")).unwrap();
        let mut w_par = World::new(32, 32, 32, 1024, Box::new(Flat));
        let mut w_ser = World::new(32, 32, 32, 1024, Box::new(Flat));
        for w in [&mut w_par, &mut w_ser] {
            // `y = 15` is inert `Mat 1` soil in `Flat`. Place trunk wood (`Mat 5`)
            // and molten steel (`Mat 13`) directly resting on `y = 15` at `HEAT_CAP`.
            w.queue_transfer(voxel::Edit::put(12, 16, 12, 5));
            w.queue_transfer(voxel::Edit::put(13, 16, 12, 13));
            w.flush_transfers();
        }
        let mut h_par = Heat::default();
        let mut h_ser = Heat::default();
        for (h, w) in [(&mut h_par, &w_par), (&mut h_ser, &w_ser)] {
            h.add(w, [12, 16, 12], HEAT_CAP);
            h.add(w, [13, 16, 12], HEAT_CAP);
            h.mark_molten([13, 16, 12]);
        }
        for _ in 0..30 {
            h_par.step_in(&mut w_par, &mats, &t, |_| false, true);
            h_ser.step_in(&mut w_ser, &mats, &t, |_| false, false);
            assert_eq!(h_par.cells, h_ser.cells);
            assert!(
                h_par
                    .cells
                    .keys()
                    .all(|p| w_par.material(p[0], p[1], p[2]) != 1),
                "inert Mat 1 underground soil must never enter Heat::cells: {:?}",
                h_par.cells.keys().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn pending_noop_dig_on_burning_fuel_preserves_burnout() {
        let mats =
            modding::data::materials_from_ron(include_str!("../../../data/range-materials.ron"))
                .unwrap();
        let mut t = HeatTuning::from_ron(include_str!("../../../data/heat.ron")).unwrap();
        t.burn_ticks = 2;
        for parallel in [false, true] {
            let mut w = World::new(16, 24, 16, 16, Box::new(Flat));
            w.queue_transfer(voxel::Edit::put(8, 16, 8, 4));
            w.flush_transfers();
            let mut h = Heat::default();
            h.add(&w, [8, 16, 8], 100);
            // Tick 1: ignites (`burn = 2`).
            h.step_in(&mut w, &mats, &t, |_| false, parallel);
            assert_eq!(h.cell([8, 16, 8]).burn, 2);
            // Tick 2: burns down (`burn = 1`).
            h.step_in(&mut w, &mats, &t, |_| false, parallel);
            assert_eq!(h.cell([8, 16, 8]).burn, 1);
            // Queue a wrong-material `dig_if` that will no-op on `w.flush()`.
            w.queue_edit(voxel::Edit::dig_if(8, 16, 8, 2));
            assert!(w.has_pending_dig(8, 16, 8));
            // Tick 3: `pending_dig && burn == 1` holds the final burnout tick without cancelling it!
            h.step_in(&mut w, &mats, &t, |_| false, parallel);
            assert_eq!(h.cell([8, 16, 8]).burn, 1);
            assert_eq!(h.burned_total, 0);
            assert_eq!(w.queued(), 1, "no duplicate FIRE dig while pending_dig is undecided");
            // Drain the no-op `dig_if`: the voxel survives as `Mat 4`.
            w.flush();
            assert_eq!(w.material(8, 16, 8), 4);
            assert!(!w.has_pending_dig(8, 16, 8));
            // Tick 4: burnout completes cleanly (`burn: 1 -> 0`) and queues `FIRE`!
            h.step_in(&mut w, &mats, &t, |_| false, parallel);
            assert_eq!(h.burned_total, 1);
            assert!(
                h.burned_visual.is_empty(),
                "burned_visual must wait until World::flush confirms terrain removal"
            );
            w.flush();
            h.record_confirmed_burnouts(w.completed());
            assert_eq!(h.burned_visual, vec![[8, 16, 8]]);
            assert_eq!(w.material(8, 16, 8), AIR);
        }
    }
}
