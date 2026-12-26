//! Authoritative `BlastRange` integration for `RailNetwork`, moving mounted
//! buildings, one-way mobile shields, horizontal tunnel boring, loaders/depots,
//! and railway commands.
//!
//! Strict invariants:
//! - Zero floats, zero `HashMap`/`HashSet`, deterministic linear iteration order.
//! - Rail-free worlds keep `self.rails == None` and incur zero per-tick cost.

use super::{
    battle,
    economy::produce::Spawned,
    motion,
    rail::{
        bore_horizontal_gallery, car_bogie_offsets, derail_impulse, mounted_world_yaw,
        step_longitudinal_speed, CarRole, DepotOrder, LoaderMode, RailNetwork, SectionState,
        TrainCar, TrainState, WaitMode,
    },
    water, BlastRange, RangeShield, RangeUnit,
};
use crate::{
    damage::Frame,
    matter::{Kind as MatterKind, Sink},
    TICKS_PER_SECOND,
};
use fx::Fx;
use modding::{
    rail::RailTuning,
    range::{RangeUnitDef, RangeUnitKind, MAX_RANGE_UNITS},
};
use std::collections::BTreeSet;
use voxel::store::CS;

/// Immediate orders and the pre-navigation update must use the same floor.
/// The physical gun is outside the unit vector and has no consist slot.
fn update_passage(
    rails: &RailNetwork,
    id: Option<usize>,
    unit: &mut RangeUnit,
    dest: Option<[i32; 2]>,
) {
    if id.is_some_and(|id| rails.is_rail_bound(id))
        || !unit.status.alive
        || unit.kind.emplacement()
    {
        unit.motion.set_underpass_ref(None);
        return;
    }
    let at = unit.motion.pos.map(Fx::to_int_trunc);
    let goal = dest.or(unit.motion.destination);
    let below = rails.foundations.has_passage(&rails.sections, at, goal);
    unit.motion.set_underpass_ref(below.then(|| {
        let height = (u32::from(unit.body.vol.ny) * u32::from(unit.body.mm) / 100).max(16);
        (BlastRange::quantize_underpass_y(at[1]), height)
    }));
}

impl BlastRange {
    /// Before placing the first section use the same validated table as ensure_rails.
    pub fn rail_tuning(&self) -> &RailTuning {
        if let Some(r) = &self.rails {
            &r.tuning
        } else if let Some(p) = &self.published_rail {
            &p.tuning
        } else {
            RailTuning::stock_ref()
        }
    }

    /// Return the usable width and the nearest parked consist per car width,
    /// without quantizing speed or arc length for the renderer.
    pub fn rail_depot_options(&self, id: usize) -> Option<(u8, [Option<u16>; modding::rail::MAX_RAIL_LANES as usize])> {
        if let Some(r) = &self.rails {
            let d = r.depots.iter().find(|d| d.unit_id == id)?;
            return Some((d.lanes, r.coupling_targets(d)));
        }
        let d = self.published_rail.as_ref()?.depots.iter().find(|d| d.unit_id == id)?;
        Some((d.lanes, d.parked))
    }

    /// Lazily initialize `RailNetwork` with stock `data/rail.ron` tuning.
    pub fn ensure_rails(&mut self) -> &mut RailNetwork {
        self.rails
            .get_or_insert_with(|| RailNetwork::new(RailTuning::stock()))
    }

    #[inline]
    pub fn is_rail_bound(&self, id: usize) -> bool {
        self.consist_of(id).is_some()
    }

    #[inline]
    pub fn is_mounted_on_rail(&self, id: usize) -> bool {
        if let Some(r) = &self.rails {
            return r.is_mounted(id);
        }
        self.published_rail.as_ref().is_some_and(|pr| {
            pr.trains.iter().any(|t| {
                t.state != TrainState::DerailSettled
                    && t.mounted_units.iter().any(|&(m, _)| m == id)
            })
        })
    }

    /// True if heavy artillery mounted on a `RailDeck` has come to a stop and
    /// completed its stop-and-brace lock (`artillery_brace_ticks`).
    #[inline]
    pub(crate) fn rail_artillery_braced(&self, id: usize) -> bool {
        let Some(r) = &self.rails else {
            return true;
        };
        let Some(&(tid, _, _, _)) = r.mounted_to_car.get(&id) else {
            return true;
        };
        r.trains
            .get(usize::from(tid))
            .and_then(|t| t.as_ref())
            .is_some_and(|t| t.vel == Fx::ZERO && t.brace_ticks >= r.tuning.artillery_brace_ticks)
    }

    /// True if `id` is a genuinely immobile structure (emplacement NOT mounted
    /// onto a moving `RailDeck`).
    #[inline]
    pub fn is_immobile(&self, id: usize) -> bool {
        self.units
            .get(id)
            .is_some_and(|u| u.kind.emplacement() && !self.is_mounted_on_rail(id))
    }

    #[inline]
    pub fn consist_of(&self, id: usize) -> Option<u16> {
        if let Some(r) = &self.rails {
            return r.consist_of(id);
        }
        self.published_rail.as_ref().and_then(|pr| {
            pr.trains
                .iter()
                .find(|t| {
                    t.state != TrainState::DerailSettled
                        && (t.car_units.contains(&id)
                            || t.mounted_units.iter().any(|&(m, _)| m == id))
                })
                .map(|t| t.id)
        })
    }

    /// Effective mass (tonnes) for contact shove & crush: a rail car brings
    /// the momentum of its entire coupled consist (`total_mass_tons`).
    #[inline]
    pub(crate) fn effective_contact_mass(&self, id: usize) -> i32 {
        if let Some(tid) = self.consist_of(id) {
            if let Some(r) = &self.rails {
                let m = r.consist_mass_tons(tid);
                if m > 0 {
                    return m.min(i32::MAX as u32) as i32;
                }
            }
        }
        if id == self.units.len() {
            self.gun.motion.chassis.mass.max(1)
        } else {
            self.units[id].motion.chassis.mass.max(1)
        }
    }

    /// Live fill fraction `(held, cap)` of a `RailWagon`/`RailBorer` hopper car for UI/render.
    /// Falls back to `published_rail.wagon_cargo` on client replicas (`self.rails == None`).
    pub fn rail_wagon_cargo(&self, unit_id: usize) -> Option<(u64, u64)> {
        if let Some(r) = &self.rails {
            let &(tid, ci) = r.unit_to_train.get(&unit_id)?;
            let train = r.trains.get(usize::from(tid))?.as_ref()?;
            let cid = train.cars.get(ci)?.cargo?;
            let c = self.matter.economy.ledger.get(cid);
            return Some((c.held, c.cap));
        }
        self.published_rail.as_ref().and_then(|pr| {
            pr.wagon_cargo
                .iter()
                .find(|&&(uid, _, _)| uid == unit_id)
                .map(|&(_, held, cap)| (held, cap))
        })
    }

    /// Return the deck height and occupied anchor points for a placement
    /// order. A loose or fully derailed vehicle cannot receive buildings.
    pub fn rail_deck_layout(&self, id: usize) -> Option<(i32, Vec<[i32; 2]>)> {
        if self.units.get(id)?.kind != RangeUnitKind::RailDeck {
            return None;
        }
        if let Some(r) = &self.rails {
            let &(tid, ci) = r.unit_to_train.get(&id)?;
            let train = r.trains.get(usize::from(tid))?.as_ref()?;
            if !train.can_transfer(&r.tuning) {
                return None;
            }
            let slots = train.cars.get(ci)?.mounted.iter()
                .map(|m| [m.local_offset[0].to_int_trunc(), m.local_offset[2].to_int_trunc()])
                .collect();
            return Some((r.tuning.deck_height_cells, slots));
        }
        let view = self.published_rail.as_ref()?;
        let train = view.trains.iter().find(|t| {
            t.can_transfer && t.car_units.contains(&id)
        })?;
        let slots = train.mounted_slots.iter()
            .filter_map(|&(deck, at)| (deck == id).then_some(at))
            .collect();
        Some((view.tuning.deck_height_cells, slots))
    }

    /// Some(0) is an empty consist. None is a producer on the ground.
    pub(crate) fn rail_factory_cargo(&self, id: usize) -> Option<u64> {
        if let Some(r) = &self.rails {
            let &(tid, _, _, _) = r.mounted_to_car.get(&id)?;
            let train = r.trains.get(usize::from(tid))?.as_ref()?;
            return Some(train.cars.iter()
                .filter_map(|car| car.cargo)
                .map(|cid| self.matter.economy.ledger.held(cid))
                .fold(0, u64::saturating_add));
        }
        let view = self.published_rail.as_ref()?;
        let train = view.trains.iter().find(|t| {
            t.state != TrainState::DerailSettled && t.mounted_units.iter().any(|&(uid, _)| uid == id)
        })?;
        Some(view.wagon_cargo.iter()
            .filter(|(uid, _, _)| train.car_units.contains(uid))
            .map(|&(_, held, _)| held)
            .fold(0, u64::saturating_add))
    }

    /// Auto-register a finished `RailDepot` or `RailLoader` onto the nearest allied track.
    pub(crate) fn try_register_rail_structure(&mut self, unit_id: usize) -> bool {
        let Some(u) = self.units.get(unit_id) else {
            return false;
        };
        if !u.status.alive {
            return false;
        }
        let kind = u.kind;
        let pos = u.at;
        let allied = self.allied(unit_id);
        match kind {
            RangeUnitKind::RailDepot => {
                let Some(r) = self.rails.as_mut() else {
                    return false;
                };
                if r.depots.iter().any(|d| d.unit_id == unit_id) {
                    return true;
                }
                // Match the underlying track edge's actual lane width (`1..=8`) so depots built
                // on wide 3..=8-lane mainlines can assemble matching wide `RailDeck` cars and
                // multi-loco consists in live gameplay!
                let body_lanes = ((usize::from(u.body.vol.nz) * usize::from(u.body.mm) / 100)
                    .saturating_sub(16)
                    / 40)
                    .clamp(1, 8) as u8;
                let edge_lanes = r
                    .nearest_track_point(pos, Some(allied), r.tuning.loader_reach_cells)
                    .and_then(|(eid, _)| r.edges.get(usize::from(eid)).and_then(|e| e.as_ref()))
                    .map_or(body_lanes, |e| e.lanes);
                let lanes = body_lanes.max(edge_lanes).clamp(1, edge_lanes);
                r.register_depot(unit_id, pos, lanes, allied).is_some()
            }
            RangeUnitKind::RailLoader => {
                let Some(mut r) = self.rails.take() else {
                    return false;
                };
                let ok = if r.loaders.iter().any(|l| l.unit_id == unit_id) {
                    true
                } else {
                    // Auto-select `UnloadFromTrain` when built right beside a friendly Base or
                    // GrebenStorage (`<= 260` cells), otherwise `LoadToTrain` for quarry bays.
                    let near_storage = self.units.iter().enumerate().any(|(oid, ou)| {
                        oid != unit_id
                            && ou.status.alive
                            && self.allied(oid) == allied
                            && !self.unit_under_construction(oid)
                            && matches!(
                                ou.kind,
                                RangeUnitKind::Base | RangeUnitKind::GrebenStorage
                            )
                            && {
                                let dx = i64::from(ou.at[0] - pos[0]);
                                let dz = i64::from(ou.at[2] - pos[2]);
                                dx * dx + dz * dz <= 260i64 * 260i64
                            }
                    });
                    let mode = if near_storage {
                        LoaderMode::UnloadFromTrain
                    } else {
                        LoaderMode::LoadToTrain
                    };
                    r.register_loader(
                        unit_id,
                        pos,
                        allied,
                        mode,
                        &mut self.matter.economy.ledger,
                    )
                    .is_some()
                };
                self.rails = Some(r);
                ok
            }
            _ => false,
        }
    }

    /// Construct any authored `layout.rails` lines on scene initialization and
    /// auto-register any pre-placed `RailDepot`/`RailLoader` buildings onto them.
    pub(crate) fn init_layout_rails(&mut self) {
        let lines = match self.layout.as_ref() {
            Some(l) if !l.rails.is_empty() => l.rails.clone(),
            _ => return,
        };
        let mut net = RailNetwork::new(RailTuning::stock());
        for line in &lines {
            let _ = net.add_track_line(
                &mut self.world,
                &mut self.dynamic_spans,
                &line.waypoints,
                line.lanes,
                line.allied,
                line.prebuilt,
            );
        }
        self.world.flush();
        self.rails = Some(net);
        for uid in 0..self.units.len() {
            if matches!(
                self.units[uid].kind,
                RangeUnitKind::RailDepot | RangeUnitKind::RailLoader
            ) {
                let _ = self.try_register_rail_structure(uid);
            }
        }
    }

    /// Phase 2b: incrementally re-check rail sections overlapping dirty terrain
    /// columns from `refresh_rubble`'s `&changed`, water changes, or detached bodies.
    pub(crate) fn invalidate_rail_from_changes(&mut self, changed: &nav::vehicle::Changed) {
        if self.rails.is_none() {
            return;
        }
        let has_water_change = !self.water.wet_changed.is_empty();
        let has_fresh_bodies = !self.bodies.spawned.is_empty();
        if changed.is_empty() && !has_water_change && !has_fresh_bodies {
            return;
        }
        let cs = CS as u32;
        let mut dirty_chunks: BTreeSet<[u32; 3]> = BTreeSet::new();
        if let Some(r) = &self.rails {
            if !changed.is_empty() {
                for sec_opt in &r.sections {
                    let Some(sec) = sec_opt else { continue };
                    if changed.touches(
                        [sec.bbox_min[0], sec.bbox_min[2]],
                        [sec.bbox_max[0], sec.bbox_max[2]],
                    ) {
                        let cmin = [
                            sec.bbox_min[0].max(0) as u32 / cs,
                            sec.bbox_min[1].max(0) as u32 / cs,
                            sec.bbox_min[2].max(0) as u32 / cs,
                        ];
                        dirty_chunks.insert(cmin);
                    }
                }
            }
            for &p in &self.water.wet_changed {
                dirty_chunks.insert([p[0] / cs, p[1] / cs, p[2] / cs]);
            }
            for &bid in &self.bodies.spawned {
                if let Some(b) = self.bodies.list.iter().find(|b| b.id == bid) {
                    let cx = b.ox.max(0) as u32 / cs;
                    let cy = b.oy.max(0) as u32 / cs;
                    let cz = b.oz.max(0) as u32 / cs;
                    dirty_chunks.insert([cx, cy, cz]);
                }
            }
        }
        if dirty_chunks.is_empty() {
            return;
        }
        let mut rails = self.rails.take().unwrap();
        let size = self.size;
        let water_ref = &self.water;
        rails.invalidate_chunks(&self.world, &dirty_chunks, |x, y0, z| {
            if !water_ref.has_free_water()
                || x < 0
                || z < 0
                || y0 < 0
                || x >= size[0] as i32
                || z >= size[2] as i32
            {
                return 0;
            }
            let mut d = 0i32;
            let max_y = (y0 + 24).min(size[1] as i32);
            for y in y0..max_y {
                if water_ref.amount([x as u32, y as u32, z as u32]) > 0 {
                    d += 1;
                } else if d > 0 {
                    break;
                }
            }
            d
        });
        self.rails = Some(rails);
    }

    /// Phase 4b: update per-lane reservations & crossing gates before road motion.
    pub(crate) fn step_rail_signals(&mut self) {
        if let Some(r) = &mut self.rails {
            r.step_signals();
        }
    }

    /// True when a closed `LevelCrossing` barrier holds ground unit `id` at
    /// its stop bar (`track_edge < ahead <= clearance`) so it never creeps onto
    /// the rails while a train is approaching.
    pub(crate) fn crossing_holds_unit(&self, id: usize) -> bool {
        let Some(r) = &self.rails else {
            return false;
        };
        if r.crossings.is_empty() || r.is_rail_bound(id) {
            return false;
        }
        let Some(u) = self.units.get(id) else {
            return false;
        };
        if !u.status.alive || u.kind.emplacement() {
            return false;
        }
        let sh = u.motion.shape(&u.body);
        let radius = Fx::from_int(sh.half[0].max(sh.half[1]));
        let brake = Fx::from_int(60);
        let head = u.motion.drive.head;
        let fwd_h = [fx::angle::cos(head), fx::angle::sin(head)];
        if r.crossing_speed_limit(u.motion.pos, fwd_h, radius, brake, Fx::from_int(1)) == Fx::ZERO {
            return true;
        }
        if let Some(dest) = u.motion.destination {
            let dx = Fx::from_int(dest[0]).sub(u.motion.pos[0]);
            let dz = Fx::from_int(dest[1]).sub(u.motion.pos[2]);
            let len_sq = dx.mul(dx).add(dz.mul(dz));
            if len_sq > Fx::from_int(4) {
                let len = len_sq.sqrt_fast().max(Fx::ONE);
                let fwd_d = [dx.div(len), dz.div(len)];
                if r.crossing_speed_limit(u.motion.pos, fwd_d, radius, brake, Fx::from_int(1)) == Fx::ZERO {
                    return true;
                }
            }
        }
        false
    }

    /// Quantize unit floor Y into 8-cell buckets for `underpass_ref` so 1-cell slope climbs
    /// and walker gait bobbing never thrash navigation column/pose caches every tick.
    #[inline]
    fn quantize_underpass_y(uy: i32) -> u32 {
        (uy.max(0) as u32) & !7
    }

    /// Synchronize sparse 2-layer `underpass_ref` for a single ground unit (also called
    /// before manual `Command::Order` routing so orders issued between ticks immediately
    /// plan paths under elevated rail bridges and through tunnels).
    pub(crate) fn sync_underpass_ref_for(&mut self, unit_id: usize, dest: Option<[i32; 2]>) {
        let Some(r) = &self.rails else { return };
        let Some(u) = self.units.get_mut(unit_id) else { return };
        update_passage(r, Some(unit_id), u, dest);
    }

    /// Synchronize sparse 2-layer `underpass_ref` across all ground units (plus `self.gun`
    /// when `physical_gun()` is active). Called at tick start BEFORE early terrain-change and
    /// coarse/fine planning passes, AND immediately after `restore_inner` so save/restore stays
    /// bit-exact on rail bridge/tunnel worlds.
    pub(crate) fn sync_all_underpass_refs(&mut self) {
        let Some(r) = &self.rails else { return };
        for (id, unit) in self.units.iter_mut().enumerate() {
            update_passage(r, Some(id), unit, None);
        }
        if self.physical_gun() {
            update_passage(r, None, &mut self.gun, None);
        }
    }

    /// Apply smooth crossing yield braking to all road vehicles approaching a
    /// closed `LevelCrossing` (never injects static obstacles into A*).
    pub(crate) fn apply_crossing_yields(&mut self) {
        let Some(r) = &self.rails else { return };
        if r.crossings.is_empty() {
            return;
        }
        let brake = Fx::from_int(60);
        for (id, u) in self.units.iter_mut().enumerate() {
            if r.is_rail_bound(id)
                || !u.status.alive
                || u.kind.emplacement()
                || u.motion.drive.vel <= Fx::ZERO
            {
                continue;
            }
            let head = u.motion.drive.head;
            let fwd = [fx::angle::cos(head), fx::angle::sin(head)];
            let sh = u.motion.shape(&u.body);
            let radius = Fx::from_int(sh.half[0].max(sh.half[1]));
            let limit = r.crossing_speed_limit(u.motion.pos, fwd, radius, brake, u.motion.drive.vel);
            if limit < u.motion.drive.vel {
                u.motion.drive.vel = limit;
            }
        }
    }

    /// Attach a moving one-way faction `RangeShield` dome to `owner_unit` (e.g.,
    /// a shield generator or fortified car on a train consist). Reuses dead unit-owned
    /// slots so long matches never exceed the 256-shield envelope cap.
    pub fn spawn_unit_owned_shield(&mut self, owner_unit: usize, radius: i32) -> Option<usize> {
        let u = self.units.get(owner_unit)?;
        if !u.status.alive || radius < 16 {
            return None;
        }
        let allied = self.allied(owner_unit);
        let at = u.motion.pos.map(Fx::to_int_trunc);
        let new_shield = RangeShield {
            at,
            radius,
            charge: self.shield_tuning.capacity,
            down: 0,
            hits: 0,
            allied: Some(allied),
            owner_unit: Some(owner_unit),
        };
        if let Some(dead_idx) = self.shields.iter().position(|s| {
            s.owner_unit.is_some_and(|oid| {
                !self.units.get(oid).is_some_and(|ou| ou.status.alive)
            })
        }) {
            self.shields[dead_idx] = new_shield;
            return Some(dead_idx);
        }
        let owned_count = self.shields.iter().filter(|s| s.owner_unit.is_some()).count();
        if owned_count >= 256 {
            return None;
        }
        let idx = self.shields.len();
        self.shields.push(new_shield);
        Some(idx)
    }

    /// Compute physical mass in tonnes for any unit body, properly scaling with
    /// `body.mm` (`volume_mm3()`) so `200 mm` wide decks weigh more than `100 mm` ones!
    #[inline]
    fn rail_body_mass_tons(body: &voxel::UnitBody, min_t: u32, max_t: u32) -> u32 {
        // 1e9 mm^3 = 1 m^3; nominal armoured steel/frame effective density ~1 t/m^3.
        let tons = (body.volume_mm3() / 1_000_000_000) as u32;
        tons.clamp(min_t, max_t)
    }

    /// Append a custom-body rail car unit into `BlastRange` while keeping every
    /// ledger container, actor slot, and snapshot invariant balanced.
    /// When `paid_from_store` is `Some(store_id)`, transfers `cost` from `store_id`
    /// into the new body container (strict matter conservation, zero conjured matter!).
    fn spawn_rail_unit_internal(
        &mut self,
        kind: RangeUnitKind,
        allied: bool,
        at: [i32; 3],
        lanes_w: u8,
        len_slots: u8,
        paid_from_store: Option<crate::matter::ContainerId>,
    ) -> Result<usize, &'static str> {
        if self.occupied_unit_slots() >= MAX_RANGE_UNITS {
            return Err("unit roster full");
        }
        let custom_body = match kind {
            RangeUnitKind::RailDeck if lanes_w != 1 || len_slots != 2 => {
                Some(voxel::unit::rail_deck(lanes_w, len_slots))
            }
            RangeUnitKind::RailDepot if lanes_w != 2 => Some(voxel::unit::rail_depot(lanes_w)),
            _ => None,
        };
        let probe = match &custom_body {
            Some(body) => RangeUnit::with_body(kind, at, body.clone()),
            None => RangeUnit::of_kind(kind, at),
        };
        let cost = self.matter.template_matter(&probe);
        if let Some(store_id) = paid_from_store {
            if self.matter.economy.ledger.held(store_id) < cost {
                return Err("insufficient matter in side store");
            }
        }
        let body_cid = if let Some(store_id) = paid_from_store {
            let cid = self.matter.economy.ledger.create(MatterKind::Body, 0, cost);
            let moved = self.matter.economy.ledger.transfer(store_id, cid, cost);
            debug_assert_eq!(moved, cost);
            cid
        } else {
            self.matter
                .economy
                .ledger
                .create(MatterKind::Body, cost, cost)
        };
        let def = RangeUnitDef {
            kind,
            allied,
            at,
            weapon: None,
        };
        let id = self.append_unit(Spawned {
            def,
            body: body_cid,
            tank: None,
        });
        if let Some(p) = self.mining.as_mut().and_then(|m| m.production.as_mut()) {
            p.produced = p.produced.saturating_add(1);
        }
        if let Some(body) = custom_body {
            let battle = self.layout.as_ref().is_some_and(|l| l.battle);
            let mut u = RangeUnit::with_body(kind, at, body);
            if battle && !allied {
                u.motion.drive.head = fx::angle::FULL / 2;
                u.update_pose(u.motion.drive.head);
            }
            if self.layout.as_ref().is_some_and(|l| l.linked_parts) {
                u.link_stock();
            }
            if let Some(c) = self.layout.as_ref().and_then(|l| l.course.as_ref()) {
                u.apply_course(c);
            }
            if let Some(ref ml) = self.walking_ml_override {
                u.motion.set_walking_ml_override(Some(ml.clone()));
            }
            self.motion_defaults[id] = super::motion_tuning::values(&u.motion);
            self.matter.replace_body_tables(id, &u);
            self.units[id] = u;
        }
        Ok(id)
    }

    /// Spawn a complete modular train consist onto `edge_id` at `s`.
    /// Pre-validates ALL track, lane, capacity, and roster constraints BEFORE
    /// spawning any units or allocating any ledger containers (zero orphan leaks!).
    pub fn spawn_rail_train_at(
        &mut self,
        allied: bool,
        lanes: u8,
        edge_id: u16,
        s: Fx,
        dir: i8,
        specs: &[(RangeUnitKind, u8, u8)],
    ) -> Result<u16, &'static str> {
        self.spawn_rail_train_funded(allied, lanes, edge_id, s, dir, specs, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_rail_train_funded(
        &mut self,
        allied: bool,
        lanes: u8,
        edge_id: u16,
        s: Fx,
        dir: i8,
        specs: &[(RangeUnitKind, u8, u8)],
        paid_from_store: Option<crate::matter::ContainerId>,
    ) -> Result<u16, &'static str> {
        if specs.is_empty() {
            return Err("empty train consist");
        }
        if self.occupied_unit_slots() + specs.len() > MAX_RANGE_UNITS {
            return Err("unit roster full");
        }
        // Pre-validate every rail constraint BEFORE mutating `self.units` or `ledger`!
        let (sample_pos, wagon_cap, slot_len) = {
            let r = self.rails.as_ref().ok_or("rail network not initialized")?;
            if specs.len() > usize::from(r.tuning.max_cars_per_train) {
                return Err("too many cars");
            }
            let edge = r
                .edges
                .get(usize::from(edge_id))
                .and_then(|e| e.as_ref())
                .ok_or("unknown rail edge")?;
            if lanes == 0 || lanes > edge.lanes {
                return Err("train wider than track");
            }
            if edge.first_free_lane_offset(u16::MAX, lanes).is_none() {
                return Err("track lanes occupied");
            }
            let free_train_slot = r.trains.iter().any(Option::is_none)
                || r.trains.len() < r.tuning.max_trains;
            if !free_train_slot {
                return Err("train capacity reached");
            }
            for &(kind, _, _) in specs {
                if CarRole::from_kind(kind).is_none() {
                    return Err("not a rolling-stock kind");
                }
            }
            let pos = r
                .sample_edge_center(edge_id, s)
                .ok_or("unknown rail edge")?
                .pos
                .map(Fx::to_int_trunc);
            (pos, r.tuning.wagon_tank_iu, r.tuning.deck_slot_len_cells)
        };
        // Pre-check total store cost if store-funded!
        if let Some(store_id) = paid_from_store {
            let mut total_cost = 0u64;
            for &(kind, param_a, param_b) in specs {
                let role = CarRole::from_kind(kind).unwrap();
                let (lanes_w, len_slots) = match role {
                    CarRole::FlatDeck => (param_a.clamp(1, lanes), param_b.clamp(1, 4)),
                    _ => (1, 2),
                };
                total_cost = total_cost.saturating_add(self.matter.rail_car_matter(kind, lanes_w, len_slots));
            }
            if self.matter.economy.ledger.held(store_id) < total_cost {
                return Err("insufficient matter in side store");
            }
        }

        let mut cars = Vec::with_capacity(specs.len());
        for &(kind, param_a, param_b) in specs {
            let role = CarRole::from_kind(kind).unwrap();
            let (lanes_w, len_slots, side_locos) = match role {
                CarRole::FlatDeck => (param_a.clamp(1, lanes), param_b.clamp(1, 4), 1),
                CarRole::Locomotive => (1, 2, param_a.clamp(1, lanes)),
                _ => (1, 2, 1),
            };
            let uid = self.spawn_rail_unit_internal(
                kind,
                allied,
                sample_pos,
                lanes_w,
                len_slots,
                paid_from_store,
            )?;
            let length_cells = match role {
                CarRole::Locomotive => 136,
                CarRole::OreWagon => 120,
                CarRole::TunnelBorer => 132,
                CarRole::FlatDeck => i32::from(len_slots) * slot_len,
            };
            let cargo = if matches!(role, CarRole::OreWagon | CarRole::TunnelBorer) {
                Some(
                    self.matter
                        .economy
                        .ledger
                        .create(MatterKind::Hauler, 0, wagon_cap),
                )
            } else {
                None
            };
            cars.push(TrainCar {
                unit_id: uid,
                role,
                length_cells,
                side_locos,
                lanes_w,
                len_slots,
                offset_s: Fx::ZERO,
                cargo,
                mounted: Vec::new(),
            });
        }

        let tid = self
            .ensure_rails()
            .spawn_train(allied, lanes, edge_id, s, dir, cars)?;
        // Immediately align all spawned car poses & compute consist mass!
        self.recompute_train_mass_tons(tid);
        self.sync_train_poses_only(tid);
        Ok(tid)
    }

    /// Recompute `train.total_mass_tons` from live cars, cargo, and mounted buildings
    /// using physical `body.volume_mm3()` so `200 mm` wide decks scale accurately.
    fn recompute_train_mass_tons(&mut self, tid: u16) {
        let Some(r) = self.rails.as_mut() else { return };
        let Some(Some(t)) = r.trains.get_mut(usize::from(tid)) else {
            return;
        };
        let mut mass_tons = 0u32;
        for car in &t.cars {
            if let Some(u) = self.units.get(car.unit_id) {
                if u.status.alive {
                    mass_tons = mass_tons.saturating_add(Self::rail_body_mass_tons(&u.body, 40, 260));
                }
            }
            if let Some(cid) = car.cargo {
                let cargo_tons = (self.matter.economy.ledger.held(cid) / 4_000_000) as u32;
                mass_tons = mass_tons.saturating_add(cargo_tons);
            }
            for m in &car.mounted {
                if let Some(mu) = self.units.get(m.unit_id) {
                    if mu.status.alive {
                        mass_tons = mass_tons.saturating_add(Self::rail_body_mass_tons(&mu.body, 15, 160));
                    }
                }
            }
        }
        t.total_mass_tons = mass_tons.max(20);
    }

    /// Mount an existing building `building_unit` onto a stopped `RailDeck` unit `deck_unit`.
    /// Validates alliance, proximity to the host deck, stopped host train, building footprint
    /// compatibility with deck width, and bounded vertical offset.
    pub fn mount_unit_on_rail_deck(
        &mut self,
        deck_unit: usize,
        building_unit: usize,
        offset: [i32; 3],
        yaw: i32,
    ) -> Result<(), &'static str> {
        let b = self.units.get(building_unit).ok_or("unknown building")?;
        if !b.status.alive || !b.kind.mountable_on_deck() {
            return Err("unit kind cannot mount onto a RailDeck");
        }
        let building_kind = b.kind;
        let b_pos = b.motion.pos;
        let b_half_x = (i32::from(b.body.vol.nx) * i32::from(b.body.mm) / 200).max(10);
        let b_half_z = (i32::from(b.body.vol.nz) * i32::from(b.body.mm) / 200).max(10);
        let d = self.units.get(deck_unit).ok_or("unknown deck")?;
        if !d.status.alive || d.kind != RangeUnitKind::RailDeck {
            return Err("host must be a living RailDeck");
        }
        if self.unit_under_construction(building_unit) || self.unit_under_construction(deck_unit) {
            return Err("cannot mount while under construction");
        }
        if self.allied(deck_unit) != self.allied(building_unit) {
            return Err("cannot mount enemy building on allied deck");
        }
        let rails = self.rails.as_ref().ok_or("no track under this deck")?;
        let limits = &rails.tuning;
        let reach = i64::from(limits.mount_reach_cells);
        let d_pos = d.motion.pos;
        let dx = i64::from(b_pos[0].to_int_trunc()) - i64::from(d_pos[0].to_int_trunc());
        let dz = i64::from(b_pos[2].to_int_trunc()) - i64::from(d_pos[2].to_int_trunc());
        if dx.abs() > reach || dz.abs() > reach || dx * dx + dz * dz > reach * reach {
            return Err("building too far from RailDeck");
        }
        let tid = rails.consist_of(deck_unit).ok_or("uncoupled deck")?;
        let train = rails.trains.get(usize::from(tid)).and_then(Option::as_ref)
            .ok_or("train missing")?;
        if !train.can_transfer(limits) {
            return Err("train must stop before mounting buildings");
        }
        // Validate offset & building footprint fit on the host RailDeck (wider buildings require wide decks!).
        let deck_half_x = (i32::from(d.body.vol.nx) * i32::from(d.body.mm) / 200).max(20);
        let deck_half_z = (i32::from(d.body.vol.nz) * i32::from(d.body.mm) / 200).max(16);
        let b_min_half = b_half_x.min(b_half_z);
        if b_min_half > deck_half_z + 18 || b_half_x.max(b_half_z) > deck_half_x + 20 {
            return Err("building too wide for this RailDeck — build a wider multi-lane platform");
        }
        if offset[0].unsigned_abs() > deck_half_x as u32
            || offset[2].unsigned_abs() > deck_half_z as u32
        {
            return Err("mount offset outside RailDeck footprint");
        }
        let deck_h = limits.deck_height_cells;
        let shield_radius = match building_kind {
            RangeUnitKind::KupelT4 => Some(limits.kupel_radius_cells),
            RangeUnitKind::PryahaT4 => Some(limits.pryaha_radius_cells),
            _ => None,
        };
        let y_off = if offset[1] == 0 { deck_h } else { offset[1] };
        if y_off < 0 || y_off > deck_h + 8 {
            return Err("mount vertical offset out of deck bounds");
        }
        let local_offset = [
            Fx::from_int(offset[0]),
            Fx::from_int(y_off),
            Fx::from_int(offset[2]),
        ];
        self.ensure_rails()
            .mount_building(deck_unit, building_unit, local_offset, yaw)?;
        if let Some(tid) = self.consist_of(deck_unit) {
            self.recompute_train_mass_tons(tid);
            self.sync_train_poses_only(tid);
        }
        // Mounting a shield-generator module (`KupelT4`/`PryahaT4`) onto a `RailDeck`
        // automatically activates its moving one-way faction `RangeShield` dome!
        if let Some(rad) = shield_radius {
            if !self.shields.iter().any(|s| s.owner_unit == Some(building_unit)) {
                let _ = self.spawn_unit_owned_shield(building_unit, rad);
            }
        }
        Ok(())
    }

    /// Synchronize a single train's car & mounted building 3D poses immediately
    /// without advancing `s` (used right after spawn or mount).
    fn sync_train_poses_only(&mut self, tid: u16) {
        let Some(r) = self.rails.as_ref() else { return };
        let Some(Some(t)) = r.trains.get(usize::from(tid)) else {
            return;
        };
        let bogie_inset = r.tuning.bogie_inset_cells;
        let mut updates: Vec<(usize, Frame, [Fx; 3], i32)> = Vec::new();
        let mut mount_updates: Vec<(usize, [Fx; 3], i32, [Fx; 3], phys::V3)> = Vec::new();
        for car in &t.cars {
            let (s_f, s_r) = car_bogie_offsets(car.offset_s, car.length_cells, bogie_inset);
            let Some((front, _, _, _)) = r.sample_car_point(t, s_f) else {
                continue;
            };
            let Some((rear, _, _, _)) = r.sample_car_point(t, s_r) else {
                continue;
            };
            let Some(u) = self.units.get(car.unit_id) else {
                continue;
            };
            let (frame, center, head) = RailNetwork::frame_from_bogies(&u.body, &front, &rear);
            updates.push((car.unit_id, frame, center, head));
            for m in &car.mounted {
                let wx = frame.base.x
                    .add(frame.x.x.mul(m.local_offset[0]))
                    .add(frame.y.x.mul(m.local_offset[1]))
                    .add(frame.z.x.mul(m.local_offset[2]));
                let wy = frame.base.y
                    .add(frame.x.y.mul(m.local_offset[0]))
                    .add(frame.y.y.mul(m.local_offset[1]))
                    .add(frame.z.y.mul(m.local_offset[2]));
                let wz = frame.base.z
                    .add(frame.x.z.mul(m.local_offset[0]))
                    .add(frame.y.z.mul(m.local_offset[1]))
                    .add(frame.z.z.mul(m.local_offset[2]));
                mount_updates.push((
                    m.unit_id,
                    [wx, wy, wz],
                    mounted_world_yaw(head, m.yaw_offset),
                    center,
                    frame.y,
                ));
            }
        }
        for (uid, frame, center, head) in updates {
            let u = &mut self.units[uid];
            let clamped_up = phys::V3::new(
                frame.y.x.clamp(Fx::ONE.neg(), Fx::ONE),
                frame.y.y.clamp(Fx::ONE.neg(), Fx::ONE),
                frame.y.z.clamp(Fx::ONE.neg(), Fx::ONE),
            );
            let ride_clear = crate::ride::ride_of(&u.motion.chassis).clearance;
            u.motion.pos = center;
            u.motion.drive.head = head;
            u.motion.hull.up = clamped_up;
            u.motion.hull.y = center[1].add(ride_clear);
            u.motion.hull.vy = Fx::ZERO;
            u.at = center.map(Fx::to_int_trunc);
            u.pose = Frame::new(&u.body, phys::V3::new(center[0], center[1], center[2]), head, clamped_up);
        }
        for (muid, pos, myaw, _c, up) in mount_updates {
            let turret_yaw = self
                .battle
                .actors
                .get(muid)
                .map_or(myaw, |a| a.turret.angle);
            if let Some(mu) = self.units.get_mut(muid) {
                let clamped_up = phys::V3::new(
                    up.x.clamp(Fx::ONE.neg(), Fx::ONE),
                    up.y.clamp(Fx::ONE.neg(), Fx::ONE),
                    up.z.clamp(Fx::ONE.neg(), Fx::ONE),
                );
                let ride_clear = crate::ride::ride_of(&mu.motion.chassis).clearance;
                mu.motion.pos = pos;
                mu.motion.drive.head = myaw;
                mu.motion.hull.up = clamped_up;
                mu.motion.hull.y = pos[1].add(ride_clear);
                mu.motion.hull.vy = Fx::ZERO;
                mu.update_pose(turret_yaw);
            }
        }
    }

    /// Phase 5b: Serial deterministic rail tick (kinematics, 2-bogie poses,
    /// mounted buildings, mobile shields, ramming, horizontal boring, loaders,
    /// depots, and conserved track construction).
    pub(crate) fn step_rails(
        &mut self,
        positions: &mut [motion::Obstacle],
        contacts: &mut Vec<(usize, usize, phys::V3)>,
    ) {
        // Keep moving unit-owned shields synced even if no trains exist yet.
        for sh in &mut self.shields {
            if let Some(uid) = sh.owner_unit {
                if let Some(u) = self.units.get(uid) {
                    if u.status.alive {
                        sh.at = u.motion.pos.map(Fx::to_int_trunc);
                    } else {
                        sh.charge = 0;
                        sh.down = self.shield_tuning.overload_ticks;
                    }
                }
            }
        }

        let Some(mut rails) = self.rails.take() else {
            return;
        };

        let dt = Fx::from_ratio(1, TICKS_PER_SECOND as i32);
        let bogie_inset = rails.tuning.bogie_inset_cells;
        let ram_min_speed = Fx::from_int(rails.tuning.ram_min_speed_cells_s);
        let scatter_speed = rails.tuning.derail_scatter_speed_cells_s;
        let brace_req = rails.tuning.artillery_brace_ticks;
        let mut need_cache_rebuild = false;

        // 1. Step every live train consist in deterministic ascending ID order.
        for tid in 0..rails.trains.len() {
            let Some(mut train) = rails.trains[tid].take() else {
                continue;
            };
            if train.state == TrainState::DerailSettled {
                // Even settled derailed ore wagons must breach cargo if their hull is destroyed!
                for car in &train.cars {
                    if let Some(cid) = car.cargo {
                        if !self.units.get(car.unit_id).is_some_and(|u| u.status.alive) {
                            let held = self.matter.economy.ledger.held(cid);
                            if held > 0 {
                                self.matter.economy.ledger.sink(cid, held, Sink::ContainerBreach);
                            }
                        }
                    }
                }
                rails.trains[tid] = Some(train);
                continue;
            }

            // Recompute live locomotives, total mass, onboard power, and heavy artillery brace.
            let mut live_locos = 0u32;
            let mut mass_tons = 0u32;
            let mut has_onboard_power = false;
            let mut has_heavy_artillery = false;
            let mut has_live_borer = false;

            for car in &mut train.cars {
                if let Some(u) = self.units.get(car.unit_id) {
                    if u.status.alive {
                        let hull_tons = Self::rail_body_mass_tons(&u.body, 40, 260);
                        mass_tons = mass_tons.saturating_add(hull_tons);
                        if car.role == CarRole::Locomotive && u.status.engine {
                            live_locos = live_locos.saturating_add(u32::from(car.side_locos.max(1)));
                        }
                        if car.role == CarRole::TunnelBorer && u.status.engine {
                            has_live_borer = true;
                        }
                    } else if let Some(cid) = car.cargo {
                        // Dead ore wagon breaches its cargo (conserved into ContainerBreach sink!).
                        let held = self.matter.economy.ledger.held(cid);
                        if held > 0 {
                            self.matter.economy.ledger.sink(cid, held, Sink::ContainerBreach);
                        }
                    }
                }
                if let Some(cid) = car.cargo {
                    let cargo_tons = (self.matter.economy.ledger.held(cid) / 4_000_000) as u32;
                    mass_tons = mass_tons.saturating_add(cargo_tons);
                }
                // Collapse mounted buildings & drop their shields if their host deck died!
                let deck_alive = self
                    .units
                    .get(car.unit_id)
                    .is_some_and(|u| u.status.alive);
                if !deck_alive && !car.mounted.is_empty() {
                    for m in car.mounted.drain(..) {
                        if let Some(mu) = self.units.get_mut(m.unit_id) {
                            mu.status.alive = false;
                            mu.status.engine = false;
                        }
                        for sh in &mut self.shields {
                            if sh.owner_unit == Some(m.unit_id) {
                                sh.charge = 0;
                                sh.down = self.shield_tuning.overload_ticks;
                            }
                        }
                    }
                    need_cache_rebuild = true;
                }
                for m in &car.mounted {
                    if let Some(mu) = self.units.get(m.unit_id) {
                        if mu.status.alive {
                            mass_tons = mass_tons.saturating_add(Self::rail_body_mass_tons(&mu.body, 15, 160));
                            if matches!(
                                mu.kind,
                                RangeUnitKind::PowerPlantT1
                                    | RangeUnitKind::PowerPlantT2
                                    | RangeUnitKind::PowerPlantT3
                            ) {
                                has_onboard_power = true;
                            }
                            if matches!(
                                mu.kind,
                                RangeUnitKind::ArtilleryTurretT2 | RangeUnitKind::ArtilleryTurretT3
                            ) {
                                has_heavy_artillery = true;
                            }
                        }
                    }
                }
            }
            train.total_mass_tons = mass_tons.max(20);

            // Check grid power (aggregated per side across `economic_power` unit slots) or
            // onboard `PowerPlant` for traction!
            let grid_powered = has_onboard_power
                || self.economic_power.as_ref().is_none_or(|ep| {
                    let mut total_gen = 0u64;
                    let mut total_draw = 0u64;
                    for (uid, slot) in ep.1.iter().enumerate() {
                        if let Some((g, d)) = slot {
                            if uid < self.units.len()
                                && self.units[uid].status.alive
                                && self.allied(uid) == train.allied
                            {
                                total_gen = total_gen.saturating_add(u64::from(*g));
                                total_draw = total_draw.saturating_add(u64::from(*d));
                            }
                        }
                    }
                    total_draw == 0 || total_gen >= total_draw
                });
            let powered_locos = if grid_powered { live_locos } else { 0 };

            // Determine worst-case section integrity across ALL cars (not just nose!) and grade.
            let mut cur_state = rails
                .section_state_at(train.edge, train.s)
                .unwrap_or(SectionState::Operational);
            for car in &train.cars {
                if let Some((_, ce, _, _)) = rails.sample_car_point(&train, car.offset_s) {
                    if !rails.edge_passable(ce) {
                        // Only check specific section under car; if section under car is Broken, escalate!
                        let back_s = if train.dir >= 0 {
                            train.s.sub(car.offset_s).max(Fx::ZERO)
                        } else {
                            train.s.add(car.offset_s)
                        };
                        if ce == train.edge {
                            if let Some(st) = rails.section_state_at(ce, back_s) {
                                if st == SectionState::Broken {
                                    cur_state = SectionState::Broken;
                                    break;
                                } else if st == SectionState::Damaged && cur_state != SectionState::Broken {
                                    cur_state = SectionState::Damaged;
                                }
                            }
                        } else if rails.section_state_at(ce, Fx::ZERO) == Some(SectionState::Broken) {
                            cur_state = SectionState::Broken;
                            break;
                        }
                    }
                }
            }
            let mut grade_sin = Fx::ZERO;
            if let Some(cs) = rails.sample_edge_center(train.edge, train.s) {
                grade_sin = if train.dir >= 0 {
                    cs.tangent[1]
                } else {
                    cs.tangent[1].neg()
                };
            }

            // Check derailment on broken track!
            if cur_state == SectionState::Broken {
                if train.vel.abs() > Fx::from_int(rails.tuning.derail_threshold_cells_s) {
                    // High-speed derailment: release rail constraints, clear mounts, & impart dir-signed scatter!
                    if let Some(Some(edge)) = rails.edges.get_mut(usize::from(train.edge)) {
                        edge.release_train(train.id);
                    }
                    let lut_sample = rails.sample_edge_center(train.edge, train.s);
                    let dir_sign = Fx::from_int(if train.dir >= 0 { 1 } else { -1 });
                    for (ci, car) in train.cars.iter_mut().enumerate() {
                        for m in car.mounted.drain(..) {
                            if let Some(mu) = self.units.get_mut(m.unit_id) {
                                mu.status.alive = false;
                                mu.status.engine = false;
                            }
                            for sh in &mut self.shields {
                                if sh.owner_unit == Some(m.unit_id) {
                                    sh.charge = 0;
                                    sh.down = self.shield_tuning.overload_ticks;
                                }
                            }
                        }
                        if let Some(u) = self.units.get_mut(car.unit_id) {
                            if let Some(cs) = lut_sample {
                                let tang = [
                                    cs.tangent[0].mul(dir_sign),
                                    cs.tangent[1].mul(dir_sign),
                                    cs.tangent[2].mul(dir_sign),
                                ];
                                let right = [
                                    cs.right[0].mul(dir_sign),
                                    cs.right[1].mul(dir_sign),
                                    cs.right[2].mul(dir_sign),
                                ];
                                let imp = derail_impulse(
                                    tang,
                                    right,
                                    train.vel,
                                    scatter_speed,
                                    train.id,
                                    ci,
                                );
                                u.motion.receive_contact(phys::V3::new(imp[0], imp[1], imp[2]));
                            }
                        }
                    }
                    train.vel = Fx::ZERO;
                    train.state = TrainState::DerailSettled;
                    need_cache_rebuild = true;
                    rails.trains[tid] = Some(train);
                    continue;
                } else {
                    // Crawling near a crater: emergency stop cleanly before dropping in!
                    train.vel = Fx::ZERO;
                    train.state = TrainState::Idle;
                }
            }

            // Handle timed/cargo schedule dwell transitions (`FixedTicks`, `UntilFull`, `UntilEmpty`).
            if matches!(train.state, TrainState::Idle | TrainState::Loading | TrainState::Unloading | TrainState::Bracing)
                && train.schedule.len() > 1
            {
                let mut advance_stop = false;
                if let Some(cur_stop) = train.schedule.get(train.stop_cursor).copied() {
                    match cur_stop.wait_mode {
                        WaitMode::FixedTicks => {
                            if train.dwell_ticks > 1 {
                                train.dwell_ticks -= 1;
                            } else if train.dwell_ticks == 1 {
                                train.dwell_ticks = 0;
                                advance_stop = true;
                            }
                        }
                        WaitMode::UntilFull if train.state == TrainState::Loading => {
                            let all_full = train.cars.iter().filter_map(|c| c.cargo).all(|cid| {
                                self.matter.economy.ledger.room(cid) == 0
                            });
                            if all_full {
                                advance_stop = true;
                            }
                        }
                        WaitMode::UntilEmpty if train.state == TrainState::Unloading => {
                            let all_empty = train.cars.iter().filter_map(|c| c.cargo).all(|cid| {
                                self.matter.economy.ledger.held(cid) == 0
                            });
                            if all_empty {
                                advance_stop = true;
                            }
                        }
                        _ => {}
                    }
                }
                if advance_stop {
                    let next_cursor = (train.stop_cursor + 1) % train.schedule.len();
                    let next_stop = train.schedule[next_cursor];
                    if let Some(new_route) = rails
                        .plan_route(
                            train.id,
                            train.edge,
                            train.dir,
                            next_stop.edge,
                            train.lanes,
                            train.allied,
                        )
                        .or_else(|| {
                            rails.plan_route(
                                train.id,
                                train.edge,
                                -train.dir,
                                next_stop.edge,
                                train.lanes,
                                train.allied,
                            )
                        })
                    {
                        train.stop_cursor = next_cursor;
                        train.route = new_route;
                        train.route_cursor = 0;
                        train.target_vel = Fx::from_int(rails.tuning.speed_cap(train.lanes));
                        train.state = TrainState::Moving;
                    }
                }
            }

            // Compute desired speed based on state, section damage, and stop distance.
            let mut want_vel = match train.state {
                TrainState::Moving => train.target_vel,
                TrainState::Boring if has_live_borer => Fx::from_int(14),
                _ => Fx::ZERO,
            };
            if cur_state == SectionState::Damaged {
                want_vel = want_vel.min(Fx::from_int(rails.tuning.speed_cap(train.lanes) / 2));
            }
            // Stop approach braking if on the final scheduled stop edge.
            if train.state == TrainState::Moving {
                if let Some(stop) = train.schedule.get(train.stop_cursor).copied() {
                    if stop.edge == train.edge {
                        let dist = if train.dir >= 0 {
                            stop.s.sub(train.s)
                        } else {
                            train.s.sub(stop.s)
                        };
                        if dist <= Fx::from_int(6) && dist >= Fx::from_int(-6) {
                            if stop.wait_mode == WaitMode::Pass {
                                if train.schedule.len() > 1 {
                                    train.stop_cursor = (train.stop_cursor + 1) % train.schedule.len();
                                }
                            } else {
                                want_vel = Fx::ZERO;
                                train.vel = Fx::ZERO;
                                train.s = stop.s;
                                train.state = match stop.wait_mode {
                                    WaitMode::HoldPosition => TrainState::Idle,
                                    WaitMode::UntilFull => TrainState::Loading,
                                    WaitMode::UntilEmpty => TrainState::Unloading,
                                    WaitMode::FixedTicks => {
                                        train.dwell_ticks = stop.wait_ticks.max(1);
                                        TrainState::Idle
                                    }
                                    WaitMode::Pass => TrainState::Moving,
                                };
                            }
                        } else if dist > Fx::ZERO {
                            // Overflow-safe integer sqrt for `v = sqrt(2 * a * dist)` (no sqrt_fast panic!).
                            let a_i = u128::from(rails.tuning.brake_decel_cells_s2.max(1) as u32);
                            let d_i = u128::from(dist.to_int_trunc().max(0) as u32);
                            let v_sq = a_i.saturating_mul(d_i).saturating_mul(2);
                            let v_i = isqrt_u128(v_sq).min(u128::from(i32::MAX as u32)) as i32;
                            want_vel = want_vel.min(Fx::from_int(v_i));
                        }
                    }
                }
            }

            let emergency = matches!(train.state, TrainState::WaitingSignal);
            let flooded = cur_state == SectionState::Flooded;
            train.vel = step_longitudinal_speed(
                train.vel,
                want_vel,
                powered_locos,
                train.total_mass_tons,
                grade_sin,
                flooded,
                emergency,
                &rails.tuning,
            );

            // Stop-and-brace lock for heavy mounted artillery (`ArtilleryTurretT2/T3`).
            if has_heavy_artillery && train.vel == Fx::ZERO {
                train.brace_ticks = train.brace_ticks.saturating_add(1).min(brace_req);
                if train.brace_ticks >= brace_req && train.state == TrainState::Idle {
                    train.state = TrainState::Bracing;
                }
            } else {
                train.brace_ticks = 0;
                if train.state == TrainState::Bracing {
                    train.state = TrainState::Idle;
                }
            }

            // Advance longitudinal coordinate `s` across edge transitions (with SPAD protection
            // and manual `switch_target` junction steering when unrouted!).
            let ds = train.vel.mul(dt);
            if ds > Fx::ZERO {
                let (edge_len, exit_node_id) = rails
                    .edges
                    .get(usize::from(train.edge))
                    .and_then(|e| e.as_ref())
                    .map_or((Fx::ZERO, None), |e| {
                        (e.total_len, Some(if train.dir >= 0 { e.b } else { e.a }))
                    });
                let next_s = if train.dir >= 0 {
                    train.s.add(ds)
                } else {
                    train.s.sub(ds)
                };
                if next_s >= Fx::ZERO && next_s <= edge_len {
                    train.s = next_s;
                } else {
                    let overflow = if train.dir >= 0 {
                        next_s.sub(edge_len)
                    } else {
                        next_s.neg()
                    };
                    // Determine next step: explicit route step OR junction's active `switch_target`!
                    let candidate_step = train
                        .route
                        .get(train.route_cursor + 1)
                        .copied()
                        .or_else(|| {
                            let nid = exit_node_id?;
                            let node = rails.nodes.get(usize::from(nid))?.as_ref()?;
                            if node.edges.len() < 2 {
                                return None;
                            }
                            let idx = usize::from(node.switch_target) % node.edges.len();
                            let mut chosen = node.edges[idx];
                            if chosen == train.edge {
                                // Pick first other edge matching lane compatibility & alliance.
                                chosen = *node.edges.iter().find(|&&eid| {
                                    eid != train.edge
                                        && rails
                                            .edges
                                            .get(usize::from(eid))
                                            .and_then(|e| e.as_ref())
                                            .is_some_and(|e| {
                                                e.allied == train.allied && e.lanes >= train.lanes
                                            })
                                })?;
                            }
                            let edge = rails.edges.get(usize::from(chosen))?.as_ref()?;
                            if edge.allied != train.allied || edge.lanes < train.lanes {
                                return None;
                            }
                            let dir = if edge.a == nid { 1i8 } else { -1i8 };
                            let loff = edge.first_free_lane_offset(train.id, train.lanes)?;
                            Some(super::rail::RouteStep {
                                edge: chosen,
                                dir,
                                lane_offset: loff,
                            })
                        });
                    if let Some(next_step) = candidate_step {
                        // SPAD guard: NEVER enter an unreserved or non-passable next edge!
                        let can_enter = rails.edge_passable(next_step.edge)
                            && rails
                                .edges
                                .get_mut(usize::from(next_step.edge))
                                .and_then(|e| e.as_mut())
                                .is_some_and(|e| {
                                    e.reserve_lanes(train.id, next_step.lane_offset, train.lanes)
                                });
                        if can_enter {
                            let next_len = rails
                                .edges
                                .get(usize::from(next_step.edge))
                                .and_then(|e| e.as_ref())
                                .map_or(Fx::ZERO, |e| e.total_len);
                            train.trail.push((train.edge, train.dir, train.lane_offset));
                            if train.trail.len() > 8 {
                                train.trail.remove(0);
                            }
                            if train.route.get(train.route_cursor + 1).is_some() {
                                train.route_cursor += 1;
                            }
                            train.edge = next_step.edge;
                            train.dir = next_step.dir;
                            train.lane_offset = next_step.lane_offset;
                            train.s = if train.dir >= 0 {
                                overflow.min(next_len)
                            } else {
                                next_len.sub(overflow).max(Fx::ZERO)
                            };
                        } else {
                            // Hold cleanly at red signal right before the junction!
                            train.s = next_s.clamp(Fx::ZERO, edge_len);
                            train.vel = Fx::ZERO;
                            train.state = TrainState::WaitingSignal;
                        }
                    } else {
                        // End of track: stop cleanly at bumper (keep Boring active at tunnel face!).
                        train.s = next_s.clamp(Fx::ZERO, edge_len);
                        train.vel = Fx::ZERO;
                        if train.state != TrainState::Boring {
                            train.state = TrainState::Idle;
                        }
                    }
                }
            }

            // 2. Sample 2-bogie 3D poses for all cars & transform all mounted buildings.
            let mut ram_damping_hits = 0u32;
            for car in &train.cars {
                let (s_f, s_r) = car_bogie_offsets(car.offset_s, car.length_cells, bogie_inset);
                let Some((front, _, _, _)) = rails.sample_car_point(&train, s_f) else {
                    continue;
                };
                let Some((rear, _, _, _)) = rails.sample_car_point(&train, s_r) else {
                    continue;
                };
                let Some(u) = self.units.get_mut(car.unit_id) else {
                    continue;
                };
                let (frame, center, head) = RailNetwork::frame_from_bogies(&u.body, &front, &rear);
                let vel_vec = phys::V3::new(
                    frame.x.x.mul(train.vel),
                    frame.x.y.mul(train.vel),
                    frame.x.z.mul(train.vel),
                );
                let clamped_up = phys::V3::new(
                    frame.y.x.clamp(Fx::ONE.neg(), Fx::ONE),
                    frame.y.y.clamp(Fx::ONE.neg(), Fx::ONE),
                    frame.y.z.clamp(Fx::ONE.neg(), Fx::ONE),
                );
                let ride_clear = crate::ride::ride_of(&u.motion.chassis).clearance;
                u.motion.pos = center;
                u.motion.drive.head = head;
                u.motion.drive.vel = train.vel;
                u.motion.set_contact_velocity(vel_vec);
                u.motion.hull.up = clamped_up;
                u.motion.hull.y = center[1].add(ride_clear);
                u.motion.hull.vy = Fx::ZERO;
                u.at = center.map(Fx::to_int_trunc);
                u.pose = Frame::new(
                    &u.body,
                    phys::V3::new(center[0], center[1], center[2]),
                    head,
                    clamped_up,
                );
                if let Some(obs) = positions.get_mut(car.unit_id) {
                    *obs = motion::Obstacle::of_unit(u);
                }

                // Update mounted buildings locked to this deck (including `seg_frames` via `update_pose`)!
                for m in &car.mounted {
                    let wx = frame.base.x
                        .add(frame.x.x.mul(m.local_offset[0]))
                        .add(frame.y.x.mul(m.local_offset[1]))
                        .add(frame.z.x.mul(m.local_offset[2]));
                    let wy = frame.base.y
                        .add(frame.x.y.mul(m.local_offset[0]))
                        .add(frame.y.y.mul(m.local_offset[1]))
                        .add(frame.z.y.mul(m.local_offset[2]));
                    let wz = frame.base.z
                        .add(frame.x.z.mul(m.local_offset[0]))
                        .add(frame.y.z.mul(m.local_offset[1]))
                        .add(frame.z.z.mul(m.local_offset[2]));
                    let myaw = mounted_world_yaw(head, m.yaw_offset);
                    let turret_yaw = self
                        .battle
                        .actors
                        .get(m.unit_id)
                        .map_or(myaw, |a| a.turret.angle);
                    if let Some(mu) = self.units.get_mut(m.unit_id) {
                        let m_clear = crate::ride::ride_of(&mu.motion.chassis).clearance;
                        mu.motion.pos = [wx, wy, wz];
                        mu.motion.drive.head = myaw;
                        mu.motion.hull.up = clamped_up;
                        mu.motion.hull.y = wy.add(m_clear);
                        mu.motion.hull.vy = Fx::ZERO;
                        mu.update_pose(turret_yaw);
                        if let Some(obs) = positions.get_mut(m.unit_id) {
                            *obs = motion::Obstacle::of_unit(mu);
                        }
                    }
                }

                // 3. Oriented-frame (OBB) ram collision detection across all live cars:
                // skips drive-through `RailLoader`/`RailDepot` halls and prevents diagonal
                // parallel-lane phantom hits!
                if train.vel >= ram_min_speed && self.units[car.unit_id].status.alive {
                    let car_half_x = Fx::from_int(car.length_cells / 2);
                    let car_half_z = Fx::from_int(
                        (i32::from(self.units[car.unit_id].body.vol.nz)
                            * i32::from(self.units[car.unit_id].body.mm)
                            / 200)
                        .max(14),
                    );
                    let car_y0 = center[1];
                    let car_y1 = center[1].add(Fx::from_int(40));
                    for other_id in 0..self.units.len() {
                        if other_id == car.unit_id
                            || rails.consist_of(other_id) == Some(train.id)
                            || !self.units[other_id].status.alive
                        {
                            continue;
                        }
                        let okind = self.units[other_id].kind;
                        if matches!(okind, RangeUnitKind::RailLoader | RangeUnitKind::RailDepot) {
                            continue;
                        }
                        let op = self.units[other_id].motion.pos;
                        if op[1].add(Fx::from_int(36)) < car_y0 || op[1] > car_y1 {
                            continue;
                        }
                        let dx = op[0].sub(center[0]);
                        let dz = op[2].sub(center[2]);
                        // Exact 2D OBB projection of `other` onto this car's `(frame.x, frame.z)`
                        // axes so parallel trains on adjacent 40-cell lanes never collide sideways!
                        let ou = &self.units[other_id];
                        let other_hx = Fx::from_int(
                            (i32::from(ou.body.vol.nx) * i32::from(ou.body.mm) / 200).max(8),
                        );
                        let other_hz = Fx::from_int(
                            (i32::from(ou.body.vol.nz) * i32::from(ou.body.mm) / 200).max(8),
                        );
                        let reach = car_half_x.add(car_half_z).add(other_hx).add(other_hz);
                        if dx.abs() > reach || dz.abs() > reach {
                            continue;
                        }
                        let ox = ou.pose.x;
                        let oz = ou.pose.z;
                        let proj_x = other_hx
                            .mul(ox.x.mul(frame.x.x).add(ox.z.mul(frame.x.z)).abs())
                            .add(other_hz.mul(oz.x.mul(frame.x.x).add(oz.z.mul(frame.x.z)).abs()));
                        let proj_z = other_hx
                            .mul(ox.x.mul(frame.z.x).add(ox.z.mul(frame.z.z)).abs())
                            .add(other_hz.mul(oz.x.mul(frame.z.x).add(oz.z.mul(frame.z.z)).abs()));
                        let local_x = dx.mul(frame.x.x).add(dz.mul(frame.x.z)).abs();
                        let local_z = dx.mul(frame.z.x).add(dz.mul(frame.z.z)).abs();
                        if local_x <= car_half_x.add(proj_x)
                            && local_z <= car_half_z.add(proj_z)
                        {
                            contacts.push((car.unit_id, other_id, vel_vec));
                            ram_damping_hits += 1;
                        }
                    }
                }
            }
            if ram_damping_hits > 0 {
                // Conserve momentum: heavy ram damps train velocity proportionally.
                train.vel = train.vel.mul(Fx::from_ratio(8, 10));
            }

            // 4. Horizontal tunnel boring (`RailBorer` «Крот») into trailing `RailWagon` hoppers!
            if train.state == TrainState::Boring && has_live_borer {
                if let Some(borer_car) = train.cars.iter().find(|c| c.role == CarRole::TunnelBorer)
                {
                    if let Some(bu) = self.units.get(borer_car.unit_id) {
                        if bu.status.alive {
                            let fwd = [bu.pose.x.x, bu.pose.x.y, bu.pose.x.z];
                            let right = [bu.pose.z.x, bu.pose.z.y, bu.pose.z.z];
                            let tip_off = Fx::from_int((borer_car.length_cells / 2 - 4).max(0));
                            let nose = [
                                bu.motion.pos[0].add(fwd[0].mul(tip_off)).to_int_trunc(),
                                bu.motion.pos[1].add(fwd[1].mul(tip_off)).to_int_trunc(),
                                bu.motion.pos[2].add(fwd[2].mul(tip_off)).to_int_trunc(),
                            ];
                            let unit_boxes: Vec<([i32; 3], [i32; 3])> = self
                                .units
                                .iter()
                                .enumerate()
                                .filter(|&(uid, u)| {
                                    u.status.alive && rails.consist_of(uid) != Some(train.id)
                                })
                                .map(|(_, u)| u.bounds())
                                .collect();
                            let water_ref = &self.water;
                            let dug = bore_horizontal_gallery(
                                &mut self.world,
                                nose,
                                fwd,
                                right,
                                rails.tuning.borer_radius_cells as i32,
                                train.lanes,
                                rails.tuning.lane_pitch_cells,
                                rails.tuning.borer_reach_cells as i32,
                                rails.tuning.borer_min_rock_roof_cells,
                                rails.tuning.borer_edits_per_tick as usize,
                                |p| water_ref.amount(p) > 0,
                                &unit_boxes,
                            );
                            if dug.is_empty() && train.vel == Fx::ZERO {
                                // Tunnel face clear within reach at dead-end; stop idle scanning.
                                train.state = TrainState::Idle;
                            } else if !dug.is_empty() {
                                let ground = self.matter.economy.ground;
                                let mut total_matter = 0u64;
                                for &(_, mat) in &dug {
                                    total_matter = total_matter
                                        .saturating_add(self.matter.economy.per_voxel(mat));
                                }
                                if total_matter > 0 {
                                    let revealed =
                                        self.matter.economy.ledger.reveal(ground, total_matter);
                                    let mut rem = revealed;
                                    // Fill trailing RailWagon hoppers first, then borer onboard hopper!
                                    for pass_wagons in [true, false] {
                                        for c in &train.cars {
                                            if rem == 0 {
                                                break;
                                            }
                                            if (c.role == CarRole::OreWagon) != pass_wagons {
                                                continue;
                                            }
                                            if let Some(cid) = c.cargo {
                                                let moved = self
                                                    .matter
                                                    .economy
                                                    .ledger
                                                    .transfer(ground, cid, rem);
                                                rem = rem.saturating_sub(moved);
                                            }
                                        }
                                    }
                                    if rem > 0 {
                                        // Any overflow beyond hopper capacity becomes Pulverised sink.
                                        self.matter.economy.ledger.sink(
                                            ground,
                                            rem,
                                            Sink::Pulverised,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }

            rails.trains[tid] = Some(train);
        }

        // 5. RailLoader conserved ore transfer between train wagons, loader buffer, and side store.
        let loader_rate = rails.tuning.loader_rate_iu_per_tick;
        let loader_reach = Fx::from_int(rails.tuning.loader_reach_cells);
        let side_stores = self.rail_side_stores();
        let (refine_num, refine_den) = self
            .mining
            .as_ref()
            .and_then(|m| m.data().bank)
            .map_or((4u64, 5u64), |b| (b.refine_num, b.refine_den));

        for loader in &rails.loaders {
            if !self
                .units
                .get(loader.unit_id)
                .is_some_and(|u| u.status.alive)
            {
                // Dead loader breaches its internal buffer into ContainerBreach sink!
                let held = self.matter.economy.ledger.held(loader.buffer);
                if held > 0 {
                    self.matter
                        .economy
                        .ledger
                        .sink(loader.buffer, held, Sink::ContainerBreach);
                }
                continue;
            }
            let side = usize::from(!loader.allied);
            let store_opt = side_stores[side];
            let loader_pos = self.units[loader.unit_id].motion.pos;
            let reach_i = i64::from(rails.tuning.loader_reach_cells);
            let reach_sq = reach_i * reach_i;
            for t_opt in &rails.trains {
                let Some(t) = t_opt else { continue };
                if t.allied != loader.allied || !t.can_transfer(&rails.tuning) {
                    continue;
                }
                for car in &t.cars {
                    let Some(wagon_cid) = car.cargo else {
                        continue;
                    };
                    let Some(cu) = self.units.get(car.unit_id) else {
                        continue;
                    };
                    if !cu.status.alive {
                        continue;
                    }
                    // Check actual per-car world distance to loader portal (so rear wagons of
                    // long consists work cleanly while distant cars never teleport ore!).
                    let dx = i64::from(cu.motion.pos[0].to_int_trunc() - loader_pos[0].to_int_trunc());
                    let dz = i64::from(cu.motion.pos[2].to_int_trunc() - loader_pos[2].to_int_trunc());
                    if dx * dx + dz * dz > reach_sq && (t.edge != loader.edge || t.s.sub(loader.s).abs() > loader_reach) {
                        continue;
                    }
                    match loader.mode {
                        LoaderMode::LoadToTrain => {
                            let _ = self.matter.economy.ledger.transfer(
                                loader.buffer,
                                wagon_cid,
                                loader_rate,
                            );
                        }
                        LoaderMode::UnloadFromTrain => {
                            // Unload wagon -> side store with exact refining yield (`RefiningLoss`),
                            // draining sub-denominator dust (< refine_den) cleanly so wagons hit 0.
                            if let Some(store_id) = store_opt {
                                let avail = self.matter.economy.ledger.held(wagon_cid).min(loader_rate);
                                let room = self.matter.economy.ledger.room(store_id);
                                if avail > 0 && room > 0 {
                                    let refined = (avail * refine_num / refine_den).min(room);
                                    let raw_taken = if refined > 0 {
                                        (refined * refine_den / refine_num).min(avail)
                                    } else {
                                        avail.min(refine_den)
                                    };
                                    let loss = raw_taken.saturating_sub(refined);
                                    if refined > 0 {
                                        self.matter
                                            .economy
                                            .ledger
                                            .transfer(wagon_cid, store_id, refined);
                                    }
                                    if loss > 0 {
                                        self.matter.economy.ledger.sink(
                                            wagon_cid,
                                            loss,
                                            Sink::RefiningLoss,
                                        );
                                    }
                                }
                            } else {
                                self.matter.economy.ledger.transfer(
                                    wagon_cid,
                                    loader.buffer,
                                    loader_rate,
                                );
                            }
                        }
                    }
                }
            }
        }

        // 6. Progressive conserved track construction within `rail_edits_in_flight`.
        let ground = self.matter.economy.ground;
        let bed_cost = self.matter.economy.per_voxel(rails.tuning.bed_material);
        let rail_cost = self.matter.economy.per_voxel(rails.tuning.rail_material);
        let bed_mat = rails.tuning.bed_material;
        rails.step_construction(
            &mut self.world,
            &mut self.dynamic_spans,
            &mut self.matter.economy.ledger,
            ground,
            side_stores,
            |mat| if mat == bed_mat { bed_cost } else { rail_cost },
        );

        if need_cache_rebuild {
            rails.rebuild_derived_caches();
        }
        self.rails = Some(rails);

        // Keep unit-owned moving shields synced to the freshly stepped car/mounted poses!
        for sh in &mut self.shields {
            if let Some(uid) = sh.owner_unit {
                if let Some(u) = self.units.get(uid) {
                    if u.status.alive {
                        sh.at = u.motion.pos.map(Fx::to_int_trunc);
                    }
                }
            }
        }
    }

    /// Step `RailDepot` modular assembly queues and materialize finished cars
    /// BEFORE `step_in_pool` captures `before`/`positions`/`hulls` so every
    /// per-unit scratch buffer stays identically sized with `self.units.len()`.
    pub(crate) fn step_rail_depots(&mut self) {
        let Some(mut rails) = self.rails.take() else {
            return;
        };
        // The None funding path is reserved for explicitly seeded consists.
        // A missing economy/haul cannot turn a queued purchase into a free car.
        let Some(haul) = self.mining.as_ref().and_then(|m| m.haul.as_ref()) else {
            self.rails = Some(rails);
            return;
        };
        let side_stores = [haul.store(true), haul.store(false)];
        let mut completed_orders: Vec<(usize, u16, Fx, u8, bool, DepotOrder)> = Vec::new();
        for dep in &mut rails.depots {
            if !self.units.get(dep.unit_id).is_some_and(|u| u.status.alive) {
                continue;
            }
            if let Some(front) = dep.queue.first_mut() {
                if front.ticks_left > 1 {
                    front.ticks_left -= 1;
                } else {
                    let ord = dep.queue.remove(0);
                    completed_orders.push((
                        dep.unit_id,
                        dep.edge,
                        dep.s,
                        dep.lanes,
                        dep.allied,
                        ord,
                    ));
                }
            }
        }
        self.rails = Some(rails);
        for (dep_uid, edge, s, dep_lanes, allied, mut ord) in completed_orders {
            let store_opt = Some(side_stores[usize::from(!allied)]);
            let role = CarRole::from_kind(ord.kind).unwrap_or(CarRole::FlatDeck);
            let (lanes_w, len_slots, side_locos) = match role {
                CarRole::FlatDeck => (ord.lanes_w.clamp(1, dep_lanes), ord.len_slots.clamp(1, 4), 1),
                CarRole::Locomotive => (1, 2, ord.lanes_w.clamp(1, dep_lanes)),
                _ => (1, 2, 1),
            };
            // Support direct coupling onto `ord.target_train` if stopped at this depot!
            // Pre-validate `can_couple_car(target_tid, lanes_w)` BEFORE spawning any unit or
            // `Hauler` container so coupling rejection NEVER leaks units or matter!
            let coupled = if let Some(target_tid) = ord.target_train {
                let can_couple = self.rails.as_ref().is_some_and(|r| {
                    r.can_couple_car(target_tid, lanes_w)
                        && r.trains
                            .get(usize::from(target_tid))
                            .and_then(|o| o.as_ref())
                            .is_some_and(|t| r.at_bay(t, allied, edge, s))
                });
                if can_couple {
                    let sample_pos = self
                        .rails
                        .as_ref()
                        .and_then(|r| r.sample_edge_center(edge, s))
                        .map_or([0, 0, 0], |cs| cs.pos.map(Fx::to_int_trunc));
                    if let Ok(uid) = self.spawn_rail_unit_internal(
                        ord.kind,
                        allied,
                        sample_pos,
                        lanes_w,
                        len_slots,
                        store_opt,
                    ) {
                        let (wagon_cap, slot_len) = self.rails.as_ref().map_or(
                            (280_000_000, 60),
                            |r| (r.tuning.wagon_tank_iu, r.tuning.deck_slot_len_cells),
                        );
                        let length_cells = match role {
                            CarRole::Locomotive => 136,
                            CarRole::OreWagon => 120,
                            CarRole::TunnelBorer => 132,
                            CarRole::FlatDeck => i32::from(len_slots) * slot_len,
                        };
                        let cargo = if matches!(role, CarRole::OreWagon | CarRole::TunnelBorer) {
                            Some(
                                self.matter
                                    .economy
                                    .ledger
                                    .create(MatterKind::Hauler, 0, wagon_cap),
                            )
                        } else {
                            None
                        };
                        let car = TrainCar {
                            unit_id: uid,
                            role,
                            length_cells,
                            side_locos,
                            lanes_w,
                            len_slots,
                            offset_s: Fx::ZERO,
                            cargo,
                            mounted: Vec::new(),
                        };
                        if self
                            .rails
                            .as_mut()
                            .is_some_and(|r| r.couple_car_to_train(target_tid, car).is_ok())
                        {
                            self.recompute_train_mass_tons(target_tid);
                            self.sync_train_poses_only(target_tid);
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if !coupled
                && self
                    .spawn_rail_train_funded(
                        allied,
                        ord.lanes_w.clamp(1, dep_lanes),
                        edge,
                        s,
                        1,
                        &[(ord.kind, ord.lanes_w, ord.len_slots)],
                        store_opt,
                    )
                    .is_err()
            {
                // Track bay occupied or store temporarily lacks funds; keep finished order
                // waiting at head of queue with ZERO leaked units or containers!
                ord.ticks_left = 1;
                if let Some(r) = self.rails.as_mut() {
                    if let Some(dep) = r.depots.iter_mut().find(|d| d.unit_id == dep_uid) {
                        dep.queue.insert(0, ord);
                    }
                }
            }
        }
    }

    fn rail_side_stores(&self) -> [Option<crate::matter::ContainerId>; 2] {
        if let Some(m) = &self.mining {
            if let Some(h) = &m.haul {
                return [Some(h.store(true)), Some(h.store(false))];
            }
        }
        [None, None]
    }

    /// Protect operational rail clearance envelopes from `natural_rebake`.
    pub(crate) fn append_rail_deposit_blockers(&self, boxes: &mut Vec<water::Obstacle>) {
        let Some(r) = &self.rails else { return };
        for sec_opt in &r.sections {
            let Some(sec) = sec_opt else { continue };
            if sec.state.passable() {
                boxes.push(water::Obstacle {
                    min: sec.bbox_min.map(i64::from),
                    max: sec.bbox_max.map(|v| i64::from(v) + 1),
                });
            }
        }
    }

    /// True if column `p` sits near an allied railway foundation (protects
    /// allied track from self-undermining by `economic_face`).
    #[inline]
    pub(crate) fn near_allied_rail(&self, p: [i32; 3], allied: bool) -> bool {
        self.rails
            .as_ref()
            .is_some_and(|r| r.near_allied_track(p, allied, super::rail::clearance::PAD))
    }

    /// Test-only helper to stamp prebuilt tracks in battle-phase fixtures without bypassing
    /// live player authorization checks on `Command::BuildRail`.
    #[cfg(test)]
    pub(crate) fn add_prebuilt_rail_for_test(
        &mut self,
        waypoints: &[[i32; 3]],
        lanes: u8,
        allied: bool,
    ) -> Result<u16, &'static str> {
        let had_rails = self.rails.is_some();
        let mut rails = self
            .rails
            .take()
            .unwrap_or_else(|| RailNetwork::new(RailTuning::stock()));
        let res = rails.add_track_line(
            &mut self.world,
            &mut self.dynamic_spans,
            waypoints,
            lanes,
            allied,
            true,
        );
        if res.is_ok() {
            self.world.flush();
        }
        if res.is_ok() || had_rails {
            self.rails = Some(rails);
        }
        if res.is_ok() {
            for id in 0..self.units.len() {
                if self.units[id].status.alive
                    && !self.unit_under_construction(id)
                    && matches!(
                        self.units[id].kind,
                        RangeUnitKind::RailDepot | RangeUnitKind::RailLoader
                    )
                {
                    let _ = self.try_register_rail_structure(id);
                }
            }
        }
        res
    }

    /// Depot queue helper for unified HUD/Production queries (works on both local sim & replicas).
    pub(crate) fn rail_depot_queue_kinds(&self, depot_uid: usize) -> Option<Vec<RangeUnitKind>> {
        if let Some(r) = &self.rails {
            let dep = r.depots.iter().find(|d| d.unit_id == depot_uid)?;
            return (!dep.queue.is_empty())
                .then(|| dep.queue.iter().map(|o| o.kind).collect());
        }
        let pr = self.published_rail.as_ref()?;
        let dep = pr.depots.iter().find(|d| d.unit_id == depot_uid)?;
        (!dep.queue.is_empty()).then(|| dep.queue.iter().map(|&(k, _, _)| k).collect())
    }

    /// The deck gauge and length affect cost even when the recipe kind is
    /// unchanged. Depots use a timer and withdraw matter at delivery.
    pub fn rail_car_quote(
        &self,
        depot: usize,
        kind: RangeUnitKind,
        lanes_w: u8,
        len_slots: u8,
    ) -> Option<(u64, u32, u64)> {
        let unit = self.units.get(depot)?;
        if unit.kind != RangeUnitKind::RailDepot || !kind.rail_car()
            || self.mining.as_ref()?.haul.is_none()
        {
            return None;
        }
        let lanes = if let Some(r) = &self.rails {
            r.depots.iter().find(|d| d.unit_id == depot)?.lanes
        } else {
            self.published_rail.as_ref()?.depots.iter().find(|d| d.unit_id == depot)?.lanes
        };
        let ticks = DepotOrder::build_ticks(kind, self.mining.as_ref().map(|m| m.data()));
        let price = self.matter.rail_car_matter(kind, lanes_w.clamp(1, lanes), len_slots);
        (ticks != 0).then_some((price, ticks, 0))
    }

    /// Depot active progress `(elapsed_ticks, total_ticks, paid_iu, price_iu)` for UI/HUD.
    pub(crate) fn rail_depot_progress(&self, depot_uid: usize) -> Option<(u32, u32, u64, u64)> {
        if let Some(r) = &self.rails {
            let dep = r.depots.iter().find(|d| d.unit_id == depot_uid)?;
            let front = dep.queue.first()?;
            let (elapsed, total) = front.progress(self.mining.as_ref().map(|m| m.data()));
            let price = self.matter.rail_car_matter(front.kind, front.lanes_w, front.len_slots);
            return Some((elapsed, total, front.paid_iu, price));
        }
        let pr = self.published_rail.as_ref()?;
        let dep = pr.depots.iter().find(|d| d.unit_id == depot_uid)?;
        let &(kind, elapsed, total) = dep.queue.first()?;
        let (lanes, slots) = dep.front_form?;
        let price = self.matter.rail_car_matter(kind, lanes, slots);
        Some((elapsed, total, dep.front_paid_iu, price))
    }

    /// All living depots with active build queues (for Global Production HUD).
    pub(crate) fn rail_depot_active_lines(&self) -> Vec<usize> {
        if let Some(r) = &self.rails {
            return r
                .depots
                .iter()
                .filter(|d| {
                    !d.queue.is_empty()
                        && self.units.get(d.unit_id).is_some_and(|u| u.status.alive)
                })
                .map(|d| d.unit_id)
                .collect();
        }
        self.published_rail
            .as_ref()
            .map(|pr| {
                pr.depots
                    .iter()
                    .filter(|d| {
                        !d.queue.is_empty()
                            && self.units.get(d.unit_id).is_some_and(|u| u.status.alive)
                    })
                    .map(|d| d.unit_id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Cancel the last queued rolling-stock car on `depot_uid` (wired to `Command::Cancel`).
    pub(crate) fn cancel_rail_depot_order(&mut self, depot_uid: usize, side: bool) -> bool {
        let Some(r) = &mut self.rails else {
            return false;
        };
        let Some(dep) = r
            .depots
            .iter_mut()
            .find(|d| d.unit_id == depot_uid && d.allied == side)
        else {
            return false;
        };
        dep.queue.pop().is_some()
    }

    /// Execute any rail-domain `Command`; returns `None` for non-rail commands.
    pub(crate) fn execute_rail_command(
        &mut self,
        command: battle::commands::Command,
    ) -> Option<battle::commands::Outcome> {
        use battle::commands::{Command, Outcome};
        let outcome = match command {
            Command::BuildRail {
                waypoints,
                count,
                lanes,
                allied,
                prebuilt,
            } => {
                let n = usize::from(count).clamp(0, 3);
                // Player commands may never lay enemy track or conjure free `prebuilt`
                // concrete/steel voxels during an active live battle!
                let prebuilt_allowed =
                    !prebuilt || !self.battle_mode() || self.battle.phase == battle::Phase::Setup;
                if n < 2 || !allied || !prebuilt_allowed {
                    Outcome::Rejected
                } else {
                    let had_rails = self.rails.is_some();
                    let mut rails = self
                        .rails
                        .take()
                        .unwrap_or_else(|| RailNetwork::new(RailTuning::stock()));
                    let res = rails.add_track_line(
                        &mut self.world,
                        &mut self.dynamic_spans,
                        &waypoints[..n],
                        lanes,
                        allied,
                        prebuilt,
                    );
                    if prebuilt && res.is_ok() {
                        self.world.flush();
                    }
                    if res.is_ok() || had_rails {
                        self.rails = Some(rails);
                    }
                    if res.is_ok() {
                        for id in 0..self.units.len() {
                            if self.units[id].status.alive
                                && !self.unit_under_construction(id)
                                && matches!(
                                    self.units[id].kind,
                                    RangeUnitKind::RailDepot | RangeUnitKind::RailLoader
                                )
                            {
                                let _ = self.try_register_rail_structure(id);
                            }
                        }
                        Outcome::Applied
                    } else {
                        Outcome::Rejected
                    }
                }
            }
            Command::ToggleRailSwitch { node, branch } => {
                if self
                    .rails
                    .as_mut()
                    .is_some_and(|r| {
                        r.nodes
                            .get(usize::from(node))
                            .and_then(|n| n.as_ref())
                            .is_some_and(|n| n.allied)
                            && r.toggle_switch(node, branch)
                    })
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::DispatchTrain {
                train,
                target_edge,
                target_s,
            } => {
                if self.rails.as_mut().is_some_and(|r| {
                    r.trains
                        .get(usize::from(train))
                        .and_then(|t| t.as_ref())
                        .is_some_and(|t| t.allied)
                        && r.dispatch_train(train, target_edge, Fx::from_int(target_s))
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::QueueRailCar {
                depot,
                kind,
                lanes_w,
                len_slots,
                train,
            } => {
                let depot_alive = self
                    .units
                    .get(depot)
                    .is_some_and(|u| u.status.alive && u.kind == RangeUnitKind::RailDepot)
                    && !self.unit_under_construction(depot);
                let ticks = DepotOrder::build_ticks(kind, self.mining.as_ref().map(|m| m.data()));
                if !kind.rail_car() || !depot_alive || ticks == 0
                    || self.mining.as_ref().is_none_or(|m| m.haul.is_none())
                {
                    Outcome::Rejected
                } else if let Some(r) = &mut self.rails {
                    if let Some(dep) = r
                        .depots
                        .iter_mut()
                        .find(|d| d.unit_id == depot && d.allied && d.queue.len() < 64)
                    {
                        dep.queue.push(DepotOrder {
                            kind,
                            lanes_w: lanes_w.clamp(1, dep.lanes),
                            len_slots: len_slots.clamp(1, 4),
                            target_train: train,
                            ticks_left: ticks,
                            paid_iu: 0,
                        });
                        Outcome::Queued
                    } else {
                        Outcome::Rejected
                    }
                } else {
                    Outcome::Rejected
                }
            }
            Command::MountOnRailDeck {
                deck,
                building,
                offset,
                yaw,
            } => {
                // Player commands may only mount allied buildings onto allied decks!
                if self.units.get(deck).is_some_and(|u| u.status.alive)
                    && self.allied(deck)
                    && self.mount_unit_on_rail_deck(deck, building, offset, yaw).is_ok()
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::ToggleRailBore { train, enabled } => {
                let has_live_borer = self
                    .rails
                    .as_ref()
                    .and_then(|r| r.trains.get(usize::from(train)))
                    .and_then(|t| t.as_ref())
                    .is_some_and(|t| {
                        t.allied
                            && !matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
                            && t.cars.iter().any(|c| {
                                c.role == CarRole::TunnelBorer
                                    && self.units.get(c.unit_id).is_some_and(|u| u.status.alive)
                            })
                    });
                if !has_live_borer {
                    Outcome::Rejected
                } else if let Some(Some(t)) = self
                    .rails
                    .as_mut()
                    .and_then(|r| r.trains.get_mut(usize::from(train)))
                {
                    t.state = if enabled {
                        TrainState::Boring
                    } else {
                        TrainState::Idle
                    };
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::AddRailCrossing { edge, s } => {
                if self
                    .rails
                    .as_mut()
                    .and_then(|r| {
                        let ok_side = r
                            .edges
                            .get(usize::from(edge))
                            .and_then(|e| e.as_ref())
                            .is_some_and(|e| e.allied);
                        ok_side.then(|| r.add_crossing(edge, Fx::from_int(s))).flatten()
                    })
                    .is_some()
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::ToggleRailLoaderMode { loader } => {
                let ok_unit = self.units.get(loader).is_some_and(|u| {
                    u.status.alive && u.kind == RangeUnitKind::RailLoader && self.allied(loader)
                });
                if ok_unit {
                    if let Some(st) = self
                        .rails
                        .as_mut()
                        .and_then(|r| r.loaders.iter_mut().find(|l| l.unit_id == loader && l.allied))
                    {
                        st.mode = match st.mode {
                            LoaderMode::LoadToTrain => LoaderMode::UnloadFromTrain,
                            LoaderMode::UnloadFromTrain => LoaderMode::LoadToTrain,
                        };
                        Outcome::Applied
                    } else {
                        Outcome::Rejected
                    }
                } else {
                    Outcome::Rejected
                }
            }
            _ => return None,
        };
        Some(outcome)
    }

    /// Collect unit-owned dynamic shields for envelope `99` serialization.
    pub(crate) fn owned_shield_records(&self) -> Vec<(usize, bool, [i32; 3], i32, u32, u32, u32)> {
        self.shields
            .iter()
            .filter_map(|s| {
                let owner = s.owner_unit?;
                let allied = s.allied.unwrap_or(true);
                Some((owner, allied, s.at, s.radius, s.charge, s.down, s.hits))
            })
            .collect()
    }
}

/// Deterministic integer square root (`floor(sqrt(n))`) for overflow-safe
/// stopping-distance speed limits on arbitrarily large maps.
#[inline]
fn isqrt_u128(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut x = 1u128 << ((128 - n.leading_zeros()).div_ceil(2));
    loop {
        let next = (x + n / x) >> 1;
        if next >= x {
            return x;
        }
        x = next;
    }
}
