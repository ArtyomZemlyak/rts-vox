//! Deterministic modular multi-lane railway, train consist kinematics,
//! moving mounted buildings, native trench/tunnel support, and rail logistics.
//!
//! Strict invariants (`CLAUDE.md`):
//! - Zero floating point (`f32`/`f64`) anywhere in simulation state or stepping.
//! - Zero `HashMap`/`HashSet` iteration; all collections use free-list `Vec<Option<T>>`
//!   or deterministic `BTreeMap`/`BTreeSet`.
//! - Derived caches (`chord_luts`, `chunk_index`, `unit_to_train`, `mounted_to_car`)
//!   are NEVER serialized and ALWAYS rebuilt identically on restore.
//! - Snapshot envelope tag `99` is emitted ONLY when railways/dynamic spans/unit-owned
//!   shields exist, preserving `GOLDEN_600` bit-for-bit on rail-free worlds.

use crate::{
    damage::Frame,
    matter::{ContainerId, Kind as MatterKind, Ledger},
    TICKS_PER_SECOND,
};
use fx::{
    angle,
    blob::{Blob, Scan},
    rail::{
        bake_chain, bogie_arc_span, build_fillet_path, heading_from_tangent, lane_center_offset,
        sample_chord, ChordSample, TrackCurve,
    },
    Fx,
};
use modding::{
    rail::{
        RailTuning, MAX_RAIL_EDGES, MAX_RAIL_LANES, MAX_RAIL_NODES, MAX_RAIL_SECTIONS, MAX_TRAINS,
    },
    range::{RangeBlock, RangeUnitKind},
};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};
use std::cmp::Reverse;
use voxel::{
    store::{CS, AIR},
    world::Edit,
    World,
};

use super::plate::DynamicSpan;

/// Snapshot outer envelope tag (placed after mandatory foundry tag `96` and
/// before mining-regions tag `98`).
pub const ENVELOPE_TAG: u32 = 99;

/// Non-overlapping `voxel::Edit.by` high-word tag for confirmed post-flush
/// `RailBorer` tunnel excavation (low 16 bits = `train_id`).
pub const RAIL_BORER_DIG_TAG: u32 = 0xfff8_0000;

/// Arc-length baking step in world cells (0.8 m per chord sample).
pub const CHORD_STEP_CELLS: i32 = 8;

#[inline]
pub(crate) fn sample_lut(lut: &[ChordSample], total_len: Fx, s: Fx) -> ChordSample {
    sample_chord(lut, total_len, Fx::from_int(CHORD_STEP_CELLS), s, Fx::ZERO)
}

fn build_curves_from_waypoints(waypoints: &[[i32; 3]], min_r: Fx) -> Option<Vec<TrackCurve>> {
    let to_fx = |p: [i32; 3]| [Fx::from_int(p[0]), Fx::from_int(p[1]), Fx::from_int(p[2])];
    match waypoints.len() {
        0 | 1 => None,
        2 => build_fillet_path(to_fx(waypoints[0]), None, to_fx(waypoints[1]), min_r, true),
        3 => build_fillet_path(
            to_fx(waypoints[0]),
            Some(to_fx(waypoints[1])),
            to_fx(waypoints[2]),
            min_r,
            true,
        ),
        n => {
            let mut all = Vec::new();
            let half = Fx::from_ratio(1, 2);
            let mut seg_start = to_fx(waypoints[0]);
            for i in 1..(n - 1) {
                let mid = to_fx(waypoints[i]);
                let next_wp = to_fx(waypoints[i + 1]);
                let seg_end = if i + 1 == n - 1 {
                    next_wp
                } else {
                    [
                        mid[0].add(next_wp[0]).mul(half),
                        mid[1].add(next_wp[1]).mul(half),
                        mid[2].add(next_wp[2]).mul(half),
                    ]
                };
                let part = build_fillet_path(seg_start, Some(mid), seg_end, min_r, true)?;
                all.extend(part);
                seg_start = seg_end;
            }
            Some(all)
        }
    }
}

/// Structural class of a track section, detected automatically from the live
/// voxel terrain when built and re-verified on dirty-chunk invalidation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SectionKind {
    Surface = 0,
    Bridge = 1,
    Trench = 2,
    Tunnel = 3,
}

impl SectionKind {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Surface),
            1 => Some(Self::Bridge),
            2 => Some(Self::Trench),
            3 => Some(Self::Tunnel),
            _ => None,
        }
    }
}

/// Lifecycle / physical integrity state of a track section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SectionState {
    Planned = 0,
    Building = 1,
    Operational = 2,
    Damaged = 3,
    Broken = 4,
    Flooded = 5,
}

impl SectionState {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Planned),
            1 => Some(Self::Building),
            2 => Some(Self::Operational),
            3 => Some(Self::Damaged),
            4 => Some(Self::Broken),
            5 => Some(Self::Flooded),
            _ => None,
        }
    }

    pub fn passable(self) -> bool {
        matches!(self, Self::Operational | Self::Damaged | Self::Flooded)
    }
}

/// Functional role of a rolling-stock car inside a modular consist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CarRole {
    Locomotive = 0,
    OreWagon = 1,
    FlatDeck = 2,
    TunnelBorer = 3,
}

impl CarRole {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Locomotive),
            1 => Some(Self::OreWagon),
            2 => Some(Self::FlatDeck),
            3 => Some(Self::TunnelBorer),
            _ => None,
        }
    }

    pub fn from_kind(kind: RangeUnitKind) -> Option<Self> {
        match kind {
            RangeUnitKind::RailLoco => Some(Self::Locomotive),
            RangeUnitKind::RailWagon => Some(Self::OreWagon),
            RangeUnitKind::RailDeck => Some(Self::FlatDeck),
            RangeUnitKind::RailBorer => Some(Self::TunnelBorer),
            _ => None,
        }
    }
}

/// Operating state of a train consist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TrainState {
    Idle = 0,
    Moving = 1,
    WaitingSignal = 2,
    Loading = 3,
    Unloading = 4,
    Bracing = 5,
    Boring = 6,
    Derailing = 7,
    DerailSettled = 8,
}

impl TrainState {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Idle),
            1 => Some(Self::Moving),
            2 => Some(Self::WaitingSignal),
            3 => Some(Self::Loading),
            4 => Some(Self::Unloading),
            5 => Some(Self::Bracing),
            6 => Some(Self::Boring),
            7 => Some(Self::Derailing),
            8 => Some(Self::DerailSettled),
            _ => None,
        }
    }
}

/// Wait policy at a scheduled station/depot/waypoint stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WaitMode {
    Pass = 0,
    UntilFull = 1,
    UntilEmpty = 2,
    FixedTicks = 3,
    HoldPosition = 4,
}

impl WaitMode {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Pass),
            1 => Some(Self::UntilFull),
            2 => Some(Self::UntilEmpty),
            3 => Some(Self::FixedTicks),
            4 => Some(Self::HoldPosition),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LoaderMode {
    LoadToTrain = 0,
    UnloadFromTrain = 1,
}

impl LoaderMode {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::LoadToTrain),
            1 => Some(Self::UnloadFromTrain),
            _ => None,
        }
    }
}

/// Junction / endpoint node on the modular rail graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailNode {
    pub pos: [i32; 3],
    pub tangent: [Fx; 3],
    pub lanes: u8,
    pub allied: bool,
    pub edges: Vec<u16>,
    /// Selected branch index for manual switch routing (`0..edges.len()`).
    pub switch_target: u8,
}

/// Track edge connecting two nodes via a smooth chain of `TrackCurve`s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailEdge {
    pub a: u16,
    pub b: u16,
    /// Custom grid-modular track width (`1..=8` lanes, 4.0 m per lane).
    pub lanes: u8,
    pub allied: bool,
    pub curves: Vec<TrackCurve>,
    pub total_len: Fx,
    pub sections: Vec<u32>,
    pub block_id: u16,
    /// Per-lane atomic reservation (`Some(train_id)`). Enables narrower trains
    /// (`train.lanes < edge.lanes`) to share wide multi-lane mainlines.
    pub lane_reservations: [Option<u16>; MAX_RAIL_LANES as usize],
    /// Optional index into `BlastRange::dynamic_spans` for bridge edges.
    pub dynamic_span_idx: Option<usize>,
}

impl RailEdge {
    pub fn other_node(&self, node: u16) -> Option<u16> {
        if self.a == node {
            Some(self.b)
        } else if self.b == node {
            Some(self.a)
        } else {
            None
        }
    }

    pub fn lanes_free_for(&self, train_id: u16, lane_offset: u8, width: u8) -> bool {
        let start = usize::from(lane_offset);
        let end = start + usize::from(width);
        if width == 0 || end > usize::from(self.lanes) || end > MAX_RAIL_LANES as usize {
            return false;
        }
        (start..end).all(|l| self.lane_reservations[l].is_none_or(|id| id == train_id))
    }

    pub fn reserve_lanes(&mut self, train_id: u16, lane_offset: u8, width: u8) -> bool {
        if !self.lanes_free_for(train_id, lane_offset, width) {
            return false;
        }
        let start = usize::from(lane_offset);
        let end = start + usize::from(width);
        for l in start..end {
            self.lane_reservations[l] = Some(train_id);
        }
        true
    }

    /// Claim every currently-unreserved lane in `lane_offset..lane_offset + width` for `train_id`
    /// so a wide consist sharing an edge longitudinally with a narrower earlier-ID consist never
    /// leaves its extra lanes unreserved (`P1-1`).
    pub fn reserve_lanes_per_lane(&mut self, train_id: u16, lane_offset: u8, width: u8) {
        let start = usize::from(lane_offset);
        let end = (start + usize::from(width))
            .min(usize::from(self.lanes))
            .min(MAX_RAIL_LANES as usize);
        for l in start..end {
            if self.lane_reservations[l].is_none() {
                self.lane_reservations[l] = Some(train_id);
            }
        }
    }

    pub fn release_train(&mut self, train_id: u16) {
        for slot in &mut self.lane_reservations {
            if *slot == Some(train_id) {
                *slot = None;
            }
        }
    }

    pub fn first_free_lane_offset(&self, train_id: u16, width: u8) -> Option<u8> {
        self.first_free_lane_offset_ignoring(train_id, train_id, width)
    }

    pub fn first_free_lane_offset_ignoring(
        &self,
        ignore_a: u16,
        ignore_b: u16,
        width: u8,
    ) -> Option<u8> {
        if width == 0 || width > self.lanes {
            return None;
        }
        let max_off = self.lanes - width;
        (0..=max_off).find(|&off| {
            let start = usize::from(off);
            let end = start + usize::from(width);
            end <= MAX_RAIL_LANES as usize
                && (start..end).all(|l| {
                    self.lane_reservations[l]
                        .is_none_or(|id| id == ignore_a || id == ignore_b)
                })
        })
    }
}

/// Physical 16 m segment of a track edge tracked against real voxel geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailSection {
    pub edge: u16,
    pub s0: Fx,
    pub s1: Fx,
    pub lanes: u8,
    pub kind: SectionKind,
    pub state: SectionState,
    pub bbox_min: [i32; 3],
    pub bbox_max: [i32; 3],
    pub target_cells: u32,
    pub placed_cells: u32,
    pub intact_cells: u32,
    pub paid_matter: u64,
    pub total_cost: u64,
    pub water_depth: i32,
    pub trench_depth: i32,
    pub has_roof: bool,
    /// Ordered voxel build cursor along `s0..s1` for progressive construction.
    pub build_cursor: u32,
}

/// Road/track grade crossing with deterministic gate timing and anti-starvation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelCrossing {
    pub pos: [i32; 3],
    pub edge: u16,
    pub s: Fx,
    pub half_width: i32,
    pub axis: [Fx; 2],
    pub gate_closed: bool,
    pub closed_ticks: u32,
    pub yield_ticks: u32,
}

/// A real game building mounted onto a flat `RailDeck` platform car.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MountedBuilding {
    pub unit_id: usize,
    /// Local offset on the deck frame (`x` longitudinal, `y` vertical above deck base, `z` lateral).
    pub local_offset: [Fx; 3],
    /// Relative heading offset on the deck (angle bins).
    pub yaw_offset: i32,
    /// Remains bolted even as a wreck until the host deck itself dies.
    pub bolted: bool,
}

/// A single rolling-stock car in a consist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrainCar {
    pub unit_id: usize,
    pub role: CarRole,
    pub length_cells: i32,
    /// Parallel locomotives coupled side-by-side on wide tracks (1..=train.lanes).
    pub side_locos: u8,
    /// For `FlatDeck`: custom modular width in lanes (1..=8) and length slots (1..=4).
    pub lanes_w: u8,
    pub len_slots: u8,
    /// Longitudinal center offset behind the train nose (`s_car = train.s - offset_s`).
    pub offset_s: Fx,
    /// Optional conserved ore hopper container (`Kind::Hauler`) for `OreWagon` / `TunnelBorer`.
    pub cargo: Option<ContainerId>,
    /// Buildings mounted onto this flat deck.
    pub mounted: Vec<MountedBuilding>,
}

/// One traversed edge step along a planned train route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteStep {
    pub edge: u16,
    /// `+1` traversing `a -> b`, `-1` traversing `b -> a`.
    pub dir: i8,
    /// Sub-lane offset `[0 .. edge.lanes - train.lanes]` chosen for this edge.
    pub lane_offset: u8,
}

/// Scheduled stop on a train's automated route loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrainStop {
    pub edge: u16,
    pub s: Fx,
    pub wait_mode: WaitMode,
    pub wait_ticks: u32,
}

/// Authoritative modular train consist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Train {
    pub id: u16,
    pub allied: bool,
    /// Custom consist width in lanes (`1..=8`); compatible with any `edge.lanes >= train.lanes`.
    pub lanes: u8,
    pub lane_offset: u8,
    pub cars: Vec<TrainCar>,
    pub edge: u16,
    /// Arc-length position of the lead car's front nose along `edge` (`0..=edge.total_len`).
    pub s: Fx,
    /// `+1` moving `a -> b`, `-1` moving `b -> a`.
    pub dir: i8,
    /// Current forward speed along `dir` (cells/sec, `>= 0`).
    pub vel: Fx,
    /// Desired cruise/command speed (cells/sec).
    pub target_vel: Fx,
    pub route: Vec<RouteStep>,
    pub route_cursor: usize,
    pub schedule: Vec<TrainStop>,
    pub stop_cursor: usize,
    pub dwell_ticks: u32,
    pub state: TrainState,
    /// Remaining stop-and-brace countdown for heavy deck artillery (`ArtilleryTurretT2/T3`).
    pub brace_ticks: u32,
    /// Cached total mass of live consist + cargo + mounted structures (tonnes).
    pub total_mass_tons: u32,
    /// History of recently traversed edges behind `edge` so trailing cars sample
    /// smooth curves accurately across junctions without teleporting.
    pub trail: Vec<(u16, i8, u8)>,
}

/// Assembly order queued at a `RailDepot` with per-tick conserved escrow streaming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepotOrder {
    pub kind: RangeUnitKind,
    pub lanes_w: u8,
    pub len_slots: u8,
    pub target_train: Option<u16>,
    pub ticks_left: u32,
    pub total_ticks: u32,
    pub paid_iu: u64,
    pub cost_iu: u64,
    /// Conserved `Kind::Body` escrow container holding streamed build matter until spawn or cancel.
    pub escrow: Option<ContainerId>,
}

impl DepotOrder {
    /// Nominal build duration (ticks) fallback when `RangeEconomy` is unavailable.
    #[inline]
    pub fn nominal_ticks(kind: RangeUnitKind) -> u32 {
        let secs = match kind {
            RangeUnitKind::RailLoco => 18,
            RangeUnitKind::RailWagon => 10,
            RangeUnitKind::RailDeck => 12,
            RangeUnitKind::RailBorer => 24,
            _ => 12,
        };
        secs * 20
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailDepotState {
    pub unit_id: usize,
    pub edge: u16,
    pub s: Fx,
    pub lanes: u8,
    pub allied: bool,
    pub queue: Vec<DepotOrder>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailLoaderState {
    pub unit_id: usize,
    pub edge: u16,
    pub s: Fx,
    pub allied: bool,
    pub mode: LoaderMode,
    /// Conserved raw-ore buffer container in `matter::Ledger` (`Kind::Hauler`, supports `cargo_mix`).
    pub buffer: ContainerId,
}

/// Read-only published snapshot for the renderer (`PublishedFrame` -> `render`).
#[derive(Clone, Debug, Default)]
pub struct PublishedRail {
    pub sections: Vec<PublishedRailSection>,
    pub trains: Vec<PublishedTrain>,
    pub crossings: Vec<PublishedCrossing>,
    pub depots: Vec<PublishedDepot>,
    pub loaders: Vec<PublishedLoader>,
    pub rail_nodes: Vec<PublishedRailNode>,
    /// Live `(unit_id, held_iu, cap_iu)` for every `RailWagon`/`RailBorer` cargo container
    /// so client replicas render live hopper fill and telemetry without `self.rails`.
    pub wagon_cargo: Vec<(usize, u64, u64)>,
    /// Custom non-default `(unit_id, lanes_w, len_slots)` bodies for `RailDeck`/`RailDepot`
    /// so client replicas render wide multi-lane decks and depots at exact physical voxel scale.
    pub custom_bodies: Vec<(usize, u8, u8)>,
    /// Live tuning parameters needed by client replica UI/renderers (never hardcoded).
    pub lane_pitch_cells: i32,
    pub deck_height_cells: i32,
    pub loader_reach_cells: i32,
    pub max_cars_per_train: u8,
    pub bed_material: u16,
    pub rail_material: u16,
    pub base_turn_radius_cells: i32,
    pub extra_turn_radius_per_lane: i32,
    pub max_grade_permille: u32,
    pub track_cost_iu_per_lane_cell: u64,
    pub bridge_cost_iu_per_lane_cell: u64,
    pub factory_onboard_supply_reach_cells: i32,
}

#[derive(Clone, Debug)]
pub struct PublishedRailNode {
    pub id: u16,
    pub pos: [i32; 3],
    pub tangent_milli: [i32; 3],
    pub lanes: u8,
    pub allied: bool,
    pub degree: u8,
    pub switch_target: u8,
}

#[derive(Clone, Debug)]
pub struct PublishedRailSection {
    pub id: u32,
    pub edge: u16,
    pub lanes: u8,
    pub allied: bool,
    pub kind: SectionKind,
    pub state: SectionState,
    pub s0_cells: i32,
    pub s1_cells: i32,
    pub sample_stride_cells: i32,
    /// Precomputed 2D world bounding box `[min_x, min_z, max_x, max_z]` for O(1) spatial culling.
    pub bbox_xz: [i32; 4],
    pub samples: Vec<([i32; 3], [i32; 3])>, // (center_pos_cells, right_milli)
    pub build_permille: u16,
    pub reserved_mask: u8,
    pub trench_depth: i32,
    pub has_roof: bool,
}

#[derive(Clone, Debug)]
pub struct PublishedTrain {
    pub id: u16,
    pub allied: bool,
    pub lanes: u8,
    pub lane_offset: u8,
    pub edge: u16,
    pub s_cells: i32,
    pub dir: i8,
    pub state: TrainState,
    pub vel_cells_s: i32,
    pub target_vel_cells_s: i32,
    pub total_mass_tons: u32,
    pub brace_ticks: u32,
    pub lead_unit: Option<usize>,
    pub car_units: Vec<usize>,
    pub mounted_units: Vec<(usize, usize)>, // (mounted_unit_id, host_deck_unit_id)
    pub mounted_slots: Vec<(usize, [i32; 2])>, // (host_deck_unit_id, [local_ox, local_oz])
}

#[derive(Clone, Copy, Debug)]
pub struct PublishedCrossing {
    pub pos: [i32; 3],
    pub tangent_milli: [i32; 3],
    pub half_width: i32,
    pub gate_closed: bool,
}

#[derive(Clone, Debug)]
pub struct PublishedDepot {
    pub unit_id: usize,
    pub edge: u16,
    pub s_cells: i32,
    pub lanes: u8,
    pub allied: bool,
    pub queued: u16,
    /// `(kind, elapsed_ticks, total_ticks, paid_iu, cost_iu)` for live UI queue/progress parity.
    pub queue: Vec<(RangeUnitKind, u16, u16, u64, u64)>,
}

#[derive(Clone, Copy, Debug)]
pub struct PublishedLoader {
    pub unit_id: usize,
    pub allied: bool,
    pub mode: LoaderMode,
    pub buffer_iu: u64,
}

/// Complete deterministic railway subsystem embedded in `BlastRange`.
#[derive(Clone, Debug)]
pub struct RailNetwork {
    pub tuning: RailTuning,
    pub nodes: Vec<Option<RailNode>>,
    pub edges: Vec<Option<RailEdge>>,
    pub sections: Vec<Option<RailSection>>,
    pub crossings: Vec<Option<LevelCrossing>>,
    pub trains: Vec<Option<Train>>,
    pub depots: Vec<RailDepotState>,
    pub loaders: Vec<RailLoaderState>,
    /// Per-side conserved escrow container for tracks currently under construction.
    pub build_escrow: [Option<ContainerId>; 2],
    /// Monotonic deterministic ID counter for signaling blocks.
    pub next_block_id: u16,

    // --- Derived caches (NEVER serialized; rebuilt deterministically on restore) ---
    pub(crate) chord_luts: BTreeMap<u16, Vec<ChordSample>>,
    pub(crate) chunk_index: BTreeMap<[u32; 3], Vec<u32>>,
    pub(crate) unit_to_train: BTreeMap<usize, (u16, usize)>,
    pub(crate) mounted_to_car: BTreeMap<usize, (u16, usize, [Fx; 3], i32)>,
    /// Dense O(1) lookup table mirroring `unit_to_train` + `mounted_to_car` for hot loops.
    pub(crate) unit_consist_dense: Vec<Option<u16>>,
}

impl RailNetwork {
    pub fn new(tuning: RailTuning) -> Self {
        Self {
            tuning,
            nodes: Vec::new(),
            edges: Vec::new(),
            sections: Vec::new(),
            crossings: Vec::new(),
            trains: Vec::new(),
            depots: Vec::new(),
            loaders: Vec::new(),
            build_escrow: [None, None],
            next_block_id: 1,
            chord_luts: BTreeMap::new(),
            chunk_index: BTreeMap::new(),
            unit_to_train: BTreeMap::new(),
            mounted_to_car: BTreeMap::new(),
            unit_consist_dense: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.iter().all(Option::is_none)
            && self.edges.iter().all(Option::is_none)
            && self.sections.iter().all(Option::is_none)
            && self.crossings.iter().all(Option::is_none)
            && self.trains.iter().all(Option::is_none)
            && self.depots.is_empty()
            && self.loaders.is_empty()
            && self.build_escrow == [None, None]
    }

    /// Free-list slot allocation (NEVER `swap_remove`, preserving slot ID stability).
    fn alloc_slot<T>(list: &mut Vec<Option<T>>, max_len: usize, item: T) -> Option<usize> {
        if let Some(idx) = list.iter().position(Option::is_none) {
            list[idx] = Some(item);
            return Some(idx);
        }
        if list.len() >= max_len {
            return None;
        }
        let idx = list.len();
        list.push(Some(item));
        Some(idx)
    }

    /// Lightweight O(cars) rebuild of unit<->train lookup maps without re-baking track LUTs
    /// or spatial chunk indices (used on dispatch, coupling, mounting, and train retirement).
    pub fn rebuild_train_unit_maps(&mut self) {
        self.unit_to_train.clear();
        self.mounted_to_car.clear();
        let mut max_uid = 0usize;
        for (tid, train_opt) in self.trains.iter().enumerate() {
            let Some(train) = train_opt else { continue };
            if matches!(train.state, TrainState::DerailSettled) {
                continue;
            }
            for (ci, car) in train.cars.iter().enumerate() {
                self.unit_to_train.insert(car.unit_id, (tid as u16, ci));
                max_uid = max_uid.max(car.unit_id + 1);
                for m in &car.mounted {
                    self.mounted_to_car.insert(
                        m.unit_id,
                        (tid as u16, ci, m.local_offset, m.yaw_offset),
                    );
                    max_uid = max_uid.max(m.unit_id + 1);
                }
            }
        }
        self.unit_consist_dense.clear();
        self.unit_consist_dense.resize(max_uid, None);
        for (&uid, &(tid, _)) in &self.unit_to_train {
            self.unit_consist_dense[uid] = Some(tid);
        }
        for (&uid, &(tid, _, _, _)) in &self.mounted_to_car {
            self.unit_consist_dense[uid] = Some(tid);
        }
    }

    /// Rebuild all derived spatial & lookup caches from authoritative state.
    pub fn rebuild_derived_caches(&mut self) {
        self.chord_luts.clear();
        self.chunk_index.clear();

        let step = Fx::from_int(CHORD_STEP_CELLS);
        for (eid, edge_opt) in self.edges.iter().enumerate() {
            let Some(edge) = edge_opt else { continue };
            let (_total, lut) = bake_chain(&edge.curves, step);
            self.chord_luts.insert(eid as u16, lut);
        }

        let cs = CS as i32;
        for (sid, sec_opt) in self.sections.iter().enumerate() {
            let Some(sec) = sec_opt else { continue };
            let cmin = [
                sec.bbox_min[0].max(0) / cs,
                sec.bbox_min[1].max(0) / cs,
                sec.bbox_min[2].max(0) / cs,
            ];
            let cmax = [
                sec.bbox_max[0].max(0) / cs,
                sec.bbox_max[1].max(0) / cs,
                sec.bbox_max[2].max(0) / cs,
            ];
            for cy in cmin[1]..=cmax[1] {
                for cz in cmin[2]..=cmax[2] {
                    for cx in cmin[0]..=cmax[0] {
                        self.chunk_index
                            .entry([cx as u32, cy as u32, cz as u32])
                            .or_default()
                            .push(sid as u32);
                    }
                }
            }
        }
        for list in self.chunk_index.values_mut() {
            list.sort_unstable();
            list.dedup();
        }
        self.rebuild_train_unit_maps();
    }

    pub fn is_rail_car(&self, unit_id: usize) -> bool {
        self.unit_to_train.contains_key(&unit_id)
    }

    pub fn is_mounted(&self, unit_id: usize) -> bool {
        self.mounted_to_car.contains_key(&unit_id)
    }

    #[inline]
    pub fn is_rail_bound(&self, unit_id: usize) -> bool {
        self.consist_of(unit_id).is_some()
    }

    #[inline]
    pub fn consist_of(&self, unit_id: usize) -> Option<u16> {
        self.unit_consist_dense.get(unit_id).copied().flatten()
    }

    pub fn train_speed_cells_s(&self, train_id: u16) -> Fx {
        self.trains
            .get(usize::from(train_id))
            .and_then(|t| t.as_ref())
            .map_or(Fx::ZERO, |t| t.vel)
    }

    pub fn consist_mass_tons(&self, train_id: u16) -> u32 {
        self.trains
            .get(usize::from(train_id))
            .and_then(|t| t.as_ref())
            .map_or(0, |t| t.total_mass_tons)
    }

    /// True if voxel `p` falls inside the clear kinematic envelope of any
    /// operational/damaged rail section (protects rails from `natural_rebake`
    /// inside `world_deposit_blockers`).
    pub fn in_operational_clearance(&self, p: [i32; 3]) -> bool {
        let cs = CS as u32;
        if p[0] < 0 || p[1] < 0 || p[2] < 0 {
            return false;
        }
        let key = [p[0] as u32 / cs, p[1] as u32 / cs, p[2] as u32 / cs];
        let Some(sids) = self.chunk_index.get(&key) else {
            return false;
        };
        for &sid in sids {
            let Some(Some(sec)) = self.sections.get(sid as usize) else {
                continue;
            };
            if sec.state.passable()
                && p[0] >= sec.bbox_min[0]
                && p[0] <= sec.bbox_max[0]
                && p[1] >= sec.bbox_min[1]
                && p[1] <= sec.bbox_max[1]
                && p[2] >= sec.bbox_min[2]
                && p[2] <= sec.bbox_max[2]
            {
                return true;
            }
        }
        false
    }

    /// True if column `(x, z)` is within `margin` cells of an allied track's
    /// foundation (prevents allied diggers in `economic_face` from undermining
    /// their own rail lines).
    pub fn near_allied_track(&self, p: [i32; 3], allied: bool, margin: i32) -> bool {
        for edge_opt in &self.edges {
            let Some(edge) = edge_opt else { continue };
            if edge.allied != allied {
                continue;
            }
            for &sid in &edge.sections {
                let Some(Some(sec)) = self.sections.get(sid as usize) else {
                    continue;
                };
                if p[0] >= sec.bbox_min[0] - margin
                    && p[0] <= sec.bbox_max[0] + margin
                    && p[2] >= sec.bbox_min[2] - margin
                    && p[2] <= sec.bbox_max[2] + margin
                {
                    return true;
                }
            }
        }
        false
    }

    /// True if a rail unit is currently riding inside a player-dug fortified
    /// trench (`SectionKind::Trench`) or native tunnel (`SectionKind::Tunnel`).
    pub fn unit_in_fortified_corridor(&self, unit_id: usize) -> Option<SectionKind> {
        let &(tid, _) = self.unit_to_train.get(&unit_id)?;
        let train = self.trains.get(usize::from(tid))?.as_ref()?;
        let edge = self.edges.get(usize::from(train.edge))?.as_ref()?;
        for &sid in &edge.sections {
            let Some(Some(sec)) = self.sections.get(sid as usize) else {
                continue;
            };
            if train.s >= sec.s0 && train.s <= sec.s1 {
                if matches!(sec.kind, SectionKind::Trench | SectionKind::Tunnel) {
                    return Some(sec.kind);
                }
            }
        }
        None
    }

    /// Lightweight crossing-yield speed cap called inside `Motion::traffic_hint_from`.
    /// Never injects static obstacles into A* `positions`, preventing detour onto tracks.
    pub fn crossing_speed_limit(
        &self,
        pos: [Fx; 3],
        forward: [Fx; 2],
        own_radius: Fx,
        brake: Fx,
        current_speed: Fx,
    ) -> Fx {
        let mut limit = current_speed;
        let stop_margin = Fx::from_int(self.tuning.crossing_stop_margin_cells);
        for crossing_opt in &self.crossings {
            let Some(c) = crossing_opt else { continue };
            if !c.gate_closed {
                continue;
            }
            let dx = Fx::from_int(c.pos[0]).sub(pos[0]);
            let dz = Fx::from_int(c.pos[2]).sub(pos[2]);
            let ahead = dx.mul(forward[0]).add(dz.mul(forward[1]));
            let track_edge = Fx::from_int(c.half_width).add(own_radius);
            let clearance = track_edge.add(stop_margin);
            // Only skip if already physically inside the track envelope (`ahead <= track_edge`)
            // so a vehicle caught on the rails clears them instead of stalling on the track.
            if ahead <= track_edge || ahead > Fx::from_int(self.tuning.crossing_approach_cells) {
                continue;
            }
            let lateral = dx.mul(forward[1]).sub(dz.mul(forward[0])).abs();
            if lateral > Fx::from_int(c.half_width + 48) {
                continue;
            }
            if ahead <= clearance {
                return Fx::ZERO;
            }
            let gap = ahead.sub(clearance);
            // v_stop = sqrt(2 * brake * gap) in exact integer Fx.
            let two_a_g = brake.mul(gap).mul(Fx::from_int(2));
            let v_stop = if two_a_g > Fx::ZERO {
                two_a_g.sqrt_fast()
            } else {
                Fx::ZERO
            };
            limit = limit.min(v_stop);
        }
        limit
    }

    /// Read-only lookup of an existing node within snap radius (`<= 24` cells)
    /// belonging to `allied`. Never mutates `self.nodes`.
    fn find_existing_node(&self, pos: [i32; 3], allied: bool) -> Option<u16> {
        let snap_r2 = 24i64 * 24i64;
        for (idx, n_opt) in self.nodes.iter().enumerate() {
            let Some(n) = n_opt else { continue };
            if n.allied != allied {
                continue;
            }
            let dx = i64::from(n.pos[0] - pos[0]);
            let dy = i64::from(n.pos[1] - pos[1]);
            let dz = i64::from(n.pos[2] - pos[2]);
            if dx * dx + dy * dy + dz * dz <= snap_r2 {
                return Some(idx as u16);
            }
        }
        None
    }

    /// True if `out_tan` (pointing away from `node_id`) overlaps an existing
    /// outgoing branch at `node_id` within ~15 degrees (`dot > 0.965`).
    fn branch_overlaps_node(&self, node_id: u16, out_tan: [Fx; 3]) -> bool {
        let Some(Some(node)) = self.nodes.get(usize::from(node_id)) else {
            return false;
        };
        let thresh = Fx::from_ratio(965, 1000);
        for &eid in &node.edges {
            let Some(Some(edge)) = self.edges.get(usize::from(eid)) else {
                continue;
            };
            let Some(lut) = self.chord_luts.get(&eid) else {
                continue;
            };
            let ex_tan = if edge.a == node_id {
                let Some(s0) = lut.first() else { continue };
                s0.tangent
            } else if edge.b == node_id {
                let Some(s1) = lut.last() else { continue };
                [s1.tangent[0].neg(), s1.tangent[1].neg(), s1.tangent[2].neg()]
            } else {
                continue;
            };
            let dot = out_tan[0]
                .mul(ex_tan[0])
                .add(out_tan[1].mul(ex_tan[1]))
                .add(out_tan[2].mul(ex_tan[2]));
            if dot > thresh {
                return true;
            }
        }
        false
    }

    /// Attempt to split an existing straight, unoccupied, passable allied edge
    /// when a new track endpoint lands within 24 cells of its interior, creating
    /// a live junction node at the snapped centerline point (`P1-16`).
    fn try_split_edge_at(&mut self, world: &World, pos: [i32; 3], allied: bool) -> Option<u16> {
        let snap_h2 = 24i64 * 24i64;
        let mut best: Option<(i64, u16, Fx, ChordSample)> = None;
        for (eid_usize, edge_opt) in self.edges.iter().enumerate() {
            let Some(edge) = edge_opt else { continue };
            let eid = eid_usize as u16;
            if edge.allied != allied
                || edge.dynamic_span_idx.is_some()
                || edge.curves.len() != 1
                || !matches!(edge.curves[0], TrackCurve::Line { .. })
                || edge.total_len < Fx::from_int(72)
                || !self.edge_passable(eid)
            {
                continue;
            }
            // Never split an edge that any live train is currently using or routed over.
            let in_use = self.trains.iter().flatten().any(|t| {
                !matches!(t.state, TrainState::DerailSettled)
                    && (t.edge == eid
                        || t.trail.iter().any(|&(pe, _, _)| pe == eid)
                        || t.route.iter().any(|rs| rs.edge == eid)
                        || t.schedule.iter().any(|st| st.edge == eid))
            });
            if in_use {
                continue;
            }
            let Some(lut) = self.chord_luts.get(&eid) else {
                continue;
            };
            let margin = Fx::from_int(32);
            for (idx, cs) in lut.iter().enumerate() {
                let s = Fx::from_int((idx as i32).saturating_mul(CHORD_STEP_CELLS))
                    .min(edge.total_len);
                if s < margin || edge.total_len.sub(s) < margin {
                    continue;
                }
                let dx = i64::from(cs.pos[0].to_int_trunc() - pos[0]);
                let dy = i64::from(cs.pos[1].to_int_trunc() - pos[1]).abs();
                let dz = i64::from(cs.pos[2].to_int_trunc() - pos[2]);
                let d2 = dx * dx + dz * dz;
                if dy <= 12 && d2 <= snap_h2 && best.is_none_or(|(bd, _, _, _)| d2 < bd) {
                    best = Some((d2, eid, s, *cs));
                }
            }
        }
        let (_, old_eid, split_s, cs) = best?;

        let (old_a, old_b, lanes, smooth_grade, start, end, old_len, old_secs) = {
            let e = self.edges[usize::from(old_eid)].as_ref()?;
            let TrackCurve::Line {
                start,
                end,
                smooth_grade,
            } = e.curves[0]
            else {
                return None;
            };
            (
                e.a,
                e.b,
                e.lanes,
                smooth_grade,
                start,
                end,
                e.total_len,
                e.sections.clone(),
            )
        };
        let len_a = split_s;
        let len_b = old_len.sub(split_s);
        let sec_len_i = self.tuning.section_len_cells.max(16);
        let cnt_a = ((len_a.to_int_trunc() + sec_len_i - 1) / sec_len_i).max(1) as usize;
        let cnt_b = ((len_b.to_int_trunc() + sec_len_i - 1) / sec_len_i).max(1) as usize;
        let free_nodes = self.nodes.iter().filter(|n| n.is_none()).count()
            + self.tuning.max_nodes.saturating_sub(self.nodes.len());
        let free_edges = self.edges.iter().filter(|e| e.is_none()).count()
            + self.tuning.max_edges.saturating_sub(self.edges.len());
        let free_sections = self.sections.iter().filter(|s| s.is_none()).count()
            + self.tuning.max_sections.saturating_sub(self.sections.len())
            + old_secs.len();
        if free_nodes < 1 || free_edges < 1 || free_sections < cnt_a + cnt_b {
            return None;
        }

        let mid_pos_i = cs.pos.map(|v| v.to_int_trunc());
        let mid_node = Self::alloc_slot(
            &mut self.nodes,
            self.tuning.max_nodes,
            RailNode {
                pos: mid_pos_i,
                tangent: cs.tangent,
                lanes,
                allied,
                edges: Vec::new(),
                switch_target: 0,
            },
        )? as u16;

        let curve_a = vec![TrackCurve::Line {
            start,
            end: cs.pos,
            smooth_grade,
        }];
        let curve_b = vec![TrackCurve::Line {
            start: cs.pos,
            end,
            smooth_grade,
        }];
        let step = Fx::from_int(CHORD_STEP_CELLS);
        let (actual_len_a, lut_a) = bake_chain(&curve_a, step);
        let (actual_len_b, lut_b) = bake_chain(&curve_b, step);

        let block_id = self.next_block_id;
        self.next_block_id = self.next_block_id.wrapping_add(1).max(1);
        let new_eid = Self::alloc_slot(
            &mut self.edges,
            self.tuning.max_edges,
            RailEdge {
                a: mid_node,
                b: old_b,
                lanes,
                allied,
                curves: curve_b,
                total_len: actual_len_b,
                sections: Vec::new(),
                block_id,
                lane_reservations: [None; MAX_RAIL_LANES as usize],
                dynamic_span_idx: None,
            },
        )? as u16;

        // Free old sections and rebuild fresh sections for both halves (preserving Operational state).
        for sid in old_secs {
            if let Some(slot) = self.sections.get_mut(sid as usize) {
                *slot = None;
            }
        }
        let half_w = (i32::from(lanes) * self.tuning.lane_pitch_cells) / 2 + 4;
        let clear_h = if lanes <= 1 {
            self.tuning.clearance_height_cells
        } else {
            self.tuning.wide_clearance_height_cells
        };
        let sec_len = Fx::from_int(sec_len_i);
        let mut build_secs = |eid: u16, lut: &[ChordSample], tlen: Fx, cnt: usize| -> Vec<u32> {
            let mut ids = Vec::with_capacity(cnt);
            for i in 0..cnt {
                let s0 = sec_len.mul(Fx::from_int(i as i32)).min(tlen);
                let s1 = if i + 1 == cnt {
                    tlen
                } else {
                    sec_len.mul(Fx::from_int((i + 1) as i32)).min(tlen)
                };
                let (kind, bbox_min, bbox_max, trench_depth, has_roof, target_cells) =
                    self.classify_section(world, lut, tlen, s0, s1, lanes, half_w, clear_h);
                let len_cells = (s1.sub(s0).to_int_trunc()).max(1) as u64;
                let unit_cost = if kind == SectionKind::Bridge {
                    self.tuning.bridge_cost_iu_per_lane_cell
                } else {
                    self.tuning.track_cost_iu_per_lane_cell
                };
                let total_cost = len_cells
                    .saturating_mul(u64::from(lanes))
                    .saturating_mul(unit_cost);
                let tc = target_cells.max(1);
                if let Some(sid) = Self::alloc_slot(
                    &mut self.sections,
                    self.tuning.max_sections,
                    RailSection {
                        edge: eid,
                        s0,
                        s1,
                        lanes,
                        kind,
                        state: SectionState::Operational,
                        bbox_min,
                        bbox_max,
                        target_cells: tc,
                        placed_cells: tc,
                        intact_cells: tc,
                        paid_matter: total_cost,
                        total_cost,
                        water_depth: 0,
                        trench_depth,
                        has_roof,
                        build_cursor: tc,
                    },
                ) {
                    ids.push(sid as u32);
                }
            }
            ids
        };
        let secs_a = build_secs(old_eid, &lut_a, actual_len_a, cnt_a);
        let secs_b = build_secs(new_eid, &lut_b, actual_len_b, cnt_b);

        if let Some(Some(ea)) = self.edges.get_mut(usize::from(old_eid)) {
            ea.a = old_a;
            ea.b = mid_node;
            ea.curves = curve_a;
            ea.total_len = actual_len_a;
            ea.sections = secs_a;
        }
        if let Some(Some(eb)) = self.edges.get_mut(usize::from(new_eid)) {
            eb.sections = secs_b;
        }
        if let Some(Some(nb)) = self.nodes.get_mut(usize::from(old_b)) {
            for e in &mut nb.edges {
                if *e == old_eid {
                    *e = new_eid;
                }
            }
            nb.edges.sort_unstable();
            nb.edges.dedup();
        }
        if let Some(Some(nm)) = self.nodes.get_mut(usize::from(mid_node)) {
            nm.edges = vec![old_eid, new_eid];
            nm.edges.sort_unstable();
        }
        // Remap depots, loaders, and crossings past `split_s` onto `new_eid`.
        for d in &mut self.depots {
            if d.edge == old_eid && d.s > actual_len_a {
                d.edge = new_eid;
                d.s = d.s.sub(actual_len_a).clamp(Fx::ZERO, actual_len_b);
            }
        }
        for l in &mut self.loaders {
            if l.edge == old_eid && l.s > actual_len_a {
                l.edge = new_eid;
                l.s = l.s.sub(actual_len_a).clamp(Fx::ZERO, actual_len_b);
            }
        }
        for c in self.crossings.iter_mut().flatten() {
            if c.edge == old_eid && c.s > actual_len_a {
                c.edge = new_eid;
                c.s = c.s.sub(actual_len_a).clamp(Fx::ZERO, actual_len_b);
            }
        }
        self.rebuild_derived_caches();
        Some(mid_node)
    }

    /// Add a custom-width (`lanes: 1..=8`) filleted track edge between waypoints.
    /// Automatically classifies every 16 m section (`Surface`, `Bridge`, `Trench`,
    /// `Tunnel`) from the real voxel `World`, checks grade & minimum turn radius,
    /// and optionally builds it immediately (`prebuilt = true`) or queues it for
    /// conserved voxel construction (`SectionState::Building`).
    pub fn add_track_line(
        &mut self,
        world: &mut World,
        dynamic_spans: &mut Vec<DynamicSpan>,
        waypoints: &[[i32; 3]],
        lanes: u8,
        allied: bool,
        prebuilt: bool,
    ) -> Result<u16, &'static str> {
        if lanes == 0 || lanes > self.tuning.max_lanes {
            return Err("invalid lane count");
        }
        if waypoints.len() < 2 {
            return Err("need at least 2 waypoints");
        }
        for &wp in waypoints {
            if wp[0] < 8
                || wp[1] < 4
                || wp[2] < 8
                || wp[0] >= world.nx as i32 - 8
                || wp[1] >= world.ny as i32 - 8
                || wp[2] >= world.nz as i32 - 8
            {
                return Err("waypoint out of world bounds");
            }
        }

        // Reject zero-length / self-loop edges BEFORE mutating any existing node (`P1-04`).
        let wp_start = waypoints[0];
        let wp_end = *waypoints.last().unwrap();
        {
            let dx = i64::from(wp_start[0] - wp_end[0]);
            let dy = i64::from(wp_start[1] - wp_end[1]);
            let dz = i64::from(wp_start[2] - wp_end[2]);
            if dx * dx + dy * dy + dz * dz <= 24 * 24 {
                return Err("zero-length loop edge");
            }
        }
        let existing_a = self.find_existing_node(wp_start, allied);
        let existing_b = self.find_existing_node(wp_end, allied);
        if existing_a.is_some() && existing_a == existing_b {
            return Err("zero-length loop edge");
        }

        let min_r = Fx::from_int(self.tuning.min_turn_radius(lanes));
        let curves =
            build_curves_from_waypoints(waypoints, min_r).ok_or("track turn radius too tight")?;
        if curves.is_empty() {
            return Err("degenerate track geometry");
        }
        let step = Fx::from_int(CHORD_STEP_CELLS);
        let (total_len, lut) = bake_chain(&curves, step);
        if total_len < Fx::from_int(16) || lut.len() < 2 {
            return Err("track segment too short");
        }

        // Validate longitudinal grade along baked chords against `max_grade_permille`.
        let max_grade = Fx::from_ratio(self.tuning.max_grade_permille as i32, 1000);
        for sample in &lut {
            if sample.tangent[1].abs() > max_grade {
                return Err("track grade exceeds maximum slope");
            }
        }

        // Reject overlapping duplicate branches at existing junctions (`P1-16`).
        let start_tan = lut.first().unwrap().tangent;
        let end_tan = lut.last().unwrap().tangent;
        let end_out_tan = [end_tan[0].neg(), end_tan[1].neg(), end_tan[2].neg()];
        if let Some(na) = existing_a {
            if self.branch_overlaps_node(na, start_tan) {
                return Err("track overlaps existing branch at start junction");
            }
        }
        if let Some(nb) = existing_b {
            if self.branch_overlaps_node(nb, end_out_tan) {
                return Err("track overlaps existing branch at end junction");
            }
        }

        // Native tunnel & trench excavation check: refuse laying track straight through undug
        // solid rock/terrain! Uses the shared multi-lane headroom validator (`P1-3`) so server,
        // client replica, and UI planner always agree 1-to-1.
        if !check_track_headroom_clear(
            [world.nx, world.ny, world.nz],
            &self.tuning,
            &lut,
            total_len,
            lanes,
            |x, y, z| world.solid(x, y, z),
        ) {
            return Err("track headroom obstructed — excavate trench or tunnel first");
        }

        // Pre-validate slot capacities BEFORE mutating `self.nodes`/`self.edges` (`P1-04`).
        let sec_len = Fx::from_int(self.tuning.section_len_cells);
        let count = ((total_len.to_int_trunc() + self.tuning.section_len_cells - 1)
            / self.tuning.section_len_cells)
            .max(1);
        let need_nodes = usize::from(existing_a.is_none()) + usize::from(existing_b.is_none());
        let free_nodes = self.nodes.iter().filter(|n| n.is_none()).count()
            + self.tuning.max_nodes.saturating_sub(self.nodes.len());
        let free_edges = self.edges.iter().filter(|e| e.is_none()).count()
            + self.tuning.max_edges.saturating_sub(self.edges.len());
        let free_sections = self.sections.iter().filter(|s| s.is_none()).count()
            + self.tuning.max_sections.saturating_sub(self.sections.len());
        if free_nodes < need_nodes {
            return Err("node capacity reached");
        }
        if free_edges < 1 {
            return Err("edge capacity reached");
        }
        if free_sections < count as usize {
            return Err("section capacity reached");
        }

        // Support mid-edge junction splitting when an endpoint lands cleanly on the
        // interior of an existing straight passable edge (`P1-16`), provided spare slots exist.
        let mut resolved_a = existing_a;
        let mut resolved_b = existing_b;
        if resolved_a.is_none() && free_edges >= 2 && free_sections >= count as usize + 2 {
            resolved_a = self.try_split_edge_at(world, wp_start, allied);
        }
        if resolved_b.is_none() {
            let cur_free_edges = self.edges.iter().filter(|e| e.is_none()).count()
                + self.tuning.max_edges.saturating_sub(self.edges.len());
            let cur_free_secs = self.sections.iter().filter(|s| s.is_none()).count()
                + self.tuning.max_sections.saturating_sub(self.sections.len());
            if cur_free_edges >= 2 && cur_free_secs >= count as usize + 2 {
                resolved_b = self.try_split_edge_at(world, wp_end, allied);
            }
        }
        if resolved_a.is_some() && resolved_a == resolved_b {
            return Err("zero-length loop edge");
        }

        let node_a = match resolved_a {
            Some(id) => {
                if let Some(Some(n)) = self.nodes.get_mut(usize::from(id)) {
                    n.lanes = n.lanes.max(lanes);
                }
                id
            }
            None => Self::alloc_slot(
                &mut self.nodes,
                self.tuning.max_nodes,
                RailNode {
                    pos: wp_start,
                    tangent: start_tan,
                    lanes,
                    allied,
                    edges: Vec::new(),
                    switch_target: 0,
                },
            )
            .ok_or("node capacity reached")? as u16,
        };
        let node_b = match resolved_b {
            Some(id) => {
                if let Some(Some(n)) = self.nodes.get_mut(usize::from(id)) {
                    n.lanes = n.lanes.max(lanes);
                }
                id
            }
            None => Self::alloc_slot(
                &mut self.nodes,
                self.tuning.max_nodes,
                RailNode {
                    pos: wp_end,
                    tangent: end_tan,
                    lanes,
                    allied,
                    edges: Vec::new(),
                    switch_target: 0,
                },
            )
            .ok_or("node capacity reached")? as u16,
        };

        let block_id = self.next_block_id;
        self.next_block_id = self.next_block_id.wrapping_add(1).max(1);
        let edge_id = Self::alloc_slot(
            &mut self.edges,
            self.tuning.max_edges,
            RailEdge {
                a: node_a,
                b: node_b,
                lanes,
                allied,
                curves,
                total_len,
                sections: Vec::new(),
                block_id,
                lane_reservations: [None; MAX_RAIL_LANES as usize],
                dynamic_span_idx: None,
            },
        )
        .ok_or("edge capacity reached")? as u16;

        // Partition edge into <= section_len_cells physical segments.
        let half_w = (i32::from(lanes) * self.tuning.lane_pitch_cells) / 2 + 4;
        let clear_h = if lanes <= 1 {
            self.tuning.clearance_height_cells
        } else {
            self.tuning.wide_clearance_height_cells
        };
        let mut section_ids = Vec::with_capacity(count as usize);
        let mut any_bridge = false;
        let mut bridge_min = [i32::MAX; 3];
        let mut bridge_max = [i32::MIN; 3];

        for i in 0..count {
            let s0 = sec_len.mul(Fx::from_int(i)).min(total_len);
            let s1 = if i + 1 == count {
                total_len
            } else {
                sec_len.mul(Fx::from_int(i + 1)).min(total_len)
            };
            let (kind, bbox_min, bbox_max, trench_depth, has_roof, target_cells) =
                self.classify_section(world, &lut, total_len, s0, s1, lanes, half_w, clear_h);
            if kind == SectionKind::Bridge {
                any_bridge = true;
                for a in 0..3 {
                    bridge_min[a] = bridge_min[a].min(bbox_min[a]);
                    bridge_max[a] = bridge_max[a].max(bbox_max[a]);
                }
            }
            let len_cells = (s1.sub(s0).to_int_trunc()).max(1) as u64;
            let unit_cost = if kind == SectionKind::Bridge {
                self.tuning.bridge_cost_iu_per_lane_cell
            } else {
                self.tuning.track_cost_iu_per_lane_cell
            };
            let total_cost = len_cells
                .saturating_mul(u64::from(lanes))
                .saturating_mul(unit_cost);
            let state = if prebuilt {
                SectionState::Operational
            } else {
                SectionState::Building
            };
            let sec = RailSection {
                edge: edge_id,
                s0,
                s1,
                lanes,
                kind,
                state,
                bbox_min,
                bbox_max,
                target_cells: target_cells.max(1),
                placed_cells: if prebuilt { target_cells.max(1) } else { 0 },
                intact_cells: if prebuilt { target_cells.max(1) } else { 0 },
                paid_matter: if prebuilt { total_cost } else { 0 },
                total_cost,
                water_depth: 0,
                trench_depth,
                has_roof,
                build_cursor: if prebuilt { target_cells } else { 0 },
            };
            let sid = Self::alloc_slot(&mut self.sections, self.tuning.max_sections, sec)
                .ok_or("section capacity reached")? as u32;
            section_ids.push(sid);
        }

        if prebuilt {
            // Stamp prebuilt structural bed/bridge voxels directly into the world.
            self.stamp_edge_voxels(world, &lut, total_len, &section_ids, lanes, dynamic_spans, any_bridge, bridge_min, bridge_max, edge_id);
        }

        if let Some(Some(edge)) = self.edges.get_mut(usize::from(edge_id)) {
            edge.sections = section_ids;
        }
        if let Some(Some(na)) = self.nodes.get_mut(usize::from(node_a)) {
            na.edges.push(edge_id);
            na.edges.sort_unstable();
            na.edges.dedup();
        }
        if let Some(Some(nb)) = self.nodes.get_mut(usize::from(node_b)) {
            nb.edges.push(edge_id);
            nb.edges.sort_unstable();
            nb.edges.dedup();
        }

        self.rebuild_derived_caches();
        Ok(edge_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn classify_section(
        &self,
        world: &World,
        lut: &[ChordSample],
        total_len: Fx,
        s0: Fx,
        s1: Fx,
        lanes: u8,
        half_w: i32,
        clear_h: i32,
    ) -> (SectionKind, [i32; 3], [i32; 3], i32, bool, u32) {
        let mut bmin = [i32::MAX; 3];
        let mut bmax = [i32::MIN; 3];
        let mut samples = 0u32;
        let mut bridge_samples = 0u32;
        let mut roof_samples = 0u32;
        let mut trench_depth_sum = 0i64;
        let mut s = s0;
        let stride = Fx::from_int(8);
        let pitch = Fx::from_int(self.tuning.lane_pitch_cells);

        while s <= s1 {
            let cs = sample_lut(lut, total_len, s);
            let cx = cs.pos[0].to_int_trunc();
            let cy = cs.pos[1].to_int_trunc();
            let cz = cs.pos[2].to_int_trunc();
            bmin[0] = bmin[0].min((cx - half_w).max(0));
            bmin[1] = bmin[1].min((cy - self.tuning.bridge_deck_thick_cells).max(0));
            bmin[2] = bmin[2].min((cz - half_w).max(0));
            bmax[0] = bmax[0].max((cx + half_w).min(world.nx as i32 - 1));
            bmax[1] = bmax[1].max((cy + clear_h).min(world.ny as i32 - 1));
            bmax[2] = bmax[2].max((cz + half_w).min(world.nz as i32 - 1));

            // Check gap beneath ALL lanes `0..lanes` -> Bridge detection (`P0-1` Ловушка А).
            // Tunnels keep solid ground at `cy - 1` (`drop == 0`), so any lane with `drop >= min_clear`
            // marks this sample airborne and ensures abutment sections (e.g. STOCK[28] `x=540..580`)
            // are built as 6-connected solid `SectionKind::Bridge` rather than `Surface`.
            let mut sample_bridge = false;
            for lane in 0..lanes {
                let lat = lane_center_offset(lanes, 1, lane, pitch);
                let lx = cs.pos[0].add(cs.right[0].mul(lat)).to_int_trunc();
                let lz = cs.pos[2].add(cs.right[2].mul(lat)).to_int_trunc();
                let mut drop = 0i32;
                while drop < self.tuning.bridge_min_clearance_cells + 4 {
                    let y = cy - 1 - drop;
                    if y < 0
                        || lx < 0
                        || lz < 0
                        || lx >= world.nx as i32
                        || lz >= world.nz as i32
                        || world.solid(lx as u32, y as u32, lz as u32)
                    {
                        break;
                    }
                    drop += 1;
                }
                if drop >= self.tuning.bridge_min_clearance_cells {
                    sample_bridge = true;
                    break;
                }
            }
            if sample_bridge {
                bridge_samples += 1;
            }

            // Check solid roof cover above clearance height -> Tunnel detection.
            let roof_y0 = (cy + clear_h).min(world.ny as i32 - 1);
            let roof_y1 = (roof_y0 + self.tuning.borer_min_rock_roof_cells).min(world.ny as i32);
            let mut roof_solid = 0i32;
            if cx >= 0 && cz >= 0 && cx < world.nx as i32 && cz < world.nz as i32 {
                for ry in roof_y0..roof_y1 {
                    if world.solid(cx as u32, ry as u32, cz as u32) {
                        roof_solid += 1;
                    }
                }
            }
            if roof_solid >= (self.tuning.borer_min_rock_roof_cells / 2).max(2) {
                roof_samples += 1;
            }

            // Check earthen/rock walls flanking both sides -> Fortified Trench detection.
            let mut side_h = [0i32; 2];
            for (si, sign) in [-1i32, 1i32].into_iter().enumerate() {
                let mut best_h = 0i32;
                let mut probe = half_w + 4;
                while probe <= half_w + 32 {
                    let off = Fx::from_int(probe * sign);
                    let wx = cs.pos[0].add(cs.right[0].mul(off)).to_int_trunc();
                    let wz = cs.pos[2].add(cs.right[2].mul(off)).to_int_trunc();
                    if wx >= 0 && wz >= 0 && wx < world.nx as i32 && wz < world.nz as i32 {
                        let mut h = 0i32;
                        while h < clear_h && cy + h < world.ny as i32 {
                            if world.solid(wx as u32, (cy + h) as u32, wz as u32) {
                                h += 1;
                            } else {
                                break;
                            }
                        }
                        if h > best_h {
                            best_h = h;
                        }
                    }
                    probe += 4;
                }
                side_h[si] = best_h;
            }
            trench_depth_sum += i64::from(side_h[0].min(side_h[1]));
            samples += 1;
            if s == s1 {
                break;
            }
            s = s.add(stride).min(s1);
        }

        let avg_trench = if samples > 0 {
            (trench_depth_sum / i64::from(samples)) as i32
        } else {
            0
        };
        let has_roof = samples > 0 && roof_samples * 2 >= samples;
        let kind = if samples > 0 && bridge_samples > 0 {
            SectionKind::Bridge
        } else if has_roof {
            SectionKind::Tunnel
        } else if avg_trench >= self.tuning.trench_cover_depth_cells {
            SectionKind::Trench
        } else {
            SectionKind::Surface
        };
        // Approximate structural cells: solid 6-connected bridge deck (`33 * (deck_thick + 1)`
        // per airborne lane-cell) vs ballast slab + dual rail strips on land (`P0-1` Ловушка Г).
        let len = (s1.sub(s0).to_int_trunc()).max(1) as u32;
        let target_cells = if kind == SectionKind::Bridge {
            let air_len = bridge_samples.saturating_mul(8).min(len);
            let land_len = len.saturating_sub(air_len);
            let deck_h = u32::from((self.tuning.bridge_deck_thick_cells + 1).max(1) as u16);
            air_len
                .saturating_mul(u32::from(lanes))
                .saturating_mul(33)
                .saturating_mul(deck_h)
                .saturating_add(land_len.saturating_mul(u32::from(lanes)).saturating_mul(33))
                .max(1)
        } else {
            let per_step = u32::from(lanes) * (pitch.to_int_trunc() as u32 / 2);
            (len / 2).max(1).saturating_mul(per_step.max(4))
        };
        (kind, bmin, bmax, avg_trench, has_roof, target_cells)
    }

    #[allow(clippy::too_many_arguments)]
    fn stamp_edge_voxels(
        &mut self,
        world: &mut World,
        lut: &[ChordSample],
        total_len: Fx,
        section_ids: &[u32],
        lanes: u8,
        dynamic_spans: &mut Vec<DynamicSpan>,
        any_bridge: bool,
        _bridge_min: [i32; 3],
        _bridge_max: [i32; 3],
        edge_id: u16,
    ) {
        let bed_mat = self.tuning.bed_material;
        let rail_mat = self.tuning.rail_material;
        let pitch = Fx::from_int(self.tuning.lane_pitch_cells);
        let half_w = (i32::from(lanes) * self.tuning.lane_pitch_cells) / 2 + 4;
        let deck_thick = self.tuning.bridge_deck_thick_cells;
        let pier_spacing = self.tuning.bridge_pier_spacing_cells;
        let pier_half = self.tuning.bridge_pier_width_cells / 2;
        let mut piers: Vec<RangeBlock> = Vec::new();
        let mut last_pier_s = -pier_spacing;
        let mut air_min = [i32::MAX; 3];
        let mut air_max = [i32::MIN; 3];
        let mut slice_cols: Vec<(i32, i32, bool)> = Vec::with_capacity(96);

        for &sid in section_ids {
            let Some(Some(sec)) = self.sections.get_mut(sid as usize) else {
                continue;
            };
            let is_bridge = sec.kind == SectionKind::Bridge;
            let mut placed = 0u32;
            let mut s = sec.s0;
            let step = Fx::from_int(if is_bridge { 1 } else { 2 });
            while s <= sec.s1 {
                let cs = sample_lut(lut, total_len, s);
                let prev_cs = if is_bridge && s > Fx::ZERO {
                    Some(sample_lut(lut, total_len, s.sub(Fx::from_int(1)).max(Fx::ZERO)))
                } else {
                    None
                };
                let cy = cs.pos[1].to_int_trunc();
                let y_deck_bot = (cy - deck_thick).max(1);
                let y_top = cy.min(world.ny as i32 - 2);
                let mut step_airborne = false;

                for lane in 0..lanes {
                    let lat_center = lane_center_offset(lanes, 1, lane, pitch);
                    if is_bridge {
                        // Solid 6-connected monolithic deck slice with Manhattan bridging for
                        // diagonal and curved bridges (`P0-1` Ловушка Б).
                        collect_bridge_lane_slice(cs, prev_cs, lat_center, &mut slice_cols);
                        for &(wx, wz, is_rail) in &slice_cols {
                            if wx < 1
                                || wz < 1
                                || wx >= world.nx as i32 - 1
                                || wz >= world.nz as i32 - 1
                            {
                                continue;
                            }
                            for y in y_deck_bot..=y_top {
                                let mat = if y == y_top && is_rail { rail_mat } else { bed_mat };
                                if !world.solid(wx as u32, y as u32, wz as u32) {
                                    world.queue_edit(Edit::put(wx as u32, y as u32, wz as u32, mat));
                                    placed += 1;
                                }
                            }
                        }
                    } else {
                        for d_lat in (-16..=16).step_by(4) {
                            let lat = lat_center.add(Fx::from_int(d_lat));
                            let wx = cs.pos[0].add(cs.right[0].mul(lat)).to_int_trunc();
                            let wz = cs.pos[2].add(cs.right[2].mul(lat)).to_int_trunc();
                            if wx < 1
                                || wz < 1
                                || wx >= world.nx as i32 - 1
                                || wz >= world.nz as i32 - 1
                            {
                                continue;
                            }
                            let is_rail = (d_lat.abs() - 10).abs() <= 2;
                            let y_bot = (cy - 2).max(1);
                            for y in y_bot..=y_top {
                                let mat = if y == y_top && is_rail { rail_mat } else { bed_mat };
                                if !world.solid(wx as u32, y as u32, wz as u32) {
                                    world.queue_edit(Edit::put(wx as u32, y as u32, wz as u32, mat));
                                    placed += 1;
                                }
                            }
                        }
                    }
                    if is_bridge {
                        let cx = cs.pos[0].add(cs.right[0].mul(lat_center)).to_int_trunc();
                        let cz = cs.pos[2].add(cs.right[2].mul(lat_center)).to_int_trunc();
                        let cg = pier_column_ground(world, cx, cz, y_deck_bot, rail_mat, bed_mat);
                        if y_deck_bot > cg + 1 {
                            step_airborne = true;
                        }
                    }
                }
                if step_airborne {
                    let cx0 = cs.pos[0].to_int_trunc();
                    let cz0 = cs.pos[2].to_int_trunc();
                    let rx = cs.right[0].abs().mul(Fx::from_int(half_w)).to_int_trunc()
                        + cs.tangent[0].abs().mul(Fx::from_int(8)).to_int_trunc()
                        + 2;
                    let rz = cs.right[2].abs().mul(Fx::from_int(half_w)).to_int_trunc()
                        + cs.tangent[2].abs().mul(Fx::from_int(8)).to_int_trunc()
                        + 2;
                    air_min[0] = air_min[0].min(cx0 - rx);
                    air_min[1] = air_min[1].min(y_deck_bot);
                    air_min[2] = air_min[2].min(cz0 - rz);
                    air_max[0] = air_max[0].max(cx0 + rx);
                    air_max[1] = air_max[1].max(y_top + 1);
                    air_max[2] = air_max[2].max(cz0 + rz);
                }
                // Stamp bridge piers down to per-column natural terrain ground across all lanes.
                let si = s.to_int_trunc();
                if is_bridge && si - last_pier_s >= pier_spacing {
                    let mut stamped_any_pier = false;
                    for lane in 0..lanes {
                        let lat_center = lane_center_offset(lanes, 1, lane, pitch);
                        let cx = cs.pos[0].add(cs.right[0].mul(lat_center)).to_int_trunc();
                        let cz = cs.pos[2].add(cs.right[2].mul(lat_center)).to_int_trunc();
                        let px0 = (cx - pier_half).max(1);
                        let px1 = (cx + pier_half).min(world.nx as i32 - 1);
                        let pz0 = (cz - pier_half).max(1);
                        let pz1 = (cz + pier_half).min(world.nz as i32 - 1);
                        let mut min_y_ground = y_deck_bot;
                        for z in pz0..pz1 {
                            for x in px0..px1 {
                                let g = pier_column_ground(world, x, z, y_deck_bot, rail_mat, bed_mat);
                                if g < min_y_ground {
                                    min_y_ground = g;
                                }
                            }
                        }
                        if y_deck_bot > min_y_ground + 1 {
                            stamped_any_pier = true;
                            for z in pz0..pz1 {
                                for x in px0..px1 {
                                    let g = pier_column_ground(world, x, z, y_deck_bot, rail_mat, bed_mat);
                                    for y in g..y_deck_bot {
                                        if !world.solid(x as u32, y as u32, z as u32) {
                                            world.queue_edit(Edit::put(x as u32, y as u32, z as u32, rail_mat));
                                        }
                                    }
                                }
                            }
                            let pier_blk = RangeBlock {
                                min: [px0, min_y_ground, pz0],
                                max: [px1, y_deck_bot, pz1],
                                material: rail_mat,
                            };
                            if !piers.contains(&pier_blk) {
                                piers.push(pier_blk);
                            }
                        }
                    }
                    if stamped_any_pier {
                        last_pier_s = si;
                    }
                }
                if s == sec.s1 {
                    break;
                }
                s = s.add(step).min(sec.s1);
            }
            sec.placed_cells = placed.max(1);
            sec.target_cells = placed.max(1);
            sec.intact_cells = placed.max(1);
        }

        if any_bridge && !piers.is_empty() && air_min[0] < air_max[0] {
            let span_idx = dynamic_spans.len();
            // Bound `DynamicSpan.deck` strictly to the actual airborne canyon span (`±8` abutment
            // overlap, `P0-1` Ловушка Г) so pier collapse drops the viaduct without carving rock banks.
            dynamic_spans.push(DynamicSpan {
                deck: RangeBlock {
                    min: [
                        air_min[0].max(0),
                        air_min[1].max(0),
                        air_min[2].max(0),
                    ],
                    max: [
                        air_max[0].min(world.nx as i32),
                        air_max[1].min(world.ny as i32),
                        air_max[2].min(world.nz as i32),
                    ],
                    material: rail_mat,
                },
                piers,
            });
            if let Some(Some(edge)) = self.edges.get_mut(usize::from(edge_id)) {
                edge.dynamic_span_idx = Some(span_idx);
            }
        }
    }

    /// Progressive conserved construction of `Building` rail sections within
    /// `rail_edits_in_flight` budget, debiting side `store` into `ground` and
    /// unrevealing confirmed ground voxels via `Ledger::unreveal_ground`.
    /// Deduplicates overlapping curve truncations within a tick, never skips a
    /// slice when edit budget expires mid-slice, and stamps bridge piers +
    /// registers a collapsible `DynamicSpan` when a bridge section finishes.
    #[allow(clippy::too_many_arguments)]
    pub fn step_construction(
        &mut self,
        world: &mut World,
        dynamic_spans: &mut Vec<DynamicSpan>,
        ledger: &mut Ledger,
        ground_id: ContainerId,
        side_stores: [Option<ContainerId>; 2],
        unit_boxes: &[([i32; 3], [i32; 3])],
        per_voxel_matter: impl Fn(u16) -> u64,
    ) {
        // Wait for any deferred voxel edits from the previous tick to flush first
        // so `world.solid(...)` reflects every already-paid voxel (`NEW-P0-3`).
        if world.has_pending_edits() {
            return;
        }
        let mut budget = self.tuning.rail_edits_in_flight as usize;
        if budget == 0 {
            return;
        }
        let bed_mat = self.tuning.bed_material;
        let rail_mat = self.tuning.rail_material;
        let bed_cost = per_voxel_matter(bed_mat).max(1);
        let rail_cost = per_voxel_matter(rail_mat).max(1);
        let pitch = Fx::from_int(self.tuning.lane_pitch_cells);
        let deck_thick = self.tuning.bridge_deck_thick_cells;
        let pier_spacing = self.tuning.bridge_pier_spacing_cells;
        let pier_half = self.tuning.bridge_pier_width_cells / 2;
        let mut queued_this_tick: BTreeSet<[u32; 3]> = BTreeSet::new();
        let in_unit = |x: i32, y: i32, z: i32| {
            unit_boxes.iter().any(|&(lo, hi)| {
                x >= lo[0] && x <= hi[0] && y >= lo[1] && y <= hi[1] && z >= lo[2] && z <= hi[2]
            })
        };

        for sid in 0..self.sections.len() {
            if budget == 0 {
                break;
            }
            let Some(sec_edge) = self.sections[sid].as_ref().and_then(|s| {
                (s.state == SectionState::Building || s.state == SectionState::Planned)
                    .then_some(s.edge)
            }) else {
                continue;
            };
            let Some(Some(edge)) = self.edges.get(usize::from(sec_edge)) else {
                continue;
            };
            let allied = edge.allied;
            let edge_total_len = edge.total_len;
            let edge_span_idx = edge.dynamic_span_idx;
            let side = usize::from(!allied);
            let Some(store_id) = side_stores[side] else {
                continue;
            };
            let Some(lut) = self.chord_luts.get(&sec_edge).cloned() else {
                continue;
            };

            let sec = self.sections[sid].as_mut().unwrap();
            sec.state = SectionState::Building;
            let lanes = sec.lanes;
            let is_bridge = sec.kind == SectionKind::Bridge;
            let s_step: i32 = if is_bridge { 1 } else { 2 };
            let len_steps = ((sec.s1.sub(sec.s0).to_int_trunc()) / s_step).max(1) as u32;
            let pier_step_stride = (pier_spacing / s_step).max(1) as u32;
            let mut slice_cols: Vec<(i32, i32, bool)> = Vec::with_capacity(96);

            while sec.build_cursor <= len_steps && budget > 0 {
                let s = sec
                    .s0
                    .add(Fx::from_int((sec.build_cursor * s_step as u32) as i32))
                    .min(sec.s1);
                let cs = sample_lut(&lut, edge_total_len, s);
                let prev_cs = if is_bridge && s > Fx::ZERO {
                    Some(sample_lut(
                        &lut,
                        edge_total_len,
                        s.sub(Fx::from_int(1)).max(Fx::ZERO),
                    ))
                } else {
                    None
                };
                let cy = cs.pos[1].to_int_trunc();
                let y_deck_bot = (cy - deck_thick).max(1);
                let y_top = cy.min(world.ny as i32 - 2);
                let is_pier_step = is_bridge
                    && (sec.build_cursor == 0
                        || sec.build_cursor == len_steps
                        || sec.build_cursor % pier_step_stride == 0);
                let mut affordable = true;
                let mut slice_complete = true;

                for lane in 0..lanes {
                    let lat_center = lane_center_offset(lanes, 1, lane, pitch);
                    // STEP 1 (PIER FIRST, `P0-1` Ловушка В): On bridge pier steps, build the pier
                    // bottom-up from per-column natural ground all the way to `y_deck_bot` BEFORE
                    // placing any deck slice voxels so zero unanchored deck voxels exist on any tick!
                    if is_pier_step {
                        let cx = cs.pos[0].add(cs.right[0].mul(lat_center)).to_int_trunc();
                        let cz = cs.pos[2].add(cs.right[2].mul(lat_center)).to_int_trunc();
                        let px0 = (cx - pier_half).max(1);
                        let px1 = (cx + pier_half).min(world.nx as i32 - 1);
                        let pz0 = (cz - pier_half).max(1);
                        let pz1 = (cz + pier_half).min(world.nz as i32 - 1);
                        let mut min_y_ground = y_deck_bot;
                        for z in pz0..pz1 {
                            for x in px0..px1 {
                                let g = pier_column_ground(world, x, z, y_deck_bot, rail_mat, bed_mat);
                                if g < min_y_ground {
                                    min_y_ground = g;
                                }
                            }
                        }
                        if y_deck_bot > min_y_ground + 1 {
                            'pier: for y in min_y_ground..y_deck_bot {
                                for z in pz0..pz1 {
                                    for x in px0..px1 {
                                        if budget == 0 {
                                            slice_complete = false;
                                            break 'pier;
                                        }
                                        let g = pier_column_ground(
                                            world, x, z, y_deck_bot, rail_mat, bed_mat,
                                        );
                                        if y < g {
                                            continue;
                                        }
                                        let k = [x as u32, y as u32, z as u32];
                                        if world.solid(k[0], k[1], k[2])
                                            || in_unit(x, y, z)
                                            || !queued_this_tick.insert(k)
                                        {
                                            continue;
                                        }
                                        if ledger.held(store_id) < rail_cost
                                            || !ledger.can_deposit_ground(ground_id, rail_cost)
                                        {
                                            queued_this_tick.remove(&k);
                                            affordable = false;
                                            slice_complete = false;
                                            break 'pier;
                                        }
                                        if ledger.transfer(store_id, ground_id, rail_cost)
                                            == rail_cost
                                        {
                                            let ok = ledger.unreveal_ground(ground_id, rail_cost);
                                            debug_assert!(ok);
                                            world.queue_edit(Edit::put(k[0], k[1], k[2], rail_mat));
                                            sec.paid_matter =
                                                sec.paid_matter.saturating_add(rail_cost);
                                            sec.placed_cells = sec.placed_cells.saturating_add(1);
                                            sec.intact_cells = sec.intact_cells.saturating_add(1);
                                            budget -= 1;
                                        }
                                    }
                                }
                            }
                            if !affordable || !slice_complete {
                                break;
                            }
                        }
                    }

                    // STEP 2: Place deck/bed slice. For `is_bridge`, `collect_bridge_lane_slice`
                    // orders columns center-outward (`0, -1, 1, ..., -16, 16`) with 6-connected
                    // Manhattan bridging to both `d_lat ± 1` and `prev_s`, so every partial-budget
                    // tick remains 100% 6-connected to the finished pier or prior solid slice!
                    if is_bridge {
                        collect_bridge_lane_slice(cs, prev_cs, lat_center, &mut slice_cols);
                        for &(wx, wz, is_rail) in &slice_cols {
                            if wx < 1
                                || wz < 1
                                || wx >= world.nx as i32 - 1
                                || wz >= world.nz as i32 - 1
                            {
                                continue;
                            }
                            // Pre-check whole-column edit budget & matter cost (`P2-1a`) so a
                            // downhill-graded bridge (`cy(s) == cy(s-1) - 1`) never places an
                            // isolated bottom voxel without its upper 6-connected layers.
                            let mut need_edits = 0usize;
                            let mut need_cost = 0u64;
                            for y in y_deck_bot..=y_top {
                                let key = [wx as u32, y as u32, wz as u32];
                                if world.solid(key[0], key[1], key[2])
                                    || in_unit(wx, y, wz)
                                    || queued_this_tick.contains(&key)
                                {
                                    continue;
                                }
                                let mat = if y == y_top && is_rail { rail_mat } else { bed_mat };
                                let cost = if mat == rail_mat { rail_cost } else { bed_cost };
                                need_edits += 1;
                                need_cost = need_cost.saturating_add(cost);
                            }
                            if need_edits == 0 {
                                continue;
                            }
                            if budget < need_edits {
                                slice_complete = false;
                                break;
                            }
                            if ledger.held(store_id) < need_cost
                                || !ledger.can_deposit_ground(ground_id, need_cost)
                            {
                                affordable = false;
                                slice_complete = false;
                                break;
                            }
                            for y in y_deck_bot..=y_top {
                                let key = [wx as u32, y as u32, wz as u32];
                                if world.solid(key[0], key[1], key[2])
                                    || in_unit(wx, y, wz)
                                    || !queued_this_tick.insert(key)
                                {
                                    continue;
                                }
                                let mat = if y == y_top && is_rail { rail_mat } else { bed_mat };
                                let cost = if mat == rail_mat { rail_cost } else { bed_cost };
                                let moved = ledger.transfer(store_id, ground_id, cost);
                                if moved == cost {
                                    let ok = ledger.unreveal_ground(ground_id, cost);
                                    debug_assert!(ok);
                                    world.queue_edit(Edit::put(key[0], key[1], key[2], mat));
                                    sec.paid_matter = sec.paid_matter.saturating_add(cost);
                                    sec.placed_cells = sec.placed_cells.saturating_add(1);
                                    sec.intact_cells = sec.intact_cells.saturating_add(1);
                                    budget -= 1;
                                }
                            }
                        }
                    } else {
                        for d_lat in (-16..=16).step_by(4) {
                            if budget == 0 {
                                slice_complete = false;
                                break;
                            }
                            let lat = lat_center.add(Fx::from_int(d_lat));
                            let wx = cs.pos[0].add(cs.right[0].mul(lat)).to_int_trunc();
                            let wz = cs.pos[2].add(cs.right[2].mul(lat)).to_int_trunc();
                            if wx < 1
                                || wz < 1
                                || wx >= world.nx as i32 - 1
                                || wz >= world.nz as i32 - 1
                            {
                                continue;
                            }
                            let is_rail = (d_lat.abs() - 10).abs() <= 2;
                            let y_bot = (cy - 1).max(1);
                            for y in y_bot..=y_top {
                                if budget == 0 {
                                    slice_complete = false;
                                    break;
                                }
                                let key = [wx as u32, y as u32, wz as u32];
                                if world.solid(key[0], key[1], key[2])
                                    || in_unit(wx, y, wz)
                                    || !queued_this_tick.insert(key)
                                {
                                    continue;
                                }
                                let mat = if y == y_top && is_rail { rail_mat } else { bed_mat };
                                let cost = if mat == rail_mat { rail_cost } else { bed_cost };
                                if ledger.held(store_id) < cost
                                    || !ledger.can_deposit_ground(ground_id, cost)
                                {
                                    queued_this_tick.remove(&key);
                                    affordable = false;
                                    slice_complete = false;
                                    break;
                                }
                                let moved = ledger.transfer(store_id, ground_id, cost);
                                if moved == cost {
                                    let ok = ledger.unreveal_ground(ground_id, cost);
                                    debug_assert!(ok);
                                    world.queue_edit(Edit::put(key[0], key[1], key[2], mat));
                                    sec.paid_matter = sec.paid_matter.saturating_add(cost);
                                    sec.placed_cells = sec.placed_cells.saturating_add(1);
                                    sec.intact_cells = sec.intact_cells.saturating_add(1);
                                    budget -= 1;
                                }
                            }
                            if !affordable || !slice_complete {
                                break;
                            }
                        }
                    }
                    if !affordable || !slice_complete {
                        break;
                    }
                }
                if !affordable || !slice_complete {
                    break;
                }
                sec.build_cursor += 1;
            }
            if sec.build_cursor > len_steps {
                sec.target_cells = sec.placed_cells.max(1);
                sec.intact_cells = sec.placed_cells.max(1);
                sec.state = SectionState::Operational;
                // Register or extend collapsible piers + airborne-bounded `DynamicSpan` (`P0-1`).
                if is_bridge {
                    let s0 = sec.s0;
                    let s1 = sec.s1;
                    let half_w = (i32::from(lanes) * self.tuning.lane_pitch_cells) / 2 + 4;
                    let mut piers = Vec::new();
                    let mut air_min = [i32::MAX; 3];
                    let mut air_max = [i32::MIN; 3];
                    let mut step_idx = 0u32;
                    while step_idx <= len_steps {
                        let sp = s0
                            .add(Fx::from_int((step_idx * s_step as u32) as i32))
                            .min(s1);
                        let cs = sample_lut(&lut, edge_total_len, sp);
                        let cy = cs.pos[1].to_int_trunc();
                        let y_deck_bot = (cy - deck_thick).max(1);
                        let y_top = cy.min(world.ny as i32 - 2);
                        let want_pier = step_idx == 0
                            || step_idx == len_steps
                            || step_idx % pier_step_stride == 0;
                        let mut step_airborne = false;
                        for lane in 0..lanes {
                            let lat_center = lane_center_offset(lanes, 1, lane, pitch);
                            let cx = cs.pos[0].add(cs.right[0].mul(lat_center)).to_int_trunc();
                            let cz = cs.pos[2].add(cs.right[2].mul(lat_center)).to_int_trunc();
                            let cg = pier_column_ground(world, cx, cz, y_deck_bot, rail_mat, bed_mat);
                            if y_deck_bot > cg + 1 {
                                step_airborne = true;
                            }
                            if want_pier {
                                let px0 = (cx - pier_half).max(1);
                                let px1 = (cx + pier_half).min(world.nx as i32 - 1);
                                let pz0 = (cz - pier_half).max(1);
                                let pz1 = (cz + pier_half).min(world.nz as i32 - 1);
                                let mut min_y_ground = y_deck_bot;
                                for z in pz0..pz1 {
                                    for x in px0..px1 {
                                        let g = pier_column_ground(
                                            world, x, z, y_deck_bot, rail_mat, bed_mat,
                                        );
                                        if g < min_y_ground {
                                            min_y_ground = g;
                                        }
                                    }
                                }
                                if y_deck_bot > min_y_ground + 1 {
                                    let pier_blk = RangeBlock {
                                        min: [px0, min_y_ground, pz0],
                                        max: [px1, y_deck_bot, pz1],
                                        material: rail_mat,
                                    };
                                    if !piers.contains(&pier_blk) {
                                        piers.push(pier_blk);
                                    }
                                }
                            }
                        }
                        if step_airborne {
                            let cx0 = cs.pos[0].to_int_trunc();
                            let cz0 = cs.pos[2].to_int_trunc();
                            let rx = cs.right[0].abs().mul(Fx::from_int(half_w)).to_int_trunc()
                                + cs.tangent[0].abs().mul(Fx::from_int(8)).to_int_trunc()
                                + 2;
                            let rz = cs.right[2].abs().mul(Fx::from_int(half_w)).to_int_trunc()
                                + cs.tangent[2].abs().mul(Fx::from_int(8)).to_int_trunc()
                                + 2;
                            air_min[0] = air_min[0].min(cx0 - rx);
                            air_min[1] = air_min[1].min(y_deck_bot);
                            air_min[2] = air_min[2].min(cz0 - rz);
                            air_max[0] = air_max[0].max(cx0 + rx);
                            air_max[1] = air_max[1].max(y_top + 1);
                            air_max[2] = air_max[2].max(cz0 + rz);
                        }
                        step_idx += 1;
                    }
                    if !piers.is_empty() && air_min[0] < air_max[0] {
                        let dmin = [air_min[0].max(0), air_min[1].max(0), air_min[2].max(0)];
                        let dmax = [
                            air_max[0].min(world.nx as i32),
                            air_max[1].min(world.ny as i32),
                            air_max[2].min(world.nz as i32),
                        ];
                        if let Some(existing_idx) = edge_span_idx {
                            if let Some(span) = dynamic_spans.get_mut(existing_idx) {
                                for a in 0..3 {
                                    span.deck.min[a] = span.deck.min[a].min(dmin[a]);
                                    span.deck.max[a] = span.deck.max[a].max(dmax[a]);
                                }
                                // Deduplicate piers across section boundaries & `RepairRail` (`NEW-P1-1`).
                                for p in piers {
                                    if !span.piers.contains(&p) {
                                        span.piers.push(p);
                                    }
                                }
                            }
                        } else {
                            let span_idx = dynamic_spans.len();
                            dynamic_spans.push(DynamicSpan {
                                deck: RangeBlock {
                                    min: dmin,
                                    max: dmax,
                                    material: rail_mat,
                                },
                                piers,
                            });
                            if let Some(Some(edge_mut)) = self.edges.get_mut(usize::from(sec_edge)) {
                                edge_mut.dynamic_span_idx = Some(span_idx);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Re-queue all `Damaged` or `Broken` sections on `edge_id` for conserved
    /// reconstruction (`step_construction` rebuilds only missing voxels, `P1-11`).
    pub fn repair_edge(&mut self, edge_id: u16, allied: bool) -> bool {
        let Some(Some(edge)) = self.edges.get(usize::from(edge_id)) else {
            return false;
        };
        if edge.allied != allied {
            return false;
        }
        // Refuse repairing under an occupying live train.
        let occupied = self.trains.iter().flatten().any(|t| {
            !matches!(t.state, TrainState::DerailSettled)
                && (t.edge == edge_id || t.trail.iter().any(|&(pe, _, _)| pe == edge_id))
        });
        if occupied {
            return false;
        }
        let sec_ids = edge.sections.clone();
        let mut queued = false;
        for sid in sec_ids {
            if let Some(Some(sec)) = self.sections.get_mut(sid as usize) {
                if matches!(sec.state, SectionState::Damaged | SectionState::Broken) {
                    sec.state = SectionState::Building;
                    sec.build_cursor = 0;
                    queued = true;
                }
            }
        }
        queued
    }

    /// Demolish an unoccupied allied rail edge, detaching it cleanly from its
    /// endpoints and freeing isolated nodes, sections, crossings, and span piers (`P1-11`).
    pub fn demolish_edge(
        &mut self,
        edge_id: u16,
        allied: bool,
        dynamic_spans: &mut [DynamicSpan],
    ) -> bool {
        let Some(Some(edge)) = self.edges.get(usize::from(edge_id)) else {
            return false;
        };
        if edge.allied != allied {
            return false;
        }
        let train_using = self.trains.iter().flatten().any(|t| {
            !matches!(t.state, TrainState::DerailSettled)
                && (t.edge == edge_id
                    || t.trail.iter().any(|&(pe, _, _)| pe == edge_id)
                    || t.route.iter().any(|rs| rs.edge == edge_id)
                    || t.schedule.iter().any(|st| st.edge == edge_id))
        });
        if train_using
            || self.depots.iter().any(|d| d.edge == edge_id)
            || self.loaders.iter().any(|l| l.edge == edge_id)
        {
            return false;
        }
        let (node_a, node_b, sec_ids, span_idx) =
            (edge.a, edge.b, edge.sections.clone(), edge.dynamic_span_idx);
        for sid in sec_ids {
            if let Some(slot) = self.sections.get_mut(sid as usize) {
                *slot = None;
            }
        }
        for c_opt in &mut self.crossings {
            if c_opt.as_ref().is_some_and(|c| c.edge == edge_id) {
                *c_opt = None;
            }
        }
        if let Some(si) = span_idx {
            if let Some(sp) = dynamic_spans.get_mut(si) {
                sp.piers.clear();
            }
        }
        for nid in [node_a, node_b] {
            let mut drop_node = false;
            if let Some(Some(n)) = self.nodes.get_mut(usize::from(nid)) {
                n.edges.retain(|&e| e != edge_id);
                if n.edges.is_empty() {
                    drop_node = true;
                } else if usize::from(n.switch_target) >= n.edges.len() {
                    n.switch_target = 0;
                }
            }
            if drop_node {
                self.nodes[usize::from(nid)] = None;
            }
        }
        self.edges[usize::from(edge_id)] = None;
        self.rebuild_derived_caches();
        true
    }

    /// Incremental invalidation triggered ONLY for sections overlapping dirty
    /// 16x16x16 voxel chunks from `refresh_rubble`'s `&changed`, `water`, or
    /// collapsed bodies.
    pub fn invalidate_chunks(
        &mut self,
        world: &World,
        dirty_chunks: &BTreeSet<[u32; 3]>,
        water_depth_at: impl Fn(i32, i32, i32) -> i32,
    ) {
        if dirty_chunks.is_empty() || self.chunk_index.is_empty() {
            return;
        }
        let mut touched_sections: BTreeSet<u32> = BTreeSet::new();
        for chunk in dirty_chunks {
            if let Some(sids) = self.chunk_index.get(chunk) {
                for &sid in sids {
                    touched_sections.insert(sid);
                }
            }
        }
        let pitch = Fx::from_int(self.tuning.lane_pitch_cells);
        let dmg_permille = self.tuning.damage_ratio_permille;
        let brk_permille = self.tuning.broken_ratio_permille;
        let max_water = self.tuning.max_water_depth_cells;

        for sid in touched_sections {
            let Some(sec) = self.sections.get(sid as usize).and_then(|s| s.as_ref()) else {
                continue;
            };
            if matches!(sec.state, SectionState::Planned | SectionState::Building) {
                continue;
            }
            let edge_id = sec.edge;
            let s0 = sec.s0;
            let s1 = sec.s1;
            let lanes = sec.lanes;
            let clear_h = if lanes <= 1 {
                self.tuning.clearance_height_cells
            } else {
                self.tuning.wide_clearance_height_cells
            };
            let Some(Some(edge)) = self.edges.get(usize::from(edge_id)) else {
                continue;
            };
            let edge_total_len = edge.total_len;
            let Some(lut) = self.chord_luts.get(&edge_id) else {
                continue;
            };

            let mut total_probes = 0u32;
            let mut solid_bed = 0u32;
            let mut blocked_clearance = 0u32;
            let mut peak_water = 0i32;
            let mut s = s0;
            let step = Fx::from_int(4);

            while s <= s1 {
                let cs = sample_lut(lut, edge_total_len, s);
                let cy = cs.pos[1].to_int_trunc();
                for lane in 0..lanes {
                    let lat_c = lane_center_offset(lanes, 1, lane, pitch);
                    for d_lat in [-8i32, 0, 8] {
                        let lat = lat_c.add(Fx::from_int(d_lat));
                        let wx = cs.pos[0].add(cs.right[0].mul(lat)).to_int_trunc();
                        let wz = cs.pos[2].add(cs.right[2].mul(lat)).to_int_trunc();
                        if wx < 0
                            || wz < 0
                            || cy < 1
                            || wx >= world.nx as i32
                            || wz >= world.nz as i32
                            || cy >= world.ny as i32
                        {
                            continue;
                        }
                        total_probes += 1;
                        if world.solid(wx as u32, cy as u32, wz as u32)
                            || world.solid(wx as u32, (cy - 1) as u32, wz as u32)
                        {
                            solid_bed += 1;
                        }
                        // Check if rock cave-in or rubble blocked the tunnel/rail clearance envelope!
                        let y_check = (cy + 8).min(world.ny as i32 - 1);
                        let y_top = (cy + clear_h / 2).min(world.ny as i32 - 1);
                        if world.solid(wx as u32, y_check as u32, wz as u32)
                            || world.solid(wx as u32, y_top as u32, wz as u32)
                        {
                            blocked_clearance += 1;
                        }
                        let wd = water_depth_at(wx, cy + 1, wz);
                        if wd > peak_water {
                            peak_water = wd;
                        }
                    }
                }
                if s == s1 {
                    break;
                }
                s = s.add(step).min(s1);
            }

            if let Some(Some(sec_mut)) = self.sections.get_mut(sid as usize) {
                sec_mut.water_depth = peak_water;
                if total_probes == 0 {
                    continue;
                }
                let missing_permille = ((total_probes - solid_bed) * 1000) / total_probes;
                let blocked_permille = (blocked_clearance * 1000) / total_probes;
                sec_mut.intact_cells =
                    (sec_mut.target_cells as u64 * u64::from(solid_bed) / u64::from(total_probes))
                        as u32;
                if missing_permille >= brk_permille || blocked_permille >= 250 {
                    sec_mut.state = SectionState::Broken;
                } else if peak_water > max_water {
                    sec_mut.state = SectionState::Flooded;
                } else if missing_permille >= dmg_permille {
                    sec_mut.state = SectionState::Damaged;
                } else {
                    sec_mut.state = SectionState::Operational;
                }
            }
        }
    }

    /// Toggle the active outgoing branch at a junction node (`switch_target`).
    /// Refuses toggling while any live train is physically straddling the junction.
    pub fn toggle_switch(&mut self, node_id: u16, branch: Option<u8>) -> bool {
        let Some(Some(node)) = self.nodes.get(usize::from(node_id)) else {
            return false;
        };
        if node.edges.is_empty() {
            return false;
        }
        if self.is_junction_occupied(node_id) {
            return false;
        }
        let Some(Some(node_mut)) = self.nodes.get_mut(usize::from(node_id)) else {
            return false;
        };
        let deg = node_mut.edges.len().min(255);
        if deg == 0 {
            return false;
        }
        node_mut.switch_target = match branch {
            Some(b) => (usize::from(b) % deg) as u8,
            None => ((usize::from(node_mut.switch_target) + 1) % deg) as u8,
        };
        true
    }

    /// True if ANY live car (nose, body, or rear cars on `trail`) of any non-derailed train
    /// lies within 48 cells of junction `node_id`.
    pub fn is_junction_occupied(&self, node_id: u16) -> bool {
        let Some(Some(node)) = self.nodes.get(usize::from(node_id)) else {
            return false;
        };
        let npos = node.pos;
        for t in self.trains.iter().flatten() {
            if matches!(t.state, TrainState::Derailing | TrainState::DerailSettled) {
                continue;
            }
            if let Some(cs) = self.sample_edge_center(t.edge, t.s) {
                let dx = i64::from(cs.pos[0].to_int_trunc() - npos[0]);
                let dz = i64::from(cs.pos[2].to_int_trunc() - npos[2]);
                if dx * dx + dz * dz <= 48 * 48 {
                    return true;
                }
            }
            for c in &t.cars {
                if let Some((cs, _, _, _, _)) = self.sample_car_point(t, c.offset_s) {
                    let dx = i64::from(cs.pos[0].to_int_trunc() - npos[0]);
                    let dz = i64::from(cs.pos[2].to_int_trunc() - npos[2]);
                    if dx * dx + dz * dz <= 48 * 48 {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Sample an edge's centerline `ChordSample` at arc-length `s`.
    pub fn sample_edge_center(&self, edge_id: u16, s: Fx) -> Option<ChordSample> {
        let edge = self.edges.get(usize::from(edge_id))?.as_ref()?;
        let lut = self.chord_luts.get(&edge_id)?;
        Some(sample_lut(lut, edge.total_len, s))
    }

    /// Add a level crossing where a road or corridor crosses an edge at arc-length `s`.
    /// Clamps `s` to `[0, edge.total_len]` and deduplicates crossings within 32 cells on the same edge.
    pub fn add_crossing(&mut self, edge_id: u16, s: Fx) -> Option<u16> {
        let edge = self.edges.get(usize::from(edge_id))?.as_ref()?;
        let clamped_s = s.clamp(Fx::ZERO, edge.total_len);
        // Deduplicate: refuse stacking crossings within 32 cells of an existing crossing on `edge_id`.
        for c in self.crossings.iter().flatten() {
            if c.edge == edge_id && c.s.sub(clamped_s).abs() <= Fx::from_int(32) {
                return None;
            }
        }
        let lut = self.chord_luts.get(&edge_id)?;
        let cs = sample_lut(lut, edge.total_len, clamped_s);
        let pos = cs.pos.map(|v| v.to_int_trunc());
        let half_width = (i32::from(edge.lanes) * self.tuning.lane_pitch_cells) / 2 + 24;
        let id = Self::alloc_slot(
            &mut self.crossings,
            self.tuning.max_edges * 2,
            LevelCrossing {
                pos,
                edge: edge_id,
                s: clamped_s,
                half_width,
                axis: [cs.tangent[0], cs.tangent[2]],
                gate_closed: false,
                closed_ticks: 0,
                yield_ticks: 0,
            },
        )?;
        Some(id as u16)
    }

    /// Check if every section on `edge_id` is passable (not `Broken` / `Planned` / `Building`).
    pub fn edge_passable(&self, edge_id: u16) -> bool {
        let Some(Some(edge)) = self.edges.get(usize::from(edge_id)) else {
            return false;
        };
        edge.sections.iter().all(|&sid| {
            self.sections
                .get(sid as usize)
                .and_then(|s| s.as_ref())
                .is_some_and(|s| s.state.passable())
        })
    }

    /// Worst-case section state along `edge_id` near `s` (for speed caps & derailment).
    pub fn section_state_at(&self, edge_id: u16, s: Fx) -> Option<SectionState> {
        let edge = self.edges.get(usize::from(edge_id))?.as_ref()?;
        for &sid in &edge.sections {
            let Some(Some(sec)) = self.sections.get(sid as usize) else {
                continue;
            };
            if s >= sec.s0 && s <= sec.s1 {
                return Some(sec.state);
            }
        }
        edge.sections
            .last()
            .and_then(|&sid| self.sections.get(sid as usize))
            .and_then(|s| s.as_ref())
            .map(|s| s.state)
    }

    /// Deterministic Dijkstra route from `(start_edge, start_dir)` to `target_edge`,
    /// enforcing top-down multi-lane compatibility (`edge.lanes >= train_lanes`)
    /// and passable sections.
    pub fn plan_route(
        &self,
        train_id: u16,
        start_edge: u16,
        start_dir: i8,
        target_edge: u16,
        train_lanes: u8,
        allied: bool,
    ) -> Option<Vec<RouteStep>> {
        let se = self.edges.get(usize::from(start_edge))?.as_ref()?;
        let te = self.edges.get(usize::from(target_edge))?.as_ref()?;
        if se.allied != allied
            || te.allied != allied
            || se.lanes < train_lanes
            || te.lanes < train_lanes
            || !self.edge_passable(target_edge)
        {
            return None;
        }
        let start_lane = se.first_free_lane_offset(train_id, train_lanes).unwrap_or(0);
        if start_edge == target_edge {
            return Some(vec![RouteStep {
                edge: start_edge,
                dir: if start_dir >= 0 { 1 } else { -1 },
                lane_offset: start_lane,
            }]);
        }

        // State in Dijkstra: `(node_id)` with exact integer cost in world cells.
        let exit_node = if start_dir >= 0 { se.b } else { se.a };
        let mut dist: BTreeMap<u16, i64> = BTreeMap::new();
        let mut prev: BTreeMap<u16, (u16, u16, i8)> = BTreeMap::new(); // node -> (prev_node, edge_id, dir)
        let mut heap: BinaryHeap<Reverse<(i64, u16)>> = BinaryHeap::new();

        dist.insert(exit_node, 0);
        heap.push(Reverse((0, exit_node)));

        let mut goal_entry: Option<(u16, i8)> = None;
        while let Some(Reverse((d, u_node))) = heap.pop() {
            if dist.get(&u_node).is_some_and(|&best| d > best) {
                continue;
            }
            if u_node == te.a {
                goal_entry = Some((u_node, 1));
                break;
            }
            if u_node == te.b {
                goal_entry = Some((u_node, -1));
                break;
            }
            let Some(Some(node)) = self.nodes.get(usize::from(u_node)) else {
                continue;
            };
            for &eid in &node.edges {
                let Some(Some(edge)) = self.edges.get(usize::from(eid)) else {
                    continue;
                };
                if edge.allied != allied || edge.lanes < train_lanes || !self.edge_passable(eid) {
                    continue;
                }
                let Some(v_node) = edge.other_node(u_node) else {
                    continue;
                };
                let step_dir = if edge.a == u_node { 1i8 } else { -1i8 };
                let cost = d.saturating_add(i64::from(edge.total_len.to_int_trunc().max(1)));
                if dist.get(&v_node).is_none_or(|&best| cost < best) {
                    dist.insert(v_node, cost);
                    prev.insert(v_node, (u_node, eid, step_dir));
                    heap.push(Reverse((cost, v_node)));
                }
            }
        }

        let (mut cur_node, final_dir) = goal_entry?;
        let mut rev_steps = Vec::new();
        let goal_lane = te.first_free_lane_offset(train_id, train_lanes).unwrap_or(0);
        rev_steps.push(RouteStep {
            edge: target_edge,
            dir: final_dir,
            lane_offset: goal_lane,
        });
        while cur_node != exit_node {
            let &(pn, eid, sdir) = prev.get(&cur_node)?;
            let lane_off = self
                .edges
                .get(usize::from(eid))
                .and_then(|e| e.as_ref())
                .and_then(|e| e.first_free_lane_offset(train_id, train_lanes))
                .unwrap_or(0);
            rev_steps.push(RouteStep {
                edge: eid,
                dir: sdir,
                lane_offset: lane_off,
            });
            cur_node = pn;
        }
        rev_steps.push(RouteStep {
            edge: start_edge,
            dir: if start_dir >= 0 { 1 } else { -1 },
            lane_offset: start_lane,
        });
        rev_steps.reverse();
        Some(rev_steps)
    }

    /// Spawn a modular train consist onto `edge_id` at `s`, coupling `cars` in
    /// order (`cars[0]` is nose/front). Computes exact `offset_s` from car
    /// lengths and `coupler_gap_cells`.
    pub fn spawn_train(
        &mut self,
        allied: bool,
        lanes: u8,
        edge_id: u16,
        s: Fx,
        dir: i8,
        mut cars: Vec<TrainCar>,
    ) -> Result<u16, &'static str> {
        if cars.is_empty() || cars.len() > usize::from(self.tuning.max_cars_per_train) {
            return Err("invalid car count");
        }
        let edge = self
            .edges
            .get(usize::from(edge_id))
            .and_then(|e| e.as_ref())
            .ok_or("unknown edge")?;
        if lanes == 0 || lanes > edge.lanes {
            return Err("train wider than track");
        }
        let lane_offset = edge
            .first_free_lane_offset(u16::MAX, lanes)
            .ok_or("track lanes occupied")?;

        let gap = self.tuning.coupler_gap_cells;
        let mut cursor = Fx::ZERO;
        for (i, car) in cars.iter_mut().enumerate() {
            let half = Fx::from_int(car.length_cells / 2);
            if i == 0 {
                car.offset_s = half;
                cursor = Fx::from_int(car.length_cells + gap);
            } else {
                car.offset_s = cursor.add(half);
                cursor = cursor.add(Fx::from_int(car.length_cells + gap));
            }
        }

        let dir_norm = if dir >= 0 { 1 } else { -1 };
        let train_id = Self::alloc_slot(
            &mut self.trains,
            self.tuning.max_trains,
            Train {
                id: 0,
                allied,
                lanes,
                lane_offset,
                cars,
                edge: edge_id,
                s: s.clamp(Fx::ZERO, edge.total_len),
                dir: dir_norm,
                vel: Fx::ZERO,
                target_vel: Fx::ZERO,
                route: Vec::new(),
                route_cursor: 0,
                schedule: Vec::new(),
                stop_cursor: 0,
                dwell_ticks: 0,
                state: TrainState::Idle,
                brace_ticks: 0,
                total_mass_tons: 40,
                trail: Vec::new(),
            },
        )
        .ok_or("train capacity reached")? as u16;

        if let Some(Some(t)) = self.trains.get_mut(usize::from(train_id)) {
            t.id = train_id;
        }
        if let Some(Some(edge_mut)) = self.edges.get_mut(usize::from(edge_id)) {
            edge_mut.reserve_lanes(train_id, lane_offset, lanes);
        }
        self.rebuild_train_unit_maps();
        Ok(train_id)
    }

    /// Mount an existing building (`unit_id`) onto a `FlatDeck` car (`car_unit_id`).
    pub fn mount_building(
        &mut self,
        deck_unit_id: usize,
        building_unit_id: usize,
        local_offset: [Fx; 3],
        yaw_offset: i32,
    ) -> Result<(), &'static str> {
        let &(tid, ci) = self
            .unit_to_train
            .get(&deck_unit_id)
            .ok_or("target is not a rail car")?;
        let train = self
            .trains
            .get_mut(usize::from(tid))
            .and_then(|t| t.as_mut())
            .ok_or("train missing")?;
        let car = train.cars.get_mut(ci).ok_or("car missing")?;
        if car.role != CarRole::FlatDeck {
            return Err("buildings can only mount on RailDeck flat platforms");
        }
        if self.mounted_to_car.contains_key(&building_unit_id)
            || car.mounted.iter().any(|m| m.unit_id == building_unit_id)
        {
            return Err("already mounted");
        }
        // Reject overlapping buildings placed at the same deck slot.
        if car.mounted.iter().any(|m| {
            m.local_offset[0].sub(local_offset[0]).abs() < Fx::from_int(12)
                && m.local_offset[2].sub(local_offset[2]).abs() < Fx::from_int(12)
        }) {
            return Err("deck slot already occupied");
        }
        car.mounted.push(MountedBuilding {
            unit_id: building_unit_id,
            local_offset,
            yaw_offset,
            bolted: true,
        });
        self.rebuild_train_unit_maps();
        Ok(())
    }

    /// Unmount a building (`building_unit_id`) from its host `RailDeck` car (`P1-16`).
    /// Returns `Some((train_id, deck_unit_id))` on success.
    pub fn unmount_building(&mut self, building_unit_id: usize) -> Option<(u16, usize)> {
        let &(tid, ci, _, _) = self.mounted_to_car.get(&building_unit_id)?;
        let train = self.trains.get_mut(usize::from(tid))?.as_mut()?;
        let car = train.cars.get_mut(ci)?;
        let deck_uid = car.unit_id;
        let before = car.mounted.len();
        car.mounted.retain(|m| m.unit_id != building_unit_id);
        if car.mounted.len() == before {
            return None;
        }
        self.rebuild_train_unit_maps();
        Some((tid, deck_uid))
    }

    /// Recompute longitudinal `offset_s` values for every car in a consist.
    pub fn recompute_car_offsets(cars: &mut [TrainCar], coupler_gap: i32) -> Fx {
        let mut cursor = Fx::ZERO;
        for (i, car) in cars.iter_mut().enumerate() {
            let half = Fx::from_int(car.length_cells / 2);
            if i == 0 {
                car.offset_s = half;
                cursor = Fx::from_int(car.length_cells + coupler_gap);
            } else {
                car.offset_s = cursor.add(half);
                cursor = cursor.add(Fx::from_int(car.length_cells + coupler_gap));
            }
        }
        if cars.is_empty() {
            Fx::ZERO
        } else {
            cursor.sub(Fx::from_int(coupler_gap)).max(Fx::ZERO)
        }
    }

    /// Pre-validate whether a car of width `lanes_w` can legally couple onto `train_id`
    /// without violating `max_cars_per_train`, track width, or contiguous lane reservations.
    pub fn can_couple_car(&self, train_id: u16, lanes_w: u8) -> bool {
        let Some(Some(t)) = self.trains.get(usize::from(train_id)) else {
            return false;
        };
        if t.cars.len() >= usize::from(self.tuning.max_cars_per_train)
            || matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
        {
            return false;
        }
        let Some(Some(edge)) = self.edges.get(usize::from(t.edge)) else {
            return false;
        };
        let new_lanes = t.lanes.max(lanes_w);
        if lanes_w == 0 || new_lanes > edge.lanes {
            return false;
        }
        if new_lanes > t.lanes {
            let fits_in_place = usize::from(t.lane_offset) + usize::from(new_lanes)
                <= usize::from(edge.lanes)
                && (usize::from(t.lane_offset)
                    ..usize::from(t.lane_offset) + usize::from(new_lanes))
                    .all(|l| {
                        edge.lane_reservations[l].is_none()
                            || edge.lane_reservations[l] == Some(train_id)
                    });
            if !fits_in_place && edge.first_free_lane_offset(train_id, new_lanes).is_none() {
                return false;
            }
            // Also verify every trailing edge in `t.trail` fits `new_lanes` (`P2-1`).
            for &(pe, _, poff) in &t.trail {
                let Some(Some(pe_edge)) = self.edges.get(usize::from(pe)) else {
                    return false;
                };
                if new_lanes > pe_edge.lanes {
                    return false;
                }
                let clamped = poff.min(pe_edge.lanes - new_lanes);
                if !pe_edge.lanes_free_for(train_id, clamped, new_lanes)
                    && pe_edge.first_free_lane_offset(train_id, new_lanes).is_none()
                {
                    return false;
                }
            }
            true
        } else {
            true
        }
    }

    /// Couple an additional rolling-stock car onto an existing train `train_id`.
    /// `TunnelBorer` cars couple at the nose (`index 0`, `P0-09`) so the boring
    /// cutterhead always sits directly against the rock face!
    pub fn couple_car_to_train(
        &mut self,
        train_id: u16,
        car: TrainCar,
    ) -> Result<(), &'static str> {
        if !self.can_couple_car(train_id, car.lanes_w) {
            return Err("car cannot couple onto train on current track lanes");
        }
        let gap = self.tuning.coupler_gap_cells;
        let (edge_id, old_lanes, new_lanes, old_off, trail_snapshot) = {
            let t = self.trains[usize::from(train_id)].as_ref().unwrap();
            (
                t.edge,
                t.lanes,
                t.lanes.max(car.lanes_w),
                t.lane_offset,
                t.trail.clone(),
            )
        };
        let mut new_off = old_off;
        let mut new_trail_offs: Vec<(u16, u8)> = Vec::new();
        if new_lanes > old_lanes {
            let Some(Some(edge)) = self.edges.get(usize::from(edge_id)) else {
                return Err("edge missing");
            };
            let in_place = usize::from(old_off) + usize::from(new_lanes) <= usize::from(edge.lanes)
                && (usize::from(old_off)..usize::from(old_off) + usize::from(new_lanes)).all(|l| {
                    edge.lane_reservations[l].is_none()
                        || edge.lane_reservations[l] == Some(train_id)
                });
            new_off = if in_place {
                old_off
            } else {
                edge.first_free_lane_offset(train_id, new_lanes)
                    .ok_or("no free lanes for wider car")?
            };
            // Pre-compute updated `poff` for every `t.trail` edge atomically (`P2-1`).
            for &(pe, _, poff) in &trail_snapshot {
                let Some(Some(pe_edge)) = self.edges.get(usize::from(pe)) else {
                    return Err("trailing edge missing");
                };
                if new_lanes > pe_edge.lanes {
                    return Err("car wider than trailing edge");
                }
                let clamped = poff.min(pe_edge.lanes - new_lanes);
                let chosen = if pe_edge.lanes_free_for(train_id, clamped, new_lanes) {
                    clamped
                } else {
                    pe_edge
                        .first_free_lane_offset(train_id, new_lanes)
                        .ok_or("no free lanes on trailing edge")?
                };
                new_trail_offs.push((pe, chosen));
            }
            if let Some(Some(edge)) = self.edges.get_mut(usize::from(edge_id)) {
                edge.release_train(train_id);
                edge.reserve_lanes_per_lane(train_id, new_off, new_lanes);
            }
            for &(pe, npoff) in &new_trail_offs {
                if let Some(Some(pe_edge)) = self.edges.get_mut(usize::from(pe)) {
                    pe_edge.release_train(train_id);
                    pe_edge.reserve_lanes_per_lane(train_id, npoff, new_lanes);
                }
            }
        }
        let t_mut = self.trains[usize::from(train_id)].as_mut().unwrap();
        t_mut.lanes = new_lanes;
        t_mut.lane_offset = new_off;
        for (idx, &(_, npoff)) in new_trail_offs.iter().enumerate() {
            if let Some(entry) = t_mut.trail.get_mut(idx) {
                entry.2 = npoff;
            }
        }
        if car.role == CarRole::TunnelBorer
            && t_mut
                .cars
                .first()
                .is_none_or(|c| c.role != CarRole::TunnelBorer)
        {
            t_mut.cars.insert(0, car);
        } else {
            t_mut.cars.push(car);
        }
        Self::recompute_car_offsets(&mut t_mut.cars, gap);
        self.rebuild_train_unit_maps();
        Ok(())
    }

    /// Couple two stopped friendly consists (`lead_id` + `rear_id`) into one
    /// combined consist (`P0-10`). `rear_id`'s cars append onto `lead_id` (with
    /// `TunnelBorer` kept at nose if `lead_id` had none), and `rear_id` is freed.
    pub fn couple_trains(&mut self, lead_id: u16, rear_id: u16) -> Result<(), &'static str> {
        if lead_id == rear_id {
            return Err("cannot couple train to itself");
        }
        let (
            lead_edge,
            lead_s,
            lead_dir,
            lead_lanes,
            lead_off,
            lead_allied,
            lead_cars,
            lead_clen,
            lead_trail_edges,
        ) = {
            let lead = self
                .trains
                .get(usize::from(lead_id))
                .and_then(|t| t.as_ref())
                .ok_or("lead train missing")?;
            if matches!(lead.state, TrainState::Derailing | TrainState::DerailSettled)
                || lead.vel.abs() > Fx::from_int(5)
            {
                return Err("lead train must be stopped");
            }
            let clen = lead
                .cars
                .last()
                .map_or(Fx::ZERO, |c| c.offset_s.add(Fx::from_int(c.length_cells / 2)));
            let trail_edges: Vec<(u16, u8)> =
                lead.trail.iter().map(|&(pe, _, po)| (pe, po)).collect();
            (
                lead.edge,
                lead.s,
                lead.dir,
                lead.lanes,
                lead.lane_offset,
                lead.allied,
                lead.cars.len(),
                clen,
                trail_edges,
            )
        };
        let (rear_edge, rear_s, rear_lanes, rear_allied, rear_cars) = {
            let rear = self
                .trains
                .get(usize::from(rear_id))
                .and_then(|t| t.as_ref())
                .ok_or("rear train missing")?;
            if matches!(rear.state, TrainState::Derailing | TrainState::DerailSettled)
                || rear.vel.abs() > Fx::from_int(5)
            {
                return Err("rear train must be stopped");
            }
            (rear.edge, rear.s, rear.lanes, rear.allied, rear.cars.len())
        };
        if lead_allied != rear_allied {
            return Err("cannot couple hostile trains");
        }
        if lead_cars + rear_cars > usize::from(self.tuning.max_cars_per_train) {
            return Err("combined consist exceeds max cars");
        }
        let edge_lanes = self
            .edges
            .get(usize::from(lead_edge))
            .and_then(|e| e.as_ref())
            .map_or(0, |e| e.lanes);
        let new_lanes = lead_lanes.max(rear_lanes);
        if new_lanes > edge_lanes {
            return Err("combined consist wider than track");
        }
        let mut new_trail_offs: Vec<(u16, u8)> = Vec::new();
        if new_lanes > lead_lanes {
            for &(pe, poff) in &lead_trail_edges {
                let Some(Some(pe_edge)) = self.edges.get(usize::from(pe)) else {
                    return Err("combined consist trailing track missing");
                };
                if new_lanes > pe_edge.lanes {
                    return Err("combined consist wider than trailing track");
                }
                let clamped = poff.min(pe_edge.lanes - new_lanes);
                let fits_clamped = (usize::from(clamped)
                    ..usize::from(clamped) + usize::from(new_lanes))
                    .all(|l| {
                        pe_edge.lane_reservations[l]
                            .is_none_or(|id| id == lead_id || id == rear_id)
                    });
                let chosen = if fits_clamped {
                    clamped
                } else if let Some(alt) =
                    pe_edge.first_free_lane_offset_ignoring(lead_id, rear_id, new_lanes)
                {
                    alt
                } else {
                    return Err("no free lanes on trailing track for coupled consist");
                };
                new_trail_offs.push((pe, chosen));
            }
        }
        // Check physical proximity (either on the same edge within tail+160 cells, or world distance <= 200 cells).
        let close = if lead_edge == rear_edge {
            let tail_s = if lead_dir >= 0 {
                lead_s.sub(lead_clen)
            } else {
                lead_s.add(lead_clen)
            };
            rear_s.sub(tail_s).abs() <= Fx::from_int(180)
                || rear_s.sub(lead_s).abs() <= Fx::from_int(180)
        } else if let (Some(lp), Some(rp)) = (
            self.sample_edge_center(lead_edge, lead_s),
            self.sample_edge_center(rear_edge, rear_s),
        ) {
            let dx = i64::from(lp.pos[0].to_int_trunc() - rp.pos[0].to_int_trunc());
            let dz = i64::from(lp.pos[2].to_int_trunc() - rp.pos[2].to_int_trunc());
            dx * dx + dz * dz <= 220 * 220
        } else {
            false
        };
        if !close {
            return Err("trains too far apart to couple");
        }
        // Validate new lane placement ATOMICALLY BEFORE mutating any reservation (`P0-2`)!
        let mut new_off = lead_off;
        if new_lanes > lead_lanes {
            let Some(Some(edge)) = self.edges.get(usize::from(lead_edge)) else {
                return Err("lead edge missing");
            };
            let in_place = usize::from(lead_off) + usize::from(new_lanes)
                <= usize::from(edge.lanes)
                && (usize::from(lead_off)..usize::from(lead_off) + usize::from(new_lanes))
                    .all(|l| {
                        edge.lane_reservations[l]
                            .is_none_or(|id| id == lead_id || id == rear_id)
                    });
            new_off = if in_place {
                lead_off
            } else if let Some(alt) =
                edge.first_free_lane_offset_ignoring(lead_id, rear_id, new_lanes)
            {
                alt
            } else {
                return Err("no free lanes for coupled consist");
            };
        }
        // All preconditions satisfied — commit atomically and release EVERY rear edge including `trail`!
        let rear_taken = self.trains[usize::from(rear_id)].take().unwrap();
        if let Some(Some(edge)) = self.edges.get_mut(usize::from(rear_edge)) {
            edge.release_train(rear_id);
        }
        if let Some(Some(edge)) = self.edges.get_mut(usize::from(lead_edge)) {
            edge.release_train(rear_id);
        }
        for &(pe, _, _) in &rear_taken.trail {
            if let Some(Some(edge)) = self.edges.get_mut(usize::from(pe)) {
                edge.release_train(rear_id);
            }
        }
        if new_lanes > lead_lanes {
            if let Some(Some(edge)) = self.edges.get_mut(usize::from(lead_edge)) {
                edge.release_train(lead_id);
                edge.reserve_lanes_per_lane(lead_id, new_off, new_lanes);
            }
            for &(pe, npoff) in &new_trail_offs {
                if let Some(Some(pe_edge)) = self.edges.get_mut(usize::from(pe)) {
                    pe_edge.release_train(lead_id);
                    pe_edge.reserve_lanes_per_lane(lead_id, npoff, new_lanes);
                }
            }
        }
        let gap = self.tuning.coupler_gap_cells;
        if let Some(Some(lead)) = self.trains.get_mut(usize::from(lead_id)) {
            lead.lanes = new_lanes;
            lead.lane_offset = new_off;
            for (idx, &(_, npoff)) in new_trail_offs.iter().enumerate() {
                if let Some(entry) = lead.trail.get_mut(idx) {
                    entry.2 = npoff;
                }
            }
            for car in rear_taken.cars {
                if car.role == CarRole::TunnelBorer
                    && lead
                        .cars
                        .first()
                        .is_none_or(|c| c.role != CarRole::TunnelBorer)
                {
                    lead.cars.insert(0, car);
                } else {
                    lead.cars.push(car);
                }
            }
            Self::recompute_car_offsets(&mut lead.cars, gap);
        }
        self.rebuild_train_unit_maps();
        Ok(())
    }

    /// Split the last car off a stopped, non-derailed consist (`cars.len() >= 2`) into
    /// its own independent consist parked behind the lead train (`P0-10`, `P0-2`).
    /// Works on BOTH multi-lane mainlines AND 1-lane / full-width tracks (longitudinal
    /// behind-lead uncoupling on the same lane) and is 100% atomic — zero mutation on Err!
    pub fn uncouple_tail(&mut self, train_id: u16) -> Result<u16, &'static str> {
        let (
            allied,
            tail_edge,
            tail_s,
            tail_dir,
            tail_lanes,
            tail_off,
            tail_car_len,
            lead_new_lanes,
            new_tid,
        ) = {
            let t = self
                .trains
                .get(usize::from(train_id))
                .and_then(|o| o.as_ref())
                .ok_or("unknown train")?;
            if t.cars.len() < 2 {
                return Err("need at least 2 cars to uncouple");
            }
            if matches!(t.state, TrainState::Derailing | TrainState::DerailSettled) {
                return Err("cannot uncouple derailed train");
            }
            if t.vel != Fx::ZERO {
                return Err("train must stop before uncoupling");
            }
            let new_tid = if let Some(slot) = self.trains.iter().position(Option::is_none) {
                slot as u16
            } else if self.trains.len() < self.tuning.max_trains {
                self.trains.len() as u16
            } else {
                return Err("train capacity reached");
            };
            let last_car = t.cars.last().unwrap();
            let tail_lanes = last_car.lanes_w.max(1);
            let lead_new_lanes = t.cars[..t.cars.len() - 1]
                .iter()
                .map(|c| c.lanes_w.max(1))
                .max()
                .unwrap_or(1);
            // Sample the tail car's actual track position & lane offset so uncoupling across
            // switches stays physically exact with ZERO sideways teleport (`P1-1`, `P2-2`)!
            let (_, te, ts, toff, td) = self
                .sample_car_point(t, last_car.offset_s)
                .ok_or("cannot locate tail car on track")?;
            let edge = self
                .edges
                .get(usize::from(te))
                .and_then(|e| e.as_ref())
                .ok_or("tail edge missing")?;
            if tail_lanes > edge.lanes {
                return Err("tail car wider than edge");
            }
            // Always detach longitudinally centered inside the car's current lateral footprint
            // (`toff + (t.lanes - tail_lanes) / 2`) so detaching a 1-lane car from a 3-lane
            // consist keeps exact world alignment with ZERO sideways jump (`P1-1`, `P2-2`).
            let center_shift = t.lanes.saturating_sub(tail_lanes) / 2;
            let tail_off = toff
                .saturating_add(center_shift)
                .min(edge.lanes - tail_lanes);
            let half = Fx::from_int(last_car.length_cells / 2);
            let nose_s = if td >= 0 {
                ts.add(half).min(edge.total_len)
            } else {
                ts.sub(half).max(Fx::ZERO)
            };
            (
                t.allied,
                te,
                nose_s,
                td,
                tail_lanes,
                tail_off,
                last_car.length_cells,
                lead_new_lanes,
                new_tid,
            )
        };

        // All preconditions verified — commit atomically (cannot fail past this point!).
        let gap = self.tuning.coupler_gap_cells;
        let detached_car = {
            let lead = self.trains[usize::from(train_id)].as_mut().unwrap();
            let mut c = lead.cars.pop().unwrap();
            c.offset_s = Fx::from_int(tail_car_len / 2);
            Self::recompute_car_offsets(&mut lead.cars, gap);
            let old_lanes = lead.lanes;
            let lead_edge = lead.edge;
            let lead_off = lead.lane_offset;
            lead.lanes = lead_new_lanes;
            if lead_new_lanes < old_lanes {
                let lead_shift = old_lanes.saturating_sub(lead_new_lanes) / 2;
                if let Some(Some(edge)) = self.edges.get_mut(usize::from(lead_edge)) {
                    let new_lead_off = lead_off
                        .saturating_add(lead_shift)
                        .min(edge.lanes.saturating_sub(lead_new_lanes));
                    lead.lane_offset = new_lead_off;
                    edge.release_train(train_id);
                    edge.reserve_lanes_per_lane(train_id, new_lead_off, lead_new_lanes);
                }
                // Keep `lead.trail` lane offsets centered & clamped in parity with `lead.lane_offset` (`P2-1`).
                for entry in &mut lead.trail {
                    if let Some(Some(pe_edge)) = self.edges.get_mut(usize::from(entry.0)) {
                        let new_poff = entry
                            .2
                            .saturating_add(lead_shift)
                            .min(pe_edge.lanes.saturating_sub(lead_new_lanes));
                        entry.2 = new_poff;
                        pe_edge.release_train(train_id);
                        pe_edge.reserve_lanes_per_lane(train_id, new_poff, lead_new_lanes);
                    }
                }
            }
            c
        };
        if let Some(Some(edge)) = self.edges.get_mut(usize::from(tail_edge)) {
            edge.reserve_lanes_per_lane(new_tid, tail_off, tail_lanes);
        }
        let consist = Train {
            id: new_tid,
            allied,
            lanes: tail_lanes,
            lane_offset: tail_off,
            edge: tail_edge,
            s: tail_s,
            dir: tail_dir,
            vel: Fx::ZERO,
            target_vel: Fx::ZERO,
            state: TrainState::Idle,
            cars: vec![detached_car],
            route: Vec::new(),
            route_cursor: 0,
            schedule: Vec::new(),
            stop_cursor: 0,
            dwell_ticks: 0,
            brace_ticks: 0,
            total_mass_tons: 80,
            trail: Vec::new(),
        };
        if usize::from(new_tid) == self.trains.len() {
            self.trains.push(Some(consist));
        } else {
            self.trains[usize::from(new_tid)] = Some(consist);
        }
        self.rebuild_train_unit_maps();
        Ok(new_tid)
    }

    /// Physically reverse a consist in place so every car and mounted building
    /// remains at its exact world position and orientation (`P1-02`, `P2-4`).
    /// Rejects mid-junction reversal while trailing cars still overhang onto `trail`.
    pub fn reverse_consist_in_place(&mut self, train_id: u16) -> bool {
        let Some(Some(t)) = self.trains.get(usize::from(train_id)) else {
            return false;
        };
        let se_len = self
            .edges
            .get(usize::from(t.edge))
            .and_then(|e| e.as_ref())
            .map_or(Fx::ZERO, |e| e.total_len);
        let consist_len = t
            .cars
            .last()
            .map_or(Fx::ZERO, |c| c.offset_s.add(Fx::from_int(c.length_cells / 2)));
        let straddling = !t.trail.is_empty()
            && ((t.dir >= 0 && t.s < consist_len)
                || (t.dir < 0 && t.s.add(consist_len) > se_len));
        if straddling {
            return false;
        }
        let tail_s = if t.dir >= 0 {
            t.s.sub(consist_len).clamp(Fx::ZERO, se_len)
        } else {
            t.s.add(consist_len).clamp(Fx::ZERO, se_len)
        };
        let gap = self.tuning.coupler_gap_cells;
        if let Some(Some(t_mut)) = self.trains.get_mut(usize::from(train_id)) {
            t_mut.cars.reverse();
            // Mirror mounted local XZ offsets and add 180 deg to yaw_offset so each
            // mounted building keeps its exact physical world position and heading (`P2-4`).
            for car in &mut t_mut.cars {
                for m in &mut car.mounted {
                    m.local_offset[0] = m.local_offset[0].neg();
                    m.local_offset[2] = m.local_offset[2].neg();
                    m.yaw_offset = angle::norm(m.yaw_offset.wrapping_add(angle::HALF));
                }
            }
            Self::recompute_car_offsets(&mut t_mut.cars, gap);
            t_mut.s = tail_s;
            t_mut.dir = -t_mut.dir;
            t_mut.vel = Fx::ZERO;
            t_mut.trail.clear();
            self.rebuild_train_unit_maps();
            return true;
        }
        false
    }

    /// Assign an edge-to-edge route destination for `train_id`.
    /// Handles same-edge and cross-edge reversals physically by flipping lead/tail
    /// order in place via `reverse_consist_in_place`.
    pub fn dispatch_train(&mut self, train_id: u16, target_edge: u16, target_s: Fx) -> bool {
        let Some(Some(t)) = self.trains.get(usize::from(train_id)) else {
            return false;
        };
        if matches!(t.state, TrainState::Derailing | TrainState::DerailSettled) {
            return false;
        }
        let (se, cur_s, sdir, lanes, allied) = (t.edge, t.s, t.dir, t.lanes, t.allied);
        let target_len = match self.edges.get(usize::from(target_edge)).and_then(|e| e.as_ref()) {
            Some(e) => e.total_len,
            None => return false,
        };
        let clamped_target_s = target_s.clamp(Fx::ZERO, target_len);

        let route = if target_edge == se {
            let want_dir = if clamped_target_s >= cur_s { 1i8 } else { -1i8 };
            self.plan_route(train_id, se, want_dir, target_edge, lanes, allied)
        } else {
            self.plan_route(train_id, se, sdir, target_edge, lanes, allied)
                .or_else(|| self.plan_route(train_id, se, -sdir, target_edge, lanes, allied))
        };
        let Some(route) = route else {
            return false;
        };
        let speed_cap = Fx::from_int(self.tuning.speed_cap(lanes));
        let reversing = route[0].dir != sdir;
        if reversing && !self.reverse_consist_in_place(train_id) {
            return false;
        }

        // Align ONLY unlocked switches along the planned route so visual lamps match the route
        // without throwing a switch underneath another occupying consist.
        let mut align_switches: Vec<(u16, u16)> = Vec::new();
        for pair in route.windows(2) {
            let (e0, e1) = (pair[0].edge, pair[1].edge);
            if let (Some(Some(ea)), Some(Some(eb))) = (
                self.edges.get(usize::from(e0)),
                self.edges.get(usize::from(e1)),
            ) {
                let shared = if ea.a == eb.a || ea.a == eb.b {
                    Some(ea.a)
                } else if ea.b == eb.a || ea.b == eb.b {
                    Some(ea.b)
                } else {
                    None
                };
                if let Some(nid) = shared {
                    if !self.is_junction_occupied(nid) {
                        align_switches.push((nid, e1));
                    }
                }
            }
        }
        for (nid, e1) in align_switches {
            if let Some(Some(node)) = self.nodes.get_mut(usize::from(nid)) {
                if let Some(pos) = node.edges.iter().position(|&eid| eid == e1) {
                    node.switch_target = pos.min(255) as u8;
                }
            }
        }

        if let Some(Some(t_mut)) = self.trains.get_mut(usize::from(train_id)) {
            t_mut.dir = route[0].dir;
            t_mut.route = route;
            t_mut.route_cursor = 0;
            t_mut.schedule = vec![TrainStop {
                edge: target_edge,
                s: clamped_target_s,
                wait_mode: WaitMode::HoldPosition,
                wait_ticks: 0,
            }];
            t_mut.stop_cursor = 0;
            t_mut.target_vel = speed_cap;
            t_mut.state = TrainState::Moving;
            return true;
        }
        false
    }

    /// Append a cyclic shuttle stop to `train_id`'s schedule (`P1-15`, `Shift+RMB`).
    /// If the train currently has no active schedule or is `Idle` on a single `HoldPosition`,
    /// converts it into a live multi-stop shuttle loop cleanly!
    pub fn append_stop(
        &mut self,
        train_id: u16,
        target_edge: u16,
        target_s: Fx,
        wait_mode: WaitMode,
    ) -> bool {
        let Some(Some(t)) = self.trains.get(usize::from(train_id)) else {
            return false;
        };
        if matches!(t.state, TrainState::Derailing | TrainState::DerailSettled)
            || t.schedule.len() >= 16
        {
            return false;
        }
        let target_len = match self.edges.get(usize::from(target_edge)).and_then(|e| e.as_ref()) {
            Some(e) if e.allied == t.allied && e.lanes >= t.lanes => e.total_len,
            _ => return false,
        };
        let clamped_s = target_s.clamp(Fx::ZERO, target_len);
        let needs_initial_dispatch = t.schedule.is_empty();
        if needs_initial_dispatch {
            let cur_edge = t.edge;
            let cur_s = t.s;
            if !self.dispatch_train(train_id, target_edge, clamped_s) {
                return false;
            }
            if let Some(Some(t_mut)) = self.trains.get_mut(usize::from(train_id)) {
                if let Some(first) = t_mut.schedule.first_mut() {
                    first.wait_mode = wait_mode;
                    first.wait_ticks = 40;
                }
                // Record origin as the return leg so even 1 Shift+RMB from a station forms a shuttle!
                if cur_edge != target_edge || cur_s.sub(clamped_s).abs() > Fx::from_int(32) {
                    t_mut.schedule.push(TrainStop {
                        edge: cur_edge,
                        s: cur_s,
                        wait_mode: WaitMode::FixedTicks,
                        wait_ticks: 40,
                    });
                }
            }
            return true;
        }
        if let Some(Some(t_mut)) = self.trains.get_mut(usize::from(train_id)) {
            // Convert any earlier `HoldPosition` stops into timed dwells so the shuttle cycles.
            for st in &mut t_mut.schedule {
                if st.wait_mode == WaitMode::HoldPosition {
                    st.wait_mode = WaitMode::FixedTicks;
                    st.wait_ticks = 40;
                }
            }
            t_mut.schedule.push(TrainStop {
                edge: target_edge,
                s: clamped_s,
                wait_mode,
                wait_ticks: 40,
            });
            return true;
        }
        false
    }

    /// Register a `RailLoader` portal on the nearest track edge.
    /// Uses `MatterKind::Hauler` so raw-ore `MaterialMix` transfers seamlessly from
    /// `Crawler` tanks through `RailLoader` into `RailWagon`s and back to base refining (`P1-14`).
    pub fn register_loader(
        &mut self,
        unit_id: usize,
        pos: [i32; 3],
        allied: bool,
        mode: LoaderMode,
        ledger: &mut Ledger,
    ) -> Option<(u16, Fx)> {
        let (edge, s) = self.nearest_track_point(pos, Some(allied), self.tuning.loader_reach_cells)?;
        if let Some(existing) = self.loaders.iter_mut().find(|l| l.unit_id == unit_id) {
            existing.edge = edge;
            existing.s = s;
            existing.allied = allied;
            existing.mode = mode;
            return Some((edge, s));
        }
        let buffer = ledger.create(MatterKind::Hauler, 0, self.tuning.loader_buffer_iu);
        self.loaders.push(RailLoaderState {
            unit_id,
            edge,
            s,
            allied,
            mode,
            buffer,
        });
        Some((edge, s))
    }

    /// Register a `RailDepot` assembly hall on the nearest compatible track edge.
    /// Clamps `lanes` to the track edge's actual lane width (`1..=edge.lanes`).
    pub fn register_depot(
        &mut self,
        unit_id: usize,
        pos: [i32; 3],
        lanes: u8,
        allied: bool,
    ) -> Option<(u16, Fx)> {
        let (edge, s) = self.nearest_track_point(pos, Some(allied), self.tuning.loader_reach_cells)?;
        let edge_lanes = self
            .edges
            .get(usize::from(edge))
            .and_then(|e| e.as_ref())
            .map_or(1, |e| e.lanes);
        let clamped_lanes = lanes.clamp(1, edge_lanes);
        if let Some(existing) = self.depots.iter_mut().find(|d| d.unit_id == unit_id) {
            existing.edge = edge;
            existing.s = s;
            existing.lanes = clamped_lanes;
            existing.allied = allied;
            return Some((edge, s));
        }
        self.depots.push(RailDepotState {
            unit_id,
            edge,
            s,
            lanes: clamped_lanes,
            allied,
            queue: Vec::new(),
        });
        Some((edge, s))
    }

    /// Nearest `(edge_id, s)` on the rail graph within `max_dist` world cells.
    pub fn nearest_track_point(
        &self,
        pos: [i32; 3],
        allied_filter: Option<bool>,
        max_dist: i32,
    ) -> Option<(u16, Fx)> {
        let max_d2 = i64::from(max_dist) * i64::from(max_dist);
        let mut best: Option<(i64, u16, Fx)> = None;
        for (eid, edge_opt) in self.edges.iter().enumerate() {
            let Some(edge) = edge_opt else { continue };
            if allied_filter.is_some_and(|a| edge.allied != a) {
                continue;
            }
            let Some(lut) = self.chord_luts.get(&(eid as u16)) else {
                continue;
            };
            for (idx, cs) in lut.iter().enumerate() {
                let dx = i64::from(cs.pos[0].to_int_trunc() - pos[0]);
                let dz = i64::from(cs.pos[2].to_int_trunc() - pos[2]);
                let d2 = dx * dx + dz * dz;
                if d2 <= max_d2 && best.is_none_or(|(bd, _, _)| d2 < bd) {
                    let s = Fx::from_int((idx as i32).saturating_mul(CHORD_STEP_CELLS))
                        .min(edge.total_len);
                    best = Some((d2, eid as u16, s));
                }
            }
        }
        best.map(|(_, eid, s)| (eid, s))
    }

    /// Step block/per-lane reservations and `LevelCrossing` gates (Phase 4b).
    pub fn step_signals(&mut self) {
        // Release all dynamic reservations first, then re-acquire deterministically
        // in ascending train ID order so every train holds its occupied edge +
        // stopping lookahead edge cleanly without deadlock leaks.
        for edge_opt in &mut self.edges {
            if let Some(edge) = edge_opt {
                edge.lane_reservations = [None; MAX_RAIL_LANES as usize];
            }
        }
        // Pass 1: reserve every train's currently occupied edge(s) and trim cleared trail edges
        // so stopped trains never permanently lock an edge behind their tail!
        for tid in 0..self.trains.len() {
            let (train_edge, train_s, train_dir, train_lanes, train_off, consist_len) = {
                let Some(Some(t)) = self.trains.get(tid) else {
                    continue;
                };
                if matches!(t.state, TrainState::Derailing | TrainState::DerailSettled) {
                    continue;
                }
                let clen = t
                    .cars
                    .last()
                    .map_or(Fx::ZERO, |c| c.offset_s.add(Fx::from_int(c.length_cells / 2)));
                (t.edge, t.s, t.dir, t.lanes, t.lane_offset, clen)
            };
            let train_id = tid as u16;
            let cur_len = self
                .edges
                .get(usize::from(train_edge))
                .and_then(|e| e.as_ref())
                .map_or(Fx::ZERO, |e| e.total_len);
            if let Some(Some(edge)) = self.edges.get_mut(usize::from(train_edge)) {
                edge.reserve_lanes_per_lane(train_id, train_off, train_lanes);
            }
            // Compute how much consist still overhangs behind the entry of `train_edge`.
            let covered_on_cur = if train_dir >= 0 {
                train_s
            } else {
                cur_len.sub(train_s)
            };
            let mut rem_overhang = consist_len.sub(covered_on_cur);
            // Keep `trail` history for an extra 64 cells past `consist_len` so the rear bogie's
            // smooth lateral lane-offset blend finishes without a sudden sideways snap (`P1-2`),
            // while releasing block-signal reservations immediately once `rem_overhang <= 0`!
            let mut rem_blend = consist_len.add(Fx::from_int(64)).sub(covered_on_cur);
            if rem_blend <= Fx::ZERO {
                if let Some(Some(t_mut)) = self.trains.get_mut(tid) {
                    t_mut.trail.clear();
                }
            } else {
                let trail_copy = self.trains[tid]
                    .as_ref()
                    .map_or_else(Vec::new, |t| t.trail.clone());
                let mut keep_from = trail_copy.len();
                for (rev_idx, &(pe, _, poff)) in trail_copy.iter().enumerate().rev() {
                    if rem_blend <= Fx::ZERO {
                        break;
                    }
                    keep_from = rev_idx;
                    if let Some(Some(edge)) = self.edges.get_mut(usize::from(pe)) {
                        if rem_overhang > Fx::ZERO {
                            edge.reserve_lanes_per_lane(train_id, poff, train_lanes);
                            rem_overhang = rem_overhang.sub(edge.total_len);
                        }
                        rem_blend = rem_blend.sub(edge.total_len);
                    }
                }
                if keep_from > 0 {
                    if let Some(Some(t_mut)) = self.trains.get_mut(tid) {
                        t_mut.trail.drain(0..keep_from);
                    }
                }
            }
        }
        // Pass 2: same-edge longitudinal separation (for longitudinally uncoupled consists on
        // 1-lane / full-width tracks, `P0-2`) + next-edge signal lookahead.
        for tid in 0..self.trains.len() {
            let Some(Some(t)) = self.trains.get(tid) else {
                continue;
            };
            if !matches!(
                t.state,
                TrainState::Moving | TrainState::WaitingSignal | TrainState::Boring
            ) {
                continue;
            }
            let train_id = tid as u16;
            let train_lanes = t.lanes;
            let train_off = t.lane_offset;
            let train_allied = t.allied;
            let cur_edge_id = t.edge;
            let cur_dir = t.dir;
            let cur_s = t.s;
            let was_boring = t.state == TrainState::Boring;
            let has_borer = t.cars.iter().any(|c| c.role == CarRole::TunnelBorer);
            let resume_boring =
                was_boring || (t.schedule.is_empty() && t.target_vel == Fx::ZERO && has_borer);

            // Longitudinal same-edge safety block: hold in `WaitingSignal` if another live consist
            // on overlapping lanes sits directly ahead on the same edge within braking margin.
            let mut blocked_same_edge = false;
            let my_l0 = usize::from(train_off);
            let my_l1 = my_l0 + usize::from(train_lanes);
            for (oid, o_opt) in self.trains.iter().enumerate() {
                if oid == tid {
                    continue;
                }
                let Some(o) = o_opt else { continue };
                if o.edge != cur_edge_id
                    || matches!(o.state, TrainState::Derailing | TrainState::DerailSettled)
                {
                    continue;
                }
                let ol0 = usize::from(o.lane_offset);
                let ol1 = ol0 + usize::from(o.lanes);
                if !(my_l0 < ol1 && ol0 < my_l1) {
                    continue;
                }
                let o_len = o
                    .cars
                    .last()
                    .map_or(Fx::ZERO, |c| c.offset_s.add(Fx::from_int(c.length_cells / 2)));
                let (o_min, o_max) = if o.dir >= 0 {
                    (o.s.sub(o_len), o.s)
                } else {
                    (o.s, o.s.add(o_len))
                };
                let gap = if cur_dir >= 0 {
                    o_min.sub(cur_s)
                } else {
                    cur_s.sub(o_max)
                };
                if gap >= Fx::from_int(-16) && gap < Fx::from_int(80) {
                    blocked_same_edge = true;
                    break;
                }
            }
            if blocked_same_edge {
                if let Some(Some(t_mut)) = self.trains.get_mut(tid) {
                    if matches!(t_mut.state, TrainState::Moving | TrainState::Boring) {
                        t_mut.state = TrainState::WaitingSignal;
                    }
                }
                continue;
            }
            let (cur_edge_len, exit_node) = match self
                .edges
                .get(usize::from(cur_edge_id))
                .and_then(|e| e.as_ref())
            {
                Some(e) => (e.total_len, if cur_dir >= 0 { e.b } else { e.a }),
                None => continue,
            };
            let dist_to_exit = if cur_dir >= 0 {
                cur_edge_len.sub(cur_s)
            } else {
                cur_s
            };
            let lookahead = Fx::from_int(260);
            if dist_to_exit > lookahead {
                if let Some(Some(t_mut)) = self.trains.get_mut(tid) {
                    if t_mut.state == TrainState::WaitingSignal {
                        t_mut.state = if resume_boring {
                            TrainState::Boring
                        } else {
                            TrainState::Moving
                        };
                    }
                }
                continue;
            }
            let next_info: Option<(u16, u8, bool)> =
                if let Some(ns) = t.route.get(t.route_cursor + 1).copied() {
                    Some((ns.edge, ns.lane_offset, true))
                } else if t.route.is_empty() {
                    // Fallback to active outgoing branch at `exit_node` (`P1-07`, `P0-2`) matching
                    // `step_trains` so switch-driven trains waiting at a red signal recover once clear.
                    self.nodes
                        .get(usize::from(exit_node))
                        .and_then(|n| n.as_ref())
                        .and_then(|node| {
                            if node.edges.len() < 2 {
                                return None;
                            }
                            let idx = usize::from(node.switch_target) % node.edges.len();
                            let mut cand = node.edges[idx];
                            if cand == cur_edge_id {
                                cand = *node.edges.iter().find(|&&eid| {
                                    eid != cur_edge_id
                                        && self
                                            .edges
                                            .get(usize::from(eid))
                                            .and_then(|e| e.as_ref())
                                            .is_some_and(|e| {
                                                e.allied == train_allied && e.lanes >= train_lanes
                                            })
                                })?;
                            }
                            let ne = self.edges.get(usize::from(cand))?.as_ref()?;
                            if ne.allied == train_allied && ne.lanes >= train_lanes {
                                Some((cand, t.lane_offset.min(ne.lanes - train_lanes), false))
                            } else {
                                None
                            }
                        })
                } else {
                    None
                };
            if let Some((next_eid, want_off, from_route)) = next_info {
                let passable = self.edge_passable(next_eid);
                let mut reserved = false;
                if passable {
                    if let Some(Some(next_edge)) = self.edges.get_mut(usize::from(next_eid)) {
                        if next_edge.reserve_lanes(train_id, want_off, train_lanes) {
                            reserved = true;
                        } else if let Some(alt_off) =
                            next_edge.first_free_lane_offset(train_id, train_lanes)
                        {
                            reserved = next_edge.reserve_lanes(train_id, alt_off, train_lanes);
                            if reserved && from_route {
                                if let Some(Some(t_mut)) = self.trains.get_mut(tid) {
                                    if let Some(step) = t_mut.route.get_mut(t_mut.route_cursor + 1)
                                    {
                                        step.lane_offset = alt_off;
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(Some(t_mut)) = self.trains.get_mut(tid) {
                    if !reserved {
                        t_mut.state = TrainState::WaitingSignal;
                    } else if t_mut.state == TrainState::WaitingSignal {
                        t_mut.state = if resume_boring {
                            TrainState::Boring
                        } else {
                            TrainState::Moving
                        };
                    }
                }
            } else if let Some(Some(t_mut)) = self.trains.get_mut(tid) {
                // Final edge / dead-end spur with same-edge block cleared: release `WaitingSignal`
                // so a longitudinally uncoupled consist or borer never deadlocks forever (`P0-2`)!
                if t_mut.state == TrainState::WaitingSignal {
                    t_mut.state = if resume_boring {
                        TrainState::Boring
                    } else {
                        TrainState::Moving
                    };
                }
            }
        }

        // Update level crossings checking the full consist span (`t.edge` + `t.trail`)
        // and suppressing anti-starvation yield whenever any car physically occupies
        // the crossing envelope (`P1-10`).
        let approach = Fx::from_int(self.tuning.crossing_approach_cells);
        let starve = self.tuning.crossing_starve_ticks;
        let on_margin = Fx::from_int(48);
        // Compute crossing status without holding a mutable borrow over `self.crossings`.
        let mut crossing_flags: Vec<(bool, bool)> = Vec::with_capacity(self.crossings.len());
        for c_opt in &self.crossings {
            let Some(c) = c_opt else {
                crossing_flags.push((false, false));
                continue;
            };
            let mut train_approaching = false;
            let mut train_on_crossing = false;
            for t_opt in &self.trains {
                let Some(t) = t_opt else { continue };
                if matches!(t.state, TrainState::Derailing | TrainState::DerailSettled) {
                    continue;
                }
                let consist_len = t
                    .cars
                    .last()
                    .map_or(Fx::ZERO, |car| car.offset_s.add(Fx::from_int(car.length_cells / 2)));
                if t.edge == c.edge {
                    let (span_lo, span_hi) = if t.dir >= 0 {
                        (t.s.sub(consist_len).max(Fx::ZERO), t.s)
                    } else {
                        (t.s, t.s.add(consist_len))
                    };
                    if c.s >= span_lo.sub(on_margin) && c.s <= span_hi.add(on_margin) {
                        train_on_crossing = true;
                        train_approaching = true;
                        break;
                    }
                    let dist = if c.s < span_lo {
                        span_lo.sub(c.s)
                    } else {
                        c.s.sub(span_hi)
                    };
                    if dist <= approach {
                        train_approaching = true;
                    }
                }
                if !train_on_crossing && t.trail.iter().any(|&(pe, _, _)| pe == c.edge) {
                    for car in &t.cars {
                        if let Some((_, ce, car_s, _, _)) = self.sample_car_point(t, car.offset_s) {
                            if ce == c.edge {
                                let half = Fx::from_int(car.length_cells / 2).add(on_margin);
                                if car_s.sub(c.s).abs() <= half {
                                    train_on_crossing = true;
                                    train_approaching = true;
                                    break;
                                }
                            }
                        }
                    }
                    if train_on_crossing {
                        break;
                    }
                }
            }
            crossing_flags.push((train_approaching, train_on_crossing));
        }
        for (c_opt, (train_approaching, train_on_crossing)) in
            self.crossings.iter_mut().zip(crossing_flags)
        {
            let Some(c) = c_opt else { continue };
            if train_on_crossing {
                // Physical train on the crossing ALWAYS keeps gates down (`P1-10`).
                c.gate_closed = true;
                c.yield_ticks = 0;
            } else if c.yield_ticks > 0 {
                c.yield_ticks -= 1;
                c.gate_closed = false;
                c.closed_ticks = 0;
            } else if train_approaching {
                c.gate_closed = true;
                c.closed_ticks = c.closed_ticks.saturating_add(1);
                if c.closed_ticks >= starve {
                    c.yield_ticks = 40;
                    c.gate_closed = false;
                    c.closed_ticks = 0;
                }
            } else {
                c.gate_closed = false;
                c.closed_ticks = 0;
            }
        }
    }

    /// Sample world pose `(ChordSample, edge_id, edge_s, lane_offset, dir)` at
    /// longitudinal offset `back_s` behind a train's nose, smoothly walking
    /// back into `train.trail` across junctions when trailing cars straddle edges (`P1-03`, `P2-1`).
    pub fn sample_car_point(
        &self,
        train: &Train,
        back_s: Fx,
    ) -> Option<(ChordSample, u16, Fx, u8, i8)> {
        let mut cur_edge = train.edge;
        let mut cur_dir = train.dir;
        let mut cur_lane_off = train.lane_offset;
        let mut rem = back_s;
        let mut cur_s = train.s;
        let mut trail_idx = train.trail.len();

        for _ in 0..=train.trail.len() {
            let edge = self.edges.get(usize::from(cur_edge))?.as_ref()?;
            let lut = self.chord_luts.get(&cur_edge)?;
            let target_s = if cur_dir >= 0 {
                cur_s.sub(rem)
            } else {
                cur_s.add(rem)
            };
            if target_s >= Fx::ZERO && target_s <= edge.total_len {
                let mut cs = sample_lut(lut, edge.total_len, target_s);
                let pitch = Fx::from_int(self.tuning.lane_pitch_cells);
                let mut lat = lane_center_offset(edge.lanes, train.lanes, cur_lane_off, pitch);
                // Smooth lateral lane-offset ramp (`P1-16`): when crossing a junction between
                // edges of different lane counts/offsets, linearly blend lateral shift over 64
                // cells from the entry node so cars glide smoothly without sideways snapping!
                if trail_idx > 0 {
                    let dist_from_entry = if cur_dir >= 0 {
                        target_s
                    } else {
                        edge.total_len.sub(target_s)
                    };
                    let blend_len = Fx::from_int(64);
                    if dist_from_entry >= Fx::ZERO && dist_from_entry < blend_len {
                        let (prev_edge_id, prev_dir, prev_lane_off) = train.trail[trail_idx - 1];
                        if let Some(Some(prev_e)) = self.edges.get(usize::from(prev_edge_id)) {
                            let prev_lat_raw = lane_center_offset(
                                prev_e.lanes,
                                train.lanes,
                                prev_lane_off,
                                pitch,
                            );
                            // Align sign when travel direction flipped across the node.
                            let prev_lat = if prev_dir == cur_dir {
                                prev_lat_raw
                            } else {
                                prev_lat_raw.neg()
                            };
                            if prev_lat != lat {
                                let t = dist_from_entry.div(blend_len);
                                lat = prev_lat.add(lat.sub(prev_lat).mul(t));
                            }
                        }
                    }
                }
                cs.pos = [
                    cs.pos[0].add(cs.right[0].mul(lat)),
                    cs.pos[1].add(cs.right[1].mul(lat)),
                    cs.pos[2].add(cs.right[2].mul(lat)),
                ];
                if cur_dir < 0 {
                    cs.tangent = [cs.tangent[0].neg(), cs.tangent[1].neg(), cs.tangent[2].neg()];
                    cs.right = [cs.right[0].neg(), cs.right[1].neg(), cs.right[2].neg()];
                }
                return Some((cs, cur_edge, target_s, cur_lane_off, cur_dir));
            }
            // Spill into the previous traversed edge in `train.trail`.
            let overflow = if cur_dir >= 0 {
                rem.sub(cur_s)
            } else {
                rem.sub(edge.total_len.sub(cur_s))
            };
            if trail_idx == 0 {
                // Clamp cleanly at track end.
                let clamped = target_s.clamp(Fx::ZERO, edge.total_len);
                let mut cs = sample_lut(lut, edge.total_len, clamped);
                let pitch = Fx::from_int(self.tuning.lane_pitch_cells);
                let lat = lane_center_offset(edge.lanes, train.lanes, cur_lane_off, pitch);
                cs.pos = [
                    cs.pos[0].add(cs.right[0].mul(lat)),
                    cs.pos[1].add(cs.right[1].mul(lat)),
                    cs.pos[2].add(cs.right[2].mul(lat)),
                ];
                if cur_dir < 0 {
                    cs.tangent = [cs.tangent[0].neg(), cs.tangent[1].neg(), cs.tangent[2].neg()];
                    cs.right = [cs.right[0].neg(), cs.right[1].neg(), cs.right[2].neg()];
                }
                return Some((cs, cur_edge, clamped, cur_lane_off, cur_dir));
            }
            trail_idx -= 1;
            let (pe, pdir, poff) = train.trail[trail_idx];
            let prev_edge = self.edges.get(usize::from(pe))?.as_ref()?;
            cur_edge = pe;
            cur_dir = pdir;
            cur_lane_off = poff;
            cur_s = if pdir >= 0 {
                prev_edge.total_len
            } else {
                Fx::ZERO
            };
            rem = overflow.max(Fx::ZERO);
        }
        None
    }

    /// Build a 3D `damage::Frame` from two sampled bogies (`front`, `rear`)
    /// matching `Frame::new`'s exact `base`/`centre`/`scale` convention.
    pub fn frame_from_bogies(
        body: &voxel::UnitBody,
        front: &ChordSample,
        rear: &ChordSample,
    ) -> (Frame, [Fx; 3], i32) {
        let half = Fx::from_ratio(1, 2);
        let center = [
            front.pos[0].add(rear.pos[0]).mul(half),
            front.pos[1].add(rear.pos[1]).mul(half),
            front.pos[2].add(rear.pos[2]).mul(half),
        ];
        let diff = [
            front.pos[0].sub(rear.pos[0]),
            front.pos[1].sub(rear.pos[1]),
            front.pos[2].sub(rear.pos[2]),
        ];
        let tangent = fx::rail::norm3(diff);
        let cs = fx::rail::frame_from_tangent(center, tangent);
        let head = heading_from_tangent(cs.tangent, 1);
        let base = phys::V3::new(center[0], center[1], center[2]);
        let up = phys::V3::new(cs.up[0], cs.up[1], cs.up[2]);
        let frame = Frame::new(body, base, head, up);
        (frame, center, head)
    }

    /// Build the bounded `PublishedRail` view for client replica & rendering.
    pub fn publish(&self, ledger: &Ledger) -> PublishedRail {
        let mut out = PublishedRail {
            lane_pitch_cells: self.tuning.lane_pitch_cells,
            deck_height_cells: self.tuning.deck_height_cells,
            loader_reach_cells: self.tuning.loader_reach_cells,
            max_cars_per_train: self.tuning.max_cars_per_train,
            bed_material: self.tuning.bed_material,
            rail_material: self.tuning.rail_material,
            base_turn_radius_cells: self.tuning.base_turn_radius_cells,
            extra_turn_radius_per_lane: self.tuning.extra_turn_radius_per_lane,
            max_grade_permille: self.tuning.max_grade_permille,
            track_cost_iu_per_lane_cell: self.tuning.track_cost_iu_per_lane_cell,
            bridge_cost_iu_per_lane_cell: self.tuning.bridge_cost_iu_per_lane_cell,
            factory_onboard_supply_reach_cells: self.tuning.factory_onboard_supply_reach_cells,
            ..PublishedRail::default()
        };
        for (nid, n_opt) in self.nodes.iter().enumerate() {
            let Some(n) = n_opt else { continue };
            out.rail_nodes.push(PublishedRailNode {
                id: nid as u16,
                pos: n.pos,
                tangent_milli: n
                    .tangent
                    .map(|v| v.mul(Fx::from_int(1000)).to_int_trunc()),
                lanes: n.lanes,
                allied: n.allied,
                degree: n.edges.len().min(255) as u8,
                switch_target: n.switch_target,
            });
        }
        for (sid, sec_opt) in self.sections.iter().enumerate() {
            let Some(sec) = sec_opt else { continue };
            let Some(Some(edge)) = self.edges.get(usize::from(sec.edge)) else {
                continue;
            };
            let Some(lut) = self.chord_luts.get(&sec.edge) else {
                continue;
            };
            let mut samples = Vec::new();
            let mut s = sec.s0;
            const SAMPLE_STRIDE: i32 = 16;
            let stride = Fx::from_int(SAMPLE_STRIDE);
            while s <= sec.s1 {
                let cs = sample_lut(lut, edge.total_len, s);
                samples.push((
                    cs.pos.map(|v| v.to_int_trunc()),
                    cs.right.map(|v| v.mul(Fx::from_int(1000)).to_int_trunc()),
                ));
                if s == sec.s1 {
                    break;
                }
                s = s.add(stride).min(sec.s1);
            }
            let mut mask = 0u8;
            for (l, r) in edge.lane_reservations.iter().enumerate() {
                if r.is_some() {
                    mask |= 1u8 << l;
                }
            }
            let build_permille = if sec.target_cells == 0 {
                1000
            } else {
                ((u64::from(sec.placed_cells) * 1000) / u64::from(sec.target_cells)).min(1000) as u16
            };
            out.sections.push(PublishedRailSection {
                id: sid as u32,
                edge: sec.edge,
                lanes: sec.lanes,
                allied: edge.allied,
                kind: sec.kind,
                state: sec.state,
                s0_cells: sec.s0.to_int_trunc(),
                s1_cells: sec.s1.to_int_trunc(),
                sample_stride_cells: SAMPLE_STRIDE,
                bbox_xz: [sec.bbox_min[0], sec.bbox_min[2], sec.bbox_max[0], sec.bbox_max[2]],
                samples,
                build_permille,
                reserved_mask: mask,
                trench_depth: sec.trench_depth,
                has_roof: sec.has_roof,
            });
        }
        for (tid, t_opt) in self.trains.iter().enumerate() {
            let Some(t) = t_opt else { continue };
            let mut mounted_units = Vec::new();
            let mut mounted_slots = Vec::new();
            for car in &t.cars {
                if let Some(cid) = car.cargo {
                    let c = ledger.get(cid);
                    out.wagon_cargo.push((car.unit_id, c.held, c.cap));
                }
                for m in &car.mounted {
                    mounted_units.push((m.unit_id, car.unit_id));
                    mounted_slots.push((
                        car.unit_id,
                        [m.local_offset[0].to_int_trunc(), m.local_offset[2].to_int_trunc()],
                    ));
                }
            }
            out.trains.push(PublishedTrain {
                id: tid as u16,
                allied: t.allied,
                lanes: t.lanes,
                lane_offset: t.lane_offset,
                edge: t.edge,
                s_cells: t.s.to_int_trunc(),
                dir: t.dir,
                state: t.state,
                vel_cells_s: t.vel.to_int_trunc(),
                target_vel_cells_s: t.target_vel.to_int_trunc(),
                total_mass_tons: t.total_mass_tons,
                brace_ticks: t.brace_ticks,
                lead_unit: t.cars.first().map(|c| c.unit_id),
                car_units: t.cars.iter().map(|c| c.unit_id).collect(),
                mounted_units,
                mounted_slots,
            });
        }
        for c_opt in &self.crossings {
            let Some(c) = c_opt else { continue };
            out.crossings.push(PublishedCrossing {
                pos: c.pos,
                tangent_milli: [
                    c.axis[0].mul(Fx::from_int(1000)).to_int_trunc(),
                    0,
                    c.axis[1].mul(Fx::from_int(1000)).to_int_trunc(),
                ],
                half_width: c.half_width,
                gate_closed: c.gate_closed,
            });
        }
        for d in &self.depots {
            out.depots.push(PublishedDepot {
                unit_id: d.unit_id,
                edge: d.edge,
                s_cells: d.s.to_int_trunc(),
                lanes: d.lanes,
                allied: d.allied,
                queued: d.queue.len().min(u16::MAX as usize) as u16,
                queue: d
                    .queue
                    .iter()
                    .map(|ord| {
                        let total = ord
                            .total_ticks
                            .max(DepotOrder::nominal_ticks(ord.kind))
                            .max(ord.ticks_left)
                            .max(1);
                        let elapsed = total.saturating_sub(ord.ticks_left);
                        (
                            ord.kind,
                            elapsed.min(u16::MAX as u32) as u16,
                            total.min(u16::MAX as u32) as u16,
                            ord.paid_iu,
                            ord.cost_iu,
                        )
                    })
                    .collect(),
            });
        }
        for l in &self.loaders {
            out.loaders.push(PublishedLoader {
                unit_id: l.unit_id,
                allied: l.allied,
                mode: l.mode,
                buffer_iu: ledger.held(l.buffer),
            });
        }
        out
    }

    /// Serialize `RailNetwork` + `dynamic_spans` + owned shields + custom bodies into envelope `99`.
    /// Never writes derived caches (`chord_luts`, `chunk_index`, lookup maps).
    pub fn save_envelope(
        &self,
        b: &mut Blob,
        dynamic_spans: &[DynamicSpan],
        owned_shields: &[(usize, bool, [i32; 3], i32, u32, u32, u32)],
        custom_bodies: &[(usize, u8, u8)],
    ) {
        b.u32(ENVELOPE_TAG);
        b.u32(2); // wire format version 2
        b.u16(self.next_block_id);
        for esc in self.build_escrow {
            match esc {
                Some(cid) => {
                    b.u8(1);
                    b.u32(cid);
                }
                None => b.u8(0),
            }
        }
        // Nodes
        b.u32(self.nodes.len() as u32);
        for n_opt in &self.nodes {
            match n_opt {
                None => b.u8(0),
                Some(n) => {
                    b.u8(1);
                    for v in n.pos {
                        b.i32(v);
                    }
                    for v in n.tangent {
                        b.i64(v.0);
                    }
                    b.u8(n.lanes);
                    b.u8(u8::from(n.allied));
                    b.u8(n.switch_target);
                    b.u32(n.edges.len() as u32);
                    for &e in &n.edges {
                        b.u16(e);
                    }
                }
            }
        }
        // Edges
        b.u32(self.edges.len() as u32);
        for e_opt in &self.edges {
            match e_opt {
                None => b.u8(0),
                Some(e) => {
                    b.u8(1);
                    b.u16(e.a);
                    b.u16(e.b);
                    b.u8(e.lanes);
                    b.u8(u8::from(e.allied));
                    b.i64(e.total_len.0);
                    b.u16(e.block_id);
                    for r in e.lane_reservations {
                        match r {
                            None => b.u16(u16::MAX),
                            Some(tid) => b.u16(tid),
                        }
                    }
                    match e.dynamic_span_idx {
                        None => b.u32(u32::MAX),
                        Some(idx) => b.u32(idx as u32),
                    }
                    b.u32(e.curves.len() as u32);
                    for c in &e.curves {
                        match *c {
                            TrackCurve::Line {
                                start,
                                end,
                                smooth_grade,
                            } => {
                                b.u8(0);
                                for v in start {
                                    b.i64(v.0);
                                }
                                for v in end {
                                    b.i64(v.0);
                                }
                                b.u8(u8::from(smooth_grade));
                            }
                            TrackCurve::Arc {
                                center,
                                radius,
                                start_rad,
                                sweep_rad,
                                start_y,
                                end_y,
                                smooth_grade,
                            } => {
                                b.u8(1);
                                b.i64(center[0].0);
                                b.i64(center[1].0);
                                b.i64(radius.0);
                                b.i64(start_rad.0);
                                b.i64(sweep_rad.0);
                                b.i64(start_y.0);
                                b.i64(end_y.0);
                                b.u8(u8::from(smooth_grade));
                            }
                        }
                    }
                    b.u32(e.sections.len() as u32);
                    for &sid in &e.sections {
                        b.u32(sid);
                    }
                }
            }
        }
        // Sections
        b.u32(self.sections.len() as u32);
        for s_opt in &self.sections {
            match s_opt {
                None => b.u8(0),
                Some(sec) => {
                    b.u8(1);
                    b.u16(sec.edge);
                    b.i64(sec.s0.0);
                    b.i64(sec.s1.0);
                    b.u8(sec.lanes);
                    b.u8(sec.kind as u8);
                    b.u8(sec.state as u8);
                    for v in sec.bbox_min {
                        b.i32(v);
                    }
                    for v in sec.bbox_max {
                        b.i32(v);
                    }
                    b.u32(sec.target_cells);
                    b.u32(sec.placed_cells);
                    b.u32(sec.intact_cells);
                    b.u64(sec.paid_matter);
                    b.u64(sec.total_cost);
                    b.i32(sec.water_depth);
                    b.i32(sec.trench_depth);
                    b.u8(u8::from(sec.has_roof));
                    b.u32(sec.build_cursor);
                }
            }
        }
        // Crossings
        b.u32(self.crossings.len() as u32);
        for c_opt in &self.crossings {
            match c_opt {
                None => b.u8(0),
                Some(c) => {
                    b.u8(1);
                    for v in c.pos {
                        b.i32(v);
                    }
                    b.u16(c.edge);
                    b.i64(c.s.0);
                    b.i32(c.half_width);
                    b.i64(c.axis[0].0);
                    b.i64(c.axis[1].0);
                    b.u8(u8::from(c.gate_closed));
                    b.u32(c.closed_ticks);
                    b.u32(c.yield_ticks);
                }
            }
        }
        // Trains
        b.u32(self.trains.len() as u32);
        for t_opt in &self.trains {
            match t_opt {
                None => b.u8(0),
                Some(t) => {
                    b.u8(1);
                    b.u16(t.id);
                    b.u8(u8::from(t.allied));
                    b.u8(t.lanes);
                    b.u8(t.lane_offset);
                    b.u16(t.edge);
                    b.i64(t.s.0);
                    b.u8(t.dir as u8);
                    b.i64(t.vel.0);
                    b.i64(t.target_vel.0);
                    b.u32(t.route_cursor as u32);
                    b.u32(t.stop_cursor as u32);
                    b.u32(t.dwell_ticks);
                    b.u8(t.state as u8);
                    b.u32(t.brace_ticks);
                    b.u32(t.total_mass_tons);
                    b.u32(t.cars.len() as u32);
                    for car in &t.cars {
                        b.u32(car.unit_id as u32);
                        b.u8(car.role as u8);
                        b.i32(car.length_cells);
                        b.u8(car.side_locos);
                        b.u8(car.lanes_w);
                        b.u8(car.len_slots);
                        b.i64(car.offset_s.0);
                        match car.cargo {
                            None => b.u32(u32::MAX),
                            Some(cid) => b.u32(cid),
                        }
                        b.u32(car.mounted.len() as u32);
                        for m in &car.mounted {
                            b.u32(m.unit_id as u32);
                            for v in m.local_offset {
                                b.i64(v.0);
                            }
                            b.i32(m.yaw_offset);
                            b.u8(u8::from(m.bolted));
                        }
                    }
                    b.u32(t.route.len() as u32);
                    for rs in &t.route {
                        b.u16(rs.edge);
                        b.u8(rs.dir as u8);
                        b.u8(rs.lane_offset);
                    }
                    b.u32(t.schedule.len() as u32);
                    for st in &t.schedule {
                        b.u16(st.edge);
                        b.i64(st.s.0);
                        b.u8(st.wait_mode as u8);
                        b.u32(st.wait_ticks);
                    }
                    b.u32(t.trail.len() as u32);
                    for &(pe, pdir, poff) in &t.trail {
                        b.u16(pe);
                        b.u8(pdir as u8);
                        b.u8(poff);
                    }
                }
            }
        }
        // Depots & Loaders
        b.u32(self.depots.len() as u32);
        for d in &self.depots {
            b.u32(d.unit_id as u32);
            b.u16(d.edge);
            b.i64(d.s.0);
            b.u8(d.lanes);
            b.u8(u8::from(d.allied));
            b.u32(d.queue.len() as u32);
            for ord in &d.queue {
                b.u16(ord.kind.index() as u16);
                b.u8(ord.lanes_w);
                b.u8(ord.len_slots);
                match ord.target_train {
                    None => b.u16(u16::MAX),
                    Some(tid) => b.u16(tid),
                }
                b.u32(ord.ticks_left);
                b.u32(ord.total_ticks);
                b.u64(ord.paid_iu);
                b.u64(ord.cost_iu);
                match ord.escrow {
                    None => b.u32(u32::MAX),
                    Some(cid) => b.u32(cid),
                }
            }
        }
        b.u32(self.loaders.len() as u32);
        for l in &self.loaders {
            b.u32(l.unit_id as u32);
            b.u16(l.edge);
            b.i64(l.s.0);
            b.u8(u8::from(l.allied));
            b.u8(l.mode as u8);
            b.u32(l.buffer);
        }
        // Dynamic bridge spans
        b.u32(dynamic_spans.len() as u32);
        for sp in dynamic_spans {
            save_block(b, &sp.deck);
            b.u32(sp.piers.len() as u32);
            for p in &sp.piers {
                save_block(b, p);
            }
        }
        // Dynamic unit-owned shields
        b.u32(owned_shields.len() as u32);
        for &(owner, allied, at, radius, charge, down, hits) in owned_shields {
            b.u32(owner as u32);
            b.u8(u8::from(allied));
            for v in at {
                b.i32(v);
            }
            b.i32(radius);
            b.u32(charge);
            b.u32(down);
            b.u32(hits);
        }
        // Custom non-default RailDeck / RailDepot voxel bodies (`NEW-P0-2`, includes dead wrecks).
        b.u32(custom_bodies.len() as u32);
        for &(uid, lanes_w, len_slots) in custom_bodies {
            b.u32(uid as u32);
            b.u8(lanes_w);
            b.u8(len_slots);
        }
    }
}

fn save_block(b: &mut Blob, blk: &RangeBlock) {
    for v in blk.min {
        b.i32(v);
    }
    for v in blk.max {
        b.i32(v);
    }
    b.u16(blk.material);
}

fn read_block(s: &mut Scan<'_>) -> Option<RangeBlock> {
    if s.left() < 26 {
        return None;
    }
    let min = [s.i32(), s.i32(), s.i32()];
    let max = [s.i32(), s.i32(), s.i32()];
    let material = s.u16();
    if !s.ok() || (0..3).any(|a| min[a] < 0 || min[a] >= max[a] || max[a] > 16384) {
        return None;
    }
    Some(RangeBlock { min, max, material })
}

/// Decoded payload of snapshot envelope `99`.
pub struct SavedRailEnvelope {
    pub network: RailNetwork,
    pub dynamic_spans: Vec<DynamicSpan>,
    pub owned_shields: Vec<(usize, bool, [i32; 3], i32, u32, u32, u32)>,
    /// `(unit_id, lanes_w, len_slots)` for every custom `RailDeck` / `RailDepot` body
    /// (both alive and destroyed wrecks, `NEW-P0-2`).
    pub custom_bodies: Vec<(usize, u8, u8)>,
}

impl SavedRailEnvelope {
    pub fn read(s: &mut Scan<'_>, tuning: RailTuning) -> Option<Self> {
        let fmt = s.u32();
        if !s.ok() || !(1..=2).contains(&fmt) {
            return None;
        }
        let mut net = RailNetwork::new(tuning);
        net.next_block_id = s.u16().max(1);
        for slot in &mut net.build_escrow {
            *slot = match s.u8() {
                0 => None,
                1 => Some(s.u32()),
                _ => return None,
            };
        }
        if !s.ok() {
            return None;
        }
        // Nodes
        let n_nodes = s.u32() as usize;
        if !s.ok() || n_nodes > MAX_RAIL_NODES || n_nodes > s.left() {
            return None;
        }
        net.nodes.reserve(n_nodes);
        for _ in 0..n_nodes {
            match s.u8() {
                0 => net.nodes.push(None),
                1 => {
                    let pos = [s.i32(), s.i32(), s.i32()];
                    let tangent = [Fx(s.i64()), Fx(s.i64()), Fx(s.i64())];
                    let lanes = s.u8();
                    let allied = s.u8() != 0;
                    let switch_target = s.u8();
                    let deg = s.u32() as usize;
                    if !s.ok()
                        || lanes == 0
                        || lanes > MAX_RAIL_LANES
                        || deg > MAX_RAIL_EDGES
                        || deg.saturating_mul(2) > s.left()
                    {
                        return None;
                    }
                    let mut edges = Vec::with_capacity(deg);
                    for _ in 0..deg {
                        edges.push(s.u16());
                    }
                    net.nodes.push(Some(RailNode {
                        pos,
                        tangent,
                        lanes,
                        allied,
                        edges,
                        switch_target,
                    }));
                }
                _ => return None,
            }
        }
        // Edges
        let n_edges = s.u32() as usize;
        if !s.ok() || n_edges > MAX_RAIL_EDGES || n_edges > s.left() {
            return None;
        }
        net.edges.reserve(n_edges);
        for _ in 0..n_edges {
            match s.u8() {
                0 => net.edges.push(None),
                1 => {
                    let a = s.u16();
                    let b = s.u16();
                    let lanes = s.u8();
                    let allied = s.u8() != 0;
                    let total_len = Fx(s.i64());
                    let block_id = s.u16();
                    if !s.ok()
                        || lanes == 0
                        || lanes > MAX_RAIL_LANES
                        || total_len < Fx::ZERO
                        || total_len > Fx::from_int(65536)
                        || usize::from(a) >= n_nodes
                        || usize::from(b) >= n_nodes
                    {
                        return None;
                    }
                    let mut lane_reservations = [None; MAX_RAIL_LANES as usize];
                    for r in &mut lane_reservations {
                        let v = s.u16();
                        *r = (v != u16::MAX).then_some(v);
                    }
                    let span_raw = s.u32();
                    let dynamic_span_idx = (span_raw != u32::MAX).then_some(span_raw as usize);
                    let n_curves = s.u32() as usize;
                    if !s.ok() || n_curves > 256 || n_curves > s.left() {
                        return None;
                    }
                    let mut curves = Vec::with_capacity(n_curves);
                    for _ in 0..n_curves {
                        match s.u8() {
                            0 => {
                                let start = [Fx(s.i64()), Fx(s.i64()), Fx(s.i64())];
                                let end = [Fx(s.i64()), Fx(s.i64()), Fx(s.i64())];
                                let smooth_grade = s.u8() != 0;
                                curves.push(TrackCurve::Line {
                                    start,
                                    end,
                                    smooth_grade,
                                });
                            }
                            1 => {
                                curves.push(TrackCurve::Arc {
                                    center: [Fx(s.i64()), Fx(s.i64())],
                                    radius: Fx(s.i64()),
                                    start_rad: Fx(s.i64()),
                                    sweep_rad: Fx(s.i64()),
                                    start_y: Fx(s.i64()),
                                    end_y: Fx(s.i64()),
                                    smooth_grade: s.u8() != 0,
                                });
                            }
                            _ => return None,
                        }
                    }
                    let n_secs = s.u32() as usize;
                    if !s.ok() || n_secs > MAX_RAIL_SECTIONS || n_secs.saturating_mul(4) > s.left() {
                        return None;
                    }
                    let mut sections = Vec::with_capacity(n_secs);
                    for _ in 0..n_secs {
                        sections.push(s.u32());
                    }
                    net.edges.push(Some(RailEdge {
                        a,
                        b,
                        lanes,
                        allied,
                        curves,
                        total_len,
                        sections,
                        block_id,
                        lane_reservations,
                        dynamic_span_idx,
                    }));
                }
                _ => return None,
            }
        }
        // Sections
        let n_secs = s.u32() as usize;
        if !s.ok() || n_secs > MAX_RAIL_SECTIONS || n_secs > s.left() {
            return None;
        }
        net.sections.reserve(n_secs);
        for _ in 0..n_secs {
            match s.u8() {
                0 => net.sections.push(None),
                1 => {
                    let edge = s.u16();
                    let s0 = Fx(s.i64());
                    let s1 = Fx(s.i64());
                    let lanes = s.u8();
                    let kind = SectionKind::from_u8(s.u8())?;
                    let state = SectionState::from_u8(s.u8())?;
                    let bbox_min = [s.i32(), s.i32(), s.i32()];
                    let bbox_max = [s.i32(), s.i32(), s.i32()];
                    let target_cells = s.u32();
                    let placed_cells = s.u32();
                    let intact_cells = s.u32();
                    let paid_matter = s.u64();
                    let total_cost = s.u64();
                    let water_depth = s.i32();
                    let trench_depth = s.i32();
                    let has_roof = s.u8() != 0;
                    let build_cursor = s.u32();
                    // Bound section bbox strictly before `rebuild_derived_caches` to prevent OOM DoS!
                    if !s.ok()
                        || lanes == 0
                        || lanes > MAX_RAIL_LANES
                        || usize::from(edge) >= n_edges
                        || s0 < Fx::ZERO
                        || s1 < s0
                        || (0..3).any(|a| {
                            bbox_min[a] < 0
                                || bbox_max[a] < bbox_min[a]
                                || bbox_max[a] > 16384
                                || bbox_max[a] - bbox_min[a] > 4096
                        })
                    {
                        return None;
                    }
                    net.sections.push(Some(RailSection {
                        edge,
                        s0,
                        s1,
                        lanes,
                        kind,
                        state,
                        bbox_min,
                        bbox_max,
                        target_cells,
                        placed_cells,
                        intact_cells,
                        paid_matter,
                        total_cost,
                        water_depth,
                        trench_depth,
                        has_roof,
                        build_cursor,
                    }));
                }
                _ => return None,
            }
        }
        // Crossings
        let n_cross = s.u32() as usize;
        if !s.ok() || n_cross > MAX_RAIL_EDGES * 4 || n_cross > s.left() {
            return None;
        }
        net.crossings.reserve(n_cross);
        for _ in 0..n_cross {
            match s.u8() {
                0 => net.crossings.push(None),
                1 => {
                    let pos = [s.i32(), s.i32(), s.i32()];
                    let edge = s.u16();
                    let sc = Fx(s.i64());
                    let half_width = s.i32();
                    let axis = [Fx(s.i64()), Fx(s.i64())];
                    let gate_closed = s.u8() != 0;
                    let closed_ticks = s.u32();
                    let yield_ticks = s.u32();
                    if !s.ok() || usize::from(edge) >= n_edges || half_width <= 0 || half_width > 1024 {
                        return None;
                    }
                    net.crossings.push(Some(LevelCrossing {
                        pos,
                        edge,
                        s: sc,
                        half_width,
                        axis,
                        gate_closed,
                        closed_ticks,
                        yield_ticks,
                    }));
                }
                _ => return None,
            }
        }
        // Trains
        let n_trains = s.u32() as usize;
        if !s.ok() || n_trains > MAX_TRAINS || n_trains > s.left() {
            return None;
        }
        net.trains.reserve(n_trains);
        for slot_idx in 0..n_trains {
            match s.u8() {
                0 => net.trains.push(None),
                1 => {
                    let id = s.u16();
                    let allied = s.u8() != 0;
                    let lanes = s.u8();
                    let lane_offset = s.u8();
                    let edge = s.u16();
                    let st_s = Fx(s.i64());
                    let dir = s.u8() as i8;
                    let vel = Fx(s.i64());
                    let target_vel = Fx(s.i64());
                    let route_cursor = s.u32() as usize;
                    let stop_cursor = s.u32() as usize;
                    let dwell_ticks = s.u32();
                    let state = TrainState::from_u8(s.u8())?;
                    let brace_ticks = s.u32();
                    let total_mass_tons = s.u32();
                    let n_cars = s.u32() as usize;
                    if !s.ok()
                        || usize::from(id) != slot_idx
                        || lanes == 0
                        || lanes > MAX_RAIL_LANES
                        || lane_offset >= MAX_RAIL_LANES
                        || usize::from(edge) >= n_edges
                        || (dir != 1 && dir != -1)
                        || st_s < Fx::ZERO
                        || vel < Fx::ZERO
                        || vel > Fx::from_int(512)
                        || n_cars == 0
                        || n_cars > 64
                        || n_cars.saturating_mul(24) > s.left()
                    {
                        return None;
                    }
                    let mut cars = Vec::with_capacity(n_cars);
                    for _ in 0..n_cars {
                        let unit_id = s.u32() as usize;
                        let role = CarRole::from_u8(s.u8())?;
                        let length_cells = s.i32();
                        let side_locos = s.u8();
                        let lanes_w = s.u8();
                        let len_slots = s.u8();
                        let offset_s = Fx(s.i64());
                        let cargo_raw = s.u32();
                        let cargo = (cargo_raw != u32::MAX).then_some(cargo_raw);
                        let n_mnt = s.u32() as usize;
                        if !s.ok()
                            || length_cells <= 0
                            || length_cells > 1024
                            || lanes_w == 0
                            || lanes_w > MAX_RAIL_LANES
                            || len_slots == 0
                            || len_slots > 4
                            || n_mnt > 64
                            || n_mnt.saturating_mul(33) > s.left()
                        {
                            return None;
                        }
                        let mut mounted = Vec::with_capacity(n_mnt);
                        for _ in 0..n_mnt {
                            let m_uid = s.u32() as usize;
                            let local_offset = [Fx(s.i64()), Fx(s.i64()), Fx(s.i64())];
                            let yaw_offset = s.i32();
                            let bolted = s.u8() != 0;
                            mounted.push(MountedBuilding {
                                unit_id: m_uid,
                                local_offset,
                                yaw_offset,
                                bolted,
                            });
                        }
                        cars.push(TrainCar {
                            unit_id,
                            role,
                            length_cells,
                            side_locos,
                            lanes_w,
                            len_slots,
                            offset_s,
                            cargo,
                            mounted,
                        });
                    }
                    let n_route = s.u32() as usize;
                    if !s.ok() || n_route > MAX_RAIL_EDGES || n_route.saturating_mul(4) > s.left() {
                        return None;
                    }
                    let mut route = Vec::with_capacity(n_route);
                    for _ in 0..n_route {
                        let re = s.u16();
                        let rdir = s.u8() as i8;
                        let roff = s.u8();
                        if usize::from(re) >= n_edges || (rdir != 1 && rdir != -1) || roff >= MAX_RAIL_LANES {
                            return None;
                        }
                        route.push(RouteStep {
                            edge: re,
                            dir: rdir,
                            lane_offset: roff,
                        });
                    }
                    let n_sched = s.u32() as usize;
                    if !s.ok() || n_sched > 64 || n_sched.saturating_mul(15) > s.left() {
                        return None;
                    }
                    let mut schedule = Vec::with_capacity(n_sched);
                    for _ in 0..n_sched {
                        let se = s.u16();
                        let ss = Fx(s.i64());
                        let wm = WaitMode::from_u8(s.u8())?;
                        let wt = s.u32();
                        if usize::from(se) >= n_edges || ss < Fx::ZERO || ss > Fx::from_int(65536) {
                            return None;
                        }
                        schedule.push(TrainStop {
                            edge: se,
                            s: ss,
                            wait_mode: wm,
                            wait_ticks: wt,
                        });
                    }
                    let n_trail = s.u32() as usize;
                    if !s.ok() || n_trail > 64 || n_trail.saturating_mul(4) > s.left() {
                        return None;
                    }
                    let mut trail = Vec::with_capacity(n_trail);
                    for _ in 0..n_trail {
                        let te = s.u16();
                        let tdir = s.u8() as i8;
                        let toff = s.u8();
                        if usize::from(te) >= n_edges || (tdir != 1 && tdir != -1) || toff >= MAX_RAIL_LANES {
                            return None;
                        }
                        trail.push((te, tdir, toff));
                    }
                    if (!route.is_empty() && route_cursor >= route.len())
                        || (!schedule.is_empty() && stop_cursor >= schedule.len())
                    {
                        return None;
                    }
                    net.trains.push(Some(Train {
                        id,
                        allied,
                        lanes,
                        lane_offset,
                        cars,
                        edge,
                        s: st_s,
                        dir,
                        vel,
                        target_vel,
                        route,
                        route_cursor,
                        schedule,
                        stop_cursor,
                        dwell_ticks,
                        state,
                        brace_ticks,
                        total_mass_tons,
                        trail,
                    }));
                }
                _ => return None,
            }
        }
        // Depots & Loaders
        let n_depots = s.u32() as usize;
        if !s.ok() || n_depots > MAX_RAIL_NODES || n_depots.saturating_mul(20) > s.left() {
            return None;
        }
        let ord_stride = if fmt >= 2 { 34 } else { 18 };
        for _ in 0..n_depots {
            let unit_id = s.u32() as usize;
            let edge = s.u16();
            let ds = Fx(s.i64());
            let lanes = s.u8();
            let allied = s.u8() != 0;
            let nq = s.u32() as usize;
            if !s.ok()
                || usize::from(edge) >= n_edges
                || lanes == 0
                || lanes > MAX_RAIL_LANES
                || nq > 64
                || nq.saturating_mul(ord_stride) > s.left()
            {
                return None;
            }
            let mut queue = Vec::with_capacity(nq);
            for _ in 0..nq {
                let kind_idx = s.u16() as usize;
                let kind = *RangeUnitKind::ALL.get(kind_idx)?;
                let lanes_w = s.u8();
                let len_slots = s.u8();
                let tt = s.u16();
                let target_train = (tt != u16::MAX).then_some(tt);
                let ticks_left = s.u32();
                let (total_ticks, paid_iu, cost_iu, escrow) = if fmt >= 2 {
                    let tot = s.u32().max(1);
                    let paid = s.u64();
                    let cost = s.u64();
                    let esc_raw = s.u32();
                    let esc = (esc_raw != u32::MAX).then_some(esc_raw);
                    (tot, paid, cost, esc)
                } else {
                    let paid = s.u64();
                    let tot = DepotOrder::nominal_ticks(kind).max(ticks_left).max(1);
                    (tot, paid, 0, None)
                };
                if !kind.rail_car()
                    || lanes_w == 0
                    || lanes_w > MAX_RAIL_LANES
                    || len_slots == 0
                    || len_slots > 4
                {
                    return None;
                }
                queue.push(DepotOrder {
                    kind,
                    lanes_w,
                    len_slots,
                    target_train,
                    ticks_left,
                    total_ticks,
                    paid_iu,
                    cost_iu,
                    escrow,
                });
            }
            net.depots.push(RailDepotState {
                unit_id,
                edge,
                s: ds,
                lanes,
                allied,
                queue,
            });
        }
        let n_loaders = s.u32() as usize;
        if !s.ok() || n_loaders > MAX_RAIL_NODES || n_loaders.saturating_mul(20) > s.left() {
            return None;
        }
        for _ in 0..n_loaders {
            let unit_id = s.u32() as usize;
            let edge = s.u16();
            let ls = Fx(s.i64());
            let allied = s.u8() != 0;
            let mode = LoaderMode::from_u8(s.u8())?;
            let buffer = s.u32();
            if !s.ok() || usize::from(edge) >= n_edges {
                return None;
            }
            net.loaders.push(RailLoaderState {
                unit_id,
                edge,
                s: ls,
                allied,
                mode,
                buffer,
            });
        }
        // Dynamic bridge spans
        let n_spans = s.u32() as usize;
        if !s.ok() || n_spans > MAX_RAIL_EDGES || n_spans.saturating_mul(30) > s.left() {
            return None;
        }
        let mut dynamic_spans = Vec::with_capacity(n_spans);
        for _ in 0..n_spans {
            let deck = read_block(s)?;
            let np = s.u32() as usize;
            if !s.ok() || np > 256 || np.saturating_mul(26) > s.left() {
                return None;
            }
            let mut piers = Vec::with_capacity(np);
            for _ in 0..np {
                piers.push(read_block(s)?);
            }
            dynamic_spans.push(DynamicSpan { deck, piers });
        }
        // Dynamic owned shields
        let n_shields = s.u32() as usize;
        if !s.ok() || n_shields > 256 || n_shields.saturating_mul(33) > s.left() {
            return None;
        }
        let mut owned_shields = Vec::with_capacity(n_shields);
        for _ in 0..n_shields {
            let owner = s.u32() as usize;
            let allied = s.u8() != 0;
            let at = [s.i32(), s.i32(), s.i32()];
            let radius = s.i32();
            let charge = s.u32();
            let down = s.u32();
            let hits = s.u32();
            if !s.ok() || !(16..=512).contains(&radius) {
                return None;
            }
            owned_shields.push((owner, allied, at, radius, charge, down, hits));
        }
        // Custom non-default RailDeck / RailDepot bodies (v2+)
        let mut custom_bodies = Vec::new();
        if fmt >= 2 {
            let n_cb = s.u32() as usize;
            if !s.ok() || n_cb > 1024 || n_cb.saturating_mul(6) > s.left() {
                return None;
            }
            custom_bodies.reserve(n_cb);
            for _ in 0..n_cb {
                let uid = s.u32() as usize;
                let lanes_w = s.u8();
                let len_slots = s.u8();
                if !s.ok() || lanes_w == 0 || lanes_w > MAX_RAIL_LANES || len_slots == 0 || len_slots > 4 {
                    return None;
                }
                custom_bodies.push((uid, lanes_w, len_slots));
            }
        }

        if !s.ok() {
            return None;
        }
        net.rebuild_derived_caches();
        Some(Self {
            network: net,
            dynamic_spans,
            owned_shields,
            custom_bodies,
        })
    }

    /// Strict cross-reference validation against the restored world, unit roster,
    /// and ALL non-rail matter `Ledger` containers (`P0-04`, `NEW-P0-2`).
    /// Rejects untrusted OOB unit/edge/node/section IDs, duplicate unit assignments,
    /// aliased/dead/wrong-kind containers, and out-of-world dynamic spans/shields
    /// before `restore_inner` commits.
    pub fn validate_against(
        &self,
        world_size: [u32; 3],
        units: &[super::RangeUnit],
        unit_allied: impl Fn(usize) -> bool,
        ledger: &Ledger,
        non_rail_cids: &BTreeSet<ContainerId>,
    ) -> bool {
        let mut rail_cids: BTreeSet<ContainerId> = BTreeSet::new();
        let mut check_cid = |cid: ContainerId, expected: MatterKind| -> bool {
            if non_rail_cids.contains(&cid) || !rail_cids.insert(cid) {
                return false;
            }
            ledger
                .try_get(cid)
                .is_some_and(|c| c.alive && c.kind == expected)
        };
        let edge_exists = |eid: u16| {
            self.network
                .edges
                .get(usize::from(eid))
                .and_then(|e| e.as_ref())
                .is_some()
        };
        let node_exists = |nid: u16| {
            self.network
                .nodes
                .get(usize::from(nid))
                .and_then(|n| n.as_ref())
                .is_some()
        };
        let sec_exists = |sid: u32| {
            self.network
                .sections
                .get(sid as usize)
                .and_then(|s| s.as_ref())
                .is_some()
        };

        for esc in self.network.build_escrow.into_iter().flatten() {
            if !check_cid(esc, MatterKind::Pipeline) {
                return false;
            }
        }
        for n in self.network.nodes.iter().flatten() {
            if !n.edges.iter().all(|&eid| edge_exists(eid)) {
                return false;
            }
        }
        for e in self.network.edges.iter().flatten() {
            if !node_exists(e.a)
                || !node_exists(e.b)
                || !e.sections.iter().all(|&sid| sec_exists(sid))
                || e.dynamic_span_idx
                    .is_some_and(|si| si >= self.dynamic_spans.len())
            {
                return false;
            }
            for r in e.lane_reservations.into_iter().flatten() {
                if self
                    .network
                    .trains
                    .get(usize::from(r))
                    .and_then(|t| t.as_ref())
                    .is_none()
                {
                    return false;
                }
            }
        }
        for sec in self.network.sections.iter().flatten() {
            if !edge_exists(sec.edge) {
                return false;
            }
        }
        for c in self.network.crossings.iter().flatten() {
            if !edge_exists(c.edge) {
                return false;
            }
        }

        let mut seen_car_uids: BTreeSet<usize> = BTreeSet::new();
        let mut seen_mounted_uids: BTreeSet<usize> = BTreeSet::new();
        for t in self.network.trains.iter().flatten() {
            if !edge_exists(t.edge)
                || !t.route.iter().all(|rs| edge_exists(rs.edge))
                || !t.schedule.iter().all(|st| edge_exists(st.edge))
                || !t.trail.iter().all(|&(pe, _, _)| edge_exists(pe))
                || (!t.route.is_empty() && t.route_cursor >= t.route.len())
                || (!t.schedule.is_empty() && t.stop_cursor >= t.schedule.len())
            {
                return false;
            }
            for car in &t.cars {
                if car.unit_id >= units.len()
                    || !units[car.unit_id].kind.rail_car()
                    || unit_allied(car.unit_id) != t.allied
                    || !seen_car_uids.insert(car.unit_id)
                {
                    return false;
                }
                if let Some(cid) = car.cargo {
                    if !check_cid(cid, MatterKind::Hauler) {
                        return false;
                    }
                }
                for m in &car.mounted {
                    if m.unit_id >= units.len()
                        || !units[m.unit_id].kind.mountable_on_deck()
                        || unit_allied(m.unit_id) != t.allied
                        || !seen_mounted_uids.insert(m.unit_id)
                    {
                        return false;
                    }
                }
            }
        }
        let mut seen_depots: BTreeSet<usize> = BTreeSet::new();
        for dep in &self.network.depots {
            if dep.unit_id >= units.len()
                || units[dep.unit_id].kind != RangeUnitKind::RailDepot
                || !edge_exists(dep.edge)
                || !seen_depots.insert(dep.unit_id)
            {
                return false;
            }
            for ord in &dep.queue {
                if let Some(esc) = ord.escrow {
                    if !check_cid(esc, MatterKind::Body) {
                        return false;
                    }
                }
            }
        }
        let mut seen_loaders: BTreeSet<usize> = BTreeSet::new();
        for l in &self.network.loaders {
            if l.unit_id >= units.len()
                || units[l.unit_id].kind != RangeUnitKind::RailLoader
                || !edge_exists(l.edge)
                || !seen_loaders.insert(l.unit_id)
                || !check_cid(l.buffer, MatterKind::Hauler)
            {
                return false;
            }
        }
        let mut seen_cb: BTreeSet<usize> = BTreeSet::new();
        for &(uid, lanes_w, len_slots) in &self.custom_bodies {
            if uid >= units.len()
                || !matches!(
                    units[uid].kind,
                    RangeUnitKind::RailDeck | RangeUnitKind::RailDepot
                )
                || lanes_w == 0
                || lanes_w > MAX_RAIL_LANES
                || len_slots == 0
                || len_slots > 4
                || !seen_cb.insert(uid)
            {
                return false;
            }
        }
        for sp in &self.dynamic_spans {
            let ok_blk = |b: &RangeBlock| {
                (0..3).all(|a| b.min[a] >= 0 && b.min[a] < b.max[a] && b.max[a] <= world_size[a] as i32)
            };
            if !ok_blk(&sp.deck) || !sp.piers.iter().all(ok_blk) {
                return false;
            }
        }
        for &(owner, _, at, radius, _, _, _) in &self.owned_shields {
            if owner >= units.len()
                || !(16..=512).contains(&radius)
                || (0..3).any(|a| at[a] < -512 || at[a] > world_size[a] as i32 + 512)
            {
                return false;
            }
        }
        true
    }
}

/// Deterministic helper: horizontal tunnel boring step for a `RailBorer` along
/// heading `forward` (`unit` forward tangent).
/// Carves an arched gallery of `radius` cells ahead of `nose`, follows track
/// grade `forward[1]`, respects `min_rock_roof` cohesive cover above the crown,
/// skips air/track bed/rail steel/blast-claimed cells/water/units FIRST (`P1-17`,
/// `P1-09`, `NEW-P0-3`), stops once queued matter reaches `max_matter_room`
/// (zero `Sink::Pulverised`!), and tags edits with `by_tag = RAIL_BORER_DIG_TAG | tid`
/// so `credit_rail_borer_digs()` reveals confirmed removals strictly after `world.flush()`.
#[allow(clippy::too_many_arguments)]
pub fn bore_horizontal_gallery(
    world: &mut World,
    nose: [i32; 3],
    forward: [Fx; 3],
    right: [Fx; 3],
    radius: i32,
    lanes: u8,
    lane_pitch: i32,
    reach: i32,
    min_rock_roof: i32,
    budget: usize,
    by_tag: u32,
    bed_mat: u16,
    rail_mat: u16,
    max_matter_room: u64,
    per_voxel_matter: impl Fn(u16) -> u64,
    is_claimed: impl Fn(u32, u32, u32) -> bool,
    is_water: impl Fn([u32; 3]) -> bool,
    unit_boxes: &[([i32; 3], [i32; 3])],
) -> usize {
    let mut queued = 0usize;
    let mut queued_matter = 0u64;
    if budget == 0 || max_matter_room == 0 {
        return 0;
    }
    let half_w = (i32::from(lanes.max(1)) * lane_pitch) / 2 + 4;
    let r = radius.max(12);
    let r2 = r * r;
    let roof_req = min_rock_roof.max(4);
    let mut dist = 4i32;
    'outer: while dist <= reach && queued < budget {
        let df = Fx::from_int(dist);
        let cx = Fx::from_int(nose[0]).add(forward[0].mul(df));
        let cy = Fx::from_int(nose[1]).add(forward[1].mul(df)).to_int_trunc();
        let cz = Fx::from_int(nose[2]).add(forward[2].mul(df));
        let crown_top = cy + r * 2;
        for dl in -half_w..=half_w {
            if queued >= budget {
                break 'outer;
            }
            let lat = Fx::from_int(dl);
            let x = cx.add(right[0].mul(lat)).to_int_trunc();
            let z = cz.add(right[2].mul(lat)).to_int_trunc();
            if x < 1 || z < 1 || x >= world.nx as i32 - 1 || z >= world.nz as i32 - 1 {
                continue;
            }
            let col_ceil = world.column_ceiling(x as u32, z as u32) as i32;
            if col_ceil <= cy {
                continue;
            }
            let roof_cover = col_ceil - crown_top;
            let max_dy = if roof_cover < roof_req / 2 && col_ceil > cy + r {
                (col_ceil - cy - roof_req / 2).max(r)
            } else {
                r * 2
            };
            for dy in 0..=max_dy {
                if queued >= budget {
                    break 'outer;
                }
                let y = cy + dy;
                if y < 2 || y >= world.ny as i32 - 2 {
                    continue;
                }
                // Arched top profile: full width up to `r`, rounded arch above `r`.
                if dy > r {
                    let ay = dy - r;
                    let excess_l = (dl.abs() - (half_w - r)).max(0);
                    if ay * ay + excess_l * excess_l > r2 {
                        continue;
                    }
                }
                let (ux, uy, uz) = (x as u32, y as u32, z as u32);
                // Fast-path material check FIRST (`P1-17`) + protect rail bed & steel piers (`P1-09`).
                let mat = world.material(ux, uy, uz);
                if mat == AIR || mat == bed_mat || mat == rail_mat || world.on_frame(ux, uy, uz) {
                    continue;
                }
                if world.has_pending_dig(ux, uy, uz)
                    || is_claimed(ux, uy, uz)
                    || is_water([ux, uy, uz])
                {
                    continue;
                }
                // Never excavate into or directly beneath an existing unit hull.
                if unit_boxes.iter().any(|&(lo, hi)| {
                    x >= lo[0] && x <= hi[0] && y >= lo[1] && y <= hi[1] && z >= lo[2] && z <= hi[2]
                }) {
                    continue;
                }
                let cost = per_voxel_matter(mat);
                if queued_matter.saturating_add(cost) > max_matter_room {
                    // Hopper full — pause boring cleanly (zero `Sink::Pulverised`, `NEW-P0-3`).
                    break 'outer;
                }
                world.queue_edit(Edit {
                    x: ux,
                    y: uy,
                    z: uz,
                    mat: AIR,
                    by: by_tag,
                });
                queued_matter = queued_matter.saturating_add(cost);
                queued += 1;
            }
        }
        dist += 1;
    }
    queued
}

/// Computes exact train speed step (cells/s) for 1 tick (`1 / TICKS_PER_SECOND`)
/// given traction, grade, rolling drag, water drag, and braking target.
pub fn step_longitudinal_speed(
    vel: Fx,
    target_vel: Fx,
    live_locos: u32,
    mass_tons: u32,
    grade_sin: Fx,
    water_flooded: bool,
    emergency_brake: bool,
    tuning: &RailTuning,
) -> Fx {
    let dt = Fx::from_ratio(1, TICKS_PER_SECOND as i32);
    let m = i32::try_from(mass_tons.max(20)).unwrap_or(20_000);
    if emergency_brake {
        let decel = Fx::from_int(tuning.emergency_decel_cells_s2).mul(dt);
        return vel.sub(decel).max(Fx::ZERO);
    }
    // Gravity grade term: `g * sin(theta)` with g = 98 cells/s^2 (9.8 m/s^2).
    let grade_acc = Fx::from_int(98).mul(grade_sin).neg();
    let drag_milli = tuning.rolling_drag_permille as i32 + if water_flooded { 45 } else { 0 };
    let drag_acc = Fx::from_ratio(drag_milli, 1000).mul(Fx::from_int(98));

    let effective_target = if water_flooded {
        target_vel.mul(Fx::from_ratio(3, 10))
    } else {
        target_vel
    };

    if vel > effective_target || effective_target <= Fx::ZERO {
        let brake = Fx::from_int(tuning.brake_decel_cells_s2).add(drag_acc);
        let next = vel.sub(brake.mul(dt));
        return next.max(effective_target).max(Fx::ZERO);
    }

    // Tractive acceleration: `F / m` (kN / t = m/s^2 -> * 10 cells/s^2).
    let force_kn = i64::from(live_locos).saturating_mul(i64::from(tuning.loco_tractive_kn));
    let raw_acc = Fx::from_ratio((force_kn * 10).min(i64::from(i32::MAX)) as i32, m);
    let net_acc = raw_acc.add(grade_acc).sub(drag_acc);
    let next = vel.add(net_acc.mul(dt));
    if net_acc >= Fx::ZERO {
        next.min(effective_target).max(Fx::ZERO)
    } else {
        // Underpowered on steep grade: train slows rather than rolling backwards.
        next.max(Fx::ZERO)
    }
}

/// Helper: exact bogie arc span `(s_front, s_rear)` around a car's center `offset_s`.
pub fn car_bogie_offsets(offset_s: Fx, length_cells: i32, bogie_inset: i32) -> (Fx, Fx) {
    let half_span = bogie_arc_span(
        Fx::from_int((length_cells / 2 - bogie_inset).max(4)),
        None,
    );
    let front = offset_s.sub(half_span).max(Fx::ZERO);
    let rear = offset_s.add(half_span);
    (front, rear)
}

/// Deterministic lateral scatter angle/velocity on derailment, derived solely
/// from `(train_id, car_index, tick)` (zero RNG/floats!).
pub fn derail_impulse(
    forward: [Fx; 3],
    right: [Fx; 3],
    speed: Fx,
    scatter_speed: i32,
    train_id: u16,
    car_idx: usize,
) -> [Fx; 3] {
    let sign = if ((usize::from(train_id) + car_idx) & 1) == 0 {
        Fx::ONE
    } else {
        Fx::ONE.neg()
    };
    let lat = Fx::from_int(scatter_speed)
        .mul(Fx::from_ratio(1, 3))
        .mul(sign);
    let fwd_scale = speed.mul(Fx::from_ratio(7, 10));
    [
        forward[0].mul(fwd_scale).add(right[0].mul(lat)),
        Fx::from_int(12), // small upward hop on rail jump
        forward[2].mul(fwd_scale).add(right[2].mul(lat)),
    ]
}

/// Helper to align mounted building yaw cleanly with deck heading.
#[inline]
pub fn mounted_world_yaw(deck_head: i32, yaw_offset: i32) -> i32 {
    angle::norm(deck_head.wrapping_add(yaw_offset))
}

/// Shared deterministic multi-lane headroom check across every lane `0..lanes` (`P1-3`).
/// Returns `true` when `<= 25%` of sampled headroom voxels (`cy+4..cy+clear_check_h`, step 4,
/// stride 12 cells) are solid; used identically by `RailNetwork::add_track_line`, client replica
/// pre-validation, and the 3D UI `RailPlanner`.
pub fn check_track_headroom_clear(
    world_size: [u32; 3],
    tuning: &RailTuning,
    lut: &[ChordSample],
    total_len: Fx,
    lanes: u8,
    mut solid_at: impl FnMut(u32, u32, u32) -> bool,
) -> bool {
    let pitch = Fx::from_int(tuning.lane_pitch_cells);
    let clear_check_h = if lanes <= 1 {
        tuning.clearance_height_cells.min(36)
    } else {
        tuning.wide_clearance_height_cells.min(48)
    };
    let mut headroom_total = 0u32;
    let mut headroom_blocked = 0u32;
    let mut hs = Fx::ZERO;
    let h_step = Fx::from_int(12);
    while hs <= total_len {
        let cs = sample_lut(lut, total_len, hs);
        let cy = cs.pos[1].to_int_trunc();
        for lane in 0..lanes {
            let lat = lane_center_offset(lanes, 1, lane, pitch);
            let wx = cs.pos[0].add(cs.right[0].mul(lat)).to_int_trunc();
            let wz = cs.pos[2].add(cs.right[2].mul(lat)).to_int_trunc();
            if wx >= 0 && wz >= 0 && wx < world_size[0] as i32 && wz < world_size[2] as i32 {
                let mut y = cy + 4;
                let y_end = (cy + clear_check_h).min(world_size[1] as i32 - 1);
                while y < y_end {
                    headroom_total += 1;
                    if solid_at(wx as u32, y as u32, wz as u32) {
                        headroom_blocked += 1;
                    }
                    y += 4;
                }
            }
        }
        if hs == total_len {
            break;
        }
        hs = hs.add(h_step).min(total_len);
    }
    !(headroom_total > 0 && headroom_blocked * 4 > headroom_total)
}

/// Shared read-only `BuildRail` bounds, loop, turn radius, grade, and multi-lane headroom check
/// matching `RailNetwork::add_track_line` 1-to-1 (`P1-3`).
pub fn validate_track_geometry_and_headroom(
    world_size: [u32; 3],
    tuning: &RailTuning,
    waypoints: &[[i32; 3]],
    lanes: u8,
    solid_at: impl FnMut(u32, u32, u32) -> bool,
) -> Result<(Fx, Vec<ChordSample>), &'static str> {
    if lanes == 0 || lanes > tuning.max_lanes {
        return Err("invalid lane count");
    }
    if waypoints.len() < 2 {
        return Err("need at least 2 waypoints");
    }
    for &wp in waypoints {
        if wp[0] < 8
            || wp[1] < 4
            || wp[2] < 8
            || wp[0] >= world_size[0] as i32 - 8
            || wp[1] >= world_size[1] as i32 - 8
            || wp[2] >= world_size[2] as i32 - 8
        {
            return Err("waypoint out of world bounds");
        }
    }
    let wp_start = waypoints[0];
    let wp_end = *waypoints.last().unwrap();
    let dx = i64::from(wp_start[0] - wp_end[0]);
    let dy = i64::from(wp_start[1] - wp_end[1]);
    let dz = i64::from(wp_start[2] - wp_end[2]);
    if dx * dx + dy * dy + dz * dz <= 24 * 24 {
        return Err("zero-length loop edge");
    }
    let min_r = Fx::from_int(tuning.min_turn_radius(lanes));
    let curves =
        build_curves_from_waypoints(waypoints, min_r).ok_or("track turn radius too tight")?;
    if curves.is_empty() {
        return Err("degenerate track geometry");
    }
    let (total_len, lut) = bake_chain(&curves, Fx::from_int(CHORD_STEP_CELLS));
    if total_len < Fx::from_int(16) || lut.len() < 2 {
        return Err("track segment too short");
    }
    let max_grade = Fx::from_ratio(tuning.max_grade_permille as i32, 1000);
    if lut.iter().any(|s| s.tangent[1].abs() > max_grade) {
        return Err("track grade exceeds maximum slope");
    }
    if !check_track_headroom_clear(world_size, tuning, &lut, total_len, lanes, solid_at) {
        return Err("track headroom obstructed — excavate trench or tunnel first");
    }
    Ok((total_len, lut))
}

#[inline]
fn push_slice_col(out: &mut Vec<(i32, i32, bool)>, x: i32, z: i32, is_rail: bool) {
    if let Some(existing) = out.iter_mut().find(|c| c.0 == x && c.1 == z) {
        existing.2 |= is_rail;
    } else {
        out.push((x, z, is_rail));
    }
}

/// Emit a 6-connected Manhattan bridge from `from` (exclusive unless `from == to`) to `to`
/// (inclusive), guaranteeing zero diagonal disconnects or moiré holes on angled/curved bridges.
#[inline]
fn emit_manhattan_columns(
    from: (i32, i32),
    to: (i32, i32),
    is_rail: bool,
    out: &mut Vec<(i32, i32, bool)>,
) {
    let (mut mx, mut mz) = from;
    if mx == to.0 && mz == to.1 {
        push_slice_col(out, to.0, to.1, is_rail);
        return;
    }
    while mx != to.0 {
        mx += (to.0 - mx).signum();
        push_slice_col(out, mx, mz, is_rail);
    }
    while mz != to.1 {
        mz += (to.1 - mz).signum();
        push_slice_col(out, mx, mz, is_rail);
    }
}

/// Collect a 100% 6-connected solid bridge lane cross-section (`d_lat = -16..=16`), ordered
/// center-outward (`0, -1, +1, ..., -16, +16`) with Manhattan bridging to both the adjacent
/// lateral column and the prior longitudinal slice `prev_cs` (`P0-1` Ловушки Б, В).
fn collect_bridge_lane_slice(
    cs: ChordSample,
    prev_cs: Option<ChordSample>,
    lat_center: Fx,
    out: &mut Vec<(i32, i32, bool)>,
) {
    out.clear();
    let sample_xz = |s: ChordSample, lat: Fx| -> (i32, i32) {
        (
            s.pos[0].add(s.right[0].mul(lat)).to_int_trunc(),
            s.pos[2].add(s.right[2].mul(lat)).to_int_trunc(),
        )
    };
    let c0 = sample_xz(cs, lat_center);
    if let Some(pcs) = prev_cs {
        let p0 = sample_xz(pcs, lat_center);
        emit_manhattan_columns(p0, c0, false, out);
    } else {
        push_slice_col(out, c0.0, c0.1, false);
    }
    let mut prev_neg = c0;
    let mut prev_pos = c0;
    for k in 1..=16i32 {
        let is_rail = (k - 10).abs() <= 2;
        let lat_neg = lat_center.add(Fx::from_int(-k));
        let cur_neg = sample_xz(cs, lat_neg);
        emit_manhattan_columns(prev_neg, cur_neg, is_rail, out);
        if let Some(pcs) = prev_cs {
            let p_neg = sample_xz(pcs, lat_neg);
            emit_manhattan_columns(p_neg, cur_neg, is_rail, out);
        }
        prev_neg = cur_neg;

        let lat_pos = lat_center.add(Fx::from_int(k));
        let cur_pos = sample_xz(cs, lat_pos);
        emit_manhattan_columns(prev_pos, cur_pos, is_rail, out);
        if let Some(pcs) = prev_cs {
            let p_pos = sample_xz(pcs, lat_pos);
            emit_manhattan_columns(p_pos, cur_pos, is_rail, out);
        }
        prev_pos = cur_pos;
    }
}

/// Scan downward from `y_deck_bot - 1` skipping `AIR`, `rail_mat`, and `bed_mat` to find the
/// natural terrain support Y for a single bridge pier column `(x, z)` (`P0-1` Ловушка В).
#[inline]
fn pier_column_ground(
    world: &World,
    x: i32,
    z: i32,
    y_deck_bot: i32,
    rail_mat: u16,
    bed_mat: u16,
) -> i32 {
    let mut y = y_deck_bot - 1;
    if x <= 0 || z <= 0 || x >= world.nx as i32 || z >= world.nz as i32 {
        return y.max(1);
    }
    while y > 1 {
        let m = world.material(x as u32, y as u32, z as u32);
        if m == AIR || m == rail_mat || m == bed_mat {
            y -= 1;
        } else {
            break;
        }
    }
    y
}
