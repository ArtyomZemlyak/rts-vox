//! Dig economy of the range, by unit kind (plan 245, slices 0, 3, 4 and 6;
//! ADR-672, ADR-673, ADR-674, ADR-675).
//!
//! Every quantity is in world units: a tank and a store hold matter units
//! (one cell of a material carries its density, `range-materials.ron`),
//! radii and reach are world cells. The one count of voxels is the dig
//! sub-pool: it protects the tick, not the economy (ADR-045).
use crate::range::RangeUnitKind;
use serde::{Deserialize, Serialize};

/// Largest dig radius, world units. A digger scans its ball every tick,
/// so the ball is bounded like any other per-tick work (ADR-114).
pub const MAX_DIG_RADIUS: u32 = 32;
/// Largest reach between a digger and its face, world units.
pub const MAX_DIG_REACH: u32 = 1024;
/// Largest tank, matter units; sums of tanks stay far from overflow.
pub const MAX_TANK: u64 = 1 << 40;
/// Largest dig sub-pool, edits in flight.
pub const MAX_DIG_POOL: u32 = 1 << 20;
/// Largest store of a dock and largest base store, matter units: sixty-four
/// docks and the base together stay far from overflow.
pub const MAX_STORE: u64 = 1 << 48;
/// Largest denominator of the refining yield.
pub const MAX_REFINE_DEN: u64 = 1 << 20;
/// Largest number of dock searches in a tick.
pub const MAX_DOCK_SEARCHES: u32 = 1024;
/// Largest number of reclaim searches in a tick.
pub const MAX_RECLAIM_SEARCHES: u32 = 1024;
/// Longest build time of a produced kind, game seconds.
pub const MAX_BUILD_SECS: u32 = 3600;
/// Longest queue of one producer.
pub const MAX_QUEUE: u32 = 64;

fn is_zero(v: &u64) -> bool {
    *v == 0
}
fn is_zero32(v: &u32) -> bool {
    *v == 0
}
fn is_false(v: &bool) -> bool { !*v }
fn is_zero8(v: &u8) -> bool { *v==0 }
pub const DEFAULT_COMMANDER_SUPPLY_REACH: u32 = 400;
pub const DEFAULT_DRONE_FLY_SPEED: [i32; 2] = [8, 12];
pub const DEFAULT_FACTORY_UPGRADE_SPEED_PERCENT: [u32; 3] = [100; 3];
fn default_commander_supply_reach() -> u32 { DEFAULT_COMMANDER_SUPPLY_REACH }
fn commander_supply_reach_is_default(v: &u32) -> bool { *v == DEFAULT_COMMANDER_SUPPLY_REACH }
fn default_drone_fly_speed() -> [i32; 2] { DEFAULT_DRONE_FLY_SPEED }
fn drone_fly_speed_is_default(v: &[i32; 2]) -> bool { *v == DEFAULT_DRONE_FLY_SPEED }
fn default_factory_speed_percent() -> [u32; 4] { [100; 4] }
fn factory_speed_is_default(v: &[u32; 4]) -> bool { *v == default_factory_speed_percent() }
fn default_upgrade_speed_percent() -> [u32; 3] { DEFAULT_FACTORY_UPGRADE_SPEED_PERCENT }
fn upgrade_speed_is_default(v: &[u32; 3]) -> bool { *v == DEFAULT_FACTORY_UPGRADE_SPEED_PERCENT }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum AiDoctrine {
    #[default]
    Adaptive,
    Blitz,
    Industrial,
    TechSurge,
    Fortress,
}

impl AiDoctrine {
    pub const ALL: [Self; 5] = [
        Self::Adaptive,
        Self::Blitz,
        Self::Industrial,
        Self::TechSurge,
        Self::Fortress,
    ];
    pub fn is_default(&self) -> bool {
        *self == Self::Adaptive
    }
    pub fn step(self, forward: bool) -> Self {
        let i = Self::ALL.iter().position(|&d| d == self).unwrap_or(0);
        Self::ALL[(i + if forward { 1 } else { Self::ALL.len() - 1 }) % Self::ALL.len()]
    }
}

/// What one kind does in the economy. A kind with an empty tank does not
/// dig, and then carries no dig parameters at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct KindEconomy {
    pub kind: RangeUnitKind,
    /// Matter the digger's tank holds, matter units.
    pub tank: u64,
    /// Radius of the ball dug around the face, world units.
    pub dig_radius: u32,
    /// Horizontal distance from the digger to its face within which it
    /// digs, world units.
    pub dig_reach: u32,
    /// Dig edits one digger may queue in a tick.
    pub dig_edits_per_tick: u32,
    /// Capacity a living unit of this kind adds to its side's store,
    /// matter units (ADR-673). A kind with a store is a dock: haulers of
    /// its side unload there. Absent in the RON of a slice-1 layout.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub store: u64,
    /// Game seconds a producer spends on a unit of this kind; converted to
    /// ticks once, at load. Zero for a kind nobody produces. The cost is
    /// not a number here: it is the kind's template cells times the
    /// density of its body material.
    #[serde(default, skip_serializing_if = "is_zero32")]
    pub build_secs: u32,
    /// Effective structural density per 100 mm world voxel. Zero retains
    /// the legacy per-body-cell valuation for authored scenes and saves.
    #[serde(default, skip_serializing_if = "is_zero32")]
    pub body_density: u32,
}

/// Captured economic rules. Absent on historical layouts, which retain the
/// legacy preset instead of being silently revalued on load.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Balance {
    pub initial_matter: u64,
    pub commander_matter_per_second: u64,
    pub print_per_second: u64,
    pub repair_per_second: u64,
    pub print_power: u64,
    pub repair_power: u64,
    pub drone_power: u64,
    pub drone_batch: u64,
    pub drone_service_ticks: u32,
    #[serde(default = "default_drone_fly_speed", skip_serializing_if = "drone_fly_speed_is_default")]
    pub drone_fly_speed: [i32; 2],
    pub crawler_unload_ticks: u32,
    pub power_link_reach: u32,
    #[serde(default = "default_commander_supply_reach", skip_serializing_if = "commander_supply_reach_is_default")]
    pub commander_supply_reach: u32,
    /// Commander, Base, PowerPlant T1, T2, T3.
    pub generation: [u64; 5],
    pub factory_power: [u64; 4],
    /// Producer throughput; historical saves keep 100% for every tier.
    #[serde(default = "default_factory_speed_percent", skip_serializing_if = "factory_speed_is_default")]
    pub factory_speed_percent: [u32; 4],
    /// Kil T1->T2, T2->T3, T3->T4 structural upgrade rate relative to `print_per_second`.
    #[serde(default = "default_upgrade_speed_percent", skip_serializing_if = "upgrade_speed_is_default")]
    pub factory_upgrade_speed_percent: [u32; 3],
    pub unique_base: bool,
    pub timed_upgrades: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub queued_crews: bool,
    #[serde(default, skip_serializing_if = "is_zero8")]
    pub greben_crew_drones: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<EconomicAi>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct EconomicAi {
    pub decision_ticks: u32,
    pub defence_radius: u32,
    pub mining_crawlers: u8,
    pub max_combat_units: u16,
    pub max_factories: u8,
    pub expansion_combat_units: u16,
    pub min_power_percent: u8,
    #[serde(default, skip_serializing_if = "AiDoctrine::is_default")]
    pub doctrine: AiDoctrine,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allied_doctrine: Option<AiDoctrine>,
}
impl EconomicAi {
    pub fn doctrine_for(&self, allied: bool) -> AiDoctrine {
        if allied {
            self.allied_doctrine.unwrap_or(self.doctrine)
        } else {
            self.doctrine
        }
    }
}
impl Balance {
    pub fn legacy() -> &'static Self {
        static VALUE: std::sync::OnceLock<Balance> = std::sync::OnceLock::new();
        VALUE.get_or_init(|| ron::from_str(include_str!("../../../data/economy-legacy.ron")).expect("legacy economic rules"))
    }
    pub fn stock() -> &'static Self {
        static VALUE: std::sync::OnceLock<Balance> = std::sync::OnceLock::new();
        VALUE.get_or_init(|| RangeEconomy::stock().balance.expect("stock economic rules"))
    }
    fn validate(&self) -> bool {
        self.initial_matter <= MAX_TANK && self.commander_matter_per_second <= MAX_TANK
            && (1..=MAX_TANK).contains(&self.print_per_second)
            && (1..=MAX_TANK).contains(&self.repair_per_second)
            && (1..=1_000_000).contains(&self.print_power)
            && self.repair_power <= 1_000_000 && self.drone_power <= 1_000_000
            && (1..=MAX_TANK).contains(&self.drone_batch)
            && (1..=252).contains(&self.drone_service_ticks)
            && self.drone_fly_speed.iter().all(|&s| (1..=64).contains(&s))
            && self.drone_fly_speed[0] <= self.drone_fly_speed[1]
            && (1..=1200).contains(&self.crawler_unload_ticks)
            && (1..=100_000).contains(&self.power_link_reach)
            && (100..=100_000).contains(&self.commander_supply_reach)
            && self.generation.iter().chain(&self.factory_power).all(|&p| p <= 1_000_000)
            && self.factory_speed_percent.iter().all(|p| (1..=1000).contains(p))
            && self.factory_upgrade_speed_percent.iter().all(|p| (1..=1000).contains(p))
            && self.greben_crew_drones <= 8
            && self.ai.as_ref().is_none_or(|a| (1..=16).contains(&a.mining_crawlers)
                && (1..=128).contains(&a.max_combat_units) && (1..=8).contains(&a.max_factories)
                && (1..=1200).contains(&a.decision_ticks) && (1..=100_000).contains(&a.defence_radius)
                && a.expansion_combat_units <= a.max_combat_units
                && (1..=100).contains(&a.min_power_percent))
    }
    pub fn generation(&self, kind: RangeUnitKind) -> u64 {
        match kind {
            RangeUnitKind::Commander => self.generation[0], RangeUnitKind::Base => self.generation[1],
            RangeUnitKind::PowerPlantT1 => self.generation[2], RangeUnitKind::PowerPlantT2 => self.generation[3],
            RangeUnitKind::PowerPlantT3 => self.generation[4], _ => 0,
        }
    }
    pub fn factory_speed(&self, kind: RangeUnitKind) -> u32 {
        match kind {
            RangeUnitKind::KilFactoryT1 => self.factory_speed_percent[0],
            RangeUnitKind::KilFactoryT2 => self.factory_speed_percent[1],
            RangeUnitKind::KilFactoryT3 => self.factory_speed_percent[2],
            RangeUnitKind::KilFactoryT4 => self.factory_speed_percent[3],
            _ => 100,
        }
    }
    pub fn upgrade_print_per_second(&self, target: RangeUnitKind) -> u64 {
        let pct = match target {
            RangeUnitKind::KilFactoryT2 => self.factory_upgrade_speed_percent[0],
            RangeUnitKind::KilFactoryT3 => self.factory_upgrade_speed_percent[1],
            RangeUnitKind::KilFactoryT4 => self.factory_upgrade_speed_percent[2],
            _ => 100,
        };
        (u128::from(self.print_per_second) * u128::from(pct) / 100)
            .clamp(1, u128::from(MAX_TANK)) as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DigPeriod {
    pub material: u16,
    pub period: u32,
}

/// Per-material refining yield and optional power boost when raw cargo of
/// `material` is refined at a dock. Materials absent from `conversions` fall
/// back to `bank.refine_num / bank.refine_den` with zero bonus power.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct MaterialConversion {
    pub material: u16,
    pub refine_num: u64,
    pub refine_den: u64,
    /// Internal power-tick reserve credited to the refining dock per
    /// `1_000_000` raw matter units processed (`0` for structural ores).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub power_per_million_iu: u64,
}

/// Bounded parameters and per-tick work ceilings for autonomous mining
/// regions and trackside raw-ore loader hoppers (`trains.md` docking).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeMiningRegions {
    pub max_per_side: u8,
    pub min_side: i32,
    pub max_side: i32,
    pub bench_height: i32,
    pub cell_step: i32,
    pub scan_columns_per_tick: u32,
    pub assign_searches_per_tick: u32,
    pub dock_energy_boost_per_tick: u64,
    pub dock_energy_reserve_cap: u64,
    pub hopper_capacity: u64,
    pub hopper_local_reach: u32,
}

impl RangeMiningRegions {
    pub const fn fallback() -> Self {
        Self {
            max_per_side: 16,
            min_side: 40,
            max_side: 2400,
            bench_height: 32,
            cell_step: 28,
            scan_columns_per_tick: 512,
            assign_searches_per_tick: 8,
            dock_energy_boost_per_tick: 1500,
            dock_energy_reserve_cap: 1_800_000,
            hopper_capacity: 480_000_000,
            hopper_local_reach: 1200,
        }
    }
    pub fn valid(&self) -> bool {
        (1..=32).contains(&self.max_per_side)
            && (16..=512).contains(&self.min_side)
            && (self.min_side..=8192).contains(&self.max_side)
            && (8..=128).contains(&self.bench_height)
            && (8..=64).contains(&self.cell_step)
            && (16..=16384).contains(&self.scan_columns_per_tick)
            && (1..=256).contains(&self.assign_searches_per_tick)
            && self.dock_energy_boost_per_tick <= 1_000_000
            && self.dock_energy_reserve_cap <= 1_000_000_000
            && (1..=MAX_TANK).contains(&self.hopper_capacity)
            && (32..=8192).contains(&self.hopper_local_reach)
    }
}

/// The sides' stores and unloading (plan 245, slice 3; ADR-673). Without
/// it a full tank stops digging and nobody hauls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeBank {
    /// Capacity of each side's store with no dock standing, matter units.
    pub base_store: u64,
    /// Refining yield at unloading, `refine_num / refine_den`, below one:
    /// the rest goes to the RefiningLoss sink.
    pub refine_num: u64,
    pub refine_den: u64,
    /// Horizontal distance from a hauler to its dock within which it
    /// unloads, world units.
    pub unload_reach: u32,
    /// Dock searches of all haulers together in one tick; the rest wait
    /// for the next tick (ADR-114).
    pub dock_searches_per_tick: u32,
}

/// Reclaim at the face and the wreck of a dead digger's tank (plan 245,
/// slice 6; ADR-674). Without it nothing is reclaimed and a dead digger's
/// cargo stays whole in its tank.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeReclaim {
    /// Distance from a digger's face to the centre of a resting piece, or
    /// to a dead digger's hull, within which the digger takes it, world
    /// units.
    pub reach: u32,
    /// Reclaim searches of all diggers together in one tick; the rest wait
    /// for the next tick (ADR-114).
    pub searches_per_tick: u32,
    /// Share of a dead digger's cargo lost to ContainerBreach,
    /// `breach_num / breach_den`; the rest lies with the hull.
    pub breach_num: u64,
    pub breach_den: u64,
    /// Matter one dig edit takes from a dead digger's tank, which has no
    /// cells to count, matter units.
    pub cargo_per_edit: u64,
}

/// What one producer kind builds (ADR-675).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Producer {
    pub kind: RangeUnitKind,
    /// Kinds a living unit of `kind` produces, each with a build time.
    pub produces: Vec<RangeUnitKind>,
}

/// Production by producer kinds (plan 245, slice 4; ADR-675). Without it
/// no kind produces.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeProduction {
    /// Orders one producer holds at once, the one being built included.
    pub queue: u32,
    /// Zero keeps legacy economies without a local supply network.
    #[serde(default, skip_serializing_if = "is_zero32")]
    pub supply_radius: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pipeline_cost_per_cell: u64,
    /// At most one entry per kind; a kind without one produces nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub producers: Vec<Producer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeEconomy {
    /// Dig edits of all diggers together that may wait in the world's edit
    /// queue: the dig sub-pool inside the shared edit ceiling, so a dig
    /// never starves combat edits.
    pub dig_edits_in_flight: u32,
    /// At most one entry per kind; a kind without one does not dig.
    pub kinds: Vec<KindEconomy>,
    /// Stores and hauling; absent in the RON of a slice-1 layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank: Option<RangeBank>,
    /// Reclaim; absent in the RON of a slice-1 or slice-3 layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaim: Option<RangeReclaim>,
    /// Production; absent in the RON of a layout before slice 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub production: Option<RangeProduction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<Balance>,
    /// Excavation effort is independent of fracture strength and loose flow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dig_periods: Vec<DigPeriod>,
    /// Optional per-material refining conversion yields and energy boosts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversions: Vec<MaterialConversion>,
    /// Optional bounded ceilings for autonomous mining regions and raw hoppers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mining_regions: Option<RangeMiningRegions>,
}

impl RangeEconomy {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let e: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        e.validate()?;
        Ok(e)
    }
    /// The stock table, `data/range-economy.ron`.
    pub fn stock() -> Self {
        Self::from_ron(include_str!("../../../data/range-economy.ron")).expect("stock economy")
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.balance.as_ref().is_some_and(|b| b.queued_crews
            && self.production.as_ref().is_some_and(|p|p.queue < u32::from(b.greben_crew_drones)+1)) {
            return Err("crew commissioning requires enough production queue slots".into());
        }
        if self.balance.as_ref().is_some_and(|b| !b.validate())
            || self.dig_periods.len() > 256
            || self.dig_periods.iter().enumerate().any(|(i, d)| d.material == 0 || d.period == 0 || d.period > 8
                || self.dig_periods[..i].iter().any(|p| p.material == d.material)) {
            return Err("invalid economic balance or excavation periods".into());
        }
        if !(1..=MAX_DIG_POOL).contains(&self.dig_edits_in_flight)
            || self.kinds.len() > RangeUnitKind::COUNT
        {
            return Err("range economy exceeds supported bounds".into());
        }
        for (i, k) in self.kinds.iter().enumerate() {
            if self.kinds[..i].iter().any(|o| o.kind == k.kind) {
                return Err("range economy lists a kind twice".into());
            }
            let digs = [k.dig_radius, k.dig_reach, k.dig_edits_per_tick];
            let valid = if k.tank == 0 {
                digs == [0; 3]
            } else {
                k.tank <= MAX_TANK
                    && (1..=MAX_DIG_RADIUS).contains(&k.dig_radius)
                    && (1..=MAX_DIG_REACH).contains(&k.dig_reach)
                    && (1..=self.dig_edits_in_flight).contains(&k.dig_edits_per_tick)
            };
            if !valid || k.store > MAX_STORE || (k.store > 0 && self.bank.is_none()) {
                return Err("range economy kind exceeds supported bounds".into());
            }
            if k.build_secs > MAX_BUILD_SECS {
                return Err("range economy production exceeds supported bounds".into());
            }
            if k.body_density > crate::MAX_DENSITY {
                return Err("range structural density or generation exceeds supported bounds".into());
            }
        }
        if let Some(p) = &self.production {
            // A producer draws on its side's store: it needs the bank, and
            // every product a build time. A kind or product listed twice
            // would be inert data.
            let bad = |(i, e): (usize, &Producer)| {
                p.producers[..i].iter().any(|o| o.kind == e.kind)
                    || e.produces.is_empty()
                    || e.produces.len() > RangeUnitKind::COUNT
                    || e.produces.iter().enumerate().any(|(j, k)| {
                        e.produces[..j].contains(k)
                            || self.kind(*k).is_none_or(|x| x.build_secs == 0)
                    })
            };
            if !(1..=MAX_QUEUE).contains(&p.queue)
                || p.supply_radius > 100_000
                || p.pipeline_cost_per_cell > 1_000_000
                || (p.supply_radius == 0) != (p.pipeline_cost_per_cell == 0)
                || p.producers.len() > RangeUnitKind::COUNT
                || (!p.producers.is_empty() && self.bank.is_none())
                || p.producers.iter().enumerate().any(bad)
            {
                return Err("range economy production exceeds supported bounds".into());
            }
        }
        if let Some(b) = &self.bank {
            if b.base_store > MAX_STORE
                || !(1..=MAX_REFINE_DEN).contains(&b.refine_den)
                || !(1..b.refine_den).contains(&b.refine_num)
                || !(1..=MAX_DIG_REACH).contains(&b.unload_reach)
                || !(1..=MAX_DOCK_SEARCHES).contains(&b.dock_searches_per_tick)
            {
                return Err("range economy bank exceeds supported bounds".into());
            }
        }
        if let Some(r) = &self.reclaim {
            if !(1..=MAX_DIG_REACH).contains(&r.reach)
                || !(1..=MAX_RECLAIM_SEARCHES).contains(&r.searches_per_tick)
                || !(1..=MAX_REFINE_DEN).contains(&r.breach_den)
                || r.breach_num > r.breach_den
                || !(1..=u64::from(crate::MAX_DENSITY)).contains(&r.cargo_per_edit)
            {
                return Err("range economy reclaim exceeds supported bounds".into());
            }
        }
        if self.conversions.len() > 256
            || self.conversions.iter().enumerate().any(|(i, c)| {
                c.material == 0
                    || !(1..=MAX_REFINE_DEN).contains(&c.refine_den)
                    || !(1..c.refine_den).contains(&c.refine_num)
                    || c.power_per_million_iu > 1_000_000
                    || self.conversions[..i].iter().any(|p| p.material == c.material)
            })
        {
            return Err("invalid material conversion table".into());
        }
        if self.mining_regions.as_ref().is_some_and(|r| !r.valid()) {
            return Err("invalid mining regions ceilings".into());
        }
        Ok(())
    }
    /// Effective refining conversion `(refine_num, refine_den, power_per_million_iu)`
    /// for `material`, falling back to `bank.refine_num / bank.refine_den`.
    pub fn conversion_for(&self, material: u16) -> Option<(u64, u64, u64)> {
        if let Some(c) = self.conversions.iter().find(|c| c.material == material) {
            return Some((c.refine_num, c.refine_den, c.power_per_million_iu));
        }
        self.bank.map(|b| (b.refine_num, b.refine_den, 0))
    }
    /// Whether `material` carries a distinct conversion entry from the bank default.
    pub fn has_custom_conversion(&self, material: u16) -> bool {
        self.conversions.iter().any(|c| {
            c.material == material
                && self.bank.is_none_or(|b| {
                    c.refine_num != b.refine_num
                        || c.refine_den != b.refine_den
                        || c.power_per_million_iu != 0
                })
        })
    }
    pub fn regions_config(&self) -> RangeMiningRegions {
        self.mining_regions.unwrap_or_else(RangeMiningRegions::fallback)
    }
    /// The kind's entry, if it has one.
    pub fn kind(&self, kind: RangeUnitKind) -> Option<&KindEconomy> {
        self.kinds.iter().find(|k| k.kind == kind)
    }
    pub fn kind_mut(&mut self, kind: RangeUnitKind) -> Option<&mut KindEconomy> {
        self.kinds.iter_mut().find(|k| k.kind == kind)
    }
    /// Whether this kind digs: its tank holds something.
    pub fn digs(&self, kind: RangeUnitKind) -> bool {
        self.kind(kind).is_some_and(|k| k.tank > 0)
    }
    /// Store a living unit of this kind adds to its side; a dock has one.
    pub fn store(&self, kind: RangeUnitKind) -> u64 {
        self.kind(kind).map_or(0, |k| k.store)
    }
    /// What a unit of this kind produces; empty for a kind that does not.
    pub fn products(&self, producer: RangeUnitKind) -> &[RangeUnitKind] {
        self.production
            .as_ref()
            .and_then(|p| p.producers.iter().find(|e| e.kind == producer))
            .map_or(&[], |e| &e.produces)
    }
    /// Whether a unit of `producer`'s kind produces `kind`.
    pub fn produces(&self, producer: RangeUnitKind, kind: RangeUnitKind) -> bool {
        self.products(producer).contains(&kind)
    }
    /// Whether some kind produces `kind`.
    pub fn produced(&self, kind: RangeUnitKind) -> bool {
        self.production
            .as_ref()
            .is_some_and(|p| p.producers.iter().any(|e| e.produces.contains(&kind)))
    }
    /// Whether any kind produces.
    pub fn any_producer(&self) -> bool {
        self.production
            .as_ref()
            .is_some_and(|p| !p.producers.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commissioning_rules_are_optional_and_reject_invalid_budgets() {
        let old=ron::ser::to_string(Balance::legacy()).unwrap();
        assert!(!old.contains("queued_crews") && !old.contains("greben_crew_drones") && !old.contains("ai:"));
        assert_eq!(ron::from_str::<Balance>(&old).unwrap(),*Balance::legacy());
        let mut e=RangeEconomy::stock();
        assert!(e.produces(RangeUnitKind::GrebenStorage,RangeUnitKind::Crawler));
        assert_eq!(e.balance.as_ref().unwrap().greben_crew_drones,8);
        e.production.as_mut().unwrap().queue=8;
        assert!(e.validate().is_err(),"a complete crew must fit the queue");
        e.production.as_mut().unwrap().queue=16;
        e.balance.as_mut().unwrap().ai.as_mut().unwrap().decision_ticks=0;
        assert!(e.validate().is_err());
    }

    #[test]
    fn stock_economy_lists_every_kind_and_the_crawler_digs() {
        let e = RangeEconomy::stock();
        for kind in RangeUnitKind::ALL {
            assert!(e.kind(kind).is_some(), "{kind:?}");
            assert_eq!(e.digs(kind), matches!(kind, RangeUnitKind::Crawler | RangeUnitKind::Commander));
        }
        // The base is the stock dock (ADR-673).
        assert!(e.bank.is_some());
        assert!(e.store(RangeUnitKind::Base) > 0);
        assert_eq!(e.store(RangeUnitKind::Tank), 0);
        // Reclaim is on (ADR-674).
        assert!(e.reclaim.is_some());
        // Kil builds tanks and Greben replaces construction drones.
        assert!(e.production.is_some());
        assert_eq!(e.production.as_ref().unwrap().supply_radius, 2800);
        assert_eq!(e.production.as_ref().unwrap().pipeline_cost_per_cell, 500);
        assert!(e.produces(RangeUnitKind::KilFactoryT1, RangeUnitKind::Tank));
        assert!(e.produces(RangeUnitKind::GrebenStorage, RangeUnitKind::SkobaDrone));
        assert_eq!(
            e.products(RangeUnitKind::KilFactoryT1),
            &[RangeUnitKind::Tank, RangeUnitKind::EidolonTank, RangeUnitKind::Meridian,
              RangeUnitKind::Artillery, RangeUnitKind::Crawler, RangeUnitKind::EclipseT1,
              RangeUnitKind::AegisVortexT1, RangeUnitKind::KilFactoryT2]
        );
        let lines = [RangeUnitKind::KilFactoryT1,RangeUnitKind::KilFactoryT2,
                     RangeUnitKind::KilFactoryT3,RangeUnitKind::KilFactoryT4];
        for (i, line) in lines.into_iter().enumerate() {
            assert!(e.produces(line, RangeUnitKind::Meridian));
            assert!(e.produces(line, RangeUnitKind::EclipseT1));
            assert!(e.produces(line, RangeUnitKind::AegisVortexT1));
            assert_eq!(e.produces(line, RangeUnitKind::BehemothT3), i >= 2);
            assert_eq!(e.produces(line, RangeUnitKind::NimbusT4), i >= 3);
            assert_eq!(e.produces(line, RangeUnitKind::Iris), i >= 1);
            assert_eq!(e.produces(line, RangeUnitKind::Fumarole), i >= 2);
        }
        for producer in &e.production.as_ref().unwrap().producers {
            for &kind in &producer.produces {
                assert!(e.kind(kind).is_some_and(|k| k.build_secs > 0), "{kind:?} has no production time");
            }
        }
    }

    #[test]
    fn factory_speed_is_bounded_captured_and_defaults_to_legacy_throughput() {
        let e = RangeEconomy::stock();
        let text = ron::ser::to_string(&e).unwrap();
        assert_eq!(RangeEconomy::from_ron(&text).unwrap(), e);
        let b = e.balance.as_ref().unwrap();
        assert_eq!(b.factory_speed_percent, [100, 160, 250, 400]);
        assert_eq!(b.factory_upgrade_speed_percent, [125, 160, 200]);
        assert_eq!(b.drone_fly_speed, [13, 20]);
        assert_eq!(b.commander_supply_reach, 900);
        assert_eq!(b.ai.as_ref().unwrap().doctrine, AiDoctrine::Adaptive);
        assert!(!text.contains("doctrine"));
        let legacy_text = ron::ser::to_string(Balance::legacy()).unwrap();
        assert!(!legacy_text.contains("factory_speed_percent"));
        assert!(!legacy_text.contains("factory_upgrade_speed_percent"));
        assert!(!legacy_text.contains("drone_fly_speed"));
        assert!(!legacy_text.contains("commander_supply_reach"));
        let old: Balance = ron::from_str(&legacy_text).unwrap();
        assert_eq!(old.factory_speed_percent, [100; 4]);
        assert_eq!(old.factory_upgrade_speed_percent, [100; 3]);
        assert_eq!(old.drone_fly_speed, DEFAULT_DRONE_FLY_SPEED);
        assert_eq!(old.commander_supply_reach, DEFAULT_COMMANDER_SUPPLY_REACH);
        for value in [0, 1001] {
            let mut bad = e.clone();
            bad.balance.as_mut().unwrap().factory_speed_percent[3] = value;
            assert!(bad.validate().is_err());
            let mut bad_up = e.clone();
            bad_up.balance.as_mut().unwrap().factory_upgrade_speed_percent[2] = value;
            assert!(bad_up.validate().is_err());
        }
        for doctrine in AiDoctrine::ALL {
            let mut with_doc = e.clone();
            with_doc.balance.as_mut().unwrap().ai.as_mut().unwrap().doctrine = doctrine;
            let encoded = ron::ser::to_string(&with_doc).unwrap();
            assert!(!encoded.contains("allied_doctrine"));
            assert_eq!(RangeEconomy::from_ron(&encoded).unwrap(), with_doc);
        }
        let mut asym = e.clone();
        let ai = asym.balance.as_mut().unwrap().ai.as_mut().unwrap();
        ai.doctrine = AiDoctrine::Fortress;
        ai.allied_doctrine = Some(AiDoctrine::Blitz);
        assert_eq!(ai.doctrine_for(true), AiDoctrine::Blitz);
        assert_eq!(ai.doctrine_for(false), AiDoctrine::Fortress);
        let asym_ron = ron::ser::to_string(&asym).unwrap();
        assert_eq!(RangeEconomy::from_ron(&asym_ron).unwrap(), asym);
    }

    #[test]
    fn a_slice_one_economy_reads_and_writes_without_a_bank() {
        let mut e = RangeEconomy::stock();
        e.bank = None;
        e.reclaim = None;
        e.production = None;
        e.kinds.iter_mut().for_each(|k| {
            k.store = 0;
            k.build_secs = 0;
        });
        let text = ron::ser::to_string(&e).unwrap();
        assert!(
            !text.contains("store")
                && !text.contains("bank")
                && !text.contains("reclaim")
                && !text.contains("produc")
                && !text.contains("build_secs"),
            "{text}"
        );
        assert_eq!(RangeEconomy::from_ron(&text).unwrap(), e);
    }

    #[test]
    fn a_slice_three_economy_reads_and_writes_without_reclaim() {
        let mut e = RangeEconomy::stock();
        e.reclaim = None;
        e.production = None;
        let text = ron::ser::to_string(&e).unwrap();
        assert!(text.contains("bank") && !text.contains("reclaim"), "{text}");
        assert_eq!(RangeEconomy::from_ron(&text).unwrap(), e);
    }

    #[test]
    fn a_producer_lists_its_kinds_and_reads_back() {
        let mut e = RangeEconomy::stock();
        e.production.as_mut().unwrap().producers = vec![Producer {
            kind: RangeUnitKind::Base,
            produces: vec![RangeUnitKind::Tank, RangeUnitKind::Strider],
        }];
        e.kind_mut(RangeUnitKind::Tank).unwrap().build_secs = 2;
        e.kind_mut(RangeUnitKind::Strider).unwrap().build_secs = 3;
        e.validate().unwrap();
        assert!(e.any_producer());
        assert!(e.produces(RangeUnitKind::Base, RangeUnitKind::Tank));
        assert!(!e.produces(RangeUnitKind::Base, RangeUnitKind::Spider));
        assert!(!e.produces(RangeUnitKind::Tank, RangeUnitKind::Tank));
        assert!(e.produced(RangeUnitKind::Strider) && !e.produced(RangeUnitKind::Base));
        let text = ron::ser::to_string(&e).unwrap();
        assert!(text.contains("produces") && text.contains("build_secs"));
        assert_eq!(RangeEconomy::from_ron(&text).unwrap(), e);
        let broken: [fn(&mut RangeEconomy); 8] = [
            // A product needs a build time.
            |e| e.kind_mut(RangeUnitKind::Tank).unwrap().build_secs = 0,
            |e| e.kind_mut(RangeUnitKind::Tank).unwrap().build_secs = MAX_BUILD_SECS + 1,
            // Listed once.
            |e| {
                e.production.as_mut().unwrap().producers[0]
                    .produces
                    .push(RangeUnitKind::Tank)
            },
            |e| {
                let p = e.production.as_mut().unwrap();
                p.producers.push(p.producers[0].clone());
            },
            // A producer without products is inert.
            |e| e.production.as_mut().unwrap().producers[0].produces.clear(),
            // A producer needs the bank it pays from.
            |e| {
                e.bank = None;
                e.kinds.iter_mut().for_each(|k| k.store = 0);
            },
            |e| e.production.as_mut().unwrap().queue = 0,
            |e| e.production.as_mut().unwrap().queue = MAX_QUEUE + 1,
        ];
        for f in broken {
            let mut b = e.clone();
            f(&mut b);
            assert!(b.validate().is_err(), "{b:?}");
        }
    }

    #[test]
    fn the_loader_refuses_broken_economies() {
        let mut e = RangeEconomy::stock();
        let tank = e.kind_mut(RangeUnitKind::Tank).unwrap();
        tank.tank = 12_000;
        tank.dig_radius = 3;
        tank.dig_reach = 40;
        tank.dig_edits_per_tick = 16;
        e.validate().unwrap();
        let text = ron::ser::to_string(&e).unwrap();
        assert_eq!(RangeEconomy::from_ron(&text).unwrap(), e);
        let broken: [fn(&mut RangeEconomy); 19] = [
            |e| e.dig_edits_in_flight = 0,
            |e| e.kinds[0].dig_radius = 0,
            |e| e.kinds[0].dig_radius = MAX_DIG_RADIUS + 1,
            |e| e.kinds[0].dig_edits_per_tick = e.dig_edits_in_flight + 1,
            |e| e.kinds[0].tank = MAX_TANK + 1,
            // An empty tank carries no inert dig parameters.
            |e| e.kinds[1].dig_reach = 5,
            |e| e.kinds[1].kind = e.kinds[0].kind,
            // A dock needs the bank its store raises.
            |e| e.bank = None,
            |e| e.kinds[0].store = MAX_STORE + 1,
            |e| e.bank.as_mut().unwrap().refine_num = 0,
            // The refining yield is below one: the sink is on (07-economy).
            |e| {
                let b = e.bank.as_mut().unwrap();
                b.refine_num = b.refine_den;
            },
            |e| e.bank.as_mut().unwrap().unload_reach = 0,
            |e| e.bank.as_mut().unwrap().dock_searches_per_tick = 0,
            |e| e.reclaim.as_mut().unwrap().reach = 0,
            |e| e.reclaim.as_mut().unwrap().reach = MAX_DIG_REACH + 1,
            |e| e.reclaim.as_mut().unwrap().searches_per_tick = 0,
            |e| e.reclaim.as_mut().unwrap().breach_den = 0,
            // The breach loses no more than the cargo.
            |e| {
                let r = e.reclaim.as_mut().unwrap();
                r.breach_num = r.breach_den + 1;
            },
            |e| e.reclaim.as_mut().unwrap().cargo_per_edit = 0,
        ];
        for f in broken {
            let mut b = e.clone();
            f(&mut b);
            assert!(b.validate().is_err(), "{b:?}");
        }
    }
}
