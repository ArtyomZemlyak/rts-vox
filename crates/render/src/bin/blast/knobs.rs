//! Live tuning of the range (ADR-298): a second panel of knobs the owner
//! turns while the range runs, saved to and loaded from
//! `out/range-tuning.txt`. Simulation numbers go through the range's own
//! control surface. Chassis, debris, material strength and melt are typed engine
//! commands. Density affects newly extracted terrain. Picture is render-only.
use super::panel::Action;
use super::*;
use bevy::post_process::bloom::Bloom;
use modding::tuning::Chassis;
use sim_core::blast::battle::commands::{Command, DebrisField, MaterialField, MotionField};
use sim_core::blast::read_model::{MotionParameters, Parameters};
use std::collections::BTreeMap;

/// Where the saved knobs live; a plain `key value` per line.
pub const FILE: &str = "out/range-tuning.txt";
/// Rows a group may show at once; the tank and walker groups fill them.
pub const SLOTS: usize = 20;
// Technical bound accepted by ExplosionConfig::validate. The UI must not
// clamp a stock preset's work allowance down when its '+' button is pressed.
const WAVE_WORK_MAX: usize = 1 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Weapon,
    Tank,
    Walker,
    Debris,
    Density,
    Strength,
    Picture,
    Interface,
}
impl Group {
    pub const ALL: [Group; 8] = [
        Group::Weapon,
        Group::Tank,
        Group::Walker,
        Group::Debris,
        Group::Density,
        Group::Strength,
        Group::Picture,
        Group::Interface,
    ];
    pub const TABS: [Group; 8] = [
        Group::Interface,
        Group::Picture,
        Group::Weapon,
        Group::Tank,
        Group::Walker,
        Group::Debris,
        Group::Density,
        Group::Strength,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Group::Weapon => "Оружие",
            Group::Tank => "Танк",
            Group::Walker => "Шагоход",
            Group::Debris => "Обломки",
            Group::Density => "Плотность",
            Group::Strength => "Прочность",
            Group::Picture => "Картинка",
            Group::Interface => "Интерфейс",
        }
    }
}

pub struct Knob {
    pub key: &'static str,
    pub group: Group,
    pub label: &'static str,
    pub step: f64,
    pub min: f64,
    pub max: f64,
}
const fn k(
    key: &'static str,
    group: Group,
    label: &'static str,
    step: f64,
    min: f64,
    max: f64,
) -> Knob {
    Knob {
        key,
        group,
        label,
        step,
        min,
        max,
    }
}
macro_rules! chassis_knobs {
    ($prefix:literal, $group:expr) => {
        [
            k(
                concat!($prefix, ".speed"),
                $group,
                "Скорость",
                2.0,
                1.0,
                200.0,
            ),
            k(
                concat!($prefix, ".step"),
                $group,
                "Шаг подъёма",
                1.0,
                1.0,
                8.0,
            ),
            k(
                concat!($prefix, ".stiffness"),
                $group,
                "Жёсткость подвески",
                1.0,
                1.0,
                200.0,
            ),
            k(
                concat!($prefix, ".damping"),
                $group,
                "Демпфер подвески",
                1.0,
                0.0,
                100.0,
            ),
            k(
                concat!($prefix, ".travel_cm"),
                $group,
                "Ход подвески, см",
                2.0,
                2.0,
                200.0,
            ),
            k(
                concat!($prefix, ".clearance_cm"),
                $group,
                "Клиренс, см",
                5.0,
                5.0,
                400.0,
            ),
            k(
                concat!($prefix, ".inertia"),
                $group,
                "Инерция корпуса",
                5.0,
                1.0,
                2000.0,
            ),
            k(
                concat!($prefix, ".ang_damp"),
                $group,
                "Угловое трение",
                1.0,
                0.0,
                50.0,
            ),
            k(
                concat!($prefix, ".max_tilt_pct"),
                $group,
                "Предел завала, %",
                1.0,
                50.0,
                100.0,
            ),
            k(
                concat!($prefix, ".contact_cm"),
                $group,
                "Длина контакта, см",
                10.0,
                0.0,
                1000.0,
            ),
            k(
                concat!($prefix, ".approach_pct"),
                $group,
                "Угол наезда, %",
                5.0,
                1.0,
                300.0,
            ),
            k(
                concat!($prefix, ".settle_pct"),
                $group,
                "Поправка за тик, %",
                5.0,
                1.0,
                100.0,
            ),
            k(
                concat!($prefix, ".settle_tilt_pct"),
                $group,
                "Доля наклона, %",
                5.0,
                0.0,
                100.0,
            ),
            k(
                concat!($prefix, ".thrust"),
                $group,
                "Тяга",
                4.0,
                1.0,
                1000.0,
            ),
            k(
                concat!($prefix, ".brake"),
                $group,
                "Тормоз",
                4.0,
                1.0,
                1000.0,
            ),
            k(
                concat!($prefix, ".turn"),
                $group,
                "Поворот",
                4.0,
                1.0,
                1000.0,
            ),
            k(
                concat!($prefix, ".climb"),
                $group,
                "Подъём, %",
                5.0,
                0.0,
                300.0,
            ),
            k(
                concat!($prefix, ".descend"),
                $group,
                "Спуск, %",
                5.0,
                0.0,
                300.0,
            ),
        ]
    };
}
const TANK: [Knob; 18] = chassis_knobs!("tank", Group::Tank);
const WALKER: [Knob; 18] = chassis_knobs!("walker", Group::Walker);
const WEAPON: [Knob; 13] = [
    k(
        "weapon.energy",
        Group::Weapon,
        "Сила волны",
        100.0,
        100.0,
        1_000_000.0,
    ),
    k(
        "weapon.material_energy_j",
        Group::Weapon,
        "Энергия на обломки, Дж",
        1_000_000.0,
        0.0,
        ExplosionConfig::MAX_MATERIAL_ENERGY_J as f64,
    ),
    k(
        "weapon.hull_impulse_milli",
        Group::Weapon,
        "Толчок корпуса",
        10.0,
        0.0,
        100_000.0,
    ),
    k(
        "weapon.soil_resistance",
        Group::Weapon,
        "Сопротивление грунта",
        10.0,
        1.0,
        1_000_000.0,
    ),
    k(
        "weapon.concrete_resistance",
        Group::Weapon,
        "Сопротивление бетона",
        10.0,
        1.0,
        1_000_000.0,
    ),
    k(
        "weapon.steel_resistance",
        Group::Weapon,
        "Сопротивление стали",
        10.0,
        1.0,
        1_000_000.0,
    ),
    k(
        "weapon.armour_milli",
        Group::Weapon,
        "Броня машин, тысячные",
        50.0,
        1.0,
        10_000.0,
    ),
    k(
        "weapon.fragment_box",
        Group::Weapon,
        "Куски, ячеек в стороне",
        1.0,
        1.0,
        4.0,
    ),
    k(
        "weapon.heat_units",
        Group::Weapon,
        "Радиус нагрева",
        1.0,
        0.0,
        32.0,
    ),
    k(
        "weapon.heat_per_cell",
        Group::Weapon,
        "Тепло на ячейку",
        10.0,
        0.0,
        100_000.0,
    ),
    k(
        "weapon.gas_source_radius",
        Group::Weapon,
        "Радиус дыма",
        1.0,
        1.0,
        60.0,
    ),
    k(
        "weapon.wave_work_per_tick",
        Group::Weapon,
        "Работа волны за тик",
        512.0,
        64.0,
        WAVE_WORK_MAX as f64,
    ),
    k(
        "weapon.capture_cells_per_tick",
        Group::Weapon,
        "Съём сетки за тик, ячеек",
        5_000.0,
        1_000.0,
        1_000_000.0,
    ),
];
const DEBRIS: [Knob; 14] = [
    k(
        "debris.drag_pct",
        Group::Debris,
        "Воздух, % скорости за тик",
        1.0,
        0.0,
        100.0,
    ),
    k(
        "debris.bounce_pct",
        Group::Debris,
        "Отскок, %",
        1.0,
        0.0,
        99.0,
    ),
    k(
        "debris.friction_pct",
        Group::Debris,
        "Трение, %",
        1.0,
        0.0,
        100.0,
    ),
    k(
        "debris.sleep_mm_s",
        Group::Debris,
        "Порог покоя, мм/с",
        50.0,
        1.0,
        5000.0,
    ),
    k(
        "debris.push_pct",
        Group::Debris,
        "Толчок корпусом, %",
        10.0,
        0.0,
        1000.0,
    ),
    k(
        "debris.push_up_pct",
        Group::Debris,
        "Подъём толчка, %",
        5.0,
        0.0,
        100.0,
    ),
    k(
        "debris.rest_check_ticks",
        Group::Debris,
        "Проверка опоры, тиков",
        1.0,
        1.0,
        600.0,
    ),
    k(
        "debris.pile_cell",
        Group::Debris,
        "Ячейка кучи",
        1.0,
        1.0,
        32.0,
    ),
    k(
        "debris.scatter_pct",
        Group::Debris,
        "Разброс направления, %",
        5.0,
        0.0,
        100.0,
    ),
    k(
        "debris.speed_min_pct",
        Group::Debris,
        "Минимум скорости обломков, %",
        5.0,
        0.0,
        100.0,
    ),
    k(
        "debris.small_piece_pct",
        Group::Debris,
        "Мелкие зоны раскола грунта, %",
        5.0,
        0.0,
        100.0,
    ),
    k(
        "debris.lift_pct",
        Group::Debris,
        "Подброс осколков, %",
        5.0,
        0.0,
        100.0,
    ),
    k(
        "debris.motion_pct",
        Group::Debris,
        "Доля энергии в полёт, %",
        1.0,
        0.0,
        99.0,
    ),
    k(
        "debris.max_flying",
        Group::Debris,
        "Летящих кусков, не больше",
        256.0,
        1.0,
        32_768.0,
    ),
];
const MATERIAL_NAMES: [&str; 8] = [
    "Грунт",
    "Бетон",
    "Сталь",
    "Крона",
    "Ствол",
    "Камень",
    "Дёрн",
    "Площадка",
];
macro_rules! material_knobs {
    ($field:literal, $group:expr, $step:expr, $max:expr) => {
        [
            k(
                concat!($field, ".1"),
                $group,
                MATERIAL_NAMES[0],
                $step,
                1.0,
                $max,
            ),
            k(
                concat!($field, ".2"),
                $group,
                MATERIAL_NAMES[1],
                $step,
                1.0,
                $max,
            ),
            k(
                concat!($field, ".3"),
                $group,
                MATERIAL_NAMES[2],
                $step,
                1.0,
                $max,
            ),
            k(
                concat!($field, ".4"),
                $group,
                MATERIAL_NAMES[3],
                $step,
                1.0,
                $max,
            ),
            k(
                concat!($field, ".5"),
                $group,
                MATERIAL_NAMES[4],
                $step,
                1.0,
                $max,
            ),
            k(
                concat!($field, ".6"),
                $group,
                MATERIAL_NAMES[5],
                $step,
                1.0,
                $max,
            ),
            k(
                concat!($field, ".7"),
                $group,
                MATERIAL_NAMES[6],
                $step,
                1.0,
                $max,
            ),
            k(
                concat!($field, ".8"),
                $group,
                MATERIAL_NAMES[7],
                $step,
                1.0,
                $max,
            ),
        ]
    };
}
const DENSITY: [Knob; 8] = material_knobs!("density", Group::Density, 10.0, 5000.0);
const STRENGTH: [Knob; 8] = material_knobs!("strength", Group::Strength, 5.0, 5000.0);
const MELT: [Knob; 2] = [
    k(
        "melt.2",
        Group::Strength,
        "Плавление бетона",
        20.0,
        0.0,
        100_000.0,
    ),
    k(
        "melt.3",
        Group::Strength,
        "Плавление стали",
        20.0,
        0.0,
        100_000.0,
    ),
];
const PICTURE: [Knob; 10] = [
    k(
        "picture.smoke_extinction",
        Group::Picture,
        "Плотность дыма",
        0.05,
        0.05,
        3.0,
    ),
    k(
        "picture.ground_glow",
        Group::Picture,
        "Свечение прогретой земли",
        0.1,
        0.0,
        3.0,
    ),
    k(
        "picture.bloom",
        Group::Picture,
        "Свечение (bloom)",
        0.05,
        0.0,
        1.0,
    ),
    k(
        "picture.ambient_brightness",
        Group::Picture,
        "Заполняющий свет",
        5.0,
        0.0,
        400.0,
    ),
    k(
        "picture.blast_size",
        Group::Picture,
        "Клуб взрыва, радиусов",
        0.1,
        0.1,
        5.0,
    ),
    k(
        "picture.blast_puffs",
        Group::Picture,
        "Клубов взрыва",
        1.0,
        0.0,
        24.0,
    ),
    k(
        "picture.spark_size",
        Group::Picture,
        "Искра, вокселей",
        0.1,
        0.1,
        5.0,
    ),
    k(
        "picture.gas_display_cm",
        Group::Picture,
        "Кубик дыма, см",
        8.0,
        10.0,
        160.0,
    ),
    k(
        "picture.smoke_size",
        Group::Picture,
        "Дым подбитой, вокселей",
        1.0,
        1.0,
        60.0,
    ),
    k(
        "picture.dust_alpha",
        Group::Picture,
        "Плотность пыли",
        0.05,
        0.0,
        1.0,
    ),
];

pub(super) fn world_mood(name: &str) -> render::world_light::Mood {
    render::world_light::Mood::parse(name).expect("--look dramatic/golden, legacy, overcast or dusk")
}

/// Every knob, in the order the groups show them.
pub fn knobs() -> impl Iterator<Item = &'static Knob> {
    WEAPON
        .iter()
        .chain(TANK.iter())
        .chain(WALKER.iter())
        .chain(DEBRIS.iter())
        .chain(DENSITY.iter())
        .chain(STRENGTH.iter())
        .chain(MELT.iter())
        .chain(PICTURE.iter())
}
fn knob(key: &str) -> Option<&'static Knob> {
    knobs().find(|k| k.key == key)
}

/// The turned knobs and the panel's state.
#[derive(Resource, Default)]
pub struct Overrides {
    pub values: BTreeMap<&'static str, f64>,
    /// What every knob read before anything was turned: the reset target.
    base: BTreeMap<&'static str, f64>,
    pub open: bool,
    pub group: usize,
    /// Persistent CLI override (`--dev-knobs`), preserved across mode transitions.
    pub cli_dev_knobs: bool,
    /// Effective exposure of internal simulation-tuning tabs (`СТЕНД`):
    /// `cli_dev_knobs || laboratory.active()`.
    pub dev_knobs: bool,
    started: bool,
    ignore_saved: bool,
    last_tick: u32,
    last_generation: Option<u64>,
    pub notice: String,
    /// The row whose number is being typed, and the digits so far.
    pub editing: Option<(usize, String)>,
}

impl Overrides {
    pub fn new(open: bool, ignore_saved: bool) -> Self {
        Self {
            open,
            ignore_saved,
            cli_dev_knobs: true,
            dev_knobs: true,
            ..Default::default()
        }
    }
    pub fn allows_group(&self, group: Group) -> bool {
        self.dev_knobs || matches!(group, Group::Interface | Group::Picture)
    }
    pub fn effective_group(&self) -> Group {
        let raw = Group::ALL[self.group.min(Group::ALL.len() - 1)];
        if self.allows_group(raw) {
            raw
        } else {
            Group::Interface
        }
    }
    pub fn sync_dev_knobs(&mut self, lab_active: bool) {
        self.dev_knobs = self.cli_dev_knobs || lab_active;
        let raw = Group::ALL[self.group.min(Group::ALL.len() - 1)];
        if !self.allows_group(raw) {
            self.group = Group::ALL
                .iter()
                .position(|g| *g == Group::Interface)
                .unwrap_or(0);
            self.editing = None;
        }
    }
}

/// The weapon preset with the turned weapon knobs on top of the power
/// scaling: the knob shows the value in force, and the value it sets is
/// the one in force whatever the power button says.
pub fn effective_config(
    energy: bool,
    anni: bool,
    power: u32,
    delivery: Delivery,
    o: &Overrides,
) -> ExplosionConfig {
    with_weapon_overrides(weapon_config(energy, anni, power, delivery), o)
}

pub(super) fn with_weapon_overrides(mut c: ExplosionConfig, o: &Overrides) -> ExplosionConfig {
    for (key, v) in &o.values {
        if let Some(f) = key.strip_prefix("weapon.") {
            set_weapon(&mut c, f, *v);
        }
    }
    c
}
fn u(v: f64) -> u32 {
    v.round().clamp(0.0, u32::MAX as f64) as u32
}
fn i(v: f64) -> i32 {
    v.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32
}
fn set_weapon(c: &mut ExplosionConfig, f: &str, v: f64) {
    match f {
        "energy" => c.energy = u(v).clamp(1, 1_000_000),
        "material_energy_j" => {
            c.material_energy_j = u(v).min(ExplosionConfig::MAX_MATERIAL_ENERGY_J)
        }
        "hull_impulse_milli" => c.hull_impulse_milli = u(v).min(100_000),
        "soil_resistance" => c.soil_resistance = u(v).max(1),
        "concrete_resistance" => c.concrete_resistance = u(v).max(1),
        "steel_resistance" => c.steel_resistance = u(v).max(1),
        "armour_milli" => c.unit_role_resistance_milli[0] = u(v).clamp(1, 10_000),
        "fragment_box" => c.fragment_box = u(v).clamp(1, 4),
        "heat_units" => c.heat_units = i(v).clamp(0, 32),
        "heat_per_cell" => c.heat_per_cell = u(v),
        "gas_source_radius" => c.gas_source_radius = i(v).max(1),
        "wave_work_per_tick" => c.wave_work_per_tick = (u(v) as usize).clamp(64, WAVE_WORK_MAX),
        "capture_cells_per_tick" => c.capture_cells_per_tick = u(v).max(1000) as usize,
        _ => {}
    }
}
fn get_weapon(c: &ExplosionConfig, f: &str) -> Option<f64> {
    Some(match f {
        "energy" => f64::from(c.energy),
        "material_energy_j" => f64::from(c.material_energy_j),
        "hull_impulse_milli" => f64::from(c.hull_impulse_milli),
        "soil_resistance" => f64::from(c.soil_resistance),
        "concrete_resistance" => f64::from(c.concrete_resistance),
        "steel_resistance" => f64::from(c.steel_resistance),
        "armour_milli" => f64::from(c.unit_role_resistance_milli[0]),
        "fragment_box" => f64::from(c.fragment_box),
        "heat_units" => f64::from(c.heat_units),
        "heat_per_cell" => f64::from(c.heat_per_cell),
        "gas_source_radius" => f64::from(c.gas_source_radius),
        "wave_work_per_tick" => c.wave_work_per_tick as f64,
        "capture_cells_per_tick" => c.capture_cells_per_tick as f64,
        _ => return None,
    })
}
fn chassis_field<'a>(c: &'a mut Chassis, f: &str) -> Option<&'a mut i32> {
    Some(match f {
        "stiffness" => &mut c.stiffness,
        "damping" => &mut c.damping,
        "travel_cm" => &mut c.travel_cm,
        "clearance_cm" => &mut c.clearance_cm,
        "inertia" => &mut c.inertia,
        "ang_damp" => &mut c.ang_damp,
        "max_tilt_pct" => &mut c.max_tilt_pct,
        "contact_cm" => &mut c.contact_cm,
        "approach_pct" => &mut c.approach_pct,
        "settle_pct" => &mut c.settle_pct,
        "settle_tilt_pct" => &mut c.settle_tilt_pct,
        "thrust" => &mut c.thrust,
        "brake" => &mut c.brake,
        "turn" => &mut c.turn,
        "climb" => &mut c.climb,
        "descend" => &mut c.descend,
        _ => return None,
    })
}
fn stock_chassis(kind: RangeUnitKind) -> Chassis {
    // Immutable embedded defaults are presentation data. Never parse the whole
    // tuning file per field/per frame when a kind is absent from the roster.
    static STOCK: std::sync::OnceLock<modding::Tuning> = std::sync::OnceLock::new();
    let t = STOCK.get_or_init(|| {
        modding::Tuning::from_ron(include_str!("../../../../../data/sim.ron")).expect("sim tuning")
    });
    if matches!(
        kind,
        RangeUnitKind::Tank | RangeUnitKind::Artillery | RangeUnitKind::ArtilleryT2
    ) || kind.emplacement()
    {
        t.tracked
    } else {
        t.walking
    }
}
fn kind_of(key: &str) -> Option<(RangeUnitKind, &str)> {
    if let Some(f) = key.strip_prefix("tank.") {
        Some((RangeUnitKind::Tank, f))
    } else {
        key.strip_prefix("walker.")
            .map(|f| (RangeUnitKind::Strider, f))
    }
}
fn motion_get(m: &MotionParameters, f: &str) -> Option<f64> {
    match f {
        "speed" => Some(f64::from(m.speed)),
        "step" => Some(f64::from(m.step)),
        _ => {
            let mut c = m.chassis;
            chassis_field(&mut c, f).map(|v| f64::from(*v))
        }
    }
}
fn motion_field(f: &str) -> Option<MotionField> {
    Some(match f {
        "speed" => MotionField::Speed,
        "step" => MotionField::Step,
        "stiffness" => MotionField::Stiffness,
        "damping" => MotionField::Damping,
        "travel_cm" => MotionField::TravelCm,
        "clearance_cm" => MotionField::ClearanceCm,
        "inertia" => MotionField::Inertia,
        "ang_damp" => MotionField::AngularDamping,
        "max_tilt_pct" => MotionField::MaxTiltPct,
        "contact_cm" => MotionField::ContactCm,
        "approach_pct" => MotionField::ApproachPct,
        "settle_pct" => MotionField::SettlePct,
        "settle_tilt_pct" => MotionField::SettleTiltPct,
        "thrust" => MotionField::Thrust,
        "brake" => MotionField::Brake,
        "turn" => MotionField::Turn,
        "climb" => MotionField::Climb,
        "descend" => MotionField::Descend,
        _ => return None,
    })
}
fn debris_get(t: &modding::tuning::Blast, f: &str) -> Option<f64> {
    Some(match f {
        "drag_pct" => f64::from(t.drag_pct),
        "bounce_pct" => f64::from(t.bounce_pct),
        "friction_pct" => f64::from(t.friction_pct),
        "sleep_mm_s" => f64::from(t.sleep_mm_s),
        "push_pct" => f64::from(t.push_pct),
        "push_up_pct" => f64::from(t.push_up_pct),
        "rest_check_ticks" => f64::from(t.rest_check_ticks),
        "pile_cell" => f64::from(t.pile_cell),
        "scatter_pct" => f64::from(t.scatter_pct),
        "speed_min_pct" => f64::from(t.speed_min_pct),
        "small_piece_pct" => f64::from(t.small_piece_pct),
        "lift_pct" => f64::from(t.lift_pct),
        "motion_pct" => f64::from(t.motion_pct),
        "max_flying" => f64::from(t.max_flying),
        _ => return None,
    })
}
fn debris_field(f: &str) -> Option<DebrisField> {
    Some(match f {
        "drag_pct" => DebrisField::DragPct,
        "bounce_pct" => DebrisField::BouncePct,
        "friction_pct" => DebrisField::FrictionPct,
        "sleep_mm_s" => DebrisField::SleepMmS,
        "push_pct" => DebrisField::PushPct,
        "push_up_pct" => DebrisField::PushUpPct,
        "rest_check_ticks" => DebrisField::RestCheckTicks,
        "pile_cell" => DebrisField::PileCell,
        "scatter_pct" => DebrisField::ScatterPct,
        "speed_min_pct" => DebrisField::SpeedMinPct,
        "small_piece_pct" => DebrisField::SmallPiecePct,
        "lift_pct" => DebrisField::LiftPct,
        "motion_pct" => DebrisField::MotionPct,
        "max_flying" => DebrisField::MaxFlying,
        _ => return None,
    })
}
fn material_key(key: &str) -> Option<(&str, u16)> {
    let (field, id) = key.split_once('.')?;
    if !matches!(field, "density" | "strength" | "melt") {
        return None;
    }
    Some((field, id.parse().ok()?))
}

/// What the picture reads besides the look: the gas overlay's own knobs.
fn picture_get(f: &str, gas: &GasInput) -> Option<f64> {
    let s = look::scene();
    let d = look::dust();
    Some(match f {
        "smoke_extinction" => f64::from(s.smoke_extinction),
        "ground_glow" => f64::from(gas.params.look.x),
        "bloom" => f64::from(s.bloom),
        "ambient_brightness" => f64::from(s.ambient_brightness),
        "blast_size" => f64::from(d.blast_size.1),
        "blast_puffs" => d.blast_puffs as f64,
        "spark_size" => f64::from(d.spark_size),
        "smoke_size" => f64::from(d.smoke_size.1),
        "gas_display_cm" => {
            f64::from(gas.params.charge.z) * f64::from(voxel::unit::WORLD_MM) / 10.0
        }
        "dust_alpha" => f64::from(d.dust_alpha),
        _ => return None,
    })
}

/// The value a knob has in force right now.
pub fn read(key: &str, scene: &Scene, gas: &GasInput) -> Option<f64> {
    if let Some(f) = key.strip_prefix("weapon.") {
        return get_weapon(&scene.sim.config, f);
    }
    if let Some((kind, f)) = kind_of(key) {
        let live = if kind == RangeUnitKind::Tank {
            Some(&scene.sim.gun.motion)
        } else {
            scene
                .sim
                .units
                .iter()
                .find(|u| u.kind == kind)
                .map(|u| &u.motion)
        };
        return match live {
            Some(m) => motion_get(&MotionParameters::new(m), f),
            None => {
                let course = scene.sim.layout.as_ref().and_then(|l| l.course.as_ref());
                match f {
                    "speed" => course.map(|c| f64::from(c.walker_speed)),
                    "step" => course.map(|c| f64::from(c.step_height)),
                    _ => {
                        let mut c = stock_chassis(kind);
                        chassis_field(&mut c, f).map(|v| f64::from(*v))
                    }
                }
            }
        };
    }
    if let Some(f) = key.strip_prefix("debris.") {
        return debris_get(&scene.sim.matter.tuning, f);
    }
    if let Some((field, id)) = material_key(key) {
        let d = scene.sim.matter.economy.mats.get(id)?;
        return Some(f64::from(match field {
            "density" => d.density,
            "strength" => d.strength,
            _ => d.melt,
        }));
    }
    if let Some(f) = key.strip_prefix("picture.") {
        return picture_get(f, gas);
    }
    None
}

/// The fixed UI schema bounds the requested materials; registry holes and
/// unrelated mod materials do not enlarge this export.
pub(super) fn material_ids() -> impl Iterator<Item = u16> {
    knobs().filter_map(|k| material_key(k.key).map(|(_, id)| id))
}

fn read_parameters(key: &str, view: &Parameters, gas: &GasInput) -> Option<f64> {
    if let Some(f) = key.strip_prefix("weapon.") {
        return get_weapon(&view.weapon, f);
    }
    if let Some((kind, f)) = kind_of(key) {
        let live = if kind == RangeUnitKind::Tank {
            Some(&view.gun)
        } else {
            view.motions[kind.index()].as_ref()
        };
        return match live {
            Some(m) => motion_get(m, f),
            None => match f {
                "speed" => view.course.map(|c| f64::from(c[0])),
                "step" => view.course.map(|c| f64::from(c[1])),
                _ => chassis_field(&mut stock_chassis(kind), f).map(|v| f64::from(*v)),
            },
        };
    }
    if let Some(f) = key.strip_prefix("debris.") {
        return debris_get(&view.debris, f);
    }
    if let Some((field, id)) = material_key(key) {
        let d = view.material(id)?;
        return Some(f64::from(match field {
            "density" => d.density,
            "strength" => d.strength,
            _ => d.melt,
        }));
    }
    key.strip_prefix("picture.")
        .and_then(|f| picture_get(f, gas))
}

/// Everything a knob may reach when it is turned.
pub struct Reach<'a, 'w, 's, 'b> {
    pub scene: &'a mut Scene,
    pub gas: &'a mut GasInput,
    pub ambient: &'a mut GlobalAmbientLight,
    pub bloom: &'a mut Query<'w, 's, &'b mut Bloom>,
}

/// Put a value in force. Weapon knobs rebuild the preset from the power
/// scaling and every weapon override, so `o` must already hold the value.
pub fn apply(key: &str, v: f64, r: &mut Reach, o: &Overrides) {
    if key.starts_with("weapon.") {
        let cfg = effective_config(
            r.scene.energy,
            r.scene.anni,
            r.scene.power,
            r.scene.sim.config.delivery,
            o,
        );
        r.scene
            .sim
            .execute_command(Command::ConfigureWeapon { config: cfg });
        let origin = r.gas.params.origin;
        configure_gas(&r.scene.sim, r.scene.energy, r.scene.anni, r.gas);
        r.gas.params.origin = origin;
        if let Some(&cm) = o.values.get("picture.gas_display_cm") {
            r.gas
                .set_display_edge(cm as f32 * 10.0 / voxel::unit::WORLD_MM as f32);
        }
        return;
    }
    if let Some((kind, f)) = kind_of(key) {
        if let Some(field) = motion_field(f) {
            r.scene.sim.execute_command(Command::TuneMotion {
                kind,
                include_gun: kind == RangeUnitKind::Tank,
                field,
                value: i(v),
            });
        }
        return;
    }
    if let Some(f) = key.strip_prefix("debris.") {
        if let Some(field) = debris_field(f) {
            r.scene
                .sim
                .execute_command(Command::TuneDebris { field, value: u(v) });
        }
        return;
    }
    if let Some((field, id)) = material_key(key) {
        let property = match field {
            "strength" => Some(MaterialField::Strength),
            "melt" => Some(MaterialField::Melt),
            "density" => Some(MaterialField::Density),
            _ => None,
        };
        if let Some(field) = property {
            r.scene.sim.execute_command(Command::TuneMaterial {
                material: id,
                field,
                value: u(v),
            });
            return;
        }
        return;
    }
    if let Some(f) = key.strip_prefix("picture.") {
        let mut s = look::scene();
        let mut d = look::dust();
        let x = v as f32;
        match f {
            "gas_display_cm" => {
                let edge = x * 10.0 / voxel::unit::WORLD_MM as f32;
                r.gas.set_display_edge(edge);
            }
            "smoke_extinction" => {
                s.smoke_extinction = x;
                r.gas.params.weapon.w = x;
            }
            "ground_glow" => r.gas.params.look.x = x,
            "bloom" => {
                s.bloom = x;
                for mut b in r.bloom.iter_mut() {
                    b.intensity = x;
                }
            }
            "ambient_brightness" => {
                s.ambient_brightness = x;
                r.ambient.brightness = x;
            }
            "blast_size" => d.blast_size.1 = x,
            "blast_puffs" => d.blast_puffs = v.round().max(0.0) as usize,
            "spark_size" => d.spark_size = x,
            "smoke_size" => d.smoke_size.1 = x,
            "dust_alpha" => d.dust_alpha = x,
            _ => {}
        }
        look::override_scene(Some(s));
        look::override_dust(Some(d));
    }
}

fn save(o: &Overrides) -> Result<String, String> {
    let text: String = o
        .values
        .iter()
        .map(|(key, v)| format!("{key} {v}\n"))
        .collect();
    std::fs::create_dir_all("out").map_err(|e| e.to_string())?;
    std::fs::write(FILE, text).map_err(|e| e.to_string())?;
    Ok(format!("Записано: {FILE} ({} значений)", o.values.len()))
}
fn load() -> Result<Vec<(&'static Knob, f64)>, String> {
    let text = std::fs::read_to_string(FILE).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(key), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        let (Some(knob), Ok(v)) = (knob(key), value.parse::<f64>()) else {
            continue;
        };
        out.push((knob, v.clamp(knob.min, knob.max)));
    }
    Ok(out)
}

// ---------------------------------------------------------------- the panel

#[derive(Component)]
pub struct SettingsRoot;
#[derive(Component)]
pub struct Slot(pub usize);
#[derive(Component)]
pub struct SlotLabel(pub usize);
#[derive(Component)]
pub struct SlotValue(pub usize);
#[derive(Component)]
pub struct SlotUnit(pub usize);
#[derive(Component)]
pub struct KnobNotice;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPart {
    DrawerChrome,
    BenchTabs,
    Interface,
    SimKnobs,
}
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub struct UiEffectsChoice(pub u8);
#[derive(Component, Clone, Copy)]
pub struct UiEffectsLabel(pub u8);
#[derive(Component)]
pub struct UiScaleReadout;

fn knob_display(knob: &Knob) -> (&'static str, &'static str) {
    match knob.key {
        "weapon.material_energy_j" => ("Энергия на обломки", "Дж"),
        "weapon.hull_impulse_milli" => ("Толчок корпуса", "‰"),
        "weapon.armour_milli" => ("Броня машин", "‰"),
        "weapon.fragment_box" => ("Куски (сторона)", "яч."),
        "weapon.heat_units" => ("Радиус нагрева", "вокс."),
        "weapon.gas_source_radius" => ("Радиус дыма", "вокс."),
        "weapon.wave_work_per_tick" => ("Работа волны за тик", "яч."),
        "weapon.capture_cells_per_tick" => ("Съём сетки за тик", "яч."),
        "debris.drag_pct" => ("Воздух за тик", "%"),
        "debris.bounce_pct" => ("Отскок", "%"),
        "debris.friction_pct" => ("Трение", "%"),
        "debris.sleep_mm_s" => ("Порог покоя", "мм/с"),
        "debris.push_pct" => ("Толчок корпусом", "%"),
        "debris.push_up_pct" => ("Подъём толчка", "%"),
        "debris.rest_check_ticks" => ("Проверка опоры", "тик"),
        "debris.pile_cell" => ("Ячейка кучи", "вокс."),
        "debris.scatter_pct" => ("Разброс направления", "%"),
        "debris.speed_min_pct" => ("Минимум скорости обломков", "%"),
        "debris.small_piece_pct" => ("Мелкие зоны раскола грунта", "%"),
        "debris.lift_pct" => ("Подброс осколков", "%"),
        "debris.motion_pct" => ("Доля энергии в полёт", "%"),
        "debris.max_flying" => ("Летящих кусков, лимит", "шт."),
        "picture.blast_size" => ("Клуб взрыва", "рад."),
        "picture.blast_puffs" => ("Клубов взрыва", "шт."),
        "picture.spark_size" => ("Искра", "вокс."),
        "picture.gas_display_cm" => ("Кубик дыма", "см"),
        "picture.smoke_size" => ("Дым подбитой", "вокс."),
        key if key.ends_with(".speed") => ("Скорость", "ед./с"),
        key if key.ends_with(".step") => ("Шаг подъёма", "вокс."),
        key if key.ends_with("_cm") => (knob.label.split(',').next().unwrap_or(knob.label), "см"),
        key if key.ends_with("_pct")
            || key.ends_with(".climb")
            || key.ends_with(".descend") =>
        {
            (knob.label.split(',').next().unwrap_or(knob.label), "%")
        }
        key if key.starts_with("density.") => (knob.label, "ед."),
        key if key.starts_with("strength.") => (knob.label, "ед."),
        key if key.starts_with("melt.") => (knob.label, "тепл."),
        _ => (knob.label, ""),
    }
}

/// The settings panel to the left in battle or embedded inside the fullscreen Settings card.
pub fn build(commands: &mut Commands, camera: Entity, text_font: &TextFont) {
    let tab_button = |label: &str, action: Action| {
        (
            Button,
            action,
            panel::theme::Style::Pixel,
            Node {
                height: px(34),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                padding: UiRect::axes(px(8), px(5)),
                border: UiRect::bottom(px(2)),
                ..default()
            },
            BackgroundColor(Color::NONE),
            BorderColor::all(Color::NONE),
            children![(
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..text_font.clone()
                },
                TextColor(panel::theme::TEXT),
                Pickable::IGNORE,
            )],
        )
    };
    let step_button = |glyph: &str, action: Action| {
        (
            Button,
            action,
            panel::theme::Style::Pixel,
            Node {
                width: px(28),
                height: px(28),
                flex_shrink: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border: UiRect::all(px(1)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.12, 0.18, 0.45)),
            BorderColor::all(panel::theme::FRAME),
            children![(
                Text::new(glyph),
                TextFont {
                    font_size: FontSize::Px(16.0),
                    ..panel::theme::data_font(text_font)
                },
                TextColor(panel::theme::TEXT),
                Pickable::IGNORE,
            )],
        )
    };
    let action_button = |label: &str, action: Action, width: Val| {
        (
            Button,
            action,
            panel::theme::Style::Pixel,
            Node {
                width,
                height: px(30),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                padding: UiRect::horizontal(px(6)),
                border: UiRect::bottom(px(2)),
                ..default()
            },
            BackgroundColor(panel::theme::BUTTON),
            BorderColor::all(Color::NONE),
            children![(
                Text::new(label),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..text_font.clone()
                },
                TextColor(panel::theme::TEXT),
                Pickable::IGNORE,
            )],
        )
    };
    commands
        .spawn((
            SettingsRoot,
            GlobalZIndex(50),
            super::panel::PanelRoot,
            panel::theme::Style::Pixel,
            ui_motion::Target::panel(ui_motion::Role::Panel),
            super::panel::ScrollPanel,
            ScrollPosition::default(),
            bevy::ui::RelativeCursorPosition::default(),
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                top: px(74),
                bottom: px(196),
                width: px(468),
                overflow: Overflow::scroll_y(),
                padding: UiRect::all(px(14)),
                row_gap: px(6),
                flex_direction: FlexDirection::Column,
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::ZERO,
                display: Display::None,
                ..default()
            },
            BackgroundColor(panel::theme::PANEL_MODAL),
            BorderColor::all(panel::theme::FRAME),
            UiTargetCamera(camera),
        ))
        .with_children(|p| {
            // In-session drawer header (hidden when hosted inside fullscreen Settings page).
            p.spawn((
                SettingsPart::DrawerChrome,
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(3),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|h| {
                h.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(0),
                        right: px(0),
                        top: px(-13),
                        height: px(1),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.62, 0.86, 1.0, 0.10)),
                    Pickable::IGNORE,
                ));
                h.spawn((
                    Text::new("КОНТУР / ПАРАМЕТРЫ"),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..text_font.clone()
                    },
                    bevy::text::LetterSpacing::Px(1.8),
                    TextColor(panel::theme::LAVENDER),
                    Pickable::IGNORE,
                ));
                h.spawn((
                    Text::new("ПАРАМЕТРЫ"),
                    TextFont {
                        font_size: FontSize::Px(20.0),
                        ..text_font.clone()
                    },
                    bevy::text::LetterSpacing::Px(1.5),
                    TextColor(panel::theme::TEXT),
                    Pickable::IGNORE,
                ));
            });

            // Keep legacy ui_motion control wired in hidden slot while exposing the 3-segment control below.
            p.spawn(Node {
                display: Display::None,
                ..default()
            })
            .with_children(|hidden| {
                ui_motion::settings_control(hidden, text_font);
            });

            // Wrap inside the battle drawer so each settings group stays reachable.
            p.spawn((
                Node {
                    width: percent(100),
                    column_gap: px(2),
                    row_gap: px(2),
                    flex_wrap: FlexWrap::Wrap,
                    flex_shrink: 0.0,
                    border: UiRect::bottom(px(1)),
                    ..default()
                },
                BorderColor::all(panel::theme::FRAME),
            ))
            .with_children(|r| {
                for (bench, title) in [(false, "ИГРА"), (true, "СТЕНД")] {
                    let mut row_cmd = r.spawn(Node {
                        width: percent(100), align_items: AlignItems::Center,
                        column_gap: px(4), row_gap: px(2), flex_wrap: FlexWrap::Wrap,
                        ..default()
                    });
                    if bench {
                        row_cmd.insert(SettingsPart::BenchTabs);
                    }
                    row_cmd.with_children(|row| {
                        row.spawn((Text::new(title),
                            TextFont { font_size: FontSize::Px(12.), ..text_font.clone() },
                            TextColor(panel::theme::MUTED),
                            Node { width: px(52), margin: UiRect::left(px(8)), flex_shrink: 0., ..default() },
                            Pickable::IGNORE));
                        for g in Group::TABS {
                            let is_game = matches!(g, Group::Interface | Group::Picture);
                            if is_game == bench { continue; }
                            let index = Group::ALL.iter().position(|x| *x == g).unwrap_or(0);
                            row.spawn(tab_button(g.title(), Action::Group(index as u8)));
                        }
                    });
                }
            });

            // Tab 1: Player-facing Interface settings.
            p.spawn((
                SettingsPart::Interface,
                Node {
                    width: percent(100),
                    max_width: px(820),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(10),
                    padding: UiRect::top(px(6)),
                    ..default()
                },
            ))
            .with_children(|ui| {
                ui.spawn((
                    Text::new("ПОЛЬЗОВАТЕЛЬСКИЙ РАЗДЕЛ · ИНТЕРФЕЙС"),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        ..text_font.clone()
                    },
                    bevy::text::LetterSpacing::Px(1.8),
                    TextColor(panel::theme::LAVENDER),
                    Pickable::IGNORE,
                ));

                // Row 1: UI Effects 100% / 35% / 0% segmented control.
                ui.spawn((
                    Node {
                        width: percent(100),
                        min_height: px(52),
                        column_gap: px(12),
                        row_gap: px(6),
                        flex_wrap: FlexWrap::Wrap,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        padding: UiRect::axes(px(10), px(6)),
                        border: UiRect::bottom(px(1)),
                        ..default()
                    },
                    BorderColor::all(panel::theme::FRAME.with_alpha(0.30)),
                    BackgroundColor(panel::theme::PANEL_SHEET.with_alpha(0.38)),
                ))
                .with_children(|row| {
                    row.spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: px(2),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|col| {
                        col.spawn((
                            Text::new("Движение интерфейса"),
                            TextFont {
                                font_size: FontSize::Px(16.0),
                                ..text_font.clone()
                            },
                            TextColor(panel::theme::TEXT),
                            Pickable::IGNORE,
                        ));
                        col.spawn((
                            Text::new("Переходы панелей, импульсы сборки и оптические блики"),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..text_font.clone()
                            },
                            TextColor(panel::theme::MUTED),
                            Pickable::IGNORE,
                        ));
                    });

                    row.spawn((
                        Node {
                            align_items: AlignItems::Center,
                            border: UiRect::all(px(1)),
                            ..default()
                        },
                        BorderColor::all(panel::theme::FRAME),
                    ))
                    .with_children(|seg| {
                        for (idx, (pct, title)) in
                            [(100_u8, "Полные · 100%"), (35_u8, "Сдержанные · 35%"), (0_u8, "Без анимации · 0%")].into_iter().enumerate()
                        {
                            if idx > 0 {
                                seg.spawn((
                                    Node {
                                        width: px(1),
                                        height: px(18),
                                        ..default()
                                    },
                                    BackgroundColor(panel::theme::FRAME),
                                    Pickable::IGNORE,
                                ));
                            }
                            seg.spawn((
                                Button,
                                UiEffectsChoice(pct),
                                panel::theme::Style::Pixel,
                                Node {
                                    min_width: px(58),
                                    height: px(36),
                                    padding: UiRect::horizontal(px(10)),
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::Center,
                                    border: UiRect::bottom(px(2)),
                                    ..default()
                                },
                                BackgroundColor(Color::NONE),
                                BorderColor::all(Color::NONE),
                            ))
                            .with_children(|b| {
                                b.spawn((
                                    UiEffectsLabel(pct),
                                    Text::new(title),
                                    TextFont {
                                        font_size: FontSize::Px(16.0),
                                        ..panel::theme::data_font(text_font)
                                    },
                                    TextColor(panel::theme::TEXT),
                                    Pickable::IGNORE,
                                ));
                            });
                        }
                    });
                });

                // Row 2: UI Scale readout & responsive guidance.
                ui.spawn((
                    Node {
                        width: percent(100),
                        min_height: px(52),
                        column_gap: px(12),
                        row_gap: px(6),
                        flex_wrap: FlexWrap::Wrap,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        padding: UiRect::axes(px(10), px(6)),
                        border: UiRect::bottom(px(1)),
                        ..default()
                    },
                    BorderColor::all(panel::theme::FRAME.with_alpha(0.30)),
                    BackgroundColor(panel::theme::PANEL_SHEET.with_alpha(0.38)),
                    Pickable::IGNORE,
                ))
                .with_children(|row| {
                    row.spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: px(2),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|col| {
                        col.spawn((
                            Text::new("Масштаб интерфейса"),
                            TextFont {
                                font_size: FontSize::Px(16.0),
                                ..text_font.clone()
                            },
                            TextColor(panel::theme::TEXT),
                            Pickable::IGNORE,
                        ));
                        col.spawn((
                            Text::new("Подбирается автоматически по размеру окна; текст не уменьшается ниже 12 px"),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..text_font.clone()
                            },
                            TextColor(panel::theme::MUTED),
                            Pickable::IGNORE,
                        ));
                    });
                    row.spawn((
                        Node {
                            padding: UiRect::axes(px(10), px(4)),
                            border: UiRect::all(px(1)),
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.02, 0.08, 0.12, 0.55)),
                        BorderColor::all(panel::theme::FRAME),
                        Pickable::IGNORE,
                    ))
                    .with_children(|badge| {
                        badge.spawn((
                            UiScaleReadout,
                            Text::new("АВТО · 100%"),
                            TextFont {
                                font_size: FontSize::Px(16.0),
                                ..panel::theme::data_font(text_font)
                            },
                            TextColor(panel::theme::CYAN),
                            Pickable::IGNORE,
                        ));
                    });
                });

                ui.spawn((
                    SettingsPart::BenchTabs,
                    Text::new(
                        "Для параметров оружия, техники и материалов выберите раздел «СТЕНД» выше.",
                    ),
                    TextFont {
                        font_size: FontSize::Px(14.0),
                        ..text_font.clone()
                    },
                    TextColor(panel::theme::MUTED),
                    Pickable::IGNORE,
                ));
            });

            // Simulation & Render tuning tabs.
            p.spawn((
                SettingsPart::SimKnobs,
                Node {
                    width: percent(100),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    padding: UiRect::top(px(4)),
                    ..default()
                },
            ))
            .with_children(|sim| {
                sim.spawn((
                    Text::new("НАСТРОЙКИ ПАРАМЕТРОВ"),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..text_font.clone()
                    },
                    bevy::text::LetterSpacing::Px(1.8),
                    TextColor(panel::theme::LAVENDER),
                    Pickable::IGNORE,
                ));
                sim.spawn((
                    Text::new(
                        "Колесо прокручивает · −/+ меняют шаг (Shift ×10) · щелчок по числу — ввод, Enter",
                    ),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..text_font.clone()
                    },
                    TextColor(panel::theme::MUTED),
                    Pickable::IGNORE,
                ));

                for slot in 0..SLOTS {
                    sim.spawn((
                        Slot(slot),
                        Node {
                            width: percent(100),
                            min_height: px(36),
                            column_gap: px(6),
                            padding: UiRect::vertical(px(2)),
                            align_items: AlignItems::Center,
                            border: UiRect::bottom(px(1)),
                            display: Display::None,
                            ..default()
                        },
                        BorderColor::all(panel::theme::FRAME.with_alpha(0.32)),
                    ))
                    .with_children(|r| {
                        r.spawn((
                            SlotLabel(slot),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..text_font.clone()
                            },
                            TextColor(panel::theme::TEXT),
                            Node {
                                flex_grow: 1.0,
                                min_width: px(0),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        r.spawn((
                            Button,
                            Action::EditKnob(slot as u8),
                            panel::theme::Style::Pixel,
                            Node {
                                width: px(98),
                                height: px(28),
                                flex_shrink: 0.0,
                                justify_content: JustifyContent::FlexEnd,
                                align_items: AlignItems::Center,
                                padding: UiRect::axes(px(7), px(2)),
                                border: UiRect::all(px(1)),
                                ..default()
                            },
                            BackgroundColor(Color::NONE),
                            BorderColor::all(Color::NONE),
                        ))
                        .with_children(|val_box| {
                            val_box.spawn((
                                SlotValue(slot),
                                Text::new(""),
                                TextFont {
                                    font_size: FontSize::Px(15.0),
                                    ..panel::theme::data_font(text_font)
                                },
                                TextColor(panel::theme::CYAN),
                                Pickable::IGNORE,
                            ));
                        });
                        r.spawn((
                            SlotUnit(slot),
                            Text::new(""),
                            TextFont {
                                font_size: FontSize::Px(12.0),
                                ..text_font.clone()
                            },
                            TextColor(panel::theme::MUTED),
                            Node {
                                width: px(38),
                                flex_shrink: 0.0,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        r.spawn(step_button("−", Action::Knob(slot as u8, false)));
                        r.spawn(step_button("+", Action::Knob(slot as u8, true)));
                    });
                }

                sim.spawn((
                    Text::new("• изменено от стандарта"),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..text_font.clone()
                    },
                    TextColor(panel::theme::LAVENDER),
                    Node {
                        margin: UiRect::top(px(4)),
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
                sim.spawn(Node {
                    width: percent(100),
                    column_gap: px(6),
                    margin: UiRect::top(px(4)),
                    ..default()
                })
                .with_children(|r| {
                    r.spawn(action_button("Сохранить", Action::SaveKnobs, percent(33.0)));
                    r.spawn(action_button("Загрузить", Action::LoadKnobs, percent(33.0)));
                    r.spawn(action_button("Сбросить", Action::ResetKnobs, percent(33.0)));
                });
                sim.spawn((
                    KnobNotice,
                    Text::new(""),
                    TextFont {
                        font_size: FontSize::Px(12.0),
                        ..text_font.clone()
                    },
                    TextColor(panel::theme::MUTED),
                    Pickable::IGNORE,
                ));
            });
        });
}

/// The character a key types into a number, if any.
pub(super) fn typed(key: KeyCode) -> Option<char> {
    Some(match key {
        KeyCode::Digit0 | KeyCode::Numpad0 => '0',
        KeyCode::Digit1 | KeyCode::Numpad1 => '1',
        KeyCode::Digit2 | KeyCode::Numpad2 => '2',
        KeyCode::Digit3 | KeyCode::Numpad3 => '3',
        KeyCode::Digit4 | KeyCode::Numpad4 => '4',
        KeyCode::Digit5 | KeyCode::Numpad5 => '5',
        KeyCode::Digit6 | KeyCode::Numpad6 => '6',
        KeyCode::Digit7 | KeyCode::Numpad7 => '7',
        KeyCode::Digit8 | KeyCode::Numpad8 => '8',
        KeyCode::Digit9 | KeyCode::Numpad9 => '9',
        KeyCode::Period | KeyCode::Comma | KeyCode::NumpadDecimal => '.',
        KeyCode::Minus | KeyCode::NumpadSubtract => '-',
        _ => return None,
    })
}
fn shown(o: &Overrides) -> Vec<&'static Knob> {
    let group = o.effective_group();
    knobs().filter(|k| k.group == group).take(SLOTS).collect()
}
fn group_int(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('−');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}
fn format_value(knob: &Knob, v: f64) -> String {
    if knob.step >= 1.0 {
        group_int(v.round() as i64)
    } else {
        format!("{v:.2}")
    }
}

/// The knob presses: a step per press, ten with Shift; the file buttons;
/// on the first frame the base values and the saved file; after a rebuild
/// of the range, every turned knob again.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn actions(
    mut o: ResMut<Overrides>,
    mut scene: ResMut<Scene>,
    mut gas: ResMut<GasInput>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut bloom: Query<&mut Bloom>,
    interactions: Query<(&Action, &Interaction), Changed<Interaction>>,
    (mut motion_settings, effect_clicks): (
        Option<ResMut<ui_motion::Settings>>,
        Query<(&UiEffectsChoice, &Interaction), Changed<Interaction>>,
    ),
    keys: Res<ButtonInput<KeyCode>>,
    edit: Res<Workshop>,
    laboratory: Option<Res<laboratory::Laboratory>>,
    menu: Option<Res<frontend::Menu>>,
) {
    o.sync_dev_knobs(laboratory.as_ref().is_some_and(|l| l.active()));
    if let Some(settings) = motion_settings.as_mut() {
        if let Some((choice, _)) = effect_clicks
            .iter()
            .find(|(_, i)| **i == Interaction::Pressed)
        {
            settings.percent = choice.0;
            if scene.out.is_none() {
                let _ = std::fs::write("out/ui-motion.txt", format!("{}\n", settings.percent));
            }
        }
    }
    if menu.as_ref().is_some_and(|m| m.shown() && !m.settings()) {
        return;
    }
    if laboratory.as_ref().is_some_and(|l| l.active())
        && !menu.as_ref().is_some_and(|m| m.settings())
    {
        return;
    }
    if edit.layout.is_none() {
        return;
    }
    let mut reach = Reach {
        scene: &mut scene,
        gas: &mut gas,
        ambient: &mut ambient,
        bloom: &mut bloom,
    };
    if !o.started {
        o.started = true;
        for knob in knobs() {
            if let Some(v) = read(knob.key, reach.scene, reach.gas) {
                o.base.insert(knob.key, v);
            }
        }
        if !o.ignore_saved && std::path::Path::new(FILE).is_file() {
            match load() {
                Ok(list) => {
                    let allowed: Vec<_> = list
                        .into_iter()
                        .filter(|(knob, _)| o.allows_group(knob.group))
                        .collect();
                    for (knob, v) in &allowed {
                        o.values.insert(knob.key, *v);
                    }
                    for (knob, v) in &allowed {
                        apply(knob.key, *v, &mut reach, &o);
                    }
                    if !allowed.is_empty() {
                        o.notice = format!("Загружено при старте: {} значений", allowed.len());
                    }
                }
                Err(e) => o.notice = format!("Не прочитан {FILE}: {e}"),
            }
        }
    }
    if o.last_generation
        .is_some_and(|g| g != reach.scene.generation)
        || reach.scene.sim.tick < o.last_tick
    {
        // The range was rebuilt from the layout: its units and debris
        // tuning are stock again, and the turned knobs go back on.
        let again: Vec<(&'static str, f64)> = o
            .values
            .iter()
            .filter(|(k, _)| !k.starts_with("weapon."))
            .map(|(k, v)| (*k, *v))
            .collect();
        for (key, v) in again {
            apply(key, v, &mut reach, &o);
        }
    }
    o.last_tick = reach.scene.sim.tick;
    o.last_generation = Some(reach.scene.generation);
    // A number typed for the row under edit: digits, a point, a leading
    // minus, Backspace; Enter puts it in force, Escape drops it.
    if let Some((slot, mut buffer)) = o.editing.take() {
        let mut keep = true;
        for key in keys.get_just_pressed() {
            match key {
                KeyCode::Enter | KeyCode::NumpadEnter => {
                    keep = false;
                    let knob = shown(&o).get(slot).copied();
                    let cleaned: String = buffer
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect::<String>()
                        .replace('−', "-")
                        .replace(',', ".");
                    match (knob, cleaned.parse::<f64>()) {
                        (Some(knob), Ok(v)) => {
                            let v = v.clamp(knob.min, knob.max);
                            o.values.insert(knob.key, v);
                            apply(knob.key, v, &mut reach, &o);
                            o.notice = format!("{} = {}", knob.label, format_value(knob, v));
                        }
                        (Some(knob), Err(_)) if !buffer.trim().is_empty() => {
                            o.notice = format!("{}: не число «{buffer}»", knob.label);
                        }
                        _ => {}
                    }
                }
                KeyCode::Escape => keep = false,
                KeyCode::Backspace => {
                    buffer.pop();
                }
                key => {
                    if let Some(c) = typed(*key) {
                        if c != '-' || buffer.is_empty() {
                            buffer.push(c);
                        }
                    }
                }
            }
        }
        if keep {
            o.editing = Some((slot, buffer));
        }
    }
    let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    for action in interactions
        .iter()
        .filter(|(_, i)| **i == Interaction::Pressed)
        .map(|(a, _)| *a)
        .chain(menu.as_ref().and_then(|m| m.panel_command()))
    {
        match action {
            Action::Settings => o.open = !o.open,
            Action::EditKnob(slot) => {
                let slot = usize::from(slot);
                o.editing = match o.editing.take() {
                    Some((s, _)) if s == slot => None,
                    _ if slot < shown(&o).len() => Some((slot, String::new())),
                    _ => None,
                };
            }
            Action::Group(g) => {
                let idx = usize::from(g).min(Group::ALL.len() - 1);
                if o.allows_group(Group::ALL[idx]) {
                    o.group = idx;
                }
            }
            Action::Knob(slot, up) => {
                let Some(knob) = shown(&o).get(usize::from(slot)).copied() else {
                    continue;
                };
                let Some(current) = read(knob.key, reach.scene, reach.gas) else {
                    continue;
                };
                let step = knob.step * if shift { 10.0 } else { 1.0 };
                let v = (current + if up { step } else { -step }).clamp(knob.min, knob.max);
                o.values.insert(knob.key, v);
                apply(knob.key, v, &mut reach, &o);
                o.notice = format!("{} = {}", knob.label, format_value(knob, v));
            }
            Action::SaveKnobs => {
                o.notice = match save(&o) {
                    Ok(m) | Err(m) => m,
                };
            }
            Action::LoadKnobs => match load() {
                Ok(list) => {
                    let allowed: Vec<_> = list
                        .into_iter()
                        .filter(|(knob, _)| o.allows_group(knob.group))
                        .collect();
                    for (knob, v) in &allowed {
                        o.values.insert(knob.key, *v);
                    }
                    for (knob, v) in &allowed {
                        apply(knob.key, *v, &mut reach, &o);
                    }
                    o.notice = format!("Загружено: {} значений из {FILE}", allowed.len());
                }
                Err(e) => o.notice = format!("Не прочитан {FILE}: {e}"),
            },
            Action::ResetKnobs => {
                let keys: Vec<&'static str> = o.values.keys().copied().collect();
                o.values.clear();
                for key in keys {
                    if let Some(v) = o.base.get(key).copied() {
                        apply(key, v, &mut reach, &o);
                    }
                }
                // Weapon knobs come back with the preset itself.
                apply("weapon.", 0.0, &mut reach, &o);
                o.notice = "Сброшено к исходным".into();
            }
            _ => {}
        }
    }
}

/// The panel's picture: hidden or shown, the active group, the rows of its
/// knobs with a mark on the turned ones, and the notice.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn refresh(
    snapshot: Res<ui_snapshot::UiSnapshot>,
    gas: Res<GasInput>,
    o: Res<Overrides>,
    (motion_settings, menu, ui_scale): (
        Option<Res<ui_motion::Settings>>,
        Option<Res<frontend::Menu>>,
        Option<Res<UiScale>>,
    ),
    mut roots: Query<&mut Node, (With<SettingsRoot>, Without<Slot>, Without<SettingsPart>)>,
    mut parts: Query<(&SettingsPart, &mut Node), (Without<SettingsRoot>, Without<Slot>)>,
    mut slots: Query<(&Slot, &mut Node), (Without<SettingsRoot>, Without<SettingsPart>)>,
    mut labels: Query<
        (&SlotLabel, &mut Text, Option<&mut TextColor>),
        (
            Without<SlotValue>,
            Without<SlotUnit>,
            Without<KnobNotice>,
            Without<UiScaleReadout>,
            Without<UiEffectsLabel>,
        ),
    >,
    mut values: Query<
        (&SlotValue, &mut Text),
        (
            Without<SlotLabel>,
            Without<SlotUnit>,
            Without<KnobNotice>,
            Without<UiScaleReadout>,
        ),
    >,
    mut units: Query<
        (&SlotUnit, &mut Text),
        (
            Without<SlotLabel>,
            Without<SlotValue>,
            Without<KnobNotice>,
            Without<UiScaleReadout>,
        ),
    >,
    mut effect_labels: Query<(&UiEffectsLabel, &mut TextColor), Without<SlotLabel>>,
    mut scale_readout: Query<
        &mut Text,
        (
            With<UiScaleReadout>,
            Without<SlotLabel>,
            Without<SlotValue>,
            Without<SlotUnit>,
            Without<KnobNotice>,
        ),
    >,
    mut buttons: Query<
        (
            Option<&Action>,
            Option<&UiEffectsChoice>,
            &Interaction,
            &mut BackgroundColor,
            Option<&mut BorderColor>,
        ),
        Or<(With<Action>, With<UiEffectsChoice>)>,
    >,
    mut notice: Query<
        &mut Text,
        (
            With<KnobNotice>,
            Without<SlotLabel>,
            Without<SlotValue>,
            Without<SlotUnit>,
            Without<UiScaleReadout>,
        ),
    >,
) {
    for mut n in &mut roots {
        let display = if o.open { Display::Flex } else { Display::None };
        if n.display != display {
            n.display = display;
        }
    }
    if !o.open {
        return;
    }
    let raw_group = Group::ALL[o.group.min(Group::ALL.len() - 1)];
    let active_group = if o.allows_group(raw_group) {
        raw_group
    } else {
        Group::Interface
    };
    let is_interface = active_group == Group::Interface;
    let in_fullscreen_menu = menu.as_ref().is_some_and(|m| m.settings());

    for (part, mut n) in &mut parts {
        let want = match part {
            SettingsPart::DrawerChrome => {
                if in_fullscreen_menu {
                    Display::None
                } else {
                    Display::Flex
                }
            }
            SettingsPart::BenchTabs => {
                if o.dev_knobs {
                    Display::Flex
                } else {
                    Display::None
                }
            }
            SettingsPart::Interface => {
                if is_interface {
                    Display::Flex
                } else {
                    Display::None
                }
            }
            SettingsPart::SimKnobs => {
                if is_interface {
                    Display::None
                } else {
                    Display::Flex
                }
            }
        };
        if n.display != want {
            n.display = want;
        }
    }

    let current_pct = motion_settings.as_ref().map_or(100, |s| match s.percent {
        66..=100 => 100,
        1..=65 => 35,
        _ => 0,
    });
    for (UiEffectsLabel(pct), mut color) in &mut effect_labels {
        let want = if *pct == current_pct {
            panel::theme::CYAN
        } else {
            panel::theme::MUTED
        };
        if color.0 != want {
            color.0 = want;
        }
    }
    let pct_scale = (ui_scale.as_ref().map_or(1.0, |s| s.0) * 100.0).round() as u32;
    let scale_str = format!("АВТО · {pct_scale}%");
    for mut t in &mut scale_readout {
        if t.0 != scale_str {
            t.0.clone_from(&scale_str);
        }
    }

    let parameters = snapshot.parameters.as_ref().filter(|p| {
        snapshot
            .view
            .as_ref()
            .is_some_and(|v| (v.generation, v.tick) == (p.generation, p.tick))
    });
    let list = shown(&o);
    for (slot, mut n) in &mut slots {
        n.display = if slot.0 < list.len() {
            Display::Flex
        } else {
            Display::None
        };
    }
    for (slot, mut t, color) in &mut labels {
        if let Some(knob) = list.get(slot.0) {
            let modified = o.values.contains_key(knob.key);
            let (title, _) = knob_display(knob);
            let mark = if modified { " •" } else { "" };
            *t = Text::new(format!("{title}{mark}"));
            if let Some(mut color) = color {
                color.0 = if modified {
                    panel::theme::LAVENDER
                } else {
                    panel::theme::TEXT
                };
            }
        }
    }
    for (slot, mut t) in &mut units {
        if let Some(knob) = list.get(slot.0) {
            let (_, unit) = knob_display(knob);
            if t.0 != unit {
                *t = Text::new(unit);
            }
        }
    }
    for (slot, mut t) in &mut values {
        if let Some(knob) = list.get(slot.0) {
            let typed = o
                .editing
                .as_ref()
                .filter(|(s, _)| *s == slot.0)
                .map(|(_, buffer)| format!("{buffer}_"));
            let v = if let Some(f) = knob.key.strip_prefix("picture.") {
                picture_get(f, &gas)
            } else {
                parameters.and_then(|p| read_parameters(knob.key, p, &gas))
            };
            *t = Text::new(typed.unwrap_or_else(|| {
                v.map_or_else(|| "—".to_string(), |v| format_value(knob, v))
            }));
        }
    }
    for (action, effect_choice, interaction, mut color, border) in &mut buttons {
        if let Some(UiEffectsChoice(pct)) = effect_choice {
            let active = *pct == current_pct;
            color.0 = if *interaction == Interaction::Pressed {
                panel::theme::PRESSED
            } else if *interaction == Interaction::Hovered {
                panel::theme::PIXEL.hover
            } else {
                Color::NONE
            };
            if let Some(mut border) = border {
                *border = BorderColor::all(if active {
                    panel::theme::CYAN
                } else if *interaction != Interaction::None {
                    panel::theme::CYAN.with_alpha(0.42)
                } else {
                    Color::NONE
                });
            }
            continue;
        }
        let Some(a) = action else { continue };
        let active = match *a {
            Action::Settings => o.open,
            Action::Group(g) => Group::ALL.get(usize::from(g)).copied() == Some(o.effective_group()),
            Action::EditKnob(slot) => {
                let editing = o
                    .editing
                    .as_ref()
                    .is_some_and(|(s, _)| *s == usize::from(slot));
                color.0 = if editing || *interaction != Interaction::None {
                    panel::theme::button_background(*interaction, editing)
                } else {
                    Color::NONE
                };
                if let Some(mut border) = border {
                    *border = BorderColor::all(if editing {
                        panel::theme::CYAN
                    } else if *interaction != Interaction::None {
                        panel::theme::FRAME
                    } else {
                        Color::NONE
                    });
                }
                continue;
            }
            Action::Knob(_, _) => {
                color.0 = match *interaction {
                    Interaction::Pressed => panel::theme::PRESSED,
                    Interaction::Hovered => panel::theme::PIXEL.hover,
                    Interaction::None => Color::srgba(0.05, 0.12, 0.18, 0.45),
                };
                if let Some(mut border) = border {
                    *border = BorderColor::all(if *interaction != Interaction::None {
                        panel::theme::CYAN.with_alpha(0.75)
                    } else {
                        panel::theme::FRAME
                    });
                }
                continue;
            }
            Action::SaveKnobs | Action::LoadKnobs | Action::ResetKnobs => false,
            _ => continue,
        };
        let is_tab = matches!(*a, Action::Group(_));
        if is_tab {
            // Underlined tabs use 2px bottom stroke without solid box fill.
            color.0 = match *interaction {
                Interaction::Pressed => panel::theme::PIXEL.pressed.with_alpha(0.24),
                Interaction::Hovered => panel::theme::PIXEL.hover.with_alpha(0.18),
                Interaction::None => Color::NONE,
            };
            if let Some(mut border) = border {
                *border = BorderColor::all(if active {
                    panel::theme::CYAN
                } else if *interaction != Interaction::None {
                    panel::theme::CYAN.with_alpha(0.42)
                } else {
                    Color::NONE
                });
            }
        } else {
            color.0 = panel::theme::button_background(*interaction, active);
            if let Some(mut border) = border {
                *border = BorderColor::all(
                    panel::theme::Style::Pixel.interactive_border(*interaction, active),
                );
            }
        }
    }
    for mut t in &mut notice {
        *t = Text::new(if active_group == Group::Density {
            format!(
                "Плотность грунта: новые извлечения. Тела, обломки и топливо сохраняют массу.\n{}",
                o.notice
            )
        } else {
            o.notice.clone()
        });
    }
}

#[cfg(test)]
mod ui_tests {
    use super::*;
    #[test]
    fn interface_is_first_tab_while_preserving_simulation_group_indices() {
        assert_eq!(Group::TABS[0], Group::Interface);
        assert_eq!(Group::ALL[0], Group::Weapon);
        assert_eq!(Group::ALL[1], Group::Tank);
        assert_eq!(Group::ALL[2], Group::Walker);
        assert_eq!(Group::ALL[3], Group::Debris);
        assert_eq!(Group::ALL[4], Group::Density);
        assert_eq!(Group::ALL[5], Group::Strength);
        assert_eq!(Group::ALL[6], Group::Picture);
    }
    #[test]
    fn integer_knob_values_group_thousands_with_spaces_and_expose_units() {
        assert_eq!(format_value(&WEAPON[1], 19_000_000.0), "19 000 000");
        assert_eq!(format_value(&WEAPON[11], 147_456.0), "147 456");
        assert_eq!(format_value(&PICTURE[0], 0.35), "0.35");
        assert_eq!(knob_display(&WEAPON[1]), ("Энергия на обломки", "Дж"));
    }
}

#[cfg(test)]
#[path = "knobs_tests.rs"]
mod tests;
