//! Autonomous mining regions, differentiated stratum conversion, dock energy
//! boost reserves, and the raw-ore loader hopper contract for quarry trains.
//!
//! Strictly integer-only (`CLAUDE.md`): no floats, no `HashMap`/`HashSet`,
//! deterministic tie-breaking by linear ID/coordinates, and explicit per-tick
//! ceilings from `RangeMiningRegions` (`data/range-economy.ron`).
use super::{battle, BlastRange, Mining, RangeUnit};
use crate::matter::{Amount, ContainerId, Kind, Ledger, Sink};
use fx::blob::{Blob, Scan};
use modding::{
    range::{
        strata::{
            MAT_BEDROCK, MAT_ORE_ENERGY, MAT_ORE_FERRITE, MAT_ORE_RICH, MAT_OVERBURDEN,
        },
        RangeLayout, RangeUnitKind,
    },
    range_economy::{RangeBank, RangeEconomy, RangeMiningRegions},
};
use std::collections::BTreeMap;
use voxel::store::AIR;

#[path = "range_survey_disc.rs"]
mod survey_disc;
use survey_disc::Disc;
#[path = "range_survey_access.rs"]
mod survey_access;
pub use survey_access::DigExclusion;

pub const ENVELOPE_TAG: u32 = 98;
const MAX_HOPPERS: usize = 32;
const BUILDING_SAFETY_PAD: i32 = 48;
const GREBEN_BAY_SAFETY_RADIUS: i64 = 104;
const HOPPER_SAFETY_RADIUS: i64 = 72;

/// Excavation discipline of an autonomous [`MiningRegion`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum MiningMode {
    /// Top-down horizontal terraces (`bench_height` per pass) so multiple
    /// crawlers clear level benches without undermining each other.
    #[default]
    Quarry = 0,
    /// Selective vertical boreholes targeting columns with `17..=19` ore seams.
    OreOnly = 1,
}

impl MiningMode {
    pub const fn code(self) -> u8 {
        self as u8
    }
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Quarry),
            1 => Some(Self::OreOnly),
            _ => None,
        }
    }
}

/// Destination for raw matter excavated from a [`MiningRegion`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeliveryTarget {
    /// Nearest local allied [`RawHopper`] with room within `hopper_local_reach`,
    /// otherwise nearest allied `GrebenStorage`, otherwise nearest `Base`.
    #[default]
    Auto,
    /// Explicit allied storage dock unit slot (`GrebenStorage` or `Base`).
    Dock(u16),
    /// Explicit allied [`RawHopper`] ID (trackside quarry train loader).
    Hopper(u16),
}

impl DeliveryTarget {
    pub(crate) fn save(self, b: &mut Blob) {
        match self {
            Self::Auto => b.u8(0),
            Self::Dock(slot) => {
                b.u8(1);
                b.u16(slot);
            }
            Self::Hopper(id) => {
                b.u8(2);
                b.u16(id);
            }
        }
    }
    pub(crate) fn load(s: &mut Scan) -> Option<Self> {
        match s.u8() {
            0 => Some(Self::Auto),
            1 => Some(Self::Dock(s.u16())),
            2 => Some(Self::Hopper(s.u16())),
            _ => None,
        }
    }
}

/// Trackside or benchside raw-ore loader hopper (`Бункер-погрузчик`).
///
/// Holds unrefined raw matter in a `Kind::Hauler` ledger container:
/// - Does NOT raise the side's `Depot` storage cap (`trains.md`).
/// - Crawlers unload raw matter into it via `Ledger::transfer` + `CargoMix`
///   without premature refining loss.
/// - Quarry train wagons pull raw batches via [`BlastRange::pull_hopper_raw_batch`]
///   and refine once upon arrival at `GrebenStorage` via
///   [`BlastRange::refine_raw_container_at_dock`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawHopper {
    pub id: u16,
    pub alive: bool,
    pub allied: bool,
    pub pos: [i32; 3],
    pub unit: Option<u16>,
    pub linked_dock: Option<u16>,
    pub container: ContainerId,
}

/// Authoritative open-pit or selective-bore mining zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MiningRegion {
    pub id: u16,
    pub allied: bool,
    pub min: [i32; 2],
    pub max: [i32; 2],
    pub mode: MiningMode,
    pub delivery: DeliveryTarget,
    pub paused: bool,
    /// Finish active cuts, claim no new cells, flush partial crawler holds,
    /// and retire the region once assigned crawlers are empty.
    pub finishing: bool,
    pub initial_top_y: i32,
    pub bench_floor_y: i32,
    pub scan_cursor: u32,
    /// Remaining estimated raw matter (`IU`) across `[overburden, bedrock, ferrite, rich, energy]`.
    pub survey_iu: [u64; 5],
    /// Cumulative raw matter (`IU`) excavated by crawlers bound to this region.
    pub extracted_iu: u64,
}

impl MiningRegion {
    pub fn center(&self) -> [i32; 2] {
        [
            (self.min[0] + self.max[0]) / 2,
            (self.min[1] + self.max[1]) / 2,
        ]
    }
    pub fn contains_xz(&self, p: [i32; 2]) -> bool {
        p[0] >= self.min[0] && p[0] < self.max[0] && p[1] >= self.min[1] && p[1] < self.max[1]
    }
}

/// Per-unit binding to an active [`MiningRegion`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitRegionBinding {
    pub region: u16,
    pub pinned: bool,
    pub cell: Option<[i32; 2]>,
    pub floor_y: i32,
}

/// Read-only geological estimate for a quarry or a prospecting beacon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeologicalSurvey {
    /// `[overburden, bedrock, ferrite (17), rich (18), energy (19)]` in raw `IU`.
    pub strata_iu: [u64; 5],
    /// Expected refined structural Mass (`IU`) after dock refining.
    pub expected_mass_iu: u64,
    /// Expected total electrical energy boost (`power * ticks`) from `19`.
    pub expected_energy_boost: u64,
    pub max_surface_y: i32,
    pub min_surface_y: i32,
    pub columns: u32,
}

impl GeologicalSurvey {
    pub fn total_raw_iu(&self) -> u64 {
        self.strata_iu
            .into_iter()
            .fold(0u64, |a, b| a.saturating_add(b))
    }
    pub fn ore_raw_iu(&self) -> u64 {
        self.strata_iu[2]
            .saturating_add(self.strata_iu[3])
            .saturating_add(self.strata_iu[4])
    }
}

#[derive(Clone, Default)]
pub(crate) struct MiningRegions {
    pub regions: Vec<MiningRegion>,
    pub next_region_id: u16,
    pub hoppers: Vec<RawHopper>,
    pub next_hopper_id: u16,
    pub unit_bindings: Vec<Option<UnitRegionBinding>>,
    pub unit_detached: Vec<bool>,
    /// Active crawler raw-unload trips targeting a [`RawHopper`] (`unit_slot -> hopper_id`).
    pub hopper_trips: BTreeMap<u16, u16>,
    /// Material composition of custom-conversion strata per `Kind::Hauler` container.
    /// Invariant: sorted unique `material: u16`, `amount > 0`, `sum <= ledger.held(cid)`.
    pub cargo_mix: BTreeMap<ContainerId, Vec<(u16, Amount)>>,
    /// Stored electrical power*tick reserve per refining dock unit slot.
    pub dock_energy_reserve: BTreeMap<u16, u64>,
    /// Exact sub-`1_000_000` remainder accumulator per dock unit slot.
    pub dock_energy_rem: BTreeMap<u16, u64>,
}

/// Decoded outer envelope `98`, validated against world/units/ledger at the end of `restore_inner`.
pub(crate) struct SavedMiningRegions {
    regions: Vec<MiningRegion>,
    next_region_id: u16,
    hoppers: Vec<RawHopper>,
    next_hopper_id: u16,
    unit_bindings: Vec<(u16, UnitRegionBinding)>,
    unit_detached: Vec<u16>,
    hopper_trips: Vec<(u16, u16)>,
    cargo_mix: Vec<(ContainerId, Vec<(u16, Amount)>)>,
    dock_energy_reserve: Vec<(u16, u64)>,
    dock_energy_rem: Vec<(u16, u64)>,
}

impl SavedMiningRegions {
    pub(crate) fn read(s: &mut Scan) -> Option<Self> {
        if s.left() < 24 {
            return None;
        }
        let next_region_id = s.u16();
        let region_count = s.u16() as usize;
        if region_count > 64 || region_count > s.left() / 75 {
            return None;
        }
        let mut regions = Vec::with_capacity(region_count);
        let mut prev_rid = None;
        for _ in 0..region_count {
            let id = s.u16();
            if prev_rid.is_some_and(|p| p >= id) || id >= next_region_id {
                return None;
            }
            prev_rid = Some(id);
            let flags = s.u8();
            if flags & !0x07 != 0 {
                return None;
            }
            let min = [s.i32(), s.i32()];
            let max = [s.i32(), s.i32()];
            let mode = MiningMode::from_code(s.u8())?;
            let delivery = DeliveryTarget::load(s)?;
            let initial_top_y = s.i32();
            let bench_floor_y = s.i32();
            let scan_cursor = s.u32();
            let survey_iu = std::array::from_fn(|_| s.u64());
            let extracted_iu = s.u64();
            regions.push(MiningRegion {
                id,
                allied: flags & 1 != 0,
                paused: flags & 2 != 0,
                finishing: flags & 4 != 0,
                min,
                max,
                mode,
                delivery,
                initial_top_y,
                bench_floor_y,
                scan_cursor,
                survey_iu,
                extracted_iu,
            });
        }

        let next_hopper_id = s.u16();
        let hopper_count = s.u16() as usize;
        if hopper_count > MAX_HOPPERS || hopper_count > s.left() / 20 {
            return None;
        }
        let mut hoppers = Vec::with_capacity(hopper_count);
        let mut prev_hid = None;
        for _ in 0..hopper_count {
            let id = s.u16();
            if prev_hid.is_some_and(|p| p >= id) || id >= next_hopper_id {
                return None;
            }
            prev_hid = Some(id);
            let flags = s.u8();
            if flags & !0x0f != 0 {
                return None;
            }
            let pos = [s.i32(), s.i32(), s.i32()];
            let unit = (flags & 4 != 0).then(|| s.u16());
            let linked_dock = (flags & 8 != 0).then(|| s.u16());
            let container = s.u32();
            hoppers.push(RawHopper {
                id,
                alive: flags & 1 != 0,
                allied: flags & 2 != 0,
                pos,
                unit,
                linked_dock,
                container,
            });
        }

        let bind_count = s.u16() as usize;
        if bind_count > modding::range::MAX_RANGE_UNITS || bind_count > s.left() / 9 {
            return None;
        }
        let mut unit_bindings = Vec::with_capacity(bind_count);
        let mut prev_slot = None;
        for _ in 0..bind_count {
            let slot = s.u16();
            if prev_slot.is_some_and(|p| p >= slot) {
                return None;
            }
            prev_slot = Some(slot);
            let region = s.u16();
            let flags = s.u8();
            if flags & !0x03 != 0 {
                return None;
            }
            let cell = (flags & 2 != 0).then(|| [s.i32(), s.i32()]);
            let floor_y = s.i32();
            unit_bindings.push((
                slot,
                UnitRegionBinding {
                    region,
                    pinned: flags & 1 != 0,
                    cell,
                    floor_y,
                },
            ));
        }

        let detached_count = s.u16() as usize;
        if detached_count > modding::range::MAX_RANGE_UNITS || detached_count > s.left() / 2 {
            return None;
        }
        let mut unit_detached = Vec::with_capacity(detached_count);
        let mut prev_det = None;
        for _ in 0..detached_count {
            let slot = s.u16();
            if prev_det.is_some_and(|p| p >= slot) {
                return None;
            }
            prev_det = Some(slot);
            unit_detached.push(slot);
        }

        let trip_count = s.u16() as usize;
        if trip_count > modding::range::MAX_RANGE_UNITS || trip_count > s.left() / 4 {
            return None;
        }
        let mut hopper_trips = Vec::with_capacity(trip_count);
        let mut prev_trip = None;
        for _ in 0..trip_count {
            let slot = s.u16();
            if prev_trip.is_some_and(|p| p >= slot) {
                return None;
            }
            prev_trip = Some(slot);
            hopper_trips.push((slot, s.u16()));
        }

        let mix_count = s.u32() as usize;
        if mix_count > 1024 || mix_count > s.left() / 6 {
            return None;
        }
        let mut cargo_mix = Vec::with_capacity(mix_count);
        let mut prev_cid = None;
        for _ in 0..mix_count {
            let cid = s.u32();
            if prev_cid.is_some_and(|p| p >= cid) {
                return None;
            }
            prev_cid = Some(cid);
            let entries_len = s.u16() as usize;
            if entries_len == 0 || entries_len > 32 || entries_len > s.left() / 10 {
                return None;
            }
            let mut entries = Vec::with_capacity(entries_len);
            let mut prev_mat = None;
            for _ in 0..entries_len {
                let mat = s.u16();
                let amount = s.u64();
                if mat == AIR || amount == 0 || prev_mat.is_some_and(|p| p >= mat) {
                    return None;
                }
                prev_mat = Some(mat);
                entries.push((mat, amount));
            }
            cargo_mix.push((cid, entries));
        }

        let res_count = s.u16() as usize;
        if res_count > modding::range::MAX_RANGE_UNITS || res_count > s.left() / 10 {
            return None;
        }
        let mut dock_energy_reserve = Vec::with_capacity(res_count);
        let mut prev_dock = None;
        for _ in 0..res_count {
            let dock = s.u16();
            let val = s.u64();
            if val == 0 || prev_dock.is_some_and(|p| p >= dock) {
                return None;
            }
            prev_dock = Some(dock);
            dock_energy_reserve.push((dock, val));
        }

        let rem_count = s.u16() as usize;
        if rem_count > modding::range::MAX_RANGE_UNITS || rem_count > s.left() / 10 {
            return None;
        }
        let mut dock_energy_rem = Vec::with_capacity(rem_count);
        let mut prev_rem = None;
        for _ in 0..rem_count {
            let dock = s.u16();
            let val = s.u64();
            if val == 0 || val >= 1_000_000 || prev_rem.is_some_and(|p| p >= dock) {
                return None;
            }
            prev_rem = Some(dock);
            dock_energy_rem.push((dock, val));
        }

        s.ok().then_some(Self {
            regions,
            next_region_id,
            hoppers,
            next_hopper_id,
            unit_bindings,
            unit_detached,
            hopper_trips,
            cargo_mix,
            dock_energy_reserve,
            dock_energy_rem,
        })
    }
}

impl MiningRegions {
    pub(crate) fn new(units_len: usize) -> Self {
        Self {
            unit_bindings: vec![None; units_len],
            unit_detached: vec![false; units_len],
            ..Self::default()
        }
    }

    pub(crate) fn push_unit(&mut self) {
        self.unit_bindings.push(None);
        self.unit_detached.push(false);
    }

    pub(crate) fn push_non_debris_containers(&self, out: &mut Vec<ContainerId>) {
        for h in &self.hoppers {
            if h.alive {
                out.push(h.container);
            }
        }
    }

    pub(crate) fn has_saved_state(&self) -> bool {
        !self.regions.is_empty()
            || self.next_region_id != 0
            || !self.hoppers.is_empty()
            || self.next_hopper_id != 0
            || self.unit_bindings.iter().any(Option::is_some)
            || self.unit_detached.iter().any(|&d| d)
            || !self.hopper_trips.is_empty()
            || !self.cargo_mix.is_empty()
            || !self.dock_energy_reserve.is_empty()
            || !self.dock_energy_rem.is_empty()
    }

    pub(crate) fn save_envelope(&self, b: &mut Blob) {
        if !self.has_saved_state() {
            return;
        }
        b.u32(ENVELOPE_TAG);
        b.u16(self.next_region_id);
        b.u16(self.regions.len() as u16);
        for r in &self.regions {
            b.u16(r.id);
            let flags =
                u8::from(r.allied) | (u8::from(r.paused) << 1) | (u8::from(r.finishing) << 2);
            b.u8(flags);
            b.i32(r.min[0]);
            b.i32(r.min[1]);
            b.i32(r.max[0]);
            b.i32(r.max[1]);
            b.u8(r.mode.code());
            r.delivery.save(b);
            b.i32(r.initial_top_y);
            b.i32(r.bench_floor_y);
            b.u32(r.scan_cursor);
            for v in r.survey_iu {
                b.u64(v);
            }
            b.u64(r.extracted_iu);
        }

        b.u16(self.next_hopper_id);
        b.u16(self.hoppers.len() as u16);
        for h in &self.hoppers {
            b.u16(h.id);
            let flags = u8::from(h.alive)
                | (u8::from(h.allied) << 1)
                | (u8::from(h.unit.is_some()) << 2)
                | (u8::from(h.linked_dock.is_some()) << 3);
            b.u8(flags);
            b.i32(h.pos[0]);
            b.i32(h.pos[1]);
            b.i32(h.pos[2]);
            if let Some(u) = h.unit {
                b.u16(u);
            }
            if let Some(d) = h.linked_dock {
                b.u16(d);
            }
            b.u32(h.container);
        }

        let binds: Vec<_> = self
            .unit_bindings
            .iter()
            .enumerate()
            .filter_map(|(i, b)| b.map(|bind| (i as u16, bind)))
            .collect();
        b.u16(binds.len() as u16);
        for (slot, bind) in binds {
            b.u16(slot);
            b.u16(bind.region);
            let flags = u8::from(bind.pinned) | (u8::from(bind.cell.is_some()) << 1);
            b.u8(flags);
            if let Some(c) = bind.cell {
                b.i32(c[0]);
                b.i32(c[1]);
            }
            b.i32(bind.floor_y);
        }

        let dets: Vec<_> = self
            .unit_detached
            .iter()
            .enumerate()
            .filter_map(|(i, &d)| d.then_some(i as u16))
            .collect();
        b.u16(dets.len() as u16);
        for slot in dets {
            b.u16(slot);
        }

        b.u16(self.hopper_trips.len() as u16);
        for (&slot, &hid) in &self.hopper_trips {
            b.u16(slot);
            b.u16(hid);
        }

        b.u32(self.cargo_mix.len() as u32);
        for (&cid, entries) in &self.cargo_mix {
            b.u32(cid);
            b.u16(entries.len() as u16);
            for &(mat, amount) in entries {
                b.u16(mat);
                b.u64(amount);
            }
        }

        b.u16(self.dock_energy_reserve.len() as u16);
        for (&dock, &val) in &self.dock_energy_reserve {
            b.u16(dock);
            b.u64(val);
        }

        b.u16(self.dock_energy_rem.len() as u16);
        for (&dock, &val) in &self.dock_energy_rem {
            b.u16(dock);
            b.u64(val);
        }
    }

    pub(crate) fn apply_loaded(
        &mut self,
        saved: SavedMiningRegions,
        units: &[RangeUnit],
        ledger: &Ledger,
        size: [u32; 3],
    ) -> Option<()> {
        for r in &saved.regions {
            if r.min[0] < 1
                || r.min[1] < 1
                || r.max[0] >= size[0] as i32
                || r.max[1] >= size[2] as i32
                || r.min[0] >= r.max[0]
                || r.min[1] >= r.max[1]
                || r.bench_floor_y < 1
                || r.bench_floor_y > size[1] as i32
                || r.initial_top_y < 1
            {
                return None;
            }
        }
        for h in &saved.hoppers {
            if h.unit.is_some_and(|u| usize::from(u) >= units.len())
                || h.linked_dock.is_some_and(|d| usize::from(d) >= units.len())
            {
                return None;
            }
            if h.alive {
                let c = ledger.try_get(h.container)?;
                if !c.alive || c.kind != Kind::Hauler {
                    return None;
                }
            }
        }
        let mut bindings = vec![None; units.len()];
        for (slot, bind) in saved.unit_bindings {
            let idx = usize::from(slot);
            if idx >= units.len()
                || bind.floor_y < 1
                || !saved.regions.iter().any(|r| r.id == bind.region)
            {
                return None;
            }
            bindings[idx] = Some(bind);
        }
        let mut detached = vec![false; units.len()];
        for slot in saved.unit_detached {
            let idx = usize::from(slot);
            if idx >= units.len() {
                return None;
            }
            detached[idx] = true;
        }
        let mut hopper_trips = BTreeMap::new();
        for (slot, hid) in saved.hopper_trips {
            if usize::from(slot) >= units.len()
                || !saved.hoppers.iter().any(|h| h.id == hid && h.alive)
            {
                return None;
            }
            hopper_trips.insert(slot, hid);
        }
        let mut cargo_mix = BTreeMap::new();
        for (cid, entries) in saved.cargo_mix {
            let c = ledger.try_get(cid)?;
            if !c.alive || c.kind != Kind::Hauler {
                return None;
            }
            let sum = entries
                .iter()
                .try_fold(0u64, |acc, &(_, a)| acc.checked_add(a))?;
            if sum > c.held {
                return None;
            }
            cargo_mix.insert(cid, entries);
        }
        let mut dock_energy_reserve = BTreeMap::new();
        for (dock, val) in saved.dock_energy_reserve {
            if usize::from(dock) >= units.len() {
                return None;
            }
            dock_energy_reserve.insert(dock, val);
        }
        let mut dock_energy_rem = BTreeMap::new();
        for (dock, val) in saved.dock_energy_rem {
            if usize::from(dock) >= units.len() {
                return None;
            }
            dock_energy_rem.insert(dock, val);
        }

        self.regions = saved.regions;
        self.next_region_id = saved.next_region_id;
        self.hoppers = saved.hoppers;
        self.next_hopper_id = saved.next_hopper_id;
        self.unit_bindings = bindings;
        self.unit_detached = detached;
        self.hopper_trips = hopper_trips;
        self.cargo_mix = cargo_mix;
        self.dock_energy_reserve = dock_energy_reserve;
        self.dock_energy_rem = dock_energy_rem;
        if !self.has_saved_state() {
            // An explicitly emitted envelope 98 with empty state is non-canonical.
            return None;
        }
        Some(())
    }

    pub(crate) fn unit_has_region(&self, id: usize) -> bool {
        self.unit_bindings.get(id).copied().flatten().is_some()
    }

    pub(crate) fn unit_bore_floor_y(&self, id: usize) -> i32 {
        self.unit_bindings
            .get(id)
            .copied()
            .flatten()
            .map_or(1, |b| b.floor_y.max(1))
    }

    pub(crate) fn hauling_to_hopper(&self, id: usize) -> bool {
        self.hopper_trips.contains_key(&(id as u16))
    }

    pub(crate) fn clear_unit_assignment(&mut self, id: usize) {
        if let Some(slot) = self.unit_bindings.get_mut(id) {
            *slot = None;
        }
        self.hopper_trips.remove(&(id as u16));
    }

    pub(crate) fn record_mined_for_slot(
        &mut self,
        slot: usize,
        tank: ContainerId,
        material: u16,
        amount: Amount,
        data: &RangeEconomy,
    ) {
        if amount == 0 {
            return;
        }
        if let Some(Some(bind)) = self.unit_bindings.get(slot) {
            if let Some(r) = self.regions.iter_mut().find(|r| r.id == bind.region) {
                r.extracted_iu = r.extracted_iu.saturating_add(amount);
            }
        }
        if data.bank.is_none() || !data.has_custom_conversion(material) {
            return;
        }
        add_mix_entry(&mut self.cargo_mix, tank, material, amount);
    }

    /// Record raw mined stratum composition into a rail wagon/borer `Kind::Hauler`
    /// container (no mining region binding required, `NEW-P0-3` / `P1-14`).
    pub(crate) fn record_mined_raw(
        &mut self,
        container: ContainerId,
        material: u16,
        amount: Amount,
        data: &RangeEconomy,
    ) {
        if amount == 0 || data.bank.is_none() || !data.has_custom_conversion(material) {
            return;
        }
        add_mix_entry(&mut self.cargo_mix, container, material, amount);
    }

    /// Ensure `sum(cargo_mix[cid]) <= current_held`, shedding excess from the
    /// lowest material IDs upward after breach, death, or external consumption.
    pub(crate) fn clamp_mix_to_held(&mut self, cid: ContainerId, current_held: Amount) {
        if current_held == 0 {
            self.cargo_mix.remove(&cid);
            return;
        }
        let Some(entries) = self.cargo_mix.get_mut(&cid) else {
            return;
        };
        let sum: Amount = entries.iter().map(|&(_, a)| a).sum();
        if sum <= current_held {
            return;
        }
        let mut drop = sum - current_held;
        for (_, amt) in entries.iter_mut() {
            let take = (*amt).min(drop);
            *amt -= take;
            drop -= take;
            if drop == 0 {
                break;
            }
        }
        entries.retain(|&(_, a)| a > 0);
        if entries.is_empty() {
            self.cargo_mix.remove(&cid);
        }
    }

    /// Reconcile every tracked `Kind::Hauler` composition against the live
    /// ledger after external consumption (Commander printing/repair, factory
    /// direct Commander draw, Skoba drone Crawler draw, or KupelT4 refining).
    pub(crate) fn sync_all_mix_to_ledger(&mut self, ledger: &Ledger) {
        if self.cargo_mix.is_empty() {
            return;
        }
        let cids: Vec<ContainerId> = self.cargo_mix.keys().copied().collect();
        for cid in cids {
            let held = ledger
                .try_get(cid)
                .filter(|c| c.alive && c.kind == Kind::Hauler)
                .map_or(0, |c| c.held);
            self.clamp_mix_to_held(cid, held);
        }
    }

    /// Transfer exact raw composition corresponding to `moved` raw `IU`
    /// between two `Kind::Hauler` containers (`before_from` = `held(from)`
    /// BEFORE `ledger.transfer(from, to, moved)`).
    pub(crate) fn transfer_raw_mix(
        &mut self,
        from: ContainerId,
        to: ContainerId,
        before_from: Amount,
        moved: Amount,
    ) {
        if moved == 0 || from == to {
            return;
        }
        let Some(src_entries) = self.cargo_mix.get_mut(&from) else {
            return;
        };
        let tracked_sum: Amount = src_entries.iter().map(|&(_, a)| a).sum();
        let untracked = before_from.saturating_sub(tracked_sum);
        // Drain untracked default-ratio cargo first, matching `refine_at_dock`.
        let mut rem_tracked = moved.saturating_sub(untracked);
        if rem_tracked == 0 {
            return;
        }
        let mut moved_slices: Vec<(u16, Amount)> = Vec::new();
        for (mat, avail) in src_entries.iter_mut() {
            if rem_tracked == 0 {
                break;
            }
            let take = (*avail).min(rem_tracked);
            if take > 0 {
                *avail -= take;
                rem_tracked -= take;
                moved_slices.push((*mat, take));
            }
        }
        src_entries.retain(|&(_, a)| a > 0);
        if src_entries.is_empty() {
            self.cargo_mix.remove(&from);
        }
        for (mat, amt) in moved_slices {
            add_mix_entry(&mut self.cargo_mix, to, mat, amt);
        }
    }

    /// Drain raw cargo transferred directly into a side store by `KupelT4`
    /// (frontline 1:1 refining), crediting any energy-seam boost to `kupel_slot`.
    pub(crate) fn consume_kupel_transfer(
        &mut self,
        data: &RangeEconomy,
        from: ContainerId,
        before_from: Amount,
        moved: Amount,
        kupel_slot: u16,
    ) {
        if moved == 0 {
            return;
        }
        let Some(src_entries) = self.cargo_mix.get_mut(&from) else {
            return;
        };
        let tracked_sum: Amount = src_entries.iter().map(|&(_, a)| a).sum();
        let untracked = before_from.saturating_sub(tracked_sum);
        let mut rem = moved.saturating_sub(untracked);
        let mut power_credits: Vec<(u64, Amount)> = Vec::new();
        for (mat, avail) in src_entries.iter_mut() {
            if rem == 0 {
                break;
            }
            let take = (*avail).min(rem);
            if take > 0 {
                *avail -= take;
                rem -= take;
                let (_, _, p_per_m) = data.conversion_for(*mat).unwrap_or((1, 1, 0));
                if p_per_m > 0 {
                    power_credits.push((p_per_m, take));
                }
            }
        }
        src_entries.retain(|&(_, a)| a > 0);
        if src_entries.is_empty() {
            self.cargo_mix.remove(&from);
        }
        let cap = data.regions_config().dock_energy_reserve_cap;
        for (p_per_m, raw) in power_credits {
            self.credit_dock_energy(kupel_slot, raw, p_per_m, cap);
        }
    }

    pub(super) fn credit_dock_energy(&mut self, dock_slot: u16, raw: Amount, p_per_m: u64, cap: u64) {
        if raw == 0 || p_per_m == 0 || cap == 0 {
            return;
        }
        let prev_rem = self.dock_energy_rem.get(&dock_slot).copied().unwrap_or(0);
        let numer = u128::from(raw) * u128::from(p_per_m) + u128::from(prev_rem);
        let add = (numer / 1_000_000).min(u128::from(u64::MAX)) as u64;
        let next_rem = (numer % 1_000_000) as u64;
        if next_rem == 0 {
            self.dock_energy_rem.remove(&dock_slot);
        } else {
            self.dock_energy_rem.insert(dock_slot, next_rem);
        }
        if add > 0 {
            let entry = self.dock_energy_reserve.entry(dock_slot).or_insert(0);
            *entry = entry.saturating_add(add).min(cap);
        }
    }

    /// Refine up to `limit` raw matter from `from` into `store` at `dock_slot`,
    /// preserving exact `Ledger::balanced()` and legacy bit-parity when `from`
    /// contains no custom-conversion strata.
    pub(crate) fn refine_at_dock(
        &mut self,
        ledger: &mut Ledger,
        data: &RangeEconomy,
        bank: RangeBank,
        from: ContainerId,
        store: ContainerId,
        dock_slot: u16,
        limit: Amount,
    ) -> (Amount, Amount) {
        self.refine_for_order(ledger, data, bank, from, store, dock_slot, limit, None)
    }

    /// A production blank has no physical capacity but its *next tick* has
    /// an exact payment. Respect it separately for each conversion ratio.
    /// Open-ended docks retain their original intake and rounding.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn refine_for_order(
        &mut self,
        ledger: &mut Ledger,
        data: &RangeEconomy,
        bank: RangeBank,
        from: ContainerId,
        store: ContainerId,
        dock_slot: u16,
        limit: Amount,
        payment: Option<Amount>,
    ) -> (Amount, Amount) {
        let fits_order = |fits: Amount, delivered: Amount, num: Amount, den: Amount| {
            let Some(left) = payment.map(|p| p.saturating_sub(delivered)) else {
                return fits;
            };
            // Use the smallest raw amount yielding exactly the remaining IU.
            // Every validated conversion has 0 < num <= den.
            let raw = (u128::from(left) * u128::from(den)).div_ceil(u128::from(num.max(1)));
            raw.min(u128::from(fits)) as Amount
        };
        let cargo = ledger.held(from);
        if cargo == 0 || limit == 0 {
            return (0, 0);
        }
        self.clamp_mix_to_held(from, cargo);
        if !self.cargo_mix.contains_key(&from) {
            let (num, den) = (bank.refine_num, bank.refine_den);
            let room = u128::from(ledger.room(store));
            let fits =
                (room * u128::from(den) / u128::from(num.max(1))).min(u128::from(u64::MAX)) as u64;
            let want = cargo.min(fits_order(fits, 0, num, den)).min(limit);
            if want > 0 && (want == cargo || u128::from(want) * u128::from(num) >= u128::from(den))
            {
                let got = ledger.refine(from, store, want, num, den);
                return (want, got);
            }
            return (0, 0);
        }

        let mut rem_limit = limit;
        let mut total_unloaded = 0u64;
        let mut total_delivered = 0u64;
        let cap = data.regions_config().dock_energy_reserve_cap;

        // 1. Drain any untracked default-ratio matter first (`material: 6` etc.).
        let tracked_sum: Amount = self
            .cargo_mix
            .get(&from)
            .map_or(0, |v| v.iter().map(|&(_, a)| a).sum());
        let untracked = cargo.saturating_sub(tracked_sum);
        if untracked > 0 && rem_limit > 0 {
            let (num, den) = (bank.refine_num, bank.refine_den);
            let room = u128::from(ledger.room(store));
            let fits =
                (room * u128::from(den) / u128::from(num.max(1))).min(u128::from(u64::MAX)) as u64;
            let want = untracked.min(fits_order(fits, 0, num, den)).min(rem_limit);
            let current_held = ledger.held(from);
            if want > 0
                && (want == current_held
                    || (want == untracked && room > 0)
                    || u128::from(want) * u128::from(num) >= u128::from(den))
            {
                let got = ledger.refine(from, store, want, num, den);
                total_unloaded += want;
                total_delivered += got;
                rem_limit -= want;
            } else if fits < untracked {
                return (total_unloaded, total_delivered);
            }
        }

        // 2. Drain custom-conversion strata in deterministic `material` ID order.
        let count = self.cargo_mix.get(&from).map_or(0, Vec::len);
        let mut consumed: Vec<(u16, Amount, u64)> = Vec::new();
        for idx in 0..count {
            if rem_limit == 0 {
                break;
            }
            let (mat, avail) = self.cargo_mix.get(&from).unwrap()[idx];
            let (num, den, p_per_m) = data
                .conversion_for(mat)
                .unwrap_or((bank.refine_num, bank.refine_den, 0));
            let room = u128::from(ledger.room(store));
            if room == 0 {
                break;
            }
            let fits =
                (room * u128::from(den) / u128::from(num.max(1))).min(u128::from(u64::MAX)) as u64;
            let want = avail.min(fits_order(fits, total_delivered, num, den)).min(rem_limit);
            let current_held = ledger.held(from);
            if want == 0
                || (want != current_held
                    && !(want == avail && room > 0)
                    && u128::from(want) * u128::from(num) < u128::from(den))
            {
                break;
            }
            let got = ledger.refine(from, store, want, num, den);
            total_unloaded += want;
            total_delivered += got;
            rem_limit -= want;
            consumed.push((mat, want, p_per_m));
        }

        if !consumed.is_empty() {
            if let Some(entries) = self.cargo_mix.get_mut(&from) {
                for &(mat, took, _) in &consumed {
                    if let Ok(pos) = entries.binary_search_by_key(&mat, |&(m, _)| m) {
                        entries[pos].1 = entries[pos].1.saturating_sub(took);
                    }
                }
                entries.retain(|&(_, a)| a > 0);
                if entries.is_empty() {
                    self.cargo_mix.remove(&from);
                }
            }
            for &(_, took, p_per_m) in &consumed {
                if p_per_m > 0 {
                    self.credit_dock_energy(dock_slot, took, p_per_m, cap);
                }
            }
        }
        (total_unloaded, total_delivered)
    }
}

fn add_mix_entry(
    map: &mut BTreeMap<ContainerId, Vec<(u16, Amount)>>,
    cid: ContainerId,
    material: u16,
    amount: Amount,
) {
    if amount == 0 {
        return;
    }
    let list = map.entry(cid).or_default();
    match list.binary_search_by_key(&material, |&(m, _)| m) {
        Ok(i) => list[i].1 = list[i].1.saturating_add(amount),
        Err(i) => list.insert(i, (material, amount)),
    }
}

#[inline]
fn bucket_of_material(mat: u16) -> usize {
    match mat {
        MAT_ORE_FERRITE => 2,
        MAT_ORE_RICH => 3,
        MAT_ORE_ENERGY => 4,
        MAT_OVERBURDEN | 7 | 8 | 10 => 0,
        _ => 1,
    }
}

fn is_protected_structure(kind: RangeUnitKind) -> bool {
    kind.emplacement()
        || matches!(
            kind,
            RangeUnitKind::Base
                | RangeUnitKind::GrebenStorage
                | RangeUnitKind::KilFactoryT1
                | RangeUnitKind::KilFactoryT2
                | RangeUnitKind::KilFactoryT3
                | RangeUnitKind::KilFactoryT4
                | RangeUnitKind::PowerPlantT1
                | RangeUnitKind::PowerPlantT2
                | RangeUnitKind::PowerPlantT3
                | RangeUnitKind::PryahaT4
                | RangeUnitKind::KupelT4
                | RangeUnitKind::RazlomT3
                | RangeUnitKind::NuclearSilo
        )
}

/// Half-open horizontal working window is [margin, size - margin).
/// Preview and command admission share the clearance of the cutting head.
pub fn region_margin() -> i32 {
    (voxel::unit::CRAWLER_BORE_RADIUS + 8).max(16)
}

impl BlastRange {
    /// Active electrical boost (`power / tick`) generated by energy-ore reserves
    /// burning off at a living finished dock (`GrebenStorage`, `Base`, `KupelT4`).
    pub fn dock_energy_boost_generation(&self, id: usize) -> u64 {
        let Some(u) = self.units.get(id) else {
            return 0;
        };
        if !u.status.alive || self.unit_under_construction(id) {
            return 0;
        }
        let Some(m) = self.mining.as_ref() else {
            return 0;
        };
        let reserve = m
            .regions
            .dock_energy_reserve
            .get(&(id as u16))
            .copied()
            .unwrap_or(0);
        if reserve == 0 {
            return 0;
        }
        reserve.min(m.data().regions_config().dock_energy_boost_per_tick)
    }

    /// Remaining electrical energy reserve (`power * ticks`) stored at `dock_slot`.
    pub fn dock_energy_boost_reserve(&self, id: usize) -> u64 {
        self.mining
            .as_ref()
            .and_then(|m| m.regions.dock_energy_reserve.get(&(id as u16)).copied())
            .unwrap_or(0)
    }

    /// Read-only list of active mining regions.
    pub fn mining_regions(&self) -> &[MiningRegion] {
        self.mining
            .as_ref()
            .map_or(&[], |m| m.regions.regions.as_slice())
    }

    /// Region binding of a unit slot, if assigned to an active [`MiningRegion`].
    pub fn unit_mining_region(&self, id: usize) -> Option<UnitRegionBinding> {
        self.mining
            .as_ref()
            .and_then(|m| m.regions.unit_bindings.get(id).copied().flatten())
    }

    /// Number of living crawlers currently assigned to `region_id`.
    pub fn mining_region_crawler_count(&self, region_id: u16) -> usize {
        let Some(m) = self.mining.as_ref() else {
            return 0;
        };
        m.regions
            .unit_bindings
            .iter()
            .enumerate()
            .filter(|&(id, b)| {
                b.is_some_and(|bind| bind.region == region_id)
                    && self.units.get(id).is_some_and(|u| u.status.alive)
            })
            .count()
    }

    /// Sorted living crawler unit indices currently assigned to `region_id`.
    pub fn mining_region_assigned_crawlers(&self, region_id: u16) -> Vec<usize> {
        let Some(m) = self.mining.as_ref() else {
            return Vec::new();
        };
        m.regions
            .unit_bindings
            .iter()
            .enumerate()
            .filter_map(|(id, b)| {
                (b.is_some_and(|bind| bind.region == region_id)
                    && self.units.get(id).is_some_and(|u| u.status.alive))
                .then_some(id)
            })
            .collect()
    }

    /// Raw cargo composition of a unit's tank (`[(material, amount)]`).
    pub fn unit_cargo_mix(&self, id: usize) -> &[(u16, Amount)] {
        let Some(m) = self.mining.as_ref() else {
            return &[];
        };
        let Some(tank) = m.tank(id) else {
            return &[];
        };
        m.regions
            .cargo_mix
            .get(&tank)
            .map_or(&[], Vec::as_slice)
    }

    /// Read-only forecast `(expected_refined_mass_iu, expected_energy_boost, dominant_material)`
    /// for a Crawler's currently held raw cargo (`None` when empty or without tank).
    pub fn crawler_cargo_preview(&self, id: usize) -> Option<(Amount, u64, Option<u16>)> {
        let m = self.mining.as_ref()?;
        let tank = m.tank(id)?;
        self.raw_container_preview(tank)
    }

    /// Project the same conversion mix for crawler tanks and train wagons.
    /// The published reader receives the result, never the owner's container id.
    pub(crate) fn raw_container_preview(
        &self, tank: ContainerId,
    ) -> Option<(Amount, u64, Option<u16>)> {
        let m = self.mining.as_ref()?;
        let held = self.matter.economy.ledger.held(tank);
        if held == 0 {
            return None;
        }
        let data = m.data();
        let (def_num, def_den) = data
            .bank
            .map_or((1, 1), |b| (b.refine_num, b.refine_den.max(1)));
        let entries = m.regions.cargo_mix.get(&tank).map_or(&[][..], Vec::as_slice);
        let mut tracked_sum = 0u64;
        let mut expected_mass = 0u64;
        let mut expected_energy = 0u64;
        let mut dominant: Option<(Amount, u16)> = None;
        for &(mat, amt) in entries {
            let take = amt.min(held.saturating_sub(tracked_sum));
            if take == 0 {
                continue;
            }
            tracked_sum += take;
            let (num, den, p_per_m) = data.conversion_for(mat).unwrap_or((def_num, def_den, 0));
            let mass = (u128::from(take) * u128::from(num) / u128::from(den.max(1))) as u64;
            let boost = (u128::from(take) * u128::from(p_per_m) / 1_000_000) as u64;
            expected_mass = expected_mass.saturating_add(mass);
            expected_energy = expected_energy.saturating_add(boost);
            let cand = (take, mat);
            if dominant.is_none_or(|prev| cand > prev) {
                dominant = Some(cand);
            }
        }
        let untracked = held.saturating_sub(tracked_sum);
        if untracked > 0 {
            let mass = (u128::from(untracked) * u128::from(def_num) / u128::from(def_den)) as u64;
            expected_mass = expected_mass.saturating_add(mass);
            if dominant.is_none_or(|(best_amt, _)| untracked > best_amt) {
                dominant = None;
            }
        }
        Some((expected_mass, expected_energy, dominant.map(|(_, mat)| mat)))
    }

    /// Lightweight read-only column borehole probe `(dominant_ore_material, ore_voxels, surface_y)`
    /// for 3D `[G]` geological scanner markers (`None` if column is barren or unsafe to dig).
    pub fn column_dominant_ore(&self, x: i32, z: i32) -> Option<(u16, u32, i32)> {
        let cx = x.clamp(1, self.size[0] as i32 - 2);
        let cz = z.clamp(1, self.size[2] as i32 - 2);
        if !self.column_safe_for_region_dig(cx, cz) {
            return None;
        }
        let top = self.world.column_ceiling(cx as u32, cz as u32);
        if top <= 2 {
            return None;
        }
        let y_step = (top.div_ceil(96)).max(1);
        let mut cursor = voxel::World::mat_cursor();
        let mut c17 = 0u32;
        let mut c18 = 0u32;
        let mut c19 = 0u32;
        let mut y = 1u32;
        while y < top {
            match self.world.material_cached(&mut cursor, cx as u32, y, cz as u32) {
                MAT_ORE_FERRITE => c17 += y_step,
                MAT_ORE_RICH => c18 += y_step,
                MAT_ORE_ENERGY => c19 += y_step,
                _ => {}
            }
            y += y_step;
        }
        let total = c17 + c18 + c19;
        if total == 0 {
            return None;
        }
        // Weight dense deep Rich Vein (`18`) 2x when picking the dominant borehole color.
        let best = if c18 * 2 >= c17 && c18 * 2 >= c19 && c18 > 0 {
            MAT_ORE_RICH
        } else if c17 >= c19 {
            MAT_ORE_FERRITE
        } else {
            MAT_ORE_ENERGY
        };
        Some((best, total, top as i32))
    }

    /// Preview `(side, center_coord, half_width)` of the `1:6` haul ramp for a draft `[G]` rectangle.
    pub fn mining_region_haul_ramp_preview(
        &self,
        allied: bool,
        min: [i32; 2],
        max: [i32; 2],
        mode: MiningMode,
        delivery: DeliveryTarget,
    ) -> Option<(u8, i32, i32)> {
        let lo = [min[0].min(max[0]), min[1].min(max[1])];
        let hi = [min[0].max(max[0]), min[1].max(max[1])];
        let draft = MiningRegion {
            id: 0,
            allied,
            min: lo,
            max: hi,
            mode,
            delivery,
            paused: false,
            finishing: false,
            initial_top_y: 64,
            bench_floor_y: 32,
            scan_cursor: 0,
            survey_iu: [0; 5],
            extracted_iu: 0,
        };
        self.mining_region_haul_ramp(&draft)
    }

    /// Read-only list of registered raw-ore loader hoppers (`trains.md` docking).
    pub fn raw_hoppers(&self) -> &[RawHopper] {
        self.mining
            .as_ref()
            .map_or(&[], |m| m.regions.hoppers.as_slice())
    }

    /// Held and capacity of a registered [`RawHopper`].
    pub fn raw_hopper_fill(&self, hopper_id: u16) -> Option<(Amount, Amount)> {
        let m = self.mining.as_ref()?;
        let h = m
            .regions
            .hoppers
            .iter()
            .find(|h| h.id == hopper_id && h.alive)?;
        let c = self.matter.economy.ledger.try_get(h.container)?;
        Some((c.held, c.cap))
    }

    /// Register a new trackside/benchside raw-ore loader hopper (`Kind::Hauler`).
    /// Does not increase the side's `Depot` storage cap.
    pub fn register_raw_hopper(
        &mut self,
        allied: bool,
        pos: [i32; 3],
        capacity: Option<Amount>,
        unit: Option<u16>,
        linked_dock: Option<u16>,
    ) -> Option<u16> {
        let m = self.mining.as_mut()?;
        if m.regions.hoppers.len() >= MAX_HOPPERS {
            return None;
        }
        if pos[0] < 1
            || pos[2] < 1
            || pos[0] >= self.size[0] as i32 - 1
            || pos[2] >= self.size[2] as i32 - 1
        {
            return None;
        }
        if unit.is_some_and(|u| usize::from(u) >= self.units.len())
            || linked_dock.is_some_and(|d| usize::from(d) >= self.units.len())
        {
            return None;
        }
        let cap = capacity
            .unwrap_or_else(|| m.data().regions_config().hopper_capacity)
            .max(1);
        let container = self.matter.economy.ledger.create(Kind::Hauler, 0, cap);
        let id = m.regions.next_hopper_id;
        m.regions.next_hopper_id = m.regions.next_hopper_id.checked_add(1)?;
        m.regions.hoppers.push(RawHopper {
            id,
            alive: true,
            allied,
            pos,
            unit,
            linked_dock,
            container,
        });
        Some(id)
    }

    /// Move an existing [`RawHopper`] to a deeper bench or relocated spur track,
    /// preserving its unrefined cargo and stratum mix intact.
    pub fn relocate_raw_hopper(&mut self, hopper_id: u16, pos: [i32; 3]) -> bool {
        if pos[0] < 1
            || pos[2] < 1
            || pos[0] >= self.size[0] as i32 - 1
            || pos[2] >= self.size[2] as i32 - 1
        {
            return false;
        }
        let Some(m) = self.mining.as_mut() else {
            return false;
        };
        let Some(h) = m
            .regions
            .hoppers
            .iter_mut()
            .find(|h| h.id == hopper_id && h.alive)
        else {
            return false;
        };
        h.pos = pos;
        true
    }

    /// Update the fallback storage dock linked to `hopper_id`.
    pub fn set_raw_hopper_linked_dock(
        &mut self,
        hopper_id: u16,
        linked_dock: Option<u16>,
    ) -> bool {
        if linked_dock.is_some_and(|d| usize::from(d) >= self.units.len()) {
            return false;
        }
        let Some(m) = self.mining.as_mut() else {
            return false;
        };
        let Some(h) = m
            .regions
            .hoppers
            .iter_mut()
            .find(|h| h.id == hopper_id && h.alive)
        else {
            return false;
        };
        h.linked_dock = linked_dock;
        true
    }

    /// Retire or destroy a [`RawHopper`], conserving 100% of its ledger balance.
    pub fn remove_raw_hopper(&mut self, hopper_id: u16, destroyed: bool) -> bool {
        let Some(m) = self.mining.as_mut() else {
            return false;
        };
        let Some(pos) = m
            .regions
            .hoppers
            .iter()
            .position(|h| h.id == hopper_id && h.alive)
        else {
            return false;
        };
        let hopper = m.regions.hoppers.remove(pos);
        // Cancel active crawler trips to this hopper; haul_phase will re-route loaded crawlers.
        let cancelled: Vec<u16> = m
            .regions
            .hopper_trips
            .iter()
            .filter_map(|(&slot, &hid)| (hid == hopper_id).then_some(slot))
            .collect();
        for slot in cancelled {
            m.regions.hopper_trips.remove(&slot);
            let idx = usize::from(slot);
            if let Some(u) = self.units.get_mut(idx) {
                u.motion.stop();
            }
            if let Some(tank) = m.tank(idx) {
                if self.matter.economy.ledger.held(tank) > 0 {
                    m.mark_full(idx);
                }
            }
        }
        for r in &mut m.regions.regions {
            if r.delivery == DeliveryTarget::Hopper(hopper_id) {
                r.delivery = hopper
                    .linked_dock
                    .map_or(DeliveryTarget::Auto, DeliveryTarget::Dock);
            }
        }
        m.regions.cargo_mix.remove(&hopper.container);
        let held = self.matter.economy.ledger.held(hopper.container);
        if held == 0 {
            self.matter.economy.ledger.retire_empty(hopper.container);
            return true;
        }
        let (b_num, b_den) = if destroyed {
            m.reclaim()
                .map_or((0, 1), |_| {
                    let d = m.data().reclaim.unwrap();
                    (d.breach_num, d.breach_den)
                })
        } else {
            (0, 1)
        };
        let (debris_cid, lost, rest) =
            self.matter
                .economy
                .ledger
                .breach(hopper.container, b_num, b_den);
        let _ = self.matter.economy.ledger.release(hopper.container);
        if let Some(rc) = m.reclaim_mut_for_hopper() {
            rc.lost = rc.lost.saturating_add(lost);
        }
        if rest == 0 {
            self.matter.economy.ledger.retire_empty_debris(debris_cid);
        } else {
            // Spill into ContainerBreach if no physical debris body is spawned here,
            // preserving exact Ledger::balanced() without orphan containers.
            self.matter
                .economy
                .ledger
                .sink(debris_cid, rest, Sink::ContainerBreach);
            self.matter.economy.ledger.retire_empty_debris(debris_cid);
            if let Some(rc) = self
                .mining
                .as_mut()
                .and_then(Mining::reclaim_mut_for_hopper)
            {
                rc.lost = rc.lost.saturating_add(rest);
            }
        }
        true
    }

    /// Quarry Train docking API (`trains.md`): pull up to `max_amount` of raw,
    /// unrefined ore from `hopper_id` into `dst_container` (`Kind::Hauler`),
    /// transferring its exact geological stratum mix with zero refining loss.
    pub fn pull_hopper_raw_batch(
        &mut self,
        hopper_id: u16,
        dst_container: ContainerId,
        max_amount: Amount,
    ) -> Amount {
        if max_amount == 0 {
            return 0;
        }
        let Some(m) = self.mining.as_mut() else {
            return 0;
        };
        let Some(src) = m
            .regions
            .hoppers
            .iter()
            .find(|h| h.id == hopper_id && h.alive)
            .map(|h| h.container)
        else {
            return 0;
        };
        if self
            .matter
            .economy
            .ledger
            .try_get(dst_container)
            .is_none_or(|c| !c.alive || c.kind != Kind::Hauler)
        {
            return 0;
        }
        let before = self.matter.economy.ledger.held(src);
        let moved = self
            .matter
            .economy
            .ledger
            .transfer(src, dst_container, max_amount);
        if moved > 0 {
            m.regions
                .transfer_raw_mix(src, dst_container, before, moved);
        }
        moved
    }

    /// Quarry Train docking API (`trains.md`): refine up to `max_amount` of raw
    /// ore from `src_container` (`Kind::Hauler` train wagon) at `dock_slot`
    /// (`GrebenStorage` or `Base`), crediting structural Mass to the side's
    /// `Depot` store, booking `Sink::RefiningLoss`, and crediting any energy-seam
    /// (`19`) power boost to `dock_slot`.
    pub fn refine_raw_container_at_dock(
        &mut self,
        src_container: ContainerId,
        dock_slot: usize,
        max_amount: Amount,
    ) -> Option<(Amount, Amount)> {
        let dock_unit = self.units.get(dock_slot)?;
        if !dock_unit.status.alive || self.unit_under_construction(dock_slot) {
            return None;
        }
        let allied = self.allied(dock_slot);
        let m = self.mining.as_mut()?;
        if m.data().store(dock_unit.kind) == 0
            || matches!(
                dock_unit.kind,
                RangeUnitKind::KilFactoryT1
                    | RangeUnitKind::KilFactoryT2
                    | RangeUnitKind::KilFactoryT3
                    | RangeUnitKind::KilFactoryT4
            )
        {
            return None;
        }
        let c = self.matter.economy.ledger.try_get(src_container)?;
        if !c.alive || c.kind != Kind::Hauler {
            return None;
        }
        let h = m.haul.as_mut()?;
        let store = h.store(allied);
        let bank = h.bank;
        let (unloaded, delivered) = m.regions.refine_at_dock(
            &mut self.matter.economy.ledger,
            &m.data,
            bank,
            src_container,
            store,
            dock_slot as u16,
            max_amount,
        );
        h.unloaded = h.unloaded.saturating_add(unloaded);
        h.delivered = h.delivered.saturating_add(delivered);
        if delivered > 0 {
            self.replication.credit(allied, delivered);
        }
        Some((unloaded, delivered))
    }

    /// Deterministic geological forecast of `[min..max)` down to `floor_y` (`>= 1`),
    /// shared by region creation, periodic survey refresh, and the live UI drag tool.
    pub fn survey_geology(
        &self,
        min: [i32; 2],
        max: [i32; 2],
        floor_y: i32,
    ) -> GeologicalSurvey {
        let lo = [
            min[0].min(max[0]).clamp(1, self.size[0] as i32 - 2),
            min[1].min(max[1]).clamp(1, self.size[2] as i32 - 2),
        ];
        let hi = [
            min[0].max(max[0]).clamp(lo[0] + 1, self.size[0] as i32 - 1),
            min[1].max(max[1]).clamp(lo[1] + 1, self.size[2] as i32 - 1),
        ];
        self.survey_window(lo, hi, floor_y, None)
    }

    /// The beacon owns exactly the horizontal cells inside its inclusive
    /// radius. Vertical reserves remain estimates from stratified sampling.
    pub fn survey_geology_disc(
        &self,
        center: [i32; 2],
        radius: i32,
        floor_y: i32,
    ) -> GeologicalSurvey {
        let lo = center.map(|v| v.saturating_sub(radius).max(1));
        let hi: [i32; 2] = std::array::from_fn(|i| {
            center[i].saturating_add(radius).saturating_add(1).min(self.size[2 * i] as i32 - 1)
        });
        if radius < 0 || lo[0] >= hi[0] || lo[1] >= hi[1] {
            return GeologicalSurvey::default();
        }
        self.survey_window(lo, hi, floor_y, Some(Disc { center, radius }))
    }

    fn survey_window(
        &self,
        lo: [i32; 2],
        hi: [i32; 2],
        floor_y: i32,
        disc: Option<Disc>,
    ) -> GeologicalSurvey {
        let floor_u = floor_y.max(1) as u32;
        let span_x = (hi[0] - lo[0]) as u32;
        let span_z = (hi[1] - lo[1]) as u32;
        // Keep column count bounded (`<= 32 x 32 = 1024`) regardless of region size.
        let step_x = (span_x.div_ceil(32)).max(8);
        let step_z = (span_z.div_ceil(32)).max(8);
        let econ = self.mining.as_ref().map(Mining::data);
        let per_voxel = |m: u16| self.matter.economy.per_voxel(m);
        let mut cursor = voxel::World::mat_cursor();

        let exclusions = self.survey_exclusions(lo, hi).collect::<Vec<_>>();
        let mut strata_iu = [0u64; 5];
        let mut max_surface_y = 1i32;
        let mut min_surface_y = i32::MAX;
        let mut columns = 0u32;

        let mut z0 = lo[1] as u32;
        while z0 < hi[1] as u32 {
            let z1 = (z0 + step_z).min(hi[1] as u32);
            let mut x0 = lo[0] as u32;
            while x0 < hi[0] as u32 {
                let x1 = (x0 + step_x).min(hi[0] as u32);
                let (sx, sz, area) = if let Some(d) = disc {
                    let Some(probe) = d.probe(x0, x1, z0, z1) else {
                        x0 = x1;
                        continue;
                    };
                    probe
                } else {
                    ((x0 + x1) / 2, (z0 + z1) / 2, u64::from(x1 - x0) * u64::from(z1 - z0))
                };
                if self.inside_dig_margin(sx as i32, sz as i32)
                    && !exclusions.iter().any(|g| g.contains(sx as i32, sz as i32))
                {
                    columns += 1;
                    let top = self.world.column_ceiling(sx, sz);
                    max_surface_y = max_surface_y.max(top as i32);
                    min_surface_y = min_surface_y.min(top as i32);
                    if top > floor_u {
                        let y_span = top - floor_u;
                        let y_step = (y_span.div_ceil(48)).max(1);
                        let mut y = floor_u;
                        while y < top {
                            let y_hi = (y + y_step).min(top);
                            let ym = (y + y_hi) / 2;
                            let m = self.world.material_cached(&mut cursor, sx, ym, sz);
                            if m != AIR {
                                let b = bucket_of_material(m);
                                let iu = u64::from(y_hi - y)
                                    .saturating_mul(per_voxel(m))
                                    .saturating_mul(area);
                                strata_iu[b] = strata_iu[b].saturating_add(iu);
                            }
                            y = y_hi;
                        }
                    }
                }
                x0 = x1;
            }
            z0 = z1;
        }
        if min_surface_y == i32::MAX {
            min_surface_y = max_surface_y;
        }

        let bucket_mats = [
            MAT_OVERBURDEN,
            MAT_BEDROCK,
            MAT_ORE_FERRITE,
            MAT_ORE_RICH,
            MAT_ORE_ENERGY,
        ];
        let mut expected_mass_iu = 0u64;
        let mut expected_energy_boost = 0u64;
        for (b, &raw) in strata_iu.iter().enumerate() {
            if raw == 0 {
                continue;
            }
            let (num, den, p_per_m) = econ
                .and_then(|e| e.conversion_for(bucket_mats[b]))
                .unwrap_or((7, 10, 0));
            let mass = (u128::from(raw) * u128::from(num) / u128::from(den.max(1)))
                .min(u128::from(u64::MAX)) as u64;
            expected_mass_iu = expected_mass_iu.saturating_add(mass);
            if p_per_m > 0 {
                let boost = (u128::from(raw) * u128::from(p_per_m) / 1_000_000)
                    .min(u128::from(u64::MAX)) as u64;
                expected_energy_boost = expected_energy_boost.saturating_add(boost);
            }
        }
        GeologicalSurvey {
            strata_iu,
            expected_mass_iu,
            expected_energy_boost,
            max_surface_y,
            min_surface_y,
            columns,
        }
    }

    fn normalize_region_bounds(
        &self,
        cfg: &RangeMiningRegions,
        min: [i32; 2],
        max: [i32; 2],
    ) -> Option<([i32; 2], [i32; 2])> {
        let margin = region_margin();
        let lo = [
            min[0].min(max[0]).max(margin),
            min[1].min(max[1]).max(margin),
        ];
        let hi = [
            min[0].max(max[0]).min(self.size[0] as i32 - margin),
            min[1].max(max[1]).min(self.size[2] as i32 - margin),
        ];
        let sx = hi[0] - lo[0];
        let sz = hi[1] - lo[1];
        if sx < cfg.min_side || sz < cfg.min_side || sx > cfg.max_side || sz > cfg.max_side {
            return None;
        }
        Some((lo, hi))
    }

    fn delivery_valid(&self, allied: bool, target: DeliveryTarget) -> bool {
        let Some(m) = self.mining.as_ref() else {
            return false;
        };
        match target {
            DeliveryTarget::Auto => true,
            DeliveryTarget::Dock(slot) => {
                let idx = usize::from(slot);
                self.units.get(idx).is_some_and(|u| {
                    u.status.alive
                        && self.allied(idx) == allied
                        && m.data().store(u.kind) > 0
                        && !matches!(
                            u.kind,
                            RangeUnitKind::KilFactoryT1
                                | RangeUnitKind::KilFactoryT2
                                | RangeUnitKind::KilFactoryT3
                                | RangeUnitKind::KilFactoryT4
                        )
                })
            }
            DeliveryTarget::Hopper(hid) => m
                .regions
                .hoppers
                .iter()
                .any(|h| h.id == hid && h.alive && h.allied == allied),
        }
    }

    pub(crate) fn create_mining_region_admitted(
        &self,
        phase: battle::Phase,
        allied: bool,
        min: [i32; 2],
        max: [i32; 2],
        delivery: DeliveryTarget,
    ) -> bool {
        if !matches!(phase, battle::Phase::Setup | battle::Phase::Fighting) {
            return false;
        }
        let Some(m) = self.mining.as_ref() else {
            return false;
        };
        if m.haul().is_none() || m.regions.next_region_id == u16::MAX {
            return false;
        }
        let cfg = m.data().regions_config();
        let side_count = m
            .regions
            .regions
            .iter()
            .filter(|r| r.allied == allied)
            .count();
        if side_count >= usize::from(cfg.max_per_side) || !self.delivery_valid(allied, delivery) {
            return false;
        }
        let Some((lo, hi)) = self.normalize_region_bounds(&cfg, min, max) else {
            return false;
        };
        let survey = self.survey_geology(lo, hi, 1);
        survey.columns > 0 && survey.total_raw_iu() > 0
    }

    pub(crate) fn configure_mining_region_will_apply(
        &self,
        phase: battle::Phase,
        allied: bool,
        region_id: u16,
        mode: Option<MiningMode>,
        delivery: Option<DeliveryTarget>,
        paused: Option<bool>,
        finish: bool,
    ) -> bool {
        if !matches!(phase, battle::Phase::Setup | battle::Phase::Fighting) {
            return false;
        }
        if delivery.is_some_and(|d| !self.delivery_valid(allied, d)) {
            return false;
        }
        let Some(r) = self
            .mining
            .as_ref()
            .and_then(|m| {
                m.regions
                    .regions
                    .iter()
                    .find(|r| r.id == region_id && r.allied == allied)
            })
        else {
            return false;
        };
        mode.is_some_and(|next| r.mode != next)
            || delivery.is_some_and(|next| r.delivery != next)
            || paused.is_some_and(|next| r.paused != next)
            || (finish && !r.finishing)
    }

    pub(crate) fn assign_mining_region_will_apply(
        &self,
        phase: battle::Phase,
        allied: bool,
        actor: usize,
        region: Option<u16>,
    ) -> bool {
        if !matches!(phase, battle::Phase::Setup | battle::Phase::Fighting) {
            return false;
        }
        let Some(u) = self.units.get(actor) else {
            return false;
        };
        if !u.status.alive
            || u.kind != RangeUnitKind::Crawler
            || self.allied(actor) != allied
            || self.unit_under_construction(actor)
        {
            return false;
        }
        let Some(m) = self.mining.as_ref() else {
            return false;
        };
        match region {
            Some(rid) => {
                m.regions
                    .regions
                    .iter()
                    .any(|r| r.id == rid && r.allied == allied && !r.finishing)
                    && !m
                        .regions
                        .unit_bindings
                        .get(actor)
                        .copied()
                        .flatten()
                        .is_some_and(|b| b.region == rid && b.pinned)
            }
            None => m
                .regions
                .unit_bindings
                .get(actor)
                .copied()
                .flatten()
                .is_some(),
        }
    }

    pub(crate) fn create_mining_region_inner(
        &mut self,
        allied: bool,
        min: [i32; 2],
        max: [i32; 2],
        mode: MiningMode,
        delivery: DeliveryTarget,
    ) -> Option<u16> {
        let id = self.create_mining_region_with_origin(allied, min, max, mode, delivery, true)?;
        Some(id)
    }

    pub(crate) fn create_ai_mining_region(
        &mut self,
        side: bool,
        min: [i32; 2],
        max: [i32; 2],
        mode: MiningMode,
        delivery: DeliveryTarget,
    ) -> Option<u16> {
        self.create_mining_region_with_origin(side, min, max, mode, delivery, false)
    }

    pub(crate) fn bind_ai_crawler_to_region(&mut self, actor: usize, region_id: u16) -> bool {
        let side = self.allied(actor);
        let Some(u) = self.units.get(actor) else {
            return false;
        };
        if !u.status.alive
            || u.kind != RangeUnitKind::Crawler
            || !u.status.engine
            || !u.crawler_tool_intact()
            || self.unit_under_construction(actor)
            || self.hauling(actor)
        {
            return false;
        }
        let Some(m) = self.mining.as_mut() else {
            return false;
        };
        if m.regions.unit_detached.get(actor).copied().unwrap_or(false)
            || m.regions.unit_bindings.get(actor).copied().flatten().is_some()
        {
            return false;
        }
        let Some(floor) = m
            .regions
            .regions
            .iter()
            .find(|r| r.id == region_id && r.allied == side && !r.paused && !r.finishing)
            .map(|r| r.bench_floor_y)
        else {
            return false;
        };
        m.regions.unit_bindings[actor] = Some(UnitRegionBinding {
            region: region_id,
            pinned: false,
            cell: None,
            floor_y: floor,
        });
        self.battle.actors[actor].order = battle::Order::Hold;
        self.battle.actors[actor].pursuit = 0;
        self.units[actor].motion.stop();
        true
    }

    fn create_mining_region_with_origin(
        &mut self,
        allied: bool,
        min: [i32; 2],
        max: [i32; 2],
        mode: MiningMode,
        delivery: DeliveryTarget,
        player_origin: bool,
    ) -> Option<u16> {
        if !self.create_mining_region_admitted(self.battle.phase, allied, min, max, delivery) {
            return None;
        }
        let cfg = self.mining.as_ref()?.data().regions_config();
        let (lo, hi) = self.normalize_region_bounds(&cfg, min, max)?;
        let survey = self.survey_geology(lo, hi, 1);
        if survey.columns == 0 || survey.total_raw_iu() == 0 {
            return None;
        }
        let initial_top_y = survey.max_surface_y.max(2);
        let bench_floor_y = (initial_top_y - cfg.bench_height).max(1);
        let m = self.mining.as_mut()?;
        let id = m.regions.next_region_id;
        m.regions.next_region_id = m.regions.next_region_id.checked_add(1)?;
        m.regions.regions.push(MiningRegion {
            id,
            allied,
            min: lo,
            max: hi,
            mode,
            delivery,
            paused: false,
            finishing: false,
            initial_top_y,
            bench_floor_y,
            scan_cursor: 0,
            survey_iu: survey.strata_iu,
            extracted_iu: 0,
        });
        if allied && player_origin {
            self.battle.autonomous = false;
        }
        Some(id)
    }

    /// Geotechnical two-lane haul ramp descriptor `(side, center_coord, half_width)`
    /// for wide open-pit `Quarry` regions (`min(span_x, span_z) > 240`, i.e. `> 24.0 m`,
    /// exceeding `2 * dig_reach` from the outer rim).
    /// `side`: `0 = +X (East)`, `1 = -X (West)`, `2 = +Z (South)`, `3 = -Z (North)`.
    pub fn mining_region_haul_ramp(&self, region: &MiningRegion) -> Option<(u8, i32, i32)> {
        if region.mode != MiningMode::Quarry {
            return None;
        }
        let sx = region.max[0] - region.min[0];
        let sz = region.max[1] - region.min[1];
        if sx.min(sz) <= 240 {
            return None;
        }
        let center = region.center();
        let anchor = match region.delivery {
            DeliveryTarget::Hopper(hid) => self
                .mining
                .as_ref()
                .and_then(|m| {
                    m.regions
                        .hoppers
                        .iter()
                        .find(|h| h.id == hid && h.alive)
                        .map(|h| [h.pos[0], h.pos[2]])
                }),
            DeliveryTarget::Dock(slot) => self
                .units
                .get(usize::from(slot))
                .filter(|u| u.status.alive)
                .map(|u| {
                    let p = u.motion.pos.map(fx::Fx::to_int_trunc);
                    [p[0], p[2]]
                }),
            DeliveryTarget::Auto => None,
        }
        .or_else(|| {
            let m = self.mining.as_ref()?;
            (0..self.units.len())
                .filter(|&id| {
                    self.units[id].status.alive
                        && self.allied(id) == region.allied
                        && !self.unit_under_construction(id)
                        && m.data().store(self.units[id].kind) > 0
                        && !matches!(
                            self.units[id].kind,
                            RangeUnitKind::KilFactoryT1
                                | RangeUnitKind::KilFactoryT2
                                | RangeUnitKind::KilFactoryT3
                                | RangeUnitKind::KilFactoryT4
                        )
                })
                .min_by_key(|&id| {
                    let p = self.units[id].motion.pos.map(fx::Fx::to_int_trunc);
                    let dx = i64::from(p[0] - center[0]);
                    let dz = i64::from(p[2] - center[1]);
                    (dx * dx + dz * dz, id)
                })
                .map(|id| {
                    let p = self.units[id].motion.pos.map(fx::Fx::to_int_trunc);
                    [p[0], p[2]]
                })
        })
        .unwrap_or([self.size[0] as i32 / 2, self.size[2] as i32 / 2]);

        let dx = anchor[0] - center[0];
        let dz = anchor[1] - center[1];
        let side = if dx.abs() >= dz.abs() {
            if dx >= 0 { 0 } else { 1 }
        } else if dz >= 0 {
            2
        } else {
            3
        };
        let (edge_min, edge_max) = if side <= 1 {
            (region.min[1], region.max[1])
        } else {
            (region.min[0], region.max[0])
        };
        let mid = (edge_min + edge_max) / 2;
        let hw = ((edge_max - edge_min) / 3).clamp(48, 84);
        Some((side, mid, hw))
    }

    /// Target excavation floor `(floor_y, ramp_priority)` of cell `(cx, cz)` on the
    /// active bench of `region`. Wide quarries (`> 24 m`) automatically preserve a
    /// `1:6` two-lane haul ramp (`<= max_step = 5` per `cell_step = 28`) toward the
    /// delivery side and `1.6 m` stepped geotechnical berms along the other three walls.
    pub(crate) fn quarry_cell_floor_y(
        &self,
        region: &MiningRegion,
        bench_height: i32,
        cx: i32,
        cz: i32,
    ) -> (i32, u8) {
        let base_floor = region.bench_floor_y.max(1);
        let Some((side, mid, hw)) = self.mining_region_haul_ramp(region) else {
            return (base_floor, 0);
        };
        let bore_r = voxel::unit::CRAWLER_BORE_RADIUS;
        let (d_rim, d_lat, d_non_ramp) = match side {
            0 => (
                region.max[0] - cx,
                (cz - mid).abs(),
                (cx - region.min[0])
                    .min(cz - region.min[1])
                    .min(region.max[1] - cz),
            ),
            1 => (
                cx - region.min[0],
                (cz - mid).abs(),
                (region.max[0] - cx)
                    .min(cz - region.min[1])
                    .min(region.max[1] - cz),
            ),
            2 => (
                region.max[1] - cz,
                (cx - mid).abs(),
                (cz - region.min[1])
                    .min(cx - region.min[0])
                    .min(region.max[0] - cx),
            ),
            _ => (
                cz - region.min[1],
                (cx - mid).abs(),
                (region.max[1] - cz)
                    .min(cx - region.min[0])
                    .min(region.max[0] - cx),
            ),
        };
        if d_lat <= hw + bore_r {
            // Apron `28 >= bore_r + 4` keeps the rim entry lip level; `1:6` grade drops
            // at most `floor((d + 28)/6) - floor(d/6) <= 5 == max_step` per `cell_step = 28`.
            let drop = (d_rim - 28).max(0) / 6;
            let ramp_y = (region.initial_top_y - drop).max(base_floor).max(1);
            return (ramp_y, 1);
        }
        let bh = bench_height.max(8);
        let allowed_benches = (d_non_ramp.max(0) / 16) + 1;
        let berm_y = (region.initial_top_y - allowed_benches.saturating_mul(bh))
            .max(base_floor)
            .max(1);
        (berm_y, 0)
    }

    pub(crate) fn remove_mining_region_inner(
        &mut self,
        allied: bool,
        region_id: u16,
    ) -> battle::commands::Outcome {
        use battle::commands::Outcome;
        if !matches!(
            self.battle.phase,
            battle::Phase::Setup | battle::Phase::Fighting
        ) {
            return Outcome::Rejected;
        }
        let Some(m) = self.mining.as_mut() else {
            return Outcome::Rejected;
        };
        let Some(pos) = m
            .regions
            .regions
            .iter()
            .position(|r| r.id == region_id && r.allied == allied)
        else {
            return Outcome::Rejected;
        };
        m.regions.regions.remove(pos);
        let mut released = Vec::new();
        for (slot, bind) in m.regions.unit_bindings.iter_mut().enumerate() {
            if bind.is_some_and(|b| b.region == region_id) {
                *bind = None;
                released.push(slot);
            }
        }
        for slot in released {
            if !self.hauling(slot)
                && matches!(
                    self.battle.actors.get(slot).map(|a| a.order),
                    Some(battle::Order::Dig(_))
                )
            {
                self.battle.actors[slot].order = battle::Order::Hold;
                self.battle.actors[slot].pursuit = 0;
                self.units[slot].motion.stop();
            }
        }
        if allied {
            self.battle.autonomous = false;
        }
        Outcome::Applied
    }

    pub(crate) fn configure_mining_region_inner(
        &mut self,
        allied: bool,
        region_id: u16,
        mode: Option<MiningMode>,
        delivery: Option<DeliveryTarget>,
        paused: Option<bool>,
        finish: bool,
    ) -> battle::commands::Outcome {
        use battle::commands::Outcome;
        if !matches!(
            self.battle.phase,
            battle::Phase::Setup | battle::Phase::Fighting
        ) {
            return Outcome::Rejected;
        }
        if let Some(d) = delivery {
            if !self.delivery_valid(allied, d) {
                return Outcome::Rejected;
            }
        }
        let Some(m) = self.mining.as_mut() else {
            return Outcome::Rejected;
        };
        let Some(r) = m
            .regions
            .regions
            .iter_mut()
            .find(|r| r.id == region_id && r.allied == allied)
        else {
            return Outcome::Rejected;
        };
        let mut changed = false;
        if let Some(next_mode) = mode {
            if r.mode != next_mode {
                r.mode = next_mode;
                r.scan_cursor = 0;
                changed = true;
                for bind in m.regions.unit_bindings.iter_mut().flatten() {
                    if bind.region == region_id {
                        bind.cell = None;
                    }
                }
            }
        }
        if let Some(next_del) = delivery {
            if r.delivery != next_del {
                r.delivery = next_del;
                changed = true;
            }
        }
        if let Some(next_paused) = paused {
            if r.paused != next_paused {
                r.paused = next_paused;
                changed = true;
            }
        }
        if finish && !r.finishing {
            r.finishing = true;
            r.paused = false;
            changed = true;
        }
        if allied && changed {
            self.battle.autonomous = false;
        }
        if changed {
            Outcome::Applied
        } else {
            Outcome::Unchanged
        }
    }

    pub(crate) fn assign_mining_region_inner(
        &mut self,
        allied: bool,
        actor: usize,
        region: Option<u16>,
    ) -> battle::commands::Outcome {
        use battle::commands::Outcome;
        if !matches!(
            self.battle.phase,
            battle::Phase::Setup | battle::Phase::Fighting
        ) {
            return Outcome::Rejected;
        }
        let Some(u) = self.units.get(actor) else {
            return Outcome::Rejected;
        };
        if !u.status.alive
            || u.kind != RangeUnitKind::Crawler
            || self.allied(actor) != allied
            || self.unit_under_construction(actor)
        {
            return Outcome::Rejected;
        }
        let Some(m) = self.mining.as_mut() else {
            return Outcome::Rejected;
        };
        match region {
            Some(rid) => {
                let Some(reg) = m
                    .regions
                    .regions
                    .iter()
                    .find(|r| r.id == rid && r.allied == allied && !r.finishing)
                else {
                    return Outcome::Rejected;
                };
                let floor = reg.bench_floor_y;
                if m.regions.unit_bindings[actor]
                    .is_some_and(|b| b.region == rid && b.pinned)
                {
                    return Outcome::Unchanged;
                }
                m.regions.unit_detached[actor] = false;
                m.regions.unit_bindings[actor] = Some(UnitRegionBinding {
                    region: rid,
                    pinned: true,
                    cell: None,
                    floor_y: floor,
                });
                if !self.hauling(actor) {
                    self.battle.actors[actor].order = battle::Order::Hold;
                    self.battle.actors[actor].pursuit = 0;
                    self.units[actor].motion.stop();
                }
                if allied {
                    self.battle.autonomous = false;
                }
                Outcome::Applied
            }
            None => {
                if m.regions.unit_bindings[actor].is_none() {
                    return Outcome::Unchanged;
                }
                m.regions.unit_bindings[actor] = None;
                m.regions.unit_detached[actor] = true;
                if !self.hauling(actor)
                    && matches!(
                        self.battle.actors[actor].order,
                        battle::Order::Dig(_)
                    )
                {
                    self.battle.actors[actor].order = battle::Order::Hold;
                    self.battle.actors[actor].pursuit = 0;
                    self.units[actor].motion.stop();
                }
                if allied {
                    self.battle.autonomous = false;
                }
                Outcome::Applied
            }
        }
    }

    /// Resolve preferred delivery target for crawler `id` when turning to haul.
    pub(crate) fn preferred_crawler_delivery(&self, id: usize) -> DeliveryTarget {
        let Some(m) = self.mining.as_ref() else {
            return DeliveryTarget::Auto;
        };
        let target = m
            .regions
            .unit_bindings
            .get(id)
            .copied()
            .flatten()
            .and_then(|b| m.regions.regions.iter().find(|r| r.id == b.region))
            .map_or(DeliveryTarget::Auto, |r| r.delivery);
        let allied = self.allied(id);
        match target {
            DeliveryTarget::Hopper(hid) => {
                if let Some(h) = m
                    .regions
                    .hoppers
                    .iter()
                    .find(|h| h.id == hid && h.alive && h.allied == allied)
                {
                    if self.matter.economy.ledger.room(h.container) > 0 {
                        return DeliveryTarget::Hopper(hid);
                    }
                    if let Some(dock) = h.linked_dock {
                        if self.delivery_valid(allied, DeliveryTarget::Dock(dock)) {
                            return DeliveryTarget::Dock(dock);
                        }
                    }
                    // Wait at or fall back only if linked_dock exists; explicit Hopper
                    // without fallback waits for the train to empty the hopper if room == 0?
                    // Better: keep Hopper(hid) so crawler parks at hopper ready to top it off!
                    return DeliveryTarget::Hopper(hid);
                }
                DeliveryTarget::Auto
            }
            DeliveryTarget::Dock(dock) => {
                if self.delivery_valid(allied, DeliveryTarget::Dock(dock)) {
                    DeliveryTarget::Dock(dock)
                } else {
                    DeliveryTarget::Auto
                }
            }
            DeliveryTarget::Auto => {
                // In Auto mode, prefer a local RawHopper within `hopper_local_reach`
                // that currently has room and is closer than any storage dock.
                let reach = i64::from(m.data().regions_config().hopper_local_reach);
                let pos = self.units[id].motion.pos.map(fx::Fx::to_int_trunc);
                let best_hopper = m
                    .regions
                    .hoppers
                    .iter()
                    .filter(|h| {
                        h.alive
                            && h.allied == allied
                            && self.matter.economy.ledger.room(h.container) > 0
                    })
                    .filter_map(|h| {
                        let dx = i64::from(h.pos[0] - pos[0]);
                        let dz = i64::from(h.pos[2] - pos[2]);
                        let d2 = dx * dx + dz * dz;
                        (d2 <= reach * reach).then_some((d2, h.id))
                    })
                    .min();
                if let Some((h_d2, hid)) = best_hopper {
                    let closer_dock = (0..self.units.len()).any(|d| {
                        self.delivery_valid(allied, DeliveryTarget::Dock(d as u16)) && {
                            let dp = self.units[d].motion.pos.map(fx::Fx::to_int_trunc);
                            let dx = i64::from(dp[0] - pos[0]);
                            let dz = i64::from(dp[2] - pos[2]);
                            dx * dx + dz * dz < h_d2
                        }
                    });
                    if !closer_dock {
                        return DeliveryTarget::Hopper(hid);
                    }
                }
                DeliveryTarget::Auto
            }
        }
    }

    fn column_ore_floor(
        &self,
        cursor: &mut voxel::world::MatCursor,
        x: i32,
        z: i32,
        top_y: u32,
    ) -> Option<(i32, u8)> {
        if top_y <= 1 {
            return None;
        }
        let mut lowest: Option<u32> = None;
        let mut best_tier = 3u8;
        for y in 1..top_y {
            let m = self.world.material_cached(cursor, x as u32, y, z as u32);
            let tier = match m {
                MAT_ORE_RICH => 0,
                MAT_ORE_FERRITE => 1,
                MAT_ORE_ENERGY => 2,
                _ => continue,
            };
            lowest.get_or_insert(y);
            best_tier = best_tier.min(tier);
        }
        lowest.map(|y| (y.max(1) as i32, best_tier))
    }

    /// Runs once per tick right before `dig_phase()`:
    /// 1. Burns active dock energy reserves (`dock_energy_boost_per_tick`).
    /// 2. Steps completed `Quarry` benches down and marks exhausted regions `finishing`.
    /// 3. Auto-assigns idle crawlers under `assign_searches_per_tick`.
    /// 4. Dispatches region-bound crawlers seamlessly from cell to cell across the bench.
    pub(crate) fn regions_pre_dig_phase(&mut self) {
        if !matches!(
            self.battle.phase,
            battle::Phase::Setup | battle::Phase::Fighting
        ) {
            return;
        }
        let Some(cfg) = self.mining.as_ref().map(|m| m.data().regions_config()) else {
            return;
        };

        // 1. Drain dock energy reserves for living finished docks.
        let active_docks: Vec<u16> = self
            .mining
            .as_ref()
            .unwrap()
            .regions
            .dock_energy_reserve
            .keys()
            .copied()
            .filter(|&slot| {
                let id = usize::from(slot);
                self.units.get(id).is_some_and(|u| u.status.alive)
                    && !self.unit_under_construction(id)
            })
            .collect();
        if !active_docks.is_empty() {
            let m = self.mining.as_mut().unwrap();
            for slot in active_docks {
                if let Some(res) = m.regions.dock_energy_reserve.get_mut(&slot) {
                    let burn = (*res).min(cfg.dock_energy_boost_per_tick);
                    *res -= burn;
                    if *res == 0 {
                        m.regions.dock_energy_reserve.remove(&slot);
                    }
                }
            }
        }

        if self.mining.as_ref().unwrap().regions.regions.is_empty() {
            return;
        }

        // 2. Clean bindings of dead units or invalid regions.
        {
            let units_len = self.units.len();
            let m = self.mining.as_mut().unwrap();
            for id in 0..units_len {
                if !self.units[id].status.alive
                    || self.units[id].kind != RangeUnitKind::Crawler
                {
                    m.regions.unit_bindings[id] = None;
                    m.regions.unit_detached[id] = false;
                    m.regions.hopper_trips.remove(&(id as u16));
                    continue;
                }
                if let Some(bind) = m.regions.unit_bindings[id] {
                    if !m.regions.regions.iter().any(|r| r.id == bind.region) {
                        m.regions.unit_bindings[id] = None;
                    }
                }
            }
        }

        // 3. Bounded column scan: advance Quarry benches & detect exhausted regions.
        let mut scan_budget = cfg.scan_columns_per_tick as usize;
        let step = cfg.cell_step.max(12);
        let bore_r = voxel::unit::CRAWLER_BORE_RADIUS;
        let region_ids: Vec<u16> = self
            .mining
            .as_ref()
            .unwrap()
            .regions
            .regions
            .iter()
            .map(|r| r.id)
            .collect();
        let mut cursor = voxel::World::mat_cursor();

        for rid in region_ids {
            if scan_budget == 0 {
                break;
            }
            let reg_snapshot = self
                .mining
                .as_ref()
                .unwrap()
                .regions
                .regions
                .iter()
                .find(|r| r.id == rid)
                .unwrap()
                .clone();
            let (min, max, mode, paused, finishing) = (
                reg_snapshot.min,
                reg_snapshot.max,
                reg_snapshot.mode,
                reg_snapshot.paused,
                reg_snapshot.finishing,
            );
            let mut bench_floor_y = reg_snapshot.bench_floor_y;
            let mut scan_cursor = reg_snapshot.scan_cursor;
            if paused || finishing {
                continue;
            }
            let nx = ((max[0] - min[0]).max(1) + step - 1) / step;
            let nz = ((max[1] - min[1]).max(1) + step - 1) / step;
            let total_cells = (nx * nz).max(1) as u32;
            if scan_cursor > total_cells {
                scan_cursor = 0;
            }
            let mut used = 0usize;
            let mut found_work_on_bench = false;
            while scan_cursor < total_cells && used < scan_budget {
                used += 1;
                let idx = scan_cursor as i32;
                let gx = idx % nx;
                let gz = idx / nx;
                let cx = (min[0] + gx * step + step / 2).min(max[0] - 1);
                let cz = (min[1] + gz * step + step / 2).min(max[1] - 1);
                if !self.column_safe_for_region_dig(cx, cz) {
                    scan_cursor += 1;
                    continue;
                }
                let cell_has_work = match mode {
                    MiningMode::Quarry => {
                        let (cell_floor, _) =
                            self.quarry_cell_floor_y(&reg_snapshot, cfg.bench_height, cx, cz);
                        super::bore_surface(&self.world, cx, cz, bore_r, self.world.ny as i32)
                            > cell_floor
                    }
                    MiningMode::OreOnly => {
                        let top = self.world.column_ceiling(cx as u32, cz as u32);
                        self.column_ore_floor(&mut cursor, cx, cz, top)
                            .is_some_and(|(ore_floor, _)| {
                                super::bore_surface(
                                    &self.world,
                                    cx,
                                    cz,
                                    bore_r,
                                    self.world.ny as i32,
                                ) > ore_floor
                            })
                    }
                };
                if cell_has_work {
                    found_work_on_bench = true;
                    break;
                }
                scan_cursor += 1;
            }
            scan_budget = scan_budget.saturating_sub(used);

            let any_inflight_in_region = {
                let m = self.mining.as_ref().unwrap();
                m.regions
                    .unit_bindings
                    .iter()
                    .enumerate()
                    .any(|(uid, b)| {
                        b.is_some_and(|bind| bind.region == rid) && m.reserved(uid) > 0
                    })
            };

            let refresh_survey = self.tick % 30 == u32::from(rid) % 30;
            let next_survey = refresh_survey.then(|| self.survey_geology(min, max, 1).strata_iu);

            let m = self.mining.as_mut().unwrap();
            if let Some(r) = m.regions.regions.iter_mut().find(|r| r.id == rid) {
                r.scan_cursor = scan_cursor;
                if let Some(sv) = next_survey {
                    r.survey_iu = sv;
                }
                if !found_work_on_bench && scan_cursor >= total_cells {
                    if any_inflight_in_region {
                        // Wait for in-flight dig edits to drain, then sweep once more cleanly.
                        r.scan_cursor = 0;
                    } else {
                        match mode {
                            MiningMode::Quarry if bench_floor_y > 1 => {
                                bench_floor_y = (bench_floor_y - cfg.bench_height).max(1);
                                r.bench_floor_y = bench_floor_y;
                                r.scan_cursor = 0;
                                for bind in m.regions.unit_bindings.iter_mut().flatten() {
                                    if bind.region == rid {
                                        bind.floor_y = bench_floor_y;
                                        bind.cell = None;
                                    }
                                }
                            }
                            _ => {
                                r.finishing = true;
                                r.survey_iu = [0; 5];
                            }
                        }
                    }
                }
            }
        }

        // 4. Auto-pickup of idle, non-detached crawlers under `assign_searches_per_tick`.
        let idle_crawlers: Vec<usize> = (0..self.units.len())
            .filter(|&id| {
                let u = &self.units[id];
                u.status.alive
                    && u.kind == RangeUnitKind::Crawler
                    && u.status.engine
                    && u.crawler_tool_intact()
                    && !self.unit_under_construction(id)
                    && !self.hauling(id)
                    && u.motion.pilot.is_none()
                    && u.motion.destination.is_none()
                    && self.order_queue(id).is_empty()
                    && matches!(
                        self.battle.actors.get(id).map(|a| a.order),
                        Some(battle::Order::Hold | battle::Order::Auto)
                    )
                    && {
                        let m = self.mining.as_ref().unwrap();
                        m.regions.unit_bindings[id].is_none() && !m.regions.unit_detached[id]
                    }
            })
            .collect();
        if !idle_crawlers.is_empty() {
            let take = (cfg.assign_searches_per_tick as usize).min(idle_crawlers.len());
            let start = (u64::from(self.tick) * take as u64 % idle_crawlers.len() as u64) as usize;
            for s in 0..take {
                let cid = idle_crawlers[(start + s) % idle_crawlers.len()];
                let side = self.allied(cid);
                let pos = self.units[cid].motion.pos.map(fx::Fx::to_int_trunc);
                let best_reg = self
                    .mining
                    .as_ref()
                    .unwrap()
                    .regions
                    .regions
                    .iter()
                    .filter(|r| r.allied == side && !r.paused && !r.finishing)
                    .min_by_key(|r| {
                        let c = r.center();
                        let dx = i64::from(c[0] - pos[0]);
                        let dz = i64::from(c[1] - pos[2]);
                        // Lightly balance crawlers across active regions when distances are comparable.
                        let assigned = self.mining_region_crawler_count(r.id) as i64;
                        (dx * dx + dz * dz + assigned * 180_000, r.id)
                    })
                    .map(|r| (r.id, r.bench_floor_y));
                if let Some((rid, floor)) = best_reg {
                    self.mining.as_mut().unwrap().regions.unit_bindings[cid] =
                        Some(UnitRegionBinding {
                            region: rid,
                            pinned: false,
                            cell: None,
                            floor_y: floor,
                        });
                }
            }
        }

        // 5. Dispatch bound crawlers across cells on their region's active bench.
        let dig_reach = self
            .mining
            .as_ref()
            .and_then(|m| m.data().kind(RangeUnitKind::Crawler).map(|k| k.dig_reach))
            .unwrap_or(0);
        let bound_crawlers: Vec<usize> = (0..self.units.len())
            .filter(|&id| {
                self.mining.as_ref().unwrap().regions.unit_bindings[id].is_some()
            })
            .collect();

        for cid in bound_crawlers {
            if self.hauling(cid) || !self.units[cid].status.alive {
                continue;
            }
            let bind = self.mining.as_ref().unwrap().regions.unit_bindings[cid].unwrap();
            let Some(reg_snapshot) = self
                .mining
                .as_ref()
                .unwrap()
                .regions
                .regions
                .iter()
                .find(|r| r.id == bind.region)
                .cloned()
            else {
                continue;
            };
            let (min, max, mode, paused, finishing, bench_floor_y, frontier_cursor) = (
                reg_snapshot.min,
                reg_snapshot.max,
                reg_snapshot.mode,
                reg_snapshot.paused,
                reg_snapshot.finishing,
                reg_snapshot.bench_floor_y,
                reg_snapshot.scan_cursor,
            );
            let inflight = self.mining.as_ref().unwrap().reserved(cid);
            let tank_held = self.tank_held(cid).unwrap_or(0);

            if paused {
                if inflight == 0
                    && matches!(self.battle.actors[cid].order, battle::Order::Dig(_))
                {
                    self.battle.actors[cid].order = battle::Order::Hold;
                    self.battle.actors[cid].pursuit = 0;
                    self.units[cid].motion.stop();
                }
                continue;
            }

            // Check whether current claimed cell still has reachable rock above `bind.floor_y`.
            let cell_active = bind.cell.is_some_and(|[cx, cz]| {
                if !self.column_safe_for_region_dig(cx, cz) {
                    return false;
                }
                let surf = super::bore_surface(&self.world, cx, cz, bore_r, self.world.ny as i32);
                if surf <= bind.floor_y {
                    return false;
                }
                let top = self.world.column_ceiling(cx as u32, cz as u32) as i32;
                let face = [cx, (top - 1).max(1), cz];
                super::within(&self.units[cid], face, dig_reach)
                    || self.units[cid].motion.destination.is_some()
                    || self.dig_approach(cid, face).is_some()
            });

            if cell_active {
                let [cx, cz] = bind.cell.unwrap();
                if !matches!(self.battle.actors[cid].order, battle::Order::Dig(f) if f[0] == cx && f[2] == cz)
                {
                    let top = self.world.column_ceiling(cx as u32, cz as u32) as i32;
                    let face = [cx, (top - 1).max(1), cz];
                    self.battle.actors[cid].order = battle::Order::Dig(face);
                    self.battle.actors[cid].pursuit = 0;
                    if let Some(to) = self.dig_approach(cid, face) {
                        self.units[cid].motion.queue_move(&self.world, to);
                    }
                }
                continue;
            }

            // Wait for any in-flight edits from the finishing cut to drain first.
            if inflight > 0 {
                continue;
            }

            if finishing {
                self.mining.as_mut().unwrap().regions.unit_bindings[cid]
                    .as_mut()
                    .unwrap()
                    .cell = None;
                if tank_held > 0 {
                    self.battle.actors[cid].order = battle::Order::Hold;
                    self.battle.actors[cid].pursuit = 0;
                    self.mining.as_mut().unwrap().mark_full(cid);
                } else {
                    self.mining.as_mut().unwrap().regions.unit_bindings[cid] = None;
                    self.battle.actors[cid].order = battle::Order::Hold;
                    self.battle.actors[cid].pursuit = 0;
                    // Pull clear of any GrebenStorage intake bay after final unload so
                    // sibling crawlers (especially wide Foundry chassis) are never blocked.
                    let upos = self.units[cid].motion.pos.map(fx::Fx::to_int_trunc);
                    let blocking_bay = (0..self.units.len()).find_map(|did| {
                        let bays = self.greben_crawler_bays(did)?;
                        bays.into_iter().find_map(|bay| {
                            let dx = i64::from(upos[0] - bay[0]);
                            let dz = i64::from(upos[2] - bay[1]);
                            (dx * dx + dz * dz <= 150 * 150).then_some((did, bay))
                        })
                    });
                    if let Some((did, bay)) = blocking_bay {
                        let dock = &self.units[did];
                        let out_d = fx::Fx::from_int(180);
                        let lat_d = fx::Fx::from_int(if cid % 2 == 0 { -90 } else { 90 });
                        let sx = (bay[0]
                            - dock.pose.x.x.mul(out_d).to_int_trunc()
                            + dock.pose.z.x.mul(lat_d).to_int_trunc())
                        .clamp(48, self.size[0] as i32 - 48);
                        let sz = (bay[1]
                            - dock.pose.x.z.mul(out_d).to_int_trunc()
                            + dock.pose.z.z.mul(lat_d).to_int_trunc())
                        .clamp(48, self.size[2] as i32 - 48);
                        self.units[cid].motion.queue_move(&self.world, [sx, sz]);
                    } else {
                        self.units[cid].motion.stop();
                    }
                }
                continue;
            }

            // Select next unclaimed safe & reachable cell on this region's active bench.
            let other_claims: Vec<[i32; 2]> = self
                .mining
                .as_ref()
                .unwrap()
                .regions
                .unit_bindings
                .iter()
                .enumerate()
                .filter_map(|(oid, ob)| {
                    (oid != cid)
                        .then_some(*ob)
                        .flatten()
                        .filter(|b| b.region == bind.region)
                        .and_then(|b| b.cell)
                })
                .collect();

            let pos = self.units[cid].motion.pos.map(fx::Fx::to_int_trunc);
            let nx = ((max[0] - min[0]).max(1) + step - 1) / step;
            let nz = ((max[1] - min[1]).max(1) + step - 1) / step;
            let total = (nx * nz).max(1) as usize;
            // Bounded search window: 192 local cells around crawler + 64 frontier cells from `scan_cursor`.
            let max_candidates = total.min(256);
            let local_window = max_candidates.min(192);
            let start_gx = ((pos[0] - min[0]).div_euclid(step)).clamp(0, nx - 1);
            let start_gz = ((pos[2] - min[1]).div_euclid(step)).clamp(0, nz - 1);
            let start_idx = (start_gz * nx + start_gx) as usize;
            let frontier_idx = (frontier_cursor as usize) % total;

            let mut candidates: Vec<((u8, u8, u8, i64, i32, i32), [i32; 2], i32, i32)> =
                Vec::new();
            for k in 0..max_candidates {
                let idx = if max_candidates == total {
                    k
                } else if k < local_window {
                    let delta = if k % 2 == 0 {
                        k / 2
                    } else {
                        total - k.div_ceil(2)
                    };
                    (start_idx + delta) % total
                } else {
                    (frontier_idx + (k - local_window)) % total
                };
                let gx = idx as i32 % nx;
                let gz = idx as i32 / nx;
                let cx = (min[0] + gx * step + step / 2).min(max[0] - 1);
                let cz = (min[1] + gz * step + step / 2).min(max[1] - 1);
                if other_claims.contains(&[cx, cz])
                    || candidates.iter().any(|&(_, c, _, _)| c == [cx, cz])
                    || !self.column_safe_for_region_dig(cx, cz)
                {
                    continue;
                }
                let (target_floor, ore_tier, ramp_tier) = match mode {
                    MiningMode::Quarry => {
                        let (fl, is_ramp) =
                            self.quarry_cell_floor_y(&reg_snapshot, cfg.bench_height, cx, cz);
                        (fl, 0u8, is_ramp)
                    }
                    MiningMode::OreOnly => {
                        let top = self.world.column_ceiling(cx as u32, cz as u32);
                        let Some((fl, tier)) = self.column_ore_floor(&mut cursor, cx, cz, top)
                        else {
                            continue;
                        };
                        (fl, tier, 0u8)
                    }
                };
                let surf = super::bore_surface(&self.world, cx, cz, bore_r, self.world.ny as i32);
                if surf <= target_floor {
                    continue;
                }
                let crowded = u8::from(other_claims.iter().any(|&[ox, oz]| {
                    let dx = i64::from(cx - ox);
                    let dz = i64::from(cz - oz);
                    dx * dx + dz * dz < i64::from(bore_r * 2).pow(2)
                }));
                let dx = i64::from(cx - pos[0]);
                let dz = i64::from(cz - pos[2]);
                let score = (ore_tier, ramp_tier, crowded, dx * dx + dz * dz, gz, gx);
                candidates.push((score, [cx, cz], target_floor, surf));
            }
            candidates.sort_by_key(|c| c.0);

            // Probe navigable approach on up to 8 top-ranked candidates so unreachable
            // cliff/water cells never stall a crawler or block bench advancement.
            let mut chosen: Option<([i32; 2], i32, [i32; 3], Option<[i32; 2]>)> = None;
            for &(_, [cx, cz], target_floor, surf) in candidates.iter().take(8) {
                let face = [cx, (surf - 1).max(1), cz];
                if super::within(&self.units[cid], face, dig_reach) {
                    chosen = Some(([cx, cz], target_floor, face, None));
                    break;
                }
                if let Some(to) = self.dig_approach(cid, face) {
                    chosen = Some(([cx, cz], target_floor, face, Some(to)));
                    break;
                }
            }

            if let Some(([cx, cz], target_floor, face, approach)) = chosen {
                {
                    let b = self.mining.as_mut().unwrap().regions.unit_bindings[cid]
                        .as_mut()
                        .unwrap();
                    b.cell = Some([cx, cz]);
                    b.floor_y = target_floor;
                }
                self.battle.actors[cid].order = battle::Order::Dig(face);
                self.battle.actors[cid].pursuit = 0;
                if let Some(to) = approach {
                    self.units[cid].motion.queue_move(&self.world, to);
                }
            } else {
                self.mining.as_mut().unwrap().regions.unit_bindings[cid]
                    .as_mut()
                    .unwrap()
                    .cell = None;
                if matches!(self.battle.actors[cid].order, battle::Order::Dig(_)) {
                    self.battle.actors[cid].order = battle::Order::Hold;
                    self.battle.actors[cid].pursuit = 0;
                    self.units[cid].motion.stop();
                }
                // If no sibling holds a claim on this bench and we carry partial ore at the bottom, flush it.
                if other_claims.is_empty()
                    && tank_held > 0
                    && (mode == MiningMode::OreOnly || bench_floor_y <= 1)
                {
                    self.mining.as_mut().unwrap().mark_full(cid);
                }
            }
        }

        // 5b. Deadlock guard: if an active region has >= 1 operational bound crawler
        // and ALL bound crawlers on that region have `cell == None`, `!hauling`, and
        // `inflight == 0` after scanning the bench, any remaining uncut columns on
        // this bench are unreachable — step down to the next bench or finish cleanly.
        let stalled_regions: Vec<u16> = self
            .mining
            .as_ref()
            .unwrap()
            .regions
            .regions
            .iter()
            .filter(|r| !r.paused && !r.finishing)
            .filter_map(|r| {
                let step_nx = ((r.max[0] - r.min[0]).max(1) + step - 1) / step;
                let step_nz = ((r.max[1] - r.min[1]).max(1) + step - 1) / step;
                let total = (step_nx * step_nz).max(1);
                // Only trigger unreachable-remainder step-down when either the region
                // fits in the 256-cell probe window or `scan_cursor` already swept past work.
                if total > 256 && r.scan_cursor < total as u32 {
                    return None;
                }
                let m = self.mining.as_ref().unwrap();
                let mut active_workers = 0usize;
                for (uid, ob) in m.regions.unit_bindings.iter().enumerate() {
                    let Some(b) = ob else {
                        continue;
                    };
                    if b.region != r.id {
                        continue;
                    }
                    let u = &self.units[uid];
                    if !u.status.alive || !u.status.engine || !u.crawler_tool_intact() {
                        continue;
                    }
                    active_workers += 1;
                    if b.cell.is_some() || self.hauling(uid) || m.reserved(uid) > 0 {
                        return None;
                    }
                }
                (active_workers > 0).then_some(r.id)
            })
            .collect();
        if !stalled_regions.is_empty() {
            for rid in stalled_regions {
                let mut finish_flush_slots = Vec::new();
                {
                    let m = self.mining.as_mut().unwrap();
                    if let Some(r) = m.regions.regions.iter_mut().find(|r| r.id == rid) {
                        match r.mode {
                            MiningMode::Quarry if r.bench_floor_y > 1 => {
                                let next_floor = (r.bench_floor_y - cfg.bench_height).max(1);
                                r.bench_floor_y = next_floor;
                                r.scan_cursor = 0;
                                for bind in m.regions.unit_bindings.iter_mut().flatten() {
                                    if bind.region == rid {
                                        bind.floor_y = next_floor;
                                        bind.cell = None;
                                    }
                                }
                            }
                            _ => {
                                r.finishing = true;
                                for (uid, ob) in m.regions.unit_bindings.iter().enumerate() {
                                    if ob.is_some_and(|b| b.region == rid) {
                                        finish_flush_slots.push(uid);
                                    }
                                }
                            }
                        }
                    }
                }
                for uid in finish_flush_slots {
                    if self.tank_held(uid).unwrap_or(0) > 0 {
                        self.mining.as_mut().unwrap().mark_full(uid);
                    }
                }
            }
        }

        // 6. Retire `finishing` regions once all assigned crawlers have unloaded and detached.
        let retire_ids: Vec<u16> = self
            .mining
            .as_ref()
            .unwrap()
            .regions
            .regions
            .iter()
            .filter(|r| r.finishing)
            .filter_map(|r| {
                let busy = self
                    .mining
                    .as_ref()
                    .unwrap()
                    .regions
                    .unit_bindings
                    .iter()
                    .enumerate()
                    .any(|(uid, b)| {
                        b.is_some_and(|bind| bind.region == r.id)
                            && (self.hauling(uid)
                                || self.tank_held(uid).unwrap_or(0) > 0
                                || self.mining.as_ref().unwrap().reserved(uid) > 0)
                    });
                (!busy).then_some(r.id)
            })
            .collect();
        if !retire_ids.is_empty() {
            let m = self.mining.as_mut().unwrap();
            for rid in retire_ids {
                m.regions.regions.retain(|r| r.id != rid);
                for bind in &mut m.regions.unit_bindings {
                    if bind.is_some_and(|b| b.region == rid) {
                        *bind = None;
                    }
                }
            }
        }
    }

    /// Execute raw-ore hauling trips targeting [`RawHopper`]s before dock `haul_phase()`.
    /// Crawlers assigned to a hopper keep `Haul::legs[id] == Leg::Digging` and
    /// transfer raw matter + `CargoMix` into `hopper.container` with zero refining.
    pub(crate) fn hopper_haul_phase(&mut self, full_flags: &mut [bool]) {
        if !matches!(
            self.battle.phase,
            battle::Phase::Setup | battle::Phase::Fighting
        ) {
            return;
        }
        let has_hoppers = self
            .mining
            .as_ref()
            .is_some_and(|m| !m.regions.hoppers.is_empty() || !m.regions.hopper_trips.is_empty());
        if !has_hoppers {
            return;
        }

        // Start new hopper trips for crawlers marked full this tick whose preferred delivery is a Hopper.
        for id in 0..self.units.len() {
            if !full_flags.get(id).copied().unwrap_or(false) {
                continue;
            }
            if !self.units[id].status.alive || self.units[id].kind != RangeUnitKind::Crawler {
                continue;
            }
            let (Some(tank), inflight) = ({
                let m = self.mining.as_ref().unwrap();
                (m.tank(id), m.reserved(id))
            }) else {
                continue;
            };
            if inflight > 0 || self.matter.economy.ledger.held(tank) == 0 {
                continue;
            }
            if let DeliveryTarget::Hopper(hid) = self.preferred_crawler_delivery(id) {
                full_flags[id] = false;
                self.mining
                    .as_mut()
                    .unwrap()
                    .regions
                    .hopper_trips
                    .insert(id as u16, hid);
            }
        }

        self.sync_cargo_mix_to_ledger();

        let active_trips: Vec<(u16, u16)> = self
            .mining
            .as_ref()
            .unwrap()
            .regions
            .hopper_trips
            .iter()
            .map(|(&s, &h)| (s, h))
            .collect();
        if active_trips.is_empty() {
            return;
        }

        let unload_reach = self
            .mining
            .as_ref()
            .and_then(|m| m.data().bank.map(|b| i64::from(b.unload_reach)))
            .unwrap_or(100);
        let unload_ticks = self
            .mining
            .as_ref()
            .and_then(|m| m.data().balance.as_ref().map(|b| b.crawler_unload_ticks))
            .unwrap_or_else(|| modding::range_economy::Balance::legacy().crawler_unload_ticks);

        let mut returned = Vec::new();
        for (slot, hid) in active_trips {
            let id = usize::from(slot);
            if id >= self.units.len() || !self.units[id].status.alive {
                self.mining.as_mut().unwrap().regions.hopper_trips.remove(&slot);
                continue;
            }
            let allied = self.allied(id);
            let hopper_info = self
                .mining
                .as_ref()
                .unwrap()
                .regions
                .hoppers
                .iter()
                .find(|h| h.id == hid && h.alive && h.allied == allied)
                .map(|h| (h.pos, h.container, h.linked_dock));
            let Some((hpos, hcid, linked_dock)) = hopper_info else {
                // Hopper disappeared: hand off to normal dock haul.
                self.mining.as_mut().unwrap().regions.hopper_trips.remove(&slot);
                self.units[id].motion.stop();
                full_flags[id] = true;
                continue;
            };
            let Some(tank) = self.mining.as_ref().unwrap().tank(id) else {
                self.mining.as_mut().unwrap().regions.hopper_trips.remove(&slot);
                continue;
            };
            let cargo = self.matter.economy.ledger.held(tank);
            if cargo == 0 {
                self.mining.as_mut().unwrap().regions.hopper_trips.remove(&slot);
                returned.push(id);
                continue;
            }
            // If hopper is full and has a valid linked fallback dock, redirect cleanly!
            if self.matter.economy.ledger.room(hcid) == 0 {
                if let Some(dock) = linked_dock {
                    if self.delivery_valid(allied, DeliveryTarget::Dock(dock)) {
                        self.mining.as_mut().unwrap().regions.hopper_trips.remove(&slot);
                        self.units[id].motion.stop();
                        full_flags[id] = true;
                        continue;
                    }
                }
            }

            let target_xz = [hpos[0], hpos[2]];
            let upos = self.units[id].motion.pos.map(fx::Fx::to_int_trunc);
            let dx = i64::from(upos[0] - target_xz[0]);
            let dz = i64::from(upos[2] - target_xz[1]);
            if dx * dx + dz * dz > unload_reach * unload_reach {
                if !self.units[id].motion.recovering()
                    && self.units[id].motion.destination != Some(target_xz)
                {
                    self.units[id].motion.queue_move(&self.world, target_xz);
                }
                continue;
            }
            if self.units[id].motion.destination.is_some() {
                self.units[id].motion.stop();
            }

            let cap = self.matter.economy.ledger.get(tank).cap;
            let limit = (cap / u64::from(unload_ticks.max(1))).max(1);
            let before = self.matter.economy.ledger.held(tank);
            let moved = self.matter.economy.ledger.transfer(tank, hcid, limit);
            if moved > 0 {
                self.mining
                    .as_mut()
                    .unwrap()
                    .regions
                    .transfer_raw_mix(tank, hcid, before, moved);
            }
            if self.matter.economy.ledger.held(tank) == 0 {
                self.mining.as_mut().unwrap().regions.hopper_trips.remove(&slot);
                returned.push(id);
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
        self.sync_cargo_mix_to_ledger();
    }

    pub(crate) fn sync_cargo_mix_to_ledger(&mut self) {
        if let Some(m) = self.mining.as_mut() {
            m.regions.sync_all_mix_to_ledger(&self.matter.economy.ledger);
        }
    }
}

/// Pure helper usable by UI/preview without an allocated `BlastRange`: estimates
/// strata composition from a `RangeLayout` directly when `layout.strata` is present.
pub fn preview_layout_strata(
    layout: &RangeLayout,
    min: [i32; 2],
    max: [i32; 2],
) -> Option<[u64; 5]> {
    let strata = layout.strata.as_ref()?;
    let lo = [
        min[0].min(max[0]).clamp(1, layout.size[0] as i32 - 2) as u32,
        min[1].min(max[1]).clamp(1, layout.size[2] as i32 - 2) as u32,
    ];
    let hi = [
        min[0].max(max[0]).clamp(lo[0] as i32 + 1, layout.size[0] as i32 - 1) as u32,
        min[1].max(max[1]).clamp(lo[1] as i32 + 1, layout.size[2] as i32 - 1) as u32,
    ];
    let step_x = ((hi[0] - lo[0]).div_ceil(16)).max(8);
    let step_z = ((hi[1] - lo[1]).div_ceil(16)).max(8);
    let gl = layout.ground_level.max(2) as u32;
    let mut counts = [0u64; 5];
    let mut z0 = lo[1];
    while z0 < hi[1] {
        let z1 = (z0 + step_z).min(hi[1]);
        let mut x0 = lo[0];
        while x0 < hi[0] {
            let x1 = (x0 + step_x).min(hi[0]);
            let area = u64::from(x1 - x0) * u64::from(z1 - z0);
            let c = strata
                .column_profile((x0 + x1) / 2, (z0 + z1) / 2, gl, layout.ground_level, layout.size, false)
                .count_range(1, gl - 1);
            for b in 0..5 {
                counts[b] = counts[b].saturating_add(u64::from(c[b]) * area);
            }
            x0 = x1;
        }
        z0 = z1;
    }
    Some(counts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blast::{
        battle::commands::{
            runtime::{read_recorded_command, save_recorded_command},
            Command, Outcome,
        },
        ExplosionConfig,
    };
    use modding::range::{RangeBlock, RangeStrata, RangeUnitDef};

    fn test_config() -> ExplosionConfig {
        ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap()
    }

    #[test]
    fn beacon_excludes_corner_ore_without_changing_the_quarry_or_the_world() {
        let r = quarry_arena(false);
        let before = r.state_hash();
        // Both authored seams end at (339,339). The box includes that
        // corner but even its nearest ore cell is more than 60 cells away.
        let rect = r.survey_geology([330, 330], [451, 451], 16);
        assert!(rect.strata_iu[2] > 0 && rect.strata_iu[4] > 0);
        let scan = r.survey_geology_disc([390, 390], 60, 16);
        assert!(scan.columns > 0 && scan.columns <= 1024);
        assert_eq!(&scan.strata_iu[2..], &[0; 3]);
        assert_eq!(scan.expected_energy_boost, 0);
        let over_ore = r.survey_geology_disc([260, 260], 60, 16);
        assert!(over_ore.strata_iu[2] > 0 && over_ore.strata_iu[4] > 0);
        assert_eq!(rect, r.survey_geology([451, 451], [330, 330], 16));
        assert_eq!(r.survey_geology_disc([0, 0], -1, 16), GeologicalSurvey::default());
        assert_eq!(r.state_hash(), before);
    }

    fn quarry_arena(strata: bool) -> BlastRange {
        let mut l =
            RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
        l.battle = true;
        l.size = [1280, 512, 1280];
        l.ground_level = 64;
        l.target = [640, 64, 640];
        l.clear_min = [64, 64];
        l.clear_max = [1216, 1216];
        l.procedural_relief = false;
        l.course = None;
        l.shields.clear();
        l.blocks.clear();
        if strata {
            let mut s = RangeStrata::stock_for_seed(0x4242_2026);
            s.rich_depth = 36;
            s.ferrite_cutoff = 60;
            s.energy_cutoff = 60;
            s.rich_cutoff = 70;
            l.strata = Some(s);
        } else {
            // Explicit authored beds: overburden top, ferrite seam (17), energy seam (19).
            l.blocks.push(RangeBlock {
                min: [180, 32, 180],
                max: [340, 48, 340],
                material: MAT_ORE_FERRITE,
            });
            l.blocks.push(RangeBlock {
                min: [180, 16, 180],
                max: [340, 32, 340],
                material: MAT_ORE_ENERGY,
            });
        }
        l.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [220, 64, 420],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [440, 64, 560],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::GrebenStorage,
                allied: true,
                at: [720, 64, 420],
                weapon: None,
            },
        ];
        l.economy = Some(RangeEconomy::stock());
        let mut r = BlastRange::with_layout(test_config(), l).unwrap();
        r.set_physics_workers(1);
        r.set_navigation_workers(1);
        r.start_free_control().unwrap();
        r
    }

    #[test]
    fn hopper_moves_change_available_ore_without_a_world_edit() {
        let mut r = quarry_arena(false);
        let xz = [266, 262];
        let survey = |r:&BlastRange| r.survey_geology_disc(xz, 48, 1).ore_raw_iu();
        let exclusions = |r:&BlastRange| r.survey_exclusions([218, 214], [315, 311]).collect::<Vec<_>>();
        let before = survey(&r);
        assert!(before > 0);
        let stamp = exclusions(&r);
        let epoch = r.world.mutation_epoch();
        let id = r.register_raw_hopper(true, [266, 64, 262], None, None, None).unwrap();
        assert_ne!(stamp, exclusions(&r));
        assert_eq!(survey(&r), 0);
        assert!(!r.column_safe_for_region_dig(266 + 72, 262));
        assert!(r.column_safe_for_region_dig(266 + 72, 262 + 1));
        assert!(r.relocate_raw_hopper(id, [461, 64, 162]));
        assert_eq!(r.world.mutation_epoch(), epoch);
        assert_eq!(exclusions(&r), stamp);
        assert_eq!(survey(&r), before);
    }

    #[test]
    fn strata_conversions_energy_boost_and_train_hopper_pipeline_conserve_matter() {
        let mut r = quarry_arena(false);
        let initial_cap = r.side_store(true).unwrap().1;

        // Registering a trackside RawHopper (`Kind::Hauler`) must NOT raise side `Depot` cap.
        let hid = r
            .register_raw_hopper(true, [420, 64, 380], Some(200_000_000), None, Some(2))
            .expect("register hopper");
        r.haul_phase();
        assert_eq!(r.side_store(true).unwrap().1, initial_cap);
        assert!(r.matter.economy.ledger.balanced());

        // Seed mixed raw strata in Crawler 0's tank:
        // - 1_000_000 IU overburden (1 -> 4/10 = 400_000)
        // - 2_000_000 IU ferrite (17 -> 9/10 = 1_800_000)
        // - 2_000_000 IU rich vein (18 -> 19/20 = 1_900_000)
        // - 1_000_000 IU energy seam (19 -> 1/2 = 500_000 + 1600 power reserve)
        let tank = r.mining().unwrap().tank(0).unwrap();
        let total_raw = 6_000_000;
        {
            let e = &mut r.matter.economy;
            e.ledger.reveal(e.ground, total_raw);
            assert_eq!(e.ledger.transfer(e.ground, tank, total_raw), total_raw);
        }
        {
            let m = r.mining.as_mut().unwrap();
            let data = m.data().clone();
            m.regions
                .record_mined_for_slot(0, tank, MAT_OVERBURDEN, 1_000_000, &data);
            m.regions
                .record_mined_for_slot(0, tank, MAT_ORE_FERRITE, 2_000_000, &data);
            m.regions
                .record_mined_for_slot(0, tank, MAT_ORE_RICH, 2_000_000, &data);
            m.regions
                .record_mined_for_slot(0, tank, MAT_ORE_ENERGY, 1_000_000, &data);
        }

        // Bind Crawler 0 to a region targeting `Hopper(hid)` and trigger full unload.
        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [190, 190],
                max: [320, 320],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Hopper(hid),
            }),
            Outcome::Applied
        );
        assert_eq!(
            r.execute_command(Command::AssignMiningRegion {
                actor: 0,
                region: Some(0),
            }),
            Outcome::Applied
        );
        // Pause region so Crawler 0 only unloads its pre-seeded cargo without digging new voxels.
        assert_eq!(
            r.execute_command(Command::ConfigureMiningRegion {
                id: 0,
                mode: None,
                delivery: None,
                paused: Some(true),
                finish: false,
            }),
            Outcome::Applied
        );
        r.mining.as_mut().unwrap().mark_full(0);

        for _ in 0..500 {
            r.step();
            assert!(r.matter.economy.ledger.balanced());
            if r.raw_hopper_fill(hid).unwrap().0 == total_raw {
                break;
            }
        }
        assert_eq!(r.raw_hopper_fill(hid).unwrap().0, total_raw);
        assert_eq!(r.tank_held(0), Some(0));
        // Zero premature refining at RawHopper!
        assert_eq!(r.matter.economy.ledger.sunk(Sink::RefiningLoss), 0);
        assert_eq!(r.side_store(true).unwrap().0, 0);

        // Relocate hopper to a deeper bench — cargo and mix stay intact.
        assert!(r.relocate_raw_hopper(hid, [460, 48, 400]));
        assert_eq!(r.raw_hopper_fill(hid).unwrap().0, total_raw);

        // Quarry Train wagon pulls raw batch from hopper and refines once at GrebenStorage (slot 2).
        let wagon = r
            .matter
            .economy
            .ledger
            .create(Kind::Hauler, 0, 100_000_000);
        let pulled = r.pull_hopper_raw_batch(hid, wagon, total_raw);
        assert_eq!(pulled, total_raw);
        assert_eq!(r.raw_hopper_fill(hid).unwrap().0, 0);

        let base_power = r.construction_energy(true).0;
        let (unloaded, delivered) = r
            .refine_raw_container_at_dock(wagon, 2, total_raw)
            .expect("refine train wagon at Greben");
        assert_eq!(unloaded, total_raw);
        let expected_mass = 400_000 + 1_800_000 + 1_900_000 + 500_000;
        assert_eq!(delivered, expected_mass);
        assert_eq!(r.side_store(true).unwrap().0, expected_mass);
        assert_eq!(
            r.matter.economy.ledger.sunk(Sink::RefiningLoss),
            total_raw - expected_mass
        );
        // Energy seam (`19`) credited 1600 power*ticks to GrebenStorage (`dock_energy_boost_per_tick = 1500`).
        assert_eq!(r.dock_energy_boost_reserve(2), 1600);
        assert_eq!(r.dock_energy_boost_generation(2), 1500);
        assert_eq!(r.construction_energy(true).0, base_power + 1500);

        // Step 1 tick: burns 1500 -> 100 remaining; step 2nd tick: burns 100 -> 0 remaining.
        r.step();
        assert_eq!(r.dock_energy_boost_reserve(2), 100);
        assert_eq!(r.dock_energy_boost_generation(2), 100);
        r.step();
        assert_eq!(r.dock_energy_boost_reserve(2), 0);
        assert_eq!(r.construction_energy(true).0, base_power);

        assert!(r.matter.economy.ledger.retire_empty(wagon));
        assert!(r.remove_raw_hopper(hid, false));
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn autonomous_quarry_region_excavates_benches_roundtrips_snapshot_and_finishes() {
        let mut r = quarry_arena(true);
        let survey = r.survey_geology([200, 200], [320, 320], 1);
        assert!(survey.total_raw_iu() > 0 && survey.expected_mass_iu > 0);

        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [200, 200],
                max: [320, 320],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Auto,
            }),
            Outcome::Applied
        );
        assert_eq!(r.mining_regions().len(), 1);
        let initial_floor = r.mining_regions()[0].bench_floor_y;

        // Idle allied crawlers auto-bind and begin excavating non-overlapping cells on bench 1.
        for _ in 0..160 {
            r.step();
            assert!(r.matter.economy.ledger.balanced());
        }
        assert_eq!(r.mining_region_crawler_count(0), 2);
        let c0 = r.unit_mining_region(0).unwrap().cell;
        let c1 = r.unit_mining_region(1).unwrap().cell;
        assert!(c0.is_some() && c1.is_some() && c0 != c1);
        assert_eq!(r.mining_regions()[0].bench_floor_y, initial_floor);

        // Snapshot & restore mid-excavation (`Envelope 98`) must continue bit-for-bit identically.
        let snap = r.snapshot();
        let mut restored = BlastRange::restore(r.config, &snap).expect("restore envelope 98");
        assert_eq!(restored.snapshot(), snap);
        for _ in 0..30 {
            r.step();
            restored.step();
            assert_eq!(r.state_hash(), restored.state_hash());
            assert!(r.matter.economy.ledger.balanced());
        }
        assert!(r.mining_regions()[0].extracted_iu > 0);

        // Trigger "Закончить участок" (`finish: true`): flushes partial cargo to Greben and retires region.
        assert_eq!(
            r.execute_command(Command::ConfigureMiningRegion {
                id: 0,
                mode: None,
                delivery: None,
                paused: None,
                finish: true,
            }),
            Outcome::Applied
        );
        for _ in 0..1600 {
            r.step();
            assert!(r.matter.economy.ledger.balanced());
            if r.mining_regions().is_empty() {
                break;
            }
        }
        assert!(
            r.mining_regions().is_empty(),
            "finished region must auto-retire after final partial cargo delivery"
        );
        assert!(r.side_store(true).unwrap().0 > 0);
    }

    #[test]
    fn ore_only_mode_skips_barren_ground_and_commands_roundtrip_wire() {
        // Build a barren soil arena with a single narrow Ferrite column at `[250..270, 250..270]`.
        let mut l =
            RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
        l.size = [1024, 256, 1024];
        l.ground_level = 48;
        l.clear_min = [16, 16];
        l.clear_max = [1008, 1008];
        l.procedural_relief = false;
        l.course = None;
        l.shields.clear();
        l.blocks = vec![RangeBlock {
            min: [244, 16, 244],
            max: [272, 36, 272],
            material: MAT_ORE_FERRITE,
        }];
        l.units = vec![
            RangeUnitDef {
                kind: RangeUnitKind::Crawler,
                allied: true,
                at: [260, 48, 360],
                weapon: None,
            },
            RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: true,
                at: [620, 48, 500],
                weapon: None,
            },
        ];
        l.economy = Some(RangeEconomy::stock());
        let mut r = BlastRange::with_layout(test_config(), l).unwrap();
        r.start_free_control().unwrap();

        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [160, 160],
                max: [360, 360],
                mode: MiningMode::OreOnly,
                delivery: DeliveryTarget::Dock(1),
            }),
            Outcome::Applied
        );
        r.step();
        let bind = r.unit_mining_region(0).expect("crawler bound");
        let cell = bind.cell.expect("selected ore column");
        assert!(
            (230..=286).contains(&cell[0]) && (230..=286).contains(&cell[1]),
            "OreOnly mode selected barren cell {cell:?} instead of ferrite pocket"
        );

        // Verify command wire serialization roundtrip for all 4 region commands.
        for cmd in [
            Command::CreateMiningRegion {
                min: [120, 140],
                max: [380, 420],
                mode: MiningMode::OreOnly,
                delivery: DeliveryTarget::Hopper(3),
            },
            Command::RemoveMiningRegion { id: 7 },
            Command::ConfigureMiningRegion {
                id: 2,
                mode: Some(MiningMode::Quarry),
                delivery: Some(DeliveryTarget::Dock(5)),
                paused: Some(true),
                finish: true,
            },
            Command::AssignMiningRegion {
                actor: 4,
                region: Some(2),
            },
            Command::AssignMiningRegion {
                actor: 4,
                region: None,
            },
        ] {
            let mut blob = Blob::default();
            save_recorded_command(&mut blob, cmd);
            let (decoded, used) = read_recorded_command(&blob.v).expect("wire decode");
            assert_eq!(decoded, cmd);
            assert_eq!(used, blob.v.len());
        }
    }

    #[test]
    fn review_edge_cases_large_bench_sweep_manual_retreat_unload_interrupt_and_ai_frame_parity() {
        let mut r = quarry_arena(true);
        let hid = r
            .register_raw_hopper(true, [420, 64, 380], Some(200_000_000), None, Some(2))
            .expect("hopper");

        // 1. Large region (`14 x 14 = 196` cells > `scan_columns_per_tick = 16`):
        // force `bench_floor_y` right at `ground_level` (64) and `scan_columns_per_tick = 16`
        // so `scan_cursor` MUST sweep across 13+ ticks to prove multi-tick bench step-down works!
        {
            let mr = r
                .mining
                .as_mut()
                .unwrap()
                .data
                .mining_regions
                .as_mut()
                .unwrap();
            mr.scan_columns_per_tick = 16;
        }
        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [180, 180],
                max: [560, 560],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Hopper(hid),
            }),
            Outcome::Applied
        );
        // Set `bench_floor_y = 64` (already reached everywhere on flat ground 64) with detached crawlers
        // so multi-tick `scan_cursor` sweep alone must step the bench down from 64 -> 32.
        {
            let m = r.mining.as_mut().unwrap();
            m.regions.regions[0].bench_floor_y = 64;
            m.regions.unit_detached[0] = true;
            m.regions.unit_detached[1] = true;
        }
        for _ in 0..20 {
            r.step();
        }
        assert_eq!(
            r.mining_regions()[0].bench_floor_y,
            32,
            "multi-tick scan_cursor sweep must advance large quarry bench when total_cells > scan_columns_per_tick"
        );

        // 2. Admission parity (`range_ai_frame`): no-op Configure / Assign must report `will_apply == false`.
        let phase = r.battle.phase;
        assert!(!r.configure_mining_region_will_apply(
            phase,
            true,
            0,
            Some(MiningMode::Quarry),
            None,
            None,
            false
        ));
        assert!(r.configure_mining_region_will_apply(
            phase,
            true,
            0,
            Some(MiningMode::OreOnly),
            None,
            None,
            false
        ));
        assert!(r.assign_mining_region_will_apply(phase, true, 0, Some(0)));
        assert_eq!(
            r.execute_command(Command::AssignMiningRegion {
                actor: 0,
                region: Some(0),
            }),
            Outcome::Applied
        );
        assert!(!r.assign_mining_region_will_apply(phase, true, 0, Some(0)));

        // 3. Live-excavation `column_ore_floor` persistence: find a Rich Vein (`18`) column on `strata`,
        // shave 24 cells off its surface, and verify `column_ore_floor` still locates the remaining vein!
        let mut cursor = voxel::World::mat_cursor();
        let mut rich_col = None;
        'find_rich: for x in (160..800).step_by(24) {
            for z in (160..800).step_by(24) {
                let top = r.world.column_ceiling(x as u32, z as u32);
                if let Some((fl, 0)) = r.column_ore_floor(&mut cursor, x, z, top) {
                    if (fl as u32) + 8 < top - 24 {
                        rich_col = Some((x, z, fl));
                        break 'find_rich;
                    }
                }
            }
        }
        if let Some((rx, rz, expected_fl)) = rich_col {
            for y in 40..64u32 {
                r.world.queue_dig(rx as u32, y, rz as u32);
            }
            r.world.flush();
            let mut cursor2 = voxel::World::mat_cursor();
            let new_top = r.world.column_ceiling(rx as u32, rz as u32);
            assert!(new_top <= 40);
            assert_eq!(
                r.column_ore_floor(&mut cursor2, rx, rz, new_top),
                Some((expected_fl, 0)),
                "excavating overburden must not shift deep Rich Vein floor downward"
            );
        }

        // 4. Manual `Order::Move` retreat detaches Crawler 0 so arrival does NOT auto-kidnap it back.
        r.step();
        assert!(r.unit_mining_region(0).is_some());
        assert_eq!(
            r.execute_command(Command::Order {
                actor: 0,
                order: battle::Order::Move,
                destination: Some([260, 460]),
            }),
            Outcome::Applied
        );
        assert!(r.unit_mining_region(0).is_none());
        for _ in 0..80 {
            r.step();
        }
        assert!(
            r.unit_mining_region(0).is_none(),
            "retreated crawler must stay detached after completing manual Move"
        );

        // 5. Manual `UnloadCrawler` cleanly interrupts an active `RawHopper` trip (`hopper_trips`).
        assert_eq!(
            r.execute_command(Command::AssignMiningRegion {
                actor: 0,
                region: Some(0),
            }),
            Outcome::Applied
        );
        let tank = r.mining().unwrap().tank(0).unwrap();
        {
            let e = &mut r.matter.economy;
            e.ledger.reveal(e.ground, 500_000);
            assert_eq!(e.ledger.transfer(e.ground, tank, 500_000), 500_000);
        }
        r.mining.as_mut().unwrap().mark_full(0);
        r.haul_phase();
        assert!(r.mining().unwrap().regions.hauling_to_hopper(0));
        assert_eq!(
            r.execute_command(Command::UnloadCrawler {
                actor: 0,
                dock: Some(2),
            }),
            Outcome::Applied
        );
        assert!(
            !r.mining().unwrap().regions.hauling_to_hopper(0),
            "manual UnloadCrawler must cancel hopper_trips so hopper and dock legs never conflict"
        );
        assert!(r.matter.economy.ledger.balanced());
    }

    #[test]
    fn wide_quarry_auto_haul_ramp_and_doctrinal_ai_quarries_operate_cleanly() {
        use modding::range_economy::AiDoctrine;

        // 1. P0: Default RawHopper surge capacity is 480_000_000 IU (4 800 M = 3x Crawler hold).
        let mut r = quarry_arena(true);
        let hid = r
            .register_raw_hopper(true, [600, 64, 380], None, None, Some(2))
            .expect("default hopper");
        assert_eq!(r.raw_hopper_fill(hid), Some((0, 480_000_000)));

        // 2. P1: Narrow quarry (`<= 240` cells) needs no auto-ramp; wide quarry (`360 x 360 > 240`)
        // activates a two-lane `1:6` haul ramp facing DeliveryTarget (`+X` toward Hopper/Greben)
        // with `<= max_step (5)` per `cell_step (28)` bore and `1.6 m` stepped berms on non-ramp walls.
        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [180, 180],
                max: [360, 360],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Hopper(hid),
            }),
            Outcome::Applied
        );
        assert_eq!(r.mining_region_haul_ramp(&r.mining_regions()[0]), None);
        assert_eq!(
            r.execute_command(Command::RemoveMiningRegion { id: 0 }),
            Outcome::Applied
        );

        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [140, 200],
                max: [560, 560],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Hopper(hid),
            }),
            Outcome::Applied
        );
        let mut reg = r.mining_regions()[0].clone();
        assert_eq!(r.mining_region_haul_ramp(&reg), Some((0, 380, 84)));

        // Inspect deep pit bottom (`bench_floor_y = 1`, `initial_top_y = 64`, `bench_height = 32`).
        reg.bench_floor_y = 1;
        for z_lane in [380 - 84, 380, 380 + 84] {
            let (rim_y, rim_prio) = r.quarry_cell_floor_y(&reg, 32, 546, z_lane);
            assert_eq!((rim_y, rim_prio), (64, 1), "ramp entry apron stays level with rim");
            let mut prev_y = 64;
            let mut cx = 560;
            while cx >= 140 {
                let (y, prio) = r.quarry_cell_floor_y(&reg, 32, cx, z_lane);
                assert_eq!(prio, 1);
                assert!(
                    (prev_y - y).abs() <= 5,
                    "1:6 haul ramp step at cx={cx}, z={z_lane} exceeded max_step=5: prev={prev_y}, cur={y}"
                );
                prev_y = y;
                cx -= 28;
            }
            assert_eq!(prev_y, 1, "42m quarry ramp reaches deep pit floor y=1 at 1:6 grade");
        }
        // Non-ramp West wall (`cz = 240`, outside `380 +/- 108` ramp protection zone):
        // outer 16-cell ring preserves a `1.6 m` terrace berm at `y = 32`, inner bench reaches `y = 1`.
        let (outer_berm_y, outer_prio) = r.quarry_cell_floor_y(&reg, 32, 148, 240);
        let (inner_floor_y, inner_prio) = r.quarry_cell_floor_y(&reg, 32, 180, 240);
        assert_eq!((outer_berm_y, outer_prio), (32, 0));
        assert_eq!((inner_floor_y, inner_prio), (1, 0));

        // 3. P2: Doctrinal autonomous AI quarries on `RangeStrata` maps (`--ai-vs-ai` + Blitz/Industrial)
        // preserve `battle.autonomous` and leave non-strata layouts (`GOLDEN_600` contract) untouched.
        let build_ai_arena = |with_strata: bool, doctrine: AiDoctrine| -> BlastRange {
            let mut l =
                RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
            l.battle = true;
            l.idle_enemies = false;
            l.size = [1280, 512, 1280];
            l.ground_level = 64;
            l.target = [640, 64, 640];
            l.clear_min = [64, 64];
            l.clear_max = [1216, 1216];
            l.procedural_relief = false;
            l.course = None;
            l.shields.clear();
            l.blocks.clear();
            l.strata = with_strata.then(|| {
                let mut s = RangeStrata::stock_for_seed(0x5150_2026);
                s.ferrite_cutoff = 58;
                s.energy_cutoff = 60;
                s
            });
            l.units = vec![
                RangeUnitDef {
                    kind: RangeUnitKind::GrebenStorage,
                    allied: true,
                    at: [260, 64, 320],
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Crawler,
                    allied: true,
                    at: [260, 64, 520],
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::GrebenStorage,
                    allied: false,
                    at: [1020, 64, 960],
                    weapon: None,
                },
                RangeUnitDef {
                    kind: RangeUnitKind::Crawler,
                    allied: false,
                    at: [1020, 64, 760],
                    weapon: None,
                },
            ];
            let mut econ = RangeEconomy::stock();
            if let Some(ai) = econ.balance.as_mut().and_then(|b| b.ai.as_mut()) {
                ai.doctrine = doctrine;
            }
            l.economy = Some(econ);
            let mut sim = BlastRange::with_layout(test_config(), l).unwrap();
            sim.set_physics_workers(1);
            sim.set_navigation_workers(1);
            assert!(sim.set_ai_vs_ai(true));
            sim.start_battle().unwrap();
            sim
        };

        // Non-strata layout (`GOLDEN_600` contract): zero AI regions created.
        let mut legacy = build_ai_arena(false, AiDoctrine::Industrial);
        for _ in 0..70 {
            legacy.step();
        }
        assert!(legacy.mining_regions().is_empty());

        // Industrial `--ai-vs-ai` with `RangeStrata`: both sides place `Quarry` regions,
        // keep `battle.autonomous == true`, bind Crawlers, and excavate cleanly.
        let mut ind = build_ai_arena(true, AiDoctrine::Industrial);
        for _ in 0..160 {
            ind.step();
            assert!(ind.matter.economy.ledger.balanced());
        }
        assert!(
            ind.battle.autonomous,
            "AI-origin allied quarry must not disable battle.autonomous in --ai-vs-ai"
        );
        assert!(ind
            .mining_regions()
            .iter()
            .any(|reg| reg.allied && reg.mode == MiningMode::Quarry && reg.extracted_iu > 0));
        assert!(ind
            .mining_regions()
            .iter()
            .any(|reg| !reg.allied && reg.mode == MiningMode::Quarry && reg.extracted_iu > 0));
        assert!(ind.unit_mining_region(1).is_some());
        assert!(ind.unit_mining_region(3).is_some());

        // Blitz doctrine on `RangeStrata`: selects selective `OreOnly` outcrop extraction.
        let mut blitz = build_ai_arena(true, AiDoctrine::Blitz);
        for _ in 0..70 {
            blitz.step();
        }
        assert!(blitz
            .mining_regions()
            .iter()
            .any(|reg| !reg.allied && reg.mode == MiningMode::OreOnly));
        assert!(blitz.matter.economy.ledger.balanced());
    }

    #[test]
    fn crawler_cargo_preview_borehole_probe_and_assigned_crawlers_report_accurately() {
        let mut r = quarry_arena(false);
        assert_eq!(r.crawler_cargo_preview(0), None);

        // Seed 2_000_000 Rich Vein (18 -> 19/20 = 1_900_000) + 1_000_000 Energy Seam (19 -> 1/2 = 500_000, +1600 power*ticks).
        let tank = r.mining().unwrap().tank(0).unwrap();
        {
            let e = &mut r.matter.economy;
            e.ledger.reveal(e.ground, 3_000_000);
            assert_eq!(e.ledger.transfer(e.ground, tank, 3_000_000), 3_000_000);
        }
        {
            let m = r.mining.as_mut().unwrap();
            let data = m.data().clone();
            m.regions
                .record_mined_for_slot(0, tank, MAT_ORE_RICH, 2_000_000, &data);
            m.regions
                .record_mined_for_slot(0, tank, MAT_ORE_ENERGY, 1_000_000, &data);
        }
        assert_eq!(
            r.crawler_cargo_preview(0),
            Some((2_400_000, 1_600, Some(MAT_ORE_RICH)))
        );

        // `column_dominant_ore` detects the authored Ferrite (`17`, 16 cells) + Energy (`19`, 16 cells) seams at `[240, 240]`,
        // and returns `None` on barren ground `[600, 600]`.
        let (dom_mat, ore_vox, top_y) = r.column_dominant_ore(240, 240).expect("ore borehole");
        assert_eq!(dom_mat, MAT_ORE_FERRITE);
        assert_eq!(ore_vox, 32);
        assert_eq!(top_y, 64);
        assert_eq!(r.column_dominant_ore(600, 600), None);

        // `mining_region_haul_ramp_preview` matches `mining_region_haul_ramp` for wide draft rectangles.
        assert_eq!(
            r.mining_region_haul_ramp_preview(
                true,
                [180, 200],
                [560, 560],
                MiningMode::Quarry,
                DeliveryTarget::Auto
            ),
            Some((0, 380, 84))
        );
        assert_eq!(
            r.mining_region_haul_ramp_preview(
                true,
                [180, 200],
                [360, 360],
                MiningMode::Quarry,
                DeliveryTarget::Auto
            ),
            None
        );

        // `mining_region_assigned_crawlers` lists sorted living crawlers bound to a region.
        assert_eq!(
            r.execute_command(Command::CreateMiningRegion {
                min: [190, 190],
                max: [320, 320],
                mode: MiningMode::Quarry,
                delivery: DeliveryTarget::Auto,
            }),
            Outcome::Applied
        );
        assert_eq!(
            r.execute_command(Command::AssignMiningRegion {
                actor: 1,
                region: Some(0),
            }),
            Outcome::Applied
        );
        assert_eq!(
            r.execute_command(Command::AssignMiningRegion {
                actor: 0,
                region: Some(0),
            }),
            Outcome::Applied
        );
        assert_eq!(r.mining_region_assigned_crawlers(0), vec![0, 1]);
        assert!(r.matter.economy.ledger.balanced());
    }
}
