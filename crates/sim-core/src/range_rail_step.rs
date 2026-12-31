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
        RailTractionIssue, Train, TrainCar, TrainState, WaitMode, RAIL_BORER_DIG_TAG,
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

/// Physical car width, deck slots and number of engines. Both the
/// standalone delivery and the coupling path must reserve this width.
fn rail_form(role: CarRole, limit: u8, lanes: u8, slots: u8) -> (u8, u8, u8) {
    let width = lanes.clamp(1, limit.max(1));
    match role {
        CarRole::FlatDeck => (width, slots.clamp(1, 4), 1),
        CarRole::Locomotive => (width, 2, width),
        _ => (1, 2, 1),
    }
}

pub(super) fn car_length(role: CarRole, len_slots: u8, slot_len: i32) -> i32 {
    match role {
        CarRole::Locomotive => 136,
        CarRole::OreWagon => 120,
        CarRole::TunnelBorer => 132,
        CarRole::FlatDeck => i32::from(len_slots) * slot_len,
    }
}

impl DepotOrder {
    /// Width, slots, engine count and physical length for this delivery.
    pub(super) fn delivery_form(&self, limit: u8, slot_len: i32) -> Option<(u8, u8, u8, i32)> {
        let role = CarRole::from_kind(self.kind)?;
        let (lanes, slots, engines) = rail_form(role, limit, self.lanes_w, self.len_slots);
        Some((lanes, slots, engines, car_length(role, slots, slot_len)))
    }
}

/// Immediate orders and the pre-navigation update must use the same floor.
/// The physical gun is outside the unit vector and has no consist slot.
fn passage_ref(
    rails: &RailNetwork,
    id: Option<usize>,
    unit: &RangeUnit,
    dest: Option<[i32; 2]>,
) -> Option<(u32, u32)> {
    if id.is_some_and(|id| rails.is_rail_bound(id))
        || !unit.status.alive
        || unit.kind.emplacement()
    {
        return None;
    }
    let at = unit.motion.pos.map(Fx::to_int_trunc);
    let goal = dest.or(unit.motion.destination);
    let below = rails.foundations.has_passage(&rails.sections, at, goal);
    below.then(|| {
        let height = (u32::from(unit.body.vol.ny) * u32::from(unit.body.mm) / 100).max(16);
        (BlastRange::quantize_underpass_y(at[1]), height)
    })
}

fn update_passage(
    rails: &RailNetwork,
    id: Option<usize>,
    unit: &mut RangeUnit,
    dest: Option<[i32; 2]>,
) {
    let value = passage_ref(rails, id, unit, dest);
    unit.motion.set_underpass_ref(value);
}

/// Bounds in deck-local decimetres. Compartments stay reserved while
/// a wreck remains attached to a platform. Both the HUD and simulation
/// use the same mounted roster, including each building's local yaw.
#[derive(Clone, Copy, Debug)]
struct RailFootprint {
    at: [i32; 2],
    half: [i32; 2],
}

impl RailFootprint {
    fn half(unit: &RangeUnit, yaw: i32) -> [i32; 2] {
        let c = fx::angle::cos(yaw).0.unsigned_abs();
        let s = fx::angle::sin(yaw).0.unsigned_abs();
        let x = u64::from(unit.body.vol.nx) * u64::from(unit.body.mm);
        let z = u64::from(unit.body.vol.nz) * u64::from(unit.body.mm);
        let radius = |a: u64, b: u64| {
            (a * c + b * s).div_ceil(200 * Fx::ONE.0 as u64) as i32
        };
        [radius(x, z).max(10), radius(z, x).max(10)]
    }

    fn intersects(&self, other: Self) -> bool {
        (0..2).all(|i| self.at[i].abs_diff(other.at[i]) < (self.half[i] + other.half[i]) as u32)
    }
}

struct DeckPlacement {
    height: i32,
    limit: [i32; 2],
    half: [i32; 2],
    occupied: Vec<RailFootprint>,
}

#[cfg(test)]
mod rail_placement_tests {
    use super::*;
    #[test]
    fn rail_deck_slot_picker_fills_multiple_slots_without_overlap() {
        let mut layout = DeckPlacement {
            height: 16, limit: [70,38], half: [20,19], occupied: Vec::new(),
        };
        for _ in 0..9 {
            let [x, y, z] = layout.suggest().expect("a 3 by 3 arrangement must fit");
            assert_eq!(y, 16);
            assert!(layout.occupied.iter().all(|other| {
                x.abs_diff(other.at[0]) >= 40 || z.abs_diff(other.at[1]) >= 38
            }));
            layout.occupied.push(RailFootprint { at: [x,z], half: layout.half });
        }
        assert!(layout.suggest().is_none());
        assert!(!layout.fits([i32::MIN, i32::MAX]));
    }
}

impl DeckPlacement {
    fn fits(&self, at: [i32; 2]) -> bool {
        (0..2).all(|i| at[i].unsigned_abs() <= self.limit[i] as u32)
            && !self.occupied.iter().any(|o| o.intersects(RailFootprint { at, half: self.half }))
    }

    fn suggest(&self) -> Option<[i32; 3]> {
        // Only boundaries of forbidden rectangles and the deck edges
        // change feasibility. In free space prefer the centre of the deck.
        let candidates = |i: usize| {
            let limit = self.limit[i];
            let mut list = vec![0, -limit, limit];
            for o in &self.occupied {
                let d = o.half[i] + self.half[i];
                for v in [o.at[i].saturating_sub(d), o.at[i].saturating_add(d)] {
                    if v.unsigned_abs() <= limit as u32 {
                        list.push(v);
                    }
                }
            }
            list.sort_unstable_by_key(|v| (v.unsigned_abs(), *v));
            list.dedup();
            list
        };
        let xs = candidates(0);
        let zs = candidates(1);
        for x in xs {
            for &z in &zs {
                if self.fits([x, z]) {
                    return Some([x, self.height, z]);
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
enum RailUnitFunding {
    Deposit { store: crate::matter::ContainerId, escrow: Option<crate::matter::ContainerId> },
    TestUnfunded,
}

impl RangeUnit {
    /// Match the exact procedural stock, including parked and destroyed units.
    /// Decimetres account for 200 mm cells on the widest train variants.
    pub(super) fn custom_rail_form(&self) -> Option<(u8, u8)> {
        let dm = |n: u8| usize::from(n) * usize::from(self.body.mm) / 100;
        match self.kind {
            RangeUnitKind::RailDeck | RangeUnitKind::RailLoco => {
                let lanes = ((dm(self.body.vol.nz) + 4) / 40).clamp(1, 8) as u8;
                let slots = if self.kind == RangeUnitKind::RailDeck {
                    (dm(self.body.vol.nx) / 60).clamp(1, 4) as u8
                } else {
                    2
                };
                ((lanes, slots) != (1, 2)).then_some((lanes, slots))
            }
            RangeUnitKind::RailDepot => {
                let lanes = (usize::from(self.body.vol.nz).saturating_sub(16) / 20)
                    .clamp(1, 8) as u8;
                (lanes != 2).then_some((lanes, 1))
            }
            _ => None,
        }
    }

    pub(super) fn custom_rail_body(
        kind: RangeUnitKind, width: u8, slots: u8,
    ) -> Option<voxel::UnitBody> {
        match kind {
            RangeUnitKind::RailDeck if (width, slots) != (1, 2) =>
                Some(voxel::unit::rail_deck(width, slots)),
            RangeUnitKind::RailLoco if width > 1 && slots == 2 =>
                Some(voxel::unit::rail_loco_bank(width)),
            RangeUnitKind::RailDepot if width != 2 && slots == 1 =>
                Some(voxel::unit::rail_depot(width)),
            _ => None,
        }
    }
}

/// Observe only live units, including mounted generators on surviving decks.
/// The rail tick collects these values during its existing mass scan.
#[derive(Default)]
struct RailDrive {
    live_locos: u32,
    has_onboard_power: bool,
}

impl RailDrive {
    fn add_motor(&mut self, car: &TrainCar, u: &RangeUnit) {
        if car.role == CarRole::Locomotive && u.status.engine {
            let count = u32::from(car.side_locos.min(car.lanes_w));
            self.live_locos = self.live_locos.saturating_add(count);
        }
    }

    fn add_plant(&mut self, mu: &RangeUnit) {
        if matches!(
            mu.kind,
            RangeUnitKind::PowerPlantT1
                | RangeUnitKind::PowerPlantT2
                | RangeUnitKind::PowerPlantT3
        ) {
            self.has_onboard_power = true;
        }
    }
}

fn rail_conditions(rails: &RailNetwork, train: &Train) -> (SectionState, Fx) {
    // Determine worst-case section integrity across ALL cars using exact `(ce, car_s)` (`P1-03`).
    let mut cur_state = rails
        .section_state_at(train.edge, train.s)
        .unwrap_or(SectionState::Operational);
    for car in &train.cars {
        if let Some((_, ce, car_s, _, _)) = rails.sample_car_point(train, car.offset_s) {
            if let Some(st) = rails.section_state_at(ce, car_s) {
                if st == SectionState::Broken {
                    cur_state = SectionState::Broken;
                    break;
                } else if st == SectionState::Flooded && cur_state != SectionState::Broken {
                    cur_state = SectionState::Flooded;
                } else if st == SectionState::Damaged
                    && !matches!(cur_state, SectionState::Broken | SectionState::Flooded)
                {
                    cur_state = SectionState::Damaged;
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
    (cur_state, grade_sin)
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

    /// Required and available decimetres for a separate train. Occupancy
    /// can change while building. A targeted order uses its own train's tail.
    pub fn rail_depot_room(&self, id: usize, kind: RangeUnitKind, len_slots: u8) -> Option<(i32, i32)> {
        let role = CarRole::from_kind(kind)?;
        let available = if let Some(r) = &self.rails {
            r.depot_room(r.depots.iter().find(|d| d.unit_id == id)?)?
        } else {
            self.published_rail.as_ref()?.depots.iter().find(|d| d.unit_id == id)?.available_dm?
        };
        let (_, slots, _) = rail_form(role, 1, 1, len_slots);
        Some((car_length(role, slots, self.rail_tuning().deck_slot_len_cells), available))
    }

    /// A known rail constraint on the front order's final tick. A clear
    /// track alone says nothing about the store balance or roster capacity.
    pub fn rail_depot_wait(&self, id: usize) -> Option<super::rail::DepotWait> {
        if let Some(r) = &self.rails {
            return r.depot_wait(r.depots.iter().find(|d| d.unit_id == id)?);
        }
        self.published_rail.as_ref()?.depots.iter().find(|d| d.unit_id == id)?.wait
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

    /// With one train selected, accept a stopped rear on its actual path.
    /// Moving a train from another track requires explicit selection.
    pub fn nearest_rail_partner(&self, lead: u16) -> Option<u16> {
        self.rail_partner_in_selection(lead, &[])
    }

    /// Explicit train IDs restrict shunting to the selected consists.
    /// Only a single selection may search automatically along the trail.
    pub fn rail_partner_in_selection(&self, lead: u16, selected: &[u16]) -> Option<u16> {
        self.rail_coupling_preview(lead, selected).ok()
    }

    /// Other selected train IDs must be distinct and exclude the lead.
    pub fn rail_coupling_preview(
        &self, lead: u16, selected: &[u16],
    ) -> Result<u16, super::rail::RailCouplingIssue> {
        use super::rail::{RailCouplingIssue, Traffic};
        let traffic = match &self.rails {
            Some(net) => Traffic::Live(net),
            None => Traffic::Replica(self.published_rail.as_ref().ok_or(RailCouplingIssue::Lead)?),
        };
        traffic.partner(lead, selected, |head| {
            self.units.get(head).is_some_and(|u| u.status.alive && u.kind != RangeUnitKind::RailBorer)
        })
    }

    fn powered_rail_locos(&self, drive: RailDrive, allied: bool, tuning: &RailTuning) -> u32 {
        let RailDrive { live_locos, has_onboard_power } = drive;
        if live_locos == 0 {
            return 0;
        }
        let loco_power_each = tuning.loco_power_per_tick;
        let has_power_economy = self
            .mining
            .as_ref()
            .is_some_and(|m| m.data().balance.is_some());
        // Check grid power (deduplicated per-island from `economic_power` + `loco_power_per_tick`,
        // requiring `gen > 0`, `P1-14`) or onboard `PowerPlant` for traction!
        let loco_draw = u64::from(live_locos).saturating_mul(loco_power_each);
        let grid_powered = has_onboard_power
            || !has_power_economy
            || match self.economic_power.as_ref() {
                Some((_, slots)) => slots.iter().enumerate().any(|(uid, slot)| {
                    let Some((g, d)) = slot else { return false };
                    uid < self.units.len()
                        && self.units[uid].status.alive
                        && self.allied(uid) == allied
                        && matches!(
                            self.units[uid].kind,
                            RangeUnitKind::Base
                                | RangeUnitKind::PowerPlantT1
                                | RangeUnitKind::PowerPlantT2
                                | RangeUnitKind::PowerPlantT3
                                | RangeUnitKind::RailDepot
                        )
                        && *g > 0
                        && *g >= d.saturating_add(loco_draw)
                }),
                None => self.units.iter().enumerate().any(|(uid, u)| {
                    u.status.alive
                        && self.allied(uid) == allied
                        && matches!(
                            u.kind,
                            RangeUnitKind::Base
                                | RangeUnitKind::PowerPlantT1
                                | RangeUnitKind::PowerPlantT2
                                | RangeUnitKind::PowerPlantT3
                        )
                }),
            };
        if grid_powered { live_locos } else { 0 }
    }

    /// Would a positive speed order start this stationary train in its present
    /// direction? A rolling consist can coast, and a downhill wagon can start
    /// without an engine. Never use this hint to reject a dispatch or a reversal.
    pub fn rail_traction_issue(&self, train: u16) -> Option<RailTractionIssue> {
        let Some(rails) = &self.rails else {
            let view = self.published_rail.as_ref()?;
            return view.trains.iter().find(|t| t.id == train)?.traction_issue;
        };
        let t = rails.trains.get(usize::from(train))?.as_ref()?;
        if t.vel != Fx::ZERO
            || !matches!(t.state, TrainState::Idle | TrainState::Moving | TrainState::Bracing)
        {
            return None;
        }
        let (state, grade) = rail_conditions(rails, t);
        if state == SectionState::Broken {
            return None;
        }
        let mut drive = RailDrive::default();
        for car in &t.cars {
            let Some(u) = self.units.get(car.unit_id).filter(|u| u.status.alive) else {
                continue;
            };
            drive.add_motor(car, u);
            for m in &car.mounted {
                if let Some(mu) = self.units.get(m.unit_id).filter(|mu| mu.status.alive) {
                    drive.add_plant(mu);
                }
            }
        }
        let engines = drive.live_locos;
        let powered = self.powered_rail_locos(drive, t.allied, &rails.tuning);
        // Use the latest physical mass. Do not recount every voxel column on publication.
        let next = step_longitudinal_speed(
            Fx::ZERO,
            Fx::from_int(rails.tuning.speed_cap(t.lanes)),
            powered,
            t.total_mass_tons,
            grade,
            state == SectionState::Flooded,
            false,
            &rails.tuning,
        );
        if next > Fx::ZERO {
            None
        } else if engines == 0 {
            Some(if t.cars.iter().any(|c| c.role == CarRole::Locomotive) {
                RailTractionIssue::Engine
            } else {
                RailTractionIssue::NoLoco
            })
        } else if powered == 0 {
            Some(RailTractionIssue::Power)
        } else {
            Some(RailTractionIssue::Insufficient)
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
                .find(|&&(uid, ..)| uid == unit_id)
                .map(|&(_, held, cap, _)| (held, cap))
        })
    }

    /// Return the deck height and occupied anchor points for a placement
    /// order. A loose or fully derailed vehicle cannot receive buildings.
    fn deck_load(&self, id: usize) -> Option<(i32, Vec<super::rail::MountedSlot>)> {
        let deck = self.units.get(id)?;
        if deck.kind != RangeUnitKind::RailDeck || !deck.status.alive {
            return None;
        }
        if let Some(r) = &self.rails {
            let &(tid, ci) = r.unit_to_train.get(&id)?;
            let train = r.trains.get(usize::from(tid))?.as_ref()?;
            if !train.can_transfer(&r.tuning) {
                return None;
            }
            let slots = train.cars.get(ci)?.mounted.iter()
                .map(|m| super::rail::MountedSlot::new(id, m))
                .collect();
            return Some((r.tuning.deck_height_cells, slots));
        }
        let view = self.published_rail.as_ref()?;
        let train = view.trains.iter().find(|t| t.can_transfer && t.car_units.contains(&id))?;
        let slots = train.mounted_slots.iter().copied().filter(|s| s.deck == id).collect();
        Some((view.tuning.deck_height_cells, slots))
    }

    pub fn rail_deck_layout(&self, id: usize) -> Option<(i32, Vec<[i32; 2]>)> {
        let (height, slots) = self.deck_load(id)?;
        Some((height, slots.into_iter().map(|s| s.at).collect()))
    }

    fn rail_placement(&self, id: usize, building: usize, yaw: i32) -> Option<DeckPlacement> {
        let host = self.units.get(id)?;
        let unit = self.units.get(building)?;
        if !unit.status.alive || !unit.kind.mountable_on_deck()
            || self.allied(id) != self.allied(building)
            || self.unit_under_construction(id) || self.unit_under_construction(building)
            || self.consist_of(building).is_some()
        {
            return None;
        }
        let delta = |i: usize| i64::from(unit.motion.pos[i].to_int_trunc())
            - i64::from(host.motion.pos[i].to_int_trunc());
        let reach = i64::from(self.rail_tuning().mount_reach_cells);
        let (dx, dz) = (delta(0), delta(2));
        if delta(1).abs() > 128 || dx.abs() > reach || dz.abs() > reach
            || dx * dx + dz * dz > reach * reach
        {
            return None;
        }
        let (height, slots) = self.deck_load(id)?;
        let deck = RailFootprint::half(host, 0);
        let half = RailFootprint::half(unit, yaw);
        // Mounting brackets allow 2.0 m at the ends and 1.8 m on
        // either side. The anchor must still lie on the platform.
        let limit = [0usize, 1].map(|i| deck[i].min(deck[i] + [20, 18][i] - half[i]));
        if limit.iter().any(|&v| v < 0) {
            return None;
        }
        let mut occupied = Vec::with_capacity(slots.len());
        for slot in slots {
            let other = self.units.get(slot.unit)?;
            occupied.push(RailFootprint {
                at: slot.at,
                half: RailFootprint::half(other, slot.yaw),
            });
        }
        Some(DeckPlacement { height, limit, half, occupied })
    }

    pub fn rail_deck_slot(&self, id: usize, building: usize, yaw: i32) -> Option<[i32; 3]> {
        self.rail_placement(id, building, yaw)?.suggest()
    }

    // A neighbouring wagon has to be parked within hose reach. Its height
    // matters at a bridge. Use the same positions and stop threshold for
    // the producer, its quote and a client looking at the published view.
    fn wagon_in_reach(&self, factory: usize, wagon: usize) -> bool {
        let Some(unit) = self.units.get(wagon).filter(|u| u.status.alive) else {
            return false;
        };
        let a = self.units[factory].motion.pos;
        let b = unit.motion.pos;
        let r = i64::from(self.rail_tuning().factory_onboard_supply_reach_cells);
        let mut d2 = 0;
        for i in 0..3 {
            let d = i64::from(a[i].to_int_trunc()) - i64::from(b[i].to_int_trunc());
            if d.abs() > r {
                return false;
            }
            d2 += d * d;
        }
        d2 <= r * r
    }

    /// A mounted line loses all feeds during the fall. After settling,
    /// the train is removed from the mount index and normal ground rules
    /// take over. The published frame can retain its former cargo list.
    pub(crate) fn rail_factory_disabled(&self, id: usize) -> bool {
        if let Some(r) = &self.rails {
            let Some(&(tid, ..)) = r.mounted_to_car.get(&id) else { return false };
            return r.trains.get(usize::from(tid)).and_then(Option::as_ref)
                .is_none_or(|t| matches!(t.state, TrainState::Derailing | TrainState::DerailSettled));
        }
        self.published_rail.as_ref().is_some_and(|view| {
            view.trains.iter().any(|t| t.state == TrainState::Derailing
                && t.mounted_units.iter().any(|&(uid, _)| uid == id))
        })
    }

    /// Keep the host first, followed by neighbouring trains in slot order.
    /// The ledger itself is debited when each line runs, never at quote time.
    pub(crate) fn rail_factory_containers(&self, id: usize) -> Option<Vec<crate::matter::ContainerId>> {
        let r = self.rails.as_ref()?;
        let &(tid, _, _, _) = r.mounted_to_car.get(&id)?;
        let host = r.trains.get(usize::from(tid))?.as_ref()?;
        let mut ids: Vec<_> = host.cars.iter()
            .filter(|c| self.units.get(c.unit_id).is_some_and(|u| u.status.alive))
            .filter_map(|c| c.cargo)
            .collect();
        for (i, slot) in r.trains.iter().enumerate() {
            let Some(other) = slot else { continue };
            if i == usize::from(tid) || other.allied != host.allied || !other.can_transfer(&r.tuning) {
                continue;
            }
            for car in &other.cars {
                if let Some(cid) = car.cargo {
                    if self.wagon_in_reach(id, car.unit_id) && !ids.contains(&cid) {
                        ids.push(cid);
                    }
                }
            }
        }
        Some(ids)
    }

    /// Some(0) is an empty consist. None is a producer on the ground.
    pub(crate) fn rail_factory_cargo(&self, id: usize) -> Option<u64> {
        if self.rails.is_some() {
            return Some(self.rail_factory_containers(id)?.into_iter()
                .filter_map(|cid| self.raw_container_preview(cid).map(|p| p.0))
                .fold(0, u64::saturating_add));
        }
        let view = self.published_rail.as_ref()?;
        let host = view.trains.iter().find(|t| {
            t.state != TrainState::DerailSettled && t.mounted_units.iter().any(|&(uid, _)| uid == id)
        })?;
        Some(view.wagon_cargo.iter()
            .filter(|&(uid, ..)| {
                if host.car_units.contains(uid) {
                    return self.units.get(*uid).is_some_and(|u| u.status.alive);
                }
                self.wagon_in_reach(id, *uid) && view.trains.iter().any(|t| {
                    t.allied == host.allied && t.can_transfer && t.car_units.contains(uid)
                })
            })
            .map(|&(_, _, _, refined)| refined)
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
                if let Some((edge, s)) = r.register_depot(unit_id, pos, lanes, allied) {
                    // Auto-align drive-through portal heading to the track tangent (`P1-16`).
                    if let Some(cs) = r.sample_edge_center(edge, s) {
                        let head = fx::rail::heading_from_tangent(cs.tangent, 1);
                        let u_mut = &mut self.units[unit_id];
                        u_mut.motion.drive.head = head;
                        u_mut.update_pose(head);
                    }
                    true
                } else {
                    false
                }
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
                    if let Some((edge, s)) = r.register_loader(
                        unit_id,
                        pos,
                        allied,
                        mode,
                        &mut self.matter.economy.ledger,
                    ) {
                        if let Some(cs) = r.sample_edge_center(edge, s) {
                            let head = fx::rail::heading_from_tangent(cs.tangent, 1);
                            let u_mut = &mut self.units[unit_id];
                            u_mut.motion.drive.head = head;
                            u_mut.update_pose(head);
                        }
                        true
                    } else {
                        false
                    }
                };
                self.rails = Some(r);
                ok
            }
            _ => false,
        }
    }

    /// Construct any authored `layout.rails` lines, crossings, and starting train
    /// consists on scene initialization and auto-register pre-placed `RailDepot`/`RailLoader`.
    pub(crate) fn init_layout_rails(&mut self) -> Result<(), String> {
        let (lines, crossings, trains) = match self.layout.as_ref() {
            Some(l) if !l.rails.is_empty() => (
                l.rails.clone(), l.rail_crossings.clone(), l.rail_trains.clone(),
            ),
            Some(l) if !l.rail_crossings.is_empty() || !l.rail_trains.is_empty() => {
                return Err("rail crossings or trains require a track".into());
            }
            _ => return Ok(()),
        };
        let mut net = RailNetwork::new(RailTuning::stock());
        for (index, line) in lines.iter().enumerate() {
            net.add_track_line(
                &mut self.world,
                &mut self.dynamic_spans,
                &line.waypoints,
                line.lanes,
                line.allied,
                line.prebuilt,
            ).map_err(|why| format!("rail line {index}: {why}"))?;
        }
        while self.world.has_pending_edits() {
            self.world.flush();
        }

        // Authored stations must be on the edge. The interactive tools
        // may clamp a pointer to a rail end. Doing so here would hide a
        // broken reference after inserting, removing or reordering lines.
        let station = |edge: u16, at: i32| {
            net.edges.get(usize::from(edge)).and_then(Option::as_ref)
                .map(|e| e.total_len.to_int_trunc()).filter(|&end| (0..=end).contains(&at))
        };
        for (index, tr) in trains.iter().enumerate() {
            let layout = self.layout.as_ref().expect("authored train layout");
            tr.validate(&layout.units).map_err(|why| format!("rail train {index}: {why}"))?;
            let Some(end) = station(tr.edge, tr.s) else {
                return Err(format!("rail train {index}: station outside track"));
            };
            // A newly authored consist has no trail of previously traversed
            // edges. Its tail must fit on this edge before we place any cars.
            let room = if tr.dir > 0 { tr.s } else { end - tr.s };
            let mut length = 0;
            for (i, &(kind, width, slots)) in tr.cars.iter().enumerate() {
                let role = CarRole::from_kind(kind)
                    .ok_or_else(|| format!("rail train {index}: invalid car {i}"))?;
                let (_, slots, _) = rail_form(role, tr.lanes, width, slots);
                if i > 0 {
                    length += net.tuning.coupler_gap_cells;
                }
                length += car_length(role, slots, net.tuning.deck_slot_len_cells);
            }
            if length > room {
                return Err(format!(
                    "rail train {index}: tail outside track (need {length} cells, have {room})"
                ));
            }
        }
        for (index, cr) in crossings.iter().enumerate() {
            if station(cr.edge, cr.s).is_none() {
                return Err(format!("rail crossing {index}: station outside track"));
            }
        }
        for (index, cr) in crossings.iter().enumerate() {
            net.add_crossing(cr.edge, Fx::from_int(cr.s))
                .ok_or_else(|| format!("rail crossing {index}: cannot add crossing"))?;
        }
        self.rails = Some(net);
        for uid in 0..self.units.len() {
            if matches!(self.units[uid].kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader) {
                // A disconnected facility can acquire track during play.
                let _ = self.try_register_rail_structure(uid);
            }
        }
        for (index, tr) in trains.iter().enumerate() {
            let tid = self.spawn_rail_train_at(
                tr.allied, tr.lanes, tr.edge, Fx::from_int(tr.s), tr.dir, &tr.cars,
            ).map_err(|why| format!("rail train {index}: {why}"))?;
            for m in &tr.mounts {
                let deck_uid = self
                    .rails
                    .as_ref()
                    .and_then(|r| r.trains.get(usize::from(tid)).and_then(|t| t.as_ref()))
                    .and_then(|t| t.cars.get(m.car_index))
                    .map(|c| c.unit_id)
                    .ok_or_else(|| format!("rail train {index}: missing car {}", m.car_index))?;
                self.mount_unit_on_rail_deck(deck_uid, m.unit_index, m.offset, m.yaw)
                    .map_err(|why| format!("rail train {index}, mount {}: {why}", m.unit_index))?;
            }
            self.recompute_train_mass_tons(tid);
            self.sync_train_poses_only(tid);
        }
        Ok(())
    }

    /// Conserved breach of a destroyed raw-ore `RailWagon`/`RailLoader` container (`P2-6`):
    /// sinks the configured `breach_loss` share to `Sink::ContainerBreach`, refines any
    /// salvageable remainder into the side store via `refine_at_dock` (preserving `MaterialMix`
    /// and tailings), sinks any unstored overflow to `Sink::ContainerBreach`, clears mix,
    /// and retires the empty container.
    fn breach_rail_raw_container(
        &mut self,
        cid: crate::matter::ContainerId,
        allied: bool,
        actor_unit: usize,
    ) -> bool {
        let held = self.matter.economy.ledger.held(cid);
        if held > 0 {
            let loss = self
                .mining
                .as_ref()
                .and_then(|m| m.reclaim())
                .map_or(held, |rc| rc.breach_loss(held));
            if loss > 0 {
                self.matter
                    .economy
                    .ledger
                    .sink(cid, loss, Sink::ContainerBreach);
                if let Some(m) = self.mining.as_mut() {
                    let rem_after = self.matter.economy.ledger.held(cid);
                    m.regions.clamp_mix_to_held(cid, rem_after);
                }
            }
            let rem = self.matter.economy.ledger.held(cid);
            if rem > 0 {
                let side_stores = self.rail_side_stores();
                let store_opt = side_stores[usize::from(!allied)];
                let bank_opt = self.mining.as_ref().and_then(|m| m.data().bank);
                if let Some(store_id) = store_opt {
                    if let (Some(m), Some(bank)) = (self.mining.as_mut(), bank_opt) {
                        let econ_data = m.data().clone();
                        let _ = m.regions.refine_at_dock(
                            &mut self.matter.economy.ledger,
                            &econ_data,
                            bank,
                            cid,
                            store_id,
                            actor_unit as u16,
                            rem,
                        );
                    } else {
                        let (refine_num, refine_den) =
                            bank_opt.map_or((4u64, 5u64), |b| (b.refine_num, b.refine_den));
                        let refined = rem.saturating_mul(refine_num) / refine_den.max(1);
                        let tailings = rem.saturating_sub(refined);
                        let room = self.matter.economy.ledger.room(store_id);
                        let moved = self
                            .matter
                            .economy
                            .ledger
                            .transfer(cid, store_id, refined.min(room));
                        if moved > 0 && tailings > 0 {
                            let tail = tailings.min(self.matter.economy.ledger.held(cid));
                            self.matter
                                .economy
                                .ledger
                                .sink(cid, tail, Sink::RefiningLoss);
                        }
                    }
                }
                let leftover = self.matter.economy.ledger.held(cid);
                if leftover > 0 {
                    self.matter
                        .economy
                        .ledger
                        .sink(cid, leftover, Sink::ContainerBreach);
                }
            }
        }
        if let Some(m) = self.mining.as_mut() {
            m.regions.clamp_mix_to_held(cid, 0);
        }
        self.matter.economy.ledger.retire_empty(cid)
    }

    /// Terrain columns are persistent inputs to the next rubble refresh.
    pub(crate) fn invalidate_rail_from_changes(&mut self, changed: &nav::vehicle::Changed) {
        let Some(r) = &self.rails else { return };
        if changed.is_empty() {
            return;
        }
        let cs = CS as u32;
        let mut dirty_chunks = BTreeSet::new();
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
                // A single index key selects the section. invalidate_chunks
                // then walks every lane over [s0, s1]. Deposits from later
                // body landings reach this branch via world_changed.
                dirty_chunks.insert(cmin);
            }
        }
        self.recheck_rail_chunks(&dirty_chunks);
    }

    /// These event lists are transient. Consume them before the snapshot boundary.
    pub(super) fn invalidate_rail_contacts(&mut self) {
        if self.rails.is_none()
            || (self.water.wet_changed.is_empty() && self.bodies.spawned.is_empty())
        {
            return;
        }
        let cs = CS as u32;
        let mut dirty_chunks = BTreeSet::new();
        for &p in &self.water.wet_changed {
            dirty_chunks.insert([p[0] / cs, p[1] / cs, p[2] / cs]);
        }
        // Mark the full chunk AABB of every freshly detached body (`NEW-P1-2`)
        // so wide collapsed bridge slabs invalidate every overlapping rail section.
        for &bid in &self.bodies.spawned {
            if let Some(b) = self.bodies.list.iter().find(|b| b.id == bid) {
                let max_vy = b
                    .voxels
                    .iter()
                    .fold(0i64, |acc, v| acc.max(i64::from(v.y)));
                let x0 = b.ox.max(0) as u32 / cs;
                let y0 = b.oy.max(0) as u32 / cs;
                let z0 = b.oz.max(0) as u32 / cs;
                let x1 = (b.ox + i64::from(b.sx)).max(0) as u32 / cs;
                let y1 = (b.oy + max_vy).max(0) as u32 / cs;
                let z1 = (b.oz + i64::from(b.sz)).max(0) as u32 / cs;
                for cy in y0..=y1 {
                    for cz in z0..=z1 {
                        for cx in x0..=x1 {
                            dirty_chunks.insert([cx, cy, cz]);
                        }
                    }
                }
            }
        }
        self.recheck_rail_chunks(&dirty_chunks);
    }

    fn recheck_rail_chunks(&mut self, dirty_chunks: &BTreeSet<[u32; 3]>) {
        if dirty_chunks.is_empty() {
            return;
        }
        let mut rails = self.rails.take().unwrap();
        let size = self.size;
        let water_ref = &self.water;
        rails.invalidate_chunks(&self.world, dirty_chunks, |x, y0, z| {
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
            // Overflow-safe integer normalization (`P0-01`: avoids `Fx::mul` + `Fx::add` overflow
            // at `|dx|, |dz| >= 182` cells on large maps).
            let dx_i = i64::from(dest[0]) - i64::from(u.motion.pos[0].to_int_trunc());
            let dz_i = i64::from(dest[1]) - i64::from(u.motion.pos[2].to_int_trunc());
            let len_sq = u128::from((dx_i.saturating_mul(dx_i)).saturating_add(dz_i.saturating_mul(dz_i)) as u64);
            if len_sq > 4 {
                let len_i = isqrt_u128(len_sq).clamp(1, u128::from(i32::MAX as u32)) as i32;
                let dx_c = dx_i.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                let dz_c = dz_i.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                let fwd_d = [Fx::from_ratio(dx_c, len_i), Fx::from_ratio(dz_c, len_i)];
                if r.crossing_speed_limit(u.motion.pos, fwd_d, radius, brake, Fx::from_int(1))
                    == Fx::ZERO
                {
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

    /// Rebind sparse 2-layer `underpass_ref` after `restore_inner` WITHOUT
    /// clearing restored active `Hunt` sweep cursors (`P0-03`).
    pub(crate) fn install_all_underpass_refs(&mut self) {
        let Some(r) = &self.rails else { return };
        for (id, unit) in self.units.iter_mut().enumerate() {
            let value = passage_ref(r, Some(id), unit, None);
            unit.motion.install_underpass_ref(value);
        }
        if self.physical_gun() {
            let value = passage_ref(r, None, &self.gun, None);
            self.gun.motion.install_underpass_ref(value);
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

    fn rail_car_mass_tons(car: &TrainCar, body: &voxel::UnitBody) -> u32 {
        let motors = if car.role == CarRole::Locomotive { car.lanes_w } else { 1 };
        Self::rail_body_mass_tons(body, 40, 260 * u32::from(motors.max(1)))
    }

    /// Restore each shaped hull once, including a detached car with damage.
    /// The first rail format stored shapes only in the live consist.
    pub(crate) fn restore_rail_templates(
        &mut self,
        saved: &super::rail::SavedRailEnvelope,
    ) -> Option<()> {
        let mut shapes = std::collections::BTreeMap::new();
        for &(uid, width, slots) in &saved.custom_bodies {
            if shapes.insert(uid, (width, slots)).is_some() {
                return None;
            }
        }
        for train in saved.network.trains.iter().flatten() {
            for car in &train.cars {
                let profile = match car.role {
                    CarRole::FlatDeck => (car.lanes_w, car.len_slots),
                    CarRole::Locomotive => (car.lanes_w, 2),
                    _ => continue,
                };
                if CarRole::from_kind(self.units.get(car.unit_id)?.kind)? != car.role {
                    return None;
                }
                if let Some(record) = shapes.get(&car.unit_id) {
                    if *record != profile {
                        return None;
                    }
                } else if profile != (1, 2) {
                    shapes.insert(car.unit_id, profile);
                }
            }
        }
        for (uid, (width, slots)) in shapes {
            let unit = self.units.get(uid)?;
            let (kind, at, allied) = (unit.kind, unit.at, self.allied(uid));
            let hull = RangeUnit::custom_rail_body(kind, width, slots)?;
            self.apply_custom_rail_body(uid, kind, at, allied, hull);
        }
        Some(())
    }

    /// Early orders only carried the remaining number of ticks. Their cost
    /// and duration come from the restored scenario and the physical form.
    pub(crate) fn restore_depot_orders(
        &self,
        network: &mut RailNetwork,
    ) -> Option<()> {
        for depot in &mut network.depots {
            for order in &mut depot.queue {
                let role = CarRole::from_kind(order.kind)?;
                let (width, slots, _) = rail_form(
                    role, depot.lanes, order.lanes_w, order.len_slots,
                );
                let price = self.matter.rail_car_matter(order.kind, width, slots);
                if order.cost_iu == 0 {
                    order.cost_iu = price;
                    order.total_ticks = DepotOrder::build_ticks(
                        order.kind, self.mining.as_ref().map(|m| m.data()),
                    ).max(order.ticks_left);
                    order.lanes_w = width;
                    order.len_slots = slots;
                } else if order.cost_iu != price || (order.lanes_w, order.len_slots) != (width,slots) {
                    return None;
                }
            }
        }
        Some(())
    }


    /// Shared helper to install a custom `RailDeck`/`RailDepot` voxel body on
    /// slot `id` while synchronizing linked parts, course, walking ML override,
    /// battle heading, motion defaults, and matter body tables (`P1-06`, `NEW-P0-2`).
    pub(crate) fn apply_custom_rail_body(
        &mut self,
        id: usize,
        kind: RangeUnitKind,
        at: [i32; 3],
        allied: bool,
        body: voxel::UnitBody,
    ) {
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
        if id < self.motion_defaults.len() {
            self.motion_defaults[id] = super::motion_tuning::values(&u.motion);
        }
        self.matter.replace_body_tables(id, &u);
        self.units[id] = u;
    }

    /// Persist custom templates in roster order, including retired cars.
    pub(crate) fn custom_rail_body_records(&self) -> Vec<(usize, u8, u8)> {
        self.units.iter().enumerate().filter_map(|(id,u)| {
            u.custom_rail_form().map(|(width, slots)| (id,width,slots))
        }).collect()
    }

    fn collapse_mounted_building(&mut self, uid: usize) {
        let Some(u) = self.units.get_mut(uid) else {
            return;
        };
        if u.status.alive {
            let root_before = u.removed.len();
            let seg_before = u.seg_removed.len();
            let (nx, ny, nz) = (
                usize::from(u.body.vol.nx),
                usize::from(u.body.vol.ny),
                usize::from(u.body.vol.nz),
            );
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        if u.body.vol.get(x, y, z) && u.body.part_at(x, y, z) == voxel::Part::Core {
                            let key = [x as u8, y as u8, z as u8];
                            if u.body.remove(x, y, z) {
                                u.removed.push(key);
                                u.dents.remove(&key);
                                u.revision += 1;
                            }
                        }
                    }
                }
            }
            u.refresh_damage(uid);
            // Ground the wreck so destroyed mounted turrets/factories don't hover in midair (`P2-8`).
            let px = u.motion.pos[0].to_int_trunc();
            let py = u.motion.pos[1].to_int_trunc();
            let pz = u.motion.pos[2].to_int_trunc();
            let floor_y = if px >= 0
                && pz >= 0
                && px < self.size[0] as i32
                && pz < self.size[2] as i32
                && py > 4
            {
                self.world
                    .lower_floor_clearance(
                        px as u32,
                        pz as u32,
                        16,
                        py as u32,
                        4,
                        py as u32,
                        &self.navigation.fell.materials,
                    )
                    .map_or_else(|| motion::floor(&self.world, px, pz), |(fy, _, _)| fy as i32)
            } else {
                motion::floor(&self.world, px, pz)
            };
            let fy_fx = Fx::from_int(floor_y);
            let ride_clear = crate::ride::ride_of(&u.motion.chassis).clearance;
            u.motion.pos[1] = fy_fx;
            u.motion.hull.y = fy_fx.add(ride_clear);
            u.motion.hull.vy = Fx::ZERO;
            u.at = u.motion.pos.map(Fx::to_int_trunc);
            let yaw = u.motion.drive.head;
            u.update_pose(yaw);
            self.matter
                .annihilate_removed(uid, &self.units[uid], root_before, seg_before);
        }
        for sh in &mut self.shields {
            if sh.owner_unit == Some(uid) {
                sh.charge = 0;
                sh.down = self.shield_tuning.overload_ticks;
            }
        }
    }

    /// Append a custom-body rail car unit into `BlastRange` while keeping every
    /// ledger container, actor slot, and snapshot invariant balanced.
    /// A deposit retains the partial balance until an eligible consist
    /// and free position have passed all delivery checks.
    /// - `TestUnfunded`: only for test helpers / sandbox fixtures without live production (`P0-06`).
    fn spawn_rail_unit_internal(
        &mut self,
        kind: RangeUnitKind,
        allied: bool,
        at: [i32; 3],
        lanes_w: u8,
        len_slots: u8,
        funding: RailUnitFunding,
    ) -> Result<usize, &'static str> {
        if self.occupied_unit_slots() >= MAX_RANGE_UNITS {
            return Err("unit roster full");
        }
        let custom_body = match kind {
            RangeUnitKind::RailDeck if lanes_w != 1 || len_slots != 2 => {
                Some(voxel::unit::rail_deck(lanes_w, len_slots))
            }
            RangeUnitKind::RailLoco if lanes_w > 1 => Some(voxel::unit::rail_loco_bank(lanes_w)),
            RangeUnitKind::RailDepot if lanes_w != 2 => Some(voxel::unit::rail_depot(lanes_w)),
            _ => None,
        };
        let probe = match &custom_body {
            Some(body) => RangeUnit::with_body(kind, at, body.clone()),
            None => RangeUnit::of_kind(kind, at),
        };
        let cost = self.matter.template_matter(&probe);
        let body_cid = match funding {
            RailUnitFunding::Deposit { store, escrow } => {
                let ledger = &mut self.matter.economy.ledger;
                let held = match escrow {
                    Some(cid) => ledger.try_get(cid)
                        .filter(|c| c.kind == MatterKind::Body && c.alive && c.cap == cost)
                        .ok_or("invalid deposit for rail body")?.held,
                    None => 0,
                };
                let missing = cost.checked_sub(held).ok_or("rail body was overfunded")?;
                if ledger.held(store) < missing {
                    return Err("insufficient matter in side store");
                }
                let cid = escrow.unwrap_or_else(|| ledger.create(MatterKind::Body, 0, cost));
                let moved = ledger.transfer(store, cid, missing);
                debug_assert_eq!(moved, missing);
                cid
            }
            RailUnitFunding::TestUnfunded => self
                .matter
                .economy
                .ledger
                .create(MatterKind::Body, cost, cost),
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
            self.apply_custom_rail_body(id, kind, at, allied, body);
        }
        Ok(id)
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_rail_car(
        &mut self,
        kind: RangeUnitKind,
        allied: bool,
        at: [i32; 3],
        lanes_w: u8,
        len_slots: u8,
        side_locos: u8,
        wagon_cap: u64,
        slot_len: i32,
        funding: RailUnitFunding,
    ) -> Result<TrainCar, &'static str> {
        let role = CarRole::from_kind(kind).ok_or("not a rolling-stock kind")?;
        let length_cells = car_length(role, len_slots, slot_len);
        let uid = self.spawn_rail_unit_internal(kind, allied, at, lanes_w, len_slots, funding)?;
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
        Ok(TrainCar {
            unit_id: uid,
            role,
            length_cells,
            side_locos,
            lanes_w,
            len_slots,
            offset_s: Fx::ZERO,
            cargo,
            mounted: Vec::new(),
        })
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
        self.spawn_rail_train_funded(
            allied,
            lanes,
            edge_id,
            s,
            dir,
            specs,
            RailUnitFunding::TestUnfunded,
            None,
        )
    }

    pub(super) fn spawn_free_car(
        &mut self, kind: RangeUnitKind, allied: bool, edge: u16, nose: Fx, dir: i8, lane: u8,
    ) -> Result<u16, &'static str> {
        self.spawn_rail_train_funded(
            allied, 1, edge, nose, dir, &[(kind, 1, 2)],
            RailUnitFunding::TestUnfunded, Some(lane),
        )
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
        funding: RailUnitFunding,
        requested_lane: Option<u8>,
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
            if edge.spawn_lane(lanes, requested_lane).is_none() {
                return Err("track lanes occupied");
            }
            if r.available_train_id().is_none() {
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
        if matches!(funding, RailUnitFunding::Deposit { .. }) && specs.len() != 1 {
            return Err("a deposit funds one car");
        }

        let mut cars = Vec::with_capacity(specs.len());
        for &(kind, param_a, param_b) in specs {
            let role = CarRole::from_kind(kind).unwrap();
            let (lanes_w, len_slots, side_locos) = rail_form(role, lanes, param_a, param_b);
            cars.push(self.assemble_rail_car(
                kind, allied, sample_pos, lanes_w, len_slots, side_locos,
                wagon_cap, slot_len, funding,
            )?);
        }

        let tid = self
            .ensure_rails()
            .spawn_train_on(allied, lanes, edge_id, s, dir, cars, requested_lane)?;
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
                    mass_tons = mass_tons.saturating_add(Self::rail_car_mass_tons(car, &u.body));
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
        let Some(r) = self.rails.as_ref() else {
            return Err("no rail network on this map");
        };
        let layout = self.rail_placement(deck_unit, building_unit, yaw)
            .ok_or("requires compatible allied building and nearby stationary platform")?;
        if !layout.fits([offset[0], offset[2]]) {
            return Err("unsupported or occupied footprint on RailDeck");
        }
        let building_kind = self.units[building_unit].kind;
        let tid = r.consist_of(deck_unit).ok_or("uncoupled deck")?;
        let limits = &r.tuning;
        let deck_h = layout.height;
        let shield_radius = match building_kind {
            RangeUnitKind::KupelT4 => Some(limits.kupel_radius_cells),
            RangeUnitKind::PryahaT4 => Some(limits.pryaha_radius_cells),
            _ => None,
        };
        let y_off = if offset[1] == 0 { deck_h } else { offset[1] };
        if y_off < deck_h || y_off > deck_h + 8 {
            return Err("mount vertical offset out of deck bounds");
        }
        let local_offset = [
            Fx::from_int(offset[0]),
            Fx::from_int(y_off),
            Fx::from_int(offset[2]),
        ];
        self.rails
            .as_mut()
            .unwrap()
            .mount_building(deck_unit, building_unit, local_offset, fx::angle::norm(yaw))?;
        self.recompute_train_mass_tons(tid);
        self.sync_train_poses_only(tid);
        // Mounting a shield-generator module (`KupelT4`/`PryahaT4`) onto a `RailDeck`
        // automatically activates its moving one-way faction `RangeShield` dome!
        if let Some(rad) = shield_radius {
            if !self.shields.iter().any(|s| s.owner_unit == Some(building_unit)) {
                let _ = self.spawn_unit_owned_shield(building_unit, rad);
            }
        }
        Ok(())
    }

    /// Unmount a building `building_unit` from its stopped host `RailDeck` onto clear
    /// ground beside the track (`P1-16`).
    pub fn unmount_unit_from_rail_deck(&mut self, building_unit: usize) -> Result<(), &'static str> {
        let (tid, deck_uid, deck_pos, deck_right, deck_half_z) = {
            let r = self.rails.as_ref().ok_or("no rail network")?;
            let &(tid, ci, _, _) = r
                .mounted_to_car
                .get(&building_unit)
                .ok_or("building is not mounted on a rail deck")?;
            let t = r
                .trains
                .get(usize::from(tid))
                .and_then(|o| o.as_ref())
                .ok_or("host train missing")?;
            if !t.can_transfer(&r.tuning) {
                return Err("train must stop before unmounting buildings");
            }
            let car = t.cars.get(ci).ok_or("host car missing")?;
            let du = self.units.get(car.unit_id).ok_or("deck unit missing")?;
            let hz = (i32::from(du.body.vol.nz) * i32::from(du.body.mm) / 200).max(16);
            (tid, car.unit_id, du.motion.pos, [du.pose.z.x, du.pose.z.z], hz)
        };
        let b = self.units.get(building_unit).ok_or("unknown building")?;
        if !b.status.alive {
            return Err("cannot unmount destroyed building");
        }
        let b_half_x = (i32::from(b.body.vol.nx) * i32::from(b.body.mm) / 200).max(10);
        let b_half_z = (i32::from(b.body.vol.nz) * i32::from(b.body.mm) / 200).max(10);
        let rad = b_half_x.max(b_half_z);
        let lat_dist = Fx::from_int(deck_half_z + rad + 18);
        let mut chosen: Option<[i32; 3]> = None;
        for sign in [Fx::ONE, Fx::ONE.neg()] {
            let px = deck_pos[0].add(deck_right[0].mul(lat_dist).mul(sign)).to_int_trunc();
            let pz = deck_pos[2].add(deck_right[1].mul(lat_dist).mul(sign)).to_int_trunc();
            if px < 16 || pz < 16 || px >= self.size[0] as i32 - 16 || pz >= self.size[2] as i32 - 16 {
                continue;
            }
            let fy = motion::floor(&self.world, px, pz);
            if fy <= 1 || fy >= self.size[1] as i32 - 24 {
                continue;
            }
            if self.water.has_free_water()
                && self.water.amount([px as u32, (fy + 2) as u32, pz as u32]) > 0
            {
                continue;
            }
            let blocked = self.units.iter().enumerate().any(|(oid, ou)| {
                oid != building_unit
                    && oid != deck_uid
                    && ou.status.alive
                    && {
                        let ox = i64::from(ou.motion.pos[0].to_int_trunc() - px);
                        let oz = i64::from(ou.motion.pos[2].to_int_trunc() - pz);
                        let min_d = i64::from(rad + 24);
                        ox * ox + oz * oz < min_d * min_d
                    }
            });
            if !blocked {
                chosen = Some([px, fy, pz]);
                break;
            }
        }
        let drop_pos = chosen.ok_or("no unobstructed ground beside RailDeck to unmount")?;
        let _ = self
            .rails
            .as_mut()
            .unwrap()
            .unmount_building(building_unit)
            .ok_or("unmount failed")?;
        if let Some(mu) = self.units.get_mut(building_unit) {
            let ride_clear = crate::ride::ride_of(&mu.motion.chassis).clearance;
            mu.motion.pos = drop_pos.map(Fx::from_int);
            mu.motion.hull.y = Fx::from_int(drop_pos[1]).add(ride_clear);
            mu.motion.hull.vy = Fx::ZERO;
            mu.motion.hull.up = phys::V3::new(Fx::ZERO, Fx::ONE, Fx::ZERO);
            mu.at = drop_pos;
            let yaw = mu.motion.drive.head;
            mu.update_pose(yaw);
        }
        self.recompute_train_mass_tons(tid);
        Ok(())
    }

    /// Synchronize a single train's car & mounted building 3D poses immediately
    /// without advancing `s` (used right after spawn or mount).
    /// Strictly skips dead wrecks (`NEW-P0-1`).
    fn sync_train_poses_only(&mut self, tid: u16) {
        let Some(r) = self.rails.as_ref() else { return };
        let Some(Some(t)) = r.trains.get(usize::from(tid)) else {
            return;
        };
        let bogie_inset = r.tuning.bogie_inset_cells;
        let mut updates: Vec<(usize, Frame, [Fx; 3], i32)> = Vec::new();
        let mut mount_updates: Vec<(usize, [Fx; 3], i32, [Fx; 3], phys::V3)> = Vec::new();
        for car in &t.cars {
            let Some(u) = self.units.get(car.unit_id) else {
                continue;
            };
            if !u.status.alive {
                continue;
            }
            let (s_f, s_r) = car_bogie_offsets(car.offset_s, car.length_cells, bogie_inset);
            let Some((front, _, _, _, _)) = r.sample_car_point(t, s_f) else {
                continue;
            };
            let Some((rear, _, _, _, _)) = r.sample_car_point(t, s_r) else {
                continue;
            };
            let (frame, center, head) = RailNetwork::frame_from_bogies(&u.body, &front, &rear);
            updates.push((car.unit_id, frame, center, head));
            for m in &car.mounted {
                if !self.units.get(m.unit_id).is_some_and(|mu| mu.status.alive) {
                    continue;
                }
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
            if !u.status.alive {
                continue;
            }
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
                if !mu.status.alive {
                    continue;
                }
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
        let mut need_unit_map_rebuild = false;

        // 1. Step every live train consist in deterministic ascending ID order.
        for tid in 0..rails.trains.len() {
            let Some(mut train) = rails.trains[tid].take() else {
                continue;
            };
            if train.state == TrainState::DerailSettled {
                // Settled derailed ore wagons breach cargo when destroyed and retire empty containers.
                let mut any_alive = false;
                for car in &mut train.cars {
                    let car_alive = self.units.get(car.unit_id).is_some_and(|u| u.status.alive);
                    if car_alive {
                        any_alive = true;
                    } else if let Some(cid) = car.cargo {
                        if self.breach_rail_raw_container(cid, train.allied, car.unit_id) {
                            car.cargo = None;
                        }
                    }
                }
                if any_alive {
                    rails.trains[tid] = Some(train);
                } else {
                    rails.release_train_everywhere(train.id);
                    need_unit_map_rebuild = true;
                }
                continue;
            }

            // Recompute live cars, locomotives, total mass, onboard power, and heavy artillery brace.
            let mut live_cars = 0u32;
            let mut mass_tons = 0u32;
            let mut drive = RailDrive::default();
            let mut has_heavy_artillery = false;
            let mut has_live_borer = false;

            for car in &mut train.cars {
                let car_alive = self.units.get(car.unit_id).is_some_and(|u| u.status.alive);
                if car_alive {
                    live_cars += 1;
                    let u = &self.units[car.unit_id];
                    let hull_tons = Self::rail_car_mass_tons(car, &u.body);
                    mass_tons = mass_tons.saturating_add(hull_tons);
                    drive.add_motor(car, u);
                    if car.role == CarRole::TunnelBorer && u.status.engine {
                        has_live_borer = true;
                    }
                } else if let Some(cid) = car.cargo {
                    // Dead ore wagon breaches its cargo with configured `breach_loss` (`P2-6`).
                    if self.breach_rail_raw_container(cid, train.allied, car.unit_id) {
                        car.cargo = None;
                    }
                }
                if let Some(cid) = car.cargo {
                    let cargo_tons = (self.matter.economy.ledger.held(cid) / 4_000_000) as u32;
                    mass_tons = mass_tons.saturating_add(cargo_tons);
                }
                // Canonically collapse mounted buildings & drop their shields if their host deck died (`P0-02`)!
                if !car_alive && !car.mounted.is_empty() {
                    let doomed: Vec<usize> = car.mounted.drain(..).map(|m| m.unit_id).collect();
                    for muid in doomed {
                        self.collapse_mounted_building(muid);
                    }
                    need_unit_map_rebuild = true;
                }
                for m in &car.mounted {
                    if let Some(mu) = self.units.get(m.unit_id) {
                        if mu.status.alive {
                            mass_tons = mass_tons.saturating_add(Self::rail_body_mass_tons(&mu.body, 15, 160));
                            drive.add_plant(mu);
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

            // Retire 100%-destroyed consists cleanly so they release ALL edge reservations
            // (current, trail, and signal lookahead), crossings, junctions, and slots (`NEW-P0-1`).
            if live_cars == 0 {
                rails.release_train_everywhere(train.id);
                need_unit_map_rebuild = true;
                continue;
            }
            train.total_mass_tons = mass_tons.max(20);

            let powered_locos = self.powered_rail_locos(drive, train.allied, &rails.tuning);
            let (cur_state, grade_sin) = rail_conditions(&rails, &train);

            // Check derailment on broken track!
            if cur_state == SectionState::Broken {
                if train.vel.abs() > Fx::from_int(rails.tuning.derail_threshold_cells_s) {
                    // High-speed derailment: release rail constraints, clear mounts, & impart dir-signed scatter!
                    rails.release_train_everywhere(train.id);
                    let lut_sample = rails.sample_edge_center(train.edge, train.s);
                    let dir_sign = Fx::from_int(if train.dir >= 0 { 1 } else { -1 });
                    for (ci, car) in train.cars.iter_mut().enumerate() {
                        let doomed: Vec<usize> = car.mounted.drain(..).map(|m| m.unit_id).collect();
                        for muid in doomed {
                            self.collapse_mounted_building(muid);
                        }
                        if let Some(u) = self.units.get_mut(car.unit_id) {
                            if u.status.alive {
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
                    }
                    train.vel = Fx::ZERO;
                    train.state = TrainState::DerailSettled;
                    need_unit_map_rebuild = true;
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
                                // Retry a blocked departure after one dwell, without
                                // running a fresh route search every tick.
                                train.dwell_ticks = cur_stop.wait_ticks.max(1);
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
                        WaitMode::Pass if train.state == TrainState::Idle => {
                            advance_stop = true;
                        }
                        _ => {}
                    }
                }
                if advance_stop {
                    let (updated, _) = advance_train_to_next_stop(&mut rails, tid, train);
                    train = updated;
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
                                    let (updated, advanced) =
                                        advance_train_to_next_stop(&mut rails, tid, train);
                                    train = updated;
                                    if advanced {
                                        want_vel = train.target_vel;
                                        if cur_state == SectionState::Damaged {
                                            want_vel = want_vel.min(Fx::from_int(
                                                rails.tuning.speed_cap(train.lanes) / 2,
                                            ));
                                        }
                                    }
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
                            // `step_signals` trims trail by physical `consist_len + 64`; keep the
                            // hard cap aligned with the 64-entry snapshot limit (64 * 32 = 2048 cells).
                            if train.trail.len() > 64 {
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

            // 2. Sample 2-bogie 3D poses for all LIVE cars & transform all LIVE mounted buildings (`NEW-P0-1`).
            let mut ram_damping_hits = 0u32;
            for car in &train.cars {
                let Some(u_alive) = self.units.get(car.unit_id).map(|u| u.status.alive) else {
                    continue;
                };
                if !u_alive {
                    continue;
                }
                let (s_f, s_r) = car_bogie_offsets(car.offset_s, car.length_cells, bogie_inset);
                let Some((front, _, _, _, _)) = rails.sample_car_point(&train, s_f) else {
                    continue;
                };
                let Some((rear, _, _, _, _)) = rails.sample_car_point(&train, s_r) else {
                    continue;
                };
                let u = &mut self.units[car.unit_id];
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

                // Update mounted buildings locked to this deck (skipping dead wrecks!).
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
                        if !mu.status.alive {
                            continue;
                        }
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
                // parallel-lane phantom hits! Uses O(1) dense `consist_of` (`P1-17`).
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
            // Queues tagged edits (`RAIL_BORER_DIG_TAG | tid`), skipping blast-claimed cells and
            // pausing when hoppers are full (`NEW-P0-3`, `P1-09`, `P1-17`); confirmed removals are
            // revealed after `world.flush()` in `credit_rail_borer_digs()`.
            if train.state == TrainState::Boring && has_live_borer {
                if let Some(borer_car) = train.cars.iter().find(|c| c.role == CarRole::TunnelBorer)
                {
                    if let Some(bu) = self.units.get(borer_car.unit_id) {
                        if bu.status.alive {
                            let avail_room: u64 = train
                                .cars
                                .iter()
                                .filter(|c| self.units.get(c.unit_id).is_some_and(|u| u.status.alive))
                                .filter_map(|c| c.cargo)
                                .fold(0u64, |acc, cid| {
                                    acc.saturating_add(self.matter.economy.ledger.room(cid))
                                });
                            if avail_room == 0 {
                                // Hoppers full — pause cleanly without pulverizing rock (`NEW-P0-3`).
                                train.state = TrainState::Idle;
                            } else {
                                let fwd = [bu.pose.x.x, bu.pose.x.y, bu.pose.x.z];
                                let right = [bu.pose.z.x, bu.pose.z.y, bu.pose.z.z];
                                let tip_off = Fx::from_int((borer_car.length_cells / 2 - 4).max(0));
                                let nose = [
                                    bu.motion.pos[0].add(fwd[0].mul(tip_off)).to_int_trunc(),
                                    bu.motion.pos[1].add(fwd[1].mul(tip_off)).to_int_trunc(),
                                    bu.motion.pos[2].add(fwd[2].mul(tip_off)).to_int_trunc(),
                                ];
                                // Pre-cull `unit_boxes` to the borer's local reach envelope (`P1-17`).
                                let cull_r = rails.tuning.borer_reach_cells as i32
                                    + (i32::from(train.lanes.max(1)) * rails.tuning.lane_pitch_cells)
                                        / 2
                                    + 64;
                                let unit_boxes: Vec<([i32; 3], [i32; 3])> = self
                                    .units
                                    .iter()
                                    .enumerate()
                                    .filter(|&(uid, u)| {
                                        u.status.alive && rails.consist_of(uid) != Some(train.id)
                                    })
                                    .map(|(_, u)| u.bounds())
                                    .filter(|&(lo, hi)| {
                                        hi[0] >= nose[0] - cull_r
                                            && lo[0] <= nose[0] + cull_r
                                            && hi[2] >= nose[2] - cull_r
                                            && lo[2] <= nose[2] + cull_r
                                    })
                                    .collect();
                                let water_ref = &self.water;
                                let debris_ref = &self.matter.debris;
                                let economy_ref = &self.matter.economy;
                                let by_tag = RAIL_BORER_DIG_TAG | u32::from(train.id);
                                let nominal = rails.tuning.borer_edits_per_tick;
                                let rate = self
                                    .layout
                                    .as_ref()
                                    .and_then(|l| l.frontier.as_ref())
                                    .map_or(nominal, |c| c.drill_limit(nominal, self.tick));
                                let queued = bore_horizontal_gallery(
                                    &mut self.world,
                                    nose,
                                    fwd,
                                    right,
                                    rails.tuning.borer_radius_cells as i32,
                                    train.lanes,
                                    rails.tuning.lane_pitch_cells,
                                    rails.tuning.borer_reach_cells as i32,
                                    rails.tuning.borer_min_rock_roof_cells,
                                    rate as usize,
                                    by_tag,
                                    rails.tuning.bed_material,
                                    rails.tuning.rail_material,
                                    avail_room,
                                    |mat| economy_ref.per_voxel(mat),
                                    |x, y, z| debris_ref.claimed([x, y, z]),
                                    |p| water_ref.amount(p) > 0,
                                    &unit_boxes,
                                );
                                if queued == 0 && train.vel == Fx::ZERO {
                                    // Tunnel face clear within reach at dead-end; stop idle scanning.
                                    train.state = TrainState::Idle;
                                }
                            }
                        }
                    }
                }
            }

            rails.trains[tid] = Some(train);
        }

        // 5. RailLoader conserved ore transfer between train wagons, loader buffer, and side store.
        // Enforces strict per-car 3D reach (`P1-08`), skips derailed consists, preserves
        // `MaterialMix` and uses `MiningRegions::refine_at_dock` (`P1-14`), and retires dead buffers (`P2-6`).
        let loader_rate = rails.tuning.loader_rate_iu_per_tick;
        let side_stores = self.rail_side_stores();
        let bank_opt = self.mining.as_ref().and_then(|m| m.data().bank);
        let (refine_num, refine_den) = bank_opt.map_or((4u64, 5u64), |b| (b.refine_num, b.refine_den));
        let mut dead_loaders: Vec<usize> = Vec::new();

        for (li, loader) in rails.loaders.iter().enumerate() {
            if !self
                .units
                .get(loader.unit_id)
                .is_some_and(|u| u.status.alive)
            {
                if self.breach_rail_raw_container(loader.buffer, loader.allied, loader.unit_id) {
                    dead_loaders.push(li);
                }
                continue;
            }
            let side = usize::from(!loader.allied);
            let store_opt = side_stores[side];
            // When in `UnloadFromTrain` mode, also drain any ore already sitting in `loader.buffer`
            // (e.g., after toggling `LoadToTrain -> UnloadFromTrain` or direct crawler dumps, `P2-6`)!
            if loader.mode == LoaderMode::UnloadFromTrain {
                if let Some(store_id) = store_opt {
                    if self.matter.economy.ledger.held(loader.buffer) > 0 {
                        if let (Some(m), Some(bank)) = (self.mining.as_mut(), bank_opt) {
                            let econ_data = m.data().clone();
                            let (_, delivered) = m.regions.refine_at_dock(
                                &mut self.matter.economy.ledger,
                                &econ_data,
                                bank,
                                loader.buffer,
                                store_id,
                                loader.unit_id as u16,
                                loader_rate,
                            );
                            if delivered > 0 {
                                self.replication.credit(loader.allied, delivered);
                            }
                        } else {
                            let avail = self
                                .matter
                                .economy
                                .ledger
                                .held(loader.buffer)
                                .min(loader_rate);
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
                                    let moved = self
                                        .matter
                                        .economy
                                        .ledger
                                        .transfer(loader.buffer, store_id, refined);
                                    if moved > 0 {
                                        self.replication.credit(loader.allied, moved);
                                    }
                                }
                                if loss > 0 {
                                    self.matter.economy.ledger.sink(
                                        loader.buffer,
                                        loss,
                                        Sink::RefiningLoss,
                                    );
                                }
                            }
                        }
                    }
                }
            }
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
                    // Strict per-car hull proximity check (`P1-08`): measure distance from the
                    // loader gantry to the closest point along the wagon's longitudinal hull
                    // segment so distant rear wagons cannot teleport ore, while a wagon coupled
                    // directly behind a locomotive stopped at `loader.s` engages the gantry.
                    let rx = i128::from(loader_pos[0].to_int_trunc() - cu.motion.pos[0].to_int_trunc());
                    let ry = i128::from(loader_pos[1].to_int_trunc() - cu.motion.pos[1].to_int_trunc());
                    let rz = i128::from(loader_pos[2].to_int_trunc() - cu.motion.pos[2].to_int_trunc());
                    let fx_raw = i128::from(cu.pose.x.x.raw());
                    let fy_raw = i128::from(cu.pose.x.y.raw());
                    let fz_raw = i128::from(cu.pose.x.z.raw());
                    let half_len = i128::from(car.length_cells / 2);
                    let proj = ((rx * fx_raw + ry * fy_raw + rz * fz_raw) >> fx::FRAC_BITS)
                        .clamp(-half_len, half_len);
                    let cx = i128::from(cu.motion.pos[0].to_int_trunc())
                        + ((proj * fx_raw) >> fx::FRAC_BITS);
                    let cy = i128::from(cu.motion.pos[1].to_int_trunc())
                        + ((proj * fy_raw) >> fx::FRAC_BITS);
                    let cz = i128::from(cu.motion.pos[2].to_int_trunc())
                        + ((proj * fz_raw) >> fx::FRAC_BITS);
                    let dx = i128::from(loader_pos[0].to_int_trunc()) - cx;
                    let dy = i128::from(loader_pos[1].to_int_trunc()) - cy;
                    let dz = i128::from(loader_pos[2].to_int_trunc()) - cz;
                    if dx * dx + dy * dy + dz * dz > i128::from(reach_sq) {
                        continue;
                    }
                    match loader.mode {
                        LoaderMode::LoadToTrain => {
                            let before = self.matter.economy.ledger.held(loader.buffer);
                            let moved = self.matter.economy.ledger.transfer(
                                loader.buffer,
                                wagon_cid,
                                loader_rate,
                            );
                            if moved > 0 {
                                if let Some(m) = self.mining.as_mut() {
                                    m.regions.transfer_raw_mix(
                                        loader.buffer,
                                        wagon_cid,
                                        before,
                                        moved,
                                    );
                                }
                            }
                        }
                        LoaderMode::UnloadFromTrain => {
                            if let Some(store_id) = store_opt {
                                if let (Some(m), Some(bank)) = (self.mining.as_mut(), bank_opt) {
                                    // Canonical stratum refining & energy-seam boost (`P1-14`).
                                    let econ_data = m.data().clone();
                                    let (_, delivered) = m.regions.refine_at_dock(
                                        &mut self.matter.economy.ledger,
                                        &econ_data,
                                        bank,
                                        wagon_cid,
                                        store_id,
                                        loader.unit_id as u16,
                                        loader_rate,
                                    );
                                    if delivered > 0 {
                                        self.replication.credit(loader.allied, delivered);
                                    }
                                } else {
                                    let avail =
                                        self.matter.economy.ledger.held(wagon_cid).min(loader_rate);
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
                                            let moved = self
                                                .matter
                                                .economy
                                                .ledger
                                                .transfer(wagon_cid, store_id, refined);
                                            if moved > 0 {
                                                self.replication.credit(loader.allied, moved);
                                            }
                                        }
                                        if loss > 0 {
                                            self.matter.economy.ledger.sink(
                                                wagon_cid,
                                                loss,
                                                Sink::RefiningLoss,
                                            );
                                        }
                                    }
                                }
                            } else {
                                let before = self.matter.economy.ledger.held(wagon_cid);
                                let moved = self.matter.economy.ledger.transfer(
                                    wagon_cid,
                                    loader.buffer,
                                    loader_rate,
                                );
                                if moved > 0 {
                                    if let Some(m) = self.mining.as_mut() {
                                        m.regions.transfer_raw_mix(
                                            wagon_cid,
                                            loader.buffer,
                                            before,
                                            moved,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        for li in dead_loaders.into_iter().rev() {
            rails.loaders.remove(li);
        }

        // 6. Progressive conserved track construction within `rail_edits_in_flight`.
        let has_building_sections = rails
            .sections
            .iter()
            .flatten()
            .any(|s| matches!(s.state, SectionState::Planned | SectionState::Building));
        if has_building_sections {
            let ground = self.matter.economy.ground;
            let bed_cost = self.matter.economy.per_voxel(rails.tuning.bed_material);
            let rail_cost = self.matter.economy.per_voxel(rails.tuning.rail_material);
            let bed_mat = rails.tuning.bed_material;
            let unit_boxes: Vec<([i32; 3], [i32; 3])> = self
                .units
                .iter()
                .filter(|u| u.status.alive)
                .map(|u| u.bounds())
                .collect();
            rails.step_construction(
                &mut self.world,
                &mut self.dynamic_spans,
                &mut self.matter.economy.ledger,
                ground,
                side_stores,
                &unit_boxes,
                |mat| if mat == bed_mat { bed_cost } else { rail_cost },
            );
        }

        if need_unit_map_rebuild {
            rails.rebuild_train_unit_maps();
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

    /// Credit confirmed post-flush `RailBorer` tunnel excavations into the consist's
    /// trailing `RailWagon` and onboard `RailBorer` hoppers (called right after
    /// `self.world.flush()` alongside `credit_digs`/`credit_lab_edits`, `NEW-P0-3`).
    pub(crate) fn credit_rail_borer_digs(&mut self) {
        let Some(rails) = self.rails.as_ref() else {
            return;
        };
        let ground = self.matter.economy.ground;
        for &(edit, previous) in self.world.completed() {
            if edit.mat != voxel::store::AIR
                || previous == voxel::store::AIR
                || (edit.by & voxel::world::RESERVED_BY_MASK) != RAIL_BORER_DIG_TAG
            {
                continue;
            }
            let tid = (edit.by & 0xffff) as usize;
            let amount = self.matter.economy.per_voxel(previous);
            if amount == 0 {
                continue;
            }
            let revealed = self.matter.economy.ledger.reveal(ground, amount);
            let Some(Some(train)) = rails.trains.get(tid) else {
                // Train died or retired between queueing and flush; revealed matter stays
                // conserved in `ground` (zero `Sink::Pulverised`, `NEW-P0-3`).
                continue;
            };
            let mut rem = revealed;
            // Fill trailing OreWagon hoppers first, then TunnelBorer onboard hopper.
            for pass_wagons in [true, false] {
                for c in &train.cars {
                    if rem == 0 {
                        break;
                    }
                    if (c.role == CarRole::OreWagon) != pass_wagons {
                        continue;
                    }
                    if !self.units.get(c.unit_id).is_some_and(|u| u.status.alive) {
                        continue;
                    }
                    if let Some(cid) = c.cargo {
                        let moved = self.matter.economy.ledger.transfer(ground, cid, rem);
                        if moved > 0 {
                            rem = rem.saturating_sub(moved);
                            if let Some(m) = self.mining.as_mut() {
                                let econ_data = m.data().clone();
                                m.regions.record_mined_raw(cid, previous, moved, &econ_data);
                            }
                            if let Some(progress) = &mut self.frontier {
                                if self.battle.phase == super::battle::Phase::Fighting {
                                    progress.credit(train.allied, previous, moved);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Step `RailDepot` modular assembly queues with per-tick conserved escrow streaming
    /// (`P0-10`), dynamic bay coupling, and strict store funding (`P0-06`, `P0-07`).
    /// Runs BEFORE `step_in_pool` captures `before`/`positions`/`hulls` so every
    /// per-unit scratch buffer stays identically sized with `self.units.len()`.
    pub(crate) fn step_rail_depots(&mut self) {
        if !self
            .mining
            .as_ref()
            .is_some_and(|m| m.production.is_some())
        {
            return;
        }
        if self.battle_mode()
            && !matches!(
                self.battle.phase,
                super::battle::Phase::Setup | super::battle::Phase::Fighting
            )
        {
            return;
        }
        let Some(mut rails) = self.rails.take() else {
            return;
        };
        let side_stores = self.rail_side_stores();
        let mut completed_orders: Vec<(usize, u16, Fx, u8, bool, DepotOrder)> = Vec::new();
        for dep in &mut rails.depots {
            let store_opt = side_stores[usize::from(!dep.allied)];
            if !self.units.get(dep.unit_id).is_some_and(|u| u.status.alive) {
                // Dead depot refunds/breaches all active escrow containers and clears its queue.
                for ord in dep.queue.drain(..) {
                    if let Some(esc) = ord.escrow {
                        let held = self.matter.economy.ledger.held(esc);
                        if held > 0 {
                            let loss = self
                                .mining
                                .as_ref()
                                .and_then(|m| m.reclaim())
                                .map_or(held, |rc| rc.breach_loss(held));
                            if loss > 0 {
                                self.matter
                                    .economy
                                    .ledger
                                    .sink(esc, loss, Sink::ContainerBreach);
                            }
                            let rem = self.matter.economy.ledger.held(esc);
                            if rem > 0 {
                                if let Some(st) = store_opt {
                                    let moved = self.matter.economy.ledger.transfer(esc, st, rem);
                                    let rest = rem.saturating_sub(moved);
                                    if rest > 0 {
                                        self.matter.economy.ledger.sink(
                                            esc,
                                            rest,
                                            Sink::ContainerBreach,
                                        );
                                    }
                                } else {
                                    self.matter.economy.ledger.sink(
                                        esc,
                                        rem,
                                        Sink::ContainerBreach,
                                    );
                                }
                            }
                        }
                        self.matter.economy.ledger.retire_empty(esc);
                    }
                }
                continue;
            }
            let Some(store_id) = store_opt else {
                // Strict conservation: refuse conjuring free Body matter without a side store (`P0-06`).
                continue;
            };
            if let Some(front) = dep.queue.first_mut() {
                if front.ticks_left > 1 {
                    // Advance only through fully funded ticks. Calculate the
                    // cumulative price so rounding cannot accelerate a build.
                    let total = u128::from(front.total_ticks.max(1));
                    let next = total.saturating_sub(u128::from(front.ticks_left-1));
                    let target = (u128::from(front.cost_iu)*next).div_ceil(total) as u64;
                    let due = target.saturating_sub(front.paid_iu);
                    let ledger = &mut self.matter.economy.ledger;
                    if due > 0 && ledger.held(store_id) > 0 {
                        let escrow = *front.escrow.get_or_insert_with(|| {
                            ledger.create(MatterKind::Body, 0, front.cost_iu)
                        });
                        ledger.transfer(store_id, escrow, due);
                        front.paid_iu = ledger.held(escrow);
                    }
                    if front.paid_iu >= target {
                        front.ticks_left -= 1;
                    }
                } else {
                    // Commit the final payment only once a bay and a valid
                    // consist have been found. A blocked order owns its escrow.
                    let ord = dep.queue.remove(0);
                    completed_orders.push((
                        dep.unit_id, dep.edge, dep.s, dep.lanes, dep.allied, ord,
                    ));
                }
            }
        }
        self.rails = Some(rails);
        for (dep_uid, edge, s, dep_lanes, allied, mut ord) in completed_orders {
            let funding = RailUnitFunding::Deposit { store: side_stores[usize::from(!allied)].expect("depot had a source"), escrow: ord.escrow };
            let slot_len = self.rail_tuning().deck_slot_len_cells;
            let Some((lanes_w, len_slots, side_locos, length)) = ord.delivery_form(dep_lanes, slot_len)
                else { continue };
            let mut net = self.rails.take().expect("network has a depot");
            let delivered = if !net.edge_passable(edge) {
                self.rails = Some(net);
                false
            } else if let Some(tid) = ord.target_train {
                // A targeted order must never silently turn into a separate train.
                let at_bay = net.target_at_bay(tid, allied, edge, s);
                let cap = net.tuning.wagon_tank_iu;
                let done = at_bay && net.sample_edge_center(edge, s).is_some_and(|sample| {
                    net.couple_with(tid, lanes_w, length, || {
                        self.assemble_rail_car(
                            ord.kind, allied, sample.pos.map(Fx::to_int_trunc), lanes_w, len_slots,
                            side_locos, cap, slot_len, funding,
                        )
                    }).is_ok()
                });
                self.rails = Some(net);
                if done {
                    self.recompute_train_mass_tons(tid);
                    self.sync_train_poses_only(tid);
                }
                done
            } else {
                // Allow depots near either end of a track. The new train's
                // nose sits at the bay, with all cars extending onto the track.
                let direction = net.edges.get(usize::from(edge)).and_then(Option::as_ref)
                    .and_then(|e| e.depot_room(s).direction(length));
                self.rails = Some(net);
                direction.is_some_and(|dir| self.spawn_rail_train_funded(
                    allied, lanes_w, edge, s, dir, &[(ord.kind, lanes_w, len_slots)], funding, None,
                ).is_ok())
            };
            if !delivered {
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

    /// Candidate section slots, including the margin around a foundation.
    /// Identical for authoritative state and a client looking at its published frame.
    pub fn rail_sections_near(&self, x: i32, z: i32) -> impl Iterator<Item = usize> + '_ {
        let index = self.rails.as_ref().map(|r| &r.foundations)
            .or_else(|| self.published_rail.as_ref().map(|r| &r.foundations));
        index.into_iter().flat_map(move |i| i.sections_near(x, z))
    }

    /// True if column `p` sits near an allied railway foundation (protects allied track from
    /// self-undermining by `economic_face` AND allows `RailDepot`/`RailLoader` placement in
    /// BOTH local sim and `client_replica` where `self.rails == None`, `P0-08`).
    #[inline]
    pub(crate) fn near_allied_rail(&self, p: [i32; 3], allied: bool) -> bool {
        if let Some(r) = &self.rails {
            return r.near_allied_track(p, allied, super::rail::clearance::PAD);
        }
        self.published_rail.as_ref().is_some_and(|view| {
            view.foundations.protects(p[0], p[2], Some(allied))
        })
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
            while self.world.has_pending_edits() {
                self.world.flush();
            }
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
        (!dep.queue.is_empty()).then(|| dep.queue.iter().map(|order| order.0).collect())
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
        if unit.kind != RangeUnitKind::RailDepot || !unit.status.alive || !kind.rail_car()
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
        let (width, slots, _) = rail_form(CarRole::from_kind(kind)?, lanes, lanes_w, len_slots);
        let price = self.matter.rail_car_matter(kind, width, slots);
        (ticks != 0).then_some((price, ticks, 0))
    }

    /// Depot active progress `(elapsed_ticks, total_ticks, paid_iu, price_iu)` for UI/HUD.
    /// Reports real streaming payment in BOTH local and client-replica modes (`P0-10`).
    pub(crate) fn rail_depot_progress(&self, depot_uid: usize) -> Option<(u32, u32, u64, u64)> {
        if let Some(r) = &self.rails {
            let dep = r.depots.iter().find(|d| d.unit_id == depot_uid)?;
            let front = dep.queue.first()?;
            let (elapsed, total) = front.progress(self.mining.as_ref().map(|m| m.data()));
            let (width, slots, _) = rail_form(
                CarRole::from_kind(front.kind)?, dep.lanes, front.lanes_w, front.len_slots,
            );
            let price = self.matter.rail_car_matter(front.kind, width, slots);
            return Some((elapsed, total, front.paid_iu, price));
        }
        let pr = self.published_rail.as_ref()?;
        let dep = pr.depots.iter().find(|d| d.unit_id == depot_uid)?;
        let &(kind, elapsed, total) = dep.queue.first()?;
        let (lanes, slots) = dep.front_form?;
        let (width, slots, _) = rail_form(CarRole::from_kind(kind)?, dep.lanes, lanes, slots);
        let price = self.matter.rail_car_matter(kind, width, slots);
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
    /// Refunds any streamed escrow back to the side store (`P0-10`) and returns `true` on
    /// client replicas when a queued order is visible in `published_rail` (`P0-11`).
    pub(crate) fn cancel_rail_depot_order(&mut self, depot_uid: usize, side: bool) -> bool {
        if self.rails.is_none() {
            // Client replica validation against `published_rail` (`P0-11`).
            return self.published_rail.as_ref().is_some_and(|pr| {
                pr.depots
                    .iter()
                    .any(|d| d.unit_id == depot_uid && d.allied == side && !d.queue.is_empty())
            });
        }
        let side_stores = self.rail_side_stores();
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
        let Some(ord) = dep.queue.pop() else {
            return false;
        };
        if let Some(esc) = ord.escrow {
            let held = self.matter.economy.ledger.held(esc);
            if held > 0 {
                if let Some(st) = side_stores[usize::from(!side)] {
                    let moved = self.matter.economy.ledger.transfer(esc, st, held);
                    let rest = held.saturating_sub(moved);
                    if rest > 0 {
                        self.matter
                            .economy
                            .ledger
                            .sink(esc, rest, Sink::OverCap);
                    }
                } else {
                    self.matter
                        .economy
                        .ledger
                        .sink(esc, held, Sink::ContainerBreach);
                }
            }
            self.matter.economy.ledger.retire_empty(esc);
        }
        true
    }

    /// Execute any rail-domain `Command`; returns `None` for non-rail commands.
    pub(crate) fn execute_rail_command(
        &mut self,
        command: battle::commands::Command,
    ) -> Option<battle::commands::Outcome> {
        use battle::commands::{Command, Outcome};
        // Reject player rail commands once a battle has ended (`P2-3`).
        let battle_ended = self.battle_mode()
            && matches!(
                self.battle.phase,
                battle::Phase::Victory | battle::Phase::Defeat
            );
        let outcome = match command {
            Command::BuildRail {
                waypoints,
                count,
                lanes,
                allied,
                prebuilt,
            } => {
                let n = usize::from(count);
                // Player commands may NEVER lay enemy track or conjure free `prebuilt` voxels (`P0-05`)!
                if battle_ended || !(2..=3).contains(&n) || !allied || prebuilt {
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
                        false,
                    );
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
                if !battle_ended
                    && self.rails.as_mut().is_some_and(|r| {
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
                if !battle_ended
                    && self.rails.as_mut().is_some_and(|r| {
                        r.trains
                            .get(usize::from(train))
                            .and_then(|t| t.as_ref())
                            .is_some_and(|t| t.allied)
                            && r.dispatch_train(train, target_edge, Fx::from_int(target_s))
                    })
                {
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
                let depot_alive = !battle_ended
                    && self
                        .mining
                        .as_ref()
                        .is_some_and(|m| m.production.is_some())
                    && self
                        .units
                        .get(depot)
                        .is_some_and(|u| u.status.alive && u.kind == RangeUnitKind::RailDepot)
                    && !self.unit_under_construction(depot);
                let ticks = DepotOrder::build_ticks(kind, self.mining.as_ref().map(|m| m.data()));
                if !kind.rail_car() || !depot_alive || ticks == 0
                    || self.mining.as_ref().is_none_or(|m| m.haul.is_none())
                {
                    Outcome::Rejected
                } else if let Some(dep_lanes) = self.rails.as_ref().and_then(|r| {
                    r.depots
                        .iter()
                        .find(|d| d.unit_id == depot && d.allied && d.queue.len() < 64)
                        .map(|d| d.lanes)
                }) {
                    let Some(role) = CarRole::from_kind(kind) else { return Some(Outcome::Rejected) };
                    let (lanes_w, len_slots, _) = rail_form(role, dep_lanes, lanes_w, len_slots);
                    let cost_iu = self.matter.rail_car_matter(kind, lanes_w, len_slots);
                    if cost_iu == 0 || train.is_some_and(|tid| {
                        self.rails.as_ref().is_none_or(|net| {
                            let host = net.trains.get(usize::from(tid)).and_then(Option::as_ref);
                            !host.is_some_and(|t| t.allied && net.can_couple_car(tid, lanes_w))
                        })
                    }) {
                        return Some(Outcome::Rejected);
                    }
                    if let Some(dep) = self
                        .rails
                        .as_mut()
                        .and_then(|r| r.depots.iter_mut().find(|d| d.unit_id == depot && d.allied))
                    {
                        dep.queue.push(DepotOrder {
                            kind,
                            lanes_w,
                            len_slots,
                            target_train: train,
                            ticks_left: ticks,
                            total_ticks: ticks,
                            paid_iu: 0,
                            cost_iu,
                            escrow: None,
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
                if !battle_ended
                    && self.units.get(deck).is_some_and(|u| u.status.alive)
                    && self.allied(deck)
                    && self.mount_unit_on_rail_deck(deck, building, offset, yaw).is_ok()
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::ToggleRailBore { train, enabled } => {
                let can_toggle = !battle_ended
                    && self
                        .rails
                        .as_ref()
                        .and_then(|r| r.trains.get(usize::from(train)))
                        .and_then(|t| t.as_ref())
                        .is_some_and(|t| {
                            t.allied
                                && !matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
                                // Refuse overriding a red signal block into Boring (`P1-09`).
                                && !(enabled && t.state == TrainState::WaitingSignal)
                                && t.cars.iter().any(|c| {
                                    c.role == CarRole::TunnelBorer
                                        && self.units.get(c.unit_id).is_some_and(|u| u.status.alive)
                                })
                        });
                if !can_toggle {
                    Outcome::Rejected
                } else if let Some(Some(t)) = self
                    .rails
                    .as_mut()
                    .and_then(|r| r.trains.get_mut(usize::from(train)))
                {
                    if enabled {
                        // Clear any prior `DispatchTrain` schedule/route/target_vel so
                        // `WaitingSignal` resumes `Boring` and junction lookahead reserves
                        // outgoing switch branches cleanly (`P1-1`).
                        t.state = TrainState::Boring;
                        t.schedule.clear();
                        t.stop_cursor = 0;
                        t.dwell_ticks = 0;
                        t.route.clear();
                        t.route_cursor = 0;
                        t.target_vel = Fx::ZERO;
                    } else {
                        t.state = TrainState::Idle;
                        t.target_vel = Fx::ZERO;
                    }
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::AddRailCrossing { edge, s } => {
                if !battle_ended
                    && self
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
                let ok_unit = !battle_ended
                    && self.units.get(loader).is_some_and(|u| {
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
            Command::RepairRail { edge } => {
                if !battle_ended
                    && self
                        .rails
                        .as_mut()
                        .is_some_and(|r| r.repair_edge(edge, true))
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::DemolishRail { edge } => {
                let Some(mut rails) = self.rails.take() else {
                    return Some(Outcome::Rejected);
                };
                let ok = !battle_ended && rails.demolish_edge(edge, true, &mut self.dynamic_spans);
                self.rails = Some(rails);
                if ok {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::UnmountFromRailDeck { building } => {
                if !battle_ended
                    && self.units.get(building).is_some_and(|u| u.status.alive)
                    && self.allied(building)
                    && self.unmount_unit_from_rail_deck(building).is_ok()
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::CoupleTrains { lead, rear } => {
                let ok = !battle_ended
                    && self.rails.as_mut().is_some_and(|r| {
                        let both_allied = r
                            .trains
                            .get(usize::from(lead))
                            .and_then(|t| t.as_ref())
                            .is_some_and(|t| t.allied)
                            && r.trains
                                .get(usize::from(rear))
                                .and_then(|t| t.as_ref())
                                .is_some_and(|t| t.allied);
                        both_allied && r.couple_trains(lead, rear).is_ok()
                    });
                if ok {
                    self.recompute_train_mass_tons(lead);
                    self.sync_train_poses_only(lead);
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::AppendRailStop {
                train,
                edge,
                s,
                action,
            } => {
                let mode = match action {
                    1 => WaitMode::UntilFull,
                    2 => WaitMode::UntilEmpty,
                    3 => WaitMode::Pass,
                    _ => WaitMode::FixedTicks,
                };
                if !battle_ended
                    && self.rails.as_mut().is_some_and(|r| {
                        r.trains
                            .get(usize::from(train))
                            .and_then(|t| t.as_ref())
                            .is_some_and(|t| t.allied)
                            && r.append_stop(train, edge, Fx::from_int(s), mode)
                    })
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::UncoupleTrain { train } => {
                let res = if battle_ended {
                    Err("battle ended")
                } else if let Some(r) = self.rails.as_mut() {
                    let allied_ok = r
                        .trains
                        .get(usize::from(train))
                        .and_then(|t| t.as_ref())
                        .is_some_and(|t| t.allied);
                    if allied_ok {
                        r.uncouple_tail(train)
                    } else {
                        Err("enemy or missing train")
                    }
                } else {
                    Err("no rail network")
                };
                match res {
                    Ok(new_tid) => {
                        self.recompute_train_mass_tons(train);
                        self.sync_train_poses_only(train);
                        self.recompute_train_mass_tons(new_tid);
                        self.sync_train_poses_only(new_tid);
                        Outcome::Applied
                    }
                    Err(_) => Outcome::Rejected,
                }
            }
            _ => return None,
        };
        Some(outcome)
    }

    /// Read-only pre-validation of railway commands on a client replica (`P1-4`) using
    /// `self.published_rail`, `self.units`, and `self.world` so rejected actions never flash
    /// false-success UI notices or clear the track planner before `SimWorker` rejects them.
    pub(crate) fn validate_rail_command_on_replica(
        &self,
        command: battle::commands::Command,
    ) -> battle::commands::Outcome {
        use battle::commands::{Command, Outcome};
        if matches!(
            self.battle.phase,
            battle::Phase::Victory | battle::Phase::Defeat
        ) {
            return Outcome::Rejected;
        }
        let pr = self.published_rail.as_ref();
        match command {
            Command::BuildRail {
                waypoints,
                count,
                lanes,
                allied,
                prebuilt,
            } => {
                if !allied || prebuilt || !(2..=3).contains(&count) {
                    return Outcome::Rejected;
                }
                if self.rail_preview(&waypoints[..usize::from(count)], lanes).issue.is_none() {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::ToggleRailSwitch { node, .. } => {
                if pr.is_some_and(|p| {
                    p.rail_nodes
                        .iter()
                        .any(|n| n.id == node && n.allied && n.degree >= 3)
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::DispatchTrain {
                train, target_edge, ..
            }
            | Command::AppendRailStop {
                train,
                edge: target_edge,
                ..
            } => {
                if pr.is_some_and(|p| {
                    let Some(t) = p.trains.iter().find(|t| {
                        t.id == train
                            && t.allied
                            && !matches!(
                                t.state,
                                TrainState::Derailing | TrainState::DerailSettled
                            )
                    }) else {
                        return false;
                    };
                    let mut has_target = false;
                    for s in p.sections.iter().filter(|s| s.edge == target_edge) {
                        has_target = true;
                        if !s.allied
                            || s.lanes < t.lanes
                            || !matches!(s.state, SectionState::Operational | SectionState::Damaged)
                        {
                            return false;
                        }
                    }
                    has_target
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::ToggleRailBore { train, enabled } => {
                if pr.is_some_and(|p| {
                    p.trains.iter().any(|t| {
                        t.id == train
                            && t.allied
                            && !matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
                            && !(enabled && t.state == TrainState::WaitingSignal)
                            && t.car_units.iter().any(|&uid| {
                                self.units.get(uid).is_some_and(|u| {
                                    u.status.alive && u.kind == RangeUnitKind::RailBorer
                                })
                            })
                    })
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::QueueRailCar { depot, kind, train, lanes_w, len_slots } => {
                if self.rail_car_quote(depot, kind, lanes_w, len_slots).is_some_and(|(cost, _, _)| cost > 0)
                    && self.mining.as_ref().is_some_and(|m| m.production.is_some())
                    && self.units.get(depot).is_some_and(|u| {
                        u.status.alive
                            && self.allied(depot)
                            && u.kind == RangeUnitKind::RailDepot
                            && !self.unit_under_construction(depot)
                    })
                    && pr.is_some_and(|p| {
                        p.depots.iter().any(|d| d.unit_id == depot && d.allied && d.queue.len() < 64)
                            && train.is_none_or(|id| p.trains.iter().any(|t| {
                                t.id == id && t.allied
                                    && t.car_units.len() < usize::from(p.tuning.max_cars_per_train)
                                    && !matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
                            }))
                    })
                {
                    Outcome::Queued
                } else {
                    Outcome::Rejected
                }
            }
            Command::MountOnRailDeck { deck, building, offset, yaw } => {
                if self.rail_placement(deck, building, yaw).is_some_and(|layout| {
                    self.allied(deck)
                        && (offset[1] == 0 || (layout.height..=layout.height+8).contains(&offset[1]))
                        && layout.fits([offset[0], offset[2]])
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::UnmountFromRailDeck { building } => {
                if self.is_mounted_on_rail(building)
                    && self
                        .units
                        .get(building)
                        .is_some_and(|u| u.status.alive && self.allied(building))
                    && pr.is_some_and(|p| {
                        p.trains.iter().any(|t| {
                            t.can_transfer
                                && t.mounted_units.iter().any(|&(m, _)| m == building)
                        })
                    })
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::CoupleTrains { lead, rear } => {
                if pr.is_some_and(|p| super::rail::Traffic::Replica(p).can_join(lead, rear)) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::UncoupleTrain { train } => {
                if pr.is_some_and(|p| {
                    p.trains.iter().any(|t| {
                        t.id == train
                            && t.allied
                            && t.car_units.len() >= 2
                            && t.stopped
                            && !matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
                    })
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::ToggleRailLoaderMode { loader } => {
                if self.units.get(loader).is_some_and(|u| {
                    u.status.alive && self.allied(loader) && u.kind == RangeUnitKind::RailLoader
                }) && pr.is_some_and(|p| p.loaders.iter().any(|l| l.unit_id == loader && l.allied))
                {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::AddRailCrossing { edge, .. } => {
                if pr.is_some_and(|p| p.sections.iter().any(|s| s.edge == edge && s.allied)) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::RepairRail { edge } => {
                if pr.is_some_and(|p| {
                    p.sections.iter().any(|s| {
                        s.edge == edge
                            && s.allied
                            && matches!(s.state, SectionState::Damaged | SectionState::Broken)
                    }) && !p.trains.iter().any(|t| {
                        t.edge == edge
                            && !matches!(t.state, TrainState::DerailSettled)
                            && (!t.stopped || matches!(t.state, TrainState::Derailing))
                    })
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            Command::DemolishRail { edge } => {
                if pr.is_some_and(|p| {
                    p.sections.iter().any(|s| s.edge == edge && s.allied)
                        && !p.depots.iter().any(|d| d.edge == edge)
                        && !p.trains.iter().any(|t| {
                            t.edge == edge && !matches!(t.state, TrainState::DerailSettled)
                        })
                }) {
                    Outcome::Applied
                } else {
                    Outcome::Rejected
                }
            }
            _ => Outcome::Rejected,
        }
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

/// Plan and commit the transition from a train's current stop to the next
/// scheduled stop, handling same-edge reversals and cross-edge replanning.
fn advance_train_to_next_stop(
    rails: &mut RailNetwork,
    tid: usize,
    mut train: Train,
) -> (Train, bool) {
    if train.schedule.len() <= 1 {
        return (train, false);
    }
    let next_cursor = (train.stop_cursor + 1) % train.schedule.len();
    let next_stop = train.schedule[next_cursor];
    let new_route = if next_stop.edge == train.edge {
        let want_dir = if next_stop.s >= train.s { 1i8 } else { -1i8 };
        rails.plan_route(
            train.id,
            train.edge,
            want_dir,
            next_stop.edge,
            train.lanes,
            train.allied,
        )
    } else {
        rails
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
    };
    let Some(new_route) = new_route else {
        return (train, false);
    };
    let need_reverse = new_route[0].dir != train.dir;
    let mut reversed_ok = true;
    if need_reverse {
        // Physically reverse consist in place via shared helper (`P1-02`).
        rails.trains[tid] = Some(train);
        reversed_ok = rails.reverse_consist_in_place(tid as u16);
        train = rails.trains[tid].take().unwrap();
    }
    if reversed_ok {
        train.dwell_ticks = 0;
        train.stop_cursor = next_cursor;
        train.dir = new_route[0].dir;
        train.route = new_route;
        train.route_cursor = 0;
        train.target_vel = Fx::from_int(rails.tuning.speed_cap(train.lanes));
        train.state = TrainState::Moving;
        (train, true)
    } else {
        (train, false)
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
