//! Bounded local heat on surviving range bodies. No scalar unit hit points.
//! Conduction reads the old field; gains are committed together. Removed
//! material takes its heat with it. Cross-volume contact is a separate phase.
use super::{matter::Matter, BlastRange, RangeUnit};
use crate::heat::HEAT_CAP;
use fx::{
    blob::{Blob, Scan},
    Fx,
};
use modding::unit_heat::Tuning;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Unbounded};
use voxel::unit::{UnitBody, WORLD_MM};

/// Geometry and neighbour energy are immutable until the melting pass.
/// Capacity admission and total outflow still follow the source cursor order.
struct ConductionRead {
    heat: u32,
    neighbours: [Option<(Cell, u32)>; 6],
    pending_melt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cell {
    pub unit: u16,
    /// Zero is the root; other values are segment index + 1.
    pub part: u8,
    pub at: [u8; 3],
}
impl Cell {
    pub fn body(self, units: &[RangeUnit]) -> Option<&UnitBody> {
        let u = units.get(usize::from(self.unit))?;
        let b = if self.part == 0 {
            &u.body
        } else {
            let i = usize::from(self.part - 1);
            if *u.seg_gone.get(i)? {
                return None;
            }
            &u.body.segments.get(i)?.body
        };
        let [x, y, z] = self.at.map(usize::from);
        (x < usize::from(b.vol.nx)
            && y < usize::from(b.vol.ny)
            && z < usize::from(b.vol.nz)
            && b.vol.get(x, y, z))
        .then_some(b)
    }
    pub fn world(self, units: &[RangeUnit]) -> Option<[Fx; 3]> {
        self.body(units)?;
        let u = &units[usize::from(self.unit)];
        let root_frame = u.root_frame(usize::from(self.at[1]));
        let frame = if self.part == 0 {
            &root_frame
        } else {
            &u.seg_frames[usize::from(self.part - 1)]
        };
        let p = frame.world(
            self.at
                .map(|v| Fx::from_int(i32::from(v)).add(Fx::from_ratio(1, 2))),
        );
        Some([p.x, p.y, p.z])
    }
    fn neighbours(self) -> impl Iterator<Item = Self> {
        (0..3).flat_map(move |axis| {
            [-1, 1].into_iter().filter_map(move |d| {
                let value = i32::from(self.at[axis]) + d;
                if !(0..=255).contains(&value) {
                    return None;
                }
                let mut q = self;
                q.at[axis] = value as u8;
                Some(q)
            })
        })
    }
    pub(super) fn save(self, b: &mut Blob) {
        b.u32(u32::from(self.unit));
        b.u8(self.part);
        for v in self.at {
            b.u8(v);
        }
    }
    pub(super) fn load(s: &mut Scan) -> Option<Self> {
        Some(Self {
            unit: u16::try_from(s.u32()).ok()?,
            part: s.u8(),
            at: [s.u8(), s.u8(), s.u8()],
        })
    }
}
/// Energy normalized by physical volume, for comparing different cell sizes.
pub fn temperature(heat: u32, mm: u16) -> u32 {
    (u64::from(heat) * u64::from(WORLD_MM).pow(3) / u64::from(mm).max(1).pow(3))
        .min(u64::from(HEAT_CAP)) as u32
}
#[derive(Clone, Default)]
pub struct Thermals {
    cells: BTreeMap<Cell, u32>,
    cursor: Option<Cell>,
    pub melted: u64,
    /// Heat rejected at capacity or dissipated when a direct hit replaces a
    /// near-cold cell. Passive deposits never silently evict another cell.
    pub rejected_heat: u64,
}
impl Thermals {
    /// Keep overloaded direct-hit work moving instead of visiting a fixed
    /// fraction of an ever-growing field once every many seconds.
    fn work_limit(&self, t: &Tuning) -> usize {
        if self.cells.len() > t.max_cells || self.cells.len() >= 2048 {
            t.cells_per_tick
                .max(self.cells.len().div_ceil(4))
                .min(16384)
        } else {
            t.cells_per_tick
        }
    }
    pub(super) fn batch_after(&self, cursor: Option<Cell>, limit: usize) -> Vec<Cell> {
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
    pub(super) fn take_heat(&mut self, p: Cell, amount: u32) {
        if let Some(h) = self.cells.get_mut(&p) {
            *h = h.saturating_sub(amount);
            if *h == 0 {
                self.cells.remove(&p);
            }
        }
    }
    pub fn cells(&self) -> impl Iterator<Item = (Cell, u32)> + '_ {
        self.cells.iter().map(|(p, h)| (*p, *h))
    }
    pub fn hot(&self) -> usize {
        self.cells.len()
    }
    /// Bounded forecast for the next melting pass. Warm smoke/glow alone
    /// must not withhold capacity from ordinary projectile damage.
    pub(super) fn melting_slots(&self, units: &[RangeUnit], t: &Tuning) -> usize {
        self.batch_after(self.cursor, self.work_limit(t))
            .into_iter()
            .filter(|&p| {
                p.body(units).is_some_and(|body| {
                    let [x, y, z] = p.at.map(usize::from);
                    temperature(self.heat(p), body.mm)
                        >= t.softening[body.part_at(x, y, z) as usize]
                        && !units[usize::from(p.unit)].section_holds(usize::from(p.part), p.at)
                })
            })
            .count()
    }
    pub fn heat(&self, p: Cell) -> u32 {
        self.cells.get(&p).copied().unwrap_or(0)
    }
    pub fn deposit(&mut self, p: Cell, heat: u32, t: &Tuning) {
        if heat == 0 {
            return;
        }
        if self.cells.len() >= t.max_cells && !self.cells.contains_key(&p) {
            self.rejected_heat = self.rejected_heat.saturating_add(u64::from(heat));
            return;
        }
        let h = self.cells.entry(p).or_default();
        let used = heat.min(HEAT_CAP - *h);
        *h += used;
        self.rejected_heat = self.rejected_heat.saturating_add(u64::from(heat - used));
    }
    /// Accepted weapon energy owns its cell even beyond the passive diffusion
    /// budget. No earlier hot cell is evicted to make room for a new impact.
    pub(super) fn deposit_direct(&mut self, p: Cell, heat: u32, _t: &Tuning) {
        if heat == 0 {
            return;
        }
        let h = self.cells.entry(p).or_default();
        let used = heat.min(HEAT_CAP - *h);
        *h += used;
        self.rejected_heat = self.rejected_heat.saturating_add(u64::from(heat - used));
    }
    pub fn step(&mut self, units: &mut [RangeUnit], matter: &mut Matter, t: &Tuning) {
        self.step_observed(units, matter, t, |_| {}, &|_, _| {});
    }
    /// Quench submerged unit hull and articulated limb cells against free world
    /// water in bounded cursor order (`<= work_limit`), transferring extracted
    /// heat into conserved water evaporation (`vapor` + `vapor_events`).
    pub(super) fn quench_submerged(
        &mut self,
        units: &[RangeUnit],
        t: &Tuning,
        mut absorb_water: impl FnMut([i32; 3], u32) -> u32,
    ) {
        if self.cells.is_empty() {
            return;
        }
        let batch = self.batch_after(self.cursor, self.work_limit(t));
        for p in batch {
            let heat = self.heat(p);
            if heat == 0 {
                continue;
            }
            let Some(world_pos) = p.world(units) else {
                continue;
            };
            let cell = world_pos.map(Fx::to_int_trunc);
            let quenched = absorb_water(cell, heat).min(heat);
            if quenched > 0 {
                self.take_heat(p, quenched);
            }
        }
    }
    fn conduction_read(
        &self,
        p: Cell,
        units: &[RangeUnit],
        t: &Tuning,
        protect_melting: bool,
    ) -> Option<ConductionRead> {
        let body = p.body(units)?;
        let heat = self.heat(p);
        let mut neighbours = [None; 6];
        let [x, y, z] = p.at.map(usize::from);
        let pending_melt = protect_melting
            && temperature(heat, body.mm) >= t.softening[body.part_at(x, y, z) as usize]
            && !units[usize::from(p.unit)].section_holds(usize::from(p.part), p.at);
        if pending_melt {
            return Some(ConductionRead {
                heat,
                neighbours,
                pending_melt,
            });
        }
        for (slot, q) in neighbours.iter_mut().zip(p.neighbours()) {
            if q.body(units).is_some() {
                let other = self.heat(q);
                if heat > other {
                    *slot = Some((
                        q,
                        (u64::from(heat - other) * u64::from(t.conduction_milli) / 1000) as u32,
                    ));
                }
            }
        }
        Some(ConductionRead {
            heat,
            neighbours,
            pending_melt,
        })
    }
    fn conduction_delta(
        &mut self,
        batch: &[Cell],
        units: &[RangeUnit],
        t: &Tuning,
        parallel: bool,
        protect_melting: bool,
        task: &(impl Fn(usize, &'static str) + Send + Sync),
    ) -> BTreeMap<Cell, i64> {
        let read = |&p: &Cell| self.conduction_read(p, units, t, protect_melting);
        let reads: Vec<_> = if parallel && batch.len() >= 256 && rayon::current_num_threads() > 1 {
            batch
                .par_iter()
                .with_min_len(128)
                .map_init(
                    || {
                        crate::burst::PhysicsTask::new(
                            task,
                            "physics_unit_heat_read_begin",
                            "physics_unit_heat_read_end",
                        )
                    },
                    |_, p| read(p),
                )
                .collect()
        } else {
            let _read = crate::burst::PhysicsTask::new(
                task,
                "physics_unit_heat_read_begin",
                "physics_unit_heat_read_end",
            );
            batch.iter().map(read).collect()
        };
        let _commit = crate::burst::PhysicsTask::new(
            task,
            "physics_unit_heat_admit_begin",
            "physics_unit_heat_admit_end",
        );
        let mut delta = BTreeMap::<Cell, i64>::new();
        let mut new = BTreeSet::new();
        let shed_dead_pressure = self.cells.len().saturating_mul(2) >= t.max_cells;
        for (&p, read) in batch.iter().zip(reads) {
            let Some(read) = read else {
                // Keep removal here: it frees capacity at precisely the old
                // source position, including when the cursor wraps.
                self.cells.remove(&p);
                continue;
            };
            let heat = read.heat;
            if read.pending_melt {
                // The heat already crossed the melting threshold. Preserve
                // it until the physical removal is admitted; cooling while
                // the fragment pool is full used to cancel accepted damage.
                continue;
            }
            let dead_wreck = shed_dead_pressure
                && units
                    .get(usize::from(p.unit))
                    .is_some_and(|u| !u.status.alive);
            if dead_wreck {
                if let Some(body) = p.body(units) {
                    if temperature(heat, body.mm) < t.smoke {
                        *delta.entry(p).or_default() -= i64::from(heat);
                        continue;
                    }
                }
            }
            let effective_cooling = if dead_wreck {
                t.cooling_milli.saturating_mul(4).min(250).max(t.cooling_milli)
            } else {
                t.cooling_milli
            };
            let cooling = if effective_cooling == 0 {
                0
            } else {
                (u64::from(heat) * u64::from(effective_cooling) / 1000).max(1) as u32
            };
            let mut spent = i64::from(cooling);
            let mut available = heat.saturating_sub(cooling);
            for (q, requested) in read.neighbours.into_iter().flatten() {
                let share = requested.min(available);
                if share == 0 {
                    continue;
                }
                if !self.cells.contains_key(&q) && !new.contains(&q) {
                    if dead_wreck || self.cells.len() + new.len() >= t.max_cells {
                        continue;
                    }
                    new.insert(q);
                }
                spent += i64::from(share);
                *delta.entry(q).or_default() += i64::from(share);
                available -= share;
            }
            *delta.entry(p).or_default() -= spent;
        }
        delta
    }
    fn step_observed(
        &mut self,
        units: &mut [RangeUnit],
        matter: &mut Matter,
        t: &Tuning,
        mut completed: impl FnMut(&'static str),
        task: &(impl Fn(usize, &'static str) + Send + Sync),
    ) {
        let _total = crate::burst::PhysicsTask::new(
            task,
            "physics_unit_heat_begin",
            "physics_unit_heat_end",
        );
        let batch = self.batch_after(self.cursor, self.work_limit(t));
        self.cursor = batch.last().copied();
        let delta = self.conduction_delta(&batch, units, t, true, true, task);
        completed("unit_heat_conduction");
        for (p, change) in delta {
            let heat = i64::from(self.heat(p)) + change;
            if heat <= 0 {
                self.cells.remove(&p);
            } else {
                self.cells.insert(p, heat.min(i64::from(HEAT_CAP)) as u32);
            }
        }
        completed("unit_heat_commit");
        let mut changed = BTreeSet::new();
        // Nothing can free a fragment slot during this ordered melting pass.
        // Each successful melt emits exactly one flying piece; once full,
        // further attempts would only rescan every fragment to refuse it.
        let cargo_reserve = if units
            .iter()
            .any(|u| u.status.alive && u.kind == modding::range::RangeUnitKind::Crawler)
        {
            32
        } else {
            0
        };
        let mut room = if batch.is_empty() {
            0
        } else {
            matter
                .debris
                .fragment_room(&matter.tuning)
                .saturating_sub(cargo_reserve)
        };
        for p in batch {
            let Some(body) = p.body(units) else {
                self.cells.remove(&p);
                continue;
            };
            let cell = p.at.map(usize::from);
            let role = body.part_at(cell[0], cell[1], cell[2]) as usize;
            if temperature(self.heat(p), body.mm) < t.softening[role] {
                continue;
            }
            let id = usize::from(p.unit);
            let u = &mut units[id];
            // A detached section already owns its geometry and matter.
            if u.section_holds(usize::from(p.part), p.at) {
                continue;
            }
            if !matter.melt_unit_with_room(id, u, usize::from(p.part), cell, &mut room) {
                continue;
            }
            matter.liquefy_last_body_fragment(self.heat(p));
            if p.part == 0 {
                u.body.remove(cell[0], cell[1], cell[2]);
                u.removed.push(p.at);
                u.dents.remove(&p.at);
                u.detached += 1;
            } else {
                let seg = p.part - 1;
                u.body.segments[usize::from(seg)]
                    .body
                    .remove(cell[0], cell[1], cell[2]);
                u.seg_removed.push((seg, p.at));
                u.seg_dents.remove(&(seg, p.at));
                u.seg_detached += 1;
            }
            u.revision += 1;
            self.cells.remove(&p);
            self.melted += 1;
            changed.insert(id);
        }
        completed("unit_heat_melt");
        for id in changed {
            units[id].refresh_damage(id);
        }
        completed("unit_heat_damage");
    }
    pub fn save(&self, b: &mut Blob) {
        b.usize(self.cells.len());
        for (p, h) in &self.cells {
            p.save(b);
            b.u32(*h);
        }
        b.bool(self.cursor.is_some());
        if let Some(p) = self.cursor {
            p.save(b);
        }
        b.u64(self.melted);
        b.u64(self.rejected_heat);
    }
    pub fn load(&mut self, s: &mut Scan, units: &[RangeUnit], _t: &Tuning) -> Option<()> {
        let n = s.usize();
        // Direct weapon deposits can exceed the passive diffusion budget.
        // Encoded bytes and finite body dimensions bound untrusted saves.
        let geometry_limit = units.iter().fold(0usize, |total, u| {
            let volume = |b: &UnitBody| {
                usize::from(b.vol.nx) * usize::from(b.vol.ny) * usize::from(b.vol.nz)
            };
            u.body
                .segments
                .iter()
                .fold(total.saturating_add(volume(&u.body)), |sum, part| {
                    sum.saturating_add(volume(&part.body))
                })
        });
        if n > geometry_limit || n > s.left() / 12 {
            return None;
        }
        self.cells.clear();
        let mut prev = None;
        for _ in 0..n {
            let p = Cell::load(s)?;
            let heat = s.u32();
            // Removed geometry can remain queued until its next budget slice.
            let u = units.get(usize::from(p.unit))?;
            let b = if p.part == 0 {
                &u.body
            } else {
                &u.body.segments.get(usize::from(p.part - 1))?.body
            };
            let dims = [b.vol.nx, b.vol.ny, b.vol.nz];
            if prev.is_some_and(|old| old >= p)
                || !(1..=HEAT_CAP).contains(&heat)
                || (0..3).any(|a| p.at[a] >= dims[a])
            {
                return None;
            }
            prev = Some(p);
            self.cells.insert(p, heat);
        }
        self.cursor = if s.bool() { Some(Cell::load(s)?) } else { None };
        if self
            .cursor
            .is_some_and(|p| usize::from(p.unit) >= units.len())
        {
            return None;
        }
        self.melted = s.u64();
        self.rejected_heat = s.u64();
        s.ok().then_some(())
    }
}
impl BlastRange {
    pub(super) fn reserve_thermal_fragments(&mut self) {
        let slots = self
            .thermals
            .melting_slots(&self.units, &self.thermal_tuning);
        let ground = self.heat.melting_slots(
            &self.world,
            &self.matter.economy.mats,
            self.heat_tuning.cells_per_tick,
            self.thermal_tuning.cells_per_tick.saturating_sub(slots),
            |p| {
                self.matter.debris.claimed(p)
                    || self.heat_tuning.melt_flow.iter().flatten().any(|f| {
                        let mat = self.world.material(p[0], p[1], p[2]);
                        f.solid == mat || f.liquid == mat
                    })
            },
        );
        self.matter.reserve_heat(slots, ground);
    }
    #[cfg(test)]
    pub(super) fn step_unit_heat(&mut self) {
        self.step_unit_heat_observed(|_| {}, &|_, _| {});
    }
    pub(super) fn step_unit_heat_observed(
        &mut self,
        completed: impl FnMut(&'static str),
        task: &(impl Fn(usize, &'static str) + Send + Sync),
    ) {
        if self.water.has_free_water() && self.thermals.hot() > 0 {
            let size = self.size;
            let Self {
                thermals,
                units,
                water,
                thermal_tuning,
                ..
            } = self;
            thermals.quench_submerged(units, thermal_tuning, |p, avail| {
                if (0..3).all(|a| p[a] >= 0 && (p[a] as u32) < size[a]) {
                    let wp = p.map(|v| v as u32);
                    if water.amount(wp) > 0 {
                        return water.absorb_heat(wp, avail, size);
                    }
                }
                0
            });
        }
        self.matter.set_melt_tuning(self.heat_tuning);
        self.thermals.step_observed(
            &mut self.units,
            &mut self.matter,
            &self.thermal_tuning,
            completed,
            task,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::unit::Part;
    // Original cursor-ordered conduction, including admission and stale removal.
    fn old_delta(
        field: &mut Thermals,
        batch: &[Cell],
        units: &[RangeUnit],
        t: &Tuning,
    ) -> BTreeMap<Cell, i64> {
        let mut delta = BTreeMap::<Cell, i64>::new();
        let mut new = BTreeSet::new();
        for &p in batch {
            let heat = field.heat(p);
            if p.body(units).is_none() {
                field.cells.remove(&p);
                continue;
            }
            let cooling = if t.cooling_milli == 0 {
                0
            } else {
                (u64::from(heat) * u64::from(t.cooling_milli) / 1000).max(1) as u32
            };
            *delta.entry(p).or_default() -= i64::from(cooling);
            let mut available = heat.saturating_sub(cooling);
            for q in p.neighbours() {
                if q.body(units).is_none() {
                    continue;
                }
                let share = ((u64::from(heat.saturating_sub(field.heat(q)))
                    * u64::from(t.conduction_milli)
                    / 1000) as u32)
                    .min(available);
                if share == 0 {
                    continue;
                }
                if !field.cells.contains_key(&q) && !new.contains(&q) {
                    if field.cells.len() + new.len() >= t.max_cells {
                        continue;
                    }
                    new.insert(q);
                }
                *delta.entry(p).or_default() -= i64::from(share);
                *delta.entry(q).or_default() += i64::from(share);
                available -= share;
            }
        }
        delta
    }
    #[test]
    fn parallel_conduction_matches_old_admission_with_cursor_wrap_and_removed_cells() {
        let mut r = range();
        r.units.push(RangeUnit::new([200, 16, 200]));
        let b = &r.units[0].body;
        let mut cells = Vec::new();
        for x in 0..b.vol.nx {
            for y in 0..b.vol.ny {
                for z in 0..b.vol.nz {
                    let p = Cell {
                        unit: 0,
                        part: 0,
                        at: [x, y, z],
                    };
                    if p.body(&r.units).is_some() {
                        cells.push(p);
                    }
                }
            }
        }
        assert!(cells.len() >= 600);
        let mut initial: BTreeMap<_, _> = cells
            .iter()
            .step_by(2)
            .take(480)
            .enumerate()
            .map(|(i, &p)| {
                (
                    p,
                    if i % 5 == 0 {
                        HEAT_CAP
                    } else {
                        (i as u32 * 7919) % 50000 + 1
                    },
                )
            })
            .collect();
        for unit in 0..2 {
            let b = &r.units[unit].body.segments[0].body;
            let mut count = 0;
            'segment: for x in 0..b.vol.nx {
                for y in 0..b.vol.ny {
                    for z in 0..b.vol.nz {
                        let p = Cell {
                            unit: unit as u16,
                            part: 1,
                            at: [x, y, z],
                        };
                        if p.body(&r.units).is_some() {
                            initial.insert(p, HEAT_CAP / (count + 1));
                            count += 1;
                            if count == 60 {
                                break 'segment;
                            }
                        }
                    }
                }
            }
            assert_eq!(count, 60);
        }
        assert_eq!(initial.len(), 600);
        for &p in initial.keys().step_by(11) {
            let [x, y, z] = p.at.map(usize::from);
            let u = &mut r.units[usize::from(p.unit)];
            if p.part == 0 {
                u.body.remove(x, y, z);
            } else {
                u.body.segments[usize::from(p.part - 1)]
                    .body
                    .remove(x, y, z);
            }
        }
        r.units[1].seg_gone[0] = true;
        for workers in [1, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            for limit in [7, 256, 512, 600] {
                for capacity in [600, 601, 610, 16384] {
                    for (cooling, conduction) in [(0, 0), (0, 150), (8, 8), (1000, 150)] {
                        for cursor in [None, initial.keys().nth(311).copied()] {
                            let mut tuning = r.thermal_tuning.clone();
                            tuning.cooling_milli = cooling;
                            tuning.conduction_milli = conduction;
                            tuning.max_cells = capacity;
                            let mut expected = Thermals {
                                cells: initial.clone(),
                                ..Default::default()
                            };
                            let batch = expected.batch_after(cursor, limit);
                            let wanted = old_delta(&mut expected, &batch, &r.units, &tuning);
                            for parallel in [false, true] {
                                let mut actual = Thermals {
                                    cells: initial.clone(),
                                    ..Default::default()
                                };
                                let got = pool.install(|| {
                                    actual.conduction_delta(
                                        &batch,
                                        &r.units,
                                        &tuning,
                                        parallel,
                                        false,
                                        &|_, _| {},
                                    )
                                });
                                assert_eq!(
                                    got, wanted,
                                    "workers={workers} limit={limit} capacity={capacity}"
                                );
                                assert_eq!(actual.cells, expected.cells);
                            }
                        }
                    }
                }
            }
        }
    }
    fn range() -> BlastRange {
        let c = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/flamethrower.ron"
        ))
        .unwrap();
        let mut r = BlastRange::new(c);
        r.control();
        r
    }
    fn cell(r: &BlastRange, role: Part) -> Cell {
        let b = &r.units[0].body;
        for z in 0..b.vol.nz {
            for y in 0..b.vol.ny {
                for x in 0..b.vol.nx {
                    if b.vol.get(x as usize, y as usize, z as usize)
                        && b.part_at(x as usize, y as usize, z as usize) == role
                    {
                        return Cell {
                            unit: 0,
                            part: 0,
                            at: [x, y, z],
                        };
                    }
                }
            }
        }
        panic!("missing test role");
    }
    fn energy(r: &BlastRange) -> u64 {
        r.thermals.cells().map(|(_, h)| u64::from(h)).sum()
    }
    #[test]
    fn conduction_conserves_energy_and_moves_only_to_solid_neighbours() {
        let mut r = range();
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.softening = [100000; 5];
        let p = cell(&r, Part::Armour);
        let near: Vec<_> = p
            .neighbours()
            .filter(|q| q.body(&r.units).is_some())
            .collect();
        assert!(!near.is_empty());
        r.thermals.deposit(p, 600, &r.thermal_tuning);
        r.step_unit_heat();
        assert_eq!(energy(&r), 600);
        assert!(near.iter().any(|q| r.thermals.heat(*q) > 0));
        assert!(r.thermals.cells().all(|(q, _)| q == p || near.contains(&q)));
        for _ in 0..80 {
            r.step_unit_heat();
        }
        assert_eq!(energy(&r), 600);
        assert_eq!(r.thermals.melted, 0);
        assert_eq!(temperature(1000, 200), 125);
    }
    #[test]
    fn short_heating_cools_without_cutting_armour() {
        let mut r = range();
        let p = cell(&r, Part::Armour);
        r.thermals.deposit(p, 100, &r.thermal_tuning);
        for _ in 0..400 {
            r.step_unit_heat();
        }
        assert_eq!(r.thermals.hot(), 0);
        assert_eq!(r.units[0].revision, 0);
    }
    #[test]
    fn molten_hull_cell_uses_the_same_liquid_phase_as_world_steel() {
        let mut r = range();
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.conduction_milli = 0;
        let p = cell(&r, Part::Armour);
        let mm = p.body(&r.units).unwrap().mm;
        let heat = (500u64 * u64::from(mm).pow(3) / u64::from(WORLD_MM).pow(3)) as u32;
        let held = r.matter.body_container(0);
        let before = r.matter.economy.ledger.held(held);
        r.thermals.deposit_direct(p, heat, &r.thermal_tuning);
        r.step_unit_heat();
        assert!(p.body(&r.units).is_none());
        let f = r.matter.debris.fragments.last().unwrap();
        assert_eq!(f.material, 13, "molten hull became an ordinary steel fragment");
        assert_eq!(r.matter.economy.ledger.held(held) + r.matter.economy.ledger.held(f.held), before);
        assert!(r.matter.economy.ledger.balanced());
    }
    #[test]
    fn molten_hull_descends_without_bounce_freezes_and_restores_with_exact_matter() {
        let mut r = range();
        r.thermal_tuning.conduction_milli = 0;
        let p = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p, 500, &r.thermal_tuning);
        r.step_unit_heat();
        let f = r.matter.debris.fragments.last_mut().unwrap();
        f.position.y = Fx::from_int(80);
        let id = f.id;
        let held = f.held;
        let amount = r.matter.economy.ledger.held(held);
        let mass = f.mass_g;
        let mut copy = BlastRange::restore_observed(r.config, &r.snapshot(), |phase, offset, id| eprintln!("drop restore {phase} {offset} {id:?}")).expect("hot drop restore");
        assert_eq!(r.state_hash(), copy.state_hash());
        let start = r.matter.debris.fragments.last().unwrap().position;
        let mut descended = false;
        for tick in 0..100 {
            for sim in [&mut r, &mut copy] {
                sim.matter.debris.step_molten(&sim.world, &mut sim.matter.economy,
                    &sim.matter.tuning, &sim.heat_tuning, Fx::from_ratio(1, 2), tick, &[]);
                assert_eq!(sim.matter.economy.ledger.held(held), amount);
                assert!(sim.matter.economy.ledger.balanced());
            }
            assert_eq!(r.state_hash(), copy.state_hash(), "drop replay tick {tick}");
            let f = r.matter.debris.fragments.last().unwrap();
            descended |= f.position.y < start.y;
            assert!(f.velocity.y <= Fx::ZERO, "liquid bounced upward");
            assert_eq!(f.mass_g, mass);
            if r.matter.debris.molten_heat(id).is_some() {
                assert!(!f.resting, "liquid acquired solid support state");
            }
        }
        assert!(descended);
        assert!(r.matter.debris.molten_heat(id).is_none());
        assert_eq!(r.matter.debris.fragments.last().unwrap().material, 3);
        assert!(BlastRange::restore(r.config, &r.snapshot()).is_some());
    }
    #[test]
    fn molten_hull_absorbs_volume_scaled_vapor_energy_and_sinks_exactly_once() {
        let mut r = range();
        r.thermal_tuning.conduction_milli = 0;
        let p = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p, 500, &r.thermal_tuning);
        r.step_unit_heat();
        let f = r.matter.debris.fragments.last().unwrap();
        let (id, held, mm) = (f.id, f.held, f.mm);
        let amount = r.matter.economy.ledger.held(held);
        let threshold = (1080u64 * u64::from(mm).pow(3) / u64::from(WORLD_MM).pow(3)) as u32;
        let mut restored = BlastRange::restore_observed(r.config, &r.snapshot(), |phase, offset, id| eprintln!("vapor restore {phase} {offset} {id:?}")).unwrap();
        for sim in [&mut r, &mut restored] {
            let before = sim.matter.economy.ledger.sunk(crate::matter::Sink::Pulverised);
            let energy = sim.matter.debris.molten_heat(id).unwrap();
            let needed = threshold - energy;
            assert_eq!(sim.matter.debris.heat_molten(id, needed - 1, &sim.heat_tuning, &mut sim.matter.economy), (needed - 1, false));
            assert_eq!(sim.matter.economy.ledger.sunk(crate::matter::Sink::Pulverised), before);
            assert_eq!(sim.matter.debris.heat_molten(id, 51, &sim.heat_tuning, &mut sim.matter.economy), (1, true));
            assert_eq!(sim.matter.debris.heat_molten(id, 51, &sim.heat_tuning, &mut sim.matter.economy), (0, true));
            assert_eq!(sim.matter.economy.ledger.sunk(crate::matter::Sink::Pulverised), before + amount);
            assert!(!sim.matter.debris.fragments.iter().any(|f| f.id == id));
            assert!(sim.matter.economy.ledger.balanced());
        }
        assert_eq!(r.state_hash(), restored.state_hash());
    }
    #[test]
    fn batched_molten_vaporisation_matches_sequential_with_container_reuse_and_restore() {
        let mut seq = range();
        seq.thermal_tuning.conduction_milli = 0;
        let mut picked = Vec::new();
        let b = &seq.units[0].body;
        for z in 0..b.vol.nz {
            for y in 0..b.vol.ny {
                for x in 0..b.vol.nx {
                    if b.vol.get(x as usize, y as usize, z as usize)
                        && b.part_at(x as usize, y as usize, z as usize) == Part::Armour
                        && picked.len() < 12
                    {
                        picked.push(Cell { unit: 0, part: 0, at: [x, y, z] });
                    }
                }
            }
        }
        for p in picked {
            seq.thermals.deposit_direct(p, 5000, &seq.thermal_tuning);
        }
        seq.step_unit_heat();
        seq.matter.debris.sync_settled_index(seq.matter.tuning.pile_cell);
        assert_eq!(seq.matter.debris.molten.cells.len(), 12);

        let mut batched = BlastRange::restore(seq.config, &seq.snapshot()).expect("restore");
        // Append an off-beam molten slag drop after restore on both sims to exercise
        // `register_molten_fragment` + `molten.slots` consistency across restore + append + flush.
        for sim in [&mut seq, &mut batched] {
            crate::blast::walking_arenas::spawn_molten_slag_drop(sim, [40, 24, 40], 13, 3500);
            sim.matter.debris.sync_settled_index(sim.matter.tuning.pile_cell);
        }
        let ids: Vec<u64> = seq.matter.debris.molten.cells.keys().copied().collect();
        let order = [ids[7], ids[1], ids[9], ids[3], ids[5]];

        for &id in &order {
            let (_, vap) = seq.matter.debris.heat_molten(
                id,
                1_000_000,
                &seq.heat_tuning,
                &mut seq.matter.economy,
            );
            assert!(vap);
        }

        let mut vapor_batch = crate::burst::molten::MoltenVaporBatch::default();
        for &id in &order {
            let drop_pos = batched
                .matter
                .debris
                .fragments
                .iter()
                .find(|f| f.id == id)
                .expect("live droplet")
                .position;
            let ray_origin = [Fx::ZERO, drop_pos.y, drop_pos.z];
            let ray_dir = [Fx::ONE, Fx::ZERO, Fx::ZERO];
            let contacts_before =
                batched
                    .matter
                    .debris
                    .molten_ray_contacts(ray_origin, ray_dir, Fx::from_int(1000));
            assert!(
                contacts_before.iter().any(|&(_, cid)| cid == id),
                "expected ray through droplet {id} to hit before vaporisation"
            );
            let (_, vap) = batched.matter.debris.heat_molten_batched(
                id,
                1_000_000,
                &batched.heat_tuning,
                &mut batched.matter.economy,
                Some(&mut vapor_batch),
            );
            assert!(vap);
            // Already-vaporised droplets must never reappear in ray contacts before flush.
            let contacts_after =
                batched
                    .matter
                    .debris
                    .molten_ray_contacts(ray_origin, ray_dir, Fx::from_int(1000));
            assert!(!contacts_after.iter().any(|&(_, cid)| cid == id));
        }
        vapor_batch.flush(&mut batched.matter.debris, &mut batched.matter.economy);

        // Verify exact container free-list LIFO order and zero ABA wreck erasure on reuse.
        for sim in [&mut seq, &mut batched] {
            for k in 0..3 {
                let reused = sim
                    .matter
                    .economy
                    .ledger
                    .create(crate::matter::Kind::Debris, 0, u64::MAX);
                let amt = sim.matter.economy.per_voxel(2);
                sim.matter.economy.ledger.reveal(sim.matter.economy.ground, amt);
                assert_eq!(
                    sim.matter.economy.ledger.transfer(sim.matter.economy.ground, reused, amt),
                    amt
                );
                sim.matter.debris.fragments.push(crate::burst::Fragment {
                    id: sim.matter.debris.next_id + 1 + k,
                    position: phys::V3::new(
                        Fx::from_int(64 + k as i32),
                        Fx::from_int(20),
                        Fx::from_int(64),
                    ),
                    velocity: phys::V3::ZERO,
                    material: 2,
                    paint: None,
                    mm: WORLD_MM,
                    basis: crate::burst::IDENTITY,
                    mass_g: 1000,
                    count: 1,
                    shape: 1,
                    side: 1,
                    chunk: None,
                    held: reused,
                    resting: true,
                });
                sim.matter.economy.wrecks.push(crate::economy::Wreck {
                    held: reused,
                    x: 64 + k as i32,
                    y: 20,
                    z: 64,
                });
            }
            sim.matter.debris.next_id += 3;
            assert!(sim.matter.economy.ledger.balanced());
        }

        assert_eq!(seq.snapshot(), batched.snapshot(), "snapshot bytes diverged");
        assert_eq!(seq.state_hash(), batched.state_hash(), "state_hash diverged");
        let r_seq = BlastRange::restore(seq.config, &seq.snapshot()).expect("restore seq");
        let r_bat = BlastRange::restore(batched.config, &batched.snapshot()).expect("restore bat");
        assert_eq!(r_seq.state_hash(), r_bat.state_hash());
    }
    #[test]
    fn dense_body_melt_rotates_bounded_moves_without_losing_heat_or_matter() {
        struct Floor;
        impl voxel::Generator for Floor {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 { if y < 2 { 1 } else { 0 } }
        }
        let mut r = range();
        r.world = voxel::World::new(512, 128, 512, 4096, Box::new(Floor));
        r.thermal_tuning.conduction_milli = 0;
        let mut cells = Vec::new();
        let b = &r.units[0].body;
        for z in 0..b.vol.nz { for y in 0..b.vol.ny { for x in 0..b.vol.nx {
            if b.vol.get(x as usize, y as usize, z as usize) && cells.len() < 64 {
                cells.push(Cell { unit: 0, part: 0, at: [x, y, z] });
            }
        } } }
        for p in cells { r.thermals.deposit_direct(p, 5000, &r.thermal_tuning); }
        r.step_unit_heat();
        assert_eq!(r.matter.debris.molten.cells.len(), 64);
        r.heat_tuning.melt_moves_per_tick = 2;
        r.heat_tuning.cooling_milli = 1;
        // Airborne free-fall runs every tick for all 64 droplets despite `melt_moves_per_tick = 2`.
        for f in &mut r.matter.debris.fragments {
            f.position.y = Fx::from_int(100);
        }
        r.matter.debris.step_molten(&r.world, &mut r.matter.economy, &r.matter.tuning,
            &r.heat_tuning, Fx::from_ratio(1, 2), 0, &[]);
        assert!(
            r.matter.debris.fragments.iter().all(|f| f.position.y < Fx::from_int(100)),
            "airborne molten droplets hung in mid-air under low melt_moves_per_tick"
        );
        // Supported viscous downhill creep off a raised ridge obeys `melt_moves_per_tick = 2`.
        for idx in 0..64u32 {
            r.world.queue_transfer(voxel::Edit::put(32 + idx, 2, 64, 3));
        }
        r.world.flush_transfers();
        let mut origins = BTreeMap::new();
        for (idx, f) in r.matter.debris.fragments.iter_mut().enumerate() {
            f.velocity = phys::V3::ZERO;
            f.position = phys::V3::new(
                Fx::from_int(32 + idx as i32).add(Fx::from_ratio(1, 2)),
                Fx::from_ratio(7, 2),
                Fx::from_ratio(129, 2),
            );
            origins.insert(f.id, f.position);
        }
        for tick in 0..32 {
            let old: Vec<_> = r.matter.debris.fragments.iter().map(|f| f.position).collect();
            r.matter.debris.step_molten(&r.world, &mut r.matter.economy, &r.matter.tuning,
                &r.heat_tuning, Fx::from_ratio(1, 2), tick, &[]);
            assert!(r.matter.debris.fragments.iter().zip(&old).filter(|(f, p)| f.position != **p).count() <= 2);
            assert_eq!(r.matter.debris.molten.cells.len(), 64);
            assert!(r.matter.economy.ledger.balanced());
        }
        assert!(r.matter.debris.fragments.iter().all(|f| f.position.y < origins[&f.id].y), "bounded flow starved later drops");
    }
    #[test]
    fn molten_hull_runs_off_a_step_then_stops_on_level_ground() {
        struct Floor;
        impl voxel::Generator for Floor {
            fn material(&self, _x: u32, y: u32, _z: u32) -> u16 { if y < 2 { 1 } else { 0 } }
        }
        let mut r = range();
        r.world = voxel::World::new(512, 128, 512, 4096, Box::new(Floor));
        r.thermal_tuning.conduction_milli = 0;
        let p = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p, 5000, &r.thermal_tuning);
        r.step_unit_heat();
        r.heat_tuning.cooling_milli = 1;
        r.world.queue_transfer(voxel::Edit::put(100, 2, 100, 3));
        r.world.flush_transfers();
        let f = r.matter.debris.fragments.last_mut().unwrap();
        f.position = phys::V3::new(Fx::from_ratio(201, 2), Fx::from_ratio(7, 2), Fx::from_ratio(201, 2));
        let start = f.position;
        for tick in 0..40 {
            r.matter.debris.step_molten(&r.world, &mut r.matter.economy, &r.matter.tuning,
                &r.heat_tuning, Fx::from_ratio(1, 2), tick, &[]);
        }
        let landed = r.matter.debris.fragments.last().unwrap().position;
        assert!(landed.y < start.y, "liquid never left the raised support");
        assert!(landed.x != start.x || landed.z != start.z);
        for tick in 40..80 {
            r.matter.debris.step_molten(&r.world, &mut r.matter.economy, &r.matter.tuning,
                &r.heat_tuning, Fx::from_ratio(1, 2), tick, &[]);
        }
        assert_eq!(r.matter.debris.fragments.last().unwrap().position, landed, "liquid drifts on a level floor");
        assert!(r.matter.economy.ledger.balanced());
    }
    #[test]
    fn engine_fails_before_armour_and_matter_falls_without_blast_impulse() {
        let mut r = range();
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.conduction_milli = 0;
        let armour = cell(&r, Part::Armour);
        let engine = cell(&r, Part::Engine);
        let held = r.matter.body_container(0);
        let before = r.matter.economy.ledger.get(held).held;
        r.thermals.deposit(armour, 250, &r.thermal_tuning);
        r.thermals.deposit(engine, 250, &r.thermal_tuning);
        r.step_unit_heat();
        assert!(armour.body(&r.units).is_some());
        assert!(engine.body(&r.units).is_none());
        assert_eq!(r.thermals.melted, 1);
        let f = r.matter.debris.fragments.last().unwrap();
        assert_eq!(f.velocity, phys::V3::ZERO);
        assert_eq!(
            r.matter.economy.ledger.get(held).held + r.matter.economy.ledger.get(f.held).held,
            before
        );
        assert_eq!(r.units[0].annihilated_mm3(), 0);
    }
    #[test]
    fn spider_high_contact_heat_fits_a_body_cell_and_roundtrips() {
        let mut r = range();
        let p = cell(&r, Part::Engine);
        let heat = super::super::motion::spider_tuning().laser.heat;
        r.thermals.deposit_direct(p, heat, &r.thermal_tuning);
        assert_eq!(heat, 320_000_000);
        assert_eq!(r.thermals.heat(p), heat);
        assert_eq!(r.thermals.rejected_heat, 0);
        let restored =
            BlastRange::restore(r.config, &r.snapshot()).expect("high body heat restore");
        assert_eq!(restored.thermals.heat(p), heat);
        assert_eq!(restored.state_hash(), r.state_hash());
    }
    #[test]
    fn full_fragment_pool_defers_melting_without_erasing_heat_or_matter() {
        let mut r = range();
        let p = cell(&r, Part::Engine);
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.conduction_milli = 0;
        r.thermals.deposit(p, 500, &r.thermal_tuning);
        let cap = r.matter.tuning.max_fragments;
        r.matter.tuning.max_fragments = 0;
        r.step_unit_heat();
        assert!(p.body(&r.units).is_some());
        assert_eq!(r.thermals.heat(p), 500);
        assert_eq!(
            r.matter.admission.melt,
            [0, 1],
            "full-pool melt must be observable"
        );
        r.matter.tuning.max_fragments = cap;
        r.step_unit_heat();
        assert!(p.body(&r.units).is_none());
    }
    #[test]
    fn saturated_fragment_pool_cannot_cool_away_an_admitted_melt() {
        let mut r = range();
        let p = cell(&r, Part::Engine);
        r.thermal_tuning.cooling_milli = 100;
        r.thermal_tuning.conduction_milli = 100;
        r.thermals.deposit_direct(p, 500, &r.thermal_tuning);
        let cap = r.matter.tuning.max_fragments;
        r.matter.tuning.max_fragments = 0;
        for _ in 0..20 {
            r.step_unit_heat();
        }
        assert!(p.body(&r.units).is_some());
        assert_eq!(
            r.thermals.heat(p),
            500,
            "accepted melting cooled away during the blockage"
        );
        r.matter.tuning.max_fragments = cap;
        r.step_unit_heat();
        assert!(p.body(&r.units).is_none(), "deferred melt did not resume");
        assert!(r.matter.economy.ledger.balanced());
    }
    #[test]
    fn saturated_hot_batch_retains_every_damage_cell() {
        let mut r = range();
        r.thermal_tuning.softening = [1; 5];
        let b = &r.units[0].body;
        let mut cells = Vec::new();
        'outer: for x in 0..b.vol.nx {
            for y in 0..b.vol.ny {
                for z in 0..b.vol.nz {
                    if b.vol.get(x as usize, y as usize, z as usize) {
                        cells.push(Cell {
                            unit: 0,
                            part: 0,
                            at: [x, y, z],
                        });
                        if cells.len() == 4096 {
                            break 'outer;
                        }
                    }
                }
            }
        }
        assert_eq!(cells.len(), 4096);
        for &p in &cells {
            r.thermals.deposit_direct(p, 1000, &r.thermal_tuning);
        }
        let start = std::time::Instant::now();
        for _ in 0..8 {
            let delta = r.thermals.conduction_delta(
                &cells,
                &r.units,
                &r.thermal_tuning,
                false,
                true,
                &|_, _| {},
            );
            assert!(
                delta.is_empty(),
                "waiting melt must not lose heat to cooling or conduction"
            );
        }
        eprintln!(
            "4096 waiting hot cells, eight passes: {} us",
            start.elapsed().as_micros()
        );
        assert_eq!(r.thermals.hot(), 4096);
    }
    #[test]
    fn melting_consumes_last_slot_and_retains_the_next_hot_cell() {
        let mut r = range();
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.conduction_milli = 0;
        r.thermal_tuning.softening = [1; 5];
        let a = cell(&r, Part::Armour);
        let b = cell(&r, Part::Engine);
        for p in [a, b] {
            r.thermals.deposit(p, 1000, &r.thermal_tuning);
        }
        let before = r.units[0].body.solid_count();
        r.matter.tuning.max_fragments = 1;
        r.matter.tuning.max_flying = 1;
        r.step_unit_heat();
        assert_eq!(r.thermals.melted, 1);
        assert_eq!(r.matter.debris.fragments.len(), 1);
        assert_eq!(r.units[0].body.solid_count(), before - 1);
        let (first, waiting) = if a < b { (a, b) } else { (b, a) };
        assert!(first.body(&r.units).is_none());
        assert!(waiting.body(&r.units).is_some());
        assert_eq!(r.thermals.heat(waiting), 1000);
        assert!(r.matter.economy.ledger.balanced());
        r.matter.tuning.max_fragments = 2;
        r.matter.tuning.max_flying = 2;
        r.step_unit_heat();
        assert_eq!(r.thermals.melted, 2);
        assert!(waiting.body(&r.units).is_none());
        assert_eq!(r.thermals.hot(), 0);
        assert!(r.matter.economy.ledger.balanced());
    }
    #[test]
    fn hot_armour_reservation_blocks_terrain_without_increasing_physical_capacity() {
        let mut r = range();
        let p = cell(&r, Part::Engine);
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.conduction_milli = 0;
        r.thermals.deposit(p, 500, &r.thermal_tuning);
        r.matter.tuning.max_flying = 1;
        r.matter.tuning.max_fragments = 1;
        r.reserve_thermal_fragments();
        assert_eq!(r.matter.claim_room(), 0);
        assert!(!r.matter.melt(&mut r.world, [40, 3, 40]));
        assert_eq!(r.matter.debris.claims(), 0);
        r.step_unit_heat();
        assert!(p.body(&r.units).is_none());
        assert_eq!(r.matter.debris.fragments.len(), 1);
        assert_eq!(r.matter.debris.fragment_room(&r.matter.tuning), 0);
        assert!(r.matter.economy.ledger.balanced());
        assert_eq!(r.matter.tuning.max_flying, 1);
    }
    #[test]
    fn warm_smoking_armour_does_not_reserve_projectile_capacity() {
        let mut r = range();
        let p = cell(&r, Part::Armour);
        r.thermals
            .deposit(p, r.thermal_tuning.smoke, &r.thermal_tuning);
        r.matter.tuning.max_flying = 1;
        r.matter.tuning.max_fragments = 1;
        r.reserve_thermal_fragments();
        assert_eq!(r.matter.claim_room(), 1);
        assert!(r.matter.melt(&mut r.world, [40, 3, 40]));
    }
    #[test]
    fn sleeping_debris_cannot_take_the_next_hot_armour_slot() {
        let mut r = range();
        let p = cell(&r, Part::Engine);
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.conduction_milli = 0;
        assert!(r.matter.melt(&mut r.world, [40, 3, 40]));
        r.world.flush();
        r.matter
            .debris
            .confirm(r.world.completed(), &mut r.matter.economy, &r.matter.tuning);
        assert_eq!(r.matter.debris.fragments.len(), 1);
        let f = &mut r.matter.debris.fragments[0];
        f.resting = true;
        f.position.y = Fx::from_int(80); // Unsupported pile waiting to wake.
        r.matter.tuning.max_flying = 1;
        r.matter.tuning.max_fragments = 2;
        r.thermals.deposit(p, 500, &r.thermal_tuning);
        for tick in 0..60 {
            r.reserve_thermal_fragments();
            r.world.flush();
            r.matter.flush(&r.world, true, 98, tick, &[], &[]);
            assert_eq!(r.matter.debris.fragment_pools(&r.matter.tuning).flying, 0);
        }
        assert_eq!(r.matter.debris.wakeups, 0);
        r.step_unit_heat();
        assert!(p.body(&r.units).is_none());
        assert_eq!(r.matter.debris.fragment_pools(&r.matter.tuning).flying, 1);
        assert!(r.matter.economy.ledger.balanced());
    }
    #[test]
    fn thermal_budget_rotates_and_full_field_keeps_existing_heat() {
        let mut r = range();
        let p = cell(&r, Part::Engine);
        r.thermal_tuning.max_cells = 1;
        r.thermal_tuning.cells_per_tick = 1;
        r.thermal_tuning.cooling_milli = 0;
        r.thermal_tuning.softening = [100000; 5];
        r.thermals.deposit(p, 500, &r.thermal_tuning);
        let q = p.neighbours().find(|q| q.body(&r.units).is_some()).unwrap();
        r.thermals.deposit(q, 100, &r.thermal_tuning);
        r.step_unit_heat();
        assert_eq!(r.thermals.hot(), 1);
        assert_eq!(energy(&r), 500);
        assert_eq!(r.thermals.rejected_heat, 100);
        r.thermal_tuning.max_cells = 10;
        r.thermal_tuning.conduction_milli = 0;
        r.thermal_tuning.cooling_milli = 100;
        r.thermals.deposit(q, 500, &r.thermal_tuning);
        r.step_unit_heat();
        r.step_unit_heat();
        assert_eq!(r.thermals.heat(p), 450);
        assert_eq!(r.thermals.heat(q), 450);
    }
    #[test]
    fn direct_heat_survives_a_full_field_and_roundtrips_without_eviction() {
        let mut r = range();
        let p = cell(&r, Part::Engine);
        let q = p.neighbours().find(|q| q.body(&r.units).is_some()).unwrap();
        r.thermal_tuning.max_cells = 1;
        r.thermals.deposit(p, 1, &r.thermal_tuning);
        let mut copy = BlastRange::restore(r.config, &r.snapshot()).unwrap();
        copy.thermal_tuning.max_cells = 1;
        for sim in [&mut r, &mut copy] {
            sim.thermals.deposit_direct(q, 500, &sim.thermal_tuning);
            assert_eq!(sim.thermals.heat(p), 1);
            assert_eq!(sim.thermals.heat(q), 500);
            assert_eq!(sim.thermals.hot(), 2);
            assert_eq!(sim.thermals.rejected_heat, 0);
            sim.thermals.deposit_direct(p, 500, &sim.thermal_tuning);
            assert_eq!(sim.thermals.heat(p), 501);
            assert_eq!(sim.thermals.heat(q), 500);
            assert_eq!(sim.thermals.rejected_heat, 0);
            let mut bytes = Blob::new();
            sim.thermals.save(&mut bytes);
            let mut restored = Thermals::default();
            restored
                .load(&mut Scan::new(&bytes.v), &sim.units, &sim.thermal_tuning)
                .unwrap();
            assert_eq!(restored.heat(p), 501);
            assert_eq!(restored.heat(q), 500);
        }
        assert_eq!(r.state_hash(), copy.state_hash());
    }
    #[test]
    fn moving_segment_retains_local_heat_and_snapshot_replays_cooling() {
        let mut a = range();
        let seg = &a.units[0].body.segments[0].body;
        let mut p = Cell {
            unit: 0,
            part: 1,
            at: [0; 3],
        };
        'outer: for z in 0..seg.vol.nz {
            for y in 0..seg.vol.ny {
                for x in 0..seg.vol.nx {
                    if seg.vol.get(x as usize, y as usize, z as usize) {
                        p.at = [x, y, z];
                        break 'outer;
                    }
                }
            }
        }
        let before = p.world(&a.units).unwrap();
        a.thermals.deposit(p, 250, &a.thermal_tuning);
        a.units[0].motion.pos[0] = a.units[0].motion.pos[0].add(Fx::from_int(20));
        a.units[0].update_pose(0);
        assert_eq!(
            p.world(&a.units).unwrap()[0].sub(before[0]),
            Fx::from_int(20)
        );
        assert_eq!(a.thermals.heat(p), 250);
        for _ in 0..3 {
            a.step();
        }
        assert!(a.thermals.hot() > 0);
        let mut b = BlastRange::restore(a.config, &a.snapshot()).unwrap();
        for _ in 0..75 {
            a.step();
            b.step();
            assert_eq!(a.state_hash(), b.state_hash());
        }
    }
    #[test]
    fn version_31_restores_a_cold_field() {
        let mut r = range();
        r.matter = Matter::new(&r.units);
        r.combustion = super::super::fire::Combustion::empty(r.units.len());
        let mut data = r.snapshot();
        let mut tail = Blob::new();
        r.save_after(&mut tail, 31);
        data.truncate(data.len() - tail.v.len());
        data[8..12].copy_from_slice(&31u32.to_le_bytes());
        let restored = BlastRange::restore(r.config, &data).unwrap();
        assert_eq!(restored.thermals.hot(), 0);
        assert_eq!(r.state_hash(), restored.state_hash());
    }

    #[test]
    fn molten_droplet_quenches_in_water_and_heats_landed_foliage() {
        // 1) Droplet entering water quenches to solid steel (3) and boils water.
        let mut r = range();
        r.thermal_tuning.conduction_milli = 0;
        let p = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p, 500, &r.thermal_tuning);
        r.step_unit_heat();
        let f = r.matter.debris.fragments.last_mut().unwrap();
        let id = f.id;
        let drop_pos = [32u32, 30, 32];
        f.position = phys::V3::new(
            Fx::from_int(drop_pos[0] as i32),
            Fx::from_int(drop_pos[1] as i32),
            Fx::from_int(drop_pos[2] as i32),
        );
        r.world.queue_transfer(voxel::Edit::put(drop_pos[0], drop_pos[1], drop_pos[2], 0));
        r.world.flush_transfers();
        assert!(r.water.edit_volume(drop_pos, true));
        let initial_water = r.water.stats().initial_units;
        let size = r.size;
        let water = &mut r.water;
        r.matter.debris.step_molten_interacting(
            &r.world,
            &mut r.matter.economy,
            &r.matter.tuning,
            &r.heat_tuning,
            Fx::from_ratio(1, 2),
            0,
            &[],
            |lo, hi, energy| {
                if energy == 0 {
                    u32::from(water.has_water_in_box(lo, hi))
                } else if water.amount(lo) > 0 {
                    water.absorb_heat(lo, energy, size)
                } else {
                    0
                }
            },
            |_, _| {},
        );
        assert!(r.matter.debris.molten_heat(id).is_none(), "droplet in water must solidify");
        assert_eq!(r.matter.debris.fragments.last().unwrap().material, 3);
        assert!(r.water.stats().vapor_units > 0, "quenched droplet must boil water");
        assert_eq!(r.water.stats().units, initial_water);

        // 2) Molten droplet landing on foliage (4) deposits heat into terrain below.
        let mut r2 = range();
        r2.thermal_tuning.conduction_milli = 0;
        let p2 = cell(&r2, Part::Armour);
        r2.thermals.deposit_direct(p2, 2000, &r2.thermal_tuning);
        r2.step_unit_heat();
        let ground = [32u32, 16, 32];
        for x in 30..=34 {
            for z in 30..=34 {
                r2.world.queue_transfer(voxel::Edit::put(x, ground[1], z, 4));
                r2.world.queue_transfer(voxel::Edit::put(x, ground[1] + 1, z, 0));
                r2.world.queue_transfer(voxel::Edit::put(x, ground[1] + 2, z, 0));
            }
        }
        r2.world.flush_transfers();
        let f2 = r2.matter.debris.fragments.last_mut().unwrap();
        f2.position = phys::V3::new(
            Fx::from_int(ground[0] as i32),
            Fx::from_int((ground[1] + 1) as i32),
            Fx::from_int(ground[2] as i32),
        );
        f2.velocity = phys::V3::new(Fx::ZERO, Fx::from_int(-1), Fx::ZERO);
        for tick in 0..8 {
            let heat = &mut r2.heat;
            let world = &r2.world;
            r2.matter.debris.step_molten_interacting(
                world,
                &mut r2.matter.economy,
                &r2.matter.tuning,
                &r2.heat_tuning,
                Fx::from_ratio(1, 2),
                tick,
                &[],
                |_, _, _| 0,
                |q, share| heat.add(world, q, share),
            );
        }
        assert!(
            r2.heat.cell(ground).heat > 0,
            "landed molten droplet must transfer contact heat into supporting foliage"
        );
    }

    #[test]
    fn full_voxel_settled_molten_droplet_merges_into_world_melt_with_exact_ledger() {
        let mut r = range();
        r.thermal_tuning.conduction_milli = 0;
        let p = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p, 2500, &r.thermal_tuning);
        r.step_unit_heat();
        let floor = [32u32, 16, 32];
        for x in 30..=34 {
            for z in 30..=34 {
                r.world.queue_transfer(voxel::Edit::put(x, floor[1], z, 6));
                r.world
                    .queue_transfer(voxel::Edit::put(x, floor[1] + 1, z, 0));
                r.world
                    .queue_transfer(voxel::Edit::put(x, floor[1] + 2, z, 0));
            }
        }
        r.world.flush_transfers();
        // Promote the ballistic molten droplet to a full-voxel (WORLD_MM) mass so
        // settling merges it seamlessly into the cellular world melt layer.
        let target = [floor[0], floor[1] + 1, floor[2]];
        let (frag_id, held, liquid_mat) = {
            let f = r.matter.debris.fragments.last_mut().unwrap();
            f.mm = WORLD_MM;
            f.count = 1;
            f.position = phys::V3::new(
                Fx::from_int(target[0] as i32).add(Fx::from_ratio(1, 2)),
                Fx::from_int(target[1] as i32).add(Fx::from_ratio(1, 2)),
                Fx::from_int(target[2] as i32).add(Fx::from_ratio(1, 2)),
            );
            f.velocity = phys::V3::ZERO;
            (f.id, f.held, f.material)
        };
        let full_vol = r.matter.economy.per_voxel(3);
        let cur_held = r.matter.economy.ledger.held(held);
        let top_up = full_vol - cur_held;
        assert_eq!(
            r.matter
                .economy
                .ledger
                .transfer(r.matter.economy.ground, held, top_up),
            top_up
        );
        assert!(r.matter.economy.balanced());
        // Plant a stale burning HeatCell at `target` (as if wood burned and was
        // dug right before this merge) to verify `heat.forget(p)` clears it so
        // non-flammable molten steel is never burned into the FIRE sink.
        r.world.queue_transfer(voxel::Edit::put(target[0], target[1], target[2], 4));
        r.world.flush_transfers();
        r.heat.add(&r.world, target, 1000);
        r.heat
            .step(&mut r.world, &r.matter.economy.mats, &r.heat_tuning, |_| false);
        assert!(r.heat.cell(target).burn > 0);
        r.world.queue_transfer(voxel::Edit::put(target[0], target[1], target[2], 0));
        r.world.flush_transfers();
        let ground_before = r.matter.economy.ledger.held(r.matter.economy.ground);
        let initial_before = r.matter.economy.ledger.sunk_and_initial().1;
        r.step();
        assert!(
            r.matter.debris.molten_heat(frag_id).is_none(),
            "merged full-voxel molten droplet must retire from ballistic debris"
        );
        assert_eq!(
            r.world.material(target[0], target[1], target[2]),
            liquid_mat,
            "merged droplet must become cellular terrain melt material"
        );
        assert_eq!(
            r.heat.cell(target).burn,
            0,
            "stale burning state must be cleared when merging molten metal"
        );
        assert!(
            r.heat.has_molten() && r.heat.cell(target).heat > 0,
            "merged droplet must transfer heat into world melt field"
        );
        assert_eq!(
            r.matter.economy.ledger.held(r.matter.economy.ground),
            ground_before
        );
        assert_eq!(
            r.matter.economy.ledger.sunk_and_initial().1,
            initial_before - full_vol
        );
        assert!(r.matter.economy.balanced());
        // Verify snapshot roundtrip AND multi-tick live-vs-restored hash parity
        // (catches any missing `world_changed` / `collapse_backlog` / observer notification).
        let mut restored = BlastRange::restore(r.config, &r.snapshot()).unwrap();
        assert_eq!(r.state_hash(), restored.state_hash());
        for tick in 0..5 {
            r.step();
            restored.step();
            assert_eq!(
                r.state_hash(),
                restored.state_hash(),
                "live vs restored diverged at post-merge tick {tick}"
            );
        }
    }

    #[test]
    fn submerged_unit_cells_quench_in_water_without_melting_and_emit_conserved_vapor() {
        let mut r = range();
        r.thermal_tuning.conduction_milli = 0;
        let p = cell(&r, Part::Armour);
        let wp = p.world(&r.units).expect("live armour cell").map(Fx::to_int_trunc);
        assert!(wp.iter().all(|&v| v > 0));
        let wpos = wp.map(|v| v as u32);
        r.world.queue_transfer(voxel::Edit::put(wpos[0], wpos[1], wpos[2], 0));
        r.world.flush_transfers();
        assert!(r.water.edit_volume(wpos, true));
        let initial_water = r.water.stats().initial_units;

        // Deposit lethal softening heat onto the submerged armour voxel.
        r.thermals.deposit_direct(p, 500, &r.thermal_tuning);
        r.step_unit_heat();

        assert_eq!(
            r.units[usize::from(p.unit)].detached,
            0,
            "submerged unit armour quenched by water must not melt off"
        );
        assert_eq!(r.thermals.heat(p), 0, "water must absorb submerged cell heat");
        assert!(
            r.water.stats().vapor_units > 0,
            "quenching submerged unit cell must boil water into steam"
        );
        assert!(
            !r.water.vapor_events.is_empty(),
            "quenching must emit presentation vapor_events for steam plumes"
        );
        assert_eq!(r.water.stats().units, initial_water, "total water ledger must stay conserved");
        assert!(r.matter.economy.balanced());
    }

    #[test]
    fn ballistic_molten_droplet_quenches_across_single_voxel_water_sheet_before_landing() {
        // Review #24: dry start (y=21), dry landing substrate (y=16), 1-voxel water
        // sheet at y=18 along the wet path (`x=30`), alongside an identical dry
        // control path (`x=36`) in the same world.
        let mut r = range();
        r.thermal_tuning.conduction_milli = 0;
        // Spawn two genuine engine-created molten droplets via `deposit_direct` + `step_unit_heat`
        // (same lifecycle as `molten_droplet_quenches_in_water_and_heats_landed_foliage`).
        let p_a = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p_a, 900, &r.thermal_tuning);
        r.step_unit_heat();
        let p_b = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p_b, 900, &r.thermal_tuning);
        r.step_unit_heat();
        assert_eq!(r.matter.debris.fragments.len(), 2);
        let wet_id = r.matter.debris.fragments[0].id;
        r.matter.debris.fragments[0].position =
            phys::V3::new(Fx::from_int(30), Fx::from_int(21), Fx::from_int(32));
        r.matter.debris.fragments[0].velocity =
            phys::V3::new(Fx::ZERO, Fx::from_int(-6), Fx::ZERO);
        r.matter.debris.fragments[1].position =
            phys::V3::new(Fx::from_int(36), Fx::from_int(21), Fx::from_int(32));
        r.matter.debris.fragments[1].velocity =
            phys::V3::new(Fx::ZERO, Fx::from_int(-6), Fx::ZERO);

        for x in 28..=38 {
            for z in 30..=34 {
                r.world.queue_transfer(voxel::Edit::put(x, 16, z, 4)); // dry foliage floor
                for y in 17..=23 {
                    r.world.queue_transfer(voxel::Edit::put(x, y, z, 0));
                }
            }
        }
        r.world.flush_transfers();
        assert!(r.water.edit_volume([30, 18, 32], true)); // 1-voxel thin water sheet at y=18
        let initial_water = r.water.stats().initial_units;

        // Snapshot before the ballistic crossing and verify restored execution matches live.
        let mut restored = BlastRange::restore(r.config, &r.snapshot()).unwrap();
        restored.thermal_tuning.conduction_milli = 0;
        assert_eq!(r.state_hash(), restored.state_hash());

        for tick in 0..4 {
            for sim in [&mut r, &mut restored] {
                let size = sim.size;
                let world = &sim.world;
                let water = &mut sim.water;
                let heat = &mut sim.heat;
                sim.matter.debris.step_molten_interacting(
                    world,
                    &mut sim.matter.economy,
                    &sim.matter.tuning,
                    &sim.heat_tuning,
                    Fx::from_ratio(1, 2),
                    tick,
                    &[],
                    |lo, hi, energy| {
                        if energy == 0 {
                            u32::from(water.has_water_in_box(lo, hi))
                        } else if water.amount(lo) > 0 {
                            water.absorb_heat(lo, energy, size)
                        } else {
                            0
                        }
                    },
                    |q, share| heat.add(world, q, share),
                );
            }
            assert_eq!(
                r.state_hash(),
                restored.state_hash(),
                "swept quench snapshot/restore diverged at tick {tick}"
            );
        }

        assert!(
            r.matter.debris.molten_heat(wet_id).is_none(),
            "droplet crossing 1-voxel water sheet must quench to solid steel"
        );
        assert!(
            r.water.stats().vapor_units > 0,
            "1-voxel water sheet must absorb droplet heat into conserved steam"
        );
        assert_eq!(
            r.heat.cell([30, 16, 32]).heat,
            0,
            "quenched droplet must not deposit contact heat into the dry floor below the water sheet"
        );
        assert!(
            r.heat.cell([36, 16, 32]).heat > 0,
            "control droplet on the adjacent dry path must still heat its landing substrate"
        );
        assert_eq!(r.water.stats().units, initial_water);
        assert!(r.matter.economy.balanced());
    }

    #[test]
    fn molten_world_drain_bounds_candidate_checks_advances_cursor_and_roundtrips_snapshot() {
        // Review #8: cloud of ineligible airborne molten droplets + one eligible
        // settled full-voxel droplet at the end of `molten.cells`.
        let mut r = range();
        r.heat_tuning.melt_moves_per_tick = 4; // drain_check_cap = 16
        let cap = crate::burst::molten::drain_check_cap(&r.heat_tuning);
        assert_eq!(cap, 16);

        let floor = [32u32, 16, 32];
        for x in 30..=34 {
            for z in 30..=34 {
                r.world.queue_transfer(voxel::Edit::put(x, floor[1], z, 6));
                r.world
                    .queue_transfer(voxel::Edit::put(x, floor[1] + 1, z, 0));
                r.world
                    .queue_transfer(voxel::Edit::put(x, floor[1] + 2, z, 0));
            }
        }
        r.world.flush_transfers();

        // Spawn 40 airborne molten droplets (`id = 1..=40`) + 1 settled full-voxel
        // droplet (`id = 41`) at the tail so a naive prefix scan without a bounded
        // cursor would either inspect all 41 on every tick or starve if capped at 0.
        // Spawn 41 genuine molten droplets via `deposit_direct` + `step_unit_heat`:
        // 40 airborne droplets (`0..40`) + 1 settled full-voxel droplet (`40`) at the tail!
        r.thermal_tuning.conduction_milli = 0;
        let arm_cells: Vec<Cell> = {
            let b = &r.units[0].body;
            let mut v = Vec::new();
            for z in 0..b.vol.nz {
                for y in 0..b.vol.ny {
                    for x in 0..b.vol.nx {
                        if b.vol.get(x as usize, y as usize, z as usize)
                            && b.part_at(x as usize, y as usize, z as usize) == Part::Armour
                        {
                            v.push(Cell {
                                unit: 0,
                                part: 0,
                                at: [x, y, z],
                            });
                            if v.len() == 41 {
                                break;
                            }
                        }
                    }
                    if v.len() == 41 {
                        break;
                    }
                }
                if v.len() == 41 {
                    break;
                }
            }
            v
        };
        assert_eq!(arm_cells.len(), 41);
        for &c in &arm_cells {
            r.thermals.deposit_direct(c, 4000, &r.thermal_tuning);
        }
        while r.matter.debris.fragments.len() < 41 {
            r.step_unit_heat();
        }
        assert_eq!(r.matter.debris.fragments.len(), 41);
        let full_vol = r.matter.economy.per_voxel(3);
        for (k, f) in r.matter.debris.fragments.iter_mut().enumerate() {
            let is_tail = k == 40;
            if is_tail {
                f.position = phys::V3::new(
                    Fx::from_int(floor[0] as i32).add(Fx::from_ratio(1, 2)),
                    Fx::from_int((floor[1] + 1) as i32).add(Fx::from_ratio(1, 2)),
                    Fx::from_int(floor[2] as i32).add(Fx::from_ratio(1, 2)),
                );
                f.velocity = phys::V3::ZERO;
                // Ensure the tail droplet holds at least `per_voxel(3)` so it drains into a world molten voxel.
                let held_now = r.matter.economy.ledger.held(f.held);
                if held_now < full_vol {
                    let diff = full_vol - held_now;
                    r.matter.economy.ledger.reveal(r.matter.economy.ground, diff);
                    assert_eq!(
                        r.matter
                            .economy
                            .ledger
                            .transfer(r.matter.economy.ground, f.held, diff),
                        diff
                    );
                    f.mass_g = full_vol
                        .saturating_mul(u64::from(r.matter.tuning.density_kg_m3_per_density));
                }
            } else {
                f.position = phys::V3::new(
                    Fx::from_int(20 + (k % 10) as i32),
                    Fx::from_int(34 + (k / 10) as i32),
                    Fx::from_int(20),
                );
                f.velocity = phys::V3::new(Fx::ZERO, Fx::from_ratio(1, 4), Fx::ZERO);
            }
            f.resting = false;
        }
        let tail_id = r.matter.debris.fragments.last().unwrap().id;
        assert!(r.matter.economy.balanced());

        let empty_busy = std::collections::BTreeSet::new();
        // Drain pass 1 inspects at most `cap == 16` droplets and saves a non-None `drain_cursor`.
        let m1 = r.matter.debris.drain_settled_world_melt(
            &mut r.world,
            &mut r.matter.economy,
            &r.matter.tuning,
            &r.heat_tuning,
            &empty_busy,
            |_| false,
        );
        assert!(m1.is_empty());
        assert_eq!(r.matter.debris.last_molten_drain_checks(), cap);
        assert!(r.matter.debris.molten.drain_cursor.is_some());

        // Snapshot & restore mid-sweep (after pass 1): restored must carry `drain_cursor`
        // (outer tag 87) and reach `tail_id` on the exact same pass (pass 3: 3*16 >= 41)!
        let bytes = r.snapshot();
        let mut restored = BlastRange::restore(r.config, &bytes).unwrap();
        restored.heat_tuning.melt_moves_per_tick = 4;
        assert_eq!(restored.snapshot(), bytes);
        assert_eq!(r.state_hash(), restored.state_hash());

        let m2_a = r.matter.debris.drain_settled_world_melt(
            &mut r.world,
            &mut r.matter.economy,
            &r.matter.tuning,
            &r.heat_tuning,
            &empty_busy,
            |_| false,
        );
        let m2_b = restored.matter.debris.drain_settled_world_melt(
            &mut restored.world,
            &mut restored.matter.economy,
            &restored.matter.tuning,
            &restored.heat_tuning,
            &empty_busy,
            |_| false,
        );
        assert!(m2_a.is_empty() && m2_b.is_empty());
        assert_eq!(r.matter.debris.last_molten_drain_checks(), cap);
        assert_eq!(r.state_hash(), restored.state_hash());

        let m3_a = r.matter.debris.drain_settled_world_melt(
            &mut r.world,
            &mut r.matter.economy,
            &r.matter.tuning,
            &r.heat_tuning,
            &empty_busy,
            |_| false,
        );
        let m3_b = restored.matter.debris.drain_settled_world_melt(
            &mut restored.world,
            &mut restored.matter.economy,
            &restored.matter.tuning,
            &restored.heat_tuning,
            &empty_busy,
            |_| false,
        );
        assert_eq!(m3_a.len(), 1, "round-robin cursor must reach tail droplet on pass 3");
        assert_eq!(m3_a, m3_b);
        assert!(r.matter.debris.last_molten_drain_checks() <= cap);
        assert!(r.matter.debris.molten_heat(tail_id).is_none());
        assert_eq!(r.matter.debris.fragments.len(), 40);
        assert!(r.matter.economy.wrecks.is_empty());
        assert!(r.matter.economy.balanced());
        assert_eq!(r.state_hash(), restored.state_hash());
    }

    #[test]
    fn settled_index_fast_pools_chunk_slots_and_carry_cache_match_cold_reference() {
        let mut r = range();
        r.matter.tuning.max_fragments = 8192;
        let solid_cell = cell(&r, Part::Armour).at;
        let body_mm = r.units[0].body.mm;
        let turret_y = r.units[0].body.turret_y;
        let make_chunk = |u: &RangeUnit| {
            let mut shape = crate::burst::chunk::Shape::default();
            shape.add(solid_cell, turret_y);
            let frame0 = u.root_frame(0);
            let frame1 = u.root_frame(usize::from(turret_y));
            Box::new(
                crate::burst::chunk::Chunk::new(
                    0,
                    0,
                    vec![solid_cell],
                    [frame0, frame1],
                    shape,
                )
                .with_turret_y(turret_y),
            )
        };
        // Populate > 4096 fragments (flying, resting, and chunked) so `pool_counts_fast`
        // exercises the non-small-snapshot synced O(tail) path.
        for i in 0..4300u64 {
            let held = r
                .matter
                .economy
                .ledger
                .create(crate::matter::Kind::Debris, 0, u64::MAX);
            let amt = r.matter.economy.per_voxel(2);
            r.matter
                .economy
                .ledger
                .reveal(r.matter.economy.ground, amt);
            assert_eq!(
                r.matter
                    .economy
                    .ledger
                    .transfer(r.matter.economy.ground, held, amt),
                amt
            );
            let is_chunk = i % 97 == 0;
            let chunk_opt = is_chunk.then(|| make_chunk(&r.units[0]));
            let u_pos = r.units[0].motion.pos;
            let near_unit = i % 19 == 0;
            let px = if near_unit {
                u_pos[0].add(Fx::from_int((i % 5) as i32 - 2))
            } else {
                Fx::from_int(80 + (i % 180) as i32)
            };
            let pz = if near_unit {
                u_pos[2].add(Fx::from_int(((i / 5) % 5) as i32 - 2))
            } else {
                Fx::from_int(80 + ((i / 180) % 180) as i32)
            };
            r.matter.debris.fragments.push(crate::burst::Fragment {
                id: r.matter.debris.next_id + 1 + i,
                position: phys::V3::new(px, u_pos[1].add(Fx::ONE), pz),
                velocity: phys::V3::ZERO,
                material: 2,
                paint: None,
                mm: if is_chunk { body_mm } else { WORLD_MM },
                basis: crate::burst::IDENTITY,
                mass_g: 1000,
                count: 1,
                shape: 1,
                side: 1,
                chunk: chunk_opt,
                held,
                resting: i % 7 != 0,
            });
        }
        r.matter.debris.next_id += 4300;
        r.matter.debris.sync_settled_index(r.matter.tuning.pile_cell);

        // Append unsynced tail (including a chunk and a flying piece) to exercise tail delta.
        for tail in 0..5u64 {
            let held = r
                .matter
                .economy
                .ledger
                .create(crate::matter::Kind::Debris, 0, u64::MAX);
            let amt = r.matter.economy.per_voxel(2);
            r.matter
                .economy
                .ledger
                .reveal(r.matter.economy.ground, amt);
            assert_eq!(
                r.matter
                    .economy
                    .ledger
                    .transfer(r.matter.economy.ground, held, amt),
                amt
            );
            let is_chunk = tail == 2;
            let chunk_opt = is_chunk.then(|| make_chunk(&r.units[0]));
            r.matter.debris.fragments.push(crate::burst::Fragment {
                id: r.matter.debris.next_id + 1 + tail,
                position: phys::V3::new(Fx::from_int(120), Fx::from_int(20), Fx::from_int(120)),
                velocity: phys::V3::ZERO,
                material: 2,
                paint: None,
                mm: if is_chunk { body_mm } else { WORLD_MM },
                basis: crate::burst::IDENTITY,
                mass_g: 1000,
                count: 1,
                shape: 1,
                side: 1,
                chunk: chunk_opt,
                resting: tail % 2 == 0,
                held,
            });
        }
        r.matter.debris.next_id += 5;

        let (fast_pools, scanned) = r.matter.debris.fragment_pools_counted(&r.matter.tuning);
        assert!(
            scanned <= 16,
            "expected O(tail) scan instead of full 4305-fragment scan, got {scanned}"
        );
        let mut cold_debris = crate::burst::Bursts::default();
        std::mem::swap(&mut cold_debris.fragments, &mut r.matter.debris.fragments);
        let (cold_pools, cold_scanned) = cold_debris.fragment_pools_counted(&r.matter.tuning);
        std::mem::swap(&mut cold_debris.fragments, &mut r.matter.debris.fragments);
        assert_eq!(cold_scanned, 4305);
        assert_eq!(fast_pools, cold_pools);

        let mut fast_chunks = Vec::new();
        r.matter
            .debris
            .for_each_chunk_fragment(|idx, f| fast_chunks.push((idx, f.id)));
        let expected_chunks: Vec<_> = r
            .matter
            .debris
            .fragments
            .iter()
            .enumerate()
            .filter(|(_, f)| f.chunk.is_some())
            .map(|(idx, f)| (idx, f.id))
            .collect();
        assert_eq!(fast_chunks, expected_chunks);

        // Exercise HullCarryCache hit + same-slot unit replacement with identical revision
        // but different missing voxels + newly spawned unit slot via step().
        r.step();
        let mut replacement = RangeUnit::new(r.units[0].at);
        replacement.pose = r.units[0].pose;
        replacement.revision = r.units[0].revision;
        let p = cell(&r, Part::Engine);
        replacement
            .body
            .remove(p.at[0] as usize, p.at[1] as usize, p.at[2] as usize);
        // Deliberately keep `replacement.revision == r.units[0].revision` to verify
        // `HullCarryKey` compares exact `root_cols` rather than revision alone.
        r.units[0] = replacement;
        r.units.push(RangeUnit::new([220, 16, 220]));
        r.step();
        assert!(r.matter.economy.balanced());
    }

    #[test]
    fn molten_armor_from_moving_tank_falls_at_real_gravity_without_midair_hanging_or_trailing() {
        let cfg = modding::explosion::ExplosionConfig::from_ron(include_str!(
            "../../../data/explosion.ron"
        ))
        .unwrap();
        let mut l = modding::range::RangeLayout::from_ron(include_str!(
            "../../../data/range-cover.ron"
        ))
        .unwrap();
        l.size = [1024, 128, 1024];
        l.battle = true;
        l.clear_min = [0, 0];
        l.clear_max = [1024, 1024];
        l.blocks.clear();
        if let Some(c) = l.course.as_mut() {
            c.min = [40, 40];
            c.max = [984, 984];
            c.ramps.clear();
            c.patrols.clear();
        }
        l.units = vec![modding::range::RangeUnitDef {
            allied: true,
            kind: modding::range::RangeUnitKind::ArtilleryT2,
            at: [200, 16, 512],
            weapon: None,
        }];
        let mut r = BlastRange::with_layout(cfg, l).unwrap();
        r.set_physics_workers(1);
        r.set_navigation_workers(1);
        r.start_free_control().unwrap();
        assert!(r.battle_order(0, crate::blast::battle::Order::Move, Some([850, 512])));
        for _ in 0..12 {
            r.step();
        }
        assert!(
            r.units[0].motion.drive.vel > Fx::from_int(60),
            "tank did not reach cruising speed: {:?}",
            r.units[0].motion.drive.vel
        );
        let b = &r.units[0].body;
        let mut armor_cells = Vec::new();
        // Collect >= 300 upper/flank armor cells (> 2 * melt_moves_per_tick = 256)
        // so the dense-melt regime is exercised on a fast-moving tracked hull.
        'collect: for y in (b.vol.ny / 3..b.vol.ny).rev() {
            for z in 0..b.vol.nz {
                for x in 0..b.vol.nx {
                    if b.vol.get(x as usize, y as usize, z as usize)
                        && b.part_at(x as usize, y as usize, z as usize) == Part::Armour
                    {
                        armor_cells.push(Cell {
                            unit: 0,
                            part: 0,
                            at: [x, y, z],
                        });
                        if armor_cells.len() == 320 {
                            break 'collect;
                        }
                    }
                }
            }
        }
        assert!(armor_cells.len() >= 260, "too few armor cells: {}", armor_cells.len());
        for p in armor_cells {
            r.thermals.deposit_direct(p, 2500, &r.thermal_tuning);
        }
        r.step();
        assert!(
            r.matter.debris.molten.cells.len() >= 200,
            "expected dense molten plume, got {}",
            r.matter.debris.molten.cells.len()
        );
        let tank_x_at_melt = r.units[0].motion.pos[0];
        let mut prev_y: BTreeMap<u64, Fx> = r
            .matter
            .debris
            .fragments
            .iter()
            .map(|f| (f.id, f.position.y))
            .collect();
        let mut replica: Option<BlastRange> = None;
        for step_idx in 0..36 {
            r.step();
            if let Some(copy) = replica.as_mut() {
                copy.step();
                assert_eq!(r.state_hash(), copy.state_hash(), "mid-fall restore diverged at {step_idx}");
            } else if step_idx == 3 {
                let mut copy = BlastRange::restore(cfg, &r.snapshot()).unwrap();
                copy.set_physics_workers(1);
                copy.set_navigation_workers(1);
                replica = Some(copy);
            }
            // No airborne piece in open air behind the moving hull may freeze in mid-air between ticks.
            let rear_clear_x = r.units[0].motion.pos[0].sub(Fx::from_int(52));
            for f in &r.matter.debris.fragments {
                if f.position.x < rear_clear_x {
                    if let Some(&old_y) = prev_y.get(&f.id) {
                        if old_y > Fx::from_int(20) && f.position.y > Fx::from_int(20) {
                            assert!(
                                f.position.y < old_y,
                                "piece {} hung in mid-air behind tank at {:?} on step {step_idx}",
                                f.id,
                                f.position
                            );
                        }
                    }
                }
            }
            prev_y = r
                .matter
                .debris
                .fragments
                .iter()
                .map(|f| (f.id, f.position.y))
                .collect();
            assert!(r.matter.economy.ledger.balanced());
        }
        assert!(
            r.units[0].motion.pos[0] > tank_x_at_melt.add(Fx::from_int(60)),
            "tank stopped moving during melt"
        );
        // Every piece that has cleared the moving tank's horizontal footprint must have
        // reached the ground rather than floating in a mid-air ribbon behind the tank.
        let tank_pos = r.units[0].motion.pos;
        for f in &r.matter.debris.fragments {
            let behind_tank = f.position.x < tank_pos[0].sub(Fx::from_int(60));
            if behind_tank {
                assert!(
                    f.position.y <= Fx::from_int(20),
                    "melted piece {} still floating behind moving tank at {:?} (tank at {:?})",
                    f.id,
                    f.position,
                    tank_pos
                );
            }
        }
    }

    #[test]
    fn molten_droplet_heats_registered_wide_material_id_above_64() {
        let mut r = range();
        r.control();
        r.thermal_tuning.conduction_milli = 0;
        let mut wide_fuel = *r.matter.economy.mats.get(4).unwrap();
        wide_fuel.id = 96;
        r.matter.economy.mats.insert(wide_fuel).unwrap();

        let p_armour = cell(&r, Part::Armour);
        r.thermals.deposit_direct(p_armour, 900, &r.thermal_tuning);
        r.step_unit_heat();
        assert_eq!(r.matter.debris.fragments.len(), 1);
        r.world.queue_transfer(voxel::Edit::put(32, 15, 32, 96));
        for y in 16..=20 {
            r.world.queue_transfer(voxel::Edit::put(32, y, 32, 0));
        }
        r.world.flush_transfers();
        {
            let f = &mut r.matter.debris.fragments[0];
            f.position = phys::V3::new(
                Fx::from_int(32).add(Fx::from_ratio(1, 2)),
                Fx::from_int(16).add(Fx::from_ratio(1, 8)),
                Fx::from_int(32).add(Fx::from_ratio(1, 2)),
            );
            f.velocity = phys::V3::ZERO;
            f.resting = false;
        }
        r.step();
        r.step();
        let target_cell = r.heat.cell([32, 15, 32]);
        assert!(
            target_cell.heat > 0 || target_cell.burn > 0,
            "molten droplet contact heat must reach registered wide material ID 96 >= 64: {target_cell:?}"
        );
    }
}
