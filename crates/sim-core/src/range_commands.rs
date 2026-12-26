//! Synchronous command receipts and optional bounded observation. Capture is
//! derived: it cannot schedule commands, change physics or replace a save.
use super::Order;
pub use crate::blast::{
    debris_tuning::DebrisField,
    economy::mining_region::{DeliveryTarget, MiningMode},
    material_tuning::MaterialField,
    motion_tuning::MotionField,
};

#[path = "range_command_runtime.rs"]
pub mod runtime;

/// Transitions of an existing authored roster; rebuilding a world is separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BattleLifecycle {
    StartBattle,
    FreeControl,
    Autonomy { enabled: bool },
}

/// Manual range input. Automatic targeting uses internal operations instead
/// of feeding its own decisions back into the external command journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GunCommand {
    /// Laboratory-only moving tool; shared streams or bounded solid-round flight.
    LabStream {
        origin: [i32; 3],
        target: [i32; 3],
        enabled: bool,
    },
    Control,
    Move {
        destination: [i32; 2],
    },
    Attack {
        target: usize,
    },
    Stop,
    AutoAttack {
        enabled: bool,
    },
    GroundFire {
        at: [i32; 3],
    },
    Refire,
    Aim {
        at: Option<[i32; 3]>,
    },
    /// Reposition a model-free range emitter; physical vehicles reject this input.
    Origin {
        at: [i32; 3],
    },
    /// Trigger the configured charge in-place through the ordinary blast pipeline.
    Detonate {
        at: [i32; 3],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    QueueOrder {actor:usize,order:Order,destination:Option<[i32;2]>},
    PlaceConstruction {actor:usize,kind:crate::blast::RangeUnitKind,at:[i32;3],queued:bool},
    CancelConstruction {site:usize},
    CancelLastOrder {actor:usize},
    Sculpt {
        at: [i32; 3],
        edge: u32,
        material: u16,
        erase: bool,
    },
    Gun(GunCommand),
    SetPatrols {
        enabled: bool,
    },
    ConfigureEnemyAi {
        tuning: modding::battle_ai::Tuning,
    },
    BattleLifecycle(BattleLifecycle),
    SetBattleWeapon {
        actor: usize,
        weapon: Option<super::Weapon>,
    },
    ConfigureWeapon {
        config: modding::explosion::ExplosionConfig,
    },
    TuneMaterial {
        material: modding::Mat,
        field: MaterialField,
        value: u32,
    },
    TuneDebris {
        field: DebrisField,
        value: u32,
    },
    TuneMotion {
        kind: crate::blast::RangeUnitKind,
        include_gun: bool,
        field: MotionField,
        value: i32,
    },
    Order {
        actor: usize,
        order: Order,
        destination: Option<[i32; 2]>,
    },
    FormationMove {
        actor: usize,
        destination: [i32; 2],
        fallback: [i32; 2],
    },
    /// Send a loaded crawler to a friendly unloading dock.
    UnloadCrawler { actor: usize, dock: Option<usize> },
    /// Queue a unit of `kind` at producer `actor` (ADR-675).
    Produce {
        actor: usize,
        kind: crate::blast::RangeUnitKind,
    },
    /// Cancel the last order queued at producer `actor` (ADR-675).
    Cancel {
        actor: usize,
    },
    /// Upgrade a friendly Kil factory `actor` in place (`T1 -> T2 -> T3 -> T4`).
    UpgradeKil {
        actor: usize,
    },
    /// Outfit a friendly Crawler `actor` with four construction drones.
    UpgradeCrawlerDrones {
        actor: usize,
    },
    /// Set drone assignment quota on construction `site`.
    SetConstructionQuota {
        site: usize,
        quota: u8,
    },
    /// Place a sandbox unit at `at` with quarter-turn `yaw`.
    PlaceSandboxUnit {
        kind: crate::blast::RangeUnitKind,
        allied: bool,
        at: [i32; 3],
        yaw: u8,
    },
    /// Create an autonomous open-pit or selective-bore mining region.
    CreateMiningRegion {
        min: [i32; 2],
        max: [i32; 2],
        mode: MiningMode,
        delivery: DeliveryTarget,
    },
    /// Remove an allied mining region by ID.
    RemoveMiningRegion {
        id: u16,
    },
    /// Update mode, delivery target, pause state, or finish-drain on a mining region.
    ConfigureMiningRegion {
        id: u16,
        mode: Option<MiningMode>,
        delivery: Option<DeliveryTarget>,
        paused: Option<bool>,
        finish: bool,
    },
    /// Explicitly pin or unpin a friendly crawler `actor` to/from `region`.
    AssignMiningRegion {
        actor: usize,
        region: Option<u16>,
    },
    /// Plan/build a modular railway track (1..=8 lanes) through 2 or 3 waypoints.
    BuildRail {
        waypoints: [[i32; 3]; 3],
        count: u8,
        lanes: u8,
        allied: bool,
        prebuilt: bool,
    },
    /// Toggle or explicitly select an outgoing branch on junction `node`.
    ToggleRailSwitch {
        node: u16,
        branch: Option<u8>,
    },
    /// Dispatch train `train` along the compatible rail network to `(target_edge, target_s)`.
    DispatchTrain {
        train: u16,
        target_edge: u16,
        target_s: i32,
    },
    /// Queue a rolling-stock car at a modular `RailDepot`.
    QueueRailCar {
        depot: usize,
        kind: crate::blast::RangeUnitKind,
        lanes_w: u8,
        len_slots: u8,
        train: Option<u16>,
    },
    /// Mount a real building `building` onto a flat `RailDeck` unit `deck`.
    MountOnRailDeck {
        deck: usize,
        building: usize,
        offset: [i32; 3],
        yaw: i32,
    },
    /// Toggle horizontal tunnel boring mode on a train carrying a `RailBorer`.
    ToggleRailBore {
        train: u16,
        enabled: bool,
    },
    /// Add a guarded level crossing along `edge` at arc-length `s`.
    AddRailCrossing {
        edge: u16,
        s: i32,
    },
    /// Toggle a registered `RailLoader` portal between `LoadToTrain` and `UnloadFromTrain`.
    ToggleRailLoaderMode {
        loader: usize,
    },
    /// Queue repair of any `Damaged` or `Broken` sections on allied track `edge`.
    RepairRail {
        edge: u16,
    },
    /// Demolish an unoccupied allied track `edge` and clean up isolated nodes/crossings.
    DemolishRail {
        edge: u16,
    },
    /// Detach an allied mounted building from its stopped `RailDeck` onto adjacent ground.
    UnmountFromRailDeck {
        building: usize,
    },
    /// Couple stopped rear consist `rear` onto the tail of stopped allied consist `lead`.
    CoupleTrains {
        lead: u16,
        rear: u16,
    },
    /// Append a repeating shuttle stop (`action`: `0=Hold`, `1=Load`, `2=Unload`, `3=PassThrough`).
    AppendRailStop {
        train: u16,
        edge: u16,
        s: i32,
        action: u8,
    },
    /// Split the last car off stopped allied consist `train` into its own independent consist.
    UncoupleTrain {
        train: u16,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Rejected,
    Unchanged,
    Applied,
    Queued,
    PathFailed,
    /// No round was charged. GroundFire still updates aim and cancels the
    /// previous automatic target, matching the synchronous control contract.
    Busy,
}
impl Outcome {
    pub fn admitted(self) -> bool {
        self != Self::Rejected
    }
    pub fn accepted(self) -> bool {
        matches!(self, Self::Unchanged | Self::Applied | Self::Queued)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Producer {
    Player = 0,
    EnemyRules = 1,
    EnemyPlan = 2,
    EnemyFallback = 3,
    AlliedRules = 4,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandPhase {
    BetweenTicks,
    AfterMotion,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub requested_tick: u32,
    pub assigned_tick: u32,
    pub phase: CommandPhase,
    pub producer: Producer,
    /// Sequence within this capture session and producer, not a network ID.
    pub sequence: u64,
    pub command: Command,
    pub outcome: Outcome,
}
#[derive(Debug)]
pub struct CommandTrace {
    pub start_tick: u32,
    pub end_tick: u32,
    pub records: Vec<Record>,
    pub omitted: u64,
}
impl CommandTrace {
    pub fn complete(&self) -> bool {
        self.omitted == 0
    }
}

pub(super) struct Capture {
    start_tick: u32,
    limit: usize,
    sequence: [u64; 5],
    records: Vec<Record>,
    omitted: u64,
}
impl Capture {
    pub fn new(tick: u32, limit: usize) -> Result<Self, &'static str> {
        if limit == 0 {
            return Err("command capture needs a positive record limit");
        }
        let mut records = Vec::new();
        records
            .try_reserve_exact(limit)
            .map_err(|_| "command capture allocation failed")?;
        Ok(Self {
            start_tick: tick,
            limit,
            sequence: [0; 5],
            records,
            omitted: 0,
        })
    }
    pub fn remaining(&self) -> usize {
        self.limit - self.records.len()
    }
    pub fn records(&self) -> &[Record] {
        &self.records
    }
    pub fn omit(&mut self, count: usize) {
        self.omitted = self.omitted.saturating_add(count as u64);
    }
    pub fn record(
        &mut self,
        requested_tick: u32,
        assigned_tick: u32,
        phase: CommandPhase,
        producer: Producer,
        command: Command,
        outcome: Outcome,
    ) {
        if self.remaining() == 0 {
            self.omit(1);
            return;
        }
        let sequence = &mut self.sequence[producer as usize];
        let Some(next) = sequence.checked_add(1) else {
            self.omit(1);
            return;
        };
        self.records.push(Record {
            requested_tick,
            assigned_tick,
            phase,
            producer,
            sequence: *sequence,
            command,
            outcome,
        });
        *sequence = next;
    }
    pub fn finish(self, tick: u32) -> CommandTrace {
        CommandTrace {
            start_tick: self.start_tick,
            end_tick: tick,
            records: self.records,
            omitted: self.omitted,
        }
    }
}
