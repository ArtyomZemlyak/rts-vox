//! Bounded skirmish on the range's ordinary, fully damageable unit roster.
//! Commands never exchange slots, matter containers or projectile ownership.
use super::ai;
use super::*;
use fx::blob::{Blob, Scan};
use modding::{explosion::Delivery, range_battle::Tuning};

#[path = "range_symbiosis_control.rs"]
mod symbiosis_control;
#[path = "range_orders.rs"]
mod orders;
#[path = "range_razlom.rs"]
mod razlom;
#[path = "range_idle_aim.rs"]
mod idle_aim;

#[path = "range_commands.rs"]
pub mod commands;

#[cfg(test)]
#[path = "range_command_tests.rs"]
mod command_tests;

#[cfg(test)]
#[path = "range_walker_world_target_tests.rs"]
mod world_target_tests;

#[cfg(test)]
#[path = "range_pilot_tests.rs"]
mod pilot_tests;

#[cfg(test)]
#[path = "range_order_handler_tests.rs"]
mod order_handler_tests;

#[cfg(test)]
#[path = "range_artillery_tests.rs"]
mod artillery_tests;

#[cfg(test)]
#[path = "range_unit_felling_tests.rs"]
mod unit_felling_tests;

/// Weapon identity survives selection changes, flight and delayed wave work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Weapon {
    MachineGun = 0,
    Blast = 1,
    Kinetic = 2,
    Energy = 3,
    Annihilation = 4,
    Laser = 5,
    Canister = 6,
    Siege = 7,
    Nuclear = 8,
    Lightning = 9,
    Flame = 10,
}
impl Weapon {
    pub const COUNT: usize = 11;
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => Self::MachineGun,
            1 => Self::Blast,
            2 => Self::Kinetic,
            3 => Self::Energy,
            4 => Self::Annihilation,
            5 => Self::Laser,
            6 => Self::Canister,
            7 => Self::Siege,
            8 => Self::Nuclear,
            9 => Self::Lightning,
            10 => Self::Flame,
            _ => return None,
        })
    }
    fn ammo(delivery: Delivery) -> Self {
        if delivery == Delivery::Kinetic {
            Self::Kinetic
        } else {
            Self::Blast
        }
    }
    pub fn stream(self) -> bool {
        matches!(self, Self::MachineGun | Self::Flame)
    }
    pub fn energetic(self) -> bool {
        matches!(self, Self::Energy | Self::Annihilation)
    }
    pub fn bursts(self) -> bool {
        matches!(
            self,
            Self::Blast
                | Self::Energy
                | Self::Annihilation
                | Self::Canister
                | Self::Siege
                | Self::Nuclear
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Setup,
    Fighting,
    Victory,
    Defeat,
    Draw,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Auto,
    Hold,
    Move,
    /// A factory's persistent destination for subsequently produced units.
    Rally([i32; 2]),
    Attack(usize),
    Ground([i32; 3]),
    /// Dig the ball around this face into the unit's tank (ADR-672). The
    /// unit holds its fire, and the rules AI leaves the order alone.
    Dig([i32; 3]),
    /// Collect wreckage without drilling the ground.
    Reclaim([i32; 3]),
    /// Directly fabricate an existing allied construction site.
    Build(usize),
    /// Restore damaged cells of a living allied unit using the commander's matter.
    Repair(usize),
    /// Transfer charge to another allied electric tank.
    Support(usize),
    /// Persistent direct control; axes are -1, 0, 1. Uses ordinary hull physics.
    Pilot {
        throttle: i8,
        turn: i8,
        aim: [i32; 3],
        fire: bool,
    },
}
impl Order {
    pub fn point(self) -> Option<[i32; 3]> {
        match self {
            Self::Ground(p) | Self::Pilot { aim: p, .. } => Some(p),
            _ => None,
        }
    }
}
/// Opt-in observations of actual fire gates, never input to simulation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FireGate {
    NoTarget,
    Disabled,
    Hold,
    Approach,
    Reload,
    Aiming,
    Charging,
    WaveCapacity,
    RoundCapacity,
    SolidCapacity,
    NoMuzzle,
    Beam,
    Fired,
    BurstQueue,
}
impl FireGate {
    pub const COUNT: usize = 14;
    pub const NAMES: [&'static str; Self::COUNT] = [
        "no_target",
        "disabled",
        "hold",
        "approach",
        "reload",
        "aiming",
        "charging",
        "wave_capacity",
        "round_capacity",
        "solid_capacity",
        "no_muzzle",
        "beam_path",
        "fired",
        "burst_queue",
    ];
}
fn record_gate(trace: &mut Option<Vec<FireGate>>, id: usize, gate: FireGate) {
    if let Some(trace) = trace {
        trace[id] = gate;
    }
}
/// Read-only progress of each canonical wave; heap pops are not contact counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveProgress {
    pub weapon: Weapon,
    pub at: [i32; 3],
    pub capturing: bool,
    pub frontier_finished: bool,
    pub heap_examined: usize,
    pub pending: usize,
    pub queued_continuations: usize,
    pub contact_cursor: usize,
    pub body_cursor: usize,
    pub energy_mj: u64,
}
#[derive(Clone, Copy)]
pub struct Actor {
    pub turret: crate::turret::Traverse,
    pub elevation: crate::turret::Traverse,
    pub order: Order,
    pub target: Option<usize>,
    next: u32,
    charge: Option<u32>,
    // Also the deployment deadline while a crawler has an active Dig order.
    pub(super) pursuit: u32,
    burst: u32,
    pub fired: u32,
    /// None selects ammunition by target; explicit choices belong to this actor.
    pub weapon: Option<Weapon>,
}
// Only geometry/readiness are frozen in the unit pass. Trajectories are built
// after admission, so a saturated pool does not repeatedly construct pellets.
struct ProjectileLaunch {
    owner: usize,
    kind: RangeUnitKind,
    weapon: Weapon,
    point: [i32; 3],
    range: i32,
    angle: i32,
    shell: bool,
    count: usize,
    muzzles: Vec<[Fx; 3]>,
    artillery_velocity: Option<[Fx; 3]>,
    ready: u32,
}
// Only the flight record uses this bit. A round launched before a
// capture can share a physical shooter with a later, opposing round.
// Ordinary saves retain the original byte sequence and record length.
const ROUND_SWITCHED: u8 = 1 << 7;
const _: () = assert!(Weapon::COUNT <= ROUND_SWITCHED as usize);

#[derive(Clone, Copy)]
pub struct Round {
    pub owner: usize,
    // Parity of ownership changes since launch. Kept with the projectile
    // through ricochets, admission deferrals and published frame copies.
    pub(super) switched: bool,
    pub weapon: Weapon,
    pub pos: [Fx; 3],
    pub previous: [Fx; 3],
    velocity: [Fx; 3],
    distance: Fx,
}
impl Round {
    /// Historical faction of this shot. The owner slot remains authoritative
    /// for muzzle identity, collision exclusions and camera tracking.
    pub fn fired_by_allied(&self, world: &BlastRange) -> bool {
        world.allied(self.owner) ^ self.switched
    }

    /// A high-explosive shell: its impact starts a wave, and waves are
    /// bounded with the shells still in flight.
    fn bursts(&self) -> bool {
        self.weapon.bursts()
    }
}
pub struct Burst {
    weapon: Weapon,
    wave: Explosion,
    energy: u64,
    /// The side that fired it (`allied`), for the per-side half of the
    /// wave ceiling (ADR-649). `None` only for a wave restored from a
    /// snapshot older than version 60: it counts against the whole
    /// ceiling and against neither half.
    pub(super) side: Option<bool>,
}
#[path = "range_fire_lane.rs"]
mod fire_lane;
#[path = "range_shot_log.rs"]
mod shot_log;
pub use shot_log::{Forecast, ShotLink};
pub(super) use shot_log::ShotLog;
#[path = "range_wave_energy.rs"]
mod energy;
/// Divide a phase quota without losing its remainder. `turn` is the offset
/// in the tick's rotated service order, not an index into reordered state.
#[derive(Clone, Copy)]
pub struct Impact {
    pub at: [i32; 3],
    /// Last free sweep sample, for presentation on the incident side.
    /// Transient event only: not part of snapshots or authoritative hashes.
    pub from: [i32; 3],
    pub weapon: Weapon,
}
/// Observed in the serial launch / first-contact path, never inferred from nearby
/// units. A kinetic ricochet can produce another Contact on a later tick. Beam
/// damage, penetration, blast propagation and kill credit are separate concepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShotAudit {
    Launch {
        owner: usize,
        weapon: Weapon,
        target: Option<usize>,
        point: [i32; 3],
        count: usize,
        first_ticket: u64,
        kind: RangeUnitKind,
        order: Order,
        autonomous: bool,
        mobile_guard: bool,
        fired_allied: bool,
        target_side: Option<bool>,
    },
    Contact {
        owner: usize,
        weapon: Weapon,
        fired_allied: bool,
        at: [i32; 3],
        receiver: ContactReceiver,
        owner_now: bool,
        lock_now: Option<usize>,
        alive_now: Option<bool>,
        link: Option<ShotLink>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactReceiver {
    Terrain,
    Shield(usize),
    Body { id: usize, allied: bool },
}

pub struct Battle {
    pub phase: Phase,
    pub actors: Vec<Actor>,
    pub rounds: Vec<Round>,
    waves: Vec<Burst>,
    pub impacts: Vec<Impact>,
    pub traces: Vec<weapons::Trace>,
    pub flame_traces: Vec<weapons::Trace>,
    pub lasers: Vec<weapons::Trace>,
    pub walker_lasers: Vec<weapons::Trace>,
    pub razlom_lasers: Vec<weapons::WaveTrace>,
    pub lightning: Vec<weapons::Trace>,
    pub laser_config: ExplosionConfig,
    pub tuning: std::sync::Arc<Tuning>,
    pub shell_config: ExplosionConfig,
    /// The tank's armour-piercing round (ADR-456).
    pub kinetic_config: ExplosionConfig,
    pub(super) bullet_config: ExplosionConfig,
    pub(super) flame_config: ExplosionConfig,
    pub canister_config: ExplosionConfig,
    pub siege_config: ExplosionConfig,
    pub nuclear_config: ExplosionConfig,
    pub energy_config: ExplosionConfig,
    pub anni_config: ExplosionConfig,
    pub(super) ai: ai::Controller,
    /// Both teams use the same deterministic decision clock in spectator mode.
    pub autonomous: bool,
    // Derived diagnostics: absent in hashes/snapshots, never read by combat.
    pub(super) fire_trace: Option<Vec<FireGate>>,
    pub(super) shot_audit: Option<Box<ShotLog>>,
    ai_trace: Option<Box<crate::battle_ai_ml::trace::DecisionFrame>>,
    command_capture: Option<Box<commands::Capture>>,
    // Transient phase handoff; the command owner retains the authoritative
    // receipt and re-arms this buffer when restoring its pending checkpoint.
    plan_execution: Option<Box<commands::runtime::PlanExecution>>,
    pub(crate) ai_step: Option<Box<commands::runtime::AiStep>>,
    /// Waves the last tick's ceilings held back: capturing, advancing
    /// (ADR-681). A diagnostic, absent in hashes and snapshots.
    pub wave_held: [usize; 2],
    /// Diagnostic `[max_wave_age_ticks, max_kinetic_age_ticks, felling_backlog_ticks]`
    /// (ADR-913); absent in hashes and snapshots.
    pub backlog_ages: [u32; 3],
    wave_ages: Vec<u32>,
    /// Derived cross-tick cache of target core aim cells; absent in hashes and snapshots.
    cached_target_aims: Vec<Option<CachedTargetAim>>,
    /// Client read-replica command outbox; absent in hashes and snapshots.
    pub(super) client_outbox: Option<Vec<commands::Command>>,
    // Publication bookkeeping only. None of these fields are saved or hashed.
    pub(super) rail_receipts: rail::RailReceipts,
    pub(super) rail_failure: Option<(u64, RangeUnitKind, &'static str)>,
    pub(super) pending_rail_sites: Vec<rail::PendingSite>,
    /// Published wave progress on a client read-replica; absent in hashes and snapshots.
    pub(super) published_wave_progress: Option<Vec<WaveProgress>>,
    /// Monotonic counter bumped on accepted player commands; absent in hashes and snapshots.
    pub ui_command_epoch: u64,
}
pub(super) fn attack_range(
    tuning: &Tuning,
    kind: RangeUnitKind,
    weapon: Weapon,
    machine_gun: i32,
) -> i32 {
    if kind == RangeUnitKind::Artillery && weapon == Weapon::Blast {
        return tuning.artillery_range;
    }
    match weapon {
        Weapon::Blast => tuning.tank_range,
        Weapon::Kinetic => tuning.kinetic_range,
        Weapon::Energy => tuning.energy_range,
        Weapon::Annihilation => tuning.anni_range,
        Weapon::MachineGun => machine_gun,
        Weapon::Canister => tuning.canister.range,
        Weapon::Siege => tuning.siege.range,
        Weapon::Nuclear => tuning.nuclear.range,
        Weapon::Laser => motion::spider_tuning().laser.range,
        Weapon::Lightning => lightning_tuning().range,
        Weapon::Flame => flame_tuning().range,
    }
}

fn flame_tuning() -> &'static modding::range_weapon::Stream {
    static TUNING: std::sync::OnceLock<modding::range_weapon::Stream> = std::sync::OnceLock::new();
    TUNING.get_or_init(|| {
        modding::range_weapon::Tuning::from_ron(include_str!("../../../data/range-weapons.ron"))
            .expect("range weapon tuning")
            .flame
    })
}

fn lightning_tuning() -> &'static modding::range_weapon::Stream {
    static TUNING: std::sync::OnceLock<modding::range_weapon::Stream> = std::sync::OnceLock::new();
    TUNING.get_or_init(|| {
        modding::range_weapon::Tuning::from_ron(include_str!("../../../data/range-weapons.ron"))
            .expect("range weapon tuning")
            .lightning
            .expect("stock lightning tuning")
    })
}
fn supported_lightning(helpers: u32) -> modding::range_weapon::Stream {
    let mut stream = lightning_tuning().clone();
    let factor = 1 + helpers.min(4);
    stream.range = stream.range.saturating_mul(factor as i32);
    stream.work = stream.work.saturating_mul(factor);
    stream.heat = stream.heat.saturating_mul(factor);
    stream.fracture_j = stream.fracture_j.saturating_mul(factor);
    stream.reload_ticks = (stream.reload_ticks / factor).max(1);
    stream
}

fn loft(t: &Tuning, weapon: Weapon) -> i32 {
    match weapon {
        Weapon::Canister => t.canister.flight_time_milli,
        Weapon::Siege => t.siege.flight_time_milli,
        Weapon::Nuclear => t.nuclear.flight_time_milli,
        _ => 1000,
    }
}

/// One loadout rule for combat, presentation and controller observations.
pub(super) fn effective_weapon(
    kind: RangeUnitKind,
    explicit: Option<Weapon>,
    ground: bool,
    target: Option<RangeUnitKind>,
    tuning: &Tuning,
) -> Option<Weapon> {
    if kind == RangeUnitKind::NuclearSilo {
        return Some(Weapon::Nuclear);
    }
    if matches!(kind, RangeUnitKind::Meridian | RangeUnitKind::EclipseT1) {
        return Some(Weapon::Kinetic);
    }
    if kind == RangeUnitKind::BehemothT3 {
        return Some(Weapon::Siege);
    }
    if kind == RangeUnitKind::NimbusT4 {
        return Some(Weapon::Annihilation);
    }
    if kind == RangeUnitKind::Fumarole {
        return Some(Weapon::Blast);
    }
    if matches!(kind, RangeUnitKind::Commander | RangeUnitKind::Iris | RangeUnitKind::AegisVortexT1) {
        return Some(Weapon::Energy);
    }
    if matches!(
        kind,
        RangeUnitKind::Base
            | RangeUnitKind::PowerPlantT1
            | RangeUnitKind::PowerPlantT2
            | RangeUnitKind::PryahaT4
            | RangeUnitKind::KupelT4
            | RangeUnitKind::PowerPlantT3
            | RangeUnitKind::Crawler
            | RangeUnitKind::GrebenStorage
            | RangeUnitKind::KilFactoryT1
            | RangeUnitKind::KilFactoryT2
            | RangeUnitKind::KilFactoryT3
            | RangeUnitKind::KilFactoryT4
            | RangeUnitKind::SkobaDrone
            | RangeUnitKind::RailLoco
            | RangeUnitKind::RailWagon
            | RangeUnitKind::RailDeck
            | RangeUnitKind::RailBorer
            | RangeUnitKind::RailLoader
            | RangeUnitKind::RailDepot
            | RangeUnitKind::RailFieldFactory
    ) {
        return None;
    }
    if kind == RangeUnitKind::Walker04 || kind == RangeUnitKind::RazlomT3 {
        return Some(Weapon::Laser);
    }
    if kind == RangeUnitKind::LightningTank {
        return Some(Weapon::Lightning);
    }
    if kind == RangeUnitKind::EidolonTank {
        return Some(Weapon::Kinetic);
    }
    if kind == RangeUnitKind::Spider {
        return Some(Weapon::Laser);
    }
    if kind == RangeUnitKind::Strider {
        return Some(Weapon::MachineGun);
    }
    if kind == RangeUnitKind::ArtilleryTurretT3 {
        return Some(Weapon::Siege);
    }
    if kind.canister() {
        return Some(Weapon::Canister);
    }
    if kind == RangeUnitKind::Artillery {
        return Some(explicit.unwrap_or(Weapon::Blast));
    }
    if kind == RangeUnitKind::TurretT1 {
        return Some(Weapon::Kinetic);
    }
    if kind == RangeUnitKind::TurretT2 {
        return Some(Weapon::Energy);
    }
    let ammo = tuning.tank_ammo;
    Some(explicit.unwrap_or_else(|| {
        Weapon::ammo(match (ground, target) {
            (true, _) | (_, None) => ammo.ground,
            (
                _,
                Some(
                    RangeUnitKind::Tank
                    | RangeUnitKind::Meridian
                    | RangeUnitKind::Iris
                    | RangeUnitKind::Fumarole
                    | RangeUnitKind::EclipseT1
                    | RangeUnitKind::AegisVortexT1
                    | RangeUnitKind::BehemothT3
                    | RangeUnitKind::NimbusT4
                    | RangeUnitKind::EidolonTank
                    | RangeUnitKind::LightningTank
                    | RangeUnitKind::Artillery
                    | RangeUnitKind::ArtilleryT2
                    | RangeUnitKind::Commander
                    | RangeUnitKind::Spider
                    | RangeUnitKind::Walker04
                    | RangeUnitKind::RazlomT3
                    | RangeUnitKind::TurretT1
                    | RangeUnitKind::TurretT2
                    | RangeUnitKind::ArtilleryTurretT3
                    | RangeUnitKind::NuclearSilo
                    | RangeUnitKind::Base,
                ),
            ) => ammo.tank,
            _ => ammo.strider,
        })
    }))
}

impl Actor {
    /// A fresh actor for a unit: automatic order, the kind's stock gun.
    /// A produced unit gets the same (ADR-675).
    pub(super) fn of(u: &RangeUnit) -> Self {
        Actor {
            turret: crate::turret::Traverse::new(u.motion.drive.head),
            order: if u.kind == RangeUnitKind::NuclearSilo {
                Order::Hold
            } else {
                Order::Auto
            },
            target: None,
            next: 0,
            charge: None,
            pursuit: 0,
            burst: 0,
            elevation: crate::turret::Traverse::new(0),
            fired: 0,
            weapon: match u.kind {
                RangeUnitKind::ArtilleryTurretT3 => Some(Weapon::Siege),
                RangeUnitKind::NuclearSilo => Some(Weapon::Nuclear),
                RangeUnitKind::Tank => Some(Weapon::Kinetic),
                RangeUnitKind::Artillery => Some(Weapon::Blast),
                RangeUnitKind::ArtilleryT2 | RangeUnitKind::ArtilleryTurretT2 => {
                    Some(Weapon::Canister)
                }
                _ => None,
            },
        }
    }
}

enum WaveProgressIter<'a> {
    Live(std::slice::Iter<'a, Burst>),
    Published(std::slice::Iter<'a, WaveProgress>),
}
impl Iterator for WaveProgressIter<'_> {
    type Item = WaveProgress;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Live(it) => it.next().map(|w| WaveProgress {
                weapon: w.weapon,
                at: w.wave.at,
                capturing: w.wave.capturing(),
                frontier_finished: w.wave.wave.finished(),
                heap_examined: w.wave.wave.examined,
                pending: w.wave.pending.len(),
                queued_continuations: w.wave.contact_resumes.len(),
                contact_cursor: w.wave.contact_cursor,
                body_cursor: w.wave.body_cursor,
                energy_mj: w.energy,
            }),
            Self::Published(it) => it.next().copied(),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Live(it) => it.size_hint(),
            Self::Published(it) => it.size_hint(),
        }
    }
}
impl ExactSizeIterator for WaveProgressIter<'_> {}

impl Battle {
    pub(crate) fn reload_until(&self, id: usize) -> Option<u32> {
        self.actors.get(id).map(|actor| actor.next)
    }

    pub(crate) fn active_discharge(&self, id: usize) -> bool {
        self.actors
            .get(id)
            .is_some_and(|actor| actor.charge.is_some() || actor.burst > 0)
    }

    /// A blast wave of the shell at `at` over the present roster. Tests
    /// of a roster growing under a live wave (ADR-675).
    #[cfg(test)]
    pub(crate) fn push_test_wave(&mut self, units: &[RangeUnit], at: [i32; 3]) {
        self.waves.push(Burst {
            side: None,
            weapon: Weapon::Blast,
            wave: Explosion::begin(at, &self.shell_config, units),
            energy: u64::from(self.shell_config.material_energy_j) * 1000,
        });
    }
    /// The shell's capture budget per tick; not in the snapshot.
    #[cfg(test)]
    pub(crate) fn set_test_capture(&mut self, capture: usize) {
        self.shell_config.capture_cells_per_tick = capture;
    }
    /// Each live wave's roster: the units it began with.
    #[cfg(test)]
    pub(crate) fn wave_rosters(&self, units: usize) -> Vec<usize> {
        self.waves.iter().map(|w| w.wave.roster(units)).collect()
    }
    /// Append a produced unit's actor, and its fire trace when tracing.
    pub(super) fn push_actor(&mut self, u: &RangeUnit) {
        self.actors.push(Actor::of(u));
        self.cached_target_aims.push(None);
        if let Some(trace) = self.fire_trace.as_mut() {
            trace.push(FireGate::NoTarget);
        }
    }
    pub fn new(units: &[RangeUnit], resistance: u32) -> Self {
        let tuning = std::sync::Arc::new(
            Tuning::from_ron(include_str!("../../../data/range-battle.ron"))
                .expect("battle tuning"),
        );
        let mut shell_config =
            ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron")).unwrap();
        shell_config = shell_config.at_power(tuning.tank_power_milli);
        shell_config.unit_ablation_resistance = resistance;
        // The same tank's power drives either round.
        let mut kinetic_config =
            ExplosionConfig::from_ron(include_str!("../../../data/kinetic-shell.ron")).unwrap();
        kinetic_config = kinetic_config.at_power(tuning.tank_power_milli);
        kinetic_config.unit_ablation_resistance = resistance;
        let mut bullet_config =
            ExplosionConfig::from_ron(include_str!("../../../data/machine-gun.ron")).unwrap();
        bullet_config.unit_ablation_resistance = resistance;
        let mut flame_config =
            ExplosionConfig::from_ron(include_str!("../../../data/flamethrower.ron")).unwrap();
        flame_config.unit_ablation_resistance = resistance;
        let energetic = |text| {
            ExplosionConfig::from_ron(text)
                .expect("energy weapon tuning")
                .at_power(tuning.tank_power_milli)
        };
        let energy_config = energetic(include_str!("../../../data/energy-cannon.ron"));
        let anni_config = energetic(include_str!("../../../data/anni-cannon.ron"));
        let mut canister_config = energetic(include_str!("../../../data/canister-shell.ron"));
        canister_config.unit_ablation_resistance = resistance;
        let mut siege_config = energetic(include_str!("../../../data/siege-shell.ron"));
        siege_config.unit_ablation_resistance = resistance;
        let nuclear_config = energetic(include_str!("../../../data/nuclear-warhead.ron"));
        Self {
            phase: Phase::Setup,
            actors: units.iter().map(Actor::of).collect(),
            rounds: Vec::new(),
            waves: Vec::new(),
            impacts: Vec::new(),
            traces: Vec::new(),
            flame_traces: Vec::new(),
            lasers: Vec::new(),
            walker_lasers: Vec::new(),
            razlom_lasers: Vec::new(),
            lightning: Vec::new(),
            laser_config: ExplosionConfig::from_ron(include_str!("../../../data/laser.ron"))
                .expect("laser"),
            tuning,
            shell_config,
            kinetic_config,
            bullet_config,
            flame_config,
            canister_config,
            siege_config,
            nuclear_config,
            energy_config,
            anni_config,
            ai: ai::Controller::new(),
            autonomous: false,
            ai_trace: None,
            fire_trace: None,
            shot_audit: None,
            command_capture: None,
            plan_execution: None,
            ai_step: None,
            wave_held: [0; 2],
            backlog_ages: [0; 3],
            wave_ages: Vec::new(),
            cached_target_aims: Vec::new(),
            client_outbox: None,
            rail_receipts: rail::RailReceipts::default(),
            rail_failure: None,
            pending_rail_sites: Vec::new(),
            published_wave_progress: None,
            ui_command_epoch: 0,
        }
    }
    /// Local telemetry only. Re-enable after restoring a checkpoint.
    pub fn trace_shots(&mut self, enabled: bool) {
        self.shot_audit = enabled.then(Box::<ShotLog>::default);
    }
    pub fn shot_events(&self) -> &[ShotAudit] {
        self.shot_audit.as_ref().map_or(&[], |log| log.events.as_slice())
    }
    pub fn trace_fire(&mut self, enabled: bool) {
        self.fire_trace = enabled.then(|| vec![FireGate::NoTarget; self.actors.len()]);
    }
    pub fn fire_gate(&self, id: usize) -> Option<FireGate> {
        if self.phase != Phase::Fighting {
            return None;
        }
        self.fire_trace.as_ref()?.get(id).copied()
    }
    pub fn wave_progress(&self) -> impl ExactSizeIterator<Item = WaveProgress> + '_ {
        if let Some(published) = &self.published_wave_progress {
            WaveProgressIter::Published(published.iter())
        } else {
            WaveProgressIter::Live(self.waves.iter())
        }
    }
    /// Layout validation has already checked compatibility with each unit kind.
    pub(super) fn apply_loadouts(&mut self, defs: &[modding::range::RangeUnitDef]) {
        use modding::range::RangeLoadout;
        for (actor, def) in self.actors.iter_mut().zip(defs) {
            if let Some(weapon) = def.weapon {
                actor.weapon = Some(match weapon {
                    RangeLoadout::Blast => Weapon::Blast,
                    RangeLoadout::Kinetic => Weapon::Kinetic,
                    RangeLoadout::Energy => Weapon::Energy,
                    RangeLoadout::Annihilation => Weapon::Annihilation,
                    RangeLoadout::Flame => Weapon::Flame,
                });
            }
        }
    }
    pub fn config(&self, weapon: Weapon) -> &ExplosionConfig {
        match weapon {
            Weapon::Blast => &self.shell_config,
            Weapon::Kinetic => &self.kinetic_config,
            Weapon::Canister => &self.canister_config,
            Weapon::Siege => &self.siege_config,
            Weapon::Nuclear => &self.nuclear_config,
            Weapon::Energy => &self.energy_config,
            Weapon::Annihilation => &self.anni_config,
            Weapon::MachineGun => &self.bullet_config,
            Weapon::Flame => &self.flame_config,
            Weapon::Laser | Weapon::Lightning => &self.laser_config,
        }
    }
    fn material_energy_mj(&self, weapon: Weapon) -> u64 {
        if weapon == Weapon::Nuclear {
            self.tuning.nuclear.material_energy_j * 1000
        } else {
            u64::from(self.config(weapon).material_energy_j) * 1000
        }
    }
    pub(super) fn shot_config(&self, weapon: Weapon, kind: RangeUnitKind) -> ExplosionConfig {
        let mut config = *self.config(weapon);
        if kind == RangeUnitKind::EidolonTank && weapon == Weapon::Kinetic {
            config = config.at_power(500);
        }
        if kind == RangeUnitKind::TurretT2 && weapon == Weapon::Energy {
            config.energy = (u64::from(config.energy)
                * u64::from(self.tuning.turret_t2_power_milli)
                / 1000) as u32;
        }
        config
    }
    /// Read-only diagnostic counts: capturing resistance, applying pressure.
    pub fn wave_counts(&self) -> [usize; 2] {
        if let Some(published) = &self.published_wave_progress {
            let capturing = published.iter().filter(|w| w.capturing).count();
            return [capturing, published.len() - capturing];
        }
        let capturing = self.waves.iter().filter(|w| w.wave.capturing()).count();
        [capturing, self.waves.len() - capturing]
    }
    /// Whether a live wave knows its side (ADR-649): snapshot version 60.
    pub(super) fn has_wave_sides(&self) -> bool {
        self.waves.iter().any(|w| w.side.is_some())
    }
    pub(super) fn save_wave_sides(&self, b: &mut Blob) {
        for w in &self.waves {
            b.u8(match w.side {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            });
        }
    }
    pub(super) fn load_wave_sides(&mut self, s: &mut Scan) -> Option<()> {
        for w in &mut self.waves {
            w.side = match s.u8() {
                0 => None,
                1 => Some(true),
                2 => Some(false),
                _ => return None,
            };
        }
        s.ok().then_some(())
    }
    /// Field boxes of the live waves, in storage order.
    pub(super) fn domains(&self) -> impl Iterator<Item = ([i32; 3], [i32; 3])> + '_ {
        self.waves.iter().map(|w| w.wave.domain())
    }
    pub(super) fn nuclear_domains(&self) -> impl Iterator<Item = ([i32; 3], [i32; 3])> + '_ {
        self.waves
            .iter()
            .filter(|w| w.weapon == Weapon::Nuclear)
            .map(|w| w.wave.domain())
    }
    pub(super) fn save_wave_contacts(&self, b: &mut Blob) {
        for burst in &self.waves {
            burst.wave.save_contacts(b);
        }
    }
    pub(super) fn has_contact_resumes(&self) -> bool {
        self.waves
            .iter()
            .any(|w| !w.wave.contact_resumes.is_empty())
    }
    pub(super) fn save_contact_resumes(&self, b: &mut Blob) {
        for w in &self.waves {
            w.wave.save_resumes(b);
        }
    }
    pub(super) fn load_contact_resumes(&mut self, s: &mut Scan, units: &[RangeUnit]) -> Option<()> {
        for w in &mut self.waves {
            w.wave.load_resumes(s, units)?;
        }
        Some(())
    }
    #[cfg(test)]
    pub(super) fn load_wave_contacts(&mut self, s: &mut Scan, units: &[RangeUnit]) -> Option<()> {
        self.load_wave_contacts_deferred(s, units, false)
    }
    pub(super) fn load_wave_contacts_deferred(
        &mut self,
        s: &mut Scan,
        units: &[RangeUnit],
        defer: bool,
    ) -> Option<()> {
        for burst in &mut self.waves {
            let n = burst.wave.roster(units.len());
            burst.wave.load_contacts(s, &units[..n], defer)?;
        }
        Some(())
    }
    pub(super) fn save_laser_tracking(&self, b: &mut Blob) {
        for a in &self.actors {
            a.elevation.save(b);
        }
        for w in &self.waves {
            for p in &w.wave.turret_pitches {
                b.i32(*p);
            }
        }
    }
    pub(super) fn load_laser_tracking(&mut self, s: &mut Scan, units: &[RangeUnit]) -> Option<()> {
        let tuning = motion::spider_tuning();
        for (a, u) in self.actors.iter_mut().zip(units) {
            let limits = crate::turret::Limits::of(
                tuning
                    .laser_tracking
                    .filter(|_| u.kind == RangeUnitKind::Spider)
                    .map_or(
                        modding::turret::Turret::from_ron(include_str!("../../../data/turret.ron"))
                            .expect("turret tuning"),
                        |t| t.elevation,
                    ),
                crate::TICKS_PER_SECOND,
            );
            a.elevation = crate::turret::Traverse::load(s, limits)?;
            if (!artillery::elevates(u.kind) && a.elevation != crate::turret::Traverse::new(0))
                || (artillery::elevates(u.kind)
                    && fx::angle::diff(a.elevation.angle, 0) != u.turret_pitch)
            {
                return None;
            }
        }
        for w in &mut self.waves {
            for (p, u) in w.wave.turret_pitches.iter_mut().zip(units) {
                *p = s.i32();
                if !artillery::valid_pitch(*p, u.kind) {
                    return None;
                }
            }
            w.wave.validate_contacts(units)?;
        }
        s.ok().then_some(())
    }
    pub(super) fn save(&self, b: &mut Blob) {
        b.u8(match self.phase {
            Phase::Setup => 0,
            Phase::Fighting => 1,
            Phase::Victory => 2,
            Phase::Defeat => 3,
            Phase::Draw => 4,
        });
        for a in &self.actors {
            a.turret.save(b);
            match a.order {
                Order::Auto => b.u8(0),
                Order::Hold => b.u8(1),
                Order::Move => b.u8(2),
                Order::Rally(p) => { b.u8(11); for v in p { b.i32(v); } }
                Order::Attack(i) => {
                    b.u8(3);
                    b.usize(i);
                }
                Order::Ground(p) => {
                    b.u8(4);
                    for v in p {
                        b.i32(v);
                    }
                }
                Order::Dig(p) => {
                    b.u8(5);
                    for v in p {
                        b.i32(v);
                    }
                }
                Order::Reclaim(p) => {
                    b.u8(7);
                    for v in p {
                        b.i32(v);
                    }
                }
                Order::Build(site) => {
                    b.u8(9);
                    b.usize(site);
                }
                Order::Repair(target) => {
                    b.u8(10);
                    b.usize(target);
                }
                Order::Support(id) => {
                    b.u8(8);
                    b.usize(id);
                }
                Order::Pilot {
                    throttle,
                    turn,
                    aim,
                    fire,
                } => {
                    b.u8(6);
                    b.u8((throttle + 1) as u8);
                    b.u8((turn + 1) as u8);
                    for v in aim {
                        b.i32(v);
                    }
                    b.bool(fire);
                }
            }
            b.usize(a.target.unwrap_or(usize::MAX));
            b.u32(a.next);
            b.u32(a.charge.unwrap_or(u32::MAX));
            b.u32(a.pursuit);
            b.u32(a.burst);
            b.u32(a.fired);
        }
        b.usize(self.rounds.len());
        for r in &self.rounds {
            b.usize(r.owner);
            // Earlier snapshots wrote a bool here: 0 and 1 keep their
            // meaning, 2 is the armour-piercing round (ADR-456).
            b.u8(r.weapon as u8 | if r.switched { ROUND_SWITCHED } else { 0 });
            for v in r.pos.into_iter().chain(r.velocity) {
                b.fx(v);
            }
            b.fx(r.distance);
        }
        b.usize(self.waves.len());
        for w in &self.waves {
            b.u8(w.weapon as u8);
            b.u64(w.energy);
            w.wave.save(b);
        }
        self.ai.save(b);
    }
    pub(super) fn load(
        &mut self,
        s: &mut Scan,
        units: &[RangeUnit],
        size: [u32; 3],
        limits: crate::turret::Limits,
        migration: (u32, u32, &[bool], usize),
    ) -> Option<()> {
        self.cached_target_aims.clear();
        let (version, tick, allied, authored) = migration;
        self.phase = match s.u8() {
            0 => Phase::Setup,
            1 => Phase::Fighting,
            2 => Phase::Victory,
            3 => Phase::Defeat,
            4 => Phase::Draw,
            _ => return None,
        };
        for (id, a) in self.actors.iter_mut().enumerate() {
            a.turret = crate::turret::Traverse::load(s, limits)?;
            a.order = match s.u8() {
                0 => Order::Auto,
                1 => Order::Hold,
                2 => Order::Move,
                // The colony owner and the reachable disc are verified in
                // restore_colony after loading the complete scenario.
                11 if matches!(units[id].kind, RangeUnitKind::Base | RangeUnitKind::KilFactoryT1 | RangeUnitKind::KilFactoryT2 | RangeUnitKind::KilFactoryT3 | RangeUnitKind::KilFactoryT4) => {
                    let p = [s.i32(), s.i32()];
                    if p[0] < 40 || p[1] < 40 || p[0] >= size[0] as i32 - 40 || p[1] >= size[2] as i32 - 40 { return None; }
                    Order::Rally(p)
                }
                3 => {
                    let i = s.usize();
                    if i >= units.len() {
                        return None;
                    }
                    Order::Attack(i)
                }
                4 => {
                    let p = std::array::from_fn(|_| s.i32());
                    if (0..3).any(|k| p[k] < 0 || p[k] >= size[k] as i32) {
                        return None;
                    }
                    Order::Ground(p)
                }
                // Only a layout with an economy digs; its snapshots are 62.
                5 if version >= 62 => {
                    let p = std::array::from_fn(|_| s.i32());
                    if (0..3).any(|k| p[k] < 0 || p[k] >= size[k] as i32) {
                        return None;
                    }
                    Order::Dig(p)
                }
                7 if version >= 62 => {
                    let p = std::array::from_fn(|_| s.i32());
                    if (0..3).any(|k| p[k] < 0 || p[k] >= size[k] as i32) {
                        return None;
                    }
                    Order::Reclaim(p)
                }
                8 => {
                    let target = s.usize();
                    if target >= units.len()
                        || target == id
                        || units[id].kind != RangeUnitKind::LightningTank
                        || units[target].kind != RangeUnitKind::LightningTank
                        || allied[id] != allied[target]
                    {
                        return None;
                    }
                    Order::Support(target)
                }
                9 if version >= 65 && matches!(units[id].kind, RangeUnitKind::Commander | RangeUnitKind::SkobaDrone) => {
                    let site = s.usize();
                    if site >= modding::range::MAX_RANGE_UNITS {
                        return None;
                    }
                    Order::Build(site)
                }
                10 if version >= 62 && units[id].kind == RangeUnitKind::Commander => {
                    let target = s.usize();
                    if target >= units.len() || target == id || allied[target] != allied[id] {
                        return None;
                    }
                    Order::Repair(target)
                }
                6 => {
                    let throttle = s.u8();
                    let turn = s.u8();
                    let aim = std::array::from_fn(|_| s.i32());
                    let fire = s.bool();
                    if throttle > 2
                        || turn > 2
                        || (0..3).any(|k| aim[k] < 0 || aim[k] >= size[k] as i32)
                    {
                        return None;
                    }
                    Order::Pilot {
                        throttle: throttle as i8 - 1,
                        turn: turn as i8 - 1,
                        aim,
                        fire,
                    }
                }
                _ => return None,
            };
            let i = s.usize();
            if i != usize::MAX && i >= units.len() {
                return None;
            }
            a.target = (i != usize::MAX).then_some(i);
            a.next = s.u32();
            let t = s.u32();
            a.charge = (t != u32::MAX).then_some(t);
            a.pursuit = s.u32();
            a.burst = s.u32();
            a.fired = s.u32();
            if a.burst > 300 {
                return None;
            }
        }
        let n = s.usize();
        // Admission limits differ for autonomous battles; its flag follows
        // this section in the snapshot. Bound allocation by encoded bytes.
        if n > s.left() / 65 {
            return None;
        }
        for _ in 0..n {
            let owner = s.usize();
            let code = s.u8();
            let switched = code & ROUND_SWITCHED != 0;
            // The host checks the capture mode, current side and chassis
            // after restoring the complete roster and its colony.
            let weapon = Weapon::from_code(code & !ROUND_SWITCHED)?;
            if (weapon == Weapon::Lightning
                || (weapon == Weapon::Laser
                    && (owner >= units.len() || units[owner].kind != RangeUnitKind::RazlomT3)))
                || (version < 43 && weapon.energetic())
                || (version < 51 && weapon == Weapon::Canister)
            {
                return None;
            }
            let pos = std::array::from_fn(|_| s.fx());
            let velocity = std::array::from_fn(|_| s.fx());
            let distance = s.fx();
            if owner >= units.len()
                || (weapon == Weapon::Canister && !units[owner].kind.canister())
                || (weapon == Weapon::Nuclear && units[owner].kind != RangeUnitKind::NuclearSilo)
                || (weapon == Weapon::Siege
                    && units[owner].kind != RangeUnitKind::ArtilleryTurretT3)
                || (weapon == Weapon::Flame && units[owner].kind != RangeUnitKind::Tank)
                || !super::restored_round(pos, velocity, size)
                || distance <= Fx::ZERO
                || distance
                    > Fx::from_int(
                        if matches!(weapon, Weapon::Canister | Weapon::Siege | Weapon::Nuclear) {
                            100000
                        } else {
                            10000
                        },
                    )
            {
                return None;
            }
            self.rounds.push(Round {
                switched,
                owner,
                weapon,
                pos,
                previous: pos,
                velocity,
                distance,
            });
        }
        let n = s.usize();
        if n > s.left() / 8 {
            return None;
        }
        for _ in 0..n {
            let weapon = if version >= 43 {
                Weapon::from_code(s.u8())?
            } else {
                Weapon::Blast
            };
            if !weapon.bursts() {
                return None;
            }
            let energy = s.u64();
            if energy > self.material_energy_mj(weapon) {
                return None;
            }
            let mut wave = Explosion::load(s, units, authored, size, true)?;
            wave.nuclear_ground = weapon == Weapon::Nuclear;
            self.waves.push(Burst {
                weapon,
                energy,
                wave,
                side: None,
            });
        }
        if version >= 38 {
            self.ai
                .load(s, tick, self.phase == Phase::Fighting, size, allied)?;
        } else {
            self.ai.next_tick = tick;
        }
        s.ok().then_some(())
    }
}
/// Cancellation consumes the current pulse; retargeting never calls this.
fn stop_active_beam(a: &mut Actor, kind: RangeUnitKind, tick: u32) {
    if matches!(kind, RangeUnitKind::Spider | RangeUnitKind::LightningTank) && a.burst > 0 {
        let reload = if kind == RangeUnitKind::LightningTank {
            lightning_tuning().reload_ticks
        } else {
            motion::spider_tuning().laser.reload_ticks
        };
        a.next = a.next.max(tick.saturating_add(reload));
        a.burst = 0;
        a.charge = None;
    }
}
/// Smooth opening aim, derived from the already saved active beam sample count.
/// The ray still owns contact/cover/heat; this only supplies its current aim.
fn spider_laser_aim(
    world: &World,
    from: [Fx; 3],
    target: [i32; 3],
    samples: u32,
    tuning: &modding::spider::Tuning,
) -> [i32; 3] {
    let Some(sweep) = tuning.laser_sweep else {
        return target;
    };
    let elapsed = samples.saturating_mul(tuning.laser.interval_ticks);
    if elapsed >= sweep.ticks {
        return target;
    }
    let dx = Fx::from_int(target[0]).sub(from[0]);
    let dz = Fx::from_int(target[2]).sub(from[2]);
    let distance_sq = dx.mul(dx).add(dz.mul(dz));
    if distance_sq <= Fx::ONE {
        return target;
    }
    // Never place the opening point behind the muzzle when the enemy is close.
    let pull = Fx::from_int(sweep.lead_units)
        .div(distance_sq.sqrt())
        .min(Fx::from_ratio(1, 2));
    let x = Fx::from_int(target[0]).sub(dx.mul(pull)).to_int_trunc();
    let z = Fx::from_int(target[2]).sub(dz.mul(pull)).to_int_trunc();
    // This exact ceiling is refreshed by edits in the same simulation tick.
    let y = world.column_ceiling(x as u32, z as u32).saturating_sub(1) as i32;
    let start = [x, y, z];
    let t = Fx::from_ratio(elapsed as i32, sweep.ticks as i32);
    let blend = t.mul(t).mul(Fx::from_int(3).sub(t.mul(Fx::from_int(2))));
    std::array::from_fn(|a| {
        Fx::from_int(start[a])
            .add(Fx::from_int(target[a] - start[a]).mul(blend))
            .to_int_trunc()
    })
}

/// Solve elevation about the fixed mount, not the previous pitched muzzle.
/// At the target azimuth the barrel line has a fixed normal offset `height`:
/// -forward * sin(pitch) + up * cos(pitch) = height.
/// Its longitudinal muzzle offset does not change the required angle.
fn spider_laser_pitch(u: &RangeUnit, target: [i32; 3]) -> i32 {
    let frame = &u.pose;
    let mount = Fx::from_int(i32::from(u.body.turret_y));
    let pivot = frame.base.add(frame.y.scale(mount.div(frame.scale)));
    let delta = phys::V3::new(
        Fx::from_int(target[0]),
        Fx::from_int(target[1]),
        Fx::from_int(target[2]),
    )
    .sub(pivot);
    let up = delta.dot(frame.y);
    // Keep azimuth and elevation independent during a live transfer. Using
    // the projection onto the current barrel heading would command a near
    // vertical pitch while the yaw passes 90 degrees from the new target.
    let horizontal_sq = delta.len_sq().sub(up.mul(up)).max(Fx::ZERO);
    let forward = horizontal_sq.sqrt();
    let height = u.body.weapon_paths().first().map_or(Fx::ZERO, |path| {
        weapons::muzzle_cell(path)[1].sub(mount).div(frame.scale)
    });
    let along = horizontal_sq
        .add(up.mul(up))
        .sub(height.mul(height))
        .max(Fx::ZERO)
        .sqrt();
    fx::angle::diff(
        fx::angle::atan2(up.raw(), forward.raw()),
        fx::angle::atan2(height.raw(), along.raw()),
    )
}

/// A unit attack needs a useful firing position, rather than burning a forest
/// indefinitely. Meltable cover may still be breached in place; point orders
/// deliberately keep their direct ray. Walk in firing direction, since a
/// symmetric visibility query would classify cover starting at the enemy.
fn laser_requires_flank(
    world: &World,
    mats: &modding::Registry,
    from: [Fx; 3],
    target: [i32; 3],
) -> bool {
    let p = from.map(Fx::to_int_trunc);
    let mut blocked = false;
    voxel::los::walk(
        (p[0], p[1], p[2]),
        (target[0], target[1], target[2]),
        |x, y, z| {
            if x >= 0 && y >= 0 && z >= 0 && world.solid(x as u32, y as u32, z as u32) {
                let mat = world.material(x as u32, y as u32, z as u32);
                blocked = mats.get(mat).is_none_or(|m| m.melt == 0);
                false
            } else {
                true
            }
        },
    );
    blocked
}

fn verified_world_pos_with_frame(
    u: &RangeUnit,
    frame: &crate::damage::Frame,
    p: [usize; 3],
) -> (bool, [i32; 3]) {
    let v = frame.world(p.map(|c| Fx::from_int(c as i32).add(Fx::from_ratio(1, 2))));
    let vw = [v.x, v.y, v.z];
    let wp = vw.map(Fx::to_int_trunc);
    if u.solid(wp) {
        return (true, wp);
    }
    let mut best: Option<((i64, usize), [i32; 3])> = None;
    for dz in -1..=1i32 {
        for dy in -1..=1i32 {
            for dx in -1..=1i32 {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                let q = [wp[0] + dx, wp[1] + dy, wp[2] + dz];
                if !u.solid(q) {
                    continue;
                }
                let dist_sq: i64 = (0..3)
                    .map(|a| {
                        let diff = (Fx::from_int(q[a])
                            .add(Fx::from_ratio(1, 2))
                            .sub(vw[a])
                            .raw()
                            >> 20) as i64;
                        diff * diff
                    })
                    .sum();
                let ord = ((dx + 1) + 3 * ((dy + 1) + 3 * (dz + 1))) as usize;
                let key = (dist_sq, ord);
                if best.is_none_or(|(old, _)| key < old) {
                    best = Some((key, q));
                }
            }
        }
    }
    match best {
        Some((_, q)) => (true, q),
        None => (false, wp),
    }
}

fn verified_world_pos(u: &RangeUnit, p: [usize; 3]) -> (bool, [i32; 3]) {
    let frame = u.root_frame(p[1]);
    verified_world_pos_with_frame(u, &frame, p)
}

fn core_neighbours(body: &voxel::UnitBody, p: [usize; 3], origin: [usize; 3], size: usize) -> u32 {
    let dims = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
    let mut count = 0u32;
    for dz in -1..=1isize {
        for dy in -1..=1isize {
            for dx in -1..=1isize {
                let qx = p[0] as isize + dx;
                let qy = p[1] as isize + dy;
                let qz = p[2] as isize + dz;
                if qx < 0
                    || qy < 0
                    || qz < 0
                    || qx as usize >= dims[0]
                    || qy as usize >= dims[1]
                    || qz as usize >= dims[2]
                {
                    continue;
                }
                let (ux, uy, uz) = (qx as usize, qy as usize, qz as usize);
                if !body.vol.get(ux, uy, uz) {
                    continue;
                }
                let in_seed = ux >= origin[0]
                    && ux < origin[0] + size
                    && uy >= origin[1]
                    && uy < origin[1] + size
                    && uz >= origin[2]
                    && uz < origin[2] + size;
                if in_seed || body.part_at(ux, uy, uz) == voxel::Part::Core {
                    count += 1;
                }
            }
        }
    }
    count
}

fn armour_cover_along_ray_bounded(
    body: &voxel::UnitBody,
    p: [usize; 3],
    shooter_local: [Fx; 3],
    cutoff: i32,
) -> i32 {
    if cutoff <= 0 {
        return 0;
    }
    let dims = [body.vol.nx, body.vol.ny, body.vol.nz].map(i32::from);
    let start: [Fx; 3] =
        std::array::from_fn(|a| Fx::from_int(p[a] as i32).add(Fx::from_ratio(1, 2)));
    let delta: [Fx; 3] = std::array::from_fn(|a| shooter_local[a].sub(start[a]));
    let len_sq = delta.iter().fold(Fx::ZERO, |s, v| s.add(v.mul(*v)));
    if len_sq <= Fx::ONE {
        return 0;
    }
    let len = len_sq.sqrt();
    let step_raw = delta.map(|v| v.div(len).raw());
    let max_steps = len.to_int_trunc().min(48);
    let mut cover = 0i32;
    let mut prev = [p[0] as i32, p[1] as i32, p[2] as i32];
    let mut cur_raw = start.map(Fx::raw);
    for _ in 1..=max_steps {
        for a in 0..3 {
            cur_raw[a] = cur_raw[a].wrapping_add(step_raw[a]);
        }
        let q: [i32; 3] = std::array::from_fn(|a| (cur_raw[a] >> 32) as i32);
        if q == prev {
            continue;
        }
        prev = q;
        if (0..3).any(|a| q[a] < 0 || q[a] >= dims[a]) {
            break;
        }
        let (ux, uy, uz) = (q[0] as usize, q[1] as usize, q[2] as usize);
        if body.vol.get(ux, uy, uz) && body.part_at(ux, uy, uz) != voxel::Part::Core {
            cover += 1;
            if cover >= cutoff {
                return cover;
            }
        }
    }
    cover
}

#[derive(Clone, Copy)]
struct LocalCoreCell {
    neg_density: i32,
    d_live: i32,
    d_orig: i32,
    lin: usize,
    p: [u16; 3],
}

#[derive(Clone, Copy)]
struct AimCellEntry {
    unverified: bool,
    local_idx: u32,
    q: [i32; 3],
}

fn core_topology_hash(u: &RangeUnit) -> u64 {
    let origin = [u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from);
    let size = usize::from(u.body.core_size);
    let dims = [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz].map(usize::from);
    let mut h = 0x9e37_79b9_7f4a_7c15u64;
    let mut mix = |v: u64| {
        h = (h ^ v).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    };
    let mut any_in_seed = false;
    let lo = origin.map(|v| v.saturating_sub(1));
    let hi = [0, 1, 2].map(|a| (origin[a] + size + 1).min(dims[a]));
    for z in lo[2]..hi[2] {
        for y in lo[1]..hi[1] {
            for x in lo[0]..hi[0] {
                let occ = u.body.vol.get(x, y, z);
                if occ
                    && (0..3).all(|a| [x, y, z][a] >= origin[a] && [x, y, z][a] < origin[a] + size)
                {
                    any_in_seed = true;
                }
                let is_core = occ && u.body.part_at(x, y, z) == voxel::Part::Core;
                mix((u64::from(occ) << 1) | u64::from(is_core));
            }
        }
    }
    if !any_in_seed {
        for &w in &u.body.vol.cols {
            mix(w);
        }
        let words = usize::from(u.body.vol.words);
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                let col = u.body.vol.col(y, z);
                for (w_i, &word_val) in col.iter().take(words).enumerate() {
                    let mut word = word_val;
                    while word != 0 {
                        let bit = word.trailing_zeros() as usize;
                        word &= word - 1;
                        let x = w_i * 64 + bit;
                        if x < dims[0] && u.body.part_at(x, y, z) == voxel::Part::Core {
                            mix(((z * 256 + y) * 256 + x) as u64);
                        }
                    }
                }
            }
        }
    }
    h ^ (h >> 31)
}

#[derive(Clone)]
struct CachedTargetAim {
    kind: RangeUnitKind,
    skoba_form: u8,
    removed_len: usize,
    seg_removed_len: usize,
    geom_rev: u64,
    geom_fp: u64,
    core_hash: u64,
    body_dims: [u8; 3],
    core_origin: [u8; 3],
    core_size: u8,
    turret_y: u8,
    pose: crate::damage::Frame,
    turret_delta: i32,
    turret_pitch: i32,
    seg_frames: Vec<crate::damage::Frame>,
    seg_gone: Vec<bool>,
    pristine_center: Option<[usize; 3]>,
    local_built: bool,
    local_cells: Vec<LocalCoreCell>,
    fast_q: Option<[i32; 3]>,
    fallback_q: [i32; 3],
    entries: Vec<AimCellEntry>,
}

impl CachedTargetAim {
    #[inline]
    fn matches_geometry_key(&self, u: &RangeUnit) -> bool {
        self.kind == u.kind
            && self.skoba_form == u.skoba_form
            && self.removed_len == u.removed.len()
            && self.seg_removed_len == u.seg_removed.len()
            && self.geom_rev == u.geom_rev
            && self.geom_fp == u.cache_geometry_fingerprint()
            && self.body_dims == [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz]
            && self.core_origin == [u.body.core.0, u.body.core.1, u.body.core.2]
            && self.core_size == u.body.core_size
            && self.turret_y == u.body.turret_y
    }

    #[inline]
    fn matches_topology_with_hash(&self, u: &RangeUnit, core_hash: u64) -> bool {
        self.matches_geometry_key(u) && self.core_hash == core_hash
    }

    #[inline]
    fn matches_pose(&self, u: &RangeUnit) -> bool {
        self.pose == u.pose
            && self.turret_delta == u.turret_delta
            && self.turret_pitch == u.turret_pitch
            && self.seg_frames == u.seg_frames
            && self.seg_gone == u.seg_gone
    }

    fn ensure_local_cells(&mut self, u: &RangeUnit) {
        if self.local_built {
            return;
        }
        self.local_built = true;
        self.local_cells.clear();
        let origin = [u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from);
        let size = usize::from(u.body.core_size);
        let dims = [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz].map(usize::from);
        let mut cells = Vec::new();
        for z in origin[2]..(origin[2] + size).min(dims[2]) {
            for y in origin[1]..(origin[1] + size).min(dims[1]) {
                for x in origin[0]..(origin[0] + size).min(dims[0]) {
                    if u.body.vol.get(x, y, z) {
                        cells.push([x, y, z]);
                    }
                }
            }
        }
        if cells.is_empty() {
            for z in 0..dims[2] {
                for y in 0..dims[1] {
                    for x in 0..dims[0] {
                        if u.body.vol.get(x, y, z)
                            && u.body.part_at(x, y, z) == voxel::Part::Core
                        {
                            cells.push([x, y, z]);
                        }
                    }
                }
            }
        }
        if cells.is_empty() {
            return;
        }
        let mut sum2 = [0i64; 3];
        for p in &cells {
            for a in 0..3 {
                sum2[a] += 2 * (p[a] as i64);
            }
        }
        let count = cells.len() as i64;
        let centroid2 = sum2.map(|s| (s / count) as i32);
        let orig2 = [
            (2 * origin[0] + size - 1) as i32,
            (2 * origin[1] + size - 1) as i32,
            (2 * origin[2] + size - 1) as i32,
        ];
        self.local_cells.reserve(cells.len());
        for p in cells {
            let density = core_neighbours(&u.body, p, origin, size);
            let d_live = (0..3)
                .map(|a| (2 * p[a] as i32 - centroid2[a]).pow(2))
                .sum::<i32>();
            let d_orig = (0..3)
                .map(|a| ((2 * p[a]) as i32 - orig2[a]).pow(2))
                .sum::<i32>();
            let lin = p[0] + dims[0] * (p[1] + dims[1] * p[2]);
            self.local_cells.push(LocalCoreCell {
                neg_density: -(density as i32),
                d_live,
                d_orig,
                lin,
                p: [p[0] as u16, p[1] as u16, p[2] as u16],
            });
        }
        // `lin` is strictly distinct per local voxel, so this pre-sort is unique.
        self.local_cells
            .sort_unstable_by_key(|c| (c.neg_density, c.d_live, c.d_orig, c.lin));
    }

    fn refresh_pose(&mut self, u: &RangeUnit) {
        self.pose = u.pose;
        self.turret_delta = u.turret_delta;
        self.turret_pitch = u.turret_pitch;
        self.seg_frames.clone_from(&u.seg_frames);
        self.seg_gone.clone_from(&u.seg_gone);
        self.entries.clear();

        if let Some(p) = self.pristine_center {
            let (verified, q) = verified_world_pos(u, p);
            if verified {
                self.fast_q = Some(q);
                self.fallback_q = q;
                if self.entries.capacity() > 64 {
                    self.entries = Vec::new();
                }
                return;
            }
        }
        self.fast_q = None;
        self.ensure_local_cells(u);
        let origin = [u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from);
        self.fallback_q = verified_world_pos(u, origin).1;
        if self.local_cells.is_empty() {
            return;
        }
        let turret_y = usize::from(u.body.turret_y);
        let hull_frame = u.pose;
        let turret_frame = u.root_frame(turret_y);
        self.entries.reserve(self.local_cells.len());
        let mut any_unverified = false;
        for (local_idx, lc) in self.local_cells.iter().enumerate() {
            let p = lc.p.map(usize::from);
            let frame = if p[1] >= turret_y {
                &turret_frame
            } else {
                &hull_frame
            };
            let (verified, q) = verified_world_pos_with_frame(u, frame, p);
            let unverified = !verified;
            any_unverified |= unverified;
            self.entries.push(AimCellEntry {
                unverified,
                local_idx: local_idx as u32,
                q,
            });
        }
        if any_unverified {
            self.entries
                .sort_unstable_by_key(|e| (e.unverified, e.local_idx));
        }
    }

    fn build(u: &RangeUnit) -> Self {
        Self::build_with_hash(u, core_topology_hash(u))
    }

    fn build_with_hash(u: &RangeUnit, core_hash: u64) -> Self {
        let origin = [u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from);
        let size = usize::from(u.body.core_size);
        let dims = [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz].map(usize::from);
        let pristine_center = if u.removed.is_empty()
            && u.seg_removed.is_empty()
            && size > 0
            && (0..3).all(|a| origin[a] + size <= dims[a])
        {
            let p = std::array::from_fn(|a| origin[a] + (size - 1) / 2);
            u.body.vol.get(p[0], p[1], p[2]).then_some(p)
        } else {
            None
        };
        let mut entry = Self {
            kind: u.kind,
            skoba_form: u.skoba_form,
            removed_len: u.removed.len(),
            seg_removed_len: u.seg_removed.len(),
            geom_rev: u.geom_rev,
            geom_fp: u.cache_geometry_fingerprint(),
            core_hash,
            body_dims: [u.body.vol.nx, u.body.vol.ny, u.body.vol.nz],
            core_origin: [u.body.core.0, u.body.core.1, u.body.core.2],
            core_size: u.body.core_size,
            turret_y: u.body.turret_y,
            pose: u.pose,
            turret_delta: u.turret_delta,
            turret_pitch: u.turret_pitch,
            seg_frames: Vec::new(),
            seg_gone: Vec::new(),
            pristine_center,
            local_built: false,
            local_cells: Vec::new(),
            fast_q: None,
            fallback_q: [0; 3],
            entries: Vec::new(),
        };
        if pristine_center.is_none() {
            entry.ensure_local_cells(u);
        }
        entry.refresh_pose(u);
        entry
    }

    #[inline]
    fn sync_slot(slot: &mut Option<Self>, u: &RangeUnit) {
        if let Some(entry) = slot.as_mut() {
            if entry.matches_geometry_key(u) {
                if !entry.matches_pose(u) {
                    entry.refresh_pose(u);
                }
                return;
            }
        }
        Self::sync_slot_with_hash(slot, u, core_topology_hash(u));
    }

    #[inline]
    fn sync_slot_with_hash(slot: &mut Option<Self>, u: &RangeUnit, core_hash: u64) {
        if let Some(entry) = slot.as_mut() {
            if entry.matches_topology_with_hash(u, core_hash) {
                if !entry.matches_pose(u) {
                    entry.refresh_pose(u);
                }
                return;
            }
        }
        *slot = Some(Self::build_with_hash(u, core_hash));
    }

    fn eval(&self, u: &RangeUnit, from: Option<[Fx; 3]>) -> [i32; 3] {
        if let Some(q) = self.fast_q {
            return q;
        }
        if self.entries.is_empty() {
            return self.fallback_q;
        }
        let Some(eye) = from else {
            return self.entries[0].q;
        };
        let turret_y = usize::from(u.body.turret_y);
        let hull_frame = u.pose;
        let turret_frame = u.root_frame(turret_y);
        let mut local_cache = [(0i64, false, [Fx::ZERO; 3]); 16];
        let mut local_len = 0usize;
        let mut best: Option<((bool, i32, u32), [i32; 3])> = None;
        for e in &self.entries {
            let cutoff = if let Some(((best_unv, best_band, _), _)) = best {
                if e.unverified > best_unv {
                    break;
                }
                if best_band <= 0 {
                    break;
                }
                best_band * 2
            } else {
                i32::MAX
            };
            let p = self.local_cells[e.local_idx as usize].p.map(usize::from);
            let is_turret = p[1] >= turret_y;
            let arrival_y = eye[1].max(Fx::from_int(e.q[1]));
            let s_local = if let Some(&(_, _, cached)) = local_cache[..local_len]
                .iter()
                .find(|&&(ry, tr, _)| ry == arrival_y.raw() && tr == is_turret)
            {
                cached
            } else {
                let frame = if is_turret {
                    &turret_frame
                } else {
                    &hull_frame
                };
                let loc = frame.local(phys::V3::new(eye[0], arrival_y, eye[2]));
                if local_len < local_cache.len() {
                    local_cache[local_len] = (arrival_y.raw(), is_turret, loc);
                    local_len += 1;
                }
                loc
            };
            let cover_band = armour_cover_along_ray_bounded(&u.body, p, s_local, cutoff) / 2;
            let key = (e.unverified, cover_band, e.local_idx);
            if best.is_none_or(|(old, _)| key < old) {
                best = Some((key, e.q));
            }
        }
        best.map_or(self.fallback_q, |(_, q)| q)
    }
}

fn aim_point_cached(
    units: &[RangeUnit],
    cache: &mut [Option<CachedTargetAim>],
    target_id: usize,
    from: Option<[Fx; 3]>,
) -> [i32; 3] {
    let u = &units[target_id];
    CachedTargetAim::sync_slot(&mut cache[target_id], u);
    cache[target_id].as_ref().unwrap().eval(u, from)
}

pub(super) fn aim_point(u: &RangeUnit) -> [i32; 3] {
    aim_point_from(u, None)
}

pub(super) fn aim_point_from(u: &RangeUnit, from: Option<[Fx; 3]>) -> [i32; 3] {
    CachedTargetAim::build(u).eval(u, from)
}

#[derive(Clone, PartialEq, Eq)]
struct UnitAimSnapshot {
    kind: RangeUnitKind,
    skoba_form: u8,
    removed_len: usize,
    seg_removed_len: usize,
    revision: u64,
    geom_fp: u64,
    pose: crate::damage::Frame,
    turret_delta: i32,
    turret_pitch: i32,
    seg_frames: Vec<crate::damage::Frame>,
    seg_gone: Vec<bool>,
    arm_targets: Option<[[i32; 3]; 4]>,
    velocity: phys::V3,
}

impl UnitAimSnapshot {
    #[inline]
    fn of(u: &RangeUnit) -> Self {
        Self {
            kind: u.kind,
            skoba_form: u.skoba_form,
            removed_len: u.removed.len(),
            seg_removed_len: u.seg_removed.len(),
            revision: u.revision,
            geom_fp: u.cache_geometry_fingerprint(),
            pose: u.pose,
            turret_delta: u.turret_delta,
            turret_pitch: u.turret_pitch,
            seg_frames: u.seg_frames.clone(),
            seg_gone: u.seg_gone.clone(),
            arm_targets: u.arm_targets,
            velocity: u.motion.velocity(),
        }
    }

    #[inline]
    fn matches(&self, u: &RangeUnit) -> bool {
        self.kind == u.kind
            && self.skoba_form == u.skoba_form
            && self.removed_len == u.removed.len()
            && self.seg_removed_len == u.seg_removed.len()
            && self.revision == u.revision
            && self.geom_fp == u.cache_geometry_fingerprint()
            && self.pose == u.pose
            && self.turret_delta == u.turret_delta
            && self.turret_pitch == u.turret_pitch
            && self.seg_frames == u.seg_frames
            && self.seg_gone == u.seg_gone
            && self.arm_targets == u.arm_targets
            && self.velocity == u.motion.velocity()
    }
}

#[derive(Clone)]
struct OrdersPrepassAim {
    turret_angle: i32,
    actor_snap: UnitAimSnapshot,
    target_snap: Option<(usize, UnitAimSnapshot)>,
    p: [i32; 3],
    artillery_aim: Option<artillery::Aim>,
}

#[derive(Clone)]
struct OrdersPrepass {
    actor_order: Order,
    actor_weapon: Option<Weapon>,
    target: Option<usize>,
    target_distance: Option<u128>,
    aim: Option<OrdersPrepassAim>,
}

fn pack_alive_bits(units: &[RangeUnit]) -> Vec<u64> {
    let mut words = vec![0u64; units.len().div_ceil(64)];
    for (i, u) in units.iter().enumerate() {
        if u.status.alive {
            words[i >> 6] |= 1u64 << (i & 63);
        }
    }
    words
}

const ELECTRIC_LINK_RANGE: i32 = 160;

impl BlastRange {
    /// Economy controller uses the same validation and movement executor as
    /// player orders, without changing the side's AI ownership.
    pub(crate) fn economy_ai_order(&mut self, id: usize, order: Order, side: bool) -> bool {
        let request = orders::Request { actor: id, order, destination: None };
        match orders::validate(self, &self.battle.actors, request, side, orders::Replacement::Explicit) {
            orders::Admission::Rejected => false,
            orders::Admission::Unchanged => true,
            orders::Admission::Apply => {
                let request = match order {
                    Order::Dig(face) => orders::Request { destination: self.dig_approach(id, face), ..request },
                    Order::Reclaim(face) => orders::Request { destination: self.reclaim_approach(id, face), ..request },
                    _ => request,
                };
                let outcome = orders::Executor {
                    units: &mut self.units,
                    actors: &mut self.battle.actors,
                    world: &self.world,
                    rubble: &self.rubble,
                    debris: &self.matter.debris,
                    bodies: &self.bodies.list,
                    tick: self.tick,
                }.apply(request, orders::Replacement::Explicit);
                if outcome.accepted() {
                    if let Some(m) = self.mining.as_mut() { m.reset_leg(id); }
                }
                outcome.accepted()
            }
        }
    }
    pub(crate) fn economy_ai_move(&mut self, id: usize, destination: [i32; 2], side: bool) -> bool {
        let request = orders::Request { actor: id, order: Order::Move, destination: Some(destination) };
        if !matches!(orders::validate(self, &self.battle.actors, request, side, orders::Replacement::Explicit), orders::Admission::Apply) { return false; }
        orders::Executor {
            units: &mut self.units,
            actors: &mut self.battle.actors,
            world: &self.world,
            rubble: &self.rubble,
            debris: &self.matter.debris,
            bodies: &self.bodies.list,
            tick: self.tick,
        }
            .apply(request, orders::Replacement::Explicit).accepted()
    }
    /// The reference scenario (ADR-662): the authored world battle on the
    /// kilometre range, both sides under rules AI, already started. The
    /// golden test and `sim-cli` hash exactly this, so the scenario is
    /// built here and nowhere else (ADR-157). Files are read by the caller.
    pub fn world_battle(
        config: ExplosionConfig,
        mut layout: RangeLayout,
        preset: modding::range_skirmish::WorldBattle,
    ) -> Result<Self, String> {
        layout.battle = true;
        layout.units = preset.units;
        layout.blocks.extend(preset.blocks);
        if let Some(course) = &mut layout.course {
            course.patrols.clear();
        }
        let mut sim = Self::with_layout(config, layout)?;
        if !sim.set_ai_vs_ai(true) {
            return Err("world battle: rules AI refused".into());
        }
        sim.start_battle()?;
        Ok(sim)
    }
    pub fn battle_mode(&self) -> bool {
        self.layout.as_ref().is_some_and(|l| l.battle)
    }
    pub fn point_gun(&self) -> bool {
        self.layout.as_ref().is_some_and(|l| l.gun_point)
    }
    pub fn physical_gun(&self) -> bool {
        !self.battle_mode() && !self.point_gun()
    }
    /// Setup accepts explicit movement without running combat or AI.
    pub fn battle_movement_active(&self) -> bool {
        matches!(self.battle.phase, Phase::Setup | Phase::Fighting)
    }
    /// Effective loadout, shared by aiming, HUD and range indicators.
    pub fn battle_weapon(&self, id: usize) -> Option<Weapon> {
        let u = self.units.get(id)?;
        let a = self.battle.actors.get(id)?;
        effective_weapon(
            u.kind,
            a.weapon,
            a.order.point().is_some(),
            a.target.and_then(|id| self.units.get(id)).map(|u| u.kind),
            &self.battle.tuning,
        )
    }
    /// Connected barrels in the actor's current posed weapon, for muzzle effects.
    pub fn battle_charge(&self, id: usize) -> Option<u32> {
        self.battle.actors.get(id)?.charge
    }
    pub fn battle_reload_until(&self, id: usize) -> Option<u32> {
        self.battle.reload_until(id)
    }
    /// Estimated delay beyond reload before the turret can aim at the point.
    pub fn tactical_aim_wait(
        &self,
        battle: &Battle,
        id: usize,
        origin: [i32; 2],
        target: [i32; 2],
        tick: u32,
    ) -> u32 {
        let Some(actor) = battle.actors.get(id) else {
            return 0;
        };
        let dx = i64::from(target[0]) - i64::from(origin[0]);
        let dz = i64::from(target[1]) - i64::from(origin[1]);
        if dx == 0 && dz == 0 {
            return 0;
        }
        let yaw = fx::angle::atan2(dz, dx);
        let remaining = fx::angle::diff(yaw, actor.turret.angle).abs() as u32;
        let turn = remaining
            .saturating_sub(self.turret_limits.tolerance as u32)
            .div_ceil(self.turret_limits.speed as u32);
        turn.saturating_sub(actor.next.saturating_sub(tick))
    }
    pub fn battle_muzzles(&self, id: usize) -> Vec<[Fx; 3]> {
        match (self.units.get(id), self.battle.actors.get(id)) {
            (Some(unit), Some(actor)) => weapons::muzzles(unit, actor.turret.angle),
            _ => Vec::new(),
        }
    }
    /// Tip of the commander's articulated fabrication tool.
    pub fn commander_tool_tip(&self, id: usize) -> Option<[Fx; 3]> {
        let u = self.units.get(id)?;
        if u.kind != RangeUnitKind::Commander || !u.status.alive
            || u.seg_gone.get(14..18)?.iter().any(|gone| *gone)
        {
            return None;
        }
        let body = &u.body.segments.get(17)?.body;
        if body.solid_count() == 0 { return None; }
        let p = u.seg_frames.get(17)?.world([
            Fx::from_int(i32::from(body.vol.nx)),
            Fx::from_ratio(i32::from(body.vol.ny), 2),
            Fx::from_ratio(i32::from(body.vol.nz), 2),
        ]);
        Some([p.x, p.y, p.z])
    }
    pub fn battle_attack_range(&self, id: usize) -> Option<i32> {
        let support = self.units.get(id).map_or(0, |u| {
            if u.kind == RangeUnitKind::LightningTank {
                self.electric_support_count(id)
            } else {
                0
            }
        });
        self.battle_attack_range_with_support(id, support)
    }
    pub(crate) fn battle_attack_range_with_support(&self, id: usize, support: u32) -> Option<i32> {
        let weapon = self.battle_weapon(id)?;
        if weapon == Weapon::Lightning {
            return Some(supported_lightning(support).range);
        }
        if weapon == Weapon::Flame {
            return Some(self.streams.tuning.flame.range);
        }
        Some(attack_range(
            &self.battle.tuning,
            self.units.get(id)?.kind,
            weapon,
            self.streams.tuning.machine_gun.range,
        ))
    }
    /// Single-pass `O(N)` tally of active, in-range allied electric support
    /// links per unit slot. Shared by combat, read-model export and HUD.
    pub fn electric_support_counts(&self) -> Vec<u32> {
        self.electric_support_counts_for(&self.battle.actors)
    }
    fn electric_support_counts_for(&self, actors: &[Actor]) -> Vec<u32> {
        let link_range_sq = i64::from(ELECTRIC_LINK_RANGE).pow(2);
        let mut counts = vec![0u32; self.units.len()];
        for (id, actor) in actors.iter().enumerate() {
            let Order::Support(target) = actor.order else {
                continue;
            };
            if target >= self.units.len() || target == id {
                continue;
            }
            let a = &self.units[id];
            let t = &self.units[target];
            if t.kind != RangeUnitKind::LightningTank
                || !a.status.alive
                || !a.status.weapon
                || !a.status.engine
                || !t.status.alive
                || !t.status.weapon
                || self.allied(id) != self.allied(target)
            {
                continue;
            }
            let dx = i64::from(a.motion.pos[0].to_int_trunc() - t.motion.pos[0].to_int_trunc());
            let dz = i64::from(a.motion.pos[2].to_int_trunc() - t.motion.pos[2].to_int_trunc());
            if dx * dx + dz * dz <= link_range_sq {
                counts[target] = (counts[target] + 1).min(4);
            }
        }
        counts
    }
    /// Active, in-range allied links; the visual readout uses the same rules
    /// as the combat pass, and never grants the bonus by itself.
    pub fn electric_support_count(&self, id: usize) -> u32 {
        let Some(target) = self.units.get(id) else {
            return 0;
        };
        if target.kind != RangeUnitKind::LightningTank
            || !target.status.alive
            || !target.status.weapon
        {
            return 0;
        }
        let link_range_sq = i64::from(ELECTRIC_LINK_RANGE).pow(2);
        self.battle
            .actors
            .iter()
            .enumerate()
            .filter(|(other, actor)| {
                let u = &self.units[*other];
                if actor.order != Order::Support(id)
                    || *other == id
                    || !u.status.alive
                    || !u.status.weapon
                    || !u.status.engine
                    || self.allied(*other) != self.allied(id)
                {
                    return false;
                }
                let dx =
                    i64::from(u.motion.pos[0].to_int_trunc() - target.motion.pos[0].to_int_trunc());
                let dz =
                    i64::from(u.motion.pos[2].to_int_trunc() - target.motion.pos[2].to_int_trunc());
                dx * dx + dz * dz <= link_range_sq
            })
            .count()
            .min(4) as u32
    }

    /// Switching ammunition keeps the current order and reload deadline.
    /// Rounds already in flight retain their original configuration.
    pub fn set_battle_weapon(&mut self, id: usize, weapon: Option<Weapon>) -> bool {
        self.execute_command(commands::Command::SetBattleWeapon { actor: id, weapon })
            .accepted()
    }
    fn apply_battle_weapon(&mut self, id: usize, weapon: Option<Weapon>) -> commands::Outcome {
        let Some(kind) = self
            .units
            .get(id)
            .filter(|u| u.status.alive)
            .map(|u| u.kind)
        else {
            return commands::Outcome::Rejected;
        };
        if !self.battle_mode()
            || !self.allied(id)
            || !matches!(kind, RangeUnitKind::Tank | RangeUnitKind::Artillery)
            || matches!(
                weapon,
                Some(
                    Weapon::MachineGun
                        | Weapon::Laser
                        | Weapon::Lightning
                        | Weapon::Canister
                        | Weapon::Siege
                        | Weapon::Nuclear
                )
            )
            || (weapon == Some(Weapon::Flame) && kind != RangeUnitKind::Tank)
        {
            return commands::Outcome::Rejected;
        }
        let Some(actor) = self.battle.actors.get_mut(id) else {
            return commands::Outcome::Rejected;
        };
        if actor.weapon == weapon {
            return commands::Outcome::Unchanged;
        }
        actor.weapon = weapon;
        actor.charge = None;
        actor.burst = 0;
        commands::Outcome::Applied
    }
    pub(super) fn idle_enemy(&self, id: usize) -> bool {
        (self.layout.as_ref().is_some_and(|l| l.idle_enemies) && !self.allied(id))
            || self.expedition().is_some_and(|(m,p)| m.reserve(id,p.ticks))
    }
    pub fn enemy_ai_tuning(&self) -> &modding::battle_ai::Tuning {
        &self.battle.ai.tuning
    }
    /// Tactical radii of the pack (analysis 240, B3); a plan producer
    /// outside the simulation reads the same ones.
    pub fn enemy_ai_radii(&self) -> &modding::battle_ai::Radii {
        &self.battle.ai.radii
    }
    /// Enable autonomous orders for both teams before the fight starts.
    pub fn set_ai_vs_ai(&mut self, enabled: bool) -> bool {
        self.execute_battle_lifecycle(commands::BattleLifecycle::Autonomy { enabled })
            .is_ok()
    }
    /// Rules are data-driven and can be replaced while setting up a battle.
    /// Changing them during a fight starts a new decision cycle on this tick.
    pub fn configure_enemy_ai(&mut self, tuning: modding::battle_ai::Tuning) -> Result<(), String> {
        self.configure_enemy_ai_command(tuning).map(|_| ())
    }
    fn configure_enemy_ai_command(
        &mut self,
        tuning: modding::battle_ai::Tuning,
    ) -> Result<commands::Outcome, String> {
        let result = tuning.validate().map(|()| {
            self.battle.ai.tuning = tuning;
            // Equal tuning still restarts the current decision cycle and
            // invalidates a supplied plan, matching the existing API.
            self.battle.ai.next_tick = self.tick;
            self.battle.ai.pending = None;
            commands::Outcome::Applied
        });
        self.record_player_command(
            commands::Command::ConfigureEnemyAi { tuning },
            result
                .as_ref()
                .copied()
                .unwrap_or(commands::Outcome::Rejected),
        );
        result
    }
    /// Snapshot for a rule engine or an asynchronous model runner. The caller
    /// must return a plan tagged with `decision_tick`; a late plan is rejected.
    pub fn enemy_ai_observation(&self) -> Option<ai::Observation> {
        if !self.battle_mode() || self.battle.phase != Phase::Fighting {
            return None;
        }
        Some(self.enemy_ai_observation_for(&self.battle))
    }
    fn enemy_ai_observation_for(&self, battle: &Battle) -> ai::Observation {
        ai::Observation {
            version: ai::OBSERVATION_VERSION,
            observed_tick: self.tick,
            decision_tick: battle.ai.next_tick,
            size: self.size,
            units: self
                .units
                .iter()
                .enumerate()
                .map(|(id, unit)| ai::UnitObservation {
                    attack_ranges: std::array::from_fn(|target| {
                        if !unit.status.weapon {
                            return 0;
                        }
                        let target = RangeUnitKind::ALL[target];
                        effective_weapon(
                            unit.kind,
                            battle.actors[id].weapon,
                            false,
                            Some(target),
                            &battle.tuning,
                        )
                        .map_or(0, |weapon| {
                            attack_range(
                                &battle.tuning,
                                unit.kind,
                                weapon,
                                self.streams.tuning.machine_gun.range,
                            )
                        })
                    }),
                    id,
                    allied: self.allied(id),
                    alive: unit.status.alive,
                    armed: unit.status.weapon
                        && unit.kind != RangeUnitKind::NuclearSilo
                        && effective_weapon(unit.kind, battle.actors[id].weapon, false, None, &battle.tuning).is_some()
                        && !self.idle_enemy(id),
                    mobile: unit.status.engine
                        && unit.motion.can_drive(unit.mobility)
                        && !self.idle_enemy(id),
                    can_reposition: !self.idle_enemy(id)
                        && unit.status.engine
                        && !unit.kind.emplacement()
                        && unit.motion.can_reposition(unit.mobility),
                    kind: unit.kind,
                    position: [
                        unit.motion.pos[0].to_int_trunc(),
                        unit.motion.pos[2].to_int_trunc(),
                    ],
                    ordered_target: match battle.actors[id].order {
                        Order::Attack(target) => Some(target),
                        _ => None,
                    },
                })
                .collect(),
        }
    }
    /// Accept one complete, slot-ordered enemy plan for the scheduled tick.
    /// Validation happens before mutation; simulation falls back to rules if
    /// no valid plan is available when that tick arrives.
    pub fn submit_enemy_ai_plan(
        &mut self,
        decision_tick: u32,
        plan: Vec<ai::Decision>,
    ) -> Result<(), &'static str> {
        if !self.battle_mode() || self.battle.phase != Phase::Fighting {
            return Err("battle is not fighting");
        }
        if decision_tick != self.battle.ai.next_tick || decision_tick < self.tick {
            return Err("stale or unscheduled AI tick");
        }
        if self.battle.ai.pending.is_some() {
            return Err("AI plan already submitted");
        }
        let enemies: Vec<_> = self
            .units
            .iter()
            .enumerate()
            .filter(|(id, u)| !self.allied(*id) && u.status.alive)
            .map(|(id, _)| id)
            .collect();
        if plan.len() != enemies.len() {
            return Err("AI plan must cover every living enemy");
        }
        for (decision, id) in plan.iter().zip(enemies) {
            if decision.actor != id {
                return Err("AI plan actors must be in slot order");
            }
            match decision.order {
                ai::AiOrder::Attack(target)
                    if !self.allied(target)
                        || !self.units.get(target).is_some_and(|u| u.status.alive) =>
                {
                    return Err("AI attack needs a living allied target");
                }
                ai::AiOrder::Move(p)
                    if p[0] < 0
                        || p[1] < 0
                        || p[0] >= self.size[0] as i32
                        || p[1] >= self.size[2] as i32 =>
                {
                    return Err("AI destination outside map");
                }
                _ => {}
            }
        }
        self.battle.ai.pending = Some(plan);
        Ok(())
    }
    /// Sets per-side `INT8` tactical battle AI weights and mode (used by CLI
    /// `--battle-ai-mode`, self-play training, and A/B benchmarks).
    ///
    /// Non-stock modes and custom weight packs are serialized in `BlastRange`
    /// snapshots (envelope tag `88`) and hashed into `state_hash()` so saved
    /// battles resume with identical tactical policy on both sides.
    pub fn set_battle_ai_ml_overrides(
        &mut self,
        allied: Option<std::sync::Arc<modding::battle_ai_ml::Tuning>>,
        enemy: Option<std::sync::Arc<modding::battle_ai_ml::Tuning>>,
    ) {
        if let Some(m) = allied {
            self.battle.ai.ml_allied = m;
        }
        if let Some(m) = enemy {
            self.battle.ai.ml_enemy = m;
        }
    }
    /// Tactical model currently shaping decisions for this side.
    pub fn battle_ai_ml_tuning(&self, allied: bool) -> &modding::battle_ai_ml::Tuning {
        if allied {
            &self.battle.ai.ml_allied
        } else {
            &self.battle.ai.ml_enemy
        }
    }

    /// Sets the tactical [`modding::battle_ai_ml::BattleAiMode`] across both sides using stock weights.
    pub fn set_battle_ai_mode(&mut self, mode: modding::battle_ai_ml::BattleAiMode) {
        let cfg = std::sync::Arc::new(ai::Controller::stock_ml().with_mode(mode));
        self.battle.ai.ml_allied = cfg.clone();
        self.battle.ai.ml_enemy = cfg;
    }

    pub fn enable_battle_ai_trace(&mut self) {
        if self.battle.ai_trace.is_none() {
            self.battle.ai_trace = Some(Box::new(crate::battle_ai_ml::trace::DecisionFrame {
                tick: u32::MAX,
                ..Default::default()
            }));
        }
    }

    pub fn disable_battle_ai_trace(&mut self) {
        self.battle.ai_trace = None;
    }

    pub fn battle_ai_trace(&self) -> Option<&crate::battle_ai_ml::trace::DecisionFrame> {
        self.battle.ai_trace.as_deref().filter(|frame| frame.tick != u32::MAX)
    }

    fn battle_ai_tick(&mut self, battle: &mut Battle) {
        if self.tick < battle.ai.next_tick {
            return;
        }
        // Replay supplies both sides from the SAME recorded AfterMotion phase.
        // It never falls back to policy, including rejected external plans.
        let replay = battle.ai_step.as_mut().and_then(|step| step.input.take());
        let mut trace = battle.ai_trace.take();
        if let Some(frame) = trace.as_deref_mut() {
            *frame = crate::battle_ai_ml::trace::DecisionFrame {
                tick: if replay.is_some() { u32::MAX } else { self.tick },
                allied_autonomous: battle.autonomous,
                ..Default::default()
            };
        }
        let (mut rules, allied_rules) = if let Some(input) = replay {
            input
        } else {
            assert!(!battle.ai_step.as_ref().is_some_and(|step| step.replay));
            let observation = self.enemy_ai_observation_for(battle);
            let shared_meta = (battle.ai.ml_enemy.is_active()
                || (battle.autonomous && battle.ai.ml_allied.is_active()))
                .then(|| crate::battle_ai_ml::precompute_unit_tactical_meta(self, &observation));
            let (rules, enemy_work) = crate::battle_ai_ml::decide_tactical_ml_traced_with_meta(
                self,
                battle,
                &battle.ai.tuning,
                &battle.ai.radii,
                &observation,
                false,
                &battle.ai.ml_enemy,
                shared_meta.as_deref(),
                trace.as_deref_mut().map(|f| &mut f.enemy),
            );
            if let Some(frame) = trace.as_deref_mut() {
                frame.enemy.telemetry = enemy_work;
            }
            let allied = battle.autonomous.then(|| {
                let (orders, work) = crate::battle_ai_ml::decide_tactical_ml_traced_with_meta(
                    self,
                    battle,
                    &battle.ai.tuning,
                    &battle.ai.radii,
                    &observation,
                    true,
                    &battle.ai.ml_allied,
                    shared_meta.as_deref(),
                    trace.as_deref_mut().map(|f| &mut f.allied),
                );
                if let Some(frame) = trace.as_deref_mut() {
                    frame.allied.telemetry = work;
                }
                orders
            });
            (rules, allied)
        };
        let supplied = battle.ai.pending.take();
        let mut tactical = battle.ai_step.as_mut().and_then(|step| step.tactical.take());
        // Whole-plan admission covers every living enemy, whereas the combat
        // policy intentionally omits unarmed workers/disabled weapons. Include
        // those supplied actors without assigning them unsolicited combat work.
        // Keep the fallback in AiFrame output so replay attempts the same actors.
        if let Some(plan) = &supplied {
            let neutral: Vec<_> = plan.iter().filter(|d| {
                rules.binary_search_by_key(&d.actor, |r| r.actor).is_err()
            }).map(|d| ai::Decision { actor: d.actor, order: ai::AiOrder::Auto }).collect();
            rules.extend(neutral);
            rules.sort_by_key(|d| d.actor);
        }
        if supplied.is_some() {
            if let Some(execution) = &mut battle.plan_execution {
                execution.tick = Some(self.tick);
            }
        }
        for fallback in rules.iter().copied() {
            if supplied.is_none() && tactical.is_some() && self.apply_tactical_proposal(
                battle, tactical.as_mut(), fallback, false, trace.as_deref_mut(),
            ) {
                continue;
            }
            let chosen = supplied
                .as_ref()
                .and_then(|plan| plan.binary_search_by_key(&fallback.actor, |d| d.actor).ok().map(|i| &plan[i]))
                .copied();
            let producer = if chosen.is_some() {
                commands::Producer::EnemyPlan
            } else {
                commands::Producer::EnemyRules
            };
            let outcome =
                self.apply_ai_decision_from(battle, chosen.unwrap_or(fallback), false, producer);
            if let Some(frame) = trace.as_deref_mut() {
                frame.acknowledge(false, chosen.unwrap_or(fallback), producer, outcome);
            }
            if let Some(decision) = chosen {
                if let Some(execution) = &mut battle.plan_execution {
                    execution.attempts.push(commands::runtime::PlanAttempt {
                        decision,
                        outcome,
                        fallback: false,
                    });
                }
            }
            if !outcome.accepted() {
                let outcome = self.apply_ai_decision_from(
                    battle,
                    fallback,
                    false,
                    commands::Producer::EnemyFallback,
                );
                if let Some(frame) = trace.as_deref_mut() {
                    frame.acknowledge(false, fallback, commands::Producer::EnemyFallback, outcome);
                }
                if chosen.is_some() {
                    if let Some(execution) = &mut battle.plan_execution {
                        execution.attempts.push(commands::runtime::PlanAttempt {
                            decision: fallback,
                            outcome,
                            fallback: true,
                        });
                    }
                }
            }
        }
        if let Some(rules) = &allied_rules {
            for decision in rules.iter().copied() {
                if supplied.is_none() && tactical.is_some() && self.apply_tactical_proposal(
                    battle, tactical.as_mut(), decision, true, trace.as_deref_mut(),
                ) {
                    continue;
                }
                let outcome = self.apply_ai_decision_from(
                    battle,
                    decision,
                    true,
                    commands::Producer::AlliedRules,
                );
                if let Some(frame) = trace.as_deref_mut() {
                    frame.acknowledge(true, decision, commands::Producer::AlliedRules, outcome);
                }
            }
        }
        battle.ai_trace = trace;
        battle.ai.next_tick = self.tick.saturating_add(battle.ai.tuning.decision_ticks);
        if let Some(step) = &mut battle.ai_step {
            step.output = Some((rules, allied_rules));
            step.tactical = tactical;
        }
    }
    fn apply_tactical_proposal(
        &mut self,
        battle: &mut Battle,
        tactical: Option<&mut commands::runtime::TacticalOrders>,
        fallback: ai::Decision,
        allied: bool,
        trace: Option<&mut crate::battle_ai_ml::trace::DecisionFrame>,
    ) -> bool {
        let Some(tactical) = tactical else {
            return false;
        };
        let Ok(index) = tactical.proposals.binary_search_by_key(&fallback.actor, |proposal| proposal.actor) else {
            return false;
        };
        let proposal = tactical.proposals[index];
        if proposal.order == fallback.order {
            return false;
        }
        let producer = if allied { commands::Producer::AlliedRules } else { commands::Producer::EnemyRules };
        // A failed search can clear the existing path before it reports failure.
        // Preserve that path when the ordinary AI must supply the order instead.
        let prior_motion = matches!(proposal.order, ai::AiOrder::Move(_))
            .then(|| self.units[proposal.actor].motion.clone());
        let outcome = self.apply_ai_decision_from(battle, proposal, allied, producer);
        if !outcome.accepted() {
            if let Some(motion) = prior_motion {
                self.units[proposal.actor].motion = motion;
            }
            return false;
        }
        tactical.accepted.push(proposal);
        if let Some(frame) = trace {
            let side = if allied { &mut frame.allied } else { &mut frame.enemy };
            if let Some(actor) = side.actors.iter_mut().find(|actor| actor.actor == proposal.actor) {
                actor.order = proposal.order;
            }
            frame.acknowledge(allied, proposal, producer, outcome);
        }
        true
    }
    #[cfg(test)]
    fn apply_ai_decision(
        &mut self,
        battle: &mut Battle,
        decision: ai::Decision,
        side: bool,
    ) -> bool {
        self.apply_ai_decision_from(
            battle,
            decision,
            side,
            if side {
                commands::Producer::AlliedRules
            } else {
                commands::Producer::EnemyRules
            },
        )
        .accepted()
    }
    fn apply_ai_decision_from(
        &mut self,
        battle: &mut Battle,
        decision: ai::Decision,
        side: bool,
        producer: commands::Producer,
    ) -> commands::Outcome {
        let (order, destination) = match decision.order {
            ai::AiOrder::Attack(target) => (Order::Attack(target), None),
            ai::AiOrder::Move(p) => (Order::Move, Some(p)),
            ai::AiOrder::Hold => (Order::Hold, None),
            ai::AiOrder::Auto => (Order::Auto, None),
        };
        let request = orders::Request {
            actor: decision.actor,
            order,
            destination,
        };
        let outcome = match orders::validate(
            self,
            &battle.actors,
            request,
            side,
            orders::Replacement::Maintain,
        ) {
            orders::Admission::Rejected => commands::Outcome::Rejected,
            orders::Admission::Unchanged => commands::Outcome::Unchanged,
            orders::Admission::Apply => orders::Executor {
                units: &mut self.units,
                actors: &mut battle.actors,
                world: &self.world,
                rubble: &self.rubble,
                debris: &self.matter.debris,
                bodies: &self.bodies.list,
                tick: self.tick,
            }
            .apply(request, orders::Replacement::Maintain),
        };
        if let Some(capture) = &mut battle.command_capture {
            capture.record(
                battle.ai.next_tick,
                self.tick,
                commands::CommandPhase::AfterMotion,
                producer,
                commands::Command::Order {
                    actor: decision.actor,
                    order,
                    destination,
                },
                outcome,
            );
        }
        outcome
    }
    /// The unit's side: an authored unit's from the layout, a produced
    /// one's from its spawn record (ADR-675).
    pub fn allied(&self, id: usize) -> bool {
        self.unit_def(id).is_some_and(|u| u.allied)
    }
    pub fn start_battle(&mut self) -> Result<(), &'static str> {
        self.execute_battle_lifecycle(commands::BattleLifecycle::StartBattle)
            .map(|_| ())
    }
    /// The same typed executor as CommandRuntime, with the existing UI reason.
    pub fn execute_battle_lifecycle(
        &mut self,
        command: commands::BattleLifecycle,
    ) -> Result<commands::Outcome, &'static str> {
        use commands::{BattleLifecycle, Command, Outcome};
        let result = match command {
            BattleLifecycle::StartBattle => self.apply_start_battle().map(|()| Outcome::Applied),
            BattleLifecycle::FreeControl => self.apply_free_control().map(|()| Outcome::Applied),
            BattleLifecycle::Autonomy { enabled } => {
                if !self.battle_mode() || self.battle.phase != Phase::Setup {
                    Err("Режим ИИ для обеих сторон задаётся до начала боя")
                } else if self.battle.autonomous == enabled {
                    Ok(Outcome::Unchanged)
                } else {
                    self.battle.autonomous = enabled;
                    Ok(Outcome::Applied)
                }
            }
        };
        self.record_player_command(
            Command::BattleLifecycle(command),
            result.unwrap_or(Outcome::Rejected),
        );
        result
    }
    /// Shared preflight for execution and diagnostic replay of a queued start.
    fn battle_start_rejection(&self) -> Option<&'static str> {
        if !self.battle_mode() {
            return Some("Сначала включите режим боя");
        }
        if self.battle.phase != Phase::Setup {
            return Some("Бой уже начат; восстановите расстановку для нового боя");
        }
        if !self
            .units
            .iter()
            .enumerate()
            .any(|(i, u)| u.status.alive && self.allied(i))
            || !self
                .units
                .iter()
                .enumerate()
                .any(|(i, u)| u.status.alive && !self.allied(i))
        {
            return Some("Нужен хотя бы один свой и один вражеский юнит");
        }
        None
    }
    fn apply_start_battle(&mut self) -> Result<(), &'static str> {
        if let Some(error) = self.battle_start_rejection() {
            return Err(error);
        }
        if !self.replica_mode
            && self.units.len() >= 16
            && self.navigation_workers > 1
            && self.navigation_pool.is_none()
        {
            self.set_navigation_workers(self.navigation_workers);
        }
        self.control_inner();
        self.fire_tick = u32::MAX;
        self.patrols_running = true;
        for u in &mut self.units {
            u.motion.route.clear();
            u.motion.stop();
        }
        for id in 0..self.units.len() {
            if self.idle_enemy(id) {
                self.battle.actors[id].order = Order::Hold;
            }
        }
        self.battle.phase = Phase::Fighting;
        self.battle.ai.next_tick = self.tick;
        self.battle.ai.pending = None;
        self.sync_ground_admission();
        Ok(())
    }
    /// Drive the prepared roster without starting AI, combat or victory checks.
    pub fn start_free_control(&mut self) -> Result<(), &'static str> {
        self.execute_battle_lifecycle(commands::BattleLifecycle::FreeControl)
            .map(|_| ())
    }
    fn apply_free_control(&mut self) -> Result<(), &'static str> {
        if !self.battle_mode() || self.battle.phase != Phase::Setup {
            return Err("Свободное управление доступно до начала боя");
        }
        self.control_inner();
        self.fire_tick = u32::MAX;
        self.patrols_running = true;
        for u in &mut self.units {
            u.motion.route.clear();
            u.motion.stop();
        }
        if !self.replica_mode
            && self.units.len() >= 16
            && self.navigation_workers > 1
            && self.navigation_pool.is_none()
        {
            self.set_navigation_workers(self.navigation_workers);
        }
        Ok(())
    }
    pub fn battle_order(&mut self, id: usize, order: Order, destination: Option<[i32; 2]>) -> bool {
        self.execute_battle_command(commands::Command::Order {
            actor: id,
            order,
            destination,
        })
        .accepted()
    }
    /// Opt-in bounded diagnostics. Capture IDs are scoped to this session and
    /// are not authoritative acknowledgements or saved replay input.
    pub fn start_battle_command_capture(&mut self, max_records: usize) -> Result<(), &'static str> {
        if !self.battle_mode() {
            return Err("command capture needs battle mode");
        }
        self.start_command_capture(max_records)
    }
    /// Bounded external input diagnostics for either a range or a battle.
    pub fn start_command_capture(&mut self, max_records: usize) -> Result<(), &'static str> {
        if self.battle.command_capture.is_some() {
            return Err("command capture already active");
        }
        self.battle.command_capture =
            Some(Box::new(commands::Capture::new(self.tick, max_records)?));
        Ok(())
    }
    pub fn finish_battle_command_capture(&mut self) -> Option<commands::CommandTrace> {
        self.finish_command_capture()
    }
    pub fn captured_commands(&self) -> Option<&[commands::Record]> {
        self.battle.command_capture.as_ref().map(|capture| capture.records())
    }
    pub fn finish_command_capture(&mut self) -> Option<commands::CommandTrace> {
        self.battle
            .command_capture
            .take()
            .map(|capture| capture.finish(self.tick))
    }
    pub fn enable_client_outbox(&mut self, enabled: bool) {
        if enabled {
            if self.battle.client_outbox.is_none() {
                self.battle.client_outbox = Some(Vec::with_capacity(64));
            }
        } else {
            self.battle.client_outbox = None;
            self.battle.pending_rail_sites.clear();
            self.battle.rail_failure = None;
        }
    }
    pub fn take_client_outbox(&mut self) -> Vec<commands::Command> {
        for site in &mut self.battle.pending_rail_sites {
            site.sent = true;
        }
        match &mut self.battle.client_outbox {
            Some(outbox) => std::mem::take(outbox),
            None => Vec::new(),
        }
    }
    #[inline]
    pub fn has_client_outbox_pending(&self) -> bool {
        self.battle
            .client_outbox
            .as_ref()
            .is_some_and(|outbox| !outbox.is_empty())
    }
    /// Synchronous player ingress; formation search remains a continuation.
    pub fn execute_battle_command(&mut self, command: commands::Command) -> commands::Outcome {
        self.execute_command(command)
    }
    pub(super) fn queued_order_admitted(&self,actor:usize,order:Order,destination:Option<[i32;2]>)->bool {
        let order = self.expedition_snap(actor, order);
        !matches!(self.manual_order_admission(self.battle.phase,orders::Request{actor,order,destination}),orders::Admission::Rejected)
    }
    pub(super) fn execute_order_continuation(&mut self,command:commands::Command)->commands::Outcome {
        let capture=self.battle.command_capture.take();
        let outbox=self.battle.client_outbox.take();
        let result=self.execute_command(command);
        self.battle.command_capture=capture;
        self.battle.client_outbox=outbox;
        result
    }
    fn manual_order_admission(&self, phase: Phase, request: orders::Request) -> orders::Admission {
        if !self.battle_mode()
            || !(phase == Phase::Fighting
                || phase == Phase::Setup
                    && matches!(
                        request.order,
                        Order::Move
                            | Order::Rally(_)
                            | Order::Hold
                            | Order::Dig(_)
                            | Order::Reclaim(_)
                            | Order::Build(_)
                            | Order::Repair(_)
                            | Order::Support(_)
                            | Order::Pilot { fire: false, .. }
                    ))
        {
            orders::Admission::Rejected
        } else {
            orders::validate(
                self,
                &self.battle.actors,
                request,
                true,
                orders::Replacement::Explicit,
            )
        }
    }
    /// Shared synchronous ingress. Setup tuning and battle orders retain their
    /// own admission rules; external owners schedule this same operation.
    pub fn execute_command(&mut self, command: commands::Command) -> commands::Outcome {
        let (id, order, destination, fallback) = match command {
            commands::Command::Order{actor,order:Order::Build(site),destination:None} if self.greben_build_admitted(actor,site)=>{
                self.clear_order_queue(actor);
                let outcome=self.append_order(actor,super::build_plans::PlannedOrder{order:Order::Build(site),destination:None});
                self.record_player_command(command,outcome);return outcome;
            }
            commands::Command::QueueOrder{actor,order,destination}=>{
                let outcome=self.append_order(actor,super::build_plans::PlannedOrder{order,destination});
                self.record_player_command(command,outcome);return outcome;
            }
            commands::Command::PlaceConstruction{actor,kind,at,queued}=>{
                let outcome=self.place_ordered_construction(actor,kind,at,queued);
                self.record_player_command(command,outcome);return outcome;
            }
            commands::Command::CancelConstruction{site}=>{
                let outcome=self.cancel_construction_plan(site);self.record_player_command(command,outcome);return outcome;
            }
            commands::Command::CancelLastOrder{actor}=>{
                let outcome=self.cancel_last_planned_order(actor);self.record_player_command(command,outcome);return outcome;
            }
            commands::Command::Sculpt {
                at,
                edge,
                material,
                erase,
            } => {
                let outcome = self.sculpt(at, edge, material, erase);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::Gun(input) => {
                let outcome = self.apply_gun_command(input);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::SetPatrols { enabled } => {
                let outcome = if self.patrols_running == enabled {
                    commands::Outcome::Unchanged
                } else {
                    self.patrols_running = enabled;
                    commands::Outcome::Applied
                };
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::ConfigureEnemyAi { tuning } => {
                return self
                    .configure_enemy_ai_command(tuning)
                    .unwrap_or(commands::Outcome::Rejected);
            }
            commands::Command::BattleLifecycle(lifecycle) => {
                return self
                    .execute_battle_lifecycle(lifecycle)
                    .unwrap_or(commands::Outcome::Rejected);
            }
            commands::Command::SetBattleWeapon { actor, weapon } => {
                let outcome = self.apply_battle_weapon(actor, weapon);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::ConfigureWeapon { config } => {
                let outcome = self.configure_weapon(config);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::TuneMaterial {
                material,
                field,
                value,
            } => {
                let outcome = self.tune_material(material, field, value);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::TuneDebris { field, value } => {
                let outcome = self.tune_debris(field, value);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::TuneMotion {
                kind,
                include_gun,
                field,
                value,
            } => {
                let outcome = self.tune_motion(kind, include_gun, field, value);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::UnloadCrawler { actor, dock } => {
                let outcome = self.order_crawler_unload(actor, dock);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::Produce { actor, kind } => {
                let outcome = self.enqueue_product(actor, kind, true);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::Cancel { actor } => {
                let outcome = self.cancel_product(actor, true);
                if outcome.admitted() {
                    self.replication_manual_order(actor, Order::Hold);
                }
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::UpgradeKil { actor } => {
                let outcome = if self.upgrade_kil_inner(actor) {
                    commands::Outcome::Applied
                } else {
                    commands::Outcome::Rejected
                };
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::UpgradeCrawlerDrones { actor } => {
                let outcome = if self.upgrade_crawler_drones_inner(actor) {
                    commands::Outcome::Applied
                } else {
                    commands::Outcome::Rejected
                };
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::SetConstructionQuota { site, quota } => {
                let outcome = if self
                    .construction_site_state(site)
                    .is_some_and(|s| s.allied)
                    && self.set_construction_quota_inner(site, quota)
                {
                    commands::Outcome::Applied
                } else {
                    commands::Outcome::Rejected
                };
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::PlaceSandboxUnit {
                kind,
                allied,
                at,
                yaw,
            } => {
                let rail_order = kind.rail_car() || matches!(
                    kind, RangeUnitKind::RailDepot | RangeUnitKind::RailLoader
                );
                if self.is_replica() && rail_order {
                    let outcome = match self.preview_rail_order(kind, allied, at, yaw) {
                        Ok(site) => {
                            if self.battle.client_outbox.is_some() {
                                self.battle.pending_rail_sites.push(site);
                            }
                            commands::Outcome::Applied
                        }
                        Err(_) => commands::Outcome::Rejected,
                    };
                    // Rejected replica orders can be captured, but never sent.
                    if outcome == commands::Outcome::Rejected {
                        let outbox = self.battle.client_outbox.take();
                        self.record_player_command(command, outcome);
                        self.battle.client_outbox = outbox;
                    } else {
                        self.record_player_command(command, outcome);
                    }
                    return outcome;
                }
                let placed = self.place_sandbox_unit_inner(kind, allied, at, yaw);
                if rail_order {
                    self.battle.rail_receipts.record((kind, allied, at, yaw), placed.err());
                }
                let outcome = if placed.is_ok() {
                    commands::Outcome::Applied
                } else {
                    commands::Outcome::Rejected
                };
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::CreateMiningRegion {
                min,
                max,
                mode,
                delivery,
            } => {
                let outcome = if self
                    .create_mining_region_inner(true, min, max, mode, delivery)
                    .is_some()
                {
                    commands::Outcome::Applied
                } else {
                    commands::Outcome::Rejected
                };
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::RemoveMiningRegion { id } => {
                let outcome = self.remove_mining_region_inner(true, id);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::ConfigureMiningRegion {
                id,
                mode,
                delivery,
                paused,
                finish,
            } => {
                let outcome =
                    self.configure_mining_region_inner(true, id, mode, delivery, paused, finish);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::AssignMiningRegion { actor, region } => {
                let outcome = self.assign_mining_region_inner(true, actor, region);
                self.record_player_command(command, outcome);
                return outcome;
            }
            commands::Command::BuildRail { .. }
            | commands::Command::ToggleRailSwitch { .. }
            | commands::Command::DispatchTrain { .. }
            | commands::Command::QueueRailCar { .. }
            | commands::Command::MountOnRailDeck { .. }
            | commands::Command::ToggleRailBore { .. }
            | commands::Command::AddRailCrossing { .. }
            | commands::Command::ToggleRailLoaderMode { .. }
            | commands::Command::RepairRail { .. }
            | commands::Command::DemolishRail { .. }
            | commands::Command::UnmountFromRailDeck { .. }
            | commands::Command::CoupleTrains { .. }
            | commands::Command::AppendRailStop { .. }
            | commands::Command::UncoupleTrain { .. } => {
                // On a client replica, run read-only pre-validation against `published_rail` /
                // `world` (`P1-4`) before forwarding accepted commands to `SimWorker` via `client_outbox`!
                let outcome = if self.replica_mode {
                    self.validate_rail_command_on_replica(command)
                } else {
                    self.execute_rail_command(command)
                        .unwrap_or(commands::Outcome::Rejected)
                };
                // Never forward rejected replica rail commands into `client_outbox` (`P1-3`),
                // leaving non-rail `record_player_command` outbox semantics untouched.
                if !(self.replica_mode && outcome == commands::Outcome::Rejected) {
                    self.record_player_command(command, outcome);
                }
                return outcome;
            }
            commands::Command::Order {
                actor,
                order,
                destination,
            } => (actor, order, destination, None),
            commands::Command::FormationMove {
                actor,
                destination,
                fallback,
            } => (actor, Order::Move, Some(destination), Some(fallback)),
        };
        let order = self.expedition_snap(id, order);
        let request = orders::Request {
            actor: id,
            order,
            destination,
        };
        let mut outcome = match self.manual_order_admission(self.battle.phase, request) {
            orders::Admission::Rejected => commands::Outcome::Rejected,
            orders::Admission::Unchanged => commands::Outcome::Unchanged,
            orders::Admission::Apply => {
                // A digger out of reach drives to its face; the route
                // is derived, never part of the command (ADR-672).
                let request = match order {
                    Order::Dig(face) => orders::Request { destination: self.dig_approach(id, face), ..request },
                    Order::Reclaim(face) => orders::Request { destination: self.reclaim_approach(id, face), ..request },
                    _ => request,
                };
                // Between ticks, a manual Move uses the current physical rubble.
                let routed = order == Order::Move
                    || matches!(order, Order::Dig(_) | Order::Reclaim(_))
                        && request.destination.is_some();
                if routed && self.rails.is_some() {
                    self.sync_underpass_ref_for(id, request.destination);
                }
                let current = (routed && fallback.is_none()).then(|| self.current_rubble());
                let mut executor = orders::Executor {
                    units: &mut self.units,
                    actors: &mut self.battle.actors,
                    world: &self.world,
                    rubble: current.as_ref().unwrap_or(&self.rubble),
                    debris: &self.matter.debris,
                    bodies: &self.bodies.list,
                    tick: self.tick,
                };
                if let Some(fallback) = fallback {
                    executor.queue(request, fallback)
                } else {
                    executor.apply(request, orders::Replacement::Explicit)
                }
            }
        };
        // An admitted human order takes control from the allied rules AI.
        // Enemy decisions continue; rejected commands never change ownership.
        // Persist the existing team flag so save/replay need no new state.
        // An admitted but unreachable Move also expresses manual ownership.
        if outcome.admitted() && self.battle.autonomous {
            self.battle.autonomous = false;
            self.sync_ground_admission();
            if outcome == commands::Outcome::Unchanged {
                outcome = commands::Outcome::Applied;
            }
        }
        // A new order ends a haul: it decides where to go (ADR-673).
        if outcome.admitted() {
            if self.replication_manual_order(id, order) && outcome == commands::Outcome::Unchanged {
                outcome = commands::Outcome::Applied;
            }
            let had_queue=self.build_plans.queues.contains_key(&(id as u16));
            self.clear_order_queue(id);
            if had_queue && outcome==commands::Outcome::Unchanged {outcome=commands::Outcome::Applied;}
            if let Some(m) = self.mining.as_mut() {
                if m.regions.unit_has_region(id) {
                    // Any explicit manual replacement order (`Hold`, `Move`, `Dig`, `Reclaim`,
                    // `Patrol`) detaches the crawler from region auto-pickup so a retreated
                    // crawler does not drive back into enemy fire upon reaching its destination.
                    m.regions.unit_detached[id] = true;
                    m.reset_leg(id);
                    if outcome == commands::Outcome::Unchanged {
                        outcome = commands::Outcome::Applied;
                    }
                } else if matches!(request.order, Order::Auto) {
                    if let Some(det) = m.regions.unit_detached.get_mut(id) {
                        *det = false;
                    }
                }
            }
        }
        if matches!(
            outcome,
            commands::Outcome::Applied | commands::Outcome::Queued
        ) {
            if let Some(m) = self.mining.as_mut() {
                m.reset_leg(id);
            }
        }
        self.record_player_command(command, outcome);
        outcome
    }
    pub(crate) fn record_player_command(&mut self, command: commands::Command, outcome: commands::Outcome) {
        if outcome.admitted() {
            self.battle.ui_command_epoch = self.battle.ui_command_epoch.wrapping_add(1);
        }
        if let Some(outbox) = &mut self.battle.client_outbox {
            outbox.push(command);
        }
        if let Some(capture) = &mut self.battle.command_capture {
            capture.record(
                self.tick,
                self.tick,
                commands::CommandPhase::BetweenTicks,
                commands::Producer::Player,
                command,
                outcome,
            );
        }
    }
    /// Accept a formation immediately. Route searches begin during motion
    /// ticks, under the existing global start budget, instead of multiplying
    /// one input-frame stall by the selected unit count.
    pub fn battle_group_move(
        &mut self,
        destinations: &[(usize, [i32; 2])],
        fallback: [i32; 2],
    ) -> usize {
        if !self.battle_mode() || !self.battle_movement_active() {
            // A rejected group has no physical effects. Record only the
            // bounded prefix, then count omissions without walking the rest.
            if let Some(capture) = &self.battle.command_capture {
                let count = destinations.len().min(capture.remaining());
                for &(actor, destination) in &destinations[..count] {
                    self.execute_battle_command(commands::Command::FormationMove {
                        actor,
                        destination,
                        fallback,
                    });
                }
                self.battle
                    .command_capture
                    .as_mut()
                    .unwrap()
                    .omit(destinations.len() - count);
            }
            return 0;
        }
        let mut accepted = 0;
        for &(id, target) in destinations {
            accepted += usize::from(
                self.execute_battle_command(commands::Command::FormationMove {
                    actor: id,
                    destination: target,
                    fallback,
                })
                .accepted(),
            );
        }
        accepted
    }
    /// A firing position for `id` on the arc through `natural` around
    /// `target`, a `spacing` from the points its allies hold — where they
    /// drive, or where they stand (ADR-467). Allies lined up with the
    /// target would all drive for the same point before it and jostle
    /// there. The position along the line is kept when it is free;
    /// otherwise the arc is walked a chord of `spacing` at a time, each
    /// count of chords on the positive turn first, up to six each way;
    /// with none free, the position along the line.
    fn firing_point(
        &self,
        id: usize,
        target: [i32; 2],
        natural: [i32; 2],
        spacing: i32,
    ) -> [i32; 2] {
        let side = self.allied(id);
        let held: Vec<[i32; 2]> = self
            .units
            .iter()
            .enumerate()
            .filter(|&(j, u)| j != id && u.status.alive && self.allied(j) == side)
            .map(|(_, u)| {
                u.motion.destination.unwrap_or([
                    u.motion.pos[0].to_int_trunc(),
                    u.motion.pos[2].to_int_trunc(),
                ])
            })
            .collect();
        let free = |p: [i32; 2]| {
            held.iter().all(|h| {
                let (x, z) = (i64::from(p[0] - h[0]), i64::from(p[1] - h[1]));
                x * x + z * z >= i64::from(spacing) * i64::from(spacing)
            })
        };
        let arm = [natural[0] - target[0], natural[1] - target[1]].map(Fx::from_int);
        let radius = arm[0].mul(arm[0]).add(arm[1].mul(arm[1])).sqrt();
        if spacing == 0 || free(natural) || radius < Fx::from_int(spacing) {
            return natural;
        }
        // The angle of a chord of `spacing`, in binary turns: its arc in
        // radians is about the spacing over the radius.
        let chord = Fx::from_int(spacing)
            .div(radius)
            .mul(Fx::from_ratio(fx::angle::FULL, 1))
            .div(Fx::from_ratio(314_159_265, 50_000_000))
            .to_int_trunc();
        let far = [self.size[0] as i32, self.size[2] as i32];
        for k in 1..=6 {
            for sign in [1, -1] {
                let turn = sign * k * chord;
                let (c, s) = (fx::angle::cos(turn), fx::angle::sin(turn));
                let p = [
                    Fx::from_int(target[0])
                        .add(arm[0].mul(c))
                        .sub(arm[1].mul(s))
                        .to_int_trunc(),
                    Fx::from_int(target[1])
                        .add(arm[0].mul(s))
                        .add(arm[1].mul(c))
                        .to_int_trunc(),
                ];
                if (0..2).all(|a| (0..far[a]).contains(&p[a])) && free(p) {
                    return p;
                }
            }
        }
        natural
    }
    /// Project the current muzzle height onto a candidate firing position.
    /// The same terrain test validates a held detour and selects a new flank.
    fn firing_line_clear(
        &self,
        id: usize,
        target: [i32; 3],
        point: [i32; 2],
        muzzle_y: i32,
    ) -> bool {
        let here = self.units[id].motion.pos;
        let above =
            muzzle_y - motion::floor(&self.world, here[0].to_int_trunc(), here[2].to_int_trunc());
        let y = motion::floor(&self.world, point[0], point[1]) + above;
        voxel::los::line_of_sight(
            &self.world,
            (point[0], y, point[1]),
            (target[0], target[1], target[2]),
        )
        .clear
    }
    /// Try short lateral firing positions when a hill hides a target that is
    /// already inside weapon range. This runs only on the pursuit cadence.
    fn visible_flank(
        &self,
        id: usize,
        target: [i32; 3],
        natural: [i32; 2],
        muzzle_y: i32,
        pursuit_ticks: u32,
        spacing: i32,
    ) -> [i32; 2] {
        let here = [
            self.units[id].motion.pos[0].to_int_trunc(),
            self.units[id].motion.pos[2].to_int_trunc(),
        ];
        let vx = Fx::from_int(target[0] - here[0]);
        let vz = Fx::from_int(target[2] - here[1]);
        let length = vx.mul(vx).add(vz.mul(vz)).sqrt().max(Fx::ONE);
        let side = [Fx::ZERO.sub(vz.div(length)), vx.div(length)];
        let start = if (self.tick / pursuit_ticks.max(1) + id as u32) & 1 == 0 {
            1
        } else {
            -1
        };
        let free = |p: [i32; 2]| {
            self.units.iter().enumerate().all(|(other, u)| {
                if other == id || !u.status.alive || self.allied(other) != self.allied(id) {
                    return true;
                }
                let held = u.motion.destination.unwrap_or([
                    u.motion.pos[0].to_int_trunc(),
                    u.motion.pos[2].to_int_trunc(),
                ]);
                let dx = i64::from(p[0] - held[0]);
                let dz = i64::from(p[1] - held[1]);
                dx * dx + dz * dz >= i64::from(spacing) * i64::from(spacing)
            })
        };
        let mut fallback = natural;
        for distance in [180, 320, 500] {
            for sign in [start, -start] {
                let offset = Fx::from_int(distance * sign);
                let candidate = [
                    Fx::from_int(natural[0])
                        .add(side[0].mul(offset))
                        .to_int_trunc(),
                    Fx::from_int(natural[1])
                        .add(side[1].mul(offset))
                        .to_int_trunc(),
                ];
                if candidate[0] < 16
                    || candidate[1] < 16
                    || candidate[0] >= self.size[0] as i32 - 16
                    || candidate[1] >= self.size[2] as i32 - 16
                    || !free(candidate)
                {
                    continue;
                }
                if fallback == natural {
                    fallback = candidate;
                }
                if self.firing_line_clear(id, target, candidate, muzzle_y) {
                    return candidate;
                }
            }
        }
        fallback
    }
    pub fn battle_counts(&self) -> [usize; 2] {
        let mut n = [0; 2];
        for (i, u) in self.units.iter().enumerate() {
            if u.status.alive {
                n[usize::from(!self.allied(i))] += 1;
            }
        }
        n
    }
    /// Health of each command base, when both sides have one. A destroyed
    /// base remains in the layout and reports zero health.
    pub fn battle_base_integrity(&self) -> Option<[i32; 2]> {
        self.layout.as_ref()?;
        let mut health = [None, None];
        for (i, def) in self.roster().enumerate() {
            if def.kind == RangeUnitKind::Base {
                let side = usize::from(!def.allied);
                let unit = self.units.get(i)?;
                let value = if unit.status.alive {
                    unit.integrity
                        .core
                        .mul(Fx::from_int(100))
                        .to_int_trunc()
                        .clamp(1, 100)
                } else {
                    0
                };
                health[side] = Some(health[side].unwrap_or(0).max(value));
            }
        }
        Some([health[0]?, health[1]?])
    }
    #[cfg(test)]
    pub(super) fn battle_tick(&mut self) {
        self.battle_tick_observed(|_| {}, &|_, _| {});
    }
    pub(super) fn battle_tick_observed(
        &mut self,
        mut completed: impl FnMut(&'static str),
        physics: &(impl Fn(usize, &'static str) + Sync),
    ) {
        if !self.battle_mode() {
            return;
        }
        // Move the controller out, never the actors. Damage IDs stay stable.
        let empty = Battle {
            phase: Phase::Setup,
            actors: Vec::new(),
            rounds: Vec::new(),
            waves: Vec::new(),
            impacts: Vec::new(),
            traces: Vec::new(),
            flame_traces: Vec::new(),
            lasers: Vec::new(),
            walker_lasers: Vec::new(),
            razlom_lasers: Vec::new(),
            lightning: Vec::new(),
            laser_config: self.battle.laser_config,
            tuning: self.battle.tuning.clone(),
            shell_config: self.battle.shell_config,
            kinetic_config: self.battle.kinetic_config,
            bullet_config: self.battle.bullet_config,
            flame_config: self.battle.flame_config,
            canister_config: self.battle.canister_config,
            siege_config: self.battle.siege_config,
            nuclear_config: self.battle.nuclear_config,
            energy_config: self.battle.energy_config,
            anni_config: self.battle.anni_config,
            ai: self.battle.ai.clone(),
            autonomous: self.battle.autonomous,
            fire_trace: None,
            shot_audit: None,
            ai_trace: None,
            command_capture: None,
            plan_execution: None,
            ai_step: None,
            wave_held: [0; 2],
            backlog_ages: [0; 3],
            wave_ages: Vec::new(),
            cached_target_aims: Vec::new(),
            client_outbox: None,
            rail_receipts: rail::RailReceipts::default(),
            rail_failure: None,
            pending_rail_sites: Vec::new(),
            published_wave_progress: None,
            ui_command_epoch: 0,
        };
        let mut battle = std::mem::replace(&mut self.battle, empty);
        battle.impacts.clear();
        if let Some(log) = &mut battle.shot_audit {
            log.events.clear();
        }
        battle.traces.clear();
        battle.flame_traces.clear();
        battle.lasers.clear();
        battle.walker_lasers.clear();
        battle.razlom_lasers.clear();
        battle.lightning.clear();
        // A surviving siege head carries its current pulse to the next target.
        for (id, actor) in battle.actors.iter_mut().enumerate() {
            // Old saves may carry a partial machine-gun burst for a commander.
            // Preserve bytes on load and honour its existing reload deadline.
            if actor.burst != 0 && self.units[id].kind == RangeUnitKind::Commander {
                actor.burst = 0;
            }
            if !self.units[id].status.alive || !self.units[id].status.weapon {
                stop_active_beam(actor, self.units[id].kind, self.tick);
                actor.target = None;
                actor.charge = None;
                actor.burst = 0;
            } else if actor
                .target
                .is_some_and(|target| !self.units[target].status.alive)
            {
                actor.target = None;
                if self.units[id].kind != RangeUnitKind::Spider || actor.burst == 0 {
                    if self.units[id].kind == RangeUnitKind::LightningTank {
                        stop_active_beam(actor, self.units[id].kind, self.tick);
                    }
                    actor.charge = None;
                    actor.burst = 0;
                }
                if matches!(actor.order, Order::Attack(_)) {
                    actor.order = Order::Auto;
                }
            }
        }
        if battle.phase == Phase::Fighting {
            self.battle_ai_tick(&mut battle);
            completed("battle_ai");
        }
        if battle.phase == Phase::Fighting
            || battle.phase == Phase::Setup
                && battle
                    .actors
                    .iter()
                    .any(|a| matches!(a.order, Order::Pilot { .. } | Order::Support(_)))
        {
            self.battle_orders(&mut battle, &mut completed, physics);
        } else if battle.phase == Phase::Setup {
            for (unit, actor) in self.units.iter_mut().zip(&mut battle.actors) {
                if !matches!(actor.order, Order::Build(_) | Order::Repair(_) | Order::Dig(_) | Order::Reclaim(_)) {
                    idle_aim::follow(unit, actor, self.turret_limits);
                }
            }
        }
        completed("battle_orders");
        // New live beam deposits must reserve admission before wave/crater work.
        self.reserve_thermal_fragments();
        let revisions: Vec<_> = self.units.iter().map(|u| u.revision).collect();
        self.battle_flight(&mut battle);
        completed("battle_flight");
        self.matter.reserve_damage(
            battle.has_material_work() || self.pending_kinetic_impacts() > 0,
            u64::from(self.tick),
        );
        self.reserve_thermal_fragments();
        self.battle_waves(&mut battle, &mut completed, physics);
        completed("battle_waves");
        for (id, (u, old)) in self.units.iter_mut().zip(revisions).enumerate() {
            if u.revision != old {
                u.refresh_damage(id);
            }
        }
        completed("battle_damage");
        if battle.phase == Phase::Fighting && self.expedition.is_none() && self.frontier.is_none() && !self.layout.as_ref().is_some_and(|layout| layout.endless_battle) {
            // Commander-start scenarios use their authored commanders as the
            // objectives even after factories and other units are constructed.
            let commanders = self.layout.as_ref().and_then(|layout| {
                let own = layout.units.iter().position(|u| u.allied && u.kind == RangeUnitKind::Commander)?;
                let enemy = layout.units.iter().position(|u| !u.allied && u.kind == RangeUnitKind::Commander)?;
                Some([self.units.get(own)?.status.alive, self.units.get(enemy)?.status.alive])
            });
            // A base is the objective itself: an unrelated round still in
            // flight must not postpone the outcome indefinitely.
            if let Some([own, enemy]) = commanders {
                battle.phase = match (own, enemy) {
                    (false, false) => Phase::Draw,
                    (false, true) => Phase::Defeat,
                    (true, false) => Phase::Victory,
                    (true, true) => Phase::Fighting,
                };
            } else if let Some([own, enemy]) = self.battle_base_integrity() {
                // A disabled attacker and two distant garrisons cannot ever
                // reach either base. Keep nearby stationary gunfights alive,
                // but do not leave a whole-map AI battle in Fighting forever.
                let mobile_gun = self.units.iter().any(|u| {
                    u.status.alive
                        && u.status.engine
                        && u.status.weapon
                        && u.motion.can_drive(u.mobility)
                        && !u.kind.emplacement()
                });
                let stationary_target_in_range = !mobile_gun && {
                    self.units.iter().enumerate().any(|(id, u)| {
                        let weapon = match u.kind {
                            RangeUnitKind::Base
                            | RangeUnitKind::PowerPlantT1
                            | RangeUnitKind::PowerPlantT2
                            | RangeUnitKind::PryahaT4
                            | RangeUnitKind::KupelT4
                            | RangeUnitKind::PowerPlantT3
                            | RangeUnitKind::GrebenStorage
                            | RangeUnitKind::KilFactoryT1
                            | RangeUnitKind::KilFactoryT2
                            | RangeUnitKind::KilFactoryT3
                            | RangeUnitKind::KilFactoryT4
                            | RangeUnitKind::SkobaDrone
                            | RangeUnitKind::RailLoco
                            | RangeUnitKind::RailWagon
                            | RangeUnitKind::RailDeck
                            | RangeUnitKind::RailBorer
                            | RangeUnitKind::RailLoader
                            | RangeUnitKind::RailDepot
                            | RangeUnitKind::RailFieldFactory => None,
                            RangeUnitKind::Spider => Some(Weapon::Laser),
                            RangeUnitKind::LightningTank => Some(Weapon::Lightning),
                            RangeUnitKind::EidolonTank | RangeUnitKind::Meridian | RangeUnitKind::EclipseT1 => Some(Weapon::Kinetic),
                            RangeUnitKind::AegisVortexT1 => Some(Weapon::Energy),
                            RangeUnitKind::BehemothT3 => Some(Weapon::Siege),
                            RangeUnitKind::NimbusT4 => Some(Weapon::Annihilation),
                            RangeUnitKind::Iris => Some(Weapon::Energy),
                            RangeUnitKind::Fumarole => Some(Weapon::Blast),
                            RangeUnitKind::Strider => Some(Weapon::MachineGun),
                            RangeUnitKind::TurretT1 => Some(Weapon::Kinetic),
                            RangeUnitKind::TurretT2 => Some(Weapon::Energy),
                            RangeUnitKind::Commander => Some(Weapon::Energy),
                            RangeUnitKind::ArtilleryTurretT3 => Some(Weapon::Siege),
                            RangeUnitKind::NuclearSilo => Some(Weapon::Nuclear),
                            RangeUnitKind::ArtilleryT2 | RangeUnitKind::ArtilleryTurretT2 => {
                                Some(Weapon::Canister)
                            }
                            RangeUnitKind::Artillery => {
                                Some(battle.actors[id].weapon.unwrap_or(Weapon::Blast))
                            }
                            RangeUnitKind::Walker04 | RangeUnitKind::RazlomT3 => {
                                Some(Weapon::Laser)
                            }
                            // An immobilized tank may still switch ammunition.
                            RangeUnitKind::Tank | RangeUnitKind::Crawler => None,
                        };
                        let range = weapon.map_or_else(
                            || {
                                [
                                    Weapon::Blast,
                                    Weapon::Kinetic,
                                    Weapon::Energy,
                                    Weapon::Annihilation,
                                ]
                                .into_iter()
                                .map(|w| {
                                    attack_range(
                                        &battle.tuning,
                                        u.kind,
                                        w,
                                        self.streams.tuning.machine_gun.range,
                                    )
                                })
                                .max()
                                .unwrap_or(0)
                            },
                            |w| {
                                attack_range(
                                    &battle.tuning,
                                    u.kind,
                                    w,
                                    self.streams.tuning.machine_gun.range,
                                )
                            },
                        ) + 128;
                        u.status.alive
                            && u.status.weapon
                            && battle.actors[id].target.is_some_and(|other_id| {
                                self.units.get(other_id).is_some_and(|other| {
                                    other.status.alive
                                        && self.allied(id) != self.allied(other_id)
                                        && {
                                            let dx = i64::from(u.at[0] - other.at[0]);
                                            let dz = i64::from(u.at[2] - other.at[2]);
                                            dx * dx + dz * dz <= i64::from(range) * i64::from(range)
                                        }
                                })
                            })
                    })
                };
                battle.phase = match (own > 0, enemy > 0) {
                    (false, false) => Phase::Draw,
                    (false, true) => Phase::Defeat,
                    (true, false) => Phase::Victory,
                    (true, true)
                        if battle.rounds.is_empty()
                            && battle.waves.is_empty()
                            && !mobile_gun
                            && !stationary_target_in_range
                            && !battle.actors.iter().enumerate().any(|(id, a)| {
                                self.units[id].status.alive
                                    && matches!(a.order, Order::Pilot { .. })
                            }) =>
                    {
                        Phase::Draw
                    }
                    (true, true) => Phase::Fighting,
                };
            } else if battle.rounds.is_empty() && battle.waves.is_empty() {
                battle.phase = match self.battle_counts() {
                    [0, 0] => Phase::Draw,
                    [0, _] => Phase::Defeat,
                    [_, 0] => Phase::Victory,
                    _ => Phase::Fighting,
                };
            }
            if battle.phase != Phase::Fighting {
                for u in &mut self.units {
                    u.motion.stop();
                }
            }
        }
        // Terminal battles cannot execute a future plan. Retaining it made
        // their physical snapshots fail Controller::load's fighting guard.
        if battle.phase != Phase::Fighting {
            battle.ai.pending = None;
        }
        self.battle = battle;
    }
    fn battle_orders(
        &mut self,
        b: &mut Battle,
        mut completed: impl FnMut(&'static str),
        physics: &(impl Fn(usize, &'static str) + Sync),
    ) {
        let stream = self.streams.tuning.machine_gun.clone();
        let flame_stream = self.streams.tuning.flame.clone();
        let support = self.electric_support_counts_for(&b.actors);
        if let Some(trace) = &mut b.fire_trace {
            trace.fill(FireGate::NoTarget);
        }
        let mut bursts = Vec::new();
        let mut cached_laser_boxes: Option<(usize, Vec<([i32; 3], [i32; 3])>)> = None;
        let mut vapor_batch = crate::burst::molten::MoltenVaporBatch::default();
        if b.cached_target_aims.len() > self.units.len() {
            b.cached_target_aims.truncate(self.units.len());
        } else if b.cached_target_aims.len() < self.units.len() {
            b.cached_target_aims.resize_with(self.units.len(), || None);
        }
        let prepass_world_epoch = self.world.mutation_epoch();
        let mut prepass_alive_bits = Vec::new();
        let mut live_alive_bits = Vec::new();
        let prepass: Option<Vec<Option<OrdersPrepass>>> =
            if b.phase == Phase::Fighting && self.navigation_pool.is_some() {
                let unit_len = self.units.len();
                let mut any_damaged_side = [false; 2];
                for (tid, u) in self.units.iter().enumerate() {
                    if u.status.alive && !u.removed.is_empty() {
                        any_damaged_side[usize::from(self.allied(tid))] = true;
                    }
                }
                let mut damaged_aim_actors = 0usize;
                let mut artillery_actors = 0usize;
                for id in 0..unit_len {
                    let u_self = &self.units[id];
                    if !u_self.status.alive || !u_self.status.weapon {
                        continue;
                    }
                    let a = &b.actors[id];
                    if matches!(
                        a.order,
                        Order::Support(_)
                            | Order::Hold
                            | Order::Rally(_)
                            | Order::Dig(_)
                            | Order::Reclaim(_)
                            | Order::Build(_)
                            | Order::Repair(_)
                            | Order::Pilot { .. }
                    ) || u_self.kind == RangeUnitKind::NuclearSilo
                    {
                        continue;
                    }
                    let is_artillery = u_self.kind.artillery();
                    let own_side = self.allied(id);
                    if !is_artillery && !any_damaged_side[usize::from(!own_side)] {
                        continue;
                    }
                    if self.factory_launch_for_order(id, a.order).is_some() {
                        continue;
                    }
                    if a.order.point().is_some() {
                        if is_artillery {
                            artillery_actors += 1;
                            if artillery_actors >= 2 {
                                break;
                            }
                        }
                        continue;
                    }
                    let hostile = |other: usize| {
                        other != id
                            && self.units[other].status.alive
                            && self.allied(other) != own_side
                    };
                    let from = u_self.motion.pos;
                    let target = if let Order::Attack(i) = a.order {
                        if hostile(i) {
                            Some(i)
                        } else {
                            (0..unit_len).filter(|&j| hostile(j)).min_by_key(|&j| {
                                let p = self.units[j].motion.pos;
                                let dx = p[0].sub(from[0]);
                                let dz = p[2].sub(from[2]);
                                (Fx::dist_sq_wide(dx, dz), j)
                            })
                        }
                    } else {
                        (0..unit_len).filter(|&j| hostile(j)).min_by_key(|&j| {
                            let p = self.units[j].motion.pos;
                            let dx = p[0].sub(from[0]);
                            let dz = p[2].sub(from[2]);
                            (Fx::dist_sq_wide(dx, dz), j)
                        })
                    };
                    if let Some(tid) = target {
                        if is_artillery {
                            artillery_actors += 1;
                        }
                        if !self.units[tid].removed.is_empty() {
                            damaged_aim_actors += 1;
                        }
                        if artillery_actors >= 2 || (unit_len >= 16 && damaged_aim_actors >= 4) {
                            break;
                        }
                    }
                }
                if artillery_actors < 2 && !(unit_len >= 16 && damaged_aim_actors >= 4) {
                    None
                } else {
                    use rayon::prelude::*;
                    prepass_alive_bits = pack_alive_bits(&self.units);
                    live_alive_bits.clone_from(&prepass_alive_bits);
                    let allied_flags: Vec<bool> = (0..unit_len).map(|i| self.allied(i)).collect();
                    let launching_flags: Vec<bool> = (0..unit_len)
                        .map(|i| self.factory_launch_for_order(i, b.actors[i].order).is_some())
                        .collect();
                    let units = &self.units;
                    let pool = self.navigation_pool.as_ref().unwrap();
                    {
                        let aims = &mut b.cached_target_aims[..unit_len];
                        let core_hashes: Vec<u64> = units[..unit_len]
                            .iter()
                            .enumerate()
                            .map(|(tid, u)| {
                                if !u.status.alive {
                                    0
                                } else if let Some(entry) =
                                    aims[tid].as_ref().filter(|e| e.matches_geometry_key(u))
                                {
                                    entry.core_hash
                                } else {
                                    core_topology_hash(u)
                                }
                            })
                            .collect();
                        let stale_heavy_targets = aims
                            .iter()
                            .enumerate()
                            .filter(|&(tid, slot)| {
                                let u = &units[tid];
                                u.status.alive
                                    && (!u.removed.is_empty() || !u.seg_removed.is_empty())
                                    && slot.as_ref().is_none_or(|entry| {
                                        !entry.matches_topology_with_hash(u, core_hashes[tid])
                                    })
                            })
                            .count();
                        if stale_heavy_targets >= 2 {
                            pool.install(|| {
                                aims.par_iter_mut().enumerate().for_each(|(tid, slot)| {
                                    let u = &units[tid];
                                    if u.status.alive {
                                        CachedTargetAim::sync_slot_with_hash(
                                            slot,
                                            u,
                                            core_hashes[tid],
                                        );
                                    }
                                });
                            });
                        } else {
                            for (tid, slot) in aims.iter_mut().enumerate() {
                                let u = &units[tid];
                                if u.status.alive {
                                    CachedTargetAim::sync_slot_with_hash(
                                        slot,
                                        u,
                                        core_hashes[tid],
                                    );
                                }
                            }
                        }
                    }
                    let actors = &b.actors;
                    let aims = &b.cached_target_aims[..unit_len];
                    let tuning = &b.tuning;
                    let autonomous = b.autonomous;
                    let shell_config = &b.shell_config;
                    let kinetic_config = &b.kinetic_config;
                    let canister_config = &b.canister_config;
                    let siege_config = &b.siege_config;
                    let nuclear_config = &b.nuclear_config;
                    let energy_config = &b.energy_config;
                    let anni_config = &b.anni_config;
                    let bullet_config = &b.bullet_config;
                    let flame_config = &b.flame_config;
                    let laser_config = &b.laser_config;
                    Some(pool.install(|| {
                        (0..unit_len)
                            .into_par_iter()
                            .map(|id| {
                                let u_self = &units[id];
                                if !u_self.status.alive
                                    || !u_self.status.weapon
                                    || launching_flags[id]
                                {
                                    return None;
                                }
                                let a = &actors[id];
                                if matches!(a.order, Order::Support(_)) {
                                    return None;
                                }
                                let kind = u_self.kind;
                                if kind == RangeUnitKind::NuclearSilo && a.order.point().is_none() {
                                    return None;
                                }
                                let own_side = allied_flags[id];
                                let hostile = |other: usize| {
                                    other != id
                                        && units[other].status.alive
                                        && allied_flags[other] != own_side
                                };
                                let eff_order =
                                    if matches!(a.order, Order::Attack(i) if !hostile(i))
                                        || (a.order == Order::Move
                                            && u_self.motion.destination.is_none()
                                            && !autonomous)
                                    {
                                        Order::Auto
                                    } else {
                                        a.order
                                    };
                                if matches!(
                                    eff_order,
                                    Order::Hold
                                        | Order::Rally(_)
                                        | Order::Dig(_)
                                        | Order::Reclaim(_)
                                        | Order::Build(_)
                                        | Order::Repair(_)
                                ) {
                                    return None;
                                }
                                let from = u_self.motion.pos;
                                let distance = |other: usize| {
                                    let p = units[other].motion.pos;
                                    let dx = p[0].sub(from[0]);
                                    let dz = p[2].sub(from[2]);
                                    Fx::dist_sq_wide(dx, dz)
                                };
                                let target = if kind == RangeUnitKind::NuclearSilo
                                    || eff_order.point().is_some()
                                {
                                    None
                                } else if let Order::Attack(i) = eff_order {
                                    hostile(i).then_some(i)
                                } else {
                                    (0..unit_len)
                                        .filter(|&i| hostile(i))
                                        .min_by_key(|&i| (distance(i), i))
                                };
                                let target_distance = target.map(distance);
                                let Some(weapon) = effective_weapon(
                                    kind,
                                    a.weapon,
                                    eff_order.point().is_some(),
                                    target.map(|tid| units[tid].kind),
                                    tuning,
                                ) else {
                                    return Some(OrdersPrepass {
                                        actor_order: eff_order,
                                        actor_weapon: a.weapon,
                                        target,
                                        target_distance,
                                        aim: None,
                                    });
                                };
                                let config = match weapon {
                                    Weapon::Blast => shell_config,
                                    Weapon::Kinetic => kinetic_config,
                                    Weapon::Canister => canister_config,
                                    Weapon::Siege => siege_config,
                                    Weapon::Nuclear => nuclear_config,
                                    Weapon::Energy => energy_config,
                                    Weapon::Annihilation => anni_config,
                                    Weapon::MachineGun => bullet_config,
                                    Weapon::Flame => flame_config,
                                    Weapon::Laser | Weapon::Lightning => laser_config,
                                };
                                let mut p = if let Some(pt) = eff_order.point() {
                                    pt
                                } else if let Some(other) = target {
                                    let eye = (!units[other].removed.is_empty()).then(|| {
                                        weapons::muzzles(u_self, a.turret.angle)
                                            .first()
                                            .copied()
                                            .unwrap_or(from)
                                    });
                                    aims[other]
                                        .as_ref()
                                        .expect("alive target aim cached in phase 1")
                                        .eval(&units[other], eye)
                                } else {
                                    return Some(OrdersPrepass {
                                        actor_order: eff_order,
                                        actor_weapon: a.weapon,
                                        target,
                                        target_distance,
                                        aim: None,
                                    });
                                };
                                let mut target_velocity = [Fx::ZERO; 3];
                                if let Some(other) = target.filter(|_| {
                                    !matches!(weapon, Weapon::Laser | Weapon::Lightning)
                                        && eff_order.point().is_none()
                                }) {
                                    let velocity = units[other].motion.velocity();
                                    target_velocity = [velocity.x, velocity.y, velocity.z];
                                    if !kind.artillery() {
                                        let time = Fx::sqrt_wide(target_distance.unwrap())
                                            .div(Fx::from_int(config.shell_speed));
                                        p[0] += velocity.x.mul(time).to_int_trunc();
                                        p[2] += velocity.z.mul(time).to_int_trunc();
                                    }
                                }
                                let artillery_aim = kind
                                    .artillery()
                                    .then(|| {
                                        artillery::solve_moving(
                                            u_self,
                                            p,
                                            target_velocity,
                                            weapon,
                                            config,
                                            loft(tuning, weapon),
                                        )
                                    })
                                    .flatten();
                                if let Some(aim) = &artillery_aim {
                                    p = aim.target;
                                }
                                let target_snap = if eff_order.point().is_some() {
                                    None
                                } else {
                                    target.map(|other| (other, UnitAimSnapshot::of(&units[other])))
                                };
                                Some(OrdersPrepass {
                                    actor_order: eff_order,
                                    actor_weapon: a.weapon,
                                    target,
                                    target_distance,
                                    aim: Some(OrdersPrepassAim {
                                        turret_angle: a.turret.angle,
                                        actor_snap: UnitAimSnapshot::of(u_self),
                                        target_snap,
                                        p,
                                        artillery_aim,
                                    }),
                                })
                            })
                            .collect()
                    }))
                }
            } else {
                None
            };
        for id in 0..self.units.len() {
            if b.phase == Phase::Setup
                && !matches!(b.actors[id].order, Order::Pilot { .. } | Order::Support(_))
            {
                if !matches!(b.actors[id].order, Order::Build(_) | Order::Repair(_) | Order::Dig(_) | Order::Reclaim(_)) {
                    idle_aim::follow(&mut self.units[id], &mut b.actors[id], self.turret_limits);
                }
                continue;
            }
            if !self.units[id].status.alive || !self.units[id].status.weapon {
                record_gate(&mut b.fire_trace, id, FireGate::Disabled);
                b.actors[id].charge = None;
                b.actors[id].burst = 0;
                b.actors[id].target = None;
                continue;
            }
            let kind = self.units[id].kind;
            if self.factory_launch_for_order(id, b.actors[id].order).is_some() {
                // The marker is not a firing target. Keep the visible turret
                // aligned with the chassis throughout the physical exit.
                let head = self.units[id].motion.drive.head;
                b.actors[id].turret = crate::turret::Traverse::new(head);
                self.units[id].update_pose(head);
                b.actors[id].target = None;
                continue;
            }
            if let Order::Support(target) = b.actors[id].order {
                let valid = target < self.units.len()
                    && target != id
                    && self.units[target].status.alive
                    && self.units[target].kind == RangeUnitKind::LightningTank
                    && self.allied(id) == self.allied(target);
                if !valid {
                    b.actors[id].order = Order::Hold;
                    self.units[id].motion.stop();
                    continue;
                }
                let from = self.units[id].motion.pos.map(Fx::to_int_trunc);
                let to = self.units[target].motion.pos.map(Fx::to_int_trunc);
                let dx = i64::from(to[0] - from[0]);
                let dz = i64::from(to[2] - from[2]);
                let distance = ((dx * dx + dz * dz) as u64).isqrt().max(1) as i64;
                if distance > i64::from(ELECTRIC_LINK_RANGE) {
                    idle_aim::follow(&mut self.units[id], &mut b.actors[id], self.turret_limits);
                    let can_reposition = self.units[id].status.alive
                        && self.units[id].status.engine
                        && self.units[id].motion.can_drive(self.units[id].mobility)
                        && !self.units[id].kind.emplacement();
                    if can_reposition
                        && (self.tick % 20 == 0 || self.units[id].motion.destination.is_none())
                    {
                        let back = 120i64.min(distance);
                        self.units[id].motion.queue_move(
                            &self.world,
                            [
                                to[0] - (dx * back / distance) as i32,
                                to[2] - (dz * back / distance) as i32,
                            ],
                        );
                    }
                } else {
                    if self.units[id].motion.destination.is_some() {
                        self.units[id].motion.stop();
                    }
                    if self.units[id].status.engine
                        && self.units[target].status.weapon
                        && self.tick % 2 == 0
                    {
                        let angle = fx::angle::atan2(
                            Fx::from_int(to[2] - from[2]).raw(),
                            Fx::from_int(to[0] - from[0]).raw(),
                        );
                        b.actors[id].turret.step(angle, self.turret_limits);
                        self.units[id].update_pose(b.actors[id].turret.angle);
                        let muzzle = weapons::muzzles(&self.units[id], b.actors[id].turret.angle)
                            .first()
                            .copied()
                            .unwrap_or_else(|| {
                                aim_point_cached(&self.units, &mut b.cached_target_aims, id, None)
                                    .map(Fx::from_int)
                            });
                        b.lightning.push(weapons::Trace {
                            from: muzzle,
                            to: aim_point_cached(&self.units, &mut b.cached_target_aims, target, None)
                                .map(Fx::from_int),
                            hit: true,
                            serial: self.tick.wrapping_mul(31).wrapping_add(id as u32),
                        });
                    }
                }
                stop_active_beam(&mut b.actors[id], kind, self.tick);
                b.actors[id].target = None;
                continue;
            }
            // Each arm bearing traverses independently. A shared pitched
            // crown would move all sockets even when only one arm is aiming.
            if kind == RangeUnitKind::Walker04 {
                b.actors[id].elevation = crate::turret::Traverse::new(0);
                self.units[id].turret_pitch = 0;
                self.units[id].update_pose(b.actors[id].turret.angle);
            }
            let from = self.units[id].motion.pos;
            let distance = |other: usize| {
                let p = self.units[other].motion.pos;
                let dx = p[0].sub(from[0]);
                let dz = p[2].sub(from[2]);
                Fx::dist_sq_wide(dx, dz)
            };
            let hostile = |other: usize| {
                other != id
                    && self.units[other].status.alive
                    && self.allied(other) != self.allied(id)
            };
            let a = &mut b.actors[id];
            if kind == RangeUnitKind::NuclearSilo && a.order.point().is_none() {
                record_gate(&mut b.fire_trace, id, FireGate::Hold);
                a.target = None;
                a.charge = None;
                continue;
            }
            if matches!(a.order, Order::Attack(i) if !hostile(i))
                || (a.order == Order::Move
                    && self.units[id].motion.destination.is_none()
                    && !b.autonomous)
            {
                a.order = Order::Auto;
            }
            if matches!(a.order, Order::Hold | Order::Rally(_) | Order::Dig(_) | Order::Reclaim(_) | Order::Build(_) | Order::Repair(_)) {
                if !matches!(a.order, Order::Build(_) | Order::Repair(_) | Order::Dig(_) | Order::Reclaim(_)) {
                    idle_aim::follow(&mut self.units[id], a, self.turret_limits);
                }
                if matches!(a.order, Order::Dig(_) | Order::Reclaim(_)) {
                    self.units[id].relax_commander_arms(a.turret.angle);
                }
                record_gate(&mut b.fire_trace, id, FireGate::Hold);
                if kind == RangeUnitKind::LightningTank {
                    stop_active_beam(a, kind, self.tick);
                }
                a.target = None;
                continue;
            }
            // Only the convoy has a restricted automatic engagement list.
            // An explicit Attack can still designate a distant reserve.
            let convoy = self.expedition.is_some() && self.allied(id)
                && matches!(a.order, Order::Auto | Order::Move);
            let actor_prepass = prepass
                .as_ref()
                .and_then(|list| list[id].as_ref())
                .filter(|pre| {
                    !convoy && self.world.mutation_epoch() == prepass_world_epoch
                        && live_alive_bits == prepass_alive_bits
                        && a.order == pre.actor_order
                });
            let (mut target, mut target_distance) = if let Some(pre) = actor_prepass {
                (pre.target, pre.target_distance)
            } else {
                let target = if kind == RangeUnitKind::NuclearSilo
                    || a.order.point().is_some()
                {
                    None // A ground shot and a pilot aim both have explicit coordinates.
                } else if let Order::Attack(i) = a.order {
                    hostile(i).then_some(i)
                } else {
                    (0..self.units.len())
                        .filter(|&i| hostile(i) && (!convoy || self.expedition_contact(i, distance(i))))
                        .min_by_key(|&i| (distance(i), i))
                };
                (target, target.map(distance))
            };
            let gun = fire_lane::Gun::new(
                kind, a.order, &b.tuning, &b.kinetic_config, &b.energy_config,
            );
            // The parallel pass supplies a preferred target. Only the serial
            // phase sees all current body poses and damage. A fallback cannot
            // reuse the old prepass aim (the target snapshot check below).
            if let (Some(gun), Some(primary), Some(d)) = (gun, target, target_distance) {
                let automatic = !matches!(a.order, Order::Attack(_)) || b.autonomous || !self.allied(id);
                if automatic && gun.in_range(d)
                    && gun.predicted(self, id, a, primary, d, &mut b.cached_target_aims, false)
                        == fire_lane::Lane::Friendly {
                    let candidates = (0..self.units.len())
                        .filter(|&i| i != primary && hostile(i))
                        .map(|i| (distance(i), i))
                        .filter(|&(d, i)| gun.in_range(d) && (self.expedition.is_none()
                            || !self.allied(id) || self.expedition_contact(i, d)))
                        .collect();
                    let fallback = fire_lane::alternate(a.target, primary, candidates, |i, d| {
                        gun.predicted(self, id, a, i, d, &mut b.cached_target_aims, true)
                            == fire_lane::Lane::Clear
                    });
                    (target, target_distance) = fallback.unzip();
                    if target.is_none() {
                        record_gate(&mut b.fire_trace, id, FireGate::Hold);
                    }
                }
            }
            // Old saves may cache the nearest hostile alongside a ground
            // order. Drop the stale ID without invalidating the FIFO ticket.
            // Committing a different order already resets the charge.
            let target_changed = a.target != target && a.order.point().is_none();
            if target_changed {
                if kind != RangeUnitKind::Spider || a.burst == 0 {
                    a.charge = None;
                }
                a.pursuit = 0;
            }
            a.target = target;
            // A tank loads for what it aims at (ADR-456).
            let Some(weapon) = effective_weapon(
                kind,
                a.weapon,
                a.order.point().is_some(),
                target.map(|id| self.units[id].kind),
                &b.tuning,
            ) else {
                record_gate(&mut b.fire_trace, id, FireGate::Hold);
                a.target = None;
                idle_aim::follow(&mut self.units[id], a, self.turret_limits);
                continue;
            };
            let mut range = attack_range(&b.tuning, kind, weapon, stream.range);
            if weapon == Weapon::Lightning {
                range = supported_lightning(support[id]).range;
            } else if weapon == Weapon::Flame {
                range = flame_stream.range;
            }
            // Borrow individual config fields independently of the mutable actor.
            let config = match weapon {
                Weapon::Blast => &b.shell_config,
                Weapon::Kinetic => &b.kinetic_config,
                Weapon::Canister => &b.canister_config,
                Weapon::Siege => &b.siege_config,
                Weapon::Nuclear => &b.nuclear_config,
                Weapon::Energy => &b.energy_config,
                Weapon::Annihilation => &b.anni_config,
                Weapon::MachineGun => &b.bullet_config,
                Weapon::Flame => &b.flame_config,
                Weapon::Laser | Weapon::Lightning => &b.laser_config,
            };
            if a.order.point().is_none() && target.is_none() {
                stop_active_beam(a, kind, self.tick);
                idle_aim::follow(&mut self.units[id], a, self.turret_limits);
                continue;
            }
            let prepass_aim = actor_prepass
                .filter(|pre| a.weapon == pre.actor_weapon)
                .and_then(|pre| pre.aim.as_ref())
                .filter(|pre_aim| {
                    a.turret.angle == pre_aim.turret_angle
                        && pre_aim.actor_snap.matches(&self.units[id])
                        && match pre_aim.target_snap.as_ref() {
                            None => a.order.point().is_some(),
                            Some((other, snap)) => {
                                target == Some(*other) && snap.matches(&self.units[*other])
                            }
                        }
                });
            let (p, artillery_aim) = if let Some(pre_aim) = prepass_aim {
                (pre_aim.p, pre_aim.artillery_aim)
            } else {
                let mut p = if let Some(p) = a.order.point() {
                    p
                } else {
                    let other = target.expect("target checked above");
                    let eye = (!self.units[other].removed.is_empty()).then(|| {
                        weapons::muzzles(&self.units[id], a.turret.angle)
                            .first()
                            .copied()
                            .unwrap_or(from)
                    });
                    aim_point_cached(&self.units, &mut b.cached_target_aims, other, eye)
                };
                let mut target_velocity = [Fx::ZERO; 3];
                if let Some(other) = target.filter(|_| {
                    !matches!(weapon, Weapon::Laser | Weapon::Lightning)
                        && a.order.point().is_none()
                }) {
                    let u = &self.units[other];
                    let velocity = u.motion.velocity();
                    target_velocity = [velocity.x, velocity.y, velocity.z];
                    if !kind.artillery() {
                        let time = Fx::sqrt_wide(distance(other)).div(Fx::from_int(config.shell_speed));
                        p[0] += velocity.x.mul(time).to_int_trunc();
                        p[2] += velocity.z.mul(time).to_int_trunc();
                    }
                }
                // Traverse independently of the hull and before entering range,
                // so a moving unit does not wait to begin slewing its turret.
                let artillery_aim = kind
                    .artillery()
                    .then(|| {
                        artillery::solve_moving(
                            &self.units[id],
                            p,
                            target_velocity,
                            weapon,
                            config,
                            loft(&b.tuning, weapon),
                        )
                    })
                    .flatten();
                if let Some(aim) = &artillery_aim {
                    p = aim.target;
                }
                (p, artillery_aim)
            };
            let dx = Fx::from_int(p[0]).sub(from[0]);
            let dz = Fx::from_int(p[2]).sub(from[2]);
            let angle = artillery_aim
                .as_ref()
                .map_or_else(|| fx::angle::atan2(dz.raw(), dx.raw()), |aim| aim.yaw);
            let tactical_distance = if a.order.point().is_some() {
                Fx::dist_sq_wide(dx, dz)
            } else {
                target_distance.unwrap_or_else(|| Fx::dist_sq_wide(dx, dz))
            };
            let in_range = tactical_distance <= Fx::from_int(range).sq_u128();
            let commander_facing = kind != RangeUnitKind::Commander || !in_range
                || self.units[id].commander_face(p);
            let tracking = (kind == RangeUnitKind::Spider)
                .then(|| motion::spider_tuning().laser_tracking)
                .flatten();
            let yaw_limits = tracking.map_or(self.turret_limits, |t| {
                crate::turret::Limits::of(t.yaw, crate::TICKS_PER_SECOND)
            });
            let travel_aim = !kind.emplacement() && !in_range
                && !matches!(a.order, Order::Attack(_) | Order::Pilot { .. })
                && a.order.point().is_none() && a.charge.is_none() && a.burst == 0;
            let mut walker_goals = None;
            if travel_aim {
                idle_aim::follow(&mut self.units[id], a, self.turret_limits);
            } else {
                if kind == RangeUnitKind::NuclearSilo {
                    // A silo launches freely into its ballistic arc; no traversing barrel.
                    a.turret.angle = angle;
                    a.turret.rate = 0;
                } else {
                    let desired = if kind == RangeUnitKind::Commander && !in_range {
                        self.units[id].motion.drive.head
                    } else { angle };
                    a.turret.step(desired, yaw_limits);
                }
                if let Some(aim) = &artillery_aim {
                    a.elevation.step(aim.pitch, self.turret_limits);
                    let pitch = fx::angle::diff(a.elevation.angle, 0);
                    let bounded = pitch.clamp(-fx::angle::QUARTER, fx::angle::QUARTER);
                    if pitch != bounded {
                        a.elevation.rate = 0;
                        a.elevation.angle = fx::angle::norm(bounded);
                    }
                    self.units[id].turret_pitch = bounded;
                }
                completed("orders_misc");
                if kind == RangeUnitKind::Commander {
                    let aim = if in_range { p } else {
                        let head = self.units[id].motion.drive.head;
                        [from[0].add(fx::angle::cos(head).mul(Fx::from_int(300))).to_int_trunc(),
                         from[1].to_int_trunc() + 60,
                         from[2].add(fx::angle::sin(head).mul(Fx::from_int(300))).to_int_trunc()]
                    };
                    self.units[id].set_arm_targets([aim, aim, [0, 0, 0], [0, 0, 0]], a.turret.angle);
                } else if kind == RangeUnitKind::Walker04 {
                    // Begin slewing all four arms while approaching and charging,
                    // not only on the tick after the charge has completed.
                    let mut targets = [p; 4];
                    if !matches!(a.order, Order::Attack(_)) && a.order.point().is_none() {
                        let candidate_ids: Vec<usize> = self.units.iter().enumerate()
                            .filter(|(other, unit)| unit.status.alive && Some(*other) != target
                                && self.allied(*other) != self.allied(id)
                                && { let dx = unit.motion.pos[0].sub(from[0]); let dz = unit.motion.pos[2].sub(from[2]);
                                    Fx::dist_sq_wide(dx, dz) <= Fx::from_int(range).sq_u128() })
                            .map(|(other, _)| other).collect();
                        let alternatives: Vec<[i32; 3]> = candidate_ids
                            .into_iter()
                            .map(|other| aim_point_cached(&self.units, &mut b.cached_target_aims, other, None))
                            .collect();
                        for (arm, target) in targets.iter_mut().enumerate().skip(1) {
                            if !alternatives.is_empty() { *target = alternatives[(arm - 1) % alternatives.len()]; }
                        }
                    }
                    walker_goals = Some(targets);
                    self.units[id].set_arm_targets(targets, a.turret.angle);
                } else {
                    self.units[id].update_pose(a.turret.angle);
                }
            }
            completed("orders_pose");
            // Acquisition/AI/UI use horizontal actor-centre distance, not
            // a selected body cell or the projectile's predicted intercept.
            // Direct rounds need a clear line. Siege lasers can melt hard
            // cover, but should change position instead of indefinitely
            // burning foliage or firing into terrain that cannot melt.
            // Explicit point orders retain their ordinary physical contacts.
            completed("orders_misc");
            let blocked_direct = in_range
                && matches!(
                    weapon,
                    Weapon::MachineGun
                        | Weapon::Flame
                        | Weapon::Kinetic
                        | Weapon::Energy
                        | Weapon::Laser
                        | Weapon::Lightning
                )
                && !kind.emplacement()
                && a.order.point().is_none()
                && weapons::muzzles(&self.units[id], a.turret.angle)
                    .first()
                    .is_some_and(|muzzle| {
                        if weapon == Weapon::Laser {
                            return laser_requires_flank(
                                &self.world,
                                &self.matter.economy.mats,
                                *muzzle,
                                p,
                            );
                        }
                        !voxel::los::line_of_sight(
                            &self.world,
                            (
                                muzzle[0].to_int_trunc(),
                                muzzle[1].to_int_trunc(),
                                muzzle[2].to_int_trunc(),
                            ),
                            (p[0], p[1], p[2]),
                        )
                        .clear
                    });
            completed("orders_los");
            if !in_range || blocked_direct {
                record_gate(&mut b.fire_trace, id, FireGate::Approach);
                stop_active_beam(a, kind, self.tick);
                a.charge = None;
                if kind.emplacement() {
                    continue;
                }
                // The player's commander defends from its position by default.
                // Only an explicit attack may turn a distant target into pursuit;
                // AI-controlled commanders retain their ordinary behaviour.
                if (kind == RangeUnitKind::Commander || convoy) && self.allied(id)
                    && !b.autonomous && a.order == Order::Auto {
                    continue;
                }
                // A move order owns its route. Track and fire at hostiles that
                // enter range, but never turn the move into an attack pursuit.
                if a.order == Order::Move || matches!(a.order, Order::Pilot { .. }) {
                    continue;
                }
                let can_reposition = self.units[id].status.alive
                    && self.units[id].status.engine
                    && self.units[id].motion.can_drive(self.units[id].mobility);
                if !can_reposition {
                    continue;
                }
                if self.tick >= a.pursuit {
                    a.pursuit = self.tick + b.tuning.pursuit_ticks;
                    // A kilometre search may need several slices. Reissuing
                    // move_to here discarded its frontier every pursuit
                    // period and the distant target could never be reached.
                    if self.units[id].motion.searching() && !target_changed {
                        continue;
                    }
                    if b.autonomous && self.units[id].motion.recovering() && !target_changed {
                        continue;
                    }
                    let needs_detour = self.units[id].motion.blocked;
                    let length = Fx::hypot(dx, dz).max(Fx::ONE);
                    let road_goal = if b.autonomous
                        && target.is_some_and(|other| self.units[other].kind == RangeUnitKind::Base)
                        && length > Fx::from_int(range * 2)
                    {
                        self.layout.as_ref().and_then(|layout| {
                            ai::road_waypoint(
                                &layout.roads,
                                [from[0].to_int_trunc(), from[2].to_int_trunc()],
                                [p[0], p[2]],
                            )
                        })
                    } else {
                        None
                    };
                    // Follow a short road leg to arrival. Reissuing an order
                    // for a moving siege unit would throw away its frontier.
                    if road_goal.is_some()
                        && !target_changed
                        && !needs_detour
                        && self.units[id].motion.destination.is_some_and(|old| {
                            let here = [from[0].to_int_trunc(), from[2].to_int_trunc()];
                            let x = i64::from(here[0] - old[0]);
                            let z = i64::from(here[1] - old[1]);
                            x * x + z * z > 160 * 160
                        })
                    {
                        continue;
                    }
                    // Aim for a firing position before the target hull, never its occupied centre.
                    // A live route to a still usable firing point owns its
                    // destination. A brief blocked step asks navigation to
                    // repair that route, not to alternate the flank again.
                    let mut cached_muzzle_y: Option<i32> = None;
                    let mut old_line_clear: Option<([i32; 2], bool)> = None;
                    let retained_point = self.units[id].motion.destination.filter(|old| {
                        if target_changed || road_goal.is_some() {
                            return false;
                        }
                        let x = i64::from(old[0]) - i64::from(p[0]);
                        let z = i64::from(old[1]) - i64::from(p[2]);
                        if x * x + z * z > i64::from(range) * i64::from(range) {
                            return false;
                        }
                        let muzzle_y = *cached_muzzle_y.get_or_insert_with(|| {
                            weapons::muzzles(&self.units[id], a.turret.angle)
                                .first()
                                .map_or(from[1].to_int_trunc(), |m| m[1].to_int_trunc())
                        });
                        let clear = self.firing_line_clear(id, p, *old, muzzle_y);
                        old_line_clear = Some((*old, clear));
                        clear
                    });
                    let standoff = if blocked_direct && weapon != Weapon::Laser {
                        (range / 3).min(200)
                    } else {
                        range * b.tuning.standoff_milli / 1000
                    };
                    let approach = length.sub(Fx::from_int(standoff)).max(Fx::ZERO).div(length);
                    let dest = [
                        from[0].add(dx.mul(approach)).to_int_trunc(),
                        from[2].add(dz.mul(approach)).to_int_trunc(),
                    ];
                    completed("orders_approach");
                    let dest = if let Some(old) = retained_point {
                        completed("orders_firing_point");
                        old
                    } else {
                        let dest =
                            self.firing_point(id, [p[0], p[2]], dest, b.tuning.firing_spacing);
                        completed("orders_firing_point");
                        if blocked_direct || needs_detour && road_goal.is_none() {
                            let muzzle_y = *cached_muzzle_y.get_or_insert_with(|| {
                                weapons::muzzles(&self.units[id], a.turret.angle)
                                    .first()
                                    .map_or(from[1].to_int_trunc(), |m| m[1].to_int_trunc())
                            });
                            self.visible_flank(
                                id,
                                p,
                                dest,
                                muzzle_y,
                                b.tuning.pursuit_ticks,
                                b.tuning.firing_spacing,
                            )
                        } else {
                            dest
                        }
                    };
                    completed("orders_flank");
                    // Keep a usable firing position when our own detour changes
                    // the approach angle. Comparing the new radial point with
                    // the old one replanned even against a stationary target.
                    // A moving target still invalidates it on leaving its reach.
                    let dest = road_goal.unwrap_or(dest);
                    // A checked local prefix is a committed leg of the same
                    // firing approach. Our changing angle must not replace it
                    // with a nearby flank before its endpoint is reached.
                    let motion = &self.units[id].motion;
                    let following_prefix = blocked_direct
                        && motion.partial_path
                        && motion.cursor < motion.path.len()
                        && motion.destination.is_some_and(|old| {
                            let x = i64::from(p[0]) - i64::from(old[0]);
                            let z = i64::from(p[2]) - i64::from(old[1]);
                            x * x + z * z <= i64::from(range) * i64::from(range)
                        });
                    let may_reissue = needs_detour
                        || target_changed
                        || self.units[id].motion.destination != Some(dest);
                    let changed = if !may_reissue {
                        false
                    } else if road_goal.is_some() {
                        true
                    } else if following_prefix && !target_changed && !needs_detour {
                        false
                    } else {
                        target_changed
                            || needs_detour
                            || (blocked_direct && self.units[id].motion.destination.is_none())
                            || self.units[id].motion.destination.is_none_or(|old| {
                                let x = i64::from(p[0]) - i64::from(old[0]);
                                let z = i64::from(p[2]) - i64::from(old[1]);
                                // The fallback may still have no firing line.
                                // Only a visible lateral point can use the full
                                // weapon reach rather than the radial standoff.
                                let reach = if blocked_direct && weapon != Weapon::Laser {
                                    let clear = match old_line_clear {
                                        Some((prev, clear)) if prev == old => clear,
                                        _ => {
                                            let muzzle_y = *cached_muzzle_y.get_or_insert_with(|| {
                                                weapons::muzzles(&self.units[id], a.turret.angle)
                                                    .first()
                                                    .map_or(from[1].to_int_trunc(), |m| {
                                                        m[1].to_int_trunc()
                                                    })
                                            });
                                            self.firing_line_clear(id, p, old, muzzle_y)
                                        }
                                    };
                                    if clear {
                                        range
                                    } else {
                                        200
                                    }
                                } else {
                                    range
                                };
                                x * x + z * z > i64::from(reach) * i64::from(reach)
                            })
                    };
                    // Reissuing the identical firing point cannot improve a
                    // live route or its sight line. It only restarts work from
                    // a moved origin and can send the hull back into a pocket.
                    // A block or a different target still needs a fresh search.
                    if changed && may_reissue {
                        completed("orders_retarget_setup");
                        // A fine search starts here while what the motion
                        // phase left of the tick's start allowance holds a
                        // whole start slice; past it, it is set up unwalked
                        // and the next tick's start shares walk it, reading
                        // the hulls near it then (ADR-691).
                        let slice = self.navigation.search_nodes_per_tick;
                        let walk = self.fine_start_left >= slice;
                        let others: Vec<_> = if walk {
                            let mut others: Vec<_> = self
                                .units
                                .iter()
                                .enumerate()
                                .filter(|(i, _)| *i != id)
                                .map(|(_, u)| motion::Obstacle::of_unit(u))
                                .collect();
                            self.append_large_debris_obstacles(&mut others);
                            others
                        } else {
                            Vec::new()
                        };
                        let u = &mut self.units[id];
                        // Under way, the hull drives on while the new
                        // route is searched (ADR-462). A whole-map search
                        // begins with no work in the orders phase; the
                        // next tick's continuation walks it under the
                        // shared allowance (ADR-680).
                        u.motion.allow_coarse(Some(0));
                        u.motion.defer_fine(!walk);
                        u.motion.retarget_observed(
                            &self.world,
                            dest,
                            &u.body,
                            &others,
                            &self.rubble,
                            |phase| {
                                completed(match phase {
                                    "plan_coarse" => "orders_retarget_coarse",
                                    "plan_target" => "orders_retarget_target",
                                    "plan_prepare" => "orders_retarget_prepare",
                                    "plan_direct" | "plan_reverse" | "plan_hull_detour" => "orders_retarget_direct",
                                    "plan_fine" => "orders_retarget_fine",
                                    _ => unreachable!("unknown pursuit route phase"),
                                });
                            },
                        );
                        self.units[id].motion.allow_coarse(None);
                        if self.units[id].motion.walked_start() {
                            self.fine_start_left -= slice;
                        }
                        self.units[id].motion.defer_fine(false);
                        completed("orders_retarget");
                    }
                }
                continue;
            }
            let laser_aim = if weapon == Weapon::Laser {
                let tuning = motion::spider_tuning();
                let muzzle = weapons::muzzles(&self.units[id], a.turret.angle)
                    .first()
                    .copied()
                    .unwrap_or(from);
                let desired = if a.order.point().is_some() {
                    p
                } else {
                    spider_laser_aim(&self.world, muzzle, p, a.burst, tuning)
                };
                if let Some(t) = tracking {
                    let limit = t.elevation_limit_degrees * fx::angle::FULL / 360;
                    let pitch = spider_laser_pitch(&self.units[id], desired).clamp(-limit, limit);
                    a.elevation.step(
                        pitch,
                        crate::turret::Limits::of(t.elevation, crate::TICKS_PER_SECOND),
                    );
                    let bounded = fx::angle::diff(a.elevation.angle, 0).clamp(-limit, limit);
                    if bounded != fx::angle::diff(a.elevation.angle, 0) {
                        a.elevation.rate = 0;
                    }
                    a.elevation.angle = fx::angle::norm(bounded);
                    self.units[id].turret_pitch = fx::angle::diff(a.elevation.angle, 0);
                }
                desired
            } else {
                p
            };
            if matches!(a.order, Order::Pilot { fire: false, .. }) {
                record_gate(&mut b.fire_trace, id, FireGate::Hold);
                stop_active_beam(a, kind, self.tick);
                a.charge = None;
                continue;
            }
            if matches!(
                kind,
                RangeUnitKind::ArtilleryTurretT2 | RangeUnitKind::ArtilleryTurretT3
            ) && self.is_mounted_on_rail(id)
                && !self.rail_artillery_braced(id)
            {
                record_gate(&mut b.fire_trace, id, FireGate::Hold);
                a.charge = None;
                continue;
            }

            if self.tick < a.next {
                record_gate(&mut b.fire_trace, id, FireGate::Reload);
                continue;
            }
            if kind != RangeUnitKind::Walker04
                && tracking.is_none()
                && (!a.turret.aligned(angle, yaw_limits)
                    || !commander_facing
                    || (kind == RangeUnitKind::Commander && self.units[id].arm_targets.is_some_and(|targets| {
                        (0..3).any(|axis| (i64::from(targets[0][axis]) - i64::from(p[axis])).abs() > 20)
                    }))
                    || artillery_aim.as_ref().is_some_and(|aim| {
                        !a.elevation.aligned(aim.pitch, self.turret_limits)
                            || !artillery::same_direction(a.turret.angle, aim.yaw)
                            || !artillery::same_direction(self.units[id].turret_pitch, aim.pitch)
                    }))
            {
                record_gate(&mut b.fire_trace, id, FireGate::Aiming);
                continue;
            }
            if weapon == Weapon::Lightning {
                record_gate(&mut b.fire_trace, id, FireGate::Beam);
                if let Some(from) = weapons::muzzles(&self.units[id], a.turret.angle)
                    .first()
                    .copied()
                {
                    let electric = supported_lightning(support[id]);
                    let trace = self.laser_ray_cached_batched(
                        from,
                        p,
                        Some(id),
                        id,
                        &mut cached_laser_boxes,
                        &electric,
                        config,
                        Some(&mut vapor_batch),
                        (&mut completed, physics),
                    );
                    if prepass.is_some() {
                        live_alive_bits = pack_alive_bits(&self.units);
                    }
                    b.lightning.push(trace);
                    // At most three secondary contacts, on four ticks per
                    // burst. Every arc uses ordinary occlusion and shields.
                    if trace.hit && a.burst % 4 == 0 {
                        let mut end = trace.to;
                        let at = end.map(Fx::to_int_trunc);
                        let mut source = self.units.iter().enumerate().find_map(|(other, unit)| {
                            (other != id
                                && unit.status.alive
                                && self.allied(other) != self.allied(id)
                                && unit.solid(at))
                            .then_some(other)
                        });
                        let mut visited = vec![id];
                        let mut secondary = electric.clone();
                        // Secondary contacts reach 32 m; the primary weapon
                        // range remains independently authored in the tuning.
                        secondary.range = 320;
                        secondary.heat = electric.heat / 2;
                        secondary.work = electric.work / 2;
                        for _ in 0..3 {
                            let Some(previous) = source else {
                                break;
                            };
                            visited.push(previous);
                            let origin = end.map(Fx::to_int_trunc);
                            let mut next: Option<(i64, usize, [i32; 3])> = None;
                            for other in 0..self.units.len() {
                                if !self.units[other].status.alive
                                    || visited.contains(&other)
                                    || self.allied(other) == self.allied(id)
                                {
                                    continue;
                                }
                                let target =
                                    aim_point_cached(&self.units, &mut b.cached_target_aims, other, None);
                                let d = (0..3)
                                    .map(|axis| {
                                        let v = i64::from(target[axis] - origin[axis]);
                                        v * v
                                    })
                                    .sum::<i64>();
                                if d <= i64::from(secondary.range).pow(2)
                                    && next.is_none_or(|(bd, bo, _)| (d, other) < (bd, bo))
                                {
                                    next = Some((d, other, target));
                                }
                            }
                            let Some((_, _, target)) = next else {
                                break;
                            };
                            let arc = self.laser_ray_cached_batched(
                                end,
                                target,
                                Some(previous),
                                id,
                                &mut cached_laser_boxes,
                                &secondary,
                                config,
                                Some(&mut vapor_batch),
                                (&mut completed, physics),
                            );
                            if prepass.is_some() {
                                live_alive_bits = pack_alive_bits(&self.units);
                            }
                            end = arc.to;
                            b.lightning.push(arc);
                            if !arc.hit {
                                break;
                            }
                            let at = end.map(Fx::to_int_trunc);
                            source = self.units.iter().enumerate().find_map(|(other, unit)| {
                                (unit.status.alive
                                    && !visited.contains(&other)
                                    && self.allied(other) != self.allied(id)
                                    && unit.solid(at))
                                .then_some(other)
                            });
                        }
                    }
                    a.fired = a.fired.wrapping_add(1);
                    a.burst += 1;
                    if a.burst >= electric.burst_ticks {
                        a.burst = 0;
                        a.next = self.tick.saturating_add(electric.reload_ticks);
                    } else {
                        a.next = self.tick.saturating_add(1);
                    }
                }
                continue;
            }
            if kind == RangeUnitKind::RazlomT3 {
                record_gate(&mut b.fire_trace, id, FireGate::Beam);
                let tuning = motion::spider_tuning();
                let ready = *a.charge.get_or_insert(self.tick + tuning.charge_ticks);
                if self.tick < ready {
                    continue;
                }
                let max_rounds_cap = if b.autonomous {
                    b.tuning.max_rounds.max(b.tuning.autonomous_max_rounds)
                } else {
                    b.tuning.max_rounds
                };
                if b.rounds.len() + 1 > max_rounds_cap {
                    record_gate(&mut b.fire_trace, id, FireGate::RoundCapacity);
                    continue;
                }
                let muzzles = weapons::razlom_muzzles(&self.units[id], a.turret.angle);
                let Some(centre) = muzzles.get(3).copied() else {
                    record_gate(&mut b.fire_trace, id, FireGate::NoMuzzle);
                    continue;
                };
                let centre = [centre[0], Fx::from_int(p[1]), centre[2]];
                let direction = [
                    Fx::from_int(p[0]).sub(centre[0]),
                    Fx::ZERO,
                    Fx::from_int(p[2]).sub(centre[2]),
                ];
                let length = direction
                    .iter()
                    .fold(Fx::ZERO, |sum, v| sum.add(v.mul(*v)))
                    .sqrt()
                    .max(Fx::ONE);
                let velocity =
                    direction.map(|v| v.div(length).mul(Fx::from_int(b.tuning.razlom_wave.speed)));
                completed("orders_misc");
                b.rounds.push(Round {
                    switched: false,
                    owner: id,
                    weapon: Weapon::Laser,
                    pos: centre,
                    previous: centre,
                    velocity,
                    distance: Fx::from_int(range),
                });
                a.fired = a.fired.wrapping_add(1);
                a.burst = 0;
                a.charge = None;
                a.next = self.tick + b.tuning.razlom_wave.reload_ticks;
                continue;
            }
            if kind == RangeUnitKind::Walker04 {
                record_gate(&mut b.fire_trace, id, FireGate::Beam);
                let tuning = motion::spider_tuning();
                let ready = *a.charge.get_or_insert(self.tick + tuning.charge_ticks);
                if self.tick < ready {
                    continue;
                }
                let muzzles = weapons::walker_muzzles(&self.units[id]);
                if muzzles.is_empty() {
                    record_gate(&mut b.fire_trace, id, FireGate::NoMuzzle);
                    continue;
                }
                completed("orders_misc");
                let mut walker_laser = tuning.laser.clone();
                walker_laser.work = (walker_laser.work / 2).max(1);
                walker_laser.heat = (walker_laser.heat / 2).max(1);
                walker_laser.fracture_j = (walker_laser.fracture_j / 2).max(1);
                let targets = walker_goals.expect("walker goals are chosen before firing");
                let mut fired = false;
                for (arm, from) in muzzles {
                    let target = targets[arm];
                    let axis = self.units[id].seg_frames[13 + arm * 4].x;
                    let delta = phys::V3::new(Fx::from_int(target[0]).sub(from[0]),
                        Fx::from_int(target[1]).sub(from[1]), Fx::from_int(target[2]).sub(from[2]));
                    if !super::walker::bore_ready(axis, delta) { continue; }
                    let length = delta.len_sq().sqrt();
                    if length <= Fx::ONE || axis.dot(delta).div(length) < Fx::from_ratio(998, 1000) {
                        continue;
                    }
                    // Never send a ray into terrain while an arm is still slewing
                    // or its independently chosen target is behind the ground.
                    if !super::walker::world_target_clear(
                        &self.world, from, target, a.order.point().is_some(),
                        &self.navigation.fell.materials,
                    ) {
                        continue;
                    }
                    let length = length.add(Fx::from_int(4)).min(Fx::from_int(walker_laser.range));
                    let mut arm_laser = walker_laser.clone();
                    arm_laser.range = length.to_int_trunc().max(1);
                    let end = [from[0].add(axis.x.mul(length)).to_int_trunc(),
                        from[1].add(axis.y.mul(length)).to_int_trunc(),
                        from[2].add(axis.z.mul(length)).to_int_trunc()];
                    let trace = self.laser_ray_cached_batched(
                        from,
                        end,
                        Some(id),
                        id,
                        &mut cached_laser_boxes,
                        &arm_laser,
                        config,
                        Some(&mut vapor_batch),
                        (&mut completed, physics),
                    );
                    if prepass.is_some() {
                        live_alive_bits = pack_alive_bits(&self.units);
                    }
                    b.walker_lasers.push(trace);
                    fired = true;
                }
                if !fired {
                    record_gate(&mut b.fire_trace, id, FireGate::Aiming);
                    continue;
                }
                a.fired = a.fired.wrapping_add(1);
                a.burst += 1;
                if a.burst >= tuning.laser.burst_ticks {
                    a.burst = 0;
                    a.charge = None;
                    a.next = self.tick + tuning.laser.reload_ticks;
                } else {
                    a.next = self.tick + tuning.laser.interval_ticks.max(1);
                }
                continue;
            }
            if weapon == Weapon::Laser {
                record_gate(&mut b.fire_trace, id, FireGate::Beam);
                let tuning = motion::spider_tuning();
                if let Some(t) = tracking {
                    if a.burst == 0
                        && fx::angle::diff(angle, a.turret.angle).abs()
                            > (i64::from(t.fire_millidegrees) * i64::from(fx::angle::FULL) / 360000)
                                as i32
                    {
                        continue;
                    }
                }
                let ready = *a.charge.get_or_insert(self.tick + tuning.charge_ticks);
                if self.tick < ready {
                    continue;
                }
                let muzzles = weapons::muzzles(&self.units[id], a.turret.angle);
                if let Some(from) = muzzles.first().copied() {
                    completed("orders_misc");
                    let p = if tracking.is_some() {
                        let f =
                            self.units[id].root_frame(usize::from(self.units[id].body.turret_y));
                        let end = phys::V3::new(from[0], from[1], from[2])
                            .add(f.x.scale(Fx::from_int(tuning.laser.range)));
                        [end.x, end.y, end.z].map(Fx::to_int_trunc)
                    } else {
                        laser_aim
                    };
                    completed("orders_laser_sweep");
                    let samples = if tuning.laser.interval_ticks == 1 {
                        modding::clock::stream_samples(self.tick)
                    } else {
                        1
                    }
                    .min(tuning.laser.burst_ticks.saturating_sub(a.burst).max(1));
                    // Ablation is nonlinear: a second sample must see the
                    // hole the first made, rather than waste double work on
                    // the same surface. Publish only the last visual trace.
                    let mut last = None;
                    for _ in 0..samples {
                        last = Some(self.laser_ray_cached_batched(
                            from,
                            p,
                            Some(id),
                            id,
                            &mut cached_laser_boxes,
                            &tuning.laser,
                            config,
                            Some(&mut vapor_batch),
                            (&mut completed, physics),
                        ));
                    }
                    if prepass.is_some() {
                        live_alive_bits = pack_alive_bits(&self.units);
                    }
                    completed("orders_laser");
                    b.lasers.push(last.expect("at least one laser sample"));
                    a.fired = a.fired.wrapping_add(samples);
                    a.burst += samples;
                    if a.burst >= tuning.laser.burst_ticks {
                        a.burst = 0;
                        a.charge = None;
                        a.next = self.tick + tuning.laser.reload_ticks;
                    } else {
                        let next = modding::clock::stream_ticks(
                            a.burst.saturating_mul(tuning.laser.interval_ticks),
                        );
                        let previous = modding::clock::stream_ticks(
                            a.burst
                                .saturating_sub(1)
                                .saturating_mul(tuning.laser.interval_ticks),
                        );
                        a.next = self.tick + next.saturating_sub(previous).max(1);
                    }
                }
                continue;
            }
            // Beam weapons have already returned. Stream weapons (machine gun
            // and flamethrower) use stream timing and spread. A commander fires
            // the same charged Energy round as a tank, regardless of hull or faction.
            let shell = !weapon.stream();
            let muzzles = weapons::muzzles(&self.units[id], a.turret.angle);
            let count = if weapon == Weapon::Canister {
                b.tuning.canister.pellets
            } else if matches!(kind, RangeUnitKind::EidolonTank | RangeUnitKind::EclipseT1) {
                muzzles.len().min(2)
            } else if shell {
                1
            } else {
                muzzles.len().min(2)
            };
            // Manual Attack retains its designation. Ground and Pilot never
            // reach this guard. A blocked attempt spends no FIFO ticket.
            if let (Some(gun), Some(&muzzle)) = (gun, muzzles.first()) {
                if gun.trace(self, id, muzzle, p, false) == fire_lane::Lane::Friendly {
                    a.charge = None;
                    record_gate(&mut b.fire_trace, id, FireGate::Hold);
                    continue;
                }
            }
            if shell {
                let charge = *a.charge.get_or_insert(self.tick + config.charge_ticks);
                if self.tick < charge {
                    record_gate(&mut b.fire_trace, id, FireGate::Charging);
                    continue;
                }
            }
            let pending_full = matches!(weapon, Weapon::Kinetic | Weapon::MachineGun)
                && !self.solid_flight_room(&b.rounds, count);
            if muzzles.is_empty() {
                record_gate(&mut b.fire_trace, id, FireGate::NoMuzzle);
                continue;
            }
            let max_rounds_cap = if b.autonomous {
                b.tuning.max_rounds.max(b.tuning.autonomous_max_rounds)
            } else {
                b.tuning.max_rounds
            };
            if !weapon.bursts() && b.rounds.len() + count > max_rounds_cap {
                record_gate(&mut b.fire_trace, id, FireGate::RoundCapacity);
                continue;
            }
            if pending_full {
                record_gate(&mut b.fire_trace, id, FireGate::SolidCapacity);
                continue;
            }
            let shot = ProjectileLaunch {
                owner: id,
                kind,
                weapon,
                point: p,
                range,
                angle: a.turret.angle,
                shell,
                count,
                artillery_velocity: if kind == RangeUnitKind::NuclearSilo {
                    Some(artillery::velocity(
                        muzzles[0],
                        p,
                        weapon,
                        config,
                        loft(&b.tuning, weapon),
                    ))
                } else {
                    kind.artillery().then(|| {
                        artillery::along_barrel(
                            &self.units[id],
                            artillery::velocity(
                                muzzles[0],
                                p,
                                weapon,
                                config,
                                loft(&b.tuning, weapon),
                            ),
                        )
                    })
                },
                muzzles,
                ready: a.charge.unwrap_or(self.tick),
            };
            if weapon.bursts() {
                bursts.push(shot);
            } else {
                let shot_stream = if shot.weapon == Weapon::Flame {
                    &flame_stream
                } else {
                    &stream
                };
                self.launch_projectiles(self.tick, b, shot, shot_stream);
            }
        }
        vapor_batch.flush(&mut self.matter.debris, &mut self.matter.economy);
        // Existing charge deadlines are FIFO tickets, with an explicit owner
        // tie. Eligibility is rebuilt from live orders/aim/range every tick.
        bursts.sort_unstable_by_key(|shot| (shot.ready, shot.owner));
        let mut reserved = b.waves.len() + b.rounds.iter().filter(|r| r.bursts()).count();
        // In a battle each side owns half of the wave ceiling (ADR-649).
        // The ceiling protects the tick, and a shared one decided the fight:
        // two salvos of one side held it for as long as their waves lived,
        // and the other side's canister never fired. A side's salvo queues
        // only behind its own older ones.
        let battle_sides = self.battle_mode();
        let side_of = |owner: usize| usize::from(battle_sides && !self.allied(owner));
        let max_waves_cap = if b.autonomous {
            b.tuning.max_waves.max(b.tuning.autonomous_wave_limit)
        } else {
            b.tuning.max_waves
        };
        let max_rounds_cap = if b.autonomous {
            b.tuning.max_rounds.max(b.tuning.autonomous_max_rounds)
        } else {
            b.tuning.max_rounds
        };
        let half = max_waves_cap / 2;
        let mut by_side = [0usize; 2];
        if battle_sides {
            for w in &b.waves {
                if let Some(allied) = w.side {
                    by_side[usize::from(!allied)] += 1;
                }
            }
            for r in b.rounds.iter().filter(|r| r.bursts()) {
                by_side[usize::from(!r.fired_by_allied(self))] += 1;
            }
        }
        let mut blocked = [false; 2];
        for shot in bursts {
            let side = side_of(shot.owner);
            let gate = if blocked[side] {
                Some(FireGate::BurstQueue)
            } else if reserved + shot.count > max_waves_cap
                || (battle_sides && by_side[side] + shot.count > half)
            {
                Some(FireGate::WaveCapacity)
            } else if b.rounds.len() + shot.count > max_rounds_cap {
                Some(FireGate::RoundCapacity)
            } else {
                None
            };
            if let Some(gate) = gate {
                record_gate(&mut b.fire_trace, shot.owner, gate);
                // Do not refill freed slots with younger small bursts while an
                // older full salvo accumulates room. Solids and beams continue.
                blocked[side] = true;
            } else {
                let count = shot.count;
                // A blocked muzzle is temporarily ineligible. It keeps its
                // charge deadline but consumes no FIFO or wave capacity.
                if self.launch_projectiles(self.tick, b, shot, &stream) {
                    reserved += count;
                    by_side[side] += count;
                }
            }
        }
        completed("orders_projectile_commit");
    }
    fn launch_projectiles(
        &self,
        tick: u32,
        b: &mut Battle,
        shot: ProjectileLaunch,
        stream: &modding::range_weapon::Stream,
    ) -> bool {
        let ProjectileLaunch {
            owner: id,
            kind,
            weapon,
            point: p,
            range,
            angle: turret_angle,
            shell,
            count,
            muzzles,
            artillery_velocity,
            ..
        } = shot;
        let config = match weapon {
            Weapon::Blast => &b.shell_config,
            Weapon::Kinetic => &b.kinetic_config,
            Weapon::Canister => &b.canister_config,
            Weapon::Siege => &b.siege_config,
            Weapon::Nuclear => &b.nuclear_config,
            Weapon::Energy => &b.energy_config,
            Weapon::Annihilation => &b.anni_config,
            Weapon::MachineGun => &b.bullet_config,
            Weapon::Flame => &b.flame_config,
            Weapon::Laser | Weapon::Lightning => unreachable!("beam is not a projectile"),
        };
        let a = &mut b.actors[id];
        // Stage the exact volley in the unused suffix. No audit event,
        // actor state, resource, earlier projectile or FIFO ticket is touched.
        let first = b.rounds.len();
        let speed = config.shell_speed;
        for barrel in 0..count {
            let muzzle = muzzles[if shell && !matches!(kind, RangeUnitKind::EidolonTank | RangeUnitKind::EclipseT1) {
                0
            } else {
                barrel
            }];
            let mut delta: [Fx; 3] = std::array::from_fn(|k| Fx::from_int(p[k]).sub(muzzle[k]));
            if weapon == Weapon::Canister && barrel > 0 {
                // One central round and a rotated ring. A finite authored
                // footprint spreads the impacts themselves, rather than
                // sending every pellet into the same frontal armour voxel.
                let angle = (barrel - 1) as i32 * fx::angle::FULL / (count - 1) as i32;
                let angle = angle
                    .wrapping_add(turret_angle)
                    .wrapping_add(i32::from((a.fired as u16).wrapping_mul(7919)));
                let radius = Fx::from_int(b.tuning.canister.footprint_radius);
                delta[0] = delta[0].add(fx::angle::cos(angle).mul(radius));
                delta[2] = delta[2].add(fx::angle::sin(angle).mul(radius));
            }
            if !shell {
                let serial = a.fired.wrapping_mul(2).wrapping_add(barrel as u32)
                    ^ (id as u32).wrapping_mul(65537);
                delta = weapons::spread(
                    delta,
                    [
                        fx::angle::cos(turret_angle),
                        Fx::ZERO,
                        fx::angle::sin(turret_angle),
                    ],
                    serial,
                    stream.spread_milli,
                );
            }
            let mut time = delta[0]
                .mul(delta[0])
                .add(delta[2].mul(delta[2]))
                .sqrt()
                .div(Fx::from_int(speed))
                .max(Fx::from_ratio(1, crate::TICKS_PER_SECOND));
            time = time.mul(Fx::from_ratio(loft(&b.tuning, weapon), 1000));
            let ballistic = shell && !weapon.energetic();
            let mut velocity = if let Some(central) = artillery_velocity {
                if weapon == Weapon::Canister && barrel > 0 {
                    // Each offset impact has its own flight time and lift.
                    // Adding offsets to a single central parabola would
                    // scatter contacts when the ground/target has a height.
                    let mut v = delta.map(|d| d.div(time));
                    v[1] = v[1].add(
                        Fx::from_int(config.gravity)
                            .mul(time.add(Fx::from_ratio(1, crate::TICKS_PER_SECOND)))
                            .mul(Fx::from_ratio(1, 2)),
                    );
                    v
                } else {
                    central
                }
            } else if weapon == Weapon::Kinetic {
                weapons::kinetic_velocity(muzzle, p, config)
            } else if ballistic {
                delta.map(|v| v.div(time))
            } else {
                weapons::flight_velocity(delta, speed)
            };
            if weapon == Weapon::Canister && (artillery_velocity.is_none() || barrel > 0) {
                velocity = weapons::spread(
                    velocity,
                    [
                        fx::angle::cos(turret_angle),
                        Fx::ZERO,
                        fx::angle::sin(turret_angle),
                    ],
                    a.fired.wrapping_mul(257).wrapping_add(barrel as u32)
                        ^ (id as u32).wrapping_mul(65537),
                    b.tuning.canister.spread_milli,
                );
            }
            if ballistic && weapon != Weapon::Kinetic && artillery_velocity.is_none() {
                velocity[1] = velocity[1].add(
                    Fx::from_int(config.gravity)
                        .mul(time)
                        .mul(Fx::from_ratio(1, 2)),
                );
            }
            b.rounds.push(Round {
                switched: false,
                owner: id,
                weapon,
                pos: muzzle,
                previous: muzzle,
                velocity,
                distance: if matches!(weapon, Weapon::Canister | Weapon::Siege | Weapon::Nuclear) {
                    // A lofted arc travels farther than its horizontal range.
                    Fx::from_int(range * 2)
                        .add(Fx::from_int(config.gravity).mul(time).mul(time))
                        .min(Fx::from_int(100000))
                } else {
                    Fx::from_int(range * 2)
                },
            });
        }
        if fire_lane::guard_mobile(kind, weapon, a.order, b.autonomous, self.allied(id)) {
            let gravity = if weapon.stream() || weapon.energetic() {
                0
            } else {
                config.gravity
            };
            if fire_lane::obstructed(self, &b.rounds[first..], gravity) {
                b.rounds.truncate(first);
                record_gate(&mut b.fire_trace, id, FireGate::Hold);
                return false;
            }
        }
        record_gate(&mut b.fire_trace, id, FireGate::Fired);
        if let Some(log) = &mut b.shot_audit {
            let gravity = if weapon.stream() || weapon.energetic() {
                0
            } else {
                config.gravity
            };
            let first_ticket = log.launch(self, first, &b.rounds[first..], gravity);
            log.events.push(ShotAudit::Launch {
                owner: id,
                weapon,
                target: a.target,
                point: p,
                count,
                first_ticket,
                kind,
                order: a.order,
                autonomous: b.autonomous,
                mobile_guard: fire_lane::guard_mobile(kind, weapon, a.order, b.autonomous, self.allied(id)),
                fired_allied: self.allied(id),
                target_side: a.target.map(|i| self.allied(i)),
            });
        }
        a.fired = a.fired.wrapping_add(1);
        if weapon == Weapon::Nuclear {
            a.order = Order::Hold;
            a.target = None;
        }
        a.charge = None;
        if shell {
            a.next = tick
                + if weapon == Weapon::Canister {
                    b.tuning.canister.reload_ticks
                } else if weapon == Weapon::Nuclear {
                    b.tuning.nuclear.reload_ticks
                } else if weapon == Weapon::Siege {
                    b.tuning.siege.reload_ticks
                } else if kind == RangeUnitKind::EidolonTank {
                    b.tuning
                        .eidolon_reload_ticks
                        .unwrap_or(b.tuning.tank_reload_ticks)
                } else if kind == RangeUnitKind::TurretT2 {
                    b.tuning
                        .turret_t2_reload_ticks
                        .unwrap_or(b.tuning.tank_reload_ticks)
                } else {
                    b.tuning.tank_reload_ticks
                };
        } else {
            let remaining = stream.burst_ticks.saturating_sub(a.burst);
            let previous = a.burst;
            a.burst += stream.interval_ticks;
            a.next = tick
                + if a.burst >= stream.burst_ticks {
                    a.burst = 0;
                    modding::clock::stream_ticks(remaining.saturating_sub(1)) + stream.reload_ticks
                } else {
                    modding::clock::stream_ticks(a.burst)
                        .saturating_sub(modding::clock::stream_ticks(previous))
                        .max(1)
                };
        }
        true
    }
    fn battle_flight(&mut self, b: &mut Battle) {
        let dt = Fx::from_ratio(1, crate::TICKS_PER_SECOND);
        let stream = self.streams.tuning.machine_gun.clone();
        let flame_stream = self.streams.tuning.flame.clone();
        let boxes: Vec<_> = self.units.iter().map(|u| u.bounds()).collect();
        let mut razlom_work = b.tuning.razlom_wave.cells_per_tick;
        let incoming = std::mem::take(&mut b.rounds);
        if let Some(log) = &mut b.shot_audit {
            log.begin_flight();
        }
        let razlom_slots: Vec<usize> = incoming
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                (r.weapon == Weapon::Laser && self.units[r.owner].kind == RangeUnitKind::RazlomT3)
                    .then_some(i)
            })
            .collect();
        let mut razlom_allowed = vec![false; incoming.len()];
        if razlom_slots.len() > 1 {
            // Reserve RazlomT3 cell slices in tick-rotated order, then execute
            // every round at its canonical index so earlier ordinary rounds are
            // never reordered behind later Razlom fronts (ADR-913).
            let m = razlom_slots.len();
            let first = (u64::from(self.tick) % (m as u64)) as usize;
            let mut left = razlom_work;
            for k in 0..m {
                let idx = razlom_slots[(first + k) % m];
                if let Some(cost) = self.razlom_front_cell_count(b, &incoming[idx], &boxes, left) {
                    razlom_allowed[idx] = true;
                    left -= cost;
                }
            }
        }
        for (idx, mut r) in incoming.into_iter().enumerate() {
            if r.weapon == Weapon::Laser && self.units[r.owner].kind == RangeUnitKind::RazlomT3 {
                if razlom_slots.len() <= 1 || razlom_allowed[idx] {
                    if let Some(round) = self.step_razlom_wave(b, r, &boxes, &mut razlom_work) {
                        b.rounds.push(round);
                    }
                } else {
                    b.rounds.push(r);
                }
                continue;
            }
            r.previous = r.pos;
            // Stable owner kind survives its destruction; already flying rounds
            // retain their emplacement identity, including after restore.
            let config = b.shot_config(r.weapon, self.units[r.owner].kind);
            let gravity = if r.weapon.stream() || r.weapon.energetic() {
                0
            } else {
                config.gravity
            };
            r.velocity[1] = r.velocity[1].sub(Fx::from_int(gravity).mul(dt));
            let delta = r.velocity.map(|v| v.mul(dt));
            let from = r.pos.map(Fx::to_int_trunc);
            let to = std::array::from_fn::<_, 3, _>(|a| r.pos[a].add(delta[a]).to_int_trunc());
            // The sweep still samples at sub-voxel intervals and preserves
            // stable actor order. Empty portions of a round's flight need no
            // local body transforms (especially the paired machine guns).
            let near: Vec<_> = boxes
                .iter()
                .enumerate()
                .filter_map(|(id, (lo, hi))| {
                    (id != r.owner
                        && (0..3)
                            .all(|a| from[a].min(to[a]) <= hi[a] && from[a].max(to[a]) >= lo[a]))
                    .then_some(id)
                })
                .collect();
            let travel = delta.iter().fold(Fx::ZERO, |n, v| n.add(v.mul(*v))).sqrt();
            let steps = (delta
                .iter()
                .map(|v| v.abs().to_int_trunc())
                .max()
                .unwrap_or(0)
                + 1)
                * 2;
            let mut hit = None;
            let mut shield = None;
            let mut body = None;
            let mut prev = r.pos.map(Fx::to_int_trunc);
            let mut last_free = r.pos;
            let mut contact = r.pos;
            for i in 1..=steps {
                let q: [Fx; 3] =
                    std::array::from_fn(|k| r.pos[k].add(delta[k].mul(Fx::from_ratio(i, steps))));
                let p = q.map(Fx::to_int_trunc);
                if let Some(s) = self.dome_crossed_for(prev, p, Some(r.fired_by_allied(self))) {
                    shield = Some(s);
                    hit = Some(p);
                    contact = q;
                    break;
                }
                if material(&self.world, p) != 0
                    || near.iter().any(|&id| {
                        let (lo, hi) = boxes[id];
                        let solid = (0..3).all(|a| p[a] >= lo[a] && p[a] <= hi[a])
                            && self.units[id].solid(p);
                        if solid {
                            body = Some(id);
                        }
                        solid
                    })
                {
                    hit = Some(p);
                    contact = q;
                    break;
                }
                prev = p;
                last_free = q;
            }
            let to = hit
                .map(|p| p.map(Fx::from_int))
                .unwrap_or_else(|| std::array::from_fn(|k| r.pos[k].add(delta[k])));
            if r.weapon.stream() {
                let target_traces = if r.weapon == Weapon::Flame {
                    &mut b.flame_traces
                } else {
                    &mut b.traces
                };
                target_traces.push(weapons::Trace {
                    from: r.pos,
                    to,
                    hit: hit.is_some(),
                    serial: r.owner as u32,
                });
            }
            if let Some(at) = hit {
                if let Some(log) = &mut b.shot_audit {
                    let receiver = match (shield, body) {
                        (Some(i), _) => ContactReceiver::Shield(i),
                        (_, Some(id)) => ContactReceiver::Body { id, allied: self.allied(id) },
                        _ => ContactReceiver::Terrain,
                    };
                    let link = log.link(idx, body);
                    log.events.push(ShotAudit::Contact {
                        owner: r.owner,
                        weapon: r.weapon,
                        fired_allied: r.fired_by_allied(self),
                        at,
                        receiver,
                        owner_now: self.allied(r.owner),
                        lock_now: b.actors.get(r.owner).and_then(|a| a.target),
                        alive_now: body.map(|i| self.units[i].status.alive),
                        link,
                    });
                }
                if let Some(i) = shield {
                    let work = if r.weapon == Weapon::Flame {
                        flame_stream.work
                    } else if r.weapon == Weapon::MachineGun {
                        stream.work
                    } else {
                        config.energy
                    };
                    let drained = self.shields[i].charge.min(work);
                    self.shields[i].charge -= drained;
                    self.shields[i].hits += 1;
                    let collapsed = self.shields[i].charge == 0;
                    if collapsed {
                        self.shields[i].down = self.shield_tuning.overload_ticks;
                    }
                    self.shield_hits.push(ShieldHit {
                        shield: i,
                        at,
                        drained,
                        collapsed,
                    });
                } else if r.weapon == Weapon::Kinetic {
                    // A solid round glances off or spends its work along
                    // its line, as the single gun's (ADR-454, ADR-456).
                    if self.colony.is_some() {
                        self.colony_hit(at);
                    }
                    b.impacts.push(Impact {
                        at,
                        from: prev,
                        weapon: r.weapon,
                    });
                    let mut velocity = r.velocity;
                    if self.ricochet(at, prev, &mut velocity, &config) {
                        r.velocity = velocity;
                        r.pos = last_free;
                        r.distance = r.distance.sub(travel);
                        if r.distance > Fx::ZERO {
                            if let Some(log) = &mut b.shot_audit {
                                log.keep(idx, b.rounds.len(), true);
                            }
                            b.rounds.push(r);
                        }
                    } else {
                        self.kinetic_hit_at(at, contact, r.velocity, &config);
                    }
                } else if r.weapon.bursts() {
                    let old = self.matter.remaining_mj;
                    let mut energy = b.material_energy_mj(r.weapon);
                    self.matter.begin_mj(energy, config.fragment_box);
                    self.matter.remaining_mj = old;
                    let reserved = self.upheaval.reserve(&self.world, at, &config, energy);
                    energy -= reserved;
                    let mut wave_config = config;
                    wave_config.material_energy_j = wave_config
                        .material_energy_j
                        .saturating_sub((reserved / 1000) as u32);
                    let side = (r.owner < self.units.len()).then(|| r.fired_by_allied(self));
                    let mut wave = Explosion::begin_impact(
                        &self.world,
                        at,
                        prev,
                        &wave_config,
                        &self.units,
                        self.matter.tuning.body_energy_pct,
                    );
                    if r.weapon == Weapon::Nuclear {
                        wave.nuclear_ground = true;
                        wave.material_budget(energy, b.tuning.nuclear.body_energy_pct);
                    }
                    b.waves.push(Burst {
                        side,
                        weapon: r.weapon,
                        wave,
                        energy,
                    });
                    self.heat.deposit(
                        &self.world,
                        &self.matter.economy.mats,
                        at,
                        config.heat_units,
                        config.heat_per_cell,
                    );
                    self.water.absorb_radial_heat(
                        &self.world,
                        at,
                        config.heat_units,
                        config.heat_per_cell,
                    );
                    if self.colony.is_some() {
                        self.colony_hit(at);
                    }
                    b.impacts.push(Impact {
                        at,
                        from: prev,
                        weapon: r.weapon,
                    });
                } else {
                    let is_flame = r.weapon == Weapon::Flame;
                    let active_stream = if is_flame { &flame_stream } else { &stream };
                    let active_config = if is_flame {
                        &b.flame_config
                    } else {
                        &b.bullet_config
                    };
                    self.stream_contact_owned(
                        at,
                        active_stream,
                        is_flame,
                        self.units[r.owner].at,
                        active_config,
                        Some(r.owner),
                    );
                    if self.colony.is_some() {
                        self.colony_hit(at);
                    }
                    b.impacts.push(Impact {
                        at,
                        from: prev,
                        weapon: r.weapon,
                    });
                }
            } else {
                r.pos = to;
                r.distance = r.distance.sub(travel);
                if r.distance > Fx::ZERO
                    && super::in_flight_bounds(to, self.size, r.velocity[1], gravity)
                {
                    if let Some(log) = &mut b.shot_audit {
                        log.keep(idx, b.rounds.len(), false);
                    }
                    b.rounds.push(r);
                }
            }
        }
    }
    fn battle_waves(
        &mut self,
        b: &mut Battle,
        completed: &mut impl FnMut(&'static str),
        physics: &(impl Fn(usize, &'static str) + Sync),
    ) {
        use rayon::prelude::*;
        let autonomous = b.autonomous;
        let n = b.waves.len().max(1);
        // A growing old crater must not consume every newly freed fragment
        // slot before a newer hit reaches its hull. Rotate service, not the
        // canonical wave array: snapshots and stable wave identity keep their
        // order, and the saved tick determines the next turn after loading.
        let first = self.tick as usize % n;
        let order: Vec<usize> = (0..b.waves.len()).map(|k| (first + k) % n).collect();
        let Battle {
            waves,
            tuning,
            energy_config,
            anni_config,
            canister_config,
            siege_config,
            nuclear_config,
            shell_config,
            wave_held,
            backlog_ages,
            wave_ages,
            ..
        } = b;
        wave_ages.resize(waves.len(), 0);
        let config_of = |weapon: Weapon| match weapon {
            Weapon::Energy => &*energy_config,
            Weapon::Annihilation => &*anni_config,
            Weapon::Canister => &*canister_config,
            Weapon::Siege => &*siege_config,
            Weapon::Nuclear => &*nuclear_config,
            _ => &*shell_config,
        };
        // Each wave captures and advances by its own preset's budget, in
        // turn, while the tick's ceilings over all waves last (ADR-681,
        // ADR-913). A wave past a ceiling waits for the next tick.
        *wave_held = [0; 2];
        let mut capture_left = if autonomous {
            tuning
                .wave_capture_ceiling
                .max(tuning.autonomous_wave_capture_ceiling)
        } else {
            tuning.wave_capture_ceiling
        };
        let mut work_left = if autonomous {
            tuning
                .wave_work_ceiling
                .max(tuning.autonomous_wave_work_ceiling)
        } else {
            tuning.wave_work_ceiling
        };
        let mut contact_left = if autonomous {
            tuning
                .wave_contact_ceiling
                .max(tuning.autonomous_wave_contact_ceiling)
        } else {
            tuning.wave_contact_ceiling
        };
        let mut slices = vec![0; waves.len()];
        for &i in &order {
            let w = &waves[i];
            if w.wave.capturing() {
                let budget = config_of(w.weapon).capture_cells_per_tick.min(capture_left);
                capture_left -= budget;
                wave_held[0] += usize::from(budget == 0);
                slices[i] = budget;
            }
        }
        // Each wave captures its own grid from the same world, hulls and
        // dents, by the slice handed out above: the waves capture side by
        // side, each also in parallel within its slice (ADR-311).
        if waves.iter().any(|w| w.wave.capturing()) {
            let (world, units, dents) = (&self.world, &self.units, &self.surface_work);
            waves
                .par_iter_mut()
                .zip(slices.par_iter())
                .for_each(|(w, &slice)| {
                    if w.wave.capturing() {
                        physics(6, "physics_wave_capture_begin");
                        w.wave
                            .capture(world, config_of(w.weapon), units, dents, slice);
                        physics(6, "physics_wave_capture_end");
                    }
                });
            completed("battle_capture");
        }
        let mut pops = vec![0; waves.len()];
        let mut budgets = vec![0; waves.len()];
        for &i in &order {
            let w = &waves[i];
            if !w.wave.capturing() {
                let own = config_of(w.weapon).wave_work_per_tick;
                pops[i] = own.min(work_left);
                work_left -= pops[i];
                budgets[i] = own.min(contact_left);
                contact_left -= budgets[i];
                wave_held[1] += usize::from(pops[i] == 0 || budgets[i] == 0);
            }
        }
        self.matter
            .sync_ground_admission(tuning.hull_piece_reserve, tuning.ground_waits_for_pool);
        // Each frontier reads its own captured grid alone: the waves advance
        // theirs in parallel, every one by its own budget, and the contacts
        // below meet the same hits in the same order as when each wave
        // advanced just before its own contacts. Then each wave reads ahead
        // the matter under the cells its contacts visit, in the same task:
        // the world's voxels do not change while the waves step (ADR-681),
        // and a wave with a short frontier reads while another advances.
        // Waves proven hibernated in their local domain skip Rayon work completely.
        let skip_parallel: Vec<bool> = {
            let phase_room = self.matter.peek_claim_room();
            let (world, matter, units) = (&self.world, &self.matter, &self.units);
            let skip_parallel: Vec<bool> = waves
                .iter()
                .zip(budgets.iter())
                .map(|(w, &budget)| {
                    !w.wave.capturing()
                        && w.wave.can_skip_hibernated(
                            world,
                            matter,
                            units,
                            config_of(w.weapon),
                            w.energy,
                            phase_room,
                            budget,
                        )
                })
                .collect();
            waves
                .par_iter_mut()
                .zip(
                    pops.par_iter()
                        .zip(budgets.par_iter())
                        .zip(skip_parallel.par_iter()),
                )
                .for_each(|(w, ((&pop, &budget), &skip))| {
                    if skip {
                        return;
                    }
                    let observe = |event| physics(6, event);
                    w.wave
                        .advance_frontier_observed(pop, world, units, &observe);
                    let spent = Some((matter, config_of(w.weapon), w.energy));
                    w.wave
                        .read_contacts_observed(world, budget, units, spent, &observe)
                });
            skip_parallel
        };
        completed("battle_frontier");
        // No physics or claim confirmation runs between these atomic batches.
        // Component commits consume exactly their reservations; terrain claims
        // hold one slot per connected component of their group (ADR-659).
        // Recount at the next phase/tick.
        let mut room = None;
        for &i in &order {
            let w = &mut waves[i];
            if w.wave.capturing() {
                continue;
            }
            let config = config_of(w.weapon);
            let old = self.matter.remaining_mj;
            self.matter.remaining_mj = w.energy;
            self.matter.fragment_size(config.fragment_box);
            // Only annihilation consumes removed-cell deltas. Ordinary
            // waves need neither this full roster walk nor its allocation.
            let before = (config.material_energy_j == 0).then(|| {
                self.units
                    .iter()
                    .map(|u| (u.removed.len(), u.seg_removed.len()))
                    .collect::<Vec<_>>()
            });
            let room = room.get_or_insert_with(|| self.matter.claim_room());
            if skip_parallel[i]
                && !w.wave.can_skip_hibernated(
                    &self.world,
                    &self.matter,
                    &self.units,
                    config,
                    w.energy,
                    *room,
                    budgets[i],
                )
            {
                let observe = |event| physics(6, event);
                w.wave
                    .advance_frontier_observed(pops[i], &self.world, &self.units, &observe);
                let spent = Some((&self.matter, config, w.energy));
                w.wave.read_contacts_observed(
                    &self.world,
                    budgets[i],
                    &self.units,
                    spent,
                    &observe,
                );
            }
            physics(6, "physics_wave_apply_begin");
            w.wave.step_with_room_observed::<true>(
                &mut self.world,
                budgets[i],
                &mut self.units,
                &mut self.surface_work,
                &mut self.surface_changed,
                config,
                Some(&mut self.matter),
                Some(room),
                &|event| physics(6, event),
            );
            physics(6, "physics_wave_apply_end");
            if let Some(before) = before {
                for (id, (u, (root, seg))) in self.units.iter().zip(before).enumerate() {
                    self.matter
                        .annihilate_removed(id, u, root, seg);
                }
            }
            completed("battle_wave_step");
            w.energy = self.matter.remaining_mj;
            self.matter.remaining_mj = old;
            for u in &mut self.units {
                if u.absorbed > 0 && u.status.alive {
                    u.motion.impulse(
                        &u.body,
                        w.wave.at,
                        u64::from(u.absorbed) * u64::from(config.hull_impulse_milli) / 1000,
                    );
                }
                u.absorbed = 0;
            }
        }
        let mut write = 0;
        let mut max_wave_age = 0u32;
        for i in 0..waves.len() {
            if waves[i].wave.working() {
                let age = wave_ages[i].saturating_add(1);
                wave_ages[write] = age;
                max_wave_age = max_wave_age.max(age);
                if write != i {
                    waves.swap(write, i);
                }
                write += 1;
            }
        }
        waves.truncate(write);
        wave_ages.truncate(write);
        backlog_ages[0] = max_wave_age;
        backlog_ages[1] = self.kinetic.max_age_ticks;
    }
}

impl Battle {
    #[inline]
    pub(crate) fn wave_config(&self, weapon: Weapon) -> &ExplosionConfig {
        match weapon {
            Weapon::Energy => &self.energy_config,
            Weapon::Annihilation => &self.anni_config,
            Weapon::Canister => &self.canister_config,
            Weapon::Siege => &self.siege_config,
            Weapon::Nuclear => &self.nuclear_config,
            _ => &self.shell_config,
        }
    }

    pub(super) fn collect_wave_hibernations(
        &self,
        world: &World,
        matter: &matter::Matter,
        units: &[RangeUnit],
    ) -> Vec<(u32, super::wave_hibernation::WaveHibernationSaved)> {
        self.waves
            .iter()
            .enumerate()
            .filter_map(|(idx, w)| {
                let cfg = self.wave_config(w.weapon);
                w.wave
                    .clean_hibernation_for_snapshot(world, matter, units, cfg, w.energy)
                    .map(|saved| (idx as u32, saved))
            })
            .collect()
    }

    pub(super) fn restore_wave_hibernations(
        &mut self,
        entries: &[(usize, super::wave_hibernation::WaveHibernationSaved)],
        world: &World,
        matter: &matter::Matter,
        units: &[RangeUnit],
    ) -> Option<()> {
        for &(idx, saved) in entries {
            if idx >= self.waves.len() {
                return None;
            }
            let wave = &mut self.waves[idx].wave;
            if wave.capturing() || !wave.wave.finished() || wave.pending.is_empty() {
                return None;
            }
            wave.rebase_hibernation_from_saved(saved, world, matter, units);
        }
        Some(())
    }
}

#[cfg(test)]
#[path = "range_wave_admission_tests.rs"]
mod wave_admission_tests;
#[cfg(test)]
#[path = "range_multi_crater_tests.rs"]
mod multi_crater_tests;

#[cfg(test)]
#[path = "range_walking_blast_tests.rs"]
mod walking_blast_tests;

#[cfg(test)]
#[path = "range_wave_budget_tests.rs"]
mod wave_budget_tests;

#[cfg(test)]
#[path = "range_foundation_tests.rs"]
mod foundation_tests;
#[cfg(test)]
#[path = "range_round_capture_tests.rs"]
mod round_capture_tests;

#[cfg(test)]
#[path = "range_mobile_lane_tests.rs"]
mod mobile_lane_tests;

#[cfg(test)]
#[path = "range_battle_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "range_order_profile_tests.rs"]
mod order_profile_tests;

#[cfg(test)]
#[path = "range_laser_tracking_tests.rs"]
mod tracking_tests;

#[cfg(test)]
#[path = "range_burst_admission_tests.rs"]
mod burst_admission_tests;

#[cfg(test)]
#[path = "range_battle_lifecycle_tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "range_coarse_continuation_tests.rs"]
mod coarse_continuation_tests;

#[cfg(test)]
#[path = "range_instant_blast_tests.rs"]
mod instant_blast_tests;

#[cfg(test)]
#[path = "range_attack_tests.rs"]
mod attack_tests;

#[cfg(test)]
mod p1_aim_cache_tests {
    use super::*;

    #[test]
    fn cached_target_aim_pose_refresh_matches_fresh_build_across_damaged_spider_motions() {
        let mut u = RangeUnit::of_kind(RangeUnitKind::Spider, [320, 24, 320]);
        let origin = [u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from);
        // Chip the core center and record removed cells so the full core-cell table is active.
        let center: [usize; 3] =
            std::array::from_fn(|a| origin[a] + usize::from(u.body.core_size.saturating_sub(1)) / 2);
        u.body.vol.set(center[0], center[1], center[2], false);
        u.removed.push([center[0] as u8, center[1] as u8, center[2] as u8]);
        u.revision = u.revision.wrapping_add(1);

        let mut slot: Option<CachedTargetAim> = None;
        for step in 0..16i32 {
            u.motion.pos[0] = Fx::from_int(320 + step * 3);
            u.motion.pos[2] = Fx::from_int(320 - step * 2);
            u.turret_delta = step * 1024;
            u.turret_pitch = (step % 5 - 2) * 512;
            u.update_pose(step * 2048);

            CachedTargetAim::sync_slot(&mut slot, &u);
            let fresh = CachedTargetAim::build(&u);
            for eye in [
                None,
                Some([Fx::from_int(260), Fx::from_int(40), Fx::from_int(280)]),
                Some([Fx::from_int(400), Fx::from_int(18), Fx::from_int(370)]),
            ] {
                assert_eq!(
                    slot.as_ref().unwrap().eval(&u, eye),
                    fresh.eval(&u, eye),
                    "pose refresh diverged from fresh build at step={step} eye={eye:?}"
                );
            }
        }

        // Direct public `UnitBody::set` edits without bumping `u.revision` must also
        // invalidate topology on both empty-seed and populated-seed bodies.
        let mut custom = RangeUnit::new([100, 16, 100]);
        let mut row = voxel::UnitBody::new(5, 1, 1, 1);
        row.core = (0, 0, 0);
        row.set(4, 0, 0, voxel::Part::Core);
        custom.body = row;
        custom.removed.push([0, 0, 0]);
        custom.update_pose(0);
        let mut custom_slot: Option<CachedTargetAim> = None;
        CachedTargetAim::sync_slot(&mut custom_slot, &custom);
        assert_eq!(
            custom_slot.as_ref().unwrap().eval(&custom, None),
            CachedTargetAim::build(&custom).eval(&custom, None)
        );
        custom.body.set(0, 0, 0, voxel::Part::Core);
        custom.motion.pos[0] = custom.motion.pos[0].add(Fx::from_int(5));
        custom.update_pose(0);
        CachedTargetAim::sync_slot(&mut custom_slot, &custom);
        assert_eq!(
            custom_slot.as_ref().unwrap().eval(&custom, None),
            CachedTargetAim::build(&custom).eval(&custom, None),
            "direct UnitBody::set without revision bump left stale cached aim point"
        );
    }

    #[test]
    fn aim_cache_and_prepass_snapshot_invalidate_on_segment_frames_seg_gone_and_frame_scale() {
        let mut spider = RangeUnit::of_kind(RangeUnitKind::Spider, [240, 20, 240]);
        assert!(
            !spider.seg_frames.is_empty() && !spider.seg_gone.is_empty(),
            "Spider fixture must carry articulated leg segments"
        );
        let mut slot: Option<CachedTargetAim> = None;
        CachedTargetAim::sync_slot(&mut slot, &spider);
        let snap = UnitAimSnapshot::of(&spider);
        assert!(slot.as_ref().unwrap().matches_pose(&spider));
        assert!(snap.matches(&spider));

        // 1. Segment pose change without hull pose or revision change must invalidate both.
        spider.seg_frames[0].base.y = spider.seg_frames[0].base.y.add(Fx::ONE);
        assert!(!slot.as_ref().unwrap().matches_pose(&spider));
        assert!(!snap.matches(&spider));
        CachedTargetAim::sync_slot(&mut slot, &spider);
        let snap = UnitAimSnapshot::of(&spider);
        assert!(slot.as_ref().unwrap().matches_pose(&spider));
        assert!(snap.matches(&spider));

        // 2. Segment detachment (`seg_gone`) without revision bump must invalidate both.
        spider.seg_gone[0] = !spider.seg_gone[0];
        assert!(!slot.as_ref().unwrap().matches_pose(&spider));
        assert!(!snap.matches(&spider));
        CachedTargetAim::sync_slot(&mut slot, &spider);
        let snap = UnitAimSnapshot::of(&spider);

        // 3. `pose.scale` / `pose.centre` changes must invalidate both.
        spider.pose.scale = spider.pose.scale.add(Fx::from_ratio(1, 8));
        assert!(!slot.as_ref().unwrap().matches_pose(&spider));
        assert!(!snap.matches(&spider));
    }
}
