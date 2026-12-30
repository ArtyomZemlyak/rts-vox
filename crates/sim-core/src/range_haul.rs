//! Hauling to the docks and the sides' stores (plan 245, slice 3; ADR-673).
//!
//! **A store per side.** Container 1 is the allied side's store; the enemy
//! side's is appended after the tanks. A store's cap is the bank's base
//! store plus the stores of the living docks of its side — a dock is a
//! unit kind with a store in the economy table. The tank does not raise
//! the cap (Q-56 default).
//!
//! **A full tank hauls.** When the dig phase finds that the next cell does
//! not fit and nothing is in flight for the digger, it turns to haul:
//! the nearest living dock of its side by squared distance, ties by slot,
//! then the regular motion scheduler drives it there, as a group move.
//! Within reach of the dock it unloads: the refining yield goes to the
//! store, the rest to RefiningLoss, and no more is taken than the store has
//! room for — what does not fit stays in the tank. An empty tank returns to
//! the face of its dig order.
//!
//! **Dock searches have a ceiling per tick.** Haulers without a dock queue
//! for a search; at most `dock_searches_per_tick` of them search, the first
//! one served rotated by tick, and the rest wait for the next tick with the
//! tick counted (ADR-114). A search that finds no dock leaves the hauler
//! waiting with its cargo and asks again on a later tick.
//!
//! **Caps follow the docks every tick.** A dock that died lowers its side's
//! cap; a store over its new cap loses the excess to OverCap. The store is
//! the side's one container and a dock holds only capacity, so a dock's
//! death breaches nothing of the store; its body goes to debris by the
//! range's body rules.
use super::{battle, BlastRange, Mining, RangeUnit};
use crate::matter::{Amount, ContainerId, Kind, Ledger};
use fx::blob::{Blob, Scan};
use modding::range_economy::{RangeBank, RangeEconomy};

#[cfg(test)]
#[path = "range_haul_tests.rs"]
mod tests;

/// Where a digger is in its round trip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Leg {
    /// At its face or driving to it.
    #[default]
    Digging,
    /// Hauling to this dock, or waiting for a dock search when `None`.
    Hauling(Option<u16>),
}

/// The haul's state on a layout whose economy has a bank section.
#[derive(Clone)]
pub(crate) struct Haul {
    pub(crate) bank: RangeBank,
    /// Allied store (container 1), enemy store (appended).
    stores: [ContainerId; 2],
    /// Whether each unit slot is allied.
    sides: Vec<bool>,
    legs: Vec<Leg>,
    /// Diggers the dig phase found full this tick; the haul phase reads and
    /// clears them in the same tick, so they are never saved.
    full: Vec<bool>,
    /// Matter taken from tanks at unloading, of it refined into stores,
    /// dock searches, searches that found no dock, ticks the search ceiling
    /// left haulers waiting.
    pub unloaded: Amount,
    pub delivered: Amount,
    pub searches: u64,
    pub search_misses: u64,
    pub search_deferred: u64,
}

fn under_construction(c: Option<&super::construction::Construction>, id: usize) -> bool {
    c.is_some_and(|c| c.is_under_construction(id))
}

/// Each side's cap: the base store plus the stores of its living finished docks.
fn caps(
    data: &RangeEconomy,
    base: Amount,
    units: &[RangeUnit],
    sides: &[bool],
    construction: Option<&super::construction::Construction>,
) -> [Amount; 2] {
    let mut caps = [base; 2];
    for (id, (u, allied)) in units.iter().zip(sides).enumerate() {
        if u.status.alive && !under_construction(construction, id) {
            let side = usize::from(!allied);
            caps[side] = caps[side].saturating_add(data.store(u.kind));
        }
    }
    caps
}

fn dock_position(u: &RangeUnit) -> [i32; 2] {
    let at = u.motion.pos.map(|v| v.to_int_trunc());
    if u.kind == modding::range::RangeUnitKind::GrebenStorage {
        // The mouth is authored in local coordinates. Transform it with the
        // building so that its smaller model and every facing share a dock.
        let mouth = u.greben_crawler_mouth(0);
        [mouth[0], mouth[2]]
    } else {
        [at[0], at[2]]
    }
}

/// Parking positions outside the two intake openings.  The crawler is almost
/// 20 m long, so its centre must stay outside the building, not at the mouth.
const CRAWLER_DOCK_REACH: i64 = 12;
const CRAWLER_DOCK_ANGLE: i32 = fx::angle::FULL * 10 / 360;

fn greben_bays(dock: &RangeUnit) -> [[i32; 2]; 2] {
    [0, 1].map(|bay| {
        let mouth = dock.greben_crawler_mouth(bay);
        let offset = fx::Fx::from_int(108);
        [mouth[0] - dock.pose.x.x.mul(offset).to_int_trunc(),
         mouth[2] - dock.pose.x.z.mul(offset).to_int_trunc()]
    })
}

fn ordered_crawler_bays(dock: &RangeUnit, face: [i32; 3]) -> [[i32; 2]; 2] {
    let bays = greben_bays(dock);
    let distance = |p: [i32; 2]| {
        let dx = i64::from(p[0]) - i64::from(face[0]);
        let dz = i64::from(p[1]) - i64::from(face[2]);
        dx * dx + dz * dz
    };
    if distance(bays[1]) < distance(bays[0]) {
        [bays[1], bays[0]]
    } else {
        [bays[0], bays[1]]
    }
}

#[cfg(test)]
fn crawler_bay(dock: &RangeUnit, face: [i32; 3]) -> [i32; 2] {
    ordered_crawler_bays(dock, face)[0]
}

fn select_crawler_bay(
    world: &voxel::World,
    rubble: &nav::vehicle::Rubble,
    units: &[RangeUnit],
    debris_obstacles: &[crate::blast::motion::Obstacle],
    id: usize,
    dock: usize,
    face: [i32; 3],
) -> [i32; 2] {
    let ordered = ordered_crawler_bays(&units[dock], face);
    let dock_head = units[dock].motion.drive.head;
    let others: Vec<_> = units
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != id)
        .map(|(_, other_u)| crate::blast::motion::Obstacle::of_unit(other_u))
        .chain(debris_obstacles.iter().copied())
        .collect();
    let u = &units[id];
    if u.motion
        .standable_pose_clear(world, rubble, &u.body, &others, ordered[0], dock_head)
    {
        return ordered[0];
    }
    if u.motion
        .standable_pose_clear(world, rubble, &u.body, &others, ordered[1], dock_head)
    {
        return ordered[1];
    }
    ordered[0]
}

fn crawler_store_standoff(
    world: &voxel::World,
    rubble: &nav::vehicle::Rubble,
    units: &[RangeUnit],
    debris_obstacles: &[crate::blast::motion::Obstacle],
    id: usize,
    dock: usize,
    reach: i64,
) -> [i32; 2] {
    let dock_pos = dock_position(&units[dock]);
    let reach_i = reach.clamp(1, i64::from(i32::MAX)) as i32;
    if reach_i <= 32 {
        return dock_pos;
    }
    let u = &units[id];
    let pos = u.motion.pos.map(fx::Fx::to_int_trunc);
    let dx = i64::from(dock_pos[0] - pos[0]);
    let dz = i64::from(dock_pos[1] - pos[2]);
    let base_ang = if dx == 0 && dz == 0 {
        fx::angle::norm(u.motion.drive.head + fx::angle::HALF)
    } else {
        fx::angle::atan2((-dz) << 16, (-dx) << 16)
    };
    let others: Vec<_> = units
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != id)
        .map(|(_, other_u)| crate::blast::motion::Obstacle::of_unit(other_u))
        .chain(debris_obstacles.iter().copied())
        .collect();
    let r_outer = (reach_i - 8).max(1);
    let r_mid = (reach_i - 18).max(1);
    let r_inner = (reach_i * 3 / 4).max(1);
    let reach2 = reach * reach;
    for r in [r_outer, r_mid, r_inner] {
        for step in [0i32, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, -6, 7, -7, 8] {
            let ang = fx::angle::norm(base_ang + step * (fx::angle::FULL / 16));
            let rf = fx::Fx::from_int(r);
            let cand = [
                dock_pos[0] + fx::angle::cos(ang).mul(rf).to_int_trunc(),
                dock_pos[1] + fx::angle::sin(ang).mul(rf).to_int_trunc(),
            ];
            let cdx = i64::from(dock_pos[0] - cand[0]);
            let cdz = i64::from(dock_pos[1] - cand[1]);
            if cdx * cdx + cdz * cdz > reach2 {
                continue;
            }
            let head_in = fx::angle::atan2(cdz << 16, cdx << 16);
            for head in [
                head_in,
                fx::angle::norm(head_in + fx::angle::QUARTER),
                fx::angle::norm(head_in - fx::angle::QUARTER),
            ] {
                if u.motion
                    .standable_pose_clear(world, rubble, &u.body, &others, cand, head)
                {
                    return cand;
                }
            }
        }
    }
    dock_pos
}

/// Squared horizontal distance between two units.
fn distance2(a: &RangeUnit, b: &RangeUnit) -> i64 {
    let a = dock_position(a);
    let b = dock_position(b);
    let dx = i64::from(a[0] - b[0]);
    let dz = i64::from(a[1] - b[1]);
    dx * dx + dz * dz
}

impl Haul {
    pub(crate) fn new(
        data: &RangeEconomy,
        units: &[RangeUnit],
        sides: Vec<bool>,
        ledger: &mut Ledger,
        allied_store: ContainerId,
    ) -> Self {
        let bank = data.bank.expect("a haul has its bank section");
        let caps = caps(data, bank.base_store, units, &sides, None);
        // Container 1 is empty: only its cap changes.
        ledger.lower_cap(allied_store, caps[0]);
        let enemy = ledger.create(Kind::Depot, 0, caps[1]);
        Self {
            bank,
            stores: [allied_store, enemy],
            legs: vec![Leg::Digging; sides.len()],
            full: vec![false; sides.len()],
            sides,
            unloaded: 0,
            delivered: 0,
            searches: 0,
            search_misses: 0,
            search_deferred: 0,
        }
    }
    /// A unit appended to the roster (ADR-675).
    pub(crate) fn push_unit(&mut self, allied: bool) {
        self.sides.push(allied);
        self.legs.push(Leg::Digging);
        self.full.push(false);
    }
    /// The dig phase found no room for the next cell or piece.
    pub(crate) fn mark_full(&mut self, id: usize) {
        self.full[id] = true;
    }
    fn store_of(&self, id: usize) -> ContainerId {
        self.stores[usize::from(!self.sides[id])]
    }
    /// The side's store container, allied first.
    pub fn store(&self, allied: bool) -> ContainerId {
        self.stores[usize::from(!allied)]
    }
    /// Whether `dock` takes `id`'s cargo: alive, finished, of its side, with a store
    /// (or a live registered `RailLoader` portal in `LoadToTrain` mode with available room, `P1-15`).
    fn dock_ok(
        &self,
        data: &RangeEconomy,
        units: &[RangeUnit],
        construction: Option<&super::construction::Construction>,
        rails: Option<&super::super::rail::RailNetwork>,
        ledger: &Ledger,
        id: usize,
        dock: usize,
    ) -> bool {
        let is_rail_loader = rails.is_some_and(|r| {
            r.loaders.iter().any(|l| {
                l.unit_id == dock
                    && l.allied == self.sides[id]
                    && l.mode == super::super::rail::LoaderMode::LoadToTrain
                    && ledger.room(l.buffer) > 0
            })
        });
        !under_construction(construction, dock)
            && units.get(dock).is_some_and(|d| {
                d.status.alive
                    && (is_rail_loader
                        || (data.store(d.kind) > 0
                            && !matches!(
                                d.kind,
                                modding::range::RangeUnitKind::KilFactoryT1
                                    | modding::range::RangeUnitKind::KilFactoryT2
                                    | modding::range::RangeUnitKind::KilFactoryT3
                                    | modding::range::RangeUnitKind::KilFactoryT4
                            )))
            })
            && self.sides[dock] == self.sides[id]
    }
    /// The nearest living finished dock of `id`'s side by squared distance; ties go
    /// to the lower slot.
    fn nearest_dock(
        &self,
        data: &RangeEconomy,
        units: &[RangeUnit],
        construction: Option<&super::construction::Construction>,
        rails: Option<&super::super::rail::RailNetwork>,
        ledger: &Ledger,
        id: usize,
    ) -> Option<usize> {
        let mut best: Option<(i64, usize)> = None;
        for dock in 0..units.len() {
            if !self.dock_ok(data, units, construction, rails, ledger, id, dock) {
                continue;
            }
            let d = distance2(&units[id], &units[dock]);
            if best.is_none_or(|(b, _)| d < b) {
                best = Some((d, dock));
            }
        }
        best.map(|(_, dock)| dock)
    }
    pub(crate) fn save(&self, b: &mut Blob) {
        b.u64(self.unloaded);
        b.u64(self.delivered);
        b.u64(self.searches);
        b.u64(self.search_misses);
        b.u64(self.search_deferred);
        for leg in &self.legs {
            match *leg {
                Leg::Digging => b.u8(0),
                Leg::Hauling(None) => b.u8(1),
                Leg::Hauling(Some(dock)) => {
                    b.u8(2);
                    b.u16(dock);
                }
            }
        }
    }
}

impl Mining {
    /// Whether this digger is away hauling.
    pub(crate) fn hauling(&self, id: usize) -> bool {
        self.regions.hauling_to_hopper(id)
            || self
                .haul
                .as_ref()
                .is_some_and(|h| matches!(h.legs[id], Leg::Hauling(_)))
    }
    /// The dig phase found no room for the next cell. Without a bank the
    /// full tank simply stops digging (ADR-672).
    pub(crate) fn mark_full(&mut self, id: usize) {
        if let Some(h) = self.haul.as_mut() {
            h.mark_full(id);
        }
    }
    /// A new order ends the round trip: the order decides where to go.
    pub(crate) fn reset_leg(&mut self, id: usize) {
        if let Some(leg) = self.haul.as_mut().and_then(|h| h.legs.get_mut(id)) {
            *leg = Leg::Digging;
        }
        self.regions.clear_unit_assignment(id);
    }
    pub(crate) fn haul(&self) -> Option<&Haul> {
        self.haul.as_ref()
    }
}

/// Where a hauler unloads, what it unloads with and where it returns.
struct Trip {
    id: usize,
    dock: usize,
    tank: ContainerId,
    /// The face of its dig order and its dig reach.
    face: [i32; 3],
    dig_reach: u32,
    /// The search has just assigned the dock.
    fresh: bool,
}

impl BlastRange {
    /// Shared admission and dock selection for execution and AI replay preflight.
    pub(in crate::blast) fn crawler_unload_dock(
        &self,
        phase: battle::Phase,
        id: usize,
        requested_dock: Option<usize>,
    ) -> Option<u16> {
        use modding::range::RangeUnitKind;
        let unit = self.units.get(id)?;
        if !unit.status.alive || !unit.status.engine || unit.kind != RangeUnitKind::Crawler
            || !self.allied(id) || !matches!(phase, battle::Phase::Setup | battle::Phase::Fighting)
            || self.tank_fill(id).is_none_or(|(held, _)| held == 0) {
            return None;
        }
        let m = self.mining.as_ref()?;
        let h = m.haul.as_ref()?;
        let constr = m.construction.as_ref();
        let rails_ref = self.rails.as_ref();
        let loader_has_room = requested_dock.is_some_and(|d| {
            rails_ref.is_some_and(|r| {
                r.loaders.iter().any(|l| {
                    l.unit_id == d
                        && l.mode == super::super::rail::LoaderMode::LoadToTrain
                        && self.matter.economy.ledger.room(l.buffer) > 0
                })
            })
        });
        let ledger_ref = &self.matter.economy.ledger;
        if (ledger_ref.room(h.store_of(id)) == 0 && !loader_has_room)
            || requested_dock
                .is_some_and(|d| !h.dock_ok(&m.data, &self.units, constr, rails_ref, ledger_ref, id, d))
        {
            return None;
        }
        let dock = requested_dock.or_else(|| {
            (0..self.units.len())
                .filter(|&d| {
                    self.units[d].kind == RangeUnitKind::GrebenStorage
                        && h.dock_ok(&m.data, &self.units, constr, rails_ref, ledger_ref, id, d)
                })
                .min_by_key(|&d| (distance2(&self.units[id], &self.units[d]), d))
                .or_else(|| h.nearest_dock(&m.data, &self.units, constr, rails_ref, ledger_ref, id))
        });
        u16::try_from(dock?).ok()
    }

    /// Send a loaded crawler to a friendly dock, preserving its work order.
    pub(crate) fn order_crawler_unload(&mut self, id: usize, requested_dock: Option<usize>) -> battle::commands::Outcome {
        use battle::commands::Outcome;
        let Some(dock) = self.crawler_unload_dock(self.battle.phase, id, requested_dock) else {
            return Outcome::Rejected;
        };
        if !matches!(self.battle.actors[id].order, battle::Order::Dig(_) | battle::Order::Reclaim(_)) {
            self.battle.actors[id].order = battle::Order::Hold;
        }
        self.units[id].motion.pilot = None;
        self.units[id].motion.stop();
        let m = self.mining.as_mut().unwrap();
        m.regions.hopper_trips.remove(&(id as u16));
        m.haul.as_mut().unwrap().legs[id] = Leg::Hauling(Some(dock));
        self.battle.autonomous = false;
        Outcome::Applied
    }

    /// The two crawler unloading positions, in world coordinates.
    pub fn greben_crawler_bays(&self, id: usize) -> Option<[[i32; 2]; 2]> {
        let dock = self.units.get(id)?;
        (dock.status.alive && dock.kind == modding::range::RangeUnitKind::GrebenStorage)
            .then(|| greben_bays(dock))
    }

    /// The assigned unloading position, if this crawler is travelling to Greben.
    pub fn crawler_unloading_bay(&self, id: usize) -> Option<(usize, [i32; 2])> {
        if let Some(bays) = &self.published_unloading_bays {
            return bays
                .binary_search_by_key(&(id as u16), |&(slot, _, _)| slot)
                .ok()
                .map(|pos| (bays[pos].1, bays[pos].2));
        }
        let unit = self.units.get(id)?;
        if unit.kind != modding::range::RangeUnitKind::Crawler { return None; }
        let h = self.mining.as_ref()?.haul.as_ref()?;
        let Leg::Hauling(Some(dock)) = *h.legs.get(id)? else { return None; };
        let dock = usize::from(dock);
        self.greben_crawler_bays(dock)?;
        let bay = match self.battle.actors.get(id)?.order {
            battle::Order::Dig(face) | battle::Order::Reclaim(face) => {
                let mut debris_obstacles = Vec::new();
                self.append_large_debris_obstacles(&mut debris_obstacles);
                select_crawler_bay(&self.world, &self.rubble, &self.units, &debris_obstacles, id, dock, face)
            }
            battle::Order::Hold => {
                let pref = greben_bays(&self.units[dock])[id % 2];
                let mut debris_obstacles = Vec::new();
                self.append_large_debris_obstacles(&mut debris_obstacles);
                select_crawler_bay(
                    &self.world,
                    &self.rubble,
                    &self.units,
                    &debris_obstacles,
                    id,
                    dock,
                    [pref[0], 0, pref[1]],
                )
            }
            _ => return None,
        };
        Some((dock, bay))
    }

    /// A docking turn is derived from the hauling leg, so save/load and
    /// replay need no second, independently persisted animation state.
    pub(crate) fn crawler_docking_pilot(&self, id: usize) -> Option<[i8; 2]> {
        let (dock, bay) = self.crawler_unloading_bay(id)?;
        let unit = self.units.get(id)?;
        if !unit.status.alive || !unit.status.engine { return None; }
        let pos = unit.motion.pos;
        let dx = i64::from(pos[0].to_int_trunc() - bay[0]);
        let dz = i64::from(pos[2].to_int_trunc() - bay[1]);
        if dx * dx + dz * dz > CRAWLER_DOCK_REACH * CRAWLER_DOCK_REACH { return None; }
        let turn = fx::angle::diff(self.units[dock].motion.drive.head, unit.motion.drive.head);
        (turn.abs() > CRAWLER_DOCK_ANGLE).then_some([0, turn.signum() as i8])
    }
    /// Whether the range has stores and hauling: the snapshot is then
    /// version 63 (ADR-673).
    pub(crate) fn has_banks(&self) -> bool {
        self.mining.as_ref().is_some_and(|m| m.haul.is_some())
    }
    /// A side's store: matter held and its cap; `None` without a bank.
    pub fn side_store(&self, allied: bool) -> Option<(Amount, Amount)> {
        let h = self.mining.as_ref()?.haul.as_ref()?;
        let c = self.matter.economy.ledger.get(h.store(allied));
        Some((c.held, c.cap))
    }
    /// A unit's tank: matter held and its capacity; `None` without one.
    pub fn tank_fill(&self, id: usize) -> Option<(Amount, Amount)> {
        if let Some(cargo) = self.rail_wagon_cargo(id) {
            return Some(cargo);
        }
        let tank = self.mining.as_ref()?.tank(id)?;
        let c = self.matter.economy.ledger.get(tank);
        Some((c.held, c.cap))
    }
    /// Whether this digger is away hauling to a dock.
    pub fn hauling(&self, id: usize) -> bool {
        self.mining.as_ref().is_some_and(|m| m.hauling(id))
    }
    pub fn hauled_mass(&self) -> Amount {
        self.mining.as_ref().and_then(|m| m.haul.as_ref()).map_or(0, |h| h.unloaded)
    }

    /// Recount the caps, turn full diggers to haul, search docks under the
    /// ceiling and unload — right after the dig credit, so a tank filled
    /// by this tick's drain turns the same tick.
    pub(crate) fn haul_phase(&mut self) {
        let mut full = {
            let Some(m) = self.mining.as_mut() else {
                return;
            };
            let Some(h) = m.haul.as_mut() else {
                return;
            };
            std::mem::replace(&mut h.full, vec![false; self.units.len()])
        };
        if !matches!(
            self.battle.phase,
            battle::Phase::Setup | battle::Phase::Fighting
        ) {
            return;
        }
        self.hopper_haul_phase(&mut full);
        let preferred_docks: Vec<Option<u16>> = (0..self.units.len())
            .map(|id| match self.preferred_crawler_delivery(id) {
                super::mining_region::DeliveryTarget::Dock(d) => Some(d),
                _ => None,
            })
            .collect();
        let mut returned = Vec::new();
        {
            let Self {
                mining,
                units,
                battle,
                world,
                rubble,
                matter,
                bodies,
                rails,
                tick,
                ..
            } = self;
            let rails_ref = rails.as_ref();
            let Some(m) = mining.as_mut() else {
                return;
            };
            let Mining {
                data,
                tanks,
                inflight,
                haul,
                regions,
                construction,
                ..
            } = m;
            let constr = construction.as_ref();
            let Some(h) = haul.as_mut() else {
                return;
            };
            let ledger = &mut matter.economy.ledger;
            // A dock that died lowers its side's cap; the excess is lost to
            // OverCap (07-economy, order on a store's destruction).
            let caps = caps(data, h.bank.base_store, units, &h.sides, constr);
            for (store, cap) in h.stores.into_iter().zip(caps) {
                if ledger.get(store).cap != cap {
                    ledger.lower_cap(store, cap);
                }
            }
            let mut need = Vec::new();
            let mut trips = Vec::new();
            for id in 0..units.len() {
                if regions.hauling_to_hopper(id) {
                    h.legs[id] = Leg::Digging;
                    continue;
                }
                // The commander's tank is its construction stock, not a
                // crawler delivery load. Reclaim must never send it to a dock.
                if units[id].kind == modding::range::RangeUnitKind::Commander {
                    h.legs[id] = Leg::Digging;
                    continue;
                }
                let Some(tank) = tanks[id] else {
                    continue;
                };
                let face = match battle.actors.get(id).map(|a| a.order) {
                    Some(battle::Order::Dig(face) | battle::Order::Reclaim(face))
                        if units[id].status.alive =>
                    {
                        face
                    }
                    Some(battle::Order::Hold)
                        if units[id].status.alive
                            && units[id].kind == modding::range::RangeUnitKind::Crawler
                            && (matches!(h.legs[id], Leg::Hauling(_)) || full[id]) =>
                    {
                        units[id].motion.pos.map(|v| v.to_int_trunc())
                    }
                    _ => {
                        h.legs[id] = Leg::Digging;
                        continue;
                    }
                };
                if h.legs[id] == Leg::Digging {
                    // Full means the next cell did not fit, and what was in
                    // flight has landed.
                    if !(full[id] && inflight[id] == 0 && ledger.held(tank) > 0) {
                        continue;
                    }
                    let explicit_dock = preferred_docks
                        .get(id)
                        .copied()
                        .flatten()
                        .filter(|&d| h.dock_ok(data, units, constr, rails_ref, ledger, id, usize::from(d)));
                    h.legs[id] = Leg::Hauling(explicit_dock);
                }
                let dig_reach = data.kind(units[id].kind).map_or(0, |k| k.dig_reach);
                match h.legs[id] {
                    Leg::Hauling(Some(dock))
                        if h.dock_ok(data, units, constr, rails_ref, ledger, id, usize::from(dock)) =>
                    {
                        trips.push(Trip {
                            id,
                            dock: usize::from(dock),
                            tank,
                            face,
                            dig_reach,
                            fresh: false,
                        })
                    }
                    Leg::Hauling(Some(_)) => {
                        // A dead or otherwise invalid dock must not leave its old
                        // route active while the hauler waits for a new search.
                        units[id].motion.stop();
                        h.legs[id] = Leg::Hauling(None);
                        need.push((id, tank, face, dig_reach));
                    }
                    _ => need.push((id, tank, face, dig_reach)),
                }
            }
            // Searches under the ceiling, the first served rotated by tick: a
            // hauler whose search finds nothing every tick does not lock out
            // the ones behind it. The rest wait a tick with their cargo.
            let n = need.len();
            if n > 0 {
                let take = (h.bank.dock_searches_per_tick as usize).min(n);
                if take < n {
                    h.search_deferred += 1;
                }
                // In u64: the same start on every pointer width.
                let start = (u64::from(*tick) * take as u64 % n as u64) as usize;
                for step in 0..take {
                    let (id, tank, face, dig_reach) = need[(start + step) % n];
                    h.searches += 1;
                    match h.nearest_dock(data, units, constr, rails_ref, ledger, id) {
                        Some(dock) => {
                            h.legs[id] = Leg::Hauling(Some(dock as u16));
                            trips.push(Trip {
                                id,
                                dock,
                                tank,
                                face,
                                dig_reach,
                                fresh: true,
                            });
                        }
                        None => {
                            h.legs[id] = Leg::Hauling(None);
                            h.search_misses += 1;
                        }
                    }
                }
            }
            // Unload in slot order: two haulers at one store share its room by
            // linear index, not by who searched first.
            trips.sort_unstable_by_key(|t| t.id);
            let mut debris_obstacles = Vec::new();
            if !trips.is_empty() {
                Self::push_large_debris_obstacles_from_debris(
                    &matter.debris,
                    &bodies.list,
                    &mut debris_obstacles,
                );
            }
            for t in trips {
                let is_crawler = units[t.id].kind == modding::range::RangeUnitKind::Crawler;
                let is_greben_crawler =
                    is_crawler && units[t.dock].kind == modding::range::RangeUnitKind::GrebenStorage;
                let manual = battle.actors[t.id].order == battle::Order::Hold;
                let reach = if is_greben_crawler {
                    CRAWLER_DOCK_REACH
                } else {
                    i64::from(h.bank.unload_reach)
                };
                let unload_origin = if is_greben_crawler && manual {
                    let pref = greben_bays(&units[t.dock])[t.id % 2];
                    select_crawler_bay(
                        world,
                        rubble,
                        units,
                        &debris_obstacles,
                        t.id,
                        t.dock,
                        [pref[0], 0, pref[1]],
                    )
                } else if is_greben_crawler {
                    select_crawler_bay(world, rubble, units, &debris_obstacles, t.id, t.dock, t.face)
                } else {
                    dock_position(&units[t.dock])
                };
                let drive_target = if is_crawler && !is_greben_crawler {
                    crawler_store_standoff(world, rubble, units, &debris_obstacles, t.id, t.dock, reach)
                } else {
                    unload_origin
                };
                let dock_heading = units[t.dock].motion.drive.head;
                let u = &mut units[t.id];
                let dx = i64::from(u.motion.pos[0].to_int_trunc() - unload_origin[0]);
                let dz = i64::from(u.motion.pos[2].to_int_trunc() - unload_origin[1]);
                if dx * dx + dz * dz > reach * reach {
                    // Drive by the regular scheduler. A hauler that stopped
                    // short or whose clear bay changed asks again without
                    // aborting an active recovery sequence.
                    if !u.kind.emplacement()
                        && (t.fresh
                            || (!u.motion.recovering()
                                && u.motion.destination != Some(drive_target)))
                    {
                        u.motion.queue_move(world, drive_target);
                    }
                    continue;
                }
                if u.motion.destination.is_some() {
                    u.motion.stop();
                }
                if is_greben_crawler
                    && (fx::angle::diff(dock_heading, u.motion.drive.head).abs()
                        > CRAWLER_DOCK_ANGLE
                        || u.motion.drive.vel.abs() > fx::Fx::from_int(2))
                {
                    // Wait for collision-checked pivot and braking at the socket;
                    // proximity alone must not unload a sideways moving crawler.
                    continue;
                }
                // No more is taken than the store has room for: refining
                // books everything taken and not delivered as RefiningLoss,
                // so a full tank into a full store would vanish into the sink.
                let store = h.store_of(t.id);
                // Greben receives a load over time, keeping the physical docking
                // connection visible while preserving exact ledger accounting.
                let limit = if is_greben_crawler
                    || (u.kind == modding::range::RangeUnitKind::Crawler && data.balance.is_some())
                {
                    let ticks = data
                        .balance
                        .as_ref()
                        .unwrap_or_else(|| modding::range_economy::Balance::legacy())
                        .crawler_unload_ticks;
                    (ledger.get(t.tank).cap / u64::from(ticks)).max(1)
                } else {
                    u64::MAX
                };
                let rail_loader_buf = rails_ref.and_then(|r| {
                    r.loaders
                        .iter()
                        .find(|l| {
                            l.unit_id == t.dock
                                && l.mode == super::super::rail::LoaderMode::LoadToTrain
                        })
                        .map(|l| l.buffer)
                });
                if let Some(loader_buf) = rail_loader_buf {
                    // Crawler dumps raw ore into the RailLoader buffer preserving exact
                    // stratum `MaterialMix` (`P1-14`; 0 refining loss until train unloads!).
                    let before = ledger.held(t.tank);
                    let moved = ledger.transfer(t.tank, loader_buf, limit);
                    if moved > 0 {
                        regions.transfer_raw_mix(t.tank, loader_buf, before, moved);
                    }
                    h.delivered += moved;
                    h.unloaded += moved;
                } else {
                    let (unloaded, delivered) = regions.refine_at_dock(
                        ledger,
                        data,
                        h.bank,
                        t.tank,
                        store,
                        t.dock as u16,
                        limit,
                    );
                    h.delivered += delivered;
                    h.unloaded += unloaded;
                    if is_crawler {
                        self.replication.credit(h.sides[t.id], delivered);
                    }
                }
                if ledger.held(t.tank) > 0 {
                    // The store is full: the cargo waits at the dock.
                    continue;
                }
                h.legs[t.id] = Leg::Digging;
                if !manual && !u.kind.emplacement() && !super::within(u, t.face, t.dig_reach) {
                    returned.push(t.id);
                }
            }
        }
        for id in returned {
            let to = match self.battle.actors[id].order {
                battle::Order::Dig(face) => self.dig_approach(id, face),
                battle::Order::Reclaim(face) => {
                    self.reclaim_approach(id, face).or(Some([face[0], face[2]]))
                }
                _ => None,
            };
            if let Some(back) = to {
                self.units[id].motion.queue_move(&self.world, back);
            }
        }
    }

    /// Version 63 tail: the haul's state, after the dig's. The stores are
    /// containers of the ledger, already loaded with their caps.
    pub(crate) fn load_haul(&mut self, s: &mut Scan) -> Option<()> {
        let m = self.mining.as_mut()?;
        let h = m.haul.as_mut()?;
        h.unloaded = s.u64();
        h.delivered = s.u64();
        h.searches = s.u64();
        h.search_misses = s.u64();
        h.search_deferred = s.u64();
        if h.delivered > h.unloaded || h.search_misses > h.searches {
            return None;
        }
        let ledger = &self.matter.economy.ledger;
        if h.stores[0] != self.matter.economy.banks.first()?.stock {
            return None;
        }
        for store in h.stores {
            let c = ledger.try_get(store)?;
            if !c.alive || c.kind != Kind::Depot {
                return None;
            }
        }
        h.full.iter_mut().for_each(|f| *f = false);
        for id in 0..self.units.len() {
            h.legs[id] = match s.u8() {
                0 => Leg::Digging,
                1 => Leg::Hauling(None),
                2 => Leg::Hauling(Some(s.u16())),
                _ => return None,
            };
            if let Leg::Hauling(dock) = h.legs[id] {
                let dig = matches!(
                    self.battle.actors.get(id).map(|a| a.order),
                    Some(battle::Order::Dig(_) | battle::Order::Reclaim(_))
                ) || (self.units[id].kind == modding::range::RangeUnitKind::Crawler
                    && self.battle.actors.get(id).is_some_and(|a| a.order == battle::Order::Hold));
                if m.tanks[id].is_none()
                    || !dig
                    || dock.is_some_and(|d| {
                        let d = usize::from(d);
                        d >= self.units.len()
                            || (m.data.store(self.units[d].kind) == 0
                                && self.units[d].kind != modding::range::RangeUnitKind::RailLoader)
                            || h.sides[d] != h.sides[id]
                    })
                {
                    return None;
                }
            }
        }
        s.ok().then_some(())
    }
}
