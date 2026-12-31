//! Mouse-first controls for battles, ranges and map authoring.
use super::*;
use modding::map_studio::{Brush, BrushShape, Feature, ObjectRecipe};
use modding::range::{RangeScenario, RangeScenarioWeapon};
use sim_core::blast::battle::{
    commands::{BattleLifecycle, Command, GunCommand},
    Weapon as BattleWeapon,
};
use std::collections::BTreeMap;
use workbench::studio::StudioTool;
use workbench::{Selection, Tool};

#[path = "panel/hud.rs"]
pub mod hud;
#[path = "panel/colony.rs"]
pub mod colony;
#[path = "panel/scrolling.rs"]
pub mod scrolling;
#[path = "panel/minimap.rs"]
pub mod minimap;
#[path = "panel/theme.rs"]
pub mod theme;

const SCENARIO_GAP_TICKS: u32 = sim_core::TICKS_PER_SECOND as u32;

#[derive(Clone, PartialEq, Eq)]
struct ShotResult {
    terrain: usize,
    armor: usize,
    lost_units: usize,
    shield_hits: u32,
}

pub struct ScenarioRun {
    id: u8,
    title: String,
    description: String,
    patrols: bool,
    prepared: bool,
    targets: Vec<[i32; 3]>,
    fired: usize,
    completed: usize,
    ready_at: Option<u32>,
    baseline_terrain: usize,
    baseline_armor: usize,
    baseline_lost_units: usize,
    baseline_shield_hits: u32,
    results: Vec<ShotResult>,
    previous: Option<Vec<ShotResult>>,
    saved: bool,
}
impl ScenarioRun {
    fn new(id: u8, s: &RangeScenario, previous: Option<Vec<ShotResult>>) -> Self {
        Self {
            id,
            title: s.title.clone(),
            description: s.description.clone(),
            patrols: s.patrols,
            prepared: false,
            targets: s.shots.clone(),
            fired: 1,
            completed: 0,
            ready_at: None,
            baseline_terrain: 0,
            baseline_armor: 0,
            baseline_lost_units: 0,
            baseline_shield_hits: 0,
            results: Vec::new(),
            previous,
            saved: false,
        }
    }
    fn progress(&mut self, sim: &mut BlastRange) {
        if !self.prepared {
            sim.execute_command(Command::SetPatrols {
                enabled: self.patrols,
            });
            self.prepared = true;
        }
        if !sim.ready() {
            return;
        }
        if self.completed < self.fired {
            let armor: usize = sim
                .units
                .iter()
                .map(|u| u.removed.len() + u.seg_removed.len())
                .sum();
            let shield_hits: u32 = sim.shields.iter().map(|s| s.hits).sum();
            let lost_units = sim.units.iter().filter(|u| !u.status.alive).count();
            self.results.push(ShotResult {
                terrain: sim.removed.saturating_sub(self.baseline_terrain),
                armor: armor.saturating_sub(self.baseline_armor),
                lost_units: lost_units.saturating_sub(self.baseline_lost_units),
                shield_hits: shield_hits.saturating_sub(self.baseline_shield_hits),
            });
            self.baseline_terrain = sim.removed;
            self.baseline_armor = armor;
            self.baseline_lost_units = lost_units;
            self.baseline_shield_hits = shield_hits;
            self.completed = self.fired;
            self.ready_at = Some(sim.tick);
        }
        if self.completed < self.targets.len()
            && self
                .ready_at
                .is_some_and(|t| sim.tick >= t.saturating_add(SCENARIO_GAP_TICKS))
        {
            sim.execute_command(Command::Gun(GunCommand::Aim {
                at: Some(self.targets[self.completed]),
            }));
            if sim.refire() {
                self.fired = self.completed + 1;
                self.ready_at = None;
            }
        }
    }
    fn readout(&self) -> String {
        let mut text = format!(
            "\nОпыт: {} · {}/{} выстрелов\n{}\n",
            self.title,
            self.completed,
            self.targets.len(),
            self.description
        );
        if self.previous.is_some() {
            text.push_str("К предыдущему запуску:\n");
        }
        for (i, result) in self.results.iter().enumerate() {
            text.push_str(&format!(
                "{}: грунт −{}, броня −{}, потеряно {}, щит ×{}\n",
                i + 1,
                result.terrain,
                result.armor,
                result.lost_units,
                result.shield_hits
            ));
            if let Some(before) = self.previous.as_ref().and_then(|v| v.get(i)) {
                text.push_str(&format!(
                    "   Δ грунт {:+}, броня {:+}, потери {:+}, щит {:+}\n",
                    result.terrain as i64 - before.terrain as i64,
                    result.armor as i64 - before.armor as i64,
                    result.lost_units as i64 - before.lost_units as i64,
                    i64::from(result.shield_hits) - i64::from(before.shield_hits)
                ));
            }
        }
        text
    }
}

/// Presentation milestones read one owned publication. Combat stays in SIM.
pub struct MissionRun {
    pub definition: modding::range_skirmish::Mission,
    step: usize,
    failure: Option<&'static str>,
    complete: bool,
    endless: bool,
    progress: Option<(usize, usize)>,
    generation: Option<u64>,
}
impl MissionRun {
    pub(super) fn belongs_to(&self, generation: u64) -> bool {
        self.generation.is_none_or(|bound| bound == generation)
    }
    pub(super) fn new(definition: modding::range_skirmish::Mission) -> Self {
        Self {
            definition,
            step: 0,
            failure: None,
            complete: false,
            endless: false,
            progress: None,
            generation: None,
        }
    }
    pub(super) fn begin(&mut self, sim: &mut BlastRange, generation: u64) {
        self.step = 0;
        self.failure = None;
        self.complete = false;
        self.endless = sim.layout.as_ref().is_some_and(|map| map.endless_battle);
        self.progress = None;
        self.generation = Some(generation);
        for id in 0..sim.units.len() {
            if sim.allied(id) && sim.units[id].status.alive {
                sim.battle_order(id, sim_core::blast::battle::Order::Hold, None);
            }
        }
    }
    pub(super) fn update(&mut self, view: &sim_core::blast::read_model::View) {
        use modding::range_skirmish::MissionGoal;
        if self.generation != Some(view.generation) || self.failure.is_some() || self.complete {
            return;
        }
        let alive = |id: usize| view.units.get(id).is_some_and(|u| u.status.alive);
        if self.definition.protect.iter().any(|&id| !alive(id)) {
            self.failure = Some("ЗАДАЧА ПРОВАЛЕНА · потерян защищаемый объект");
            return;
        }
        if self.definition.protect_weapons.iter().any(|&id| {
            !view
                .units
                .get(id)
                .is_some_and(|u| u.status.alive && u.status.weapon)
        }) {
            self.failure = Some("ЗАДАЧА ПРОВАЛЕНА · потеряно ключевое орудие");
            return;
        }
        self.progress = None;
        while let Some(step) = self.definition.steps.get(self.step) {
            let (current, required, impossible) = match &step.goal {
                MissionGoal::Destroy { actors } => (
                    actors.iter().filter(|&&id| !alive(id)).count(),
                    actors.len(),
                    false,
                ),
                MissionGoal::Reach {
                    actors,
                    count,
                    point,
                    radius,
                } => {
                    let reached = actors
                        .iter()
                        .filter(|&&id| {
                            view.units.get(id).is_some_and(|u| {
                                let dx = u.position[0].sub(fx::Fx::from_int(point[0]));
                                let dz = u.position[2].sub(fx::Fx::from_int(point[1]));
                                u.status.alive
                                    && dx.mul(dx).add(dz.mul(dz))
                                        <= fx::Fx::from_int(*radius).mul(fx::Fx::from_int(*radius))
                            })
                        })
                        .count();
                    (
                        reached,
                        *count,
                        actors.iter().filter(|&&id| alive(id)).count() < *count,
                    )
                }
            };
            if impossible {
                self.failure = Some("ЗАДАЧА ПРОВАЛЕНА · недостаточно уцелевших участников");
                return;
            }
            if current < required {
                self.progress = Some((current, required));
                break;
            }
            self.step += 1;
        }
        self.failure = match view.phase {
            sim_core::blast::battle::Phase::Defeat | sim_core::blast::battle::Phase::Draw => {
                Some("ЗАДАЧА ПРОВАЛЕНА · повторите операцию")
            }
            sim_core::blast::battle::Phase::Victory if self.step < self.definition.steps.len() => {
                Some("БОЙ ВЫИГРАН, НО РУБЕЖ НЕ ДОСТИГНУТ · повторите операцию")
            }
            _ => None,
        };
        self.complete = self.step == self.definition.steps.len()
            && (view.phase == sim_core::blast::battle::Phase::Victory
                || (self.endless && view.phase == sim_core::blast::battle::Phase::Fighting));
    }
    pub(super) fn waypoint(&self) -> Option<([i32; 2], i32)> {
        if self.failure.is_some() {
            return None;
        }
        match &self.definition.steps.get(self.step)?.goal {
            modding::range_skirmish::MissionGoal::Reach { point, radius, .. } => {
                Some((*point, *radius))
            }
            _ => None,
        }
    }
    fn active_goal(
        &self,
        view: &sim_core::blast::read_model::View,
    ) -> Option<&modding::range_skirmish::MissionGoal> {
        (self.generation == Some(view.generation) && self.failure.is_none() && !self.complete)
            .then(|| self.definition.steps.get(self.step).map(|step| &step.goal))
            .flatten()
    }
    fn focus_point(&self, view: &sim_core::blast::read_model::View) -> Option<[i32; 2]> {
        use modding::range_skirmish::MissionGoal;
        match self.active_goal(view)? {
            MissionGoal::Reach { point, .. } => Some(*point),
            MissionGoal::Destroy { actors } => actors.iter().find_map(|&id| {
                let unit = view.units.get(id)?;
                unit.status.alive.then(|| {
                    [
                        unit.position[0].to_int_trunc(),
                        unit.position[2].to_int_trunc(),
                    ]
                })
            }),
        }
    }
    fn participants(&self, view: &sim_core::blast::read_model::View) -> Vec<usize> {
        use modding::range_skirmish::MissionGoal;
        let Some(goal) = self.active_goal(view) else {
            return Vec::new();
        };
        view.units
            .iter()
            .enumerate()
            .filter_map(|(id, unit)| {
                (unit.allied
                    && unit.status.alive
                    && match goal {
                        MissionGoal::Reach { actors, .. } => actors.contains(&id),
                        MissionGoal::Destroy { .. } => unit.kind == self.definition.focus,
                    })
                .then_some(id)
            })
            .collect()
    }
    pub(super) fn summary(&self) -> String {
        if let Some(reason) = self.failure {
            return reason.into();
        }
        match self.definition.steps.get(self.step) {
            None if self.complete => "ЗАДАЧА ВЫПОЛНЕНА · все этапы завершены".into(),
            None => "ЭТАПЫ ВЫПОЛНЕНЫ · дождитесь завершения боя".into(),
            Some(step) => format!(
                "ЗАДАЧА {}/{} · {}{}",
                self.step + 1,
                self.definition.steps.len(),
                step.text,
                self.progress
                    .map_or(String::new(), |(current, required)| format!(
                        "\n{}: {current}/{required}",
                        match step.goal {
                            modding::range_skirmish::MissionGoal::Reach { .. } => "Юниты в зоне",
                            _ => "Цели уничтожены",
                        }
                    ))
            ),
        }
    }

    pub(super) fn readout(&self) -> String {
        let mut text = self.summary();
        if self.failure.is_none() && !self.complete {
            if let Some((point, _)) = self.waypoint() {
                text.push_str(&format!("\nЗолотой круг: {}, {}", point[0], point[1]));
            }
        }
        text
    }
}

#[cfg(test)]
#[path = "panel/mission_tests.rs"]
mod mission_tests;

#[derive(Resource)]
pub struct Panel {
    pub sandbox: bool,
    pub free_placement: bool,
    pub drive: bool,
    pub demo: bool,
    pub ground_fire: bool,
    pub ground_move: bool,
    pub colony_aim: Option<(u64, usize)>,
    pub ground_patrol: bool,
    pub crawler_mode: CrawlerMode,
    pub mining_region_toggle: bool,
    pub construction_kind: Option<RangeUnitKind>,
    pub electric_support_target: bool,
    pub blocked: bool,
    pub routes: bool,
    pub scenarios_open: bool,
    pub drawer: u8,
    pub ranges: bool,
    pub projectile_markers: bool,
    pub battle_launch: bool,
    pub free_launch: bool,
    pub(crate) scene_request: Option<super::session_input::SceneRequest>,
    pub sandbox_placement: bool,
    crawler_charges: Option<usize>,
    pub battle_auto: bool,
    pub battle_name: String,
    pub roster_page: usize,
    pub roster_grouped: Option<bool>,
    pub briefing: String,
    briefing_expanded: bool,
    pub scenario_run: Option<ScenarioRun>,
    pub mission: Option<MissionRun>,
    pub script: Vec<modding::range_skirmish::ScriptOrder>,
    history: BTreeMap<u8, Vec<ShotResult>>,
    keys: Vec<KeyCode>,
    pending: Option<(u8, u32)>,
    siege: bool,
}
impl Panel {
    pub(super) fn rebind_generation(&mut self, before: u64, after: u64) {
        if let Some(mission) = &mut self.mission {
            if mission.generation == Some(before) {
                mission.generation = Some(after);
            }
        }
    }
    pub fn is_roster_grouped(&self, unit_count: usize, page_size: usize) -> bool {
        self.roster_grouped.unwrap_or(unit_count > page_size.max(1))
    }
    pub fn clear_ground_modes(&mut self) {
        self.ground_fire = false;
        self.ground_move = false;
        self.colony_aim = None;
        self.ground_patrol = false;
    }
    pub(super) fn needs_exclusive_sim(&self) -> bool {
        self.scenario_run.is_some()
            || self.crawler_charges.is_some()
            || !self.script.is_empty()
            || self.demo
    }
    pub fn new(drive: bool, demo: bool) -> Self {
        Self {
            sandbox: true,
            free_placement: false,
            drive,
            demo,
            ground_fire: false,
            ground_move: false,
            colony_aim: None,
            ground_patrol: false,
            crawler_mode: CrawlerMode::Move,
            mining_region_toggle: false,
            construction_kind: None,
            electric_support_target: false,
            blocked: false,
            routes: true,
            scenarios_open: true,
            drawer: 0,
            ranges: true,
            projectile_markers: true,
            battle_launch: false,
            free_launch: false,
            scene_request: None,
            sandbox_placement: false,
            crawler_charges: None,
            battle_auto: false,
            battle_name: String::new(),
            roster_page: 0,
            roster_grouped: None,
            briefing: String::new(),
            briefing_expanded: false,
            scenario_run: None,
            mission: None,
            script: Vec::new(),
            history: BTreeMap::new(),
            keys: Vec::new(),
            pending: None,
            siege: false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrawlerMode {
    Move,
    Reclaim,
    Drill,
}

fn apply_reset_action(panel: &mut Panel, scene: &Scene, edit: &mut Workshop) {
    if scene.sim.battle_mode() {
        edit.editing = true;
    }
    panel.scene_request = Some(super::session_input::SceneRequest::Reset);
    edit.pending = None;
}

fn apply_load_action(panel: &mut Panel, scene: &mut Scene, edit: &mut Workshop, path: &str) -> bool {
    if !std::path::Path::new(path).is_file() {
        scene.notice = format!("Файл не найден: {path}");
        return false;
    }
    panel.battle_name.clear();
    scene.layout_file = Some(path.into());
    panel.scene_request = Some(super::session_input::SceneRequest::Reload);
    edit.pending = None;
    true
}

fn command_keys_enabled(
    battle: bool,
    edit: &Workshop,
    pilot: Option<&pilot::Pilot>,
    settings: Option<&knobs::Overrides>,
    catalog: Option<&construction::Catalog>,
) -> bool {
    battle && !edit.editing && !pilot.is_some_and(|p| p.active())
        && !settings.is_some_and(|s| s.editing.is_some())
        && !catalog.is_some_and(|c| c.placing())
}

fn command_key_available(key: KeyCode, catalog_open: bool) -> bool {
    !catalog_open || !matches!(key, KeyCode::KeyT | KeyCode::KeyI)
}

#[derive(Component, Clone, Copy, PartialEq)]
pub enum Action {
    Laboratory,
    Drawer(u8),
    DrawerTab(u8),
    Ranges,
    ProjectileMarkers,
    SelectUnit(usize),
    SelectKind(RangeUnitKind),
    SelectAllOwn,
    ToggleRosterGrouping,
    RosterPage(i32),
    MoveOrder,
    BattleWeapon(Option<BattleWeapon>),
    Skirmish(u8),
    Play,
    BattlePreset,
    BattleWorld,
    BattleWorldAuto,
    BattleCommanders,
    BattleCommandersAuto,
    Expedition,
    Trial(frontend::Trial),
    ExpeditionOrder(expedition::Dispatch),
    SandboxMap,
    CycleMood,
    RangeMode,
    BattleStart,
    FreeControl,
    FreeRange,
    BattleReplay,
    BattleChoose,
    Side(bool),
    NextOwn,
    Edit,
    StudioNew(bool),
    FreePlacement,
    Pause,
    Fire,
    NuclearLaunch,
    AutoAttack,
    CrawlerMode(CrawlerMode),
    MiningRegionTool,
    CrawlerUnload,
    ElectricSupport,
    UpgradeKil,
    #[allow(dead_code)] // Existing headless callers retain the guarded compatibility command.
    BuildSite(RangeUnitKind),
    SiteQuota(usize, u8),
    UpgradeCrawler,
    Stop,
    Reset,
    Patrol,
    Routes,
    /// Shell 0, energy bolt 1, annihilation bolt 2 (ADR-285).
    Weapon(u8),
    Chassis(RangeUnitKind),
    Power(u32),
    Tool(Tool),
    StudioShape(BrushShape),
    StudioRadius(i32),
    StudioStrength(i32),
    StudioMaterial(u16),
    StudioSeed,
    Delete,
    Rotate,
    Undo,
    Redo,
    Save,
    Load,
    AssignRoute,
    Overview,
    WholeMap,
    Zone(i32),
    RestartHere,
    ScenarioMenu,
    Scenario(u8),
    Orbit(f32),
    Pitch(f32),
    Own,
    FirstPerson,
    Target,
    ToggleBriefing,
    MissionTarget,
    MissionParticipants,
    Zoom(f32),
    Pan(f32, f32),
    /// The live tuning menu (ADR-298), handled in `knobs`.
    Settings,
    Group(u8),
    Knob(u8, bool),
    EditKnob(u8),
    SaveKnobs,
    LoadKnobs,
    ResetKnobs,
}
#[derive(Component)]
pub struct Readout;
#[derive(Component)]
pub struct SectorLabel;
#[derive(Component)]
pub(super) struct DrawerWarning;
#[derive(Component)]
pub struct ScrollPanel;
#[derive(Component)]
pub(super) struct DrawerBody;
#[derive(Component)]
pub struct EditorOnly;
#[derive(Component)]
pub struct StudioOnly;
#[derive(Component)]
pub struct RangeOnly;
#[derive(Component)]
pub struct ScenarioOnly;

fn drawer_action_row<'a>(
    p: &mut ChildSpawnerCommands,
    text_font: &TextFont,
    editor: bool,
    studio: bool,
    row: Vec<(&'a str, Action)>,
) {
    let section = hud::section(editor, row[0].1);
    let mut parent = p.spawn(Node {
        width: percent(100),
        flex_shrink: 0.0,
        column_gap: px(6),
        ..default()
    });
    parent.insert(hud::DrawerSection(section));
    if editor {
        parent.insert(EditorOnly);
    }
    if studio {
        parent.insert(StudioOnly);
    }
    if row.iter().any(|(_, action)| matches!(action, Action::Scenario(_))) {
        parent.insert(ScenarioOnly);
    }
    if row.iter().any(|(_, action)| {
        matches!(
            action,
            Action::Weapon(_)
                | Action::Chassis(_)
                | Action::Power(_)
                | Action::Patrol
                | Action::Scenario(_)
                | Action::ScenarioMenu
        )
    }) {
        parent.insert(RangeOnly);
    }
    let width = 100.0 / row.len() as f32;
    parent.with_children(|parent| {
        for (label, action) in row {
            parent
                .spawn((
                    Button,
                    action,
                    theme::Style::Pixel,
                    Node {
                        width: percent(width),
                        min_height: px(36),
                        align_items: AlignItems::Center,
                        justify_content: if width > 99.0 {
                            JustifyContent::FlexStart
                        } else {
                            JustifyContent::Center
                        },
                        padding: UiRect::horizontal(px(8)),
                        border: UiRect::left(px(2)),
                        border_radius: BorderRadius::ZERO,
                        ..default()
                    },
                    BackgroundColor(theme::BUTTON),
                    BorderColor::all(Color::NONE),
                ))
                .with_children(|button| {
                    let mut text = button.spawn((
                        Text::new(label),
                        TextFont {
                            font_size: FontSize::Px(14.0),
                            ..text_font.clone()
                        },
                        TextColor(theme::TEXT),
                    ));
                    if action == Action::ProjectileMarkers {
                        text.insert(hud::HudText(7));
                    }
                });
        }
    });
}

fn chassis_weapon(kind: RangeUnitKind) -> (bool, bool, Delivery, bool) {
    let w = match kind {
        RangeUnitKind::Strider => 4,
        RangeUnitKind::Spider | RangeUnitKind::Walker04 => 6,
        RangeUnitKind::RazlomT3 => 0,
        RangeUnitKind::Crawler
        | RangeUnitKind::PryahaT4
        | RangeUnitKind::KupelT4 => 0,
        RangeUnitKind::Tank => 5,
        RangeUnitKind::LightningTank => 6,
        RangeUnitKind::EidolonTank | RangeUnitKind::Meridian => 5,
        RangeUnitKind::Iris => 1,
        RangeUnitKind::Fumarole => 0,
        RangeUnitKind::BehemothT3 | RangeUnitKind::ArtilleryTurretT3 => 7,
        RangeUnitKind::EclipseT1 => 5,
        RangeUnitKind::AegisVortexT1 => 1,
        RangeUnitKind::NimbusT4 => 2,
        RangeUnitKind::Artillery => 0,
        RangeUnitKind::ArtilleryT2
        | RangeUnitKind::ArtilleryTurretT2
        | RangeUnitKind::NuclearSilo => 0,
        RangeUnitKind::TurretT1 => 5,
        RangeUnitKind::TurretT2 => 1,
        RangeUnitKind::Commander => 1,
        RangeUnitKind::Base
        | RangeUnitKind::PowerPlantT1
        | RangeUnitKind::PowerPlantT2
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
        | RangeUnitKind::RailFieldFactory => 0,
    };
    let delivery = match w {
        3 => Delivery::Flame,
        4 => Delivery::MachineGun,
        5 => Delivery::Kinetic,
        6 => Delivery::Laser,
        _ => Delivery::Blast,
    };
    (matches!(w, 1 | 2), w == 2, delivery, w == 7)
}

fn chassis_or_effective_config(
    siege: bool,
    sim: &BlastRange,
    energy: bool,
    anni: bool,
    power: u32,
    delivery: Delivery,
    tuning: &knobs::Overrides,
) -> ExplosionConfig {
    if siege {
        knobs::with_weapon_overrides(
            sim.battle.config(BattleWeapon::Siege).clone().at_power(power),
            tuning,
        )
    } else {
        knobs::effective_config(energy, anni, power, delivery, tuning)
    }
}

#[test]
fn panel_chassis_selects_native_weapon_without_previous_flags() {
    use RangeUnitKind::*;
    for k in [AegisVortexT1, Commander, TurretT2, Iris] {
        assert_eq!(chassis_weapon(k), (true, false, Delivery::Blast, false));
    }
    assert_eq!(chassis_weapon(NimbusT4), (true, true, Delivery::Blast, false));
    assert_eq!(chassis_weapon(EclipseT1), (false, false, Delivery::Kinetic, false));
    assert!(chassis_weapon(BehemothT3).3);
    assert!(chassis_weapon(ArtilleryTurretT3).3);
    let sim = BlastRange::new(super::config(false, false));
    let tuning = knobs::Overrides::new(false, true);
    for p in [1000, 2000] {
        let siege_cfg = chassis_or_effective_config(true, &sim, false, false, p, Delivery::Blast, &tuning);
        let shell_cfg = chassis_or_effective_config(false, &sim, false, false, p, Delivery::Blast, &tuning);
        let expected_siege = knobs::with_weapon_overrides(
            sim.battle.config(BattleWeapon::Siege).clone().at_power(p),
            &tuning,
        );
        assert_eq!(siege_cfg, expected_siege);
        assert_ne!(siege_cfg, shell_cfg, "Siege config must be preserved across RestartHere and Power changes");
    }
}

fn scenario_weapon(weapon: RangeScenarioWeapon) -> (bool, bool, Delivery) {
    match weapon {
        RangeScenarioWeapon::Shell => (false, false, Delivery::Blast),
        RangeScenarioWeapon::Energy => (true, false, Delivery::Blast),
        RangeScenarioWeapon::Annihilation => (true, true, Delivery::Blast),
        RangeScenarioWeapon::Kinetic => (false, false, Delivery::Kinetic),
    }
}

/// A fresh transparent layer: UI has shader edge AA, and must never load
/// the previous MSAA resolve image before clearing its intermediate target.
fn ui_camera() -> (Camera2d, Camera, Msaa) {
    (
        Camera2d,
        Camera {
            order: 2,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            msaa_writeback: bevy::camera::MsaaWriteback::Off,
            output_mode: bevy::camera::CameraOutputMode::Write {
                blend_state: Some(
                    bevy::render::render_resource::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                ),
                clear_color: ClearColorConfig::None,
            },
            ..default()
        },
        Msaa::Off,
    )
}

pub fn setup(mut commands: Commands, edit: Res<Workshop>, mut fonts: ResMut<Assets<Font>>, mut images: ResMut<Assets<Image>>) {
    if edit.layout.is_none() {
        return;
    }
    let stock = RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron"))
        .expect("stock scenario layout");
    let encounters: Vec<_> = modding::range_skirmish::STOCK
        .iter()
        .map(|src| modding::range_skirmish::Skirmish::from_ron(src).expect("stock encounter"))
        .collect();
    let camera = commands.spawn(ui_camera()).id();
    let faces = theme::Fonts::load(&mut fonts);
    let text_font = faces.pixel.clone();
    commands.insert_resource(faces.clone());
    strategic_icons::setup(&mut commands, camera, &faces.pixel);
    knobs::build(&mut commands, camera, &faces.pixel);
    hud::build_with_icons(&mut commands, camera, &faces.pixel, Some(&faces.data), Some(&mut images));
    expedition::build(&mut commands, camera, &faces.pixel);
    colony::build(&mut commands, camera, &faces.pixel);
    pilot::build(&mut commands, camera, &faces.pixel);
    minimap::build(&mut commands, camera, &faces.pixel);
    laboratory::build(&mut commands, camera, &faces.service);
    frontend::build(&mut commands, camera, &faces.optical, &mut fonts, &mut images);
    construction::build(&mut commands, camera, &faces.pixel);
    ui_motion::build(&mut commands,camera);
    spatial_ui::build(&mut commands, camera, &faces.optical, &mut fonts, &mut images);
    let mut root = commands.spawn((
        PanelRoot,
        hud::Drawer,
        theme::Style::Pixel,
        ui_motion::Target::panel(ui_motion::Role::Panel),
        bevy::ui::RelativeCursorPosition::default(),
        Node {
            position_type: PositionType::Absolute,
            right: px(16),
            top: px(74),
            width: px(336),
            bottom: px(196),
            display: Display::None,
            overflow: Overflow::clip(),
            padding: UiRect::all(px(14)),
            row_gap: px(6),
            flex_direction: FlexDirection::Column,
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::ZERO,
            ..default()
        },
        BackgroundColor(theme::PANEL_SHEET),
        BorderColor::all(theme::FRAME),
        ZIndex(10),
        UiTargetCamera(camera),
    ));
    root.with_children(|p| {
        theme::corners(p);
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(1),
                right: px(1),
                top: px(0),
                height: px(1),
                ..default()
            },
            BackgroundColor(Color::srgba(0.62, 0.86, 1.0, 0.10)),
            Pickable::IGNORE,
        ));
        p.spawn(Node {
            width: percent(100),
            justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center,
            flex_shrink: 0.,
            ..default()
        }).with_children(|p| {
            p.spawn((
                Text::new("ЦЕНТР УПРАВЛЕНИЯ"),
                TextFont { font_size: FontSize::Px(20.), ..text_font.clone() },
                bevy::text::LetterSpacing::Px(1.5),
                TextColor(theme::TEXT),
            ));
            hud::button(p, &text_font, "Закрыть", Action::Drawer(0));
        });
        p.spawn((
            Text::new(""),
            TextFont {
                font_size: FontSize::Px(13.0),
                ..text_font.clone()
            },
            TextColor(theme::CYAN),
            SectorLabel,
        ));
        p.spawn((
            DrawerWarning,
            Node {
                display: Display::None,
                width: percent(100),
                flex_shrink: 0.,
                padding: UiRect::axes(px(9), px(6)),
                border: UiRect::left(px(2)),
                ..default()
            },
            BackgroundColor(theme::AMBER.with_alpha(0.07)),
            BorderColor::all(theme::AMBER.with_alpha(0.65)),
            Pickable::IGNORE,
        )).with_children(|p| {
            p.spawn((
                Text::new("Новый сценарий заменит текущий бой"),
                TextFont { font_size: FontSize::Px(14.), ..text_font.clone() },
                TextColor(theme::AMBER),
                Pickable::IGNORE,
            ));
        });
        // Persistent frameless submenu tab bar across all Drawer 1..6 sections.
        p.spawn(Node {
            width: percent(100),
            column_gap: px(4),
            row_gap: px(3),
            flex_wrap: FlexWrap::Wrap,
            padding: UiRect::vertical(px(2)),
            border: UiRect::bottom(px(1)),
            ..default()
        })
        .insert(BorderColor::all(theme::FRAME))
        .with_children(|p| {
            for (tab_name, tab_id) in [
                ("Обзор", 6),
                ("Бои", 1),
                ("Опыты", 2),
                ("Камера", 3),
                ("Сводка", 5),
            ] {
                p.spawn((
                    Button,
                    Action::DrawerTab(tab_id),
                    theme::Style::Pixel,
                    Node {
                        min_height: px(32),
                        padding: UiRect::axes(px(7), px(3)),
                        border: UiRect::bottom(px(2)),
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    BackgroundColor(Color::NONE),
                    BorderColor::all(Color::NONE),
                ))
                .with_children(|p| {
                    p.spawn((
                        Text::new(tab_name),
                        TextFont { font_size: FontSize::Px(14.), ..text_font.clone() },
                        TextColor(theme::TEXT),
                    ));
                });
            }
        });
    });
    let drawer = root.id();
    let content = commands.spawn((
        ChildOf(drawer),
        Node { width: percent(100), min_height: px(0), flex_grow: 1., flex_basis: px(0), column_gap: px(6), ..default() },
    )).id();
    let body = commands.spawn((
        ChildOf(content), DrawerBody, ScrollPanel, ScrollPosition::default(),
        bevy::ui::RelativeCursorPosition::default(),
        Node {
            min_width: px(0),
            min_height: px(0),
            flex_grow: 1.,
            flex_basis: px(0),
            row_gap: px(6),
            flex_direction: FlexDirection::Column,
            overflow: Overflow::scroll_y(),
            ..default()
        },
    )).with_children(|p| {
        p.spawn((hud::DrawerSection(6),Node{width:percent(100),row_gap:px(5),column_gap:px(6),
            flex_wrap:FlexWrap::Wrap,..default()})).with_children(|p| {
            for (name,action) in [("Начать бой",Action::BattleStart),("Сражения",Action::Drawer(1)),("Опыты",Action::Drawer(2)),
                ("Лаборатория",Action::Laboratory),("Редактор",Action::Drawer(4)),
                ("Камера",Action::Drawer(3)),("Настройки",Action::Settings)] {
                let mut button=p.spawn((Button,action,theme::Style::Pixel,
                    Node{min_height:px(30),padding:UiRect::axes(px(10),px(4)),border:UiRect::left(px(2)),align_items:AlignItems::Center,..default()},
                    BackgroundColor(theme::BUTTON),BorderColor::all(Color::NONE)));
                if action==Action::BattleStart {button.insert(hud::BattleButton);}
                button.with_children(|p| {
                    p.spawn((Text::new(name),TextFont{font_size:FontSize::Px(13.5),..text_font.clone()},TextColor(theme::TEXT)));
                });
            }
        });
        let mut rows: Vec<(bool, Vec<(&str, Action)>)> = vec![
            (false, vec![("Лаборатория материалов", Action::Laboratory)]),
            (
                false,
                vec![("Прорыв укреплений · 3 на 3", Action::Skirmish(0))],
            ),
            (
                false,
                vec![("Встреча в окружении · 3 против 4", Action::Skirmish(1))],
            ),
            (false, vec![("Бой на всей карте", Action::BattleWorld)]),
            (
                false,
                vec![("ИИ против ИИ · вся карта", Action::BattleWorldAuto)],
            ),
            (false, vec![("Бой 2×2 / расстановка", Action::BattlePreset)]),
            (false, vec![
                ("Повторить бой", Action::BattleReplay),
                ("Другой бой", Action::BattleChoose),
                ("Сводка", Action::Drawer(5)),
            ]),
            (false, vec![
                ("К цели задачи", Action::MissionTarget),
                ("Исполнители", Action::MissionParticipants),
            ]),
            (false, vec![("Паук: лазерный прорыв", Action::Skirmish(2))]),
            (false, vec![("Штурм турелей T1/T2", Action::Skirmish(3))]),
            (false, vec![("Артиллерия T2: картечь", Action::Skirmish(4))]),
            (false, vec![("Осадная артиллерия T3", Action::Skirmish(5))]),
            (
                false,
                vec![("Walker 04: четыре лазера", Action::Skirmish(21))],
            ),
            (
                false,
                vec![("T3 Разлом: волновая турель", Action::Skirmish(22))],
            ),
            (
                false,
                vec![("Краулер: сбор, бурение и выгрузка", Action::Skirmish(23))],
            ),
            (
                false,
                vec![("Гребень: хранилище и снабжение", Action::Skirmish(26))],
            ),
            (false, vec![("Краулер: разрушение и груз", Action::Skirmish(27))]),
            (false, vec![("Киль: готовый завод", Action::Skirmish(24))]),
            (
                false,
                vec![("Скоба: готовая стройка", Action::Skirmish(25))],
            ),
            (
                false,
                vec![("Железнодорожный рубеж · поезда", Action::Skirmish(28))],
            ),
            (false, vec![("Режим испытаний / сброс", Action::RangeMode)]),
            (false, vec![("Сценарии испытаний", Action::ScenarioMenu)]),
            (
                false,
                vec![
                    ("Следующий свой", Action::NextOwn),
                    ("Все свои", Action::SelectAllOwn),
                ],
            ),
            (
                true,
                vec![
                    ("Свои / синие", Action::Side(true)),
                    ("Враги / красные", Action::Side(false)),
                ],
            ),
            (
                false,
                vec![
                    ("‹ Участок", Action::Zone(-1)),
                    ("Участок ›", Action::Zone(1)),
                ],
            ),
            (
                false,
                vec![("Новый опыт здесь (сброс)", Action::RestartHere)],
            ),
            (
                false,
                vec![
                    ("Новая: равнина", Action::StudioNew(false)),
                    ("Новая: базы", Action::StudioNew(true)),
                ],
            ),
            (
                false,
                vec![
                    ("Управлять юнитом", Action::Play),
                    ("Расстановка", Action::Edit),
                ],
            ),
            (
                false,
                vec![
                    ("Свободная расстановка +", Action::FreePlacement),
                    ("Сменить свет", Action::CycleMood),
                ],
            ),
            (false, vec![("Сброс сцены", Action::Reset)]),
            (
                false,
                vec![
                    ("Огонь по точке", Action::Fire),
                    ("Стоп выбранных", Action::Stop),
                ],
            ),
            (false, vec![("Автоатака", Action::AutoAttack)]),
            (
                false,
                vec![
                    ("Ход мишеней", Action::Patrol),
                    ("Маршруты", Action::Routes),
                ],
            ),
            (
                false,
                vec![
                    ("Энергопушка", Action::Weapon(1)),
                    ("Фугас", Action::Weapon(0)),
                    ("Анипушка", Action::Weapon(2)),
                ],
            ),
            (
                false,
                vec![
                    ("Бронебой", Action::Weapon(5)),
                    ("Огнемёт", Action::Weapon(3)),
                    ("Пулемёт", Action::Weapon(4)),
                    ("Лазер", Action::Weapon(6)),
                ],
            ),
            (
                false,
                vec![
                    ("Танк", Action::Chassis(RangeUnitKind::Tank)),
                    ("Шагоход", Action::Chassis(RangeUnitKind::Strider)),
                    ("Паук", Action::Chassis(RangeUnitKind::Spider)),
                    ("Артиллерия", Action::Chassis(RangeUnitKind::Artillery)),
                ],
            ),
            (
                false,
                vec![
                    ("0.5×", Action::Power(500)),
                    ("1×", Action::Power(1000)),
                    ("2×", Action::Power(2000)),
                    ("4×", Action::Power(4000)),
                ],
            ),
            (
                true,
                vec![
                    ("Выбрать", Action::Tool(Tool::Select)),
                    ("Точка прицела", Action::Tool(Tool::Aim)),
                ],
            ),
            (
                true,
                vec![
                    ("Танк", Action::Tool(Tool::Tank)),
                    ("Шагоход", Action::Tool(Tool::Strider)),
                    ("Паук", Action::Tool(Tool::Spider)),
                    ("Электротанк T2", Action::Tool(Tool::LightningTank)),
                    ("Скат · эйдолоны", Action::Tool(Tool::EidolonTank)),
                    ("Пряха Т4 · энергия", Action::Tool(Tool::PryahaT4)),
                    ("Купель Т4 · ремонт", Action::Tool(Tool::KupelT4)),
                ],
            ),
            (
                true,
                vec![
                    ("Артиллерия T1", Action::Tool(Tool::Artillery)),
                    ("САУ T2", Action::Tool(Tool::ArtilleryT2)),
                    ("Арт. турель T2", Action::Tool(Tool::ArtilleryTurretT2)),
                    ("Осадная турель T3", Action::Tool(Tool::ArtilleryTurretT3)),
                    ("Ядерная шахта", Action::Tool(Tool::NuclearSilo)),
                    ("Турель T1", Action::Tool(Tool::TurretT1)),
                    ("Турель T2", Action::Tool(Tool::TurretT2)),
                    ("База", Action::Tool(Tool::Base)),
                ],
            ),
            (
                true,
                vec![
                    ("Бетон", Action::Tool(Tool::Concrete)),
                    ("Сталь", Action::Tool(Tool::Steel)),
                    ("Грунт", Action::Tool(Tool::Earth)),
                    ("Стереть", Action::Tool(Tool::Clear)),
                    ("Щит", Action::Tool(Tool::Shield)),
                ],
            ),
            (
                true,
                vec![
                    ("Удалить", Action::Delete),
                    ("Повернуть блок", Action::Rotate),
                ],
            ),
            (true, vec![("Маршрут / стоянка", Action::AssignRoute)]),
            (
                true,
                vec![("Отменить", Action::Undo), ("Повторить", Action::Redo)],
            ),
            (
                true,
                vec![("Сохранить", Action::Save), ("Загрузить", Action::Load)],
            ),
            (
                false,
                vec![
                    ("Обзор", Action::Overview),
                    ("Карта", Action::WholeMap),
                    ("Юнит", Action::Own),
                    ("От первого лица [V]", Action::FirstPerson),
                    ("Цель", Action::Target),
                ],
            ),
            (
                false,
                vec![("Метки снарядов: вкл", Action::ProjectileMarkers)],
            ),
            (false, vec![("Настройки", Action::Settings)]),
            (
                false,
                vec![
                    ("Зум −", Action::Zoom(1.2)),
                    ("Зум +", Action::Zoom(0.8)),
                    ("Влево", Action::Pan(-24.0, 0.0)),
                    ("Вправо", Action::Pan(24.0, 0.0)),
                ],
            ),
            (
                false,
                vec![
                    ("Вверх", Action::Pan(0.0, -24.0)),
                    ("Вниз", Action::Pan(0.0, 24.0)),
                    ("Вращ. -", Action::Orbit(-0.25)),
                    ("Вращ. +", Action::Orbit(0.25)),
                ],
            ),
            (
                false,
                vec![
                    ("Наклон +", Action::Pitch(0.12)),
                    ("Наклон -", Action::Pitch(-0.12)),
                ],
            ),
        ];
        let family = |title: &str| -> (&str, &str) {
            let name=title.to_lowercase();
            if ["киль","скоба","гребень","краулер","crawler","завод"].iter().any(|key|name.contains(key)) {
                ("02 / ЭКОНОМИКА И ПРОИЗВОДСТВО", "Добыча, снабжение, строительство и выпуск техники")
            } else { ("01 / БОЕВЫЕ ОПЕРАЦИИ", "Штурм, оборона, манёвр и применение оружия") }
        };
        let mut mission_rows:Vec<_> = encounters.iter().enumerate().filter(|(_,s)|s.mission.is_some())
            .map(|(id,s)|(false,vec![(s.title.as_str(),Action::Skirmish(id as u8))])).collect();
        mission_rows.sort_by_key(|(_,row)|family(row[0].0).0);
        let mission_count=mission_rows.len();
        rows.splice(0..0,mission_rows);
        let scenario_rows=stock.zones.iter().enumerate().filter_map(|(id,zone)|zone.scenario.as_ref()
            .map(|s|(false,vec![(s.title.as_str(),Action::Scenario(id as u8))])));
        rows.splice(mission_count..mission_count,scenario_rows);
        let mut last_family="";
        for (editor, row) in rows {
            let section = hud::section(editor, row[0].1);
            let group=match row[0].1 {
                Action::Skirmish(_)=>Some(family(row[0].0)),
                Action::Scenario(_)=>Some(("03 / ИСПЫТАТЕЛЬНЫЙ ПОЛИГОН","Проверка движения, оружия и взаимодействия с миром")),
                _=>None,
            };
            if let Some((title,description))=group {
                if last_family!=title {
                    last_family=title;
                    p.spawn((hud::DrawerSection(section),Node{width:percent(100),flex_direction:FlexDirection::Column,
                        row_gap:px(4),margin:UiRect::top(px(14)),padding:UiRect::bottom(px(8)),border:UiRect::bottom(px(1)),..default()},BorderColor::all(theme::FRAME)))
                    .with_children(|p|{
                        p.spawn((Text::new(title),TextFont{font_size:FontSize::Px(14.),..text_font.clone()},TextColor(theme::INSTRUMENT)));
                        p.spawn((Text::new(description),TextFont{font_size:FontSize::Px(13.),..text_font.clone()},TextColor(theme::MUTED)));
                    });
                }
            }

            drawer_action_row(p, &text_font, editor, false, row);
        }
        let studio_rows: Vec<Vec<(&'static str, Action)>> = vec![
            vec![
                ("Выбрать", Action::Tool(Tool::Select)),
                ("Поднять", Action::Tool(Tool::Studio(StudioTool::Brush(Brush::Raise)))),
                ("Опустить", Action::Tool(Tool::Studio(StudioTool::Brush(Brush::Lower)))),
            ],
            vec![
                ("Выровнять", Action::Tool(Tool::Studio(StudioTool::Brush(Brush::Flatten)))),
                ("Сгладить", Action::Tool(Tool::Studio(StudioTool::Brush(Brush::Smooth)))),
                ("Шум", Action::Tool(Tool::Studio(StudioTool::Brush(Brush::Noise)))),
            ],
            vec![
                ("Материал", Action::Tool(Tool::Studio(StudioTool::Brush(Brush::Material)))),
                ("Стереть", Action::Tool(Tool::Studio(StudioTool::Brush(Brush::Erase)))),
                ("Новый сид", Action::StudioSeed),
            ],
            vec![
                ("Круг", Action::StudioShape(BrushShape::Circle)),
                ("Квадрат", Action::StudioShape(BrushShape::Square)),
            ],
            vec![
                ("R 64", Action::StudioRadius(64)),
                ("R 128", Action::StudioRadius(128)),
                ("R 256", Action::StudioRadius(256)),
                ("R 512", Action::StudioRadius(512)),
            ],
            vec![
                ("Сила 16", Action::StudioStrength(16)),
                ("32", Action::StudioStrength(32)),
                ("64", Action::StudioStrength(64)),
                ("128", Action::StudioStrength(128)),
            ],
            vec![
                ("Трава", Action::StudioMaterial(7)),
                ("Гравий", Action::StudioMaterial(8)),
                ("Скала", Action::StudioMaterial(6)),
                ("Песок", Action::StudioMaterial(10)),
            ],
            vec![
                ("Хребет", Action::Tool(Tool::Studio(StudioTool::Feature(Feature::Ridge)))),
                ("Каньон", Action::Tool(Tool::Studio(StudioTool::Feature(Feature::Canyon)))),
                ("Лес", Action::Tool(Tool::Studio(StudioTool::Feature(Feature::Forest)))),
                ("Дорога", Action::Tool(Tool::Studio(StudioTool::Feature(Feature::Road)))),
            ],
            vec![
                ("Дом", Action::Tool(Tool::Studio(StudioTool::Object(ObjectRecipe::House)))),
                ("Башня", Action::Tool(Tool::Studio(StudioTool::Object(ObjectRecipe::Tower)))),
                ("Камни", Action::Tool(Tool::Studio(StudioTool::Object(ObjectRecipe::Rocks)))),
                ("Роща", Action::Tool(Tool::Studio(StudioTool::Object(ObjectRecipe::Grove)))),
            ],
            vec![
                ("Танк", Action::Tool(Tool::Studio(StudioTool::Unit(RangeUnitKind::Tank)))),
                ("Командир", Action::Tool(Tool::Studio(StudioTool::Unit(RangeUnitKind::Commander)))),
                ("Краулер", Action::Tool(Tool::Studio(StudioTool::Unit(RangeUnitKind::Crawler)))),
                ("База", Action::Tool(Tool::Studio(StudioTool::Unit(RangeUnitKind::Base)))),
            ],
            vec![
                ("Союзник", Action::Side(true)),
                ("Враг", Action::Side(false)),
                ("Отменить", Action::Undo),
                ("Повторить", Action::Redo),
            ],
            vec![("Сохранить", Action::Save), ("Загрузить", Action::Load)],
        ];
        for row in studio_rows {
            drawer_action_row(p, &text_font, true, true, row);
        }
        p.spawn((
            Text::new(""),
            TextFont { font_size: FontSize::Px(13.5), ..faces.data },
            TextColor(theme::MUTED),
            Readout,
            hud::DrawerSection(5),
        ));
    }).id();
    scrolling::build(&mut commands, content, body);
    commands.spawn((
        ChildOf(drawer),
        scrolling::Hint, Visibility::Hidden,
        Text::new("Колесо · перетащите полосу справа"),
        TextFont { font_size: FontSize::Px(12.), ..text_font.clone() },
        TextColor(theme::MUTED),
        Node { flex_shrink: 0., padding: UiRect::top(px(5)), ..default() },
        Pickable::IGNORE,
    ));
}

/// A panel's root node: the cursor over it belongs to the panel, not the
/// map (P-24).
#[derive(Component)]
pub struct PanelRoot;
/// Transparent layout wrappers never consume world input.
#[derive(Component)]
pub struct LayoutOnly;
/// Visible child islands own only their actual rectangular hit areas.
#[derive(Component)]
pub struct HitIsland;

fn issue_battle_patrol_order(
    scene: &mut Scene,
    edit: &Workshop,
    panel: &mut Panel,
    goal: [i32; 2],
) -> bool {
    let ids: Vec<usize> = edit
        .battle_selected_ids(&scene.sim)
        .into_iter()
        .filter(|&id| scene.sim.units.get(id).is_some_and(|u| !u.kind.emplacement()))
        .collect();
    if ids.is_empty() {
        scene.notice = "В выделении нет подвижных юнитов для патруля".into();
        return false;
    }
    let origins: Vec<(usize, [i32; 2])> = ids
        .iter()
        .filter_map(|&id| {
            let u = scene.sim.units.get(id)?;
            Some((
                id,
                [u.motion.pos[0].to_int_trunc(), u.motion.pos[2].to_int_trunc()],
            ))
        })
        .collect();
    let destinations = scene.sim.battle_formation_destinations(&ids, goal);
    let accepted = scene.sim.battle_group_move(&destinations, goal);
    if accepted > 0 {
        for &(actor, origin) in &origins {
            let leg_goal = destinations
                .iter()
                .find(|&&(id, _)| id == actor)
                .map_or(goal, |&(_, at)| at);
            for waypoint in [origin, leg_goal, origin] {
                let _ = scene.sim.execute_command(Command::QueueOrder {
                    actor,
                    order: sim_core::blast::battle::Order::Move,
                    destination: Some(waypoint),
                });
            }
        }
        panel.script.clear();
        panel.clear_ground_modes();
        panel.electric_support_target = false;
        scene.notice = format!("Патруль назначен юнитам: {accepted}");
        true
    } else {
        scene.notice = "Маршрут патруля сюда недоступен".into();
        false
    }
}

/// Enter shares the start and replay buttons, never the live tactical order.
/// Consume it even during drilling: the general range handles Enter as reload.
fn expedition_shortcut(
    keys: &mut ButtonInput<KeyCode>,
    phase: sim_core::blast::battle::Phase,
    busy: bool,
) -> Option<Action> {
    use sim_core::blast::battle::Phase;
    let mut replay = false;
    let mut enter = false;
    for code in [KeyCode::KeyR, KeyCode::F5, KeyCode::Enter, KeyCode::NumpadEnter] {
        if keys.just_pressed(code) {
            keys.clear_just_pressed(code);
            match code {
                KeyCode::KeyR | KeyCode::F5 => replay = true,
                _ => enter = true,
            }
        }
    }
    if busy {
        None
    } else if replay {
        Some(Action::BattleReplay)
    } else if enter && phase != Phase::Fighting {
        Some(Action::ExpeditionOrder(expedition::Dispatch::Task))
    } else {
        None
    }
}

// Bevy injects each resource independently into this system.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn actions(
    mut panel: ResMut<Panel>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    snapshot: Res<super::ui_snapshot::UiSnapshot>,
    interactions: Query<(&Action, &Interaction), Changed<Interaction>>,
    windows: Query<&Window>,
    roots: Query<&bevy::ui::RelativeCursorPosition, (Or<(With<PanelRoot>, With<laboratory::Root>, With<HitIsland>)>, Without<LayoutOnly>)>,
    mut scrolls: Query<&mut ScrollPosition, With<DrawerBody>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut gas: ResMut<GasInput>,
    (scale, mut overrides, laboratory, menu, mut mood): (
        Option<ResMut<UiScale>>,
        Option<ResMut<knobs::Overrides>>,
        Option<Res<laboratory::Laboratory>>,
        Option<Res<frontend::Menu>>,
        Option<ResMut<render::world_light::Mood>>,
    ),
    (pilot, catalog, rail_planner, mut mouse, cameras, mining, geo): (
        Option<Res<pilot::Pilot>>,
        Option<Res<construction::Catalog>>,
        Option<Res<super::rail::RailPlanner>>,
        Option<ResMut<ButtonInput<MouseButton>>>,
        Query<(&Camera, &GlobalTransform), With<GasCamera>>,
        Option<Res<mining_regions::ToolState>>,
        Option<Res<geo_scan::GeoScanState>>,
    ),
) {
    let navigation = menu.as_ref().and_then(|m| m.panel_command());
    if menu.as_ref().is_some_and(|m| m.shown()) && navigation.is_none() {
        return;
    }
    if laboratory.as_ref().is_some_and(|l| l.active()) {
        panel.blocked = roots.iter().any(|r| r.cursor_over());
        return;
    }
    let default_overrides = knobs::Overrides::default();
    let (win_size, factor) = windows.single().map_or((Vec2::new(1920.0, 1080.0), 1.0), |w| {
        let s = Vec2::new(w.width(), w.height());
        (s, hud::scale(s))
    });
    let logical_width = win_size.x / factor.max(0.01);
    if let Some(mut scale) = scale {
        scale.0 = factor;
    }
    // The cursor over any panel — the main one or the settings — keeps
    // its clicks off the map (P-24): a nudge of a knob fired the gun.
    panel.blocked = roots.iter().any(|r| r.cursor_over());
    if let Some(id) = scene.sim.attack {
        if edit.selected.is_none() {
            edit.selected = Some(Selection::Unit(id));
        }
    }
    let additive_selection = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);

    if let Some((generation,id)) = panel.colony_aim {
        if !panel.ground_move
            || generation != scene.generation
            || colony::guide::selected(&scene,&edit) != Some(id)
            || pilot.as_ref().is_some_and(|p| p.active())
            || overrides.as_ref().is_some_and(|o| o.open)
            || rail_planner.as_ref().is_some_and(|r| r.active)
            || catalog.as_ref().is_some_and(|c| c.placing())
        {
            panel.ground_move = false;
            panel.colony_aim = None;
        }
    }
    // Handle armed MoveOrder / Patrol map target selection before world selection consumes LMB.
    if !edit.editing && (panel.ground_move || panel.ground_patrol) {
        if keys.just_pressed(KeyCode::Escape) {
            panel.clear_ground_modes();
            keys.clear_just_pressed(KeyCode::Escape);
        } else if !panel.blocked {
            let lmb = mouse.as_ref().is_some_and(|m| m.just_pressed(MouseButton::Left));
            let rmb = mouse.as_ref().is_some_and(|m| m.just_pressed(MouseButton::Right));
            if panel.ground_move && rmb && panel.colony_aim.is_none() {
                // RMB already executes ordinary move in workbench::input; disarm ground_move cleanly.
                panel.ground_move = false;
            } else if lmb || ((panel.ground_patrol || panel.colony_aim.is_some()) && rmb) {
                if let (Some(cursor), Ok((camera, gt))) =
                    (windows.single().ok().and_then(|w| w.cursor_position()), cameras.single())
                {
                    if let Ok(ray) = camera.viewport_to_world(gt, cursor) {
                        if let Some((hit, _)) = workbench::pick(&scene.sim, ray) {
                            let goal = [hit[0], hit[2]];
                            if let Some((_,id)) = panel.colony_aim {
                                panel.clear_ground_modes();
                                workbench::issue_colony_direction(&mut scene, &[id], goal);
                            } else if panel.ground_patrol && scene.sim.battle_mode() {
                                let _ = issue_battle_patrol_order(&mut scene, &edit, &mut panel, goal);
                            } else {
                                let _ = workbench::issue_minimap_move_order(
                                    &mut scene,
                                    &edit,
                                    Some(&mut panel),
                                    goal,
                                    additive_selection,
                                );
                                panel.ground_move = false;
                            }
                            edit.drag_start = None;
                            edit.drag_current = None;
                            if let Some(ref mut m) = mouse {
                                if lmb {
                                    m.reset(MouseButton::Left);
                                }
                                if rmb {
                                    m.reset(MouseButton::Right);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Combat command matrix hotkeys: M (Move), T/F (Attack), S (Stop), P (Patrol), D/A (Fire-at-will), I (More).
    let mut hotkey_actions: Vec<Action> = Vec::new();
    let rail_planning = rail_planner.as_ref().is_some_and(|r| r.active);
    if !rail_planning && scene.sim.expedition().is_some() {
        let busy = navigation.is_some() || panel.battle_launch || edit.pending.is_some()
            || interactions.iter().any(|(_, i)| *i == Interaction::Pressed);
        hotkey_actions.extend(expedition_shortcut(&mut keys, scene.sim.battle.phase, busy));
    }
    let command_keys = !rail_planning
        && command_keys_enabled(scene.sim.battle_mode(), &edit, pilot.as_deref(), overrides.as_deref(), catalog.as_deref());
    let catalog_open = catalog.as_ref().is_some_and(|c| !c.is_hidden());
    let ctrl_or_alt = keys.pressed(KeyCode::ControlLeft)
        || keys.pressed(KeyCode::ControlRight)
        || keys.pressed(KeyCode::AltLeft)
        || keys.pressed(KeyCode::AltRight);
    if command_keys && !ctrl_or_alt {
        for (code, act) in [
            (KeyCode::KeyM, Action::MoveOrder),
            (KeyCode::KeyT, Action::Fire),
            (KeyCode::KeyF, Action::Fire),
            (KeyCode::KeyS, Action::Stop),
            (KeyCode::KeyP, Action::Patrol),
            (KeyCode::KeyD, Action::AutoAttack),
            (KeyCode::KeyA, Action::AutoAttack),
            (KeyCode::KeyI, Action::Drawer(5)),
        ] {
            if command_key_available(code, catalog_open) && keys.just_pressed(code) {
                keys.clear_just_pressed(code);
                hotkey_actions.push(act);
            }
        }
    }

    let mut key = |k: KeyCode, p: &mut Panel| {
        keys.press(k);
        p.keys.push(k);
    };
    for action in interactions
        .iter()
        .filter(|(_, i)| **i == Interaction::Pressed)
        .map(|(a, _)| *a)
        .chain(hotkey_actions)
        .chain(navigation)
    {
        if matches!(action, Action::DrawerTab(id) if panel.drawer == id) { continue; }
        scene.notice.clear();
        let action = if scene.sim.expedition().is_some() {
            match action {
                Action::FreePlacement | Action::FreeControl | Action::Edit => {
                    scene.notice = "Состав экспедиции фиксирован. Для расстановки откройте полигон.".into();
                    continue;
                }
                Action::CrawlerMode(CrawlerMode::Drill | CrawlerMode::Reclaim)
                | Action::MiningRegionTool | Action::CrawlerUnload => {
                    scene.notice = "В миссии доступна только отмеченная скважина. Бурение запускается на панели «Янтарь».".into();
                    continue;
                }
                Action::Reset => Action::BattleReplay,
                Action::ExpeditionOrder(expedition::Dispatch::Task)
                    if expedition::finished(&scene.sim) => Action::BattleReplay,
                _ => action,
            }
        } else { action };
        let growth = if colony::guide::combat_only(action)
            || matches!(action, Action::MoveOrder | Action::Stop)
        {
            colony::guide::command_base(
                &scene, &edit, &panel, mining.as_deref(), geo.as_deref(), catalog.as_deref(), rail_planning,
            )
        } else {
            None
        };
        if growth.is_some() && colony::guide::combat_only(action) {
            // Auto and Ground would overwrite the Base's real Rally order.
            scene.notice = "Для боя выберите технику · M направить рост".into();
            continue;
        }
        if scene.sim.battle_mode()
            && scene.sim.battle.phase == sim_core::blast::battle::Phase::Setup
            && matches!(
                action,
                Action::Fire | Action::AutoAttack | Action::NuclearLaunch
            )
        {
            scene.notice = "В свободном управлении доступны движение и остановка. Для стрельбы нажмите «Начать бой».".into();
            continue;
        }
        if !matches!(
            action,
            Action::Drawer(_) | Action::DrawerTab(_)
                | Action::Ranges
                | Action::ProjectileMarkers
                | Action::Settings
                | Action::SelectUnit(_)
                | Action::SelectKind(_)
                | Action::ToggleRosterGrouping
                | Action::MoveOrder
                | Action::CrawlerMode(_)
                | Action::MiningRegionTool
                | Action::CrawlerUnload
                | Action::SelectAllOwn
                | Action::RosterPage(_)
                | Action::NextOwn
                | Action::Scenario(_)
                | Action::ScenarioMenu
                | Action::Pause
                | Action::FreePlacement
                | Action::CycleMood
                | Action::Orbit(_)
                | Action::Pitch(_)
                | Action::Zoom(_)
                | Action::Pan(..)
                | Action::Overview
                | Action::WholeMap
                | Action::Own
                | Action::FirstPerson
                | Action::Laboratory
                | Action::Target
                | Action::ToggleBriefing
                | Action::MissionTarget
                | Action::MissionParticipants
        ) {
            panel.scenario_run = None;
        }
        if matches!(
            action,
            Action::BattleWorld
                | Action::BattleWorldAuto
                | Action::Expedition
                | Action::Trial(_)
                | Action::BattleCommanders
                | Action::BattleCommandersAuto
                | Action::SandboxMap
                | Action::BattlePreset
                | Action::FreeRange
                | Action::Skirmish(_)
                | Action::RangeMode
                | Action::Scenario(_)
        ) {
            panel.briefing.clear();
            panel.briefing_expanded = false;
            panel.mission = None;
            panel.battle_launch = false;
            panel.battle_auto = false;
        }
        if matches!(
            action,
            Action::FreeRange
                | Action::FreeControl
                | Action::BattleStart
                | Action::BattleReplay
                | Action::Expedition
                | Action::Trial(_)
                | Action::BattleWorld
                | Action::BattleWorldAuto
                | Action::BattleCommanders
                | Action::BattleCommandersAuto
                | Action::SandboxMap
                | Action::BattlePreset
                | Action::RangeMode
                | Action::Skirmish(_)
                | Action::Scenario(_)
        ) {
            panel.free_launch = false;
            panel.sandbox_placement = false;
            panel.free_placement = false;
            panel.crawler_charges = None;
            panel.script.clear();
        }
        match action {
            Action::BattleWorld
            | Action::BattleWorldAuto
            | Action::Expedition
            | Action::Trial(_)
            | Action::BattleCommanders
            | Action::BattleCommandersAuto
            | Action::BattlePreset
            | Action::Skirmish(_) => panel.sandbox = false,
            Action::RangeMode
            | Action::FreeRange
            | Action::FreeControl
            | Action::SandboxMap
            | Action::Scenario(_) => {
                panel.sandbox = true
            }
            _ => {}
        }
        if action == Action::Edit && !construction::editing_allowed(&scene.sim, Some(&panel)) {
            scene.notice = "В бою строительство доступно инженерам и заводам".into();
            continue;
        }
        match action {
            Action::Laboratory => {}
            Action::Drawer(id) | Action::DrawerTab(id) => {
                panel.drawer = if matches!(action, Action::Drawer(_)) && panel.drawer == id { 0 } else { id };
                if panel.drawer != 0 {
                    if logical_width < 2200.0 {
                        if let Some(ref mut o) = overrides {
                            o.open = false;
                        }
                    }
                    for mut scroll in &mut scrolls {
                        scroll.y = 0.0;
                    }
                }
            }
            Action::Ranges => panel.ranges = !panel.ranges,
            Action::ProjectileMarkers => panel.projectile_markers = !panel.projectile_markers,
            Action::SelectUnit(id) => {
                if scene.sim.battle_mode()
                    && scene.sim.allied(id)
                    && scene.sim.units.get(id).is_some_and(|u| u.status.alive)
                {
                    edit.select_battle_unit(&scene.sim, id, additive_selection);
                }
            }
            Action::SelectKind(kind) => {
                if scene.sim.battle_mode() {
                    let ids: Vec<_> = scene
                        .sim
                        .units
                        .iter()
                        .enumerate()
                        .filter(|(i, u)| scene.sim.allied(*i) && u.status.alive && u.kind == kind)
                        .map(|(i, _)| i)
                        .collect();
                    if !ids.is_empty() {
                        edit.select_battle_group(&scene.sim, &ids, additive_selection);
                    }
                }
            }
            Action::SelectAllOwn => {
                if scene.sim.battle_mode() {
                    let ids: Vec<_> = scene
                        .sim
                        .units
                        .iter()
                        .enumerate()
                        .filter(|(i, u)| scene.sim.allied(*i) && u.status.alive)
                        .map(|(i, _)| i)
                        .collect();
                    edit.select_battle_group(&scene.sim, &ids, false);
                }
            }
            Action::ToggleRosterGrouping => {
                let page_size = hud::roster_page_size(logical_width);
                let count = scene
                    .sim
                    .units
                    .iter()
                    .enumerate()
                    .filter(|(i, u)| scene.sim.allied(*i) && u.status.alive)
                    .count();
                let currently_grouped = panel.is_roster_grouped(count, page_size);
                panel.roster_grouped = Some(!currently_grouped);
                panel.roster_page = 0;
            }
            Action::RosterPage(delta) => {
                let page_size = windows.single().map_or(hud::ROSTER_PAGE_SIZE, |window| {
                    hud::roster_page_size(window.width() / hud::scale(window.size()).max(0.01))
                });
                let mut distinct_kinds: Vec<RangeUnitKind> = Vec::new();
                let mut count = 0usize;
                for (i, u) in scene.sim.units.iter().enumerate() {
                    if scene.sim.allied(i) && u.status.alive {
                        count += 1;
                        if !distinct_kinds.contains(&u.kind) {
                            distinct_kinds.push(u.kind);
                        }
                    }
                }
                let kind_pages = distinct_kinds.len().div_ceil(page_size).max(1);
                let unit_pages = count.div_ceil(page_size).max(1);
                let pages = if panel.roster_grouped == Some(true) {
                    kind_pages
                } else if panel.roster_grouped == Some(false) {
                    unit_pages
                } else if kind_pages > 1 {
                    kind_pages
                } else {
                    if unit_pages > 1 {
                        panel.roster_grouped = Some(false);
                    }
                    unit_pages
                };
                panel.roster_page =
                    (panel.roster_page as i32 + delta).rem_euclid(pages as i32) as usize;
            }
            Action::BattleWeapon(weapon) => {
                let ids = edit.battle_selected_ids(&scene.sim);
                let mut changed = false;
                for id in ids {
                    changed |= scene
                        .sim
                        .execute_command(Command::SetBattleWeapon { actor: id, weapon })
                        .accepted();
                }
                if !changed {
                    scene.notice = "Выберите свой действующий танк".into();
                }
            }
            // Authored missions use stock charges even after a custom sandbox.
            Action::Expedition | Action::Trial(_) => {
                let config = super::config(false, false);
                let result = match action {
                    Action::Trial(trial) => edit.trial(trial, config),
                    _ => edit.expedition(config).map(|()| expedition::TITLE),
                };
                match result {
                    Ok(title) => {
                        if let Action::Trial(trial) = action {
                            scene.layout_file = Some(super::LayoutSource::Trial(trial));
                        }
                        panel.battle_name = title.into();
                        panel.battle_launch = true;
                        panel.drawer = 0;
                        panel.pending = None;
                        panel.drive = true;
                        panel.demo = false;
                        panel.clear_ground_modes();
                        panel.roster_grouped = None;
                        panel.roster_page = 0;
                        panel.crawler_mode = CrawlerMode::Move;
                        panel.construction_kind = None;
                        scene.repeat = false;
                        scene.view = 1;
                    }
                    Err(e) => scene.notice = e,
                }
            }
            Action::ExpeditionOrder(order) => expedition::dispatch(order, &mut scene, &mut edit, &mut panel),
            Action::Skirmish(id) => match edit.skirmish(id, scene.sim.config.clone()) {
                Ok(briefing) => {
                    panel.battle_name = edit.sector().map_or_else(String::new, |z| z.name.clone());
                    panel.briefing = briefing;
                    panel.mission = modding::range_skirmish::stock(id as usize)
                        .ok()
                        .and_then(|s| s.mission)
                        .map(MissionRun::new);
                    panel.script = modding::range_skirmish::stock(id as usize)
                        .map_or_else(|_| Vec::new(), |preset| preset.script);
                    // The editor adds subsoil below the authored ground. Its
                    // layout is translated by commit; scripted 3D orders must
                    // follow the same translation instead of drilling below it.
                    let dy = edit
                        .layout
                        .as_ref()
                        .map_or(0, |l| l.ground_level - sim_core::blast::FLOOR);
                    for order in &mut panel.script {
                        use modding::range_skirmish::ScriptedOrder;
                        if let ScriptedOrder::Dig(p) | ScriptedOrder::Reclaim(p) = &mut order.order
                        {
                            p[1] = p[1].saturating_add(dy);
                        }
                    }
                    panel.battle_launch = true;
                    panel.drawer = 0;
                    panel.pending = None;
                    panel.drive = true;
                    panel.demo = false;
                    panel.clear_ground_modes();
                    panel.roster_grouped = None;
                    panel.construction_kind = None;
                    if id == 23 {
                        panel.crawler_mode = CrawlerMode::Reclaim;
                        scene.notice = "Краулер: выберите машину ЛКМ, затем ПКМ по обломку для сбора, по породе для бурения или по земле для движения. Ручной приказ отключает авторежим.".into();
                    }
                    scene.repeat = false;
                    scene.view = 1;
                }
                Err(e) => scene.notice = e,
            },
            Action::BattleWorld | Action::BattleWorldAuto | Action::BattleCommanders | Action::BattleCommandersAuto => {
                let commanders = matches!(action, Action::BattleCommanders | Action::BattleCommandersAuto);
                let automatic = matches!(action, Action::BattleWorldAuto | Action::BattleCommandersAuto);
                let result = if commanders {
                    if navigation == Some(action) {
                        edit.commander_battle_with_setup(scene.sim.config.clone(), menu.as_ref().map_or_else(Default::default, |m| m.battle_setup()), true)
                    } else { edit.commander_battle(scene.sim.config.clone()) }
                } else { edit.battle_world(scene.sim.config.clone()) };
                match result {
                    Ok(briefing) => {
                        if !commanders && navigation != Some(action) {
                            if let Some((_, layout)) = &mut edit.pending { layout.endless_battle = true; }
                            if let Some(layout) = &mut edit.layout { layout.endless_battle = true; }
                        }
                        panel.battle_name = if commanders && automatic {
                            "Командиры · ИИ × ИИ".into()
                        } else if commanders {
                            "Бой командиров".into()
                        } else if automatic {
                            "Война за базы · ИИ × ИИ".into()
                        } else {
                            "Война за базы".into()
                        };
                        panel.battle_auto = automatic;
                        panel.briefing = briefing;
                        panel.battle_launch = true;
                        panel.drawer = 0;
                        panel.pending = None;
                        panel.drive = true;
                        scene.view = 1;
                        scene.repeat = false;
                        panel.demo = false;
                        panel.clear_ground_modes();
                        panel.roster_grouped = None;
                    }
                    Err(e) => scene.notice = e,
                }
            }
            Action::SandboxMap => {
                let setup = menu.as_ref().map_or_else(Default::default, |m| m.battle_setup());
                match edit.sandbox_map(scene.sim.config.clone(), setup) {
                    Ok(briefing) => {
                        panel.battle_name = format!("Песочница · {}", setup.field().name);
                        panel.briefing = briefing;
                        panel.free_launch = true;
                        panel.sandbox_placement = true;
                        panel.free_placement = true;
                        panel.drawer = 0;
                        panel.pending = None;
                        panel.drive = true;
                        scene.view = 1;
                        scene.repeat = false;
                        panel.demo = false;
                        panel.clear_ground_modes();
                        panel.roster_grouped = None;
                    }
                    Err(e) => scene.notice = e,
                }
            }
            Action::CycleMood => {
                if let Some(m) = mood.as_deref_mut() {
                    *m = frontend::step_mood(*m, true);
                    scene.notice = format!("Освещение: {}", frontend::mood_label(*m));
                }
            }
            Action::BattlePreset | Action::FreeRange => {
                match edit.battle_preset(scene.sim.config.clone()) {
                    Ok(()) => {
                        if let Some((_, layout)) = &mut edit.pending { layout.endless_battle = true; }
                        if let Some(layout) = &mut edit.layout { layout.endless_battle = true; }
                        panel.free_launch = action == Action::FreeRange;
                        panel.battle_name = if panel.free_launch {
                            "Свободный полигон"
                        } else {
                            "Бой 2×2 / расстановка"
                        }
                        .into();
                        panel.drawer = 0;
                        panel.pending = None;
                        scene.view = 1;
                        scene.repeat = false;
                        panel.demo = false;
                        panel.clear_ground_modes();
                        panel.roster_grouped = None;
                    }
                    Err(e) => scene.notice = e,
                }
            }
            Action::RangeMode => match edit.range_mode(scene.sim.config.clone()) {
                Ok(()) => {
                    panel.battle_name.clear();
                    panel.battle_launch = false;
                    panel.battle_auto = false;
                    panel.roster_page = 0;
                    panel.roster_grouped = None;
                    panel.drawer = 0;
                    panel.pending = None;
                    panel.drive = true;
                    panel.demo = false;
                    panel.clear_ground_modes();
                    panel.pending = None;
                    scene.repeat = false;
                    scene.paused = false;
                }
                Err(e) => scene.notice = e,
            },
            Action::FreeControl => enter_free_control(&mut panel, &mut scene, &mut edit),
            Action::BattleStart => match scene
                .sim
                .execute_battle_lifecycle(BattleLifecycle::StartBattle)
            {
                Ok(_) => {
                    if let Some(mission) = &mut panel.mission {
                        let generation = scene.generation;
                        mission.begin(&mut scene.sim, generation);
                    } else {
                        panel.briefing.clear();
                    }
                    panel.drawer = 0;
                    edit.editing = false;
                    scene.paused = false;
                    panel.drive = true;
                    panel.demo = false;
                    panel.clear_ground_modes();
                    scene.repeat = false;
                    let selected = edit.battle_selected_ids(&scene.sim);
                    edit.controlled = if panel.mission.is_some() {
                        edit.controlled
                            .filter(|id| selected.contains(id))
                            .or_else(|| selected.first().copied())
                            .or_else(|| {
                                scene
                                    .sim
                                    .units
                                    .iter()
                                    .enumerate()
                                    .find(|(i, u)| {
                                        scene.sim.allied(*i)
                                            && u.status.alive
                                            && panel
                                                .mission
                                                .as_ref()
                                                .is_some_and(|m| m.definition.focus == u.kind)
                                    })
                                    .map(|(i, _)| i)
                            })
                    } else {
                        scene
                            .sim
                            .units
                            .iter()
                            .enumerate()
                            .find(|(i, u)| {
                                scene.sim.allied(*i)
                                    && u.status.alive
                                    && u.status.engine
                                    && u.status.weapon
                            })
                            .map(|(i, _)| i)
                    };
                    edit.selected_units = if panel.mission.is_some() && !selected.is_empty() {
                        selected
                    } else {
                        edit.controlled.into_iter().collect()
                    };
                    edit.selected = edit.controlled.map(Selection::Unit);
                }
                Err(e) => scene.notice = e.into(),
            },
            Action::BattleReplay => match edit.replay_battle(scene.sim.config.clone()) {
                Ok(()) => {
                    if scene.sim.expedition().is_some() {
                        scene.view = 1;
                        panel.crawler_mode = CrawlerMode::Move;
                    }
                    panel.battle_launch = true;
                    panel.battle_auto = scene.sim.battle.autonomous;
                    if panel.mission.is_none() {
                        panel.briefing.clear();
                    }
                    panel.drawer = 0;
                    panel.roster_page = 0;
                    panel.clear_ground_modes();
                    panel.pending = None;
                    scene.paused = true;
                    scene.repeat = false;
                }
                Err(e) => scene.notice = e,
            },
            Action::BattleChoose => {
                panel.drawer = 1;
                if logical_width < 2200.0 {
                    if let Some(ref mut o) = overrides {
                        o.open = false;
                    }
                }
                for mut scroll in &mut scrolls {
                    scroll.y = 0.0;
                }
            }
            Action::Side(allied) => {
                if edit.editing {
                    match edit.side(allied, scene.sim.config.clone()) {
                        Ok(()) if panel.battle_name.is_empty() => {
                            panel.battle_name = "Свой бой".into();
                        }
                        Err(e) => scene.notice = e,
                        _ => {}
                    }
                }
            }
            Action::NextOwn => {
                let page_size = windows.single().map_or(hud::ROSTER_PAGE_SIZE, |window| {
                    hud::roster_page_size(window.width())
                });
                let n = scene.sim.units.len();
                let start = edit.controlled.map_or(0, |i| i + 1);
                if n > 0 {
                    edit.controlled = (0..n)
                        .map(|i| (start + i) % n)
                        .find(|&i| scene.sim.allied(i) && scene.sim.units[i].status.alive);
                    edit.selected = edit.controlled.map(Selection::Unit);
                    edit.selected_units = edit.controlled.into_iter().collect();
                    if let Some(id) = edit.controlled {
                        panel.roster_page = scene
                            .sim
                            .units
                            .iter()
                            .enumerate()
                            .filter(|(i, u)| scene.sim.allied(*i) && u.status.alive)
                            .position(|(i, _)| i == id)
                            .unwrap_or(0)
                            / page_size;
                    }
                }
            }
            Action::Play => {
                panel.drive = true;
                panel.clear_ground_modes();
                edit.editing = false;
                scene.sim.control();
                scene.paused = false;
                scene.view = 1;
            }
            Action::Edit => {
                if !edit.editing {
                    key(KeyCode::KeyE, &mut panel);
                }
            }
            Action::StudioNew(bases) => {
                panel.clear_ground_modes();
                panel.drive = false;
                panel.sandbox = true;
                panel.drawer = 4;
                scene.notice = match edit.new_studio(bases, scene.sim.config.clone()) {
                    Ok(()) => {
                        panel.battle_name = if bases { "Карта с базами".into() } else { "Новая равнина".into() };
                        if bases {
                            "Создана карта с двумя базами. ЛКМ — инструмент, отпустите — применить.".into()
                        } else {
                            "Создана равнина. Выберите кисть или генератор.".into()
                        }
                    }
                    Err(error) => format!("Не удалось создать карту: {error}"),
                };
            }
            Action::FreePlacement => {
                if scene.sim.layout.is_some() {
                    if edit.layout.is_none() {
                        edit.layout = scene.sim.layout.clone();
                    }
                    panel.free_placement = !panel.free_placement;
                    panel.construction_kind = None;
                    scene.notice = if panel.free_placement {
                        "Свободная расстановка включена: выберите объект внизу и место на карте.".into()
                    } else {
                        "Свободная расстановка выключена: доступны обычные строительство и производство.".into()
                    };
                } else {
                    scene.notice = "В этой сцене нет карты для расстановки.".into();
                }
            }
            Action::Pause => {
                if !edit.editing {
                    scene.paused = !scene.paused;
                }
            }
            Action::Reset => {
                apply_reset_action(&mut panel, &scene, &mut edit);
            }
            Action::NuclearLaunch => {
                if !scene.sim.battle_mode()
                    || scene.sim.battle.phase != sim_core::blast::battle::Phase::Fighting
                {
                    scene.notice = "Ядерный запуск доступен после начала боя".into();
                    continue;
                }
                let ids: Vec<_> = edit
                    .battle_selected_ids(&scene.sim)
                    .into_iter()
                    .filter(|&id| {
                        scene.sim.units[id].kind == RangeUnitKind::NuclearSilo
                            && scene.sim.units[id].status.weapon
                            && scene
                                .sim
                                .battle_reload_until(id)
                                .is_some_and(|t| t <= scene.sim.tick)
                    })
                    .collect();
                if ids.is_empty() {
                    scene.notice =
                        "Шахта не готова: проверьте выделение, орудие и перезарядку".into();
                    continue;
                }
                edit.selected_units = ids;
                edit.controlled = edit.selected_units.first().copied();
                edit.selected = edit.controlled.map(Selection::Unit);
                edit.editing = false;
                panel.ground_fire = true;
                panel.ground_move = false;
                panel.ground_patrol = false;
                scene.paused = false;
                scene.notice = "Ядерный запуск: укажите точку ЛКМ. «Стоп» отменяет подготовку. Взрыв опасен и для своих.".into();
            }
            Action::MoveOrder => {
                if let Some(id) = growth {
                    if edit.controlled.is_none() {
                        edit.select_battle_unit(&scene.sim, id, false);
                    }
                    colony::guide::toggle(&mut panel, &mut scene, &mut edit, id);
                    continue;
                }
                panel.ground_move = !panel.ground_move;
                panel.ground_fire = false;
                panel.ground_patrol = false;
                panel.electric_support_target = false;
                panel.crawler_mode = CrawlerMode::Move;
                panel.drive = true;
                edit.editing = false;
                scene.sim.control();
                scene.paused = false;
                if panel.ground_move {
                    scene.notice = "Движение: укажите точку на карте ЛКМ или ПКМ".into();
                }
            }
            Action::Fire => {
                scene.sim.set_auto_attack(false);
                panel.ground_fire = !panel.ground_fire;
                panel.ground_move = false;
                panel.ground_patrol = false;
                panel.drive = true;
                edit.editing = false;
                scene.sim.control();
                scene.paused = false;
            }
            Action::AutoAttack => {
                if scene.sim.battle_mode() {
                    let selected = edit.battle_selected_ids(&scene.sim);
                    panel.script.retain(|order| !selected.contains(&order.actor));
                    let all_auto = !selected.is_empty()
                        && selected.iter().all(|&id| {
                            scene.sim.battle.actors.get(id).is_some_and(|a| {
                                a.order == sim_core::blast::battle::Order::Auto
                            })
                        });
                    let next_order = if all_auto {
                        sim_core::blast::battle::Order::Hold
                    } else {
                        sim_core::blast::battle::Order::Auto
                    };
                    for id in selected {
                        scene.sim.battle_order(id, next_order, None);
                    }
                    panel.clear_ground_modes();
                    continue;
                }
                let enabled = !scene.sim.auto_attack;
                scene.sim.set_auto_attack(enabled);
                panel.clear_ground_modes();
                panel.drive = true;
                edit.editing = false;
                scene.paused = false;
            }
            Action::CrawlerUnload => {
                let selected = edit.battle_selected_ids(&scene.sim);
                let mut sent = 0;
                for id in selected {
                    if scene.sim.execute_command(sim_core::blast::battle::commands::Command::UnloadCrawler { actor: id, dock: None }).accepted() {
                        sent += 1;
                    }
                }
                scene.notice = if sent > 0 {
                    format!("На разгрузку отправлено краулеров: {sent}. Площадки отмечены у гребня")
                } else {
                    "Разгрузка невозможна: проверьте груз, живой союзный склад и свободное место".into()
                };
            }
            Action::CrawlerMode(mode) => {
                panel.crawler_mode = mode;
                panel.clear_ground_modes();
                scene.notice = match mode {
                    CrawlerMode::Move => "Движение краулера: укажите точку ПКМ",
                    CrawlerMode::Reclaim => {
                        "Сбор краулером: укажите обломок ПКМ; затем соседние кучи и выгрузка"
                    }
                    CrawlerMode::Drill => "Бурение краулером: укажите точку ПКМ",
                }
                .into();
            }
            Action::MiningRegionTool => {
                panel.mining_region_toggle = true;
                panel.clear_ground_modes();
            }
            Action::UpgradeKil => {
                if let Some(id) = edit.controlled {
                    scene.notice = if scene.sim.upgrade_kil(id) {
                        "Завод улучшен на месте; очередь производства сохранена".into()
                    } else {
                        "Выберите завод Kil уровня T1–T3".into()
                    };
                } else {
                    scene.notice = "Выберите завод Kil уровня T1–T3".into();
                }
            }
            Action::BuildSite(kind) => {
                if !construction::engineer_selected(&scene.sim, &edit) && !panel.sandbox {
                    scene.notice = "Выберите своего строительного дрона".into();
                    continue;
                }
                panel.construction_kind = Some(kind);
                panel.clear_ground_modes();
                scene.notice =
                    "Стройка: укажите свободную землю ПКМ. Дроны сами принесут материал со склада."
                        .into();
            }
            Action::SiteQuota(site, quota) => {
                scene.notice = if scene.sim.set_construction_quota(site, quota) {
                    format!("Площадка {}: назначено дронов {quota}", site + 1)
                } else {
                    "Стройплощадка не найдена".into()
                };
            }
            Action::UpgradeCrawler => {
                if let Some(id) = edit.controlled {
                    scene.notice = if scene.sim.upgrade_crawler_drones(id) {
                        "На краулере размещены четыре строительных дрона".into()
                    } else {
                        "Выберите краулер без апгрейда; нужны ресурсы на четырёх дронов".into()
                    };
                }
            }
            Action::ElectricSupport => {
                if !edit
                    .battle_selected_ids(&scene.sim)
                    .iter()
                    .any(|&id| scene.sim.units[id].kind == RangeUnitKind::LightningTank)
                {
                    scene.notice = "Выберите союзные электротанки".into();
                    continue;
                }
                panel.clear_ground_modes();
                panel.electric_support_target = true;
                scene.notice = "Поддержка: щёлкните ПКМ по союзному электротанку".into();
            }
            Action::Stop => {
                edit.clear_rmb_drag();
                if let Some(id) = growth {
                    panel.script.retain(|order| order.actor != id);
                    panel.electric_support_target = false;
                    colony::guide::clear(&mut panel,&mut scene,id);
                    continue;
                }
                if scene.sim.battle_mode() {
                    let selected = edit.battle_selected_ids(&scene.sim);
                    panel.script.retain(|order| !selected.contains(&order.actor));
                    for id in selected {
                        scene
                            .sim
                            .battle_order(id, sim_core::blast::battle::Order::Hold, None);
                    }
                } else {
                    scene.sim.order_stop();
                }
                panel.clear_ground_modes();
                panel.electric_support_target = false;
            }
            Action::Patrol => {
                if scene.sim.battle_mode() {
                    let has_mobile = edit
                        .battle_selected_ids(&scene.sim)
                        .iter()
                        .any(|&id| scene.sim.units.get(id).is_some_and(|u| !u.kind.emplacement()));
                    if !has_mobile {
                        scene.notice = "Для патруля выберите подвижные юниты".into();
                        continue;
                    }
                    panel.ground_patrol = !panel.ground_patrol;
                    panel.ground_fire = false;
                    panel.ground_move = false;
                    panel.electric_support_target = false;
                    scene.paused = false;
                    if panel.ground_patrol {
                        scene.notice = "Патруль: укажите рубеж на карте ЛКМ или ПКМ".into();
                    }
                } else {
                    scene.sim.toggle_patrols();
                }
            }
            Action::Routes => panel.routes = !panel.routes,
            Action::Chassis(kind) => {
                panel.pending = None;
                if let Some(mut layout) = edit.layout.clone() {
                    layout.gun_kind = kind;
                    let (energy, anni, delivery, siege) = chassis_weapon(kind);
                    let tuning = overrides.as_deref().unwrap_or(&default_overrides);
                    let cfg = chassis_or_effective_config(
                        siege,
                        &scene.sim,
                        energy,
                        anni,
                        scene.power,
                        delivery,
                        tuning,
                    );
                    match edit.commit(layout, cfg) {
                        Ok(()) => {
                            scene.energy = energy;
                            scene.anni = anni;
                            panel.siege = siege;
                            scene.notice = "Шасси сменится со сбросом опыта".into();
                        }
                        Err(e) => scene.notice = e.to_string(),
                    }
                }
            }
            Action::Weapon(e) => {
                let p = panel.pending.map_or(scene.power, |v| v.1);
                panel.pending = Some((e, p));
            }
            Action::Power(p) => {
                let current_w = if panel.siege { 7 } else { weapon_of(&scene) };
                let e = panel.pending.map_or(current_w, |v| v.0);
                panel.pending = Some((e, p));
            }
            Action::Tool(t) => {
                edit.tool = t;
            }
            Action::StudioShape(shape) => edit.studio.shape = shape,
            Action::StudioRadius(radius) => {
                edit.studio.radius = radius;
                scene.notice = format!("Радиус кисти: {:.1} м", radius as f32 / 10.0);
            }
            Action::StudioStrength(strength) => {
                edit.studio.strength = strength;
                scene.notice = format!("Сила кисти: {strength}");
            }
            Action::StudioMaterial(material) => {
                edit.studio.material = material;
                scene.notice = match material {
                    6 => "Материал: скала",
                    7 => "Материал: трава",
                    8 => "Материал: гравий",
                    10 => "Материал: песок",
                    _ => "Материал поверхности",
                }
                .into();
            }
            Action::StudioSeed => {
                edit.studio.seed = edit.studio.seed.wrapping_add(1);
                scene.notice = format!("Сид генерации: {}", edit.studio.seed);
            }
            Action::Delete => {
                if edit.selected.is_some() {
                    key(KeyCode::Delete, &mut panel);
                } else {
                    scene.notice = "Сначала выберите объект для удаления".into();
                }
            }
            Action::Rotate => {
                if edit.editing {
                    edit.rotate = !edit.rotate;
                }
            }
            Action::Undo | Action::Redo => {
                key(KeyCode::ControlLeft, &mut panel);
                key(
                    if action == Action::Undo {
                        KeyCode::KeyZ
                    } else {
                        KeyCode::KeyY
                    },
                    &mut panel,
                );
            }
            Action::AssignRoute => {
                if let (Some(Selection::Unit(id)), Some(mut layout)) =
                    (edit.selected, edit.layout.clone())
                {
                    let sector_route = workbench::sector_patrol(&layout, id);
                    if let Some(c) = &mut layout.course {
                        if c.patrols.iter().any(|p| p.unit == id) {
                            c.patrols.retain(|p| p.unit != id);
                        } else {
                            let stock = RangeLayout::from_ron(include_str!(
                                "../../../../../data/range-cover.ron"
                            ))
                            .expect("stock course");
                            let template = sector_route
                                .or_else(|| {
                                    c.patrols
                                        .iter()
                                        .find(|p| {
                                            layout.units[p.unit].kind == layout.units[id].kind
                                        })
                                        .map(|p| p.points.clone())
                                })
                                .or_else(|| {
                                    stock
                                        .course
                                        .as_ref()
                                        .and_then(|c| {
                                            c.patrols.iter().find(|p| {
                                                stock.units[p.unit].kind == layout.units[id].kind
                                            })
                                        })
                                        .map(|p| p.points.clone())
                                });
                            if let Some(points) = template {
                                c.patrols.push(modding::range::Patrol { unit: id, points });
                            }
                        }
                    }
                    if let Err(e) = edit.commit(
                        layout,
                        chassis_or_effective_config(
                            panel.siege,
                            &scene.sim,
                            scene.energy,
                            scene.anni,
                            scene.power,
                            scene.sim.config.delivery,
                            overrides.as_deref().unwrap_or(&default_overrides),
                        ),
                    ) {
                        scene.notice = e;
                    }
                } else {
                    scene.notice = "Сначала выберите юнит для маршрута".into();
                }
            }
            Action::Save => key(KeyCode::F6, &mut panel),
            Action::Load => {
                let path = if edit.studio.active {
                    "out/map-studio.ron"
                } else {
                    "out/range-layout.ron"
                };
                if !apply_load_action(&mut panel, &mut scene, &mut edit, path) {
                    continue;
                }
            }
            Action::Zone(step) => {
                edit.change_zone(step);
                scene.view = 1;
            }
            Action::RestartHere => {
                match edit.restart_here(chassis_or_effective_config(
                    panel.siege,
                    &scene.sim,
                    scene.energy,
                    scene.anni,
                    scene.power,
                    scene.sim.config.delivery,
                    overrides.as_deref().unwrap_or(&default_overrides),
                )) {
                    Ok(()) => {
                        panel.drive = true;
                        panel.demo = false;
                        panel.clear_ground_modes();
                        scene.repeat = false;
                        scene.view = 1;
                    }
                    Err(e) => scene.notice = e,
                }
            }
            Action::ScenarioMenu => panel.scenarios_open = !panel.scenarios_open,
            Action::Scenario(id) => {
                let stock = RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron"))
                    .and_then(|l| {
                        let level = edit
                            .layout
                            .as_ref()
                            .map_or(l.ground_level, |r| r.ground_level);
                        l.with_ground_level(level)
                    });
                match stock.and_then(|mut layout| {
                    let zone = layout
                        .zones
                        .get(id as usize)
                        .ok_or("Unknown scenario sector")?
                        .clone();
                    let scenario = zone.scenario.clone().ok_or("No scenario in sector")?;
                    let (energy, anni, delivery) = scenario_weapon(scenario.weapon);
                    layout.gun = zone.spawn;
                    layout.target = zone.target;
                    layout.battle = false;
                    if let Some(course) = layout.course.as_mut() {
                        course.patrols.retain(|patrol| {
                            scenario.patrols
                                && layout
                                    .units
                                    .get(patrol.unit)
                                    .is_some_and(|unit| zone.contains([unit.at[0], unit.at[2]], 0))
                        });
                    }
                    let config = knobs::effective_config(
                        energy,
                        anni,
                        scenario.power_milli,
                        delivery,
                        overrides.as_deref().unwrap_or(&default_overrides),
                    );
                    edit.commit(layout, config)?;
                    Ok::<_, String>((scenario, energy, anni))
                }) {
                    Ok((scenario, energy, anni)) => {
                        edit.zone = id as usize;
                        edit.editing = false;
                        edit.selected = None;
                        edit.controlled = None;
                        edit.pan = Vec2::ZERO;
                        edit.zoom = 1.0;
                        edit.orbit = 0.0;
                        edit.pitch = 0.0;
                        panel.scenarios_open = false;
                        panel.drive = false;
                        panel.demo = false;
                        panel.pending = None;
                        panel.siege = false;
                        panel.clear_ground_modes();
                        panel.scenario_run = Some(ScenarioRun::new(
                            id,
                            &scenario,
                            panel.history.get(&id).cloned(),
                        ));
                        scene.energy = energy;
                        scene.anni = anni;
                        scene.power = scenario.power_milli;
                        scene.repeat = false;
                        scene.view = 1;
                        scene.layout_file = Some("data/range-km.ron".into());
                    }
                    Err(e) => scene.notice = e,
                }
            }
            Action::Orbit(delta) => {
                edit.orbit = (edit.orbit + delta).rem_euclid(std::f32::consts::TAU)
            }
            Action::Pitch(delta) => edit.pitch = (edit.pitch + delta).clamp(-0.6, 0.6),
            Action::Overview => {
                scene.view = 1;
                edit.pan = Vec2::ZERO;
                edit.zoom = 1.0;
            }
            Action::WholeMap => {
                scene.view = 6;
                edit.pan = Vec2::ZERO;
                edit.zoom = 1.0;
            }
            Action::FirstPerson => key(KeyCode::KeyV, &mut panel),
            Action::Own => {
                scene.view = if scene.sim.battle_mode() {
                    edit.selected = edit.controlled.map(Selection::Unit);
                    5
                } else {
                    4
                };
                edit.pan = Vec2::ZERO;
                edit.zoom = 1.0;
            }
            Action::Target => {
                scene.view = 5;
                edit.pan = Vec2::ZERO;
                edit.zoom = 1.0;
            }
            Action::ToggleBriefing => panel.briefing_expanded = !panel.briefing_expanded,
            Action::MissionTarget | Action::MissionParticipants => {
                let Some(view) = snapshot
                    .view
                    .as_ref()
                    .filter(|v| v.generation == scene.generation)
                else {
                    continue;
                };
                let Some(mission) = &panel.mission else {
                    continue;
                };
                let point = if action == Action::MissionTarget {
                    mission.focus_point(view)
                } else {
                    let ids = mission.participants(view);
                    if ids.is_empty() {
                        continue;
                    }
                    edit.select_battle_group(&scene.sim, &ids, false);
                    let page_size = windows
                        .single()
                        .map_or(hud::ROSTER_PAGE_SIZE, |w| hud::roster_page_size(w.width()));
                    panel.roster_page = view
                        .units
                        .iter()
                        .enumerate()
                        .filter(|(_, u)| u.allied && u.status.alive)
                        .position(|(id, _)| Some(id) == edit.controlled)
                        .unwrap_or(0)
                        / page_size;
                    edit.controlled
                        .and_then(|id| view.units.get(id))
                        .map(|u| [u.position[0].to_int_trunc(), u.position[2].to_int_trunc()])
                };
                if let Some(point) = point {
                    let centre = edit.sector().map_or(
                        Vec2::new(
                            view.gun.position[0].to_int_trunc() as f32,
                            view.gun.position[2].to_int_trunc() as f32,
                        ),
                        |z| {
                            Vec2::new(
                                (z.min[0] + z.max[0]) as f32 * 0.5,
                                (z.min[1] + z.max[1]) as f32 * 0.5,
                            )
                        },
                    );
                    edit.pan = Vec2::new(point[0] as f32, point[1] as f32) - centre;
                    edit.zoom = 1.0;
                    scene.view = 1;
                    panel.clear_ground_modes();
                }
            }
            Action::Zoom(z) => edit.zoom = (edit.zoom * z).clamp(0.3, 32.0),
            Action::Pan(x, z) => {
                edit.pan_by(Vec2::new(x, z));
            }
            Action::Settings => {
                let will_open = !overrides.as_ref().is_some_and(|o| o.open);
                if will_open && logical_width < 2200.0 {
                    panel.drawer = 0;
                }
            }
            Action::Group(_)
            | Action::Knob(..)
            | Action::EditKnob(_)
            | Action::SaveKnobs
            | Action::LoadKnobs
            | Action::ResetKnobs => {}
        }
    }
    if (edit.editing || scene.sim.ready()) && panel.pending.is_some() {
        let (w, p) = panel.pending.take().unwrap();
        panel.siege = w == 7;
        scene.energy = w == 1 || w == 2;
        let delivery = match w {
            3 => Delivery::Flame,
            4 => Delivery::MachineGun,
            5 => Delivery::Kinetic,
            6 => Delivery::Laser,
            _ => Delivery::Blast,
        };
        scene.anni = w == 2;
        scene.power = p;
        let cfg = chassis_or_effective_config(
            panel.siege,
            &scene.sim,
            scene.energy,
            scene.anni,
            p,
            delivery,
            overrides.as_deref().unwrap_or(&default_overrides),
        );
        scene.sim.execute_command(
            sim_core::blast::battle::commands::Command::ConfigureWeapon { config: cfg },
        );
        let origin = gas.params.origin;
        configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
        gas.params.origin = origin;
    }
}
/// Stable panel IDs: shell 0, energy 1, annihilation 2, flame 3,
/// machine gun 4, solid kinetic shot 5 and thermal laser 6.
pub(super) fn weapon_of(scene: &Scene) -> u8 {
    match scene.sim.config.delivery {
        Delivery::Flame => return 3,
        Delivery::MachineGun => return 4,
        Delivery::Kinetic => return 5,
        Delivery::Laser => return 6,
        Delivery::Blast => {}
    }
    if scene.anni {
        2
    } else if scene.energy {
        1
    } else {
        0
    }
}

/// Shared entry for prepared rosters and the one-click free polygon launch.
fn enter_free_control(panel: &mut Panel, scene: &mut Scene, edit: &mut Workshop) {
    match scene
        .sim
        .execute_battle_lifecycle(BattleLifecycle::FreeControl)
    {
        Ok(_) => {
            panel.drawer = 0;
            edit.editing = false;
            scene.paused = false;
            panel.drive = true;
            panel.demo = false;
            panel.clear_ground_modes();
            panel.battle_launch = false;
            panel.battle_auto = false;
            panel.free_launch = false;
            scene.repeat = false;
            scene.notice = "Свободное управление: ЛКМ — выбор, ПКМ — движение. ИИ и стрельба выключены до начала боя.".into();
            edit.controlled = scene
                .sim
                .units
                .iter()
                .enumerate()
                .find(|(i, u)| scene.sim.allied(*i) && u.status.alive && !u.kind.emplacement())
                .map(|(i, _)| i);
            edit.selected_units = edit.controlled.into_iter().collect();
            edit.selected = edit.controlled.map(Selection::Unit);
        }
        Err(e) => scene.notice = e.into(),
    }
}

/// Resume an authored series only after the previous physical impact has
/// finished. Manual control cancels automation without discarding damage.
fn script_ready(order: &modding::range_skirmish::ScriptOrder, tick: u32, unloaded: u64, hauling: bool) -> bool {
    order.tick <= tick && (!order.after_unload || (unloaded > 0 && !hauling))
}
pub fn scenario_progress(
    mut panel: ResMut<Panel>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    if panel.free_launch && edit.pending.is_none() && scene.sim.battle_mode() {
        let keep_placement = panel.sandbox_placement;
        enter_free_control(&mut panel, &mut scene, &mut edit);
        panel.free_launch = false;
        panel.sandbox_placement = false;
        if keep_placement {
            panel.free_placement = true;
            scene.notice = "Песочница: выберите юнит или постройку внизу, ЛКМ — поставить, ПКМ — переместить, Space — пауза.".into();
        }
        if panel.crawler_charges.is_some() && scene.sim.patrols_running {
            let _ = scene.sim.battle_order(
                0,
                sim_core::blast::battle::Order::Reclaim([314, 17, 282]),
                None,
            );
        }
    }
    if !scene.paused && edit.pending.is_none() && scene.sim.patrols_running {
        if let Some(index) = panel.crawler_charges {
            const CHARGES: [[i32; 3]; 2] = [[368, 21, 292], [464, 21, 376]];
            if index < CHARGES.len() && scene.sim.scenario_charge(CHARGES[index], 20000) {
                panel.crawler_charges = (index + 1 < CHARGES.len()).then_some(index + 1);
            }
        }
    }
    if panel.battle_launch && edit.pending.is_none() && scene.sim.battle_mode() {
        if panel.battle_auto {
            let _ = scene
                .sim
                .execute_battle_lifecycle(BattleLifecycle::Autonomy { enabled: true });
        }
        match scene
            .sim
            .execute_battle_lifecycle(BattleLifecycle::StartBattle)
        {
            Ok(_) => {
                if let Some(mission) = &mut panel.mission {
                    let generation = scene.generation;
                    mission.begin(&mut scene.sim, generation);
                } else {
                    panel.briefing.clear();
                }
                edit.editing = false;
                scene.paused = false;
            }
            Err(e) => scene.notice = e.into(),
        }
        panel.battle_launch = false;
        panel.battle_auto = false;
    }
    if edit.pending.is_none() && scene.sim.battle_mode() {
        while panel
            .script
            .first()
            .is_some_and(|next| script_ready(next, scene.sim.tick, scene.sim.hauled_mass(), scene.sim.hauling(next.actor)))
        {
            let next = panel.script.remove(0);
            let order = match next.order {
                modding::range_skirmish::ScriptedOrder::Attack(target) => {
                    sim_core::blast::battle::Order::Attack(target)
                }
                modding::range_skirmish::ScriptedOrder::Dig(face) => {
                    sim_core::blast::battle::Order::Dig(face)
                }
                modding::range_skirmish::ScriptedOrder::Reclaim(face) => {
                    sim_core::blast::battle::Order::Reclaim(face)
                }
            };
            let _ = scene.sim.battle_order(next.actor, order, None);
        }
    }
    if scene.sim.player
        || scene.sim.battle_mode()
        || [KeyCode::KeyF, KeyCode::KeyR, KeyCode::F5, KeyCode::Enter]
            .iter()
            .any(|key| keys.just_pressed(*key))
    {
        panel.scenario_run = None;
        return;
    }
    if let Some(run) = &mut panel.scenario_run {
        run.progress(&mut scene.sim);
    }
    let finished = panel.scenario_run.as_mut().and_then(|run| {
        if run.completed == run.targets.len() && !run.saved {
            run.saved = true;
            Some((run.id, run.results.clone()))
        } else {
            None
        }
    });
    if let Some((id, results)) = finished {
        panel.history.insert(id, results);
    }
}
pub fn release_keys(mut panel: ResMut<Panel>, mut keys: ResMut<ButtonInput<KeyCode>>) {
    for k in panel.keys.drain(..) {
        keys.reset(k);
    }
}
// Explicit ECS resources and disjoint UI row markers.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn chrome_visible(lab: Res<laboratory::Laboratory>) -> bool {
    !lab.active()
}

pub fn refresh(
    scene: Res<super::ui_snapshot::UiSnapshot>,
    edit: Res<Workshop>,
    panel: Res<Panel>,
    streaming: Option<Res<streaming::Streaming>>,
    windows: Query<&Window>,
    mut rows: Query<
        (
            &mut Node,
            Option<&EditorOnly>,
            Option<&StudioOnly>,
            Option<&RangeOnly>,
            Option<&ScenarioOnly>,
            Option<&hud::DrawerSection>,
            Option<&DrawerWarning>,
        ),
        Or<(
            With<EditorOnly>,
            With<StudioOnly>,
            With<RangeOnly>,
            With<ScenarioOnly>,
            With<hud::DrawerSection>,
            With<DrawerWarning>,
        )>,
    >,
    mut buttons: Query<(
        &Action,
        &Interaction,
        &mut BackgroundColor,
        Option<&mut BorderColor>,
        Option<&theme::Style>,
        Has<hud::FixedCommand>,
    )>,
    mut text: Query<&mut Text, (With<Readout>, Without<SectorLabel>)>,
    mut sectors: Query<&mut Text, (With<SectorLabel>, Without<Readout>)>,
) {
    let Some(view) = &scene.view else { return };
    for mut t in &mut sectors {
        let sector = if edit.studio.active {
            format!(
                "MAP STUDIO · R {} · СИЛА {} · SEED {}",
                edit.studio.radius, edit.studio.strength, edit.studio.seed
            )
        } else {
            edit.sector().map_or_else(
                || "Испытательная площадка".into(),
                |z| {
                    format!(
                        "{} / {} · {}",
                        edit.zone + 1,
                        edit.layout.as_ref().unwrap().zones.len(),
                        z.name
                    )
                },
            )
        };
        let next = if view.battle && panel.drawer == 1 {
            let name = if panel.battle_name.is_empty() {
                "Текущий бой"
            } else {
                &panel.battle_name
            };
            format!("Сейчас: {name}")
        } else if panel.drawer == 1 {
            "Выберите сценарий боя".into()
        } else {
            sector
        };
        if **t != next {
            **t = next;
        }
    }
    for (mut n, editor, studio, range, scenario, section, warning) in &mut rows {
        let next = if (editor.is_none() || (edit.editing && edit.studio.active == studio.is_some()))
            && (range.is_none() || !view.battle)
            && (scenario.is_none() || panel.scenarios_open)
            && section.is_none_or(|s| s.0 == panel.drawer)
            && (warning.is_none() || (view.battle && panel.drawer == 1))
        {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != next {
            n.display = next;
        }
    }
    let page_size = windows.single().map_or(hud::ROSTER_PAGE_SIZE, |w| {
        hud::roster_page_size(w.width() / hud::scale(w.size()).max(0.01))
    });
    let roster_grouped = panel.is_roster_grouped(view.counts[0], page_size);
    let selected_ids = view.selected_allies(edit.controlled, &edit.selected_units);
    let weapons: Vec<_> = selected_ids
        .iter()
        .filter(|&&id| {
            view.units
                .get(id)
                .is_some_and(|u| matches!(u.kind, RangeUnitKind::Tank | RangeUnitKind::Artillery))
        })
        .filter_map(|&id| view.units.get(id).and_then(|u| u.loadout))
        .collect();
    let group_weapon = weapons
        .first()
        .copied()
        .filter(|weapon| weapons.iter().all(|other| other == weapon));
    for (a, interaction, mut color, border, style, fixed_cmd) in &mut buttons {
        let active = match *a {
            Action::Drawer(id) | Action::DrawerTab(id) => id != 0 && panel.drawer == id,
            Action::Ranges => panel.ranges,
            Action::ProjectileMarkers => panel.projectile_markers,
            Action::SelectUnit(id) => {
                if edit.selected_units.is_empty() {
                    edit.controlled == Some(id)
                } else {
                    edit.selected_units.contains(&id)
                }
            }
            Action::SelectKind(kind) => view.units.iter().enumerate().any(|(i, u)| {
                u.allied && u.status.alive && u.kind == kind && selected_ids.contains(&i)
            }),
            Action::SelectAllOwn => {
                let selected = selected_ids.len();
                selected > 0 && selected == view.counts[0]
            }
            Action::ToggleRosterGrouping => view.battle && roster_grouped,
            Action::BattleWeapon(w) => group_weapon == Some(w),
            Action::Side(own) => edit.allied == own,
            Action::BattleStart => {
                view.phase == sim_core::blast::battle::Phase::Fighting && view.battle
            }
            Action::Play => !edit.editing,
            Action::Edit => edit.editing,
            Action::StudioShape(shape) => edit.studio.active && edit.studio.shape == shape,
            Action::StudioRadius(radius) => edit.studio.active && edit.studio.radius == radius,
            Action::StudioStrength(strength) => {
                edit.studio.active && edit.studio.strength == strength
            }
            Action::StudioMaterial(material) => {
                edit.studio.active && edit.studio.material == material
            }
            Action::FreePlacement => panel.free_placement,
            Action::Pause => scene.paused,
            Action::MoveOrder => panel.ground_move,
            Action::Fire | Action::NuclearLaunch => panel.ground_fire,
            Action::CrawlerMode(mode) => panel.crawler_mode == mode,
            Action::ElectricSupport => panel.electric_support_target,
            Action::AutoAttack => {
                if view.battle {
                    !selected_ids.is_empty()
                        && selected_ids.iter().all(|&i| {
                            view.units
                                .get(i)
                                .is_some_and(|a| a.order == Some(sim_core::blast::battle::Order::Auto))
                        })
                } else {
                    view.auto_attack
                }
            }
            Action::Chassis(k) => k == view.gun.kind,
            Action::Weapon(w) => w == panel.pending.map_or(scene.weapon, |v| v.0),
            Action::Power(p) => p == panel.pending.map_or(scene.power, |v| v.1),
            Action::Tool(t) => edit.tool == t,
            Action::Patrol => {
                if view.battle {
                    panel.ground_patrol
                } else {
                    view.patrols_running
                }
            }
            Action::Routes => panel.routes,
            Action::ScenarioMenu => panel.scenarios_open,
            _ => false,
        };
        let style = style.copied().unwrap_or(theme::Style::Pixel);
        let rail_only_active = fixed_cmd
            || matches!(
                *a,
                Action::AutoAttack
                    | Action::MoveOrder
                    | Action::ToggleRosterGrouping
                    | Action::RosterPage(_)
                    | Action::SelectAllOwn
                    | Action::Stop
                    | Action::Pause
            );
        let frameless_tile = matches!(*a, Action::SelectUnit(_) | Action::SelectKind(_))
            || (*a == Action::Drawer(6));
        let next_bg = if rail_only_active {
            if *interaction == Interaction::None {
                Color::NONE
            } else {
                style.button(*interaction, false)
            }
        } else if frameless_tile && !active && *interaction == Interaction::None {
            Color::NONE
        } else if matches!(*a, Action::Drawer(_) | Action::DrawerTab(_)) && !active && *interaction == Interaction::None {
            Color::NONE
        } else {
            style.button(*interaction, active)
        };
        if color.0 != next_bg {
            color.0 = next_bg;
        }
        if let Some(mut border) = border {
            let next_border = BorderColor::all(if rail_only_active && active {
                theme::CYAN
            } else {
                style.interactive_border(*interaction, active)
            });
            if *border != next_border {
                *border = next_border;
            }
        }
    }
    if panel.drawer != 5 || text.is_empty() {
        return;
    }
    let Some(inspection) = scene
        .inspection
        .as_ref()
        .filter(|d| d.generation == view.generation && d.tick == view.tick)
    else {
        // Never show a previous generation's details while a new one is pending.
        for mut t in &mut text {
            t.0.clear();
        }
        return;
    };
    let instructions = if edit.editing {
        "ЛКМ — поставить / выбрать\nПКМ — переместить выбранное"
    } else if panel.ground_fire {
        "ЛКМ — указать точку удара\nСтоп — отменить подготовку"
    } else if view.battle && view.phase == sim_core::blast::battle::Phase::Setup {
        "ЛКМ / рамка — выбрать своих\nПКМ — движение группы\nСтрельба и ИИ — после «Начать бой»"
    } else if view.battle {
        "ЛКМ — выбрать своего · рамка — отряд
Shift+ЛКМ — добавить / убрать
ПКМ — движение / атака всей группы"
    } else if view.auto_attack {
        "Автоатака — мишени в радиусе\nПКМ — ехать и продолжать стрельбу"
    } else {
        "ПКМ по земле — ехать\nПКМ по юниту — атаковать\nЛКМ — осмотреть мишень"
    };
    let selected = view.attack.or_else(|| match edit.selected {
        Some(Selection::Unit(i)) => Some(i),
        _ => None,
    });
    let mut target = selected
        .and_then(|i| {
            view.units.get(i).map(|u| {
                format!(
                    "Мишень {} · {}\nЯдро {}% · двигатель {}\nХодовая {} · орудие {}",
                    i + 1,
                    if u.status.alive {
                        "активна"
                    } else {
                        "уничтожена"
                    },
                    u.integrity.core.mul(fx::Fx::from_int(100)).to_int_trunc(),
                    if u.status.engine {
                        format!(
                            "{}%",
                            u.integrity.engine.mul(fx::Fx::from_int(100)).to_int_trunc()
                        )
                    } else {
                        "отказ".into()
                    },
                    if u.status.alive && u.integrity.drive > fx::Fx::ZERO {
                        format!(
                            "{}%",
                            u.integrity.drive.mul(fx::Fx::from_int(100)).to_int_trunc()
                        )
                    } else {
                        "обездвижена".into()
                    },
                    if u.status.weapon {
                        "готово"
                    } else {
                        "отказ"
                    },
                )
            })
        })
        .unwrap_or_else(|| {
            if view.battle {
                return String::new();
            }
            let laps: Vec<_> = view
                .units
                .iter()
                .filter_map(|u| u.patrol_laps.map(|laps| laps.to_string()))
                .collect();
            format!("Круги мишеней: {}", laps.join(" / "))
        });
    if view.battle {
        let [own, enemy] = view.counts;
        let phase = match view.phase {
            sim_core::blast::battle::Phase::Setup if !edit.editing => {
                "СВОБОДНОЕ УПРАВЛЕНИЕ · бой не запущен"
            }
            sim_core::blast::battle::Phase::Setup => "Расстановка · можно управлять без боя",
            sim_core::blast::battle::Phase::Fighting if view.autonomous => "БОЙ · ИИ × ИИ",
            sim_core::blast::battle::Phase::Fighting => "БОЙ",
            sim_core::blast::battle::Phase::Victory => "ПОБЕДА",
            sim_core::blast::battle::Phase::Defeat => "ПОРАЖЕНИЕ",
            sim_core::blast::battle::Phase::Draw => "НИЧЬЯ",
        };
        let controlled = edit
            .controlled
            .map_or_else(|| "не выбран".into(), |i| format!("№{}", i + 1));
        let reach = selected
            .and_then(|i| view.units.get(i))
            .map(|_u| {
                let units = selected
                    .and_then(|i| view.units.get(i).and_then(|u| u.attack_range))
                    .unwrap_or(0);
                format!("{} м", units / 10)
            })
            .unwrap_or_else(|| "выберите юнита".into());
        target = format!(
            "{phase}
Свои: {own} · Враги: {enemy}
Выделено: {} · ведущий: {controlled}
Танки — выбор боеприпаса · Шагоходы — два пулемёта
Дальность выбранного: {reach}
{target}",
            view.selected_allies(edit.controlled, &edit.selected_units)
                .len()
        );
    }
    let capacity = inspection.shield_capacity;
    if let Some(Selection::Shield(i)) = edit.selected {
        if let Some(s) = inspection.shields.get(i) {
            target = format!(
                "Щит {} · радиус {} · заряд {}%{}",
                i + 1,
                s.radius,
                s.charge * 100 / capacity,
                if s.down > 0 {
                    " · перегружен"
                } else {
                    ""
                }
            );
        }
    }
    let shields = if inspection.shields.is_empty() || view.battle {
        String::new()
    } else {
        let list: Vec<String> = inspection
            .shields
            .iter()
            .map(|s| {
                if s.down > 0 {
                    format!(
                        "перегружен {:.1} с",
                        s.down as f32 / sim_core::TICKS_PER_SECOND as f32
                    )
                } else {
                    format!("{}%", s.charge * 100 / capacity)
                }
            })
            .collect();
        format!("\nЩиты: {}", list.join(" · "))
    };
    let state = if edit.editing {
        "РАССТАНОВКА"
    } else if scene.paused {
        "ПАУЗА"
    } else {
        "РЕАЛЬНОЕ ВРЕМЯ · 1×"
    };
    let weapon_hint = if view.battle {
        String::new()
    } else {
        match view.delivery {
            Delivery::Flame => format!(
                "Огнемёт · дальность {} м",
                inspection.stream_range.unwrap_or(0) / 10
            ),
            Delivery::MachineGun => format!(
                "Пулемёт · {} ствола · дальность {} м",
                inspection.stream_muzzles,
                inspection.stream_range.unwrap_or(0) / 10
            ),
            Delivery::Kinetic => "Бронебойный · локальное пробитие".into(),
            Delivery::Laser => format!(
                "Лазер · плавит цель · дальность {} м",
                inspection.stream_range.unwrap_or(0) / 10
            ),
            Delivery::Blast => String::new(),
        }
    };
    let readiness = if view.battle {
        ""
    } else if view.ready {
        "Готов к выстрелу"
    } else {
        "Заряд / выстрел / перезарядка"
    };
    let scenario = panel
        .scenario_run
        .as_ref()
        .map(ScenarioRun::readout)
        .unwrap_or_default();
    for mut t in &mut text {
        let pieces = inspection.fragments;
        let bodies = inspection.bodies;
        let debris = if pieces == 0 && bodies == 0 {
            String::new()
        } else {
            let settled = inspection.resting_fragments;
            let falling = if bodies > 0 {
                format!(" · падает тел: {bodies}")
            } else {
                String::new()
            };
            format!(
                "\nОбломки: {} летят / {settled} на земле{falling}\n",
                pieces - settled
            )
        };
        let loading = streaming
            .as_ref()
            .and_then(|s| s.progress())
            .map_or_else(String::new, |p| format!("Подготовка участка: {p}%\n"));
        *t = Text::new(format!(
            "{state} · {:.0} FPS · тик {:.1} мс\n\n{instructions}\n\n{readiness}\n{weapon_hint}\n{target}{shields}{scenario}\n{}{debris}{}",
            scene.fps,
            scene.step_us as f32 / 1000.0,
            if panel.pending.is_some() {
                "Новый заряд после выстрела\n"
            } else {
                ""
            },
            format_args!("{loading}{}\n{}", edit.placement_notice(), scene.notice)
        ));
    }
}

/// Scroll the sidebar at small window sizes; map input already ignores its hover.
pub fn scroll(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    mut panels: Query<
        (
            Entity,
            &bevy::ui::RelativeCursorPosition,
            &ComputedNode,
            &mut ScrollPosition,
        ),
        With<ScrollPanel>,
    >,
    tracks: Query<(&scrolling::Track, &bevy::ui::RelativeCursorPosition)>,
) {
    use bevy::input::mouse::MouseScrollUnit;
    let delta: f32 = wheel
        .read()
        .map(|e| {
            -e.y * if e.unit == MouseScrollUnit::Line {
                32.0
            } else {
                1.0
            }
        })
        .sum();
    for (entity, cursor, node, mut pos) in &mut panels {
        if node.size().y > 0. && (cursor.cursor_over() || tracks.iter().any(|(scrolling::Track(viewport), cursor)| *viewport == entity && cursor.cursor_over())) {
            let max =
                ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
            let value = (pos.y + delta).clamp(0.0, max);
            if pos.y != value {
                pos.y = value;
            }
        }
    }
}

#[cfg(test)]
mod expedition_key_tests {
    use super::*;
    use sim_core::blast::battle::Phase;

    #[test]
    fn expedition_shortcuts_consume_reload_keys_once_and_respect_navigation() {
        let mut keys = ButtonInput::default();
        for key in [KeyCode::Enter, KeyCode::NumpadEnter, KeyCode::KeyR, KeyCode::F5] {
            keys.press(key);
            assert!(expedition_shortcut(&mut keys, Phase::Setup, true).is_none());
            assert!(!keys.just_pressed(key));
            keys.reset(key);
            keys.press(key);
            let action = expedition_shortcut(&mut keys, Phase::Fighting, false);
            if matches!(key, KeyCode::KeyR | KeyCode::F5) {
                assert!(action == Some(Action::BattleReplay));
            } else {
                assert!(action.is_none());
            }
            assert!(!keys.just_pressed(key));
            keys.reset(key);
        }
        keys.press(KeyCode::Enter);
        keys.press(KeyCode::KeyR);
        assert!(expedition_shortcut(&mut keys, Phase::Setup, false) == Some(Action::BattleReplay));
        assert!(expedition_shortcut(&mut keys, Phase::Setup, false).is_none());
    }

    #[test]
    fn expedition_enter_starts_once_preserves_live_orders_and_matches_replay_click() {
        // Same five slots as sim-core's compact drill fixture. No full survey simulation.
        let stock = modding::range_expedition::layout().unwrap();
        let mut map = RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        map.size = [640, 192, 640];
        map.ground_level = 48;
        map.battle = true;
        map.gun_point = true;
        map.course = None;
        map.authored_surface = true;
        map.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0], cell: 16, size: [40, 40],
            heights: vec![48; 40 * 40], materials: vec![0; 40 * 40],
            interpolated: true, relief: Vec::new(),
        });
        map.procedural_relief = false;
        map.forest_regions = Some(Vec::new());
        map.strata = stock.strata;
        map.economy = stock.economy;
        map.blocks.clear();
        map.units = [0, 1, 2, 9, 12].map(|i| stock.units[i].clone()).to_vec();
        for (u, [x, z]) in map.units.iter_mut().zip([
            [150, 120], [280, 320], [240, 470], [530, 120], [530, 510],
        ]) {
            u.at = [x, 48, z];
        }
        let mut goal = stock.expedition.unwrap();
        goal.first_guard = 3;
        goal.waves.truncate(1);
        goal.waves[0].first = 4;
        goal.site = [375, 320];
        goal.dock = [230, 120];
        goal.home_radius = 120;
        goal.contest_radius = 130;
        map.expedition = Some(goal);
        let mut sim = BlastRange::with_layout(super::super::config(false, false), map.clone()).unwrap();
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        let mut app = hud::tests::app_with_scene(sim, Workshop::new(Some(map), false));
        fn enter(app: &mut App) {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset(KeyCode::Enter);
            keys.press(KeyCode::Enter);
            app.update();
            assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Enter));
        }
        assert_eq!(app.world().resource::<Scene>().sim.battle.phase, Phase::Setup);
        enter(&mut app);
        assert_eq!(app.world().resource::<Scene>().sim.battle.phase, Phase::Fighting);
        let order = app.world().resource::<Scene>().sim.battle.actors[1].order;
        enter(&mut app);
        assert!(app.world().resource::<Workshop>().pending.is_none());
        assert_eq!(app.world().resource::<Scene>().sim.battle.actors[1].order, order);
        for phase in [Phase::Victory, Phase::Defeat, Phase::Draw] {
            app.world_mut().resource_mut::<Scene>().sim.battle.phase = phase;
            enter(&mut app);
            assert!(app.world_mut().resource_mut::<Workshop>().pending.take().is_some());
            app.world_mut().resource_mut::<Panel>().battle_launch = false;
        }
        let task = Action::ExpeditionOrder(expedition::Dispatch::Task);
        app.world_mut().spawn((task, Interaction::Pressed));
        app.update();
        assert!(app.world().resource::<Workshop>().pending.is_some());
    }
}

#[cfg(test)]
mod scenario_tests {

    #[test]
    fn drilling_demo_waits_for_delivery_not_just_the_timer() {
        let scenario = modding::range_skirmish::Skirmish::from_ron(include_str!("../../../../../data/skirmish-kil.ron")).unwrap();
        let order = scenario.script.iter().find(|order| order.after_unload).unwrap();
        assert!(!super::script_ready(order, 240, 0, false));
        assert!(!super::script_ready(order, 240, 1, true));
        assert!(super::script_ready(order, 240, 1, false));
    }

    #[test]
    fn mission_progress_uses_physical_positions_protection_and_generation() {
        let cfg = super::super::scaled_config(true, false, 1000);
        let preset = modding::range_skirmish::stock(6).unwrap();
        let base = RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
        let mut sim = BlastRange::with_layout(cfg, preset.apply_to(base).unwrap()).unwrap();
        sim.start_battle().unwrap();
        let mut run = MissionRun::new(preset.mission.unwrap());
        run.begin(&mut sim, 42);
        let mut view = sim_core::blast::read_model::View::new(&sim, 42);
        run.update(&view);
        assert_eq!(run.step, 0);
        assert!(view
            .units
            .iter()
            .filter(|u| u.allied)
            .all(|u| u.order == Some(sim_core::blast::battle::Order::Hold)));
        let (p, _) = run.waypoint().unwrap();
        view.units[0].position[0] = fx::Fx::from_int(p[0]);
        view.units[0].position[2] = fx::Fx::from_int(p[1]);
        view.generation = 43;
        run.update(&view);
        assert_eq!(run.step, 0, "stale roster cannot complete a goal");
        view.generation = 42;
        run.update(&view);
        assert_eq!(run.step, 1);
        view.units[6].status.alive = false;
        run.update(&view);
        assert_eq!(run.step, 2);
        for id in [4, 5] {
            view.units[id].status.alive = false;
        }
        run.update(&view);
        assert_eq!(run.step, 3);
        assert!(run.complete, "scenario goals complete without stopping the sandbox");
        assert!(run.readout().contains("ВЫПОЛНЕНА"));
        run.begin(&mut sim, 44);
        assert_eq!(run.step, 0);
        assert!(run.failure.is_none());
        run.definition.protect = vec![2];
        view.generation = 44;
        view.units[2].status.alive = false;
        run.update(&view);
        assert!(run.failure.is_some());
        assert!(run.waypoint().is_none());
    }
    #[test]
    fn mission_armies_start_quiet_and_accept_real_orders_on_every_layout() {
        for id in 6..modding::range_skirmish::STOCK.len() {
            let preset = modding::range_skirmish::stock(id).unwrap();
            let Some(mission) = preset.mission.clone() else {
                continue;
            };
            let base =
                RangeLayout::from_ron(include_str!("../../../../../data/range-km.ron")).unwrap();
            let layout = preset.apply_to(base).unwrap();
            let validator = sim_core::blast::placement::Validator::default();
            validator.validate(&layout).unwrap();
            let cfg = super::super::scaled_config(true, false, 1000);
            let mut sim = BlastRange::with_layout(cfg, layout).unwrap();
            sim.start_battle().unwrap();
            let mut run = MissionRun::new(mission);
            run.begin(&mut sim, 1);
            for _ in 0..60 {
                sim.step();
            }
            assert!(
                sim.battle.actors.iter().all(|a| a.fired == 0),
                "instant fire in mission {id}"
            );
            match &run.definition.steps[0].goal {
                modding::range_skirmish::MissionGoal::Reach { actors, point, .. } => {
                    for &actor in actors {
                        assert!(sim.battle_order(
                            actor,
                            sim_core::blast::battle::Order::Move,
                            Some(*point)
                        ));
                    }
                    sim.step();
                    assert!(actors
                        .iter()
                        .any(|&id| sim.units[id].motion.destination.is_some()));
                }
                modding::range_skirmish::MissionGoal::Destroy { actors } => {
                    // A stationary strategic launcher starts with a manual
                    // strike, rather than receiving an impossible move order.
                    let shooter = sim
                        .units
                        .iter()
                        .enumerate()
                        .position(|(id, u)| sim.allied(id) && u.kind == run.definition.focus)
                        .unwrap();
                    let target = actors[0];
                    let order = if sim.units[shooter].kind == RangeUnitKind::NuclearSilo {
                        sim_core::blast::battle::Order::Ground(sim.units[target].at)
                    } else {
                        sim_core::blast::battle::Order::Attack(target)
                    };
                    assert!(sim.battle_order(shooter, order, None));
                    sim.step();
                    assert_eq!(sim.battle.actors[shooter].order, order);
                }
            }
            assert!(sim.matter.economy.ledger.balanced());
        }
    }
    use super::*;

    #[test]
    fn a_series_waits_for_completion_and_keeps_the_damaged_world() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron")).unwrap();
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        sim.tick = 1000;
        sim.fire_tick = u32::MAX;
        sim.removed = 7;
        assert!(sim.ready());
        let scenario = RangeScenario {
            title: "Two hits".into(),
            description: "Same world".into(),
            weapon: RangeScenarioWeapon::Shell,
            power_milli: 1000,
            patrols: false,
            shots: vec![[392, 24, 336], [400, 24, 336]],
        };
        let mut run = ScenarioRun::new(0, &scenario, None);
        sim.start_command_capture(4).unwrap();
        run.progress(&mut sim);
        assert!(!sim.patrols_running);
        run.progress(&mut sim);
        assert_eq!(run.results.len(), 1);
        assert_eq!(run.results[0].terrain, 7);
        assert_eq!(run.fired, 1);
        sim.tick += SCENARIO_GAP_TICKS;
        run.progress(&mut sim);
        assert_eq!(run.fired, 2);
        assert_eq!(sim.aim, Some([400, 24, 336]));
        assert!(!sim.ready());
        assert_eq!(sim.removed, 7);
        let trace = sim.finish_command_capture().unwrap();
        assert!(trace.complete());
        assert_eq!(
            trace.records.iter().map(|r| r.command).collect::<Vec<_>>(),
            vec![
                Command::SetPatrols { enabled: false },
                Command::Gun(GunCommand::Aim {
                    at: Some([400, 24, 336])
                }),
                Command::Gun(GunCommand::Refire),
            ]
        );
    }

    #[test]
    fn a_two_shot_series_completes_on_the_live_damageable_range() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let mut config =
            ExplosionConfig::from_ron(include_str!("../../../../../data/explosion.ron")).unwrap();
        config.fire_tick = 10;
        config.charge_ticks = 1;
        let mut sim = BlastRange::with_layout(config, layout).unwrap();
        let scenario = RangeScenario {
            title: "Two hits".into(),
            description: "Same world".into(),
            weapon: RangeScenarioWeapon::Shell,
            power_milli: 1000,
            patrols: false,
            shots: vec![[392, 24, 336], [400, 24, 336]],
        };
        let mut run = ScenarioRun::new(0, &scenario, None);
        for _ in 0..600 {
            sim.step();
            run.progress(&mut sim);
            if run.results.len() == 2 {
                break;
            }
        }
        assert_eq!(run.results.len(), 2, "two impacts did not complete");
        assert!(sim.tick > SCENARIO_GAP_TICKS);
        assert_eq!(sim.aim, Some([400, 24, 336]));
    }

    #[test]
    fn a_rerun_shows_per_shot_differences() {
        let scenario = RangeScenario {
            title: "Two hits".into(),
            description: "Same world".into(),
            weapon: RangeScenarioWeapon::Shell,
            power_milli: 1000,
            patrols: false,
            shots: vec![[392, 24, 336]],
        };
        let mut run = ScenarioRun::new(
            0,
            &scenario,
            Some(vec![ShotResult {
                terrain: 5,
                armor: 2,
                lost_units: 0,
                shield_hits: 0,
            }]),
        );
        run.results.push(ShotResult {
            terrain: 8,
            armor: 1,
            lost_units: 1,
            shield_hits: 0,
        });
        let text = run.readout();
        assert!(text.contains("Δ грунт +3, броня -1, потери +1"), "{text}");
    }

    #[test]
    fn load_validates_missing_file_and_scene_requests_preserve_last_write_wins() {
        use super::super::session_input::SceneRequest;
        let layout =
            modding::range::RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron"))
                .unwrap();
        let cfg = super::super::config(false, false);
        let sim = sim_core::blast::BlastRange::with_layout(cfg, layout.clone()).unwrap();
        let mut app = super::hud::tests::app_with_scene(sim, super::Workshop::new(Some(layout.clone()), true));

        let temp_dir = std::env::temp_dir().join(format!("rts-panel-load-{}", std::process::id()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let missing = temp_dir.join("missing-layout.ron");
        let existing = temp_dir.join("valid-layout.ron");
        std::fs::write(&existing, include_str!("../../../../../data/range-cover.ron")).unwrap();
        let missing_str = missing.to_string_lossy().into_owned();
        let existing_str = existing.to_string_lossy().into_owned();

        {
            let world = app.world_mut();
            world.resource_mut::<super::Panel>().battle_name = "Текущий бой".into();
            world.resource_mut::<super::Workshop>().pending = Some((cfg, layout.clone()));
            world.resource_scope(|world, mut panel: Mut<super::Panel>| {
                world.resource_scope(|world, mut scene: Mut<super::Scene>| {
                    let mut edit = world.resource_mut::<super::Workshop>();
                    // 1. Missing file must report error without mutating battle_name, layout_file, scene_request, or pending.
                    assert!(!super::apply_load_action(&mut panel, &mut scene, &mut edit, &missing_str));
                    assert_eq!(scene.notice, format!("Файл не найден: {missing_str}"));
                    assert_eq!(panel.battle_name, "Текущий бой");
                    assert!(matches!(
                        scene.layout_file.as_ref(),
                        Some(super::super::LayoutSource::File { path, .. }) if path == "data/range-cover.ron"
                    ));
                    assert_eq!(panel.scene_request, None);
                    assert!(edit.pending.is_some());

                    // 2. Valid Load supersedes older pending and sets SceneRequest::Reload.
                    assert!(super::apply_load_action(&mut panel, &mut scene, &mut edit, &existing_str));
                    assert!(panel.battle_name.is_empty());
                    assert!(matches!(
                        scene.layout_file.as_ref(),
                        Some(super::super::LayoutSource::File { path, .. }) if path == &existing_str
                    ));
                    assert_eq!(panel.scene_request, Some(SceneRequest::Reload));
                    assert!(edit.pending.is_none());

                    // 3. Subsequent Reset during warmup overwrites Load (last-write-wins).
                    super::apply_reset_action(&mut panel, &scene, &mut edit);
                    assert_eq!(panel.scene_request, Some(SceneRequest::Reset));

                    // 4. Subsequent Load during warmup overwrites Reset (last-write-wins).
                    assert!(super::apply_load_action(&mut panel, &mut scene, &mut edit, &existing_str));
                    assert_eq!(panel.scene_request, Some(SceneRequest::Reload));
                });
            });
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
