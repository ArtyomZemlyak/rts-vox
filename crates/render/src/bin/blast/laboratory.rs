//! Asset constructor and experiments using the range's real weapon/terrain physics. The suspended
//! session is moved, never rebuilt from its pristine layout or ticked offscreen.
use super::*;
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, IoTaskPool, Task};
use modding::battle_ai_ml::Tuning;
use modding::laboratory::{Definition, Recipe};
use modding::range::RangeBlock;
use panel::theme::service as theme;
use sim_core::blast::battle::commands::{Command, GunCommand, MaterialField};
#[path = "laboratory/battle_ai.rs"]
mod battle_ai;
pub use battle_ai::draw as battle_ai_draw;
pub use battle_ai::transport::update as battle_ai_transport;
pub use battle_ai::inspector::sync as battle_ai_inspector;
pub use battle_ai::comparison::sync as battle_ai_comparison;
#[path = "laboratory/collectors.rs"]
mod collectors;
#[path = "laboratory/constructor.rs"]
mod constructor;
#[path = "laboratory/events.rs"]
mod events;
#[path = "laboratory/experiments.rs"]
mod experiments;
#[path = "laboratory/first_person.rs"]
pub(super) mod first_person;
#[path = "laboratory/orbit.rs"]
mod orbit;
#[path = "laboratory/parameters.rs"]
mod parameters;
#[path = "laboratory/scenario.rs"]
mod scenario;
#[path = "laboratory/scrolling.rs"]
mod scrolling;
#[path = "laboratory/sources.rs"]
mod sources;
#[path = "laboratory/tools.rs"]
pub(super) mod tools;
#[path = "laboratory/training.rs"]
mod training;
pub(super) use training::fit_watch_panes;
pub use training::{
    keyboard as training_keyboard, sync_numbers as sync_training_numbers,
    sync_run_progress as sync_training_progress, update as training_ui,
};
pub use training::{
    register_spatial as training_spatial_register, spatial_draw as training_spatial_draw,
};
#[path = "laboratory/ui.rs"]
mod ui;
#[path = "laboratory/visuals.rs"]
pub(super) mod visuals;
pub use collectors::draw as collectors_draw;
pub use first_person::{
    draw as first_person_draw, flush as flush_live, input as first_person_input,
};
#[path = "laboratory/live_tools.rs"]
mod live_tools;
#[path = "laboratory/locomotion.rs"]
pub(super) mod locomotion;
pub use locomotion::{
    draw_gizmos as locomotion_draw, register_support_markers, update_camera as locomotion_camera,
};
pub fn tick_live(lab: &mut Laboratory, scene: &mut Scene) -> bool {
    if !lab.active() {
        if lab.replay.playing {
            if let Err(e) = lab.replay.before_tick(&mut scene.sim) {
                scene.paused = true;
                eprintln!("REPLAY_ERROR tick={}: {e}", scene.sim.tick);
                lab.report_playback_failure(e);
                return false;
            }
        }
        return true;
    }
    training::battle_review::update_trace(lab, scene);
    if lab.replay.playing {
        if let Err(e) = lab.replay.before_tick(&mut scene.sim) {
            scene.paused = true;
            eprintln!("REPLAY_ERROR tick={}: {e}", scene.sim.tick);
            lab.report_playback_failure(e);
            return false;
        }
        locomotion::before_tick(lab, &mut scene.sim);
    } else {
        if !scenario::advance(lab, scene) {
            return false;
        }
        live_tools::tick(lab, scene);
        locomotion::before_tick(lab, &mut scene.sim);
    }
    true
}
pub fn after_tick(lab: &mut Laboratory, scene: &mut Scene, us: u128) -> bool {
    if !lab.active() {
        return false;
    }
    locomotion::after_tick(lab, &scene.sim, us);
    if !battle_ai::active(lab) || lab.replay.playing || lab.replay.position.is_some() {
        return false;
    }
    let deadline = lab.deadline.filter(|_| lab.observing && lab.launch.is_empty());
    let Some(stop) = lab.battle_ai.observe(&scene.sim, deadline) else {
        return false;
    };
    scene.paused = true;
    scene.acc = 0.0;
    lab.notice = match stop {
        battle_ai::TickStop::Result(result) => {
            lab.observing = false;
            lab.sampled = None;
            result.caption()
        }
        battle_ai::TickStop::Decision(tick) => format!("Пауза после решения на тике {tick}."),
    };
    true
}
pub fn replay_playing(lab: &Laboratory) -> bool {
    lab.replay.playing
}
pub fn finish_replay_tick(lab: &mut Laboratory, scene: &mut Scene) -> bool {
    if !lab.replay.playing {
        return false;
    }
    let capture_at_tick = |lab: &Laboratory, current_tick: u32| {
        lab.training_capture && !lab.training_capture_ready && lab.training_sample.is_some()
            && std::env::var("RTS_ML_CAPTURE_WATCH_TICK").ok()
                .and_then(|value| value.parse::<u32>().ok())
                .is_some_and(|tick| current_tick >= tick)
    };
    match lab.replay.after_tick(&mut scene.sim) {
        Ok(true) => {
            scene.paused = true;
            lab.notice = "Воспроизведение завершено".into();
            if lab.training_sample.is_some() {
                lab.training_sample_done = Some(std::time::Instant::now());
                lab.training_watch.verified_playback();
            }
            if lab.training_capture_play() && !lab.training_sample.as_ref().is_some_and(|sample| sample.follow) {
                lab.training_capture_ready = true;
            }
            println!("REPLAY_COMPLETE tick={} state_hash={}", scene.sim.tick, scene.sim.state_hash());
            true
        }
        Ok(false) => {
            if lab.replay.live_waiting() {
                scene.paused = true;
                return true;
            }
            if capture_at_tick(lab, scene.sim.tick) {
                lab.training_capture_ready = true;
            }
            false
        }
        Err(e) => {
            eprintln!("REPLAY_ERROR tick={}: {e}", scene.sim.tick);
            scene.paused = true;
            lab.report_playback_failure(e);
            if capture_at_tick(lab, scene.sim.tick) {
                lab.training_capture_ready = true;
            }
            true
        }
    }
}
#[path = "laboratory/highlight.rs"]
mod highlight;
#[path = "laboratory/metric_fragments.rs"]
mod metric_fragments;
#[path = "laboratory/metrics.rs"]
mod metrics;
#[path = "laboratory/replay.rs"]
mod replay;
#[path = "laboratory/replay_digest.rs"]
pub(super) mod replay_digest;
#[path = "laboratory/section.rs"]
mod section;
pub(crate) use metric_fragments::{colour as fragment_metric_colour, quantize as metric_quantize, material as fragment_metric_material};
pub use metrics::terrain_offset as metrics_terrain_offset;
pub(crate) use metrics::{scale as metric_colour, UNKNOWN as METRIC_UNKNOWN};
pub use replay::input as replay_input;
pub(super) use replay::Track as ReplayTrack;
pub use section::camera as section_camera;
pub use section::clip_units as section_clip_units;
pub use section::unit_caps as section_unit_caps;
#[path = "laboratory/section_debris.rs"]
mod section_debris;
pub use section_debris::draw as section_debris_draw;
pub fn section_effect_mesh(source: Mesh, cut: Option<(usize, i32, bool)>) -> Mesh {
    let Some((axis, at, positive)) = cut else {
        return source;
    };
    let mut n = Vec3::ZERO;
    n[axis] = if positive { 1.0 } else { -1.0 };
    let plane = n.extend(-n[axis] * at as f32);
    if let Some(mut clipped) = section::clip_mesh(&source, &Transform::IDENTITY, plane, None) {
        clipped.asset_usage |= RenderAssetUsages::MAIN_WORLD;
        clipped
    } else {
        source
    }
}
pub use constructor::pointer;
pub use highlight::update as highlight;
pub use parameters::sync as sync_parameters;
pub use scenario::sync as sync_scenario;
pub use scrolling::update as scroll_ui;
pub use tools::input as tools_input;
pub use ui::{capture_ready, sync as sync_ui};
pub(super) use ui::{responsive as responsive_ui,Dock,LibraryHeader};
pub(super) use ui::selected as motion_selected;
#[cfg(test)]
#[path = "laboratory/tests.rs"]
mod integration_tests;
#[cfg(test)]
#[path = "laboratory/material_tests.rs"]
mod material_tests;

#[cfg(test)]
#[path = "laboratory/inspector_tests.rs"]
mod inspector_tests;

#[cfg(test)]
#[path = "laboratory/voxel_editor_tests.rs"]
mod voxel_editor_tests;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum LabAction {
    ToolbarPage(i8),
    SectionToggle,
    SectionShift(i32),
    SectionFocus,
    SectionAxis(u8),
    SectionSide,
    Metric(u8),
    #[allow(dead_code)]
    MetricScale,
    ReplayStart,
    ReplayStop,
    ReplaySeek(u32),
    ReplayJump(i32),
    ReplaySave,
    ReplayOpen,
    ReplayBrowse(i32),
    ReplayPlay,
    ReplayLeave,
    Watch(training::WatchAction),
    LiveTools,
    LiveTool(u8),
    LivePoint,
    LivePower(i32),
    LiveApply([i32; 3], [i32; 3]),
    LiveRelease,
    LiveCapture,
    LiveSpeed(i32),
    LiveLook(i32),
    LiveFov(i32),
    SurfaceSnap,
    AllowOverlap,
    Flying,
    ProbeMove(u8, i32),
    ClearProbe,
    ProbeFocus,
    BeginVoxelEdit,
    VoxelTool(u8),
    VoxelStroke,
    VoxelFinish(bool),
    VoxelUndo,
    VoxelRedo,
    SavePart,
    BrushSize(i32),
    BrushDistance(i32),
    Sculpt([i32; 3], bool),
    DeviceAt(modding::lab_tools::DeviceKind, [i32; 3]),
    PickEvent(usize),
    PlaceEvent(usize, [i32; 3]),
    LocalCharge(bool),
    ReturnConstruction,
    Source(usize),
    AddSource,
    RemoveSource,
    BindSource(bool),
    SourcePosition,
    SourceAt([i32; 3]),
    ScenarioInput(usize),
    ScenarioAdd(u8),
    ScenarioRemove,
    ScenarioMove(i32),
    ScenarioAt([i32; 3]),
    Device(usize),
    RemoveDevice,
    EditNumber(u8),
    ApplyNumber,
    CancelNumber,
    #[cfg_attr(not(test), allow(dead_code))]
    SetNumber(u8, i64),
    AdjustNumber(u8, i32),
    ParameterDetails,
    Back,
    PickCatalog(usize),
    PickObject(usize),
    Category(u8),
    Page(i32),
    Tab(u8),
    Tool(u8),
    Turn(i32),
    Elevation(i32),
    MoveAt([i32; 3]),
    Duplicate,
    Grid,
    Help,
    #[cfg_attr(not(test), allow(dead_code))]
    Material(i32),
    PickMaterial(u16),
    Form(i32),
    Thickness,
    Strength,
    #[allow(dead_code)]
    Power,
    Effect(u8),
    Fire,
    Repeat,
    Reset,
    Pause,
    Step,
    Keep,
    Save,
    Camera,
    Frame,
    StandView,
    #[allow(dead_code)]
    Catalog(i32),
    #[allow(dead_code)]
    Place,
    AddPart,
    Aim,
    PlaceAt([i32; 3]),
    AimAt([i32; 3]),
    #[allow(dead_code)]
    Select(i32),
    Move(u8, i32),
    #[allow(dead_code)]
    Rotate,
    Delete,
    Clear,
    Stand,
    Dimension(u8, i32),
    Create,
    CancelCreate,
    SaveElement,
    SaveScene,
    LoadScene,
    SaveWeapon,
    Variant(i32),
    Split,
    ApplyMaterial,
    ApplySize,
    Experiments,
    Experiment(usize),
    TimeScale(u16),
    TimeScaleStep(i8),
    LocoMode(u8),
    AiSetting(usize, u8),
    AiSwap,
    AiFocus(usize),
    AiActor(usize, usize),
    AiNext,
    AiCandidate(usize),
    AiStepDecision,
    AiPlay,
    AiSeek(u32),
    AiHistory(i8),
    AiChange(i8),
    AiOverlay,
    AiOverview,
    AiSave,
    Training,
    LocoHead(u8),
    LocoResetTuning,
    LocoXray(u8),
    LocoFocusCycle,
    LocoFollowCamera,
    LocoSwapUnit(u8),
    LocoDamageLeg,
    LocoRepairLegs,
    LocoShove(i8),
    LocoKeepBaseline,
}
#[derive(Component)]
pub struct Root;
#[derive(Component)]
pub(super) struct Label(u8);

struct Suspended {
    scene: Box<Scene>,
    workshop: Box<Workshop>,
    panel: Box<panel::Panel>,
    overrides: knobs::Overrides,
    pilot: pilot::Pilot,
    projection: Option<Projection>,
    worker_state: Option<Box<super::sim_worker::CheckedOutWorkerState>>,
    atmosphere: Box<render::gas::SuspendedAtmosphere>,
    effects: Box<fire::Effects>,
}

#[inline(never)]
fn swap_into_box<T>(slot: &mut T, replacement: T) -> Box<T> {
    Box::new(std::mem::replace(slot, replacement))
}

#[inline(never)]
fn restore_from_box<T>(slot: &mut T, saved: Box<T>) {
    *slot = *saved;
}

#[inline(never)]
fn box_clone<T: Clone>(value: &T) -> Box<T> {
    Box::new(value.clone())
}
#[derive(Clone)]
struct ResultRow {
    recipe: Recipe,
    ticks: u32,
    remaining: usize,
    removed: usize,
    burned: u64,
    melted: u64,
    revision: u64,
    shots: u32,
    start: Option<u32>,
}
#[derive(Resource)]
pub struct Laboratory {
    pub definition: Definition,
    pub recipe: Recipe,
    saved: Option<Box<Suspended>>,
    requested: bool,
    pub(super) open_pending: bool,
    specimen: Option<RangeBlock>,
    initial: usize,
    remaining: usize,
    sampled: Option<u32>,
    start: Option<u32>,
    elapsed: u32,
    shots: u32,
    observing: bool,
    deadline: Option<u32>,
    launch: std::collections::VecDeque<scenario::Launch>,
    pub step_requested: bool,
    baseline: Option<ResultRow>,
    hidden: Vec<(Entity, Display)>,
    pub notice: String,
    constructor: constructor::Constructor,
    experiments: Vec<modding::laboratory::experiments::Experiment>,
    events: Vec<modding::laboratory::events::Event>,
    browser: bool,
    training_open: bool,
    training_battle: Option<training::BattleRequest>,
    training_battle_load: Option<TrainingBattleLoad>,
    training_replay_pending: Option<bool>,
    training_sample: Option<training::BattleSample>,
    training_sample_done: Option<std::time::Instant>,
    training_watch: training::WatchControls,
    training_battle_follow: Option<training::BattleFollow>,
    training_capture: bool,
    training_capture_ready: bool,
    metrics: String,
    replay: replay::Replay,
    retired_replay_scene: Option<Task<()>>,
    ui: ui::State,
    tools: tools::State,
    pub locomotion: locomotion::State,
    battle_ai: battle_ai::State,
}
const TRAINING_BATTLE_LOADING: &str = "Загружаю веса для 3D боя…";

struct TrainingBattleLoad {
    generation: u64,
    request: training::BattleRequest,
    task: Task<Result<Tuning, String>>,
}

pub(super) struct TrainingWatchState {
    pub clip: usize,
    pub total: usize,
    pub skipped: usize,
    pub ticks: (u32, u32),
}

impl Laboratory {
    pub fn time_scale(&self) -> f32 {
        self.locomotion.time_scale()
    }
    pub fn time_scale_label(&self) -> &'static str {
        self.locomotion.time_scale_label()
    }
    pub(super) fn escape_cancels_edit(&self) -> bool {
        self.active() && (self.training_open || self.ui.help || self.browser || self.constructor.voxel_editing()
            || self.tools.live || self.constructor.mode != constructor::Mode::Select
            || self.constructor.selected.is_some())
    }
    pub fn metric_mode(&self) -> u8 {
        if self.active() {
            self.tools.metric
        } else {
            0
        }
    }
    pub fn section_cut(&self) -> Option<(usize, i32, bool)> {
        (self.active() && self.tools.section.enabled).then(|| {
            let s = &self.tools.section;
            let axis = s.axis.min(2) as usize;
            (axis, s.point()[axis], s.positive)
        })
    }
    pub fn new(requested: bool) -> Self {
        Self {
            definition: Definition::stock(),
            recipe: Recipe::default(),
            saved: None,
            requested,
            open_pending: false,
            specimen: None,
            initial: 0,
            remaining: 0,
            sampled: None,
            start: None,
            elapsed: 0,
            shots: 0,
            observing: false,
            deadline: None,
            launch: Default::default(),
            step_requested: false,
            baseline: None,
            hidden: Vec::new(),
            notice: String::new(),
            constructor: constructor::Constructor::new(),
            experiments: modding::laboratory::experiments::stock(),
            events: modding::laboratory::events::stock(),
            browser: false,
            metrics: String::new(),
            replay: replay::Replay::default(),
            retired_replay_scene: None,
            ui: ui::State::default(),
            training_open: false,
            training_battle: None,
            training_battle_load: None,
            training_replay_pending: None,
            training_sample: None,
            training_sample_done: None,
            training_watch: training::WatchControls::default(),
            training_battle_follow: None,
            training_capture: false,
            training_capture_ready: false,
            tools: tools::State::default(),
            locomotion: locomotion::State::default(),
            battle_ai: battle_ai::State::default(),
        }
    }
    pub fn active(&self) -> bool {
        self.saved.is_some()
    }
    pub(super) fn watching_training_replay(&self) -> bool {
        self.active() && self.training_sample.is_some()
    }

    fn frame_overview(&self, scene: &mut Scene, edit: &mut Workshop, local_zoom: f32) {
        let battle_replay = scene.sim.battle_mode()
            && self.training_sample.as_ref().is_some_and(|sample| !sample.walking);
        // The layout is constant over the replay, including when seeking.
        // Fit its full footprint so losing a vehicle cannot move the camera.
        (scene.view, edit.zoom) = if battle_replay { (6, 1.0) } else { (1, local_zoom) };
        edit.pan = Vec2::ZERO;
        edit.orbit = 0.0;
        edit.pitch = 0.0;
    }
    pub(super) fn watch_acceptance(&self) -> Option<TrainingWatchState> {
        self.training_sample.as_ref()?;
        Some(TrainingWatchState {
            clip: self.training_watch.current,
            total: self.training_watch.total,
            skipped: self.training_watch.skipped,
            ticks: self.replay.bounds()?,
        })
    }
    pub fn play_loaded_recording(&mut self, path: &str, sim: &mut BlastRange) -> Result<(), String> {
        self.replay.play_loaded(std::path::Path::new(path), sim)
    }
    fn training_capture_play(&self) -> bool {
        self.training_capture && std::env::var_os("RTS_ML_CAPTURE_REPLAY_PLAY").is_some()
    }
    fn open_training_replay(
        &mut self,
        replay: replay::Replay,
        sample: Option<training::BattleSample>,
    ) -> Result<(), String> {
        if self.replay.recording {
            return Err("Сначала остановите запись".into());
        }
        let same_run = self.training_sample.as_ref().zip(sample.as_ref())
            .is_some_and(|(current, next)| current.same_run(next));
        let current_probe = self.training_sample.as_ref().and_then(|sample| sample.probe.as_ref());
        let next_probe = sample.as_ref().and_then(|sample| sample.probe.as_ref());
        let walking_check = sample.as_ref().is_some_and(|sample| sample.walking && sample.verification);
        let keep_camera = same_run && current_probe == next_probe && (!walking_check || replay.comparison_pause);
        let first_walking_check = walking_check && (!same_run || self.training_sample.as_ref()
            .is_none_or(|current| !current.walking || !current.verification));
        let reinforcement = sample.as_ref().is_some_and(|sample| sample.reinforcement);
        let show_supports = if first_walking_check {
            true
        } else if same_run {
            self.training_watch.show_supports
        } else {
            sample.as_ref().is_some_and(|sample| sample.walking && (reinforcement || sample.live()))
        };
        let show_metrics = self.training_open && (if same_run { self.training_watch.show_metrics } else { reinforcement });
        let tactical_training = sample.as_ref().is_some_and(|sample| sample.reinforcement && !sample.walking)
            && replay.tape.as_ref().is_some_and(|tape| tape.tactics.is_some());
        let show_decisions = if keep_camera {
            self.training_watch.show_decisions
        } else {
            next_probe.is_some() || tactical_training
        };
        let review_actor = if keep_camera && replay.comparison_pause { self.training_watch.review_actor } else { None };
        let new_live_course = same_run
            && self.training_sample.as_ref().zip(sample.as_ref())
                .is_some_and(|(current, next)| next.walking && next.live() && current.path != next.path);
        let same_live_course = same_run
            && self.training_sample.as_ref().zip(sample.as_ref())
                .is_some_and(|(current, next)| next.walking && next.live() && current.path == next.path);
        let support_camera_locked = show_supports
            && self.training_watch.support_camera_locked
            && ((keep_camera && replay.comparison_pause) || new_live_course || same_live_course);
        let support_camera = if support_camera_locked && !new_live_course {
            self.training_watch.support_camera
        } else {
            None
        };
        let support_leg = if show_supports && keep_camera && replay.comparison_pause {
            self.training_watch.support_leg
        } else {
            None
        };
        if sample.is_some() {
            orbit::leave(self);
            first_person::release(self);
            self.tools.live = false;
            self.tools.flying = false;
            self.tools.camera = None;
        }
        self.cancel_training_battle();
        self.replay = replay;
        self.training_sample = sample;
        self.training_sample_done = None;
        self.training_watch = training::WatchControls::default();
        self.training_watch.show_supports = show_supports;
        self.training_watch.support_camera_locked = support_camera_locked;
        self.training_watch.support_camera = support_camera;
        self.training_watch.support_leg = support_leg;
        self.training_watch.show_metrics = show_metrics;
        self.training_watch.show_decisions = show_decisions;
        self.training_watch.review_actor = review_actor;
        self.training_open = show_metrics;
        self.training_replay_pending = Some(keep_camera);
        self.training_battle_follow = None;
        self.launch.clear();
        self.observing = false;
        self.step_requested = false;
        self.tools.live_target = None;
        self.battle_ai.cancel_step();
        self.ui.tab = 31;
        Ok(())
    }
    fn cancel_training_battle(&mut self) {
        self.training_battle = None;
        if self.training_battle_load.take().is_some() && self.notice == TRAINING_BATTLE_LOADING {
            self.notice.clear();
        }
    }

    fn poll_training_battle(&mut self, scene: &mut ResMut<Scene>, edit: &mut Workshop) -> bool {
        if let Some(request) = self.training_battle.take() {
            let path = request.weights.clone();
            self.training_battle_load = Some(TrainingBattleLoad {
                generation: scene.generation,
                request,
                task: IoTaskPool::get().spawn(async move { battle_ai::read_checkpoint(&path) }),
            });
            self.notice = TRAINING_BATTLE_LOADING.into();
        }
        let Some(load) = self.training_battle_load.as_mut() else {
            return false;
        };
        if load.generation != scene.generation {
            self.cancel_training_battle();
            return false;
        }
        let Some(result) = block_on(poll_once(&mut load.task)) else {
            return false;
        };
        let request = self.training_battle_load.take().unwrap().request;
        match result.and_then(|model| open_training_battle(self, &mut *scene, edit, request, model)) {
            Ok(()) => true,
            Err(error) => {
                self.notice = error;
                self.training_open = true;
                false
            }
        }
    }

    fn watch_playback_action(&self, action: LabAction) -> bool {
        self.training_sample.is_some()
            && matches!(action, LabAction::Pause | LabAction::Frame | LabAction::ReplaySeek(_)
                | LabAction::ReplayJump(_) | LabAction::TimeScale(_) | LabAction::TimeScaleStep(_))
    }
    fn report_replay_error(&mut self, error: String) {
        self.replay.playing = false;
        if let Some(sample) = &mut self.training_sample {
            sample.follow = false;
            self.training_sample_done = None;
            self.training_watch.failed_playback = false;
            self.training_watch.error.clone_from(&error);
        }
        self.notice = error;
    }
    fn report_playback_failure(&mut self, error: String) {
        if self.training_sample.as_ref().is_some_and(|sample| sample.follow) {
            self.replay.playing = false;
            self.training_sample_done = None;
            training::record_failed_playback(self, error);
        } else {
            self.report_replay_error(error);
        }
    }
    fn replay_motion(&mut self, scene: &mut Scene, action: LabAction) {
        let pause = action == LabAction::Pause && (!scene.paused || self.replay.live_waiting());
        let step = action == LabAction::Step;
        if pause {
            self.replay.pause_live();
        } else if !self.replay.playing {
            if let Err(error) = self.replay.play(&scene.sim) {
                self.report_replay_error(error);
                return;
            }
        }
        self.training_watch.failed_playback = false;
        self.training_watch.error.clear();
        self.launch.clear();
        self.observing = false;
        self.tools.live_target = None;
        self.step_requested = step;
        scene.paused = pause || step || self.replay.live_waiting();
        scene.acc = 0.0;
        self.notice = if scene.paused {
            format!("Показан тик {}", scene.sim.tick)
        } else {
            "Воспроизведение записи".into()
        };
    }
    pub fn limit_steps(&self, tick: u32, steps: u32) -> u32 {
        if !self.active() || !self.observing || !self.launch.is_empty() {
            return steps;
        }
        self.deadline
            .map_or(steps, |end| steps.min(end.saturating_sub(tick).max(1)))
    }
    fn config(&self) -> ExplosionConfig {
        self.constructor
            .workspace
            .sources
            .get(self.constructor.workspace.selected)
            .map_or_else(|| self.preset_config(), |s| s.resolved())
    }
    fn preset_config(&self) -> ExplosionConfig {
        let p = self.definition.layout.power_milli[self.recipe.power];
        if let Some((mut c, _)) = self.constructor.weapon {
            if matches!(c.delivery, Delivery::Blast | Delivery::Kinetic) {
                return c.at_power(p);
            }
            c.energy = c.energy.saturating_mul(p) / 1000;
            return c;
        }
        match self.recipe.effect {
            1 => weapon_config(false, false, p, Delivery::Kinetic),
            2 => weapon_config(true, false, p, Delivery::Blast),
            3 => weapon_config(false, false, p, Delivery::Laser),
            4 => weapon_config(false, false, p, Delivery::Flame),
            6 => weapon_config(true, true, p, Delivery::Blast),
            7 => weapon_config(false, false, p, Delivery::MachineGun),
            8 => ExplosionConfig::from_ron(include_str!("../../../../../data/nuclear-warhead.ron"))
                .expect("nuclear RON")
                .at_power(p),
            9 => ExplosionConfig::from_ron(include_str!("../../../../../data/siege-shell.ron"))
                .expect("siege RON")
                .at_power(p),
            _ => weapon_config(false, false, p, Delivery::Blast),
        }
    }
    fn prepare(&mut self) -> Result<(BlastRange, Workshop), String> {
        sources::ensure(self)?;
        scenario::sync_sources(self);
        let layout = self.constructor.layout(&self.definition, self.recipe)?;
        scenario::validate(self, &layout)?;
        if let Some(plan) = &self.constructor.experiment {
            plan.validate(&layout)?;
        }
        let specimen = if self.constructor.stand && self.constructor.base.is_none() {
            Some(self.definition.fixture(self.recipe)?.1)
        } else {
            None
        };
        let mut sim = BlastRange::with_layout(self.config(), layout.clone())?;
        sim.execute_command(Command::Gun(GunCommand::Control));
        for &(material, field, value) in &self.constructor.workspace.material {
            let field = match field {
                0 => MaterialField::Strength,
                1 => MaterialField::Density,
                _ => MaterialField::Melt,
            };
            if !sim
                .execute_command(Command::TuneMaterial {
                    material,
                    field,
                    value,
                })
                .admitted()
            {
                return Err("Движок отклонил параметр материала".into());
            }
        }
        let material = self.definition.materials[self.recipe.material].id;
        let stock = sim
            .matter
            .economy
            .mats
            .get(material)
            .ok_or("material absent from range registry")?;
        let (material, strength) = self.constructor.strength.unwrap_or((
            material,
            stock
                .strength
                .saturating_mul(self.definition.strength_milli[self.recipe.strength])
                / 1000,
        ));
        if !sim
            .execute_command(Command::TuneMaterial {
                material,
                field: MaterialField::Strength,
                value: strength,
            })
            .admitted()
        {
            return Err("material override rejected".into());
        }
        self.initial = specimen.as_ref().map_or(0, |s| {
            (0..3).map(|a| (s.max[a] - s.min[a]) as usize).product()
        });
        self.remaining = self.initial;
        self.specimen = specimen;
        self.sampled = None;
        self.start = None;
        self.elapsed = 0;
        self.shots = 0;
        self.observing = false;
        self.deadline = None;
        self.launch.clear();
        self.step_requested = false;
        let trace = locomotion::tracing_needed(self)
            || layout
                .units
                .iter()
                .any(|u| !matches!(u.kind, RangeUnitKind::Base));
        self.locomotion.apply_to_sim(&mut sim, trace);
        self.locomotion
            .reset_run(&sim, self.constructor.experiment.as_ref());
        self.battle_ai.reset();
        let mut edit = Workshop::new(Some(layout), false);
        edit.zoom = if battle_ai::active(self) { battle_ai::CAMERA_ZOOM } else { 0.9 };
        Ok((sim, edit))
    }
    fn row(&self, sim: &BlastRange) -> ResultRow {
        ResultRow {
            recipe: self.recipe,
            ticks: self.elapsed,
            remaining: self.remaining,
            removed: sim.removed,
            burned: sim.heat.burned_total,
            melted: sim.heat.melted_total,
            revision: self.constructor.revision,
            shots: self.shots,
            start: self.start,
        }
    }
    fn fire(&mut self, scene: &mut Scene) {
        if self.constructor.mode == constructor::Mode::Event {
            self.notice = "Сначала разместите воздействие кликом; Esc — отмена".into();
            return;
        }
        let comparison = battle_ai::active(self);
        if comparison && scene.sim.battle.phase != sim_core::blast::battle::Phase::Setup {
            self.notice = "F5 запускает новый бой А/Б с исходной расстановки.".into();
            return;
        }
        if let Some(plan) = &self.constructor.experiment {
            if !self.launch.is_empty() {
                self.notice = "Сценарий ещё выполняет предыдущие команды".into();
                return;
            }
            let duration = self
                .constructor
                .workspace
                .observation_ticks
                .unwrap_or(plan.duration_ticks);
            match scenario::queue(self, scene) {
                Ok(q) => self.launch = q,
                Err(e) => {
                    self.notice = e;
                    return;
                }
            }
            if comparison {
                if !self.replay.recording {
                    self.battle_ai.prepare_run(&mut scene.sim);
                }
                self.ui.tab = battle_ai::DECISIONS;
            }
            self.begin_observation(scene, duration);
            return;
        }
        if let Err(e) = sources::arm(self, scene) {
            self.notice = e;
            return;
        }
        let command = sources::active(self)
            .filter(|s| s.detonate)
            .map_or(GunCommand::Refire, |s| GunCommand::Detonate { at: s.at });
        if scene.sim.execute_command(Command::Gun(command)).accepted() {
            self.begin_observation(
                scene,
                self.constructor
                    .workspace
                    .observation_ticks
                    .unwrap_or(self.definition.observation_ticks),
            );
        } else {
            self.notice = "Предыдущее воздействие ещё не завершено".into();
        }
    }
    fn begin_observation(&mut self, scene: &mut Scene, duration: u32) {
        self.start.get_or_insert(scene.sim.tick);
        self.shots += 1;
        self.observing = true;
        self.deadline = Some(scene.sim.tick.saturating_add(duration));
        self.sampled = None;
        scene.paused = false;
        self.notice = if battle_ai::active(self) {
            String::new()
        } else {
            "Опыт запущен через общие команды движка".into()
        };
    }
}

fn open_training_battle(
    lab: &mut Laboratory,
    scene: &mut Scene,
    edit: &mut Workshop,
    request: training::BattleRequest,
    model: Tuning,
) -> Result<(), String> {
    if lab.replay.recording {
        return Err("Сначала остановите запись".into());
    }
    if scene.generation >= u64::MAX - 1 {
        return Err("Scene generation exhausted".into());
    }
    let capture_out = if lab.training_capture {
        scene.out.clone()
    } else {
        None
    };
    let index = lab
        .experiments
        .iter()
        .position(|experiment| battle_ai::is_scenario(&experiment.plan))
        .ok_or("В библиотеке нет сценария сравнения ИИ")?;
    experiments::select(lab, index)?;
    let (mut sim, mut workshop) = lab.prepare()?;
    lab.battle_ai.install_model(model, request.label.clone());
    let mut profiles = lab.battle_ai.profiles();
    profiles[0].model = false;
    profiles[1].model = true;
    for profile in &mut profiles {
        profile.ranking = true;
        profile.occlusion = true;
    }
    lab.battle_ai.load_profiles(profiles);
    sim.set_physics_workers(1);
    sim.set_navigation_workers(1);
    lab.battle_ai.prepare_run(&mut sim);
    let plan = lab.constructor.experiment.clone().unwrap();
    experiments::launch(&plan, &mut sim)?;
    workshop.pan = edit.pan;
    workshop.zoom = battle_ai::CAMERA_ZOOM;
    workshop.orbit = 0.;
    workshop.pitch = 0.;
    *scene = fresh_scene(sim, scene);
    scene.out = capture_out;
    *edit = workshop;
    lab.start = None;
    lab.shots = 0;
    lab.begin_observation(scene, plan.duration_ticks);
    lab.ui.category = battle_ai::CATEGORY;
    lab.ui.tab = battle_ai::DECISIONS;
    lab.notice = format!("3D бой · {} · А Rules / Б модель", request.label);
    lab.training_battle_follow = request.follow.then(|| training::BattleFollow {
        run: request.run.clone(),
        loaded: request.weights.clone(),
    });
    lab.replay.leave();
    lab.training_sample = None;
    lab.training_sample_done = None;
    if lab.training_capture {
        lab.training_capture_ready = true;
    }
    Ok(())
}

fn fresh_scene(sim: BlastRange, old: &Scene) -> Scene {
    Scene {
        sim,
        generation: old.generation + 1,
        energy: false,
        anni: false,
        paused: true,
        frame: 0,
        finish: old.finish,
        out: None,
        all_frames: false,
        wait: 0,
        captured: 0,
        acc: 0.0,
        present_alpha: None,
        repeat: false,
        view: 1,
        camera_sweep: false,
        patrol: 0,
        previous_shell: None,
        fps: old.fps,
        step_us: 0,
        flame: 0,
        realtime: old.realtime,
        live_elapsed: 0.0,
        last_capture: 0,
        layout_file: None,
        power: 1000,
        uncovered: false,
        unit_override: None,
        skip_delta: true,
        notice: String::new(),
    }
}

fn label(p: &mut ChildSpawnerCommands, font: &TextFont, text: &str, kind: Option<u8>) {
    let mut e = p.spawn((Text::new(text), font.clone(), TextColor(theme::TEXT)));
    if let Some(kind) = kind {
        e.insert(Label(kind));
    }
}
fn button(p: &mut ChildSpawnerCommands, font: &TextFont, text: &str, action: LabAction) {
    ui::control(
        p,
        font,
        text,
        if action == LabAction::Experiments {
            "x"
        } else {
            "flask-conical"
        },
        action,
    );
}
fn row(p: &mut ChildSpawnerCommands, font: &TextFont, buttons: &[(&str, LabAction)]) {
    p.spawn(Node {
        column_gap: px(6),
        row_gap: px(5),
        flex_wrap: FlexWrap::Wrap,
        ..default()
    })
    .with_children(|p| {
        for &(text, action) in buttons {
            button(p, font, text, action);
        }
    });
}
fn root(node: Node, camera: Entity) -> impl Bundle {
    (
        Root,
        node,
        BackgroundColor(theme::PANEL),
        BorderColor::all(theme::FRAME),
        ZIndex(80),
        UiTargetCamera(camera),
        bevy::ui::RelativeCursorPosition::default(),
    )
}
pub fn build(commands: &mut Commands, camera: Entity, font: &TextFont) {
    ui::build(commands, camera, font);
    training::build(commands, camera, font);
    battle_ai::build_map(commands, camera, font);
    let mut live_font = font.clone();
    live_font.font_size = 14.0.into();
    first_person::build_ui(commands, camera, &live_font);
}

/// All changes go through the same scene boundary; no second tick loop.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn actions(
    mut commands: Commands,
    mut lab: ResMut<Laboratory>,
    mut scene: ResMut<Scene>,
    mut edit: ResMut<Workshop>,
    mut panel: ResMut<panel::Panel>,
    (
        mut overrides,
        mut pilot,
        mut profile,
        mut streaming,
        mut visual,
        mut effects,
        mut gas,
        mut sim_worker,
        mut runtime_log,
        sections,
    ): (
        ResMut<knobs::Overrides>,
        ResMut<pilot::Pilot>,
        ResMut<profile::Profile>,
        ResMut<streaming::Streaming>,
        ResMut<moving::Visual>,
        ResMut<fire::Effects>,
        ResMut<GasInput>,
        Option<ResMut<super::sim_worker::SimWorkerClient>>,
        Option<ResMut<super::RuntimeLog>>,
        Query<&fragments::PolygonSection>,
    ),
    _main_thread: bevy::ecs::system::NonSendMarker,
    inputs: Query<(&LabAction, &Interaction), Changed<Interaction>>,
    open: Query<(&panel::Action, &Interaction), Changed<Interaction>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut projections: Query<&mut Projection, With<GasCamera>>,
    mut cursors: Query<&mut bevy::window::CursorOptions>,
    ejecta: Query<Entity, With<Ejecta>>,
    menu: Option<Res<frontend::Menu>>,
) {
    let menu_shown = menu.as_ref().is_some_and(|m| m.shown());
    let navigation = menu.as_ref().and_then(|m| m.panel_command());
    let lab_navigation = menu.as_ref().and_then(|m| m.lab_command());
    let open_pressed = !menu_shown
        && open
            .iter()
            .any(|(a, i)| *i == Interaction::Pressed && *a == panel::Action::Laboratory);
    if !lab.active() && (navigation == Some(panel::Action::Laboratory) || open_pressed) {
        lab.open_pending = true;
    }
    if sim_worker.is_some() && !gas.ready.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if menu_shown
        && lab_navigation.is_none()
        && navigation != Some(panel::Action::Laboratory)
    {
        return;
    }
    let startup = lab.requested;
    let enter = startup
        || std::mem::take(&mut lab.open_pending)
        || navigation == Some(panel::Action::Laboratory)
        || open_pressed;
    lab.requested = false;
    let mut transition = false;
    if enter && !lab.active() {
        if (scene.out.is_some() && !startup) || scene.generation >= u64::MAX - 1 {
            scene.notice = "Лаборатория доступна в интерактивной сессии".into();
            return;
        }
        let capture_fixture = startup && scene.out.is_some() && ui::capture_fixture(&mut lab);
        match lab.prepare() {
            Err(e) => {
                scene.notice = e;
                return;
            }
            Ok((mut sim, workshop)) => {
                if capture_fixture {
                    let case = std::env::var("RTS_LAB_CAPTURE_CASE").unwrap_or_default();
                    let ai_case = case.strip_suffix("-target").unwrap_or(&case);
                    if battle_ai::active(&lab) && !ai_case.ends_with("-profiles") && !ai_case.ends_with("-ready") {
                        if let Some(path) = std::env::var_os("RTS_BATTLE_MODEL") {
                            let path = std::path::PathBuf::from(path);
                            let label = format!(
                                "Чекпойнт · {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            );
                            lab.battle_ai
                                .load_model_path(&path, label)
                                .expect("RTS_BATTLE_MODEL must be a valid battle AI RON");
                        }
                        sim.set_physics_workers(1);
                        sim.set_navigation_workers(1);
                        lab.battle_ai.prepare_run(&mut sim);
                        let plan = lab.constructor.experiment.clone().unwrap();
                        experiments::launch(&plan, &mut sim).expect("AI comparison fixture");
                        let history = ai_case.ends_with("-history") || ai_case.ends_with("-history-overview");
                        let changes = ai_case.ends_with("-changes");
                        let stop = ai_case.ends_with("-complete") || ai_case.ends_with("-limit");
                        let cadence = sim.enemy_ai_tuning().decision_ticks;
                        let ticks = if ai_case.ends_with("-complete") {
                            plan.duration_ticks
                        } else if changes {
                            cadence * 3 + 1
                        } else if history || stop {
                            cadence + 1
                        } else {
                            2
                        };
                        for _ in 0..ticks {
                            sim.step();
                            if lab.battle_ai.observe(&sim, stop.then_some(ticks)).is_some() {
                                break;
                            }
                        }
                        assert!(sim.battle_ai_trace().is_some(), "AI fixture made no decision");
                        lab.shots = 1;
                        if history {
                            lab.battle_ai.action(LabAction::AiHistory(-1));
                        }
                        if changes {
                            lab.battle_ai.action(LabAction::AiSeek(cadence));
                        }
                        if ai_case.ends_with("-overview") {
                            lab.battle_ai.action(LabAction::AiOverview);
                        }
                        if case.ends_with("-target") {
                            let target = lab.battle_ai.alternative_target().expect("AI fixture alternative");
                            lab.battle_ai.action(LabAction::AiCandidate(target));
                        }
                        if stop || history || changes {
                            let path = lab.battle_ai.save_to(
                                &sim, &plan,
                                std::path::Path::new(scene.out.as_deref().unwrap()),
                            ).expect("AI fixture journal");
                            println!("AI_JOURNAL {}", path.display());
                        }
                        lab.ui.tab = battle_ai::DECISIONS;
                    }
                    if matches!(
                        case.as_str(),
                        "section-unit"
                            | "section-unit-metric"
                            | "unit-metric"
                            | "section-unit-laser"
                    ) {
                        let (lo, hi) = sim.units.first().expect("section tank").bounds();
                        lab.tools.section.enabled = case != "unit-metric";
                        lab.tools.section.axis = 0;
                        lab.tools.section.positive = true;
                        lab.tools.metric =
                            if matches!(case.as_str(), "section-unit" | "section-unit-laser") {
                                0
                            } else {
                                1
                            };
                        lab.tools.section.anchor = std::array::from_fn(|i| (lo[i] + hi[i]) / 2);
                        if case == "section-unit-laser" {
                            let y = (lo[1] + hi[1]) / 2;
                            let z = (lo[2] + hi[2]) / 2;
                            sim.set_physics_workers(1);
                            sim.set_navigation_workers(1);
                            sim.execute_command(Command::ConfigureWeapon {
                                config: weapon_config(false, false, 1000, Delivery::Laser),
                            });
                            assert!(sim
                                .execute_command(Command::Gun(GunCommand::LabStream {
                                    origin: [lo[0] - 20, y, z],
                                    target: [hi[0] + 20, y, z],
                                    enabled: true
                                }))
                                .accepted());
                            for _ in 0..24 {
                                sim.step();
                            }
                            println!(
                                "UNIT_LASER_FIXTURE melted={} debris={}",
                                sim.thermals.melted,
                                sim.matter.debris.fragments.len()
                            );
                        }
                    }
                    if case == "melt-steel" {
                        sim.set_physics_workers(1);
                        sim.set_navigation_workers(1);
                        sim.execute_command(Command::ConfigureWeapon {
                            config: weapon_config(false, false, 1000, Delivery::Laser),
                        });
                        sim.execute_command(Command::Gun(GunCommand::LabStream {
                            origin: [350, 30, 345],
                            target: [410, 30, 345],
                            enabled: true,
                        }));
                        for _ in 0..24 {
                            sim.step();
                        }
                        println!(
                            "MELT_CAPTURE melted={} hot={}",
                            sim.heat.melted_total,
                            sim.heat.hot()
                        );
                    }
                    if case == "metric-section"
                        || case == "metric-surface"
                        || case == "metric-live"
                        || case == "metric-fragment"
                    {
                        sim.heat.deposit(
                            &sim.world,
                            &sim.matter.economy.mats,
                            [385, 31, 345],
                            12,
                            900,
                        );
                    }
                    if case.starts_with("collector-") {
                        sim.set_physics_workers(1);
                        sim.set_navigation_workers(1);
                        experiments::launch(lab.constructor.experiment.as_ref().unwrap(), &mut sim)
                            .expect("salvage scenario");
                        for _ in 0..match case.as_str() {
                            "collector-before" => 20,
                            "collector-profile" => 180,
                            _ => 900,
                        } {
                            sim.step();
                        }
                    }
                    if case.starts_with("dune-") {
                        sim.set_physics_workers(1);
                        sim.set_navigation_workers(1);
                        experiments::launch(lab.constructor.experiment.as_ref().unwrap(), &mut sim)
                            .expect("dune scenario");
                        for _ in 0..match case.as_str() {
                            "dune-during" => 35,
                            "dune-after" => 180,
                            _ => 0,
                        } {
                            sim.step();
                        }
                    }
                    if case.starts_with("water-gravity-") {
                        sim.set_physics_workers(1);
                        sim.set_navigation_workers(1);
                        for _ in 0..match case.as_str() {
                            "water-gravity-during" => 8,
                            "water-gravity-after" => 60,
                            _ => 0,
                        } {
                            sim.step();
                        }
                    }
                    let ticks = match case.as_str() {
                        "material-result" | "water-result" | "water-float" => 300,
                        "physics-wetting" => 120,
                        "physics-erosion" => 300,
                        "physics-devices" => 40,
                        "physics-dome" => 8,
                        "physics-glass" => 100,
                        _ => 0,
                    };
                    if case.starts_with("he-fragments-") {
                        sim.set_physics_workers(1);
                        sim.set_navigation_workers(1);
                        sim.execute_command(Command::ConfigureWeapon {
                            config: weapon_config(false, false, 1000, Delivery::Blast),
                        });
                        assert!(sim
                            .execute_command(Command::Gun(GunCommand::Detonate {
                                at: [392, 20, 344]
                            }))
                            .accepted());
                        for _ in 0..if case.ends_with("flight") { 16 } else { 140 } {
                            sim.step();
                        }
                        let pieces = &sim.matter.debris.fragments;
                        println!("HE_LANDING case={case} fragments={} flying={} resting={} inventory={} geometry={}",pieces.len(),pieces.iter().filter(|f|!f.resting).count(),pieces.iter().filter(|f|f.resting).count(),pieces.iter().map(|f|u64::from(f.count)).sum::<u64>(),pieces.iter().map(|f|u64::from(f.shape.count_ones())).sum::<u64>());
                        if case == "he-fragments-heat-flight" {
                            lab.tools.metric = 1;
                            lab.tools.section.enabled = true;
                            lab.tools.section.axis = 0;
                            lab.tools.section.anchor = [392, 20, 344];
                            lab.ui.tab = 30;
                            if std::env::var("RTS_LAB_CAPTURE_HEAT_STRESS").as_deref() == Ok("1") {
                                for x in 350..430 {
                                    for z in 300..380 {
                                        sim.heat.add(&sim.world, [x, 5, z], 900);
                                    }
                                }
                            }
                            println!("HE_HEAT_FIXTURE hot={}", sim.heat.hot());
                        }
                    }
                    if ticks > 0 {
                        sim.set_physics_workers(1);
                        sim.set_navigation_workers(1);
                        if case.starts_with("physics-") {
                            if let Some(plan) = &lab.constructor.experiment {
                                experiments::launch(plan, &mut sim)
                                    .expect("capture experiment input");
                            }
                        }
                        for _ in 0..ticks {
                            sim.step();
                        }
                    }
                }
                let mut replacement = fresh_scene(sim, &scene);
                if startup {
                    replacement.out = scene.out.clone();
                    replacement.all_frames = scene.all_frames;
                }
                let projection = projections.iter_mut().next().map(|mut p| {
                    std::mem::replace(
                        &mut *p,
                        Projection::Orthographic(OrthographicProjection::default_3d()),
                    )
                });
                let worker_state = sim_worker.as_deref_mut().and_then(|w| {
                    super::enter_exclusive_full(
                        w,
                        &mut scene,
                        &mut gas,
                        &mut visual,
                        &mut effects,
                        &mut profile,
                        &mut streaming,
                        runtime_log.as_deref_mut(),
                    );
                    w.take_checked_out_state()
                });
                let suspended_atmosphere = Box::new(gas.atmosphere.suspend());
                let suspended_effects = box_clone(&*effects);
                let mut lab_overrides = knobs::Overrides::new(false, true);
                lab_overrides.cli_dev_knobs = overrides.cli_dev_knobs;
                lab.saved = Some(Box::new(Suspended {
                    scene: swap_into_box(&mut *scene, replacement),
                    workshop: swap_into_box(&mut *edit, workshop),
                    panel: swap_into_box(&mut *panel, panel::Panel::new(true, false)),
                    overrides: std::mem::replace(&mut *overrides, lab_overrides),
                    pilot: std::mem::replace(&mut *pilot, pilot::Pilot::default()),
                    projection,
                    worker_state: worker_state.map(Box::new),
                    atmosphere: suspended_atmosphere,
                    effects: suspended_effects,
                }));
                for mut c in &mut cursors {
                    c.visible = true;
                    c.grab_mode = bevy::window::CursorGrabMode::None;
                }
                if !capture_fixture {
                    lab.constructor.mode = constructor::Mode::Select;
                }
                lab.constructor.pending.clear();
                lab.browser = false;
                if !battle_ai::active(&lab) {
                    lab.notice = "Лаборатория готова. Соберите сцену, выберите воздействие и нажмите Пуск · F.".into();
                } else if let Some(result) = lab.battle_ai.result() {
                    lab.notice = result.caption();
                } else if lab.battle_ai.archived() {
                    lab.notice = "Архив решений ИИ".into();
                } else if lab.ui.tab == battle_ai::DECISIONS {
                    lab.notice = "Сравнение А/Б. F5 повторяет бой с выбранными профилями.".into();
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE")
                        .is_ok_and(|s| s.starts_with("collector-"))
                {
                    let profile =
                        std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("collector-profile");
                    let centre = Vec3::new(367.0, 20.0, 336.0);
                    lab.tools.camera = Some(
                        Transform::from_translation(centre + Vec3::new(-64.0, 62.0, 90.0))
                            .looking_at(centre, Vec3::Y),
                    );
                    lab.tools.flying = true;
                    lab.tools.flight.preview = true;
                    lab.tools.flight.profile = profile;
                    scene.paused = !profile;
                    scene.realtime = true;
                    scene.acc = 0.0;
                    scene.skip_delta = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").is_ok_and(|s| s.starts_with("dune-"))
                {
                    let profile =
                        std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("dune-profile");
                    let centre = Vec3::new(360.0, 28.0, 344.0);
                    lab.tools.camera = Some(
                        Transform::from_translation(centre + Vec3::new(100.0, 95.0, 112.0))
                            .looking_at(centre, Vec3::Y),
                    );
                    lab.tools.flying = true;
                    lab.tools.flight.preview = true;
                    lab.tools.flight.profile = profile;
                    scene.paused = !profile;
                    scene.realtime = true;
                    scene.acc = 0.0;
                    scene.skip_delta = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("melt-steel")
                {
                    lab.tools.flight.preview = true;
                    scene.paused = true;
                    scene.realtime = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("replay-ui")
                {
                    scene.sim.set_physics_workers(1);
                    scene.sim.set_navigation_workers(1);
                    lab.replay
                        .start(&mut scene.sim)
                        .expect("replay fixture start");
                    let outcome = scene.sim.execute_command(Command::Sculpt {
                        at: [380, 25, 345],
                        edge: 1,
                        material: 11,
                        erase: false,
                    });
                    assert!(outcome.accepted());
                    for _ in 0..8 {
                        scene.sim.step();
                    }
                    lab.replay
                        .stop(&mut scene.sim)
                        .expect("replay fixture stop");
                    scene.paused = true;
                    scene.realtime = true;
                    scene.acc = 0.0;
                    scene.skip_delta = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("replay-effects")
                {
                    scene.sim.set_physics_workers(1);
                    scene.sim.set_navigation_workers(1);
                    scene.sim.execute_command(Command::ConfigureWeapon {
                        config: weapon_config(false, false, 1000, Delivery::Blast),
                    });
                    lab.replay
                        .start(&mut scene.sim)
                        .expect("replay effects fixture start");
                    assert!(scene
                        .sim
                        .execute_command(Command::Gun(GunCommand::Detonate { at: [380, 22, 345] }))
                        .accepted());
                    for _ in 0..8 {
                        scene.sim.step();
                    }
                    lab.replay
                        .stop(&mut scene.sim)
                        .expect("replay effects fixture stop");
                    lab.replay.seek(4).expect("replay effects fixture seek");
                    scene.paused = true;
                    scene.realtime = true;
                    scene.acc = 0.0;
                    scene.skip_delta = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").is_ok_and(|s| {
                        s == "metric-section"
                            || s == "metric-surface"
                            || s == "metric-live"
                            || s == "metric-fragment"
                    })
                {
                    lab.tools.section.enabled =
                        std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("metric-section");
                    lab.tools.section.anchor = [385, 31, 345];
                    lab.tools.selected = Some([385, 31, 345]);
                    lab.tools.metric = 1;
                    lab.tools.flight.preview = true;
                    if std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("metric-live") {
                        lab.tools.live = true;
                        lab.tools.distance = 88.0;
                    }
                    if std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("metric-fragment") {
                        let sim = &mut scene.sim;
                        let (made, returned) = sim.matter.debris.pieces_from_cells(
                            &mut sim.world,
                            &[([380, 25, 345], 3)],
                            &mut sim.matter.economy,
                            &sim.matter.tuning,
                            2,
                        );
                        assert_eq!((made, returned), (1, 0));
                        let f = &mut sim.matter.debris.fragments[0];
                        f.velocity.x = fx::Fx::from_int(2);
                        f.resting = false;
                        let centre = fragments::pos([f.position.x, f.position.y, f.position.z]);
                        lab.tools.selected = Some(centre.floor().to_array().map(|v| v as i32));
                        lab.tools.camera = Some(
                            Transform::from_translation(centre + Vec3::new(-8.0, 6.0, 8.0))
                                .looking_at(centre, Vec3::Y),
                        );
                        println!(
                            "METRIC_FRAGMENT_FIXTURE id={} material={} x={:.2} y={:.2} z={:.2}",
                            f.id, f.material, centre.x, centre.y, centre.z
                        );
                        lab.tools.metric = 6;
                    }
                    if let Some(mode) = std::env::var("RTS_LAB_CAPTURE_METRIC")
                        .ok()
                        .and_then(|v| v.parse::<u8>().ok())
                        .filter(|v| *v <= 10)
                    {
                        lab.tools.metric = mode;
                    }
                    scene.paused = true;
                    scene.realtime = true;
                    scene.acc = 0.0;
                    scene.skip_delta = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE")
                        .is_ok_and(|s| s.starts_with("water-gravity-"))
                {
                    let profile = std::env::var("RTS_LAB_CAPTURE_CASE").as_deref()
                        == Ok("water-gravity-profile");
                    let centre = Vec3::new(384.0, 22.0, 336.0);
                    lab.tools.camera = Some(
                        Transform::from_translation(centre + Vec3::new(52.0, 48.0, 66.0))
                            .looking_at(centre, Vec3::Y),
                    );
                    lab.tools.flying = true;
                    lab.tools.flight.preview = true;
                    lab.tools.flight.profile = profile;
                    scene.paused = !profile;
                    scene.realtime = true;
                    scene.acc = 0.0;
                    scene.skip_delta = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE")
                        .is_ok_and(|s| s.starts_with("walk-xray-"))
                {
                    let case = std::env::var("RTS_LAB_CAPTURE_CASE").unwrap_or_default();
                    scene.sim.set_physics_workers(1);
                    scene.sim.set_navigation_workers(1);
                    experiments::launch(
                        lab.constructor.experiment.as_ref().unwrap(),
                        &mut scene.sim,
                    )
                    .expect("walk-xray scenario");
                    let run_ticks = match case.as_str() {
                        "walk-xray-wrecks" => 155,
                        "walk-xray-bridge" => 145,
                        "walk-xray-limp" => 115,
                        _ => 125,
                    };
                    for _ in 0..run_ticks {
                        locomotion::before_tick(&mut lab, &mut scene.sim);
                        let t0 = std::time::Instant::now();
                        scene.sim.step();
                        locomotion::after_tick(&mut lab, &scene.sim, t0.elapsed().as_micros());
                    }
                    if case == "walk-xray-bridge" {
                        let centre = Vec3::new(480.0, 42.0, 324.0);
                        lab.tools.camera = Some(
                            Transform::from_translation(centre + Vec3::new(-145.0, 108.0, 156.0))
                                .looking_at(centre, Vec3::Y),
                        );
                        lab.tools.flying = true;
                        lab.tools.flight.preview = true;
                    } else if let Some(u) = scene.sim.units.first() {
                        let (eye, centre) = locomotion::ideal_camera_frame(u);
                        lab.tools.camera = Some(Transform::from_translation(eye).looking_at(centre, Vec3::Y));
                        lab.tools.flying = true;
                        lab.tools.flight.preview = true;
                    }
                    scene.paused = true;
                    scene.realtime = true;
                    scene.acc = 0.0;
                    scene.skip_delta = true;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("surround")
                {
                    scene.view = 6;
                    edit.zoom = 0.82;
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").is_ok_and(|v| v.starts_with("fps-"))
                {
                    let case = std::env::var("RTS_LAB_CAPTURE_CASE").unwrap();
                    let target = Vec3::new(384.0, 26.0, 400.0);
                    lab.tools.camera = Some(
                        Transform::from_translation(Vec3::new(324.0, 70.0, 494.0))
                            .looking_at(target, Vec3::Y),
                    );
                    live_tools::action(&mut lab, &mut scene, LabAction::LiveTools);
                    live_tools::action(
                        &mut lab,
                        &mut scene,
                        LabAction::LiveTool(if case.starts_with("fps-water") {
                            2
                        } else if case.starts_with("fps-fire") {
                            3
                        } else if case.starts_with("fps-mg") {
                            5
                        } else if case.starts_with("fps-he") {
                            6
                        } else if case.starts_with("fps-ap") {
                            7
                        } else {
                            4
                        }),
                    );
                    lab.tools.flight.preview = true;
                    lab.tools.flight.profile = case.ends_with("profile");
                    if case == "fps-water-profile" {
                        lab.tools.point = true;
                    }
                    lab.tools.flight.captured = case != "fps-menu";
                    lab.tools.flight.request = false;
                    lab.tools.flight.trigger_ready = true;
                    let pose = lab.tools.camera.unwrap();
                    if case != "fps-menu" {
                        if let Some((at, origin)) = live_tools::target(
                            &lab,
                            &scene,
                            Ray3d::new(pose.translation, pose.forward()),
                        ) {
                            for _ in 0..if case == "fps-fire" { 6 } else { 1 } {
                                effects.before(&scene.sim);
                                live_tools::action(
                                    &mut lab,
                                    &mut scene,
                                    LabAction::LiveApply(at, origin),
                                );
                                live_tools::tick(&mut lab, &mut scene);
                                scene.sim.step();
                                effects.capture(&scene.sim);
                            }
                        }
                    }
                    scene.paused = !case.ends_with("profile");
                    if case == "fps-overview" {
                        lab.constructor.pending.push(LabAction::Frame);
                    }
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("live-tools")
                {
                    let p = Vec3::new(378.0, 24.0, 398.0);
                    lab.tools.camera = Some(
                        Transform::from_translation(p + Vec3::new(-30.0, 28.0, 38.0))
                            .looking_at(p, Vec3::Y),
                    );
                    live_tools::action(&mut lab, &mut scene, LabAction::LiveTools);
                    live_tools::action(&mut lab, &mut scene, LabAction::LiveTool(2));
                    lab.tools.point = true;
                    for i in 0..16 {
                        live_tools::action(
                            &mut lab,
                            &mut scene,
                            LabAction::LiveApply([374 + i / 4, 40, 398], [350, 50, 430]),
                        );
                        live_tools::tick(&mut lab, &mut scene);
                        scene.sim.step();
                    }
                }
                if capture_fixture
                    && std::env::var("RTS_LAB_CAPTURE_CASE").as_deref() == Ok("fragment-inspector")
                {
                    let sim = &mut scene.sim;
                    sim.world.queue_transfer(voxel::Edit::put(384, 16, 336, 7));
                    sim.world.flush_transfers();
                    let (made, returned) = sim.matter.debris.pieces_from_cells(
                        &mut sim.world,
                        &[([384, 20, 336], 3)],
                        &mut sim.matter.economy,
                        &sim.matter.tuning,
                        2,
                    );
                    assert_eq!((made, returned), (1, 0));
                    for _ in 0..30 {
                        sim.step();
                    }
                    let f = &sim.matter.debris.fragments[0];
                    let centre = Vec3::from(
                        [f.position.x, f.position.y, f.position.z]
                            .map(|v| v.raw() as f32 / fx::ONE_RAW as f32),
                    );
                    let origin = centre + Vec3::new(5.0, 4.0, 7.0);
                    let direction = (centre - origin).normalize();
                    let hit = fragments::picking::pick_visible(
                        &scene,
                        Ray3d::new(origin, Dir3::new(direction).unwrap()),
                        f32::INFINITY,
                        &sections,
                    )
                    .expect("steel fragment probe");
                    let at = centre.floor().to_array().map(|v| v as i32);
                    tools::inspector::select(&mut lab, &scene, at);
                    lab.tools.fragment = Some(hit);
                    lab.tools.probe_stamp = None;
                    lab.tools.probe_direction = Some(direction);
                    tools::inspector::refresh(&mut lab, &scene);
                    lab.tools.camera =
                        Some(Transform::from_translation(origin).looking_at(centre, Vec3::Y));
                    lab.tools.flying = true;
                    println!(
                        "FRAGMENT_PROBE id={} material={} label_steel={}",
                        hit.id,
                        scene.sim.matter.debris.fragments[0].material,
                        lab.tools.probe.contains("Сталь · ID 3")
                    );
                }
                // Explicit native QA options apply to every stock capture fixture.
                if capture_fixture {
                    if let Some(mode)=std::env::var("RTS_LAB_CAPTURE_METRIC").ok().and_then(|v|v.parse::<u8>().ok()).filter(|m|*m<=10) { lab.tools.metric=mode; lab.ui.tab=30; }
                    if let Some(axis)=std::env::var("RTS_LAB_CAPTURE_SECTION_AXIS").ok().and_then(|v|v.parse::<u8>().ok()).filter(|a|*a<3) {
                        lab.tools.section.enabled=true;lab.tools.section.axis=axis;lab.tools.section.offset=0;
                        if let Some(at)=std::env::var("RTS_LAB_CAPTURE_SECTION_AT").ok().and_then(|v|v.parse::<i32>().ok()) {lab.tools.section.anchor[axis as usize]=at;}
                    }
                    if std::env::var("RTS_LAB_CAPTURE_LIVE").as_deref()==Ok("1") {lab.tools.live=true;}
                    if std::env::var("RTS_LAB_CAPTURE_ACTIVE").as_deref()==Ok("1") {
                        scene.paused=false;scene.realtime=true;
                        println!("METRIC_ACTIVE_START tick={} mode={} live={}",scene.sim.tick,lab.tools.metric,lab.tools.live);
                    }
                }
                transition = true;
            }
        }
    }
    if !lab.active() {
        lab.cancel_training_battle();
        return;
    }
    if lab_navigation == Some(LabAction::Back) {
        lab.cancel_training_battle();
        lab.training_open = false;
    } else if keys.just_pressed(KeyCode::F9)
        || (!lab.training_open
            && lab.training_sample.is_some()
            && keys.just_pressed(KeyCode::Escape))
        || inputs.iter().any(|(action, interaction)| {
            *action == LabAction::Training && *interaction == Interaction::Pressed
        })
    {
        keys.reset(KeyCode::F9);
        keys.reset(KeyCode::Escape);
        lab.cancel_training_battle();
        lab.training_open = !lab.training_open;
        return;
    } else if lab.training_open && lab.training_sample.is_none() {
        return;
    }
    let mut replay_effects = None;
    let mut restored_atmosphere = None;
    let mut replay_restored = false;
    let supersedes_seek = |action| matches!(action,
        LabAction::ReplaySeek(_) | LabAction::ReplayJump(_) | LabAction::ReplayLeave | LabAction::Back
        | LabAction::Watch(training::WatchAction::Decision(_) | training::WatchAction::TacticChoice(_)
            | training::WatchAction::SupportFrame(_)
            | training::WatchAction::SupportEvent));
    let replay_action = lab_navigation.is_some_and(supersedes_seek)
        || lab.constructor.pending.iter().copied().any(supersedes_seek)
        || inputs.iter().any(|(action, interaction)| {
            *interaction == Interaction::Pressed && supersedes_seek(*action)
        });
    if replay_action {
        lab.cancel_training_battle();
    }
    let defer_seek = lab.replay.target.is_some() && replay_action;
    if !replay_action && !menu.as_ref().is_some_and(|m| m.shown())
        && lab.replay.live_waiting() && lab.replay.can_play()
    {
        lab.replay_motion(&mut scene, LabAction::ReplayPlay);
    }
    match if defer_seek || menu.as_ref().is_some_and(|m| m.shown()) { Ok(None) } else { lab.replay.advance() } {
        Ok(Some((sim, restored_effects))) => {
            if scene.generation < u64::MAX - 1 {
                let previous = std::mem::replace(&mut scene.sim, sim);
                // Free the old voxel world off the frame thread. Keep at most
                // one old scene pending if the player keeps scrubbing.
                if lab.retired_replay_scene.as_ref().is_none_or(Task::is_finished) {
                    if let Some(pool) = AsyncComputeTaskPool::try_get() {
                        lab.retired_replay_scene = Some(pool.spawn(async move { drop(previous) }));
                    }
                }
                scene.generation += 1;
                scene.paused = true;
                scene.frame = scene.sim.tick;
                scene.skip_delta = true;
                scene.acc = 0.0;
                scene.previous_shell = None;
                lab.sampled = None;
                lab.training_watch.step_review = lab.replay.step_review.take().unwrap_or_default();
                lab.notice = format!("Показан тик {}", scene.sim.tick);
                transition = true;
                replay_effects = Some(Box::new(restored_effects));
                let capture_decision = lab.training_capture.then(training::capture_decision).flatten();
                if let Some(keep_camera) = lab.training_replay_pending.take() {
                    lab.training_watch.has_supports = scene.sim.units.iter().any(|unit| !unit.motion.rigs().is_empty());
                    let legs = locomotion::training_walker(&scene.sim)
                        .map_or(0, |actor| scene.sim.units[actor].motion.rigs().len());
                    lab.training_watch.set_support_leg_count(legs);
                    lab.training_watch.has_battle = scene.sim.battle_mode()
                        && lab.training_sample.as_ref().is_some_and(|sample| !sample.walking);
                    if lab.training_capture {
                        if lab.training_watch.has_supports && std::env::var_os("RTS_ML_CAPTURE_WATCH_SUPPORTS").is_some() {
                            lab.training_watch.show_supports = true;
                        }
                        if !keep_camera {
                            if let Some(leg) = std::env::var("RTS_ML_CAPTURE_SUPPORT_LEG").ok()
                                .and_then(|value| value.parse::<usize>().ok()).and_then(|leg| leg.checked_sub(1))
                            {
                                lab.training_watch.focus_support_leg(leg);
                            }
                        }
                        if lab.training_watch.has_battle && std::env::var_os("RTS_ML_CAPTURE_WATCH_DECISIONS").is_some() {
                            lab.training_watch.show_decisions = true;
                        }
                        if !lab.training_watch.show_metrics
                            && std::env::var_os("RTS_ML_CAPTURE_WATCH_METRICS").is_some()
                        {
                            lab.training_watch.command = Some(training::WatchAction::Metrics);
                        }
                    }
                    if !keep_camera {
                        lab.frame_overview(&mut scene, &mut edit, battle_ai::CAMERA_ZOOM);
                    }
                    if let Some(sample) = &lab.training_sample {
                        println!("TRAINING_DUEL {}", sample.label);
                    }
                    let capture_paused = lab.training_capture
                        && !lab.training_capture_play()
                        && lab.training_sample.as_ref().is_some_and(|sample| {
                            sample.archived()
                                || std::env::var("RTS_LAB_CAPTURE_CASE").as_deref()
                                    == Ok(training::CAPTURE_LOOPLAB_LIVE)
                        });
                    if let Some(from) = capture_decision {
                        lab.replay.comparison_pause = false;
                        let forward = from >= 0;
                        let (action, tick) = if std::env::var_os("RTS_ML_CAPTURE_SUPPORT_EVENT").is_some() {
                            (training::WatchAction::SupportEvent, training::support_event_target(&lab))
                        } else if std::env::var_os("RTS_ML_CAPTURE_WATCH_FRAME").is_some() {
                            if !lab.training_watch.support_camera_locked {
                                lab.training_watch.command = Some(training::WatchAction::SupportCamera);
                            }
                            (training::WatchAction::SupportFrame(forward), training::support_frame_target(&lab, forward))
                        } else if let Some(slot) = std::env::var("RTS_ML_CAPTURE_TACTIC_CHOICE")
                            .ok().and_then(|value| value.parse().ok())
                        {
                            (training::WatchAction::TacticChoice(slot), training::tactic_choice_target(&lab, slot))
                        } else {
                            (training::WatchAction::Decision(forward), training::decision_target(&lab, forward))
                        };
                        if let Some(tick) = tick {
                            println!("TRAINING_DECISION_JUMP tick={tick}");
                            lab.constructor.pending.push(LabAction::Watch(action));
                        } else {
                            eprintln!("TRAINING_DECISION_ERROR no adjacent decision in this recording");
                            lab.training_capture_ready = true;
                        }
                    } else if lab.replay.comparison_pause || capture_paused {
                        if lab.training_capture {
                            lab.training_capture_ready = true;
                            if lab.replay.comparison_pause {
                                println!("TRAINING_PAIR_READY tick={} state_hash={}", scene.sim.tick, scene.sim.state_hash());
                            }
                        }
                    } else if lab.training_capture_play() || lab.training_sample.is_some() {
                        lab.replay_motion(&mut scene, LabAction::ReplayPlay);
                    } else if lab.training_capture {
                        lab.training_capture_ready = true;
                    }
                } else if capture_decision.is_some() {
                    println!("TRAINING_DECISION_READY tick={} state_hash={}", scene.sim.tick, scene.sim.state_hash());
                    lab.training_capture_ready = true;
                }
                replay_restored = true;
            } else {
                lab.notice = "Исчерпан номер сцены".into();
            }
        }
        Ok(None) => {}
        Err(e) => {
            lab.replay.cancel();
            if lab.training_replay_pending.take().is_some() {
                lab.report_playback_failure(e);
            } else {
                lab.report_replay_error(e);
            }
        }
    }
    if !lab.training_open {
        parameters::keyboard(&mut lab, &mut keys);
    }
    let mut actions = std::mem::take(&mut lab.constructor.pending);
    actions.extend(lab_navigation);
    actions.extend(
        inputs
            .iter()
            .filter(|(_, i)| **i == Interaction::Pressed)
            .map(|(a, _)| *a),
    );
    if keys.just_pressed(KeyCode::Escape) {
        if lab.ui.help {
            lab.ui.help = false;
        } else if lab.browser {
            lab.browser = false;
        } else if lab.constructor.voxel_editing() {
            actions.push(LabAction::VoxelFinish(true));
        } else if lab.tools.live {
            actions.push(LabAction::LiveTools);
        } else if lab.constructor.mode != constructor::Mode::Select {
            lab.constructor.mode = constructor::Mode::Select;
            lab.constructor.hover = None;
        } else {
            lab.constructor.selected = None;
        }
    }
    for (key, action) in [
        (
            KeyCode::KeyF,
            if lab.constructor.voxel_editing() {
                LabAction::Frame
            } else {
                LabAction::Fire
            },
        ),
        (KeyCode::NumpadDecimal, LabAction::Frame),
        (KeyCode::F5, LabAction::Repeat),
        (KeyCode::Space, if lab.replay.position.is_none()
            && battle_ai::active(&lab) && lab.ui.tab == battle_ai::DECISIONS {
            LabAction::AiPlay
        } else {
            LabAction::Pause
        }),
        (KeyCode::KeyV, LabAction::Tool(0)),
        (KeyCode::KeyI, LabAction::Tool(4)),
        (KeyCode::KeyG, LabAction::Tool(1)),
        (KeyCode::KeyB, LabAction::AddPart),
        (KeyCode::KeyT, LabAction::Aim),
        (KeyCode::KeyQ, LabAction::Turn(-1)),
        (KeyCode::KeyE, LabAction::Turn(1)),
        (KeyCode::KeyR, LabAction::Turn(1)),
        (KeyCode::PageUp, if lab.training_sample.is_some() {
            LabAction::Watch(training::WatchAction::Previous)
        } else { LabAction::Elevation(1) }),
        (KeyCode::PageDown, if lab.training_sample.is_some() {
            LabAction::Watch(training::WatchAction::Next)
        } else { LabAction::Elevation(-1) }),
        (KeyCode::Delete, LabAction::Delete),
        (KeyCode::F1, LabAction::Help),
        (KeyCode::Home, LabAction::Frame),
        (KeyCode::F6, LabAction::StandView),
        (KeyCode::F7, LabAction::SectionToggle),
        (KeyCode::F8, LabAction::Tab(locomotion::TAB_LOCOMOTION)),
        (KeyCode::BracketLeft, LabAction::TimeScaleStep(-1)),
        (KeyCode::BracketRight, LabAction::TimeScaleStep(1)),
        (KeyCode::Backslash, LabAction::TimeScale(1000)),
        (KeyCode::F2, LabAction::LiveTools),
    ] {
        if keys.just_pressed(key) {
            actions.push(action);
        }
        keys.reset(key);
    }
    if keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight) {
        if keys.just_pressed(KeyCode::KeyD) {
            actions.push(LabAction::Duplicate);
        }
        if keys.just_pressed(KeyCode::KeyS) {
            actions.push(LabAction::SaveScene);
        }
    }
    if lab.ui.tab == battle_ai::DECISIONS && !lab.ui.help && !lab.browser {
        for (key, delta) in [(KeyCode::ArrowLeft, -1), (KeyCode::ArrowRight, 1)] {
            if keys.just_pressed(key) {
                let shift = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
                actions.push(if delta == 1 && shift {
                    LabAction::AiStepDecision
                } else {
                    LabAction::AiHistory(delta)
                });
            }
            keys.reset(key);
        }
    }
    // Consume editor shortcuts before the range/weapon handlers.
    for key in [
        KeyCode::Escape,
        KeyCode::KeyD,
        KeyCode::KeyS,
        KeyCode::KeyW,
        KeyCode::KeyA,
        KeyCode::KeyZ,
        KeyCode::KeyX,
        KeyCode::KeyP,
        KeyCode::Enter,
    ] {
        if key != KeyCode::Escape || !lab.training_open {
            keys.reset(key);
        }
    }
    for action in actions {
        if lab.training_open
            && !lab.watch_playback_action(action)
            && !matches!(action, LabAction::Watch(_))
        {
            continue;
        }
        if !ui::enabled(&lab, action) {
            continue;
        }
        let action = match action {
            LabAction::Watch(training::WatchAction::Decision(forward)) => {
                let Some(tick) = training::decision_target(&lab, forward) else { continue };
                LabAction::ReplaySeek(tick)
            }
            LabAction::Watch(training::WatchAction::TacticChoice(slot)) => {
                let Some(tick) = training::tactic_choice_target(&lab, slot) else { continue };
                LabAction::ReplaySeek(tick)
            }
            LabAction::Watch(training::WatchAction::SupportFrame(forward)) => {
                let Some(tick) = training::support_frame_target(&lab, forward) else { continue };
                LabAction::ReplaySeek(tick)
            }
            LabAction::Watch(training::WatchAction::SupportEvent) => {
                let Some(tick) = training::support_event_target(&lab) else { continue };
                LabAction::ReplaySeek(tick)
            }
            LabAction::Watch(command) => {
                lab.training_watch.command = Some(command);
                continue;
            }
            action => action,
        };
        if action == LabAction::Back {
            lab.training_sample = None;
            lab.training_sample_done = None;
            if lab.replay.recording {
                let _ = lab.replay.stop(&mut scene.sim);
            }
            lab.replay.leave();
            let generation = scene
                .generation
                .checked_add(1)
                .expect("reserved scene generation");
            let mut saved = lab.saved.take().expect("active session");
            saved
                .panel
                .rebind_generation(saved.scene.generation, generation);
            saved.pilot.rebind_generation(generation);
            saved.scene.generation = generation;
            saved.scene.skip_delta = true;
            saved.scene.acc = 0.0;
            if let Some(mut ws) = saved.worker_state {
                ws.rebind_epoch(generation.saturating_add(1));
                if let Some(w) = sim_worker.as_deref_mut() {
                    w.restore_checked_out_state(*ws);
                }
            }
            restore_from_box(&mut *scene, saved.scene);
            restore_from_box(&mut *edit, saved.workshop);
            restore_from_box(&mut *panel, saved.panel);
            *overrides = saved.overrides;
            *pilot = saved.pilot;
            replay_effects = Some(saved.effects);
            restored_atmosphere = Some(saved.atmosphere);
            if let Some(p) = saved.projection {
                for mut current in &mut projections {
                    *current = p.clone();
                }
            }
            for mut c in &mut cursors {
                c.visible = !pilot.active();
                c.grab_mode = if pilot.active() {
                    bevy::window::CursorGrabMode::Locked
                } else {
                    bevy::window::CursorGrabMode::None
                };
            }
            lab.step_requested = false;
            lab.launch.clear();
            lab.battle_ai.cancel_step();
            transition = true;
            break;
        }
        if !lab.constructor.voxel_allowed(action)
            && !matches!(action, LabAction::ToolbarPage(_))
            && !lab.watch_playback_action(action)
        {
            lab.notice = "Завершите редактирование детали кнопкой «Готово» или «Отмена»".into();
            continue;
        }
        let replay_view_action = matches!(
            action,
            LabAction::Tab(31)
                | LabAction::Tab(30)
                | LabAction::Tab(32)
                | LabAction::Tab(14)
                | LabAction::Tab(3)
                | LabAction::Tab(16)
                | LabAction::Tab(21)
                | LabAction::TimeScale(_)
                | LabAction::TimeScaleStep(_)
                | LabAction::LocoXray(_)
                | LabAction::LocoFocusCycle
                | LabAction::LocoFollowCamera
                | LabAction::Frame
                | LabAction::Camera
                | LabAction::Help
                | LabAction::SectionToggle
                | LabAction::SectionShift(_)
                | LabAction::SectionFocus
                | LabAction::SectionAxis(_)
                | LabAction::SectionSide
                | LabAction::Metric(_)
                | LabAction::MetricScale
                | LabAction::ToolbarPage(_)
                | LabAction::Tool(4)
                | LabAction::ProbeMove(_, _)
                | LabAction::ClearProbe
                | LabAction::ProbeFocus
                | LabAction::Grid
        );
        if lab.replay.target.is_some()
            && !replay_view_action
            && !matches!(
                action,
                LabAction::ReplaySeek(_) | LabAction::ReplayJump(_) | LabAction::ReplayLeave
            )
        {
            lab.notice = "Дождитесь окончания перемотки".into();
            continue;
        }
        if lab.replay.position.is_some()
            && !lab.replay.recording
            && !matches!(
                action,
                LabAction::ReplayStart
                    | LabAction::ReplaySeek(_)
                    | LabAction::ReplayJump(_)
                    | LabAction::ReplaySave
                    | LabAction::ReplayOpen
                    | LabAction::ReplayBrowse(_)
                    | LabAction::ReplayPlay
                    | LabAction::ReplayLeave
            )
            && !replay_view_action
            && !matches!(action, LabAction::Pause | LabAction::Step)
        {
            lab.notice = "Режим записи: используйте «Воспроизвести» или «Продолжить отсюда»".into();
            continue;
        }
        if !matches!(action, LabAction::ToolbarPage(_)) && !live_tools::allowed(&lab, action) {
            lab.notice = "Завершите режим «Живые инструменты» кнопкой «Готово» или Esc".into();
            continue;
        }
        if lab.tools.live
            && !(lab.replay.position.is_some()
                && (replay_view_action || matches!(action, LabAction::Pause | LabAction::Step)))
            && !matches!(
                action,
                LabAction::LiveApply(_, _)
                    | LabAction::LiveRelease
                    | LabAction::ReplayStart
                    | LabAction::ReplaySeek(_)
                    | LabAction::ReplayJump(_)
                    | LabAction::ReplayPlay
                    | LabAction::ReplayLeave
                    | LabAction::ReplaySave
                    | LabAction::ReplayOpen
                    | LabAction::ReplayBrowse(_)
            )
        {
            live_tools::stop(&mut lab, &mut scene);
            lab.tools.live_tick = None;
        }
        let before = lab.recipe;
        if !matches!(action, LabAction::EditNumber(_) | LabAction::ApplyNumber) {
            lab.ui.editing = None;
            lab.ui.edit_error = None;
        }
        let mut rebuild = false;
        let mut fire = false;
        match action {
            LabAction::ReplayStart => match {
                if battle_ai::active(&lab)
                    && scene.sim.battle.phase == sim_core::blast::battle::Phase::Setup
                    && lab.launch.is_empty()
                {
                    lab.battle_ai.prepare_run(&mut scene.sim);
                }
                lab.replay.start(&mut scene.sim)
            } {
                Ok(()) => {
                    lab.training_sample = None;
                    lab.training_sample_done = None;
                    lab.notice = "Запись начата".into();
                }
                Err(e) => lab.notice = e,
            },
            LabAction::ReplayStop => match lab.replay.stop(&mut scene.sim) {
                Ok(()) => {
                    scene.paused = true;
                    lab.notice = "Запись остановлена; перемещайте ползунок".into();
                }
                Err(e) => lab.notice = e,
            },
            LabAction::ReplaySave => {
                lab.notice = lab.replay.save().map_or_else(
                    |e| format!("Не удалось сохранить: {e}"),
                    |p| format!("Запись сохранена: {p}"),
                );
            }
            LabAction::ReplayOpen | LabAction::ReplayBrowse(_) => {
                let delta = if let LabAction::ReplayBrowse(d) = action {
                    d
                } else {
                    0
                };
                match lab.replay.open(delta) {
                    Ok(path) => {
                        lab.training_sample = None;
                        lab.training_sample_done = None;
                        let start = lab.replay.bounds().unwrap().0;
                        scene.paused = true;
                        lab.step_requested = false;
                        lab.launch.clear();
                        lab.observing = false;
                        lab.tools.live_target = None;
                        match lab.replay.seek(start) {
                            Ok(()) => lab.notice = format!("Открыта запись: {path}"),
                            Err(e) => lab.notice = e,
                        }
                    }
                    Err(e) => lab.notice = format!("Не удалось открыть запись: {e}"),
                }
            }
            LabAction::ReplayPlay => lab.replay_motion(&mut scene, action),
            LabAction::Pause | LabAction::Step if lab.replay.position.is_some() => {
                lab.replay_motion(&mut scene, action);
            }
            LabAction::ReplayLeave => {
                lab.replay.leave();
                lab.training_watch.step_review.clear(&mut scene.sim);
                lab.training_sample = None;
                lab.training_sample_done = None;
                lab.battle_ai.cancel_step();
                if battle_ai::active(&lab) && scene.sim.battle_ai_trace().is_none() {
                    lab.battle_ai.reset();
                }
                scene.paused = true;
                lab.notice = "Можно продолжить симуляцию с текущего состояния".into();
            }
            LabAction::ReplaySeek(tick) => {
                lab.training_sample_done = None;
                lab.training_watch.failed_playback = false;
                scene.paused = true;
                lab.step_requested = false;
                lab.launch.clear();
                lab.observing = false;
                lab.tools.live_target = None;
                let support_trace = lab.watching_training_replay() && lab.training_watch.show_supports;
                let battle_trace = lab.watching_training_replay() && lab.training_watch.show_decisions;
                match lab.replay.seek_with_traces(tick, support_trace, battle_trace) {
                    Ok(()) => lab.training_watch.error.clear(),
                    Err(error) => lab.report_replay_error(error),
                }
            }
            LabAction::ReplayJump(delta) => {
                lab.training_sample_done = None;
                lab.training_watch.failed_playback = false;
                if let Some((a, b)) = lab.replay.bounds() {
                    let at = lab
                        .replay
                        .target
                        .or(lab.replay.position)
                        .unwrap_or(scene.sim.tick);
                    let target = if delta == i32::MIN {
                        a
                    } else if delta == i32::MAX {
                        b
                    } else {
                        (i64::from(at) + i64::from(delta)).clamp(i64::from(a), i64::from(b)) as u32
                    };
                    scene.paused = true;
                    lab.step_requested = false;
                    lab.launch.clear();
                    lab.observing = false;
                    lab.tools.live_target = None;
                    let support_trace = lab.watching_training_replay() && lab.training_watch.show_supports;
                    let battle_trace = lab.watching_training_replay() && lab.training_watch.show_decisions;
                    match lab.replay.seek_with_traces(target, support_trace, battle_trace) {
                        Ok(()) => lab.training_watch.error.clear(),
                        Err(error) => lab.report_replay_error(error),
                    }
                }
            }
            LabAction::SectionToggle => section::toggle(&mut lab, &scene),
            LabAction::SectionShift(delta) => section::shift(&mut lab, delta),
            LabAction::SectionFocus => section::focus(&mut lab, &scene),
            LabAction::SectionAxis(axis) => lab.tools.section.set_axis(axis),
            LabAction::SectionSide => lab.tools.section.positive = !lab.tools.section.positive,
            LabAction::Metric(mode) => {
                lab.tools.metric = mode.min(10);
            }
            LabAction::MetricScale => {
                lab.tools.metric_scale = match lab.tools.metric_scale {
                    1 => 2,
                    2 => 4,
                    _ => 1,
                }
            }
            LabAction::LiveTools
            | LabAction::LiveTool(_)
            | LabAction::LivePoint
            | LabAction::LivePower(_)
            | LabAction::LiveApply(_, _)
            | LabAction::LiveRelease
            | LabAction::LiveCapture
            | LabAction::LiveSpeed(_)
            | LabAction::LiveLook(_)
            | LabAction::LiveFov(_) => {
                live_tools::action(&mut lab, &mut scene, action);
                configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
            }
            LabAction::BeginVoxelEdit | LabAction::Tab(17) => {
                let l = &mut *lab;
                match l
                    .constructor
                    .action(LabAction::BeginVoxelEdit, &l.definition, &mut l.recipe)
                {
                    Ok((changed, message)) => {
                        rebuild = changed;
                        l.ui.tab = 17;
                        l.notice = message;
                        if changed {
                            if let Some(item) = l
                                .constructor
                                .selected
                                .and_then(|i| l.constructor.placed.get(i))
                            {
                                if let Some(b) =
                                    item.element.blocks.iter().find(|b| b.material != 0)
                                {
                                    l.tools.selected =
                                        Some(modding::laboratory::catalog::voxels::world_cell(
                                            item, b.min,
                                        ));
                                    let rotation = Quat::from_rotation_y(
                                        -(item.turns as f32) * std::f32::consts::FRAC_PI_2,
                                    );
                                    l.tools.probe_direction =
                                        Some(rotation * Vec3::new(6.0, -5.0, 6.0).normalize());
                                    orbit::frame(l);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        l.notice = e;
                        continue;
                    }
                }
            }
            LabAction::Tool(4) => {
                lab.constructor.mode = constructor::Mode::Inspect;
                lab.constructor.hover = None;
                lab.constructor.selected = None;
                lab.ui.tab = 14;
                lab.browser = false;
                lab.notice = "Пипетка: ЛКМ — выбрать куб мира 10 × 10 × 10 см".into();
            }
            LabAction::ProbeMove(axis, delta) => {
                tools::inspector::shift(&mut lab, &scene, axis as usize, delta)
            }
            LabAction::ProbeFocus => {
                if lab.constructor.voxel_editing() {
                    orbit::frame(&mut lab)
                } else {
                    tools::inspector::focus(&mut lab)
                }
            }
            LabAction::ClearProbe => {
                lab.tools.selected = None;
                lab.tools.falling = None;
                lab.tools.fragment = None;
                lab.tools.probe_stamp = None;
                lab.tools.probe = "Выберите кубик кликом в сцене".into();
            }
            LabAction::SurfaceSnap => {
                let v = lab.constructor.workspace.surface_snap.unwrap_or(true);
                lab.constructor.workspace.surface_snap = Some(!v);
                lab.constructor.revision += 1;
            }
            LabAction::AllowOverlap => {
                lab.constructor.workspace.allow_overlap = !lab.constructor.workspace.allow_overlap;
                lab.constructor.revision += 1;
            }
            LabAction::Flying => {
                lab.tools.flying = !lab.tools.flying;
                lab.tools.camera = None;
            }
            LabAction::BrushSize(delta) => {
                lab.tools.edge = (lab.tools.edge as i32 + delta).clamp(1, 8) as u32;
            }
            LabAction::BrushDistance(delta) => {
                lab.tools.distance = (lab.tools.distance + delta as f32 * 4.0).clamp(4.0, 256.0);
            }
            LabAction::Sculpt(at, erase) => {
                let material = lab.constructor.material(&lab.definition, lab.recipe);
                let outcome = scene.sim.execute_command(Command::Sculpt {
                    at,
                    edge: lab.tools.edge,
                    material,
                    erase,
                });
                if outcome == sim_core::blast::battle::commands::Outcome::Queued {
                    lab.step_requested = true;
                }
                lab.tools.last_tick = Some(scene.sim.tick);
            }
            LabAction::DeviceAt(kind, at) => {
                if lab.constructor.workspace.devices.len()
                    >= modding::lab_tools::Tuning::stock().devices
                {
                    lab.notice = "Достигнут лимит устройств".into();
                    continue;
                }
                let turns = lab.constructor.turns;
                lab.constructor
                    .workspace
                    .devices
                    .push(modding::lab_tools::Device {
                        kind,
                        at,
                        turns,
                        work: 0,
                        dug: 0,
                        container: None,
                        collector: (kind == modding::lab_tools::DeviceKind::Collector)
                            .then(|| modding::lab_tools::Collector::at(at)),
                    });
                lab.constructor.revision += 1;
                rebuild = true;
            }
            LabAction::ReturnConstruction => {
                let l = &mut *lab;
                match l.constructor.return_scene(&mut l.recipe) {
                    Ok(()) => {
                        rebuild = true;
                        if let Some(step) = lab.constructor.workspace.editor_step {
                            lab.definition.editor_step = step;
                        }
                        lab.ui.tab = 0;
                        lab.browser = false;
                        lab.notice = "Вернулись к вашей сборке и её воздействиям".into();
                    }
                    Err(e) => {
                        lab.notice = e;
                        continue;
                    }
                }
            }
            LabAction::PickEvent(i) | LabAction::PlaceEvent(i, _) => {
                match events::action(&mut lab, action, &mut scene) {
                    Ok(changed) => {
                        rebuild = changed;
                        configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
                    }
                    Err(e) => {
                        lab.notice = e;
                        continue;
                    }
                }
                let _ = i;
            }
            LabAction::LocalCharge(local) => {
                let before = lab.constructor.workspace.clone();
                if let Some(source) = sources::active_mut(&mut lab) {
                    source.detonate = local;
                    if local {
                        source.binding = None;
                    }
                }
                if let Err(e) = sources::arm(&lab, &mut scene) {
                    lab.constructor.workspace = before;
                    lab.notice = e;
                    continue;
                }
                scenario::sync_sources(&mut lab);
                lab.constructor.revision += 1;
                if !local {
                    lab.constructor.mode = constructor::Mode::Aim;
                    lab.notice = "Выберите цель выстрела кликом, затем нажмите F".into();
                }
            }
            LabAction::Source(_)
            | LabAction::AddSource
            | LabAction::RemoveSource
            | LabAction::BindSource(_)
            | LabAction::SourcePosition
            | LabAction::SourceAt(_) => match sources::action(&mut lab, action, &mut scene) {
                Ok(changed) => {
                    rebuild = changed;
                    configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
                }
                Err(e) => {
                    lab.notice = e;
                    continue;
                }
            },
            LabAction::ScenarioInput(_)
            | LabAction::ScenarioAdd(_)
            | LabAction::ScenarioRemove
            | LabAction::ScenarioMove(_)
            | LabAction::ScenarioAt(_)
            | LabAction::Device(_)
            | LabAction::RemoveDevice => match scenario::action(&mut lab, action, &scene) {
                Ok(changed) => rebuild = changed,
                Err(e) => {
                    lab.notice = e;
                    continue;
                }
            },
            LabAction::EditNumber(_)
            | LabAction::ApplyNumber
            | LabAction::CancelNumber
            | LabAction::SetNumber(_, _)
            | LabAction::AdjustNumber(_, _) => {
                match parameters::action(&mut lab, action, &mut scene) {
                    Ok(changed) => {
                        rebuild = changed;
                        configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
                    }
                    Err(e) => {
                        lab.notice = e;
                        continue;
                    }
                }
            }
            LabAction::Category(category) => {
                lab.ui.category = category;
                lab.ui.page = 0;
                lab.notice = match category {
                    7 => "Выберите воздействие и точку в сцене. F — запуск.".into(),
                    8 => "Выберите сценарий. F — запуск.".into(),
                    9 => "Выберите трассу, затем шасси в инспекторе. F — запуск.".into(),
                    battle_ai::CATEGORY => "Выберите бой. Сравнение сторон откроется справа.".into(),
                    _ => format!("Выберите карточку и поставьте объект в сцене. Шаг сетки {}.", lab.definition.editor_step),
                };
            }
            LabAction::Page(delta) => {
                lab.ui.page = (lab.ui.page as i32 + delta).max(0) as usize;
            }
            LabAction::Tab(tab) => {
                if tab == 14 {
                    lab.constructor.mode = constructor::Mode::Inspect;
                    lab.constructor.selected = None;
                    lab.browser = false;
                }
                if tab == 1 {
                    let l = &mut *lab;
                    l.constructor.open_materials(&l.definition);
                }
                if tab == locomotion::TAB_LOCOMOTION {
                    scene.sim.set_locomotion_trace(true);
                }
                if tab == battle_ai::TAB && lab.ui.category != battle_ai::CATEGORY {
                    lab.ui.category = battle_ai::CATEGORY;
                    lab.ui.page = 0;
                }
                lab.ui.tab = tab;
            }
            LabAction::AiSetting(_, _) | LabAction::AiSwap => {
                lab.training_battle_follow = None;
                let was_pending = lab.battle_ai.pending_profiles();
                lab.battle_ai.action(action);
                if lab.battle_ai.pending_profiles() {
                    lab.notice = if lab.replay.recording && lab.shots == 0 {
                        "Запись сохранит исходные профили. F5 запустит бой с выбранными.".into()
                    } else {
                        "Профили изменены. F5 применит их к исходной расстановке.".into()
                    };
                } else if was_pending {
                    lab.notice = "Выбраны действующие профили боя.".into();
                }
            }
            LabAction::AiFocus(_)
            | LabAction::AiActor(_, _)
            | LabAction::AiNext
            | LabAction::AiCandidate(_)
            | LabAction::AiOverlay
            | LabAction::AiOverview => lab.battle_ai.action(action),
            LabAction::AiHistory(_) | LabAction::AiChange(_) | LabAction::AiSeek(_) => {
                lab.battle_ai.action(action);
                if lab.battle_ai.archived() {
                    lab.battle_ai.cancel_step();
                    lab.step_requested = false;
                    scene.acc = 0.0;
                    scene.paused = true;
                }
            }
            LabAction::AiStepDecision => {
                if lab.shots == 0 {
                    lab.fire(&mut scene);
                }
                if lab.battle_ai.enabled(LabAction::AiStepDecision) {
                    lab.battle_ai.step_to_decision();
                    lab.step_requested = false;
                    scene.acc = 0.0;
                    scene.paused = false;
                    lab.notice = "До следующего решения ИИ.".into();
                }
            }
            LabAction::AiSave => {
                if let Some(plan) = &lab.constructor.experiment {
                    lab.notice = lab.battle_ai.save(&scene.sim, plan).unwrap_or_else(|e| e);
                }
            }
            LabAction::TimeScale(_)
            | LabAction::TimeScaleStep(_)
            | LabAction::LocoMode(_)
            | LabAction::LocoHead(_)
            | LabAction::LocoResetTuning
            | LabAction::LocoXray(_)
            | LabAction::LocoFocusCycle
            | LabAction::LocoFollowCamera
            | LabAction::LocoSwapUnit(_)
            | LabAction::LocoDamageLeg
            | LabAction::LocoRepairLegs
            | LabAction::LocoShove(_)
            | LabAction::LocoKeepBaseline => {
                match locomotion::action(&mut lab, action, &mut scene, &mut edit) {
                    Ok(changed) => rebuild = changed,
                    Err(e) => {
                        lab.notice = e;
                        continue;
                    }
                }
            }
            LabAction::ToolbarPage(delta) => lab.ui.toolbar_page += i64::from(delta),
            LabAction::Grid => lab.ui.grid = !lab.ui.grid,
            LabAction::Help => lab.ui.help = !lab.ui.help,
            LabAction::ParameterDetails => lab.ui.parameter_details = !lab.ui.parameter_details,
            LabAction::Form(delta) => {
                lab.recipe.form = (lab.recipe.form as i32 + delta)
                    .rem_euclid(lab.definition.forms.len() as i32)
                    as usize;
                if lab.recipe.effect == 5 && !lab.definition.forms[lab.recipe.form].supports {
                    lab.recipe.effect = 0;
                }
            }
            LabAction::Thickness => {
                lab.recipe.thickness = (lab.recipe.thickness + 1) % lab.definition.thickness.len()
            }
            LabAction::Strength => {
                lab.recipe.strength =
                    (lab.recipe.strength + 1) % lab.definition.strength_milli.len();
                lab.constructor.strength = None;
            }
            LabAction::Power => {
                lab.recipe.power = (lab.recipe.power + 1) % lab.definition.layout.power_milli.len();
                let power = lab.definition.layout.power_milli[lab.recipe.power];
                if let Some(source) = sources::active_mut(&mut lab) {
                    source.power_milli = power;
                }
            }
            LabAction::Effect(effect) => {
                if !scene.paused && !scene.sim.ready() {
                    lab.notice = "Дождитесь завершения опыта или нажмите «Сброс»".into();
                    continue;
                }
                if effect == 5
                    && (!lab.constructor.stand || !lab.definition.forms[lab.recipe.form].supports)
                {
                    lab.notice = "Выберите форму «Балка на опорах»".into();
                    continue;
                }
                lab.constructor.weapon = None;
                if lab.constructor.base.as_ref().is_some_and(|b| b.battle) {
                    lab.notice =
                        "Штатное оружие участника настраивается командой сценария и самим юнитом"
                            .into();
                    continue;
                }
                lab.constructor.variant = None;
                lab.recipe.effect = effect;
                rebuild = true;
                let power = lab.recipe.power;
                lab.recipe.power = lab
                    .definition
                    .layout
                    .power_milli
                    .iter()
                    .position(|p| *p == 1000)
                    .unwrap_or(0);
                let config = lab.preset_config();
                lab.recipe.power = power;
                if let Err(e) = sources::ensure_weapon(&mut lab) {
                    lab.notice = e;
                    continue;
                }
                if let Some(source) = sources::active_mut(&mut lab) {
                    source.config = config;
                    source.effect = Some(effect);
                    source.visual = if effect == 6 {
                        2
                    } else if effect == 2 {
                        1
                    } else {
                        0
                    };
                    if config.delivery != Delivery::Blast {
                        source.detonate = false;
                    }
                }
                scenario::sync_sources(&mut lab);
            }
            LabAction::Fire => lab.fire(&mut scene),
            LabAction::Experiments => lab.browser = !lab.browser,
            LabAction::Experiment(index) => {
                lab.training_battle_follow = None;
                match experiments::select(&mut lab, index) {
                    Ok(()) => {
                        edit.pan = Vec2::ZERO;
                        edit.zoom = if battle_ai::active(&lab) { battle_ai::CAMERA_ZOOM } else { 0.9 };
                        edit.orbit = 0.0;
                        edit.pitch = 0.0;
                        rebuild = true;
                    }
                    Err(e) => {
                        lab.notice = e;
                        continue;
                    }
                }
            }
            LabAction::Pause | LabAction::AiPlay => {
                if action == LabAction::AiPlay && lab.shots == 0 {
                    lab.fire(&mut scene);
                } else {
                    lab.battle_ai.cancel_step();
                    if battle_ai::active(&lab) {
                        if scene.paused {
                            lab.battle_ai.action(LabAction::AiHistory(0));
                        }
                        scene.acc = 0.0;
                    }
                    scene.paused = !scene.paused;
                }
            }
            LabAction::Step => {
                lab.battle_ai.cancel_step();
                if battle_ai::active(&lab) {
                    lab.battle_ai.action(LabAction::AiHistory(0));
                    scene.acc = 0.0;
                }
                scene.paused = true;
                lab.step_requested = true;
            }
            LabAction::Reset | LabAction::Repeat => {
                rebuild = true;
                fire = action == LabAction::Repeat;
            }
            LabAction::Keep => {
                if lab.shots == 0 {
                    lab.notice = "Сначала проведите опыт".into();
                } else {
                    lab.sampled = None;
                    sample(&mut lab, &scene.sim);
                    lab.baseline = Some(lab.row(&scene.sim));
                    lab.notice = "Результат A сохранён в этой сессии".into();
                }
            }
            LabAction::Save => {
                lab.sampled = None;
                sample(&mut lab, &scene.sim);
                lab.notice = save_report(&lab, &scene.sim)
                    .map_or_else(|e| e, |_| "Отчёт: out/material-lab/latest.txt".into());
            }
            LabAction::StandView => {
                scene.view = if scene.view == 6 { 1 } else { 6 };
                edit.pan = Vec2::ZERO;
                edit.zoom = 1.0;
                edit.orbit = 0.0;
                edit.pitch = 0.0;
            }
            LabAction::Frame => {
                if lab.watching_training_replay() {
                    lab.training_watch.show_supports = false;
                    lab.training_watch.support_camera_locked = false;
                }
                if lab.constructor.voxel_editing() && lab.training_sample.is_none() {
                    orbit::frame(&mut lab);
                    continue;
                }
                if lab.tools.live && lab.tools.flying {
                    lab.tools.flight.overview_return = lab.tools.camera;
                }
                first_person::release(&mut lab);
                lab.tools.flying = false;
                lab.tools.camera = None;
                for mut projection in &mut projections {
                    *projection = Projection::Orthographic(OrthographicProjection::default_3d());
                }
                lab.frame_overview(&mut scene, &mut edit, 0.9);
                lab.notice = "Общий вид · живые инструменты доступны в панели".into();
            }
            LabAction::Camera => {
                edit.orbit += std::f32::consts::FRAC_PI_4;
            }
            LabAction::AimAt(at) => {
                let mut layout = scene.sim.layout.clone().expect("laboratory layout");
                layout.target = at;
                if let Err(e) = layout.validate() {
                    lab.notice = format!("Точка вне испытательной зоны: {e}");
                    continue;
                }
                if scene
                    .sim
                    .execute_command(Command::Gun(GunCommand::Aim { at: Some(at) }))
                    .admitted()
                {
                    lab.constructor.aim = Some(at);
                    if let Some(source) = sources::active_mut(&mut lab) {
                        source.target = at;
                    }
                    lab.constructor.mode = constructor::Mode::Select;
                    lab.constructor.revision += 1;
                    lab.notice = "Точка воздействия выбрана".into();
                }
            }
            LabAction::SaveScene => {
                lab.notice = save_scene(&lab, &scene.sim)
                    .map_or_else(|e| e, |_| format!("Сцена: {}", constructor::PROJECT));
            }
            LabAction::LoadScene => match load_scene(&mut lab) {
                Ok(()) => {
                    rebuild = true;
                }
                Err(e) => {
                    lab.notice = e;
                    continue;
                }
            },
            LabAction::SaveWeapon => {
                lab.notice = save_weapon(&mut lab).unwrap_or_else(|e| e);
            }
            LabAction::Variant(delta) => {
                let count = lab.constructor.weapons.len();
                if count == 0 {
                    lab.notice = "Сначала сохраните вариант оружия".into();
                    continue;
                }
                let i = (lab
                    .constructor
                    .variant
                    .map_or(if delta > 0 { -1 } else { 0 }, |i| i as i32)
                    + delta)
                    .rem_euclid(count as i32) as usize;
                let w = lab.constructor.weapons[i].clone();
                if lab.constructor.base.as_ref().is_some_and(|b| b.battle) {
                    lab.notice = "Выберите свободный источник в небойном сценарии".into();
                    continue;
                }
                lab.constructor.weapon = Some((w.config, w.visual));
                if let Some(source) = sources::active_mut(&mut lab) {
                    source.config = w.config;
                    source.power_milli = 1000;
                    source.visual = w.visual;
                    source.effect = None;
                    source.detonate = false;
                }
                scenario::sync_sources(&mut lab);
                lab.constructor.variant = Some(i);
                lab.recipe.power = lab
                    .definition
                    .layout
                    .power_milli
                    .iter()
                    .position(|p| *p == 1000)
                    .unwrap_or(0);
                lab.constructor.revision += 1;
                lab.notice = w.name;
                rebuild = true;
            }
            LabAction::Back => unreachable!(),
            other => {
                let l = &mut *lab;
                match l.constructor.action(other, &l.definition, &mut l.recipe) {
                    Ok((changed, message)) => {
                        if matches!(
                            other,
                            LabAction::PickCatalog(_)
                                | LabAction::PickObject(_)
                                | LabAction::AddPart
                                | LabAction::Tool(1)
                        ) {
                            if !(matches!(other, LabAction::PickObject(_)) && l.ui.tab == 1) {
                                l.ui.tab = 0;
                            }
                        }
                        if matches!(other, LabAction::VoxelFinish(_)) {
                            orbit::leave(l);
                            l.ui.tab = 0;
                        }
                        if other == LabAction::SaveElement {
                            l.ui.category = 6;
                            l.ui.page = 0;
                        }
                        rebuild = changed;
                        if !message.is_empty() {
                            l.notice = message;
                        }
                    }
                    Err(e) => {
                        l.notice = e;
                        continue;
                    }
                }
            }
        }
        if before != lab.recipe || rebuild {
            if lab.replay.recording {
                match lab.replay.stop(&mut scene.sim) {
                    Ok(()) => {
                        lab.replay.leave();
                        lab.notice = "Запись остановлена перед пересозданием сцены".into();
                    }
                    Err(e) => lab.notice = e,
                }
            }
            if scene.generation >= u64::MAX - 1 {
                lab.recipe = before;
                lab.notice = "Исчерпан счётчик поколений сцены".into();
                continue;
            }
            match lab.prepare() {
                Ok((sim, mut workshop)) => {
                    workshop.pan = edit.pan;
                    workshop.zoom = edit.zoom;
                    workshop.orbit = edit.orbit;
                    workshop.pitch = edit.pitch;
                    *scene = fresh_scene(sim, &scene);
                    *edit = workshop;
                    if before != lab.recipe && action != LabAction::ApplyMaterial {
                        lab.notice = "Сцена восстановлена с новыми параметрами".into();
                    }
                    transition = true;
                    if fire {
                        lab.fire(&mut scene);
                    }
                }
                Err(e) => {
                    lab.recipe = before;
                    lab.notice = e;
                }
            }
        }
    }
    if transition || !lab.active() {
        lab.cancel_training_battle();
    } else {
        transition = lab.poll_training_battle(&mut scene, &mut edit);
    }
    if transition {
        mouse.clear();
        if lab.active() {
            let visual = lab.constructor.weapon.map_or(
                match lab.recipe.effect {
                    2 => 1,
                    6 => 2,
                    _ => 0,
                },
                |(_, v)| v,
            );
            scene.energy = visual != 0;
            scene.anni = visual == 2;
            scene.power = sources::active(&lab)
                .map_or(lab.definition.layout.power_milli[lab.recipe.power], |s| {
                    s.power_milli
                });
            if let Some(source) = sources::active(&lab) {
                scene.energy = source.visual != 0;
                scene.anni = source.visual == 2;
            }
        }
        profile.configure_workers(&mut scene.sim);
        moving::reset(&mut visual);
        if !(scene.out.is_some() && lab.tools.live && lab.tools.flight.preview) {
            effects.clear();
        }
        if let Some(restored) = replay_effects.take() {
            effects.restore_replay(*restored);
        }
        gas.atmosphere.clear();
        gas.params.control.z = 0.0;
        configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
        gas.invalidate_terrain();
        if let Some(saved_atmo) = restored_atmosphere.take() {
            gas.atmosphere
                .restore_suspended(*saved_atmo, &[], render::gas::TerrainWindow::default());
        }
        if replay_restored && scene.sim.config.delivery != Delivery::Kinetic {
            if let (Some(at), Some((start, _))) = (scene.sim.impact, lab.replay.bounds()) {
                if scene.sim.impact_tick >= start && scene.sim.impact_tick <= scene.sim.tick {
                    let point = Vec3::from(at.map(|v| v as f32));
                    let mut params = gas.params;
                    params.control.z = 1.0;
                    params.source = world_surface_source(
                        &scene.sim.world,
                        point,
                        Vec3::Y,
                        gas.params.origin.w as i32,
                    )
                    .extend(scene.sim.config.gas_source_radius as f32);
                    let born = render::gas::gas_clock(scene.sim.impact_tick);
                    let now = render::gas::gas_clock(scene.sim.tick);
                    gas.atmosphere.restore_replay_impact(
                        params,
                        born,
                        now,
                        &[],
                        render::gas::TerrainWindow::default(),
                    );
                }
            }
        }
        streaming.invalidate();
        for e in &ejecta {
            commands.entity(e).despawn();
        }
    }
}

fn world_surface_source(world: &voxel::World, point: Vec3, outward: Vec3, edge: i32) -> Vec3 {
    if edge <= 0 {
        return point;
    }
    let direction = outward.normalize_or_zero();
    let span = edge * 2 - 1;
    for step in 0..=8 {
        let candidate = point + direction * (step as f32 * edge as f32 * 0.5);
        let base = candidate.floor().as_ivec3() - IVec3::splat(edge - 1);
        let lo = base.max(IVec3::ZERO);
        let hi = (base + IVec3::splat(span)).min(IVec3::new(
            world.nx as i32,
            world.ny as i32,
            world.nz as i32,
        ));
        let mut blocked = false;
        'scan: for z in lo.z..hi.z {
            for y in lo.y..hi.y {
                for x in lo.x..hi.x {
                    if world.solid(x as u32, y as u32, z as u32) {
                        blocked = true;
                        break 'scan;
                    }
                }
            }
        }
        if !blocked {
            return candidate;
        }
    }
    point
}

fn sample(lab: &mut Laboratory, sim: &BlastRange) {
    if lab
        .sampled
        .is_some_and(|tick| sim.tick >= tick && sim.tick - tick < lab.definition.measurement_ticks)
    {
        return;
    }
    lab.metrics = experiments::readout(sim);
    lab.sampled = Some(sim.tick);
    let Some(s) = &lab.specimen else { return };
    let mut remaining = 0;
    // Authored volume is <=16384 cells. This runs at the data-defined cadence,
    // never scans the map, and is absent entirely outside the laboratory.
    for z in s.min[2]..s.max[2] {
        for y in s.min[1]..s.max[1] {
            for x in s.min[0]..s.max[0] {
                remaining +=
                    usize::from(sim_core::blast::material(&sim.world, [x, y, z]) == s.material);
            }
        }
    }
    lab.remaining = remaining;
    lab.sampled = Some(sim.tick);
}
pub fn measure(mut lab: ResMut<Laboratory>, mut scene: ResMut<Scene>) {
    if !lab.active() {
        return;
    }
    lab.replay.observe_tick(scene.sim.tick);
    lab.elapsed = lab.start.map_or(0, |t| scene.sim.tick.saturating_sub(t));
    // A paused single step must show its exact tick; quiet paused frames reuse it.
    if scene.paused && lab.sampled != Some(scene.sim.tick) {
        lab.sampled = None;
    }
    if lab.observing
        && lab.launch.is_empty()
        && lab.deadline.is_some_and(|end| scene.sim.tick >= end)
    {
        scene.paused = true;
        lab.observing = false;
        lab.sampled = None;
        lab.notice = "Окно наблюдения завершено; можно продолжить или повторить".into();
    }
    sample(&mut lab, &scene.sim);
}
fn readout(lab: &Laboratory, sim: &BlastRange) -> String {
    let edge = u64::from(voxel::unit::WORLD_MM);
    let volume = lab.initial as f64 * (edge * edge * edge) as f64 / 1e9;
    let material = lab.definition.materials[lab.recipe.material].id;
    let density = sim
        .matter
        .economy
        .mats
        .get(material)
        .map_or(0, |m| m.density);
    let sample = if lab.initial == 0 {
        format!(
            "Сцена: {} блоков · {} юнитов",
            sim.layout.as_ref().map_or(0, |l| l.blocks.len()),
            sim.units.len()
        )
    } else {
        format!(
            "Образец: {} клеток · {:.3} м³ · исходная масса {:.2} кг",
            lab.initial,
            volume,
            volume * density as f64 * 10.0
        )
    };
    let remaining = if lab.initial > 0 {
        format!(
            "В исходном объёме образца: {} / {} ({:.1}%)",
            lab.remaining,
            lab.initial,
            100.0 * lab.remaining as f64 / lab.initial as f64
        )
    } else {
        format!(
            "Юнитов в строю: {} / {} · повреждено клеток корпуса: {}",
            sim.units.iter().filter(|u| u.status.alive).count(),
            sim.units.len(),
            sim.units
                .iter()
                .map(|u| u.removed.len() + u.seg_removed.len())
                .sum::<usize>()
        )
    };
    format!("{} · {}\n{} · снято в сцене: {}\nСгорело: {} · оплавлено: {} · обрушилось: {} · обломков: {}\nВремя опыта: {:.2} с · горячих клеток: {} · очередь правок: {}{}",
        if sim.ready() { "ГОТОВ" } else { "ВОЗДЕЙСТВИЕ" }, sample,remaining,sim.removed,
        sim.heat.burned_total, sim.heat.melted_total, sim.collapsed_cells,
        sim.matter.debris.fragments.len(), lab.elapsed as f64/sim_core::TICKS_PER_SECOND as f64,
        sim.heat.hot(), sim.world.queued(),
        "\nОстаток — в исходном объёме. Перемещённые части не считаются уничтоженными.")
}
fn comparison(lab: &Laboratory) -> String {
    let Some(a) = &lab.baseline else {
        return "Сравнение: проведите опыт и нажмите «Запомнить A»".into();
    };
    let mut protocol = a.recipe;
    protocol.material = lab.recipe.material;
    protocol.strength = lab.recipe.strength;
    if protocol != lab.recipe
        || a.ticks != lab.elapsed
        || a.revision != lab.constructor.revision
        || a.shots != lab.shots
        || a.start != lab.start
    {
        return format!(
            "A: {} · {} тиков. Для сравнения нужны те же форма, воздействие, мощность и время.",
            lab.definition.materials[a.recipe.material].name, a.ticks
        );
    }
    format!("A: {} · прочность {}‰ · остаток {} · снято {} · сгорело {} · оплавлено {}\nB − A: на стенде {:+} клеток",
        lab.definition.materials[a.recipe.material].name, lab.definition.strength_milli[a.recipe.strength],
        a.remaining, a.removed, a.burned, a.melted, lab.remaining as i64-a.remaining as i64)
}
fn save_report(lab: &Laboratory, sim: &BlastRange) -> Result<(), String> {
    std::fs::create_dir_all("out/material-lab").map_err(|e| e.to_string())?;
    let recipe = lab.recipe;
    let report = format!("RTS material laboratory v1\nmaterial_id={}\nmaterial={}\nform={}\nthickness={}\nstrength_milli={}\npower_milli={}\neffect={}\nshots={}\ntick={}\nstate_hash={:016x}\n{}\n{}\n",
        lab.definition.materials[recipe.material].id, lab.definition.materials[recipe.material].name,
        lab.definition.forms[recipe.form].name, lab.definition.thickness[recipe.thickness],
        lab.definition.strength_milli[recipe.strength], sources::active(lab).map_or(lab.definition.layout.power_milli[recipe.power],|s|s.power_milli),
        sources::active(lab).and_then(|s|s.effect).unwrap_or(recipe.effect), lab.shots, sim.tick, sim.state_hash(), readout(lab, sim), comparison(lab));
    let report = format!(
        "{}\nexperiment={}\n{}\n{}\n\n--- LOCOMOTION TELEMETRY ---\n{}\n{}\n{}\n",
        report,
        lab.constructor
            .experiment
            .as_ref()
            .map_or("free", |p| p.name.as_str()),
        lab.metrics,
        sources::readout(lab),
        locomotion::scoreboard_text(lab, sim),
        locomotion::baseline_comparison_text(lab, sim),
        locomotion::ml_inspector_text(lab, sim),
    );
    std::fs::write("out/material-lab/latest.txt", report).map_err(|e| e.to_string())
}

fn scene_file(lab: &Laboratory, sim: &BlastRange) -> Result<modding::laboratory::catalog::SceneFile, String> {
    use modding::laboratory::catalog::SceneFile;
    let material = lab.definition.materials[lab.recipe.material].id;
    let strength = lab.constructor.strength.or_else(|| {
        sim.matter
            .economy
            .mats
            .get(material)
            .map(|m| (material, m.strength))
    });
    let visual = sources::active(lab).map_or_else(
        || {
            lab.constructor.weapon.map_or(
                match lab.recipe.effect {
                    2 => 1,
                    6 => 2,
                    _ => 0,
                },
                |(_, v)| v,
            )
        },
        |s| s.visual,
    );
    let mut base = lab.constructor.base_layout(&lab.definition, lab.recipe)?;
    if let Some(at) = lab.constructor.aim {
        base.target = at;
    }
    Ok(SceneFile {
        version: 1,
        base,
        elements: lab.constructor.placed.clone(),
        weapon: lab.config(),
        strength,
        visual,
        experiment: lab.constructor.experiment.clone(),
        workspace: {
            let mut workspace = lab.constructor.workspace.clone();
            workspace.battle_ai_profiles = battle_ai::active(lab).then(|| lab.battle_ai.profiles());
            workspace
        },
    })
}

fn save_scene(lab: &Laboratory, sim: &BlastRange) -> Result<(), String> {
    let file = scene_file(lab, sim)?;
    let text = file.to_ron()?;
    let path = std::path::Path::new(constructor::PROJECT);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let temp = path.with_extension("ron.tmp");
    std::fs::write(&temp, text).map_err(|e| e.to_string())?;
    std::fs::rename(temp, path).map_err(|e| e.to_string())
}
fn save_weapon(lab: &mut Laboratory) -> Result<String, String> {
    use modding::laboratory::catalog::WeaponAsset;
    std::fs::create_dir_all(constructor::WEAPONS).map_err(|e| e.to_string())?;
    let number = (1..=10000)
        .find(|n| {
            !std::path::Path::new(constructor::WEAPONS)
                .join(format!("weapon-{n:04}.ron"))
                .exists()
        })
        .ok_or("Библиотека заполнена")?;
    let visual = sources::active(lab).map_or_else(
        || {
            lab.constructor.weapon.map_or(
                match lab.recipe.effect {
                    2 => 1,
                    6 => 2,
                    _ => 0,
                },
                |(_, v)| v,
            )
        },
        |s| s.visual,
    );
    let w = WeaponAsset {
        version: 1,
        name: format!("Моё оружие {number:04}"),
        config: lab.config(),
        visual,
    };
    let text = w.to_ron()?;
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(std::path::Path::new(constructor::WEAPONS).join(format!("weapon-{number:04}.ron")))
        .map_err(|e| e.to_string())?;
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let message = format!("{} сохранено; выберите его кнопкой «Моё оружие»", w.name);
    lab.constructor.weapons.push(w);
    Ok(message)
}
fn load_scene(lab: &mut Laboratory) -> Result<(), String> {
    use modding::laboratory::catalog::{self, SceneFile};
    if lab.constructor.creating() {
        return Err("Сначала завершите создание элемента".into());
    }
    let text = constructor::read_bounded(std::path::Path::new(constructor::PROJECT), 2 << 20)?;
    let file = SceneFile::from_ron(&text)?;
    let layout = catalog::compose(&file.base, &file.elements)?;
    sim_core::blast::placement::Validator::default()
        .validate(&layout)
        .map_err(|e| e.to_string())?;
    lab.constructor.base = Some(file.base);
    lab.constructor.workspace = file.workspace;
    if let Some(step) = lab.constructor.workspace.editor_step {
        lab.definition.editor_step = step;
    }
    lab.constructor.experiment = file.experiment;
    if battle_ai::active(lab) {
        if let Some(profiles) = lab.constructor.workspace.battle_ai_profiles {
            lab.battle_ai.load_profiles(profiles);
        }
        lab.ui.tab = battle_ai::TAB;
    }
    lab.constructor.placed = file.elements;
    lab.constructor.stand = false;
    lab.constructor.selected = lab.constructor.placed.len().checked_sub(1);
    if lab.constructor.workspace.selected_material.is_none() {
        lab.constructor.sync_material(&lab.definition);
    }
    lab.constructor.aim = None;
    lab.constructor.weapon = Some((file.weapon, file.visual));
    lab.constructor.strength = file.strength;
    lab.constructor.mode = constructor::Mode::Select;
    lab.constructor.revision += 1;
    lab.recipe.power = lab
        .definition
        .layout
        .power_milli
        .iter()
        .position(|p| *p == 1000)
        .unwrap_or(0);
    lab.notice = "Сохранённая расстановка загружена".into();
    Ok(())
}

#[allow(clippy::type_complexity)]
pub fn refresh_attempt_ticks(
    lab: Res<Laboratory>,
    mut ticks: Query<(&ui::AttemptTick, &mut BackgroundColor, &mut Node),
        (Without<ui::OptionalWatchAction>, Without<ui::WatchReadout>)>,
    mut chips: Query<(&ui::OptionalWatchAction, &mut Node),
        (Without<ui::AttemptTick>, Without<ui::WatchReadout>)>,
    mut readouts: Query<(&ui::WatchReadout, &mut Node)>,
) {
    let comparing_battle = lab.training_sample.as_ref().is_some_and(|sample| {
        sample.verification && sample.reinforcement && !sample.walking
    });
    for (tick, mut color, mut node) in &mut ticks {
        let item = (!comparing_battle).then(|| lab.training_watch.ticks.get(tick.0)).flatten();
        let display = if item.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        color.set_if_neq(BackgroundColor(
            item.map_or(Color::NONE, |(_, color)| *color),
        ));
    }
    let probe = lab.training_sample.as_ref().is_some_and(|sample| sample.probe.is_some());
    let choices = training::battle_review::tactic_choices(&lab);
    let supports = lab.training_watch.has_supports && lab.training_watch.show_supports;
    let walking = lab.training_sample.as_ref().is_some_and(|sample| sample.walking);
    for (readout, mut node) in &mut readouts {
        let show = match readout {
            ui::WatchReadout::TacticChoices => choices.is_some(),
            ui::WatchReadout::Walker => supports || walking,
            ui::WatchReadout::SupportLegend => supports,
        };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    for (chip, mut node) in &mut chips {
        use training::{WatchAction, WatchCadence};
        let population_filter = matches!(chip.0, WatchAction::Cadence(
            WatchCadence::All | WatchCadence::Every(_) | WatchCadence::Leaders
        ));
        let reinforcement = lab.training_sample.as_ref().is_some_and(|sample| sample.reinforcement);
        let show = if let WatchAction::TacticChoice(slot) = chip.0 {
            choices.as_ref().is_some_and(|choices| choices.slot(slot).is_some())
        } else if matches!(chip.0, WatchAction::Decision(_)) {
            training::decision_controls(&lab)
        } else if matches!(chip.0, WatchAction::SupportFrame(_) | WatchAction::SupportEvent) {
            lab.training_watch.has_supports && lab.training_watch.show_supports && !lab.replay.live_unsealed()
        } else if probe && matches!(chip.0, WatchAction::Follow | WatchAction::Cadence(_)) {
            false
        } else {
            lab.training_watch.allows(chip.0) && !(reinforcement && population_filter)
        };
        let display = if show {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
}

pub(crate) struct BattleReadout {
    generation: u64,
    tick: u32,
    teams: [training::BattleTeam; 2],
}

pub fn refresh(
    mut lab: ResMut<Laboratory>,
    scene: Res<Scene>,
    mut battle_readout: Local<Option<BattleReadout>>,
    mut roots: Query<
        (&mut Node, Option<&experiments::Menu>, Option<&ui::Help>, Option<&ui::Dock>),
        (With<Root>, Without<panel::PanelRoot>),
    >,
    mut chrome: Query<(Entity, &mut Node), (With<panel::PanelRoot>, Without<Root>)>,
    mut labels: Query<(&Label, &mut Text)>,
    mut buttons: Query<
        (
            &LabAction,
            &Interaction,
            &mut BackgroundColor,
            Option<&mut BorderColor>,
            Has<ui::Card>,
            Option<&ui::GroupChoice>,
            Has<ui::WatchButton>,
        ),
        Without<ui::AttemptTick>,
    >,
) {
    let active = lab.active();
    let decisions = battle_ai::active(&lab) && lab.ui.tab == battle_ai::DECISIONS;
    let watching = lab.training_sample.is_some();
    for (mut n, menu, help, dock) in &mut roots {
        let value = if active
            && !first_person::immersive(&lab)
            && (if matches!(dock, Some(ui::Dock(ui::WATCH_DOCK))) {
                watching
            } else {
                !watching && !lab.training_open
            })
            && (menu.is_none() || lab.browser)
            && (help.is_none() || lab.ui.help)
            && !(decisions && matches!(dock, Some(ui::Dock(1 | 3 | 4 | 8))))
            && (decisions || !matches!(dock, Some(ui::Dock(9 | 10 | 11))))
        {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != value {
            n.display = value;
        }
    }
    if active {
        if lab.hidden.is_empty() {
            lab.hidden = chrome.iter_mut().map(|(e, n)| (e, n.display)).collect();
        }
        for (_, mut n) in &mut chrome {
            if n.display != Display::None {
                n.display = Display::None;
            }
        }
    } else {
        for (e, display) in lab.hidden.drain(..) {
            if let Ok((_, mut n)) = chrome.get_mut(e) {
                n.display = display;
            }
        }
        return;
    }
    let standard_controls = !watching && !lab.training_open;
    for (action, interaction, mut background, border, card, group, watch_button) in &mut buttons {
        let visible = if watch_button { watching } else { standard_controls };
        if !visible {
            continue;
        }
        let enabled = ui::enabled(&lab, *action);
        let selected = enabled && group.map_or_else(|| ui::selected(&lab, *action), |g| ui::inspector_group(lab.ui.tab) == g.0);
        let input = if enabled { *interaction } else { Interaction::None };
        let accent = ui::action_ink(*action).or_else(|| {
            (selected && matches!(action, LabAction::AiCandidate(_))).then_some(battle_ai::INSPECTED)
        });
        let value = if card {
            // Cards float directly over the world, unlike buttons inside a sheet.
            if selected || input != Interaction::None { theme::button_background(input, selected).with_alpha(0.94) }
            else { panel::theme::PANEL_SHEET }
        } else if enabled {
            if let Some(ink) = accent {
                let alpha = match input { Interaction::Pressed=>0.28, Interaction::Hovered=>0.19, Interaction::None=>0.085 };
                let emphasis = match (selected, action) {
                    (true, LabAction::AiFocus(_)) => 0.16,
                    (true, LabAction::AiCandidate(_)) => 0.07,
                    _ => 0.0,
                };
                ink.with_alpha(alpha + emphasis)
            } else { theme::button_background(input, selected) }
        } else { theme::DISABLED };
        if background.0 != value { background.0 = value; }
        if let Some(mut border) = border {
            let ink = if enabled {
                accent.map(|c| c.with_alpha(if input==Interaction::None && !selected {0.48} else {0.85}))
            } else {None};
            let edge = BorderColor::all(ink.unwrap_or_else(||panel::theme::Style::Service.interactive_border(input, selected)));
            if *border != edge { *border = edge; }
        }
    }
    if active {
        tools::inspector::refresh(&mut lab, &scene);
    }
    if active && watching && training::battle_review::installed(&lab, &scene.sim) {
        if battle_readout.as_ref().is_none_or(|readout| {
            (readout.generation, readout.tick) != (scene.generation, scene.sim.tick)
        }) {
            *battle_readout = training::watch_battle_teams(&lab, &scene.sim)
                .map(|teams| BattleReadout { generation: scene.generation, tick: scene.sim.tick, teams });
        }
    } else {
        *battle_readout = None;
    }
    let candidate_side = lab.training_sample.as_ref().and_then(|sample| sample.candidate_side);
    let choices = training::battle_review::tactic_choices(&lab);
    for (Label(kind), mut text) in &mut labels {
        let visible = if matches!(*kind, 46..=52 | 56..=62 | 70..=76) { watching } else { standard_controls };
        if !visible {
            continue;
        }
        let value = match kind {
            0 => format!("Выбрано: {}", lab.constructor.material_name(&lab.definition, lab.recipe)),
            1 => lab.definition.forms[lab.recipe.form].name.clone(),
            2 => format!(
                "Толщина плиты: {} мм\nПрочность: {:.2}×",
                lab.definition.thickness[lab.recipe.thickness] * voxel::unit::WORLD_MM as i32,
                lab.definition.strength_milli[lab.recipe.strength] as f32 / 1000.0
            ),
            3 if sources::active(&lab).is_some() => sources::readout(&lab),
            3 => experiments::weapon_label(&lab).unwrap_or_else(|| {
                format!(
                    "{} · {:.1}×\nОкно наблюдения: {} с",
                    if lab.constructor.weapon.is_some() {
                        "Оружие сохранённой сцены"
                    } else {
                        [
                            "Фугас",
                            "Бронебой",
                            "Энергопушка",
                            "Лазер",
                            "Огнемёт",
                            "Удар по опоре",
                            "Анипушка",
                            "Пулемёт",
                            "Ядерный заряд",
                            "Осадный снаряд",
                        ][lab.recipe.effect as usize]
                    },
                    sources::active(&lab)
                        .map_or(lab.definition.layout.power_milli[lab.recipe.power], |s| s
                            .power_milli) as f32
                        / 1000.0,
                    lab.constructor
                        .experiment
                        .as_ref()
                        .map_or(lab.definition.observation_ticks, |p| p.duration_ticks)
                        / sim_core::TICKS_PER_SECOND as u32
                )
            }),
            4 => format!("{}\n{}", readout(&lab, &scene.sim), lab.metrics),
            11 => lab.constructor.experiment.as_ref().map_or_else(
                || "Свободная сборка · общая физика полигона".into(),
                |p| format!("{}\n{}", p.name, p.description),
            ),
            5 => comparison(&lab),
            6 => format!(
                "{} · {}",
                if scene.paused {
                    "Пауза"
                } else {
                    "Симуляция идёт"
                },
                lab.notice
            ),
            23 => lab
                .constructor
                .material_context(&lab.definition, lab.recipe),
            21 => lab.tools.probe.clone(),
            24 => lab.constructor.voxel_text(&lab.definition, lab.recipe),
            25 => live_tools::text(&lab, scene.paused),
            26 | 27 | 28 | 29 | 30 => ui::text(&lab, *kind),
            22 => format!(
                "Кисть: {}³ · дистанция: {} ед.\nПоверхность: {} · пересечения: {}",
                lab.tools.edge,
                lab.tools.distance as u32,
                if lab.constructor.workspace.surface_snap.unwrap_or(true) {
                    "вкл"
                } else {
                    "выкл"
                },
                if lab.constructor.workspace.allow_overlap {
                    "вкл"
                } else {
                    "выкл"
                }
            ),
            14 => format!(
                "{} · {} · тик {}",
                if scene.paused {
                    "ПАУЗА"
                } else {
                    "ОПЫТ ИДЁТ"
                },
                lab.locomotion.time_scale_label(),
                scene.sim.tick
            ),
            31 => locomotion::scoreboard_text(&lab, &scene.sim),
            32 => locomotion::baseline_comparison_text(&lab, &scene.sim),
            33 => locomotion::ml_inspector_text(&lab, &scene.sim),
            34 if battle_ai::active(&lab) => battle_ai::summary(&lab, &scene.sim),
            35 if battle_ai::active(&lab) => battle_ai::detail(&lab, &scene.sim),
            36 if battle_ai::active(&lab) => battle_ai::model_info(&lab, &scene.sim),
            38 if battle_ai::active(&lab) => battle_ai::headline(&lab, &scene.sim),
            39 if battle_ai::active(&lab) => battle_ai::timeline(&lab),
            40 if battle_ai::active(&lab) => battle_ai::legend(&lab),
            41 if battle_ai::active(&lab) => battle_ai::play_caption(&lab, scene.paused).into(),
            42..=43 if battle_ai::active(&lab) => battle_ai::team_caption(&lab, &scene.sim, usize::from(*kind - 42)),
            44 => if decisions { "БОИ ИИ" } else { "ЛАБОРАТОРИЯ" }.into(),
            45 => lab.constructor.experiment.as_ref().map_or_else(String::new, |plan| plan.name.clone()),
            61 if lab.training_watch.has_supports && lab.training_watch.show_supports => {
                let start = lab.replay.bounds().map_or(0, |(start, _)| start);
                lab.training_watch.step_review.text(&scene.sim, start, lab.training_watch.support_leg)
            }
            61 => String::new(),
            62 if lab.training_sample.as_ref().is_some_and(|sample| sample.walking)
                && lab.replay.position == Some(scene.sim.tick) =>
            {
                lab.training_watch.step_review.motion_text(&scene.sim, lab.training_watch.show_supports)
            }
            62 => String::new(),
            46..=49 | 60 => ui::watch_text(&lab, *kind),
            50..=51 => battle_readout.as_ref().map_or_else(String::new, |readout| {
                let side = usize::from(*kind - 50);
                let role = match lab.training_sample.as_ref() {
                    Some(sample) if sample.rules_control => "правила",
                    Some(sample) if sample.probe.is_some() => "проба",
                    Some(sample) => sample.team_role.unwrap_or("модель"),
                    None => "модель",
                };
                ui::watch_team_text(&readout.teams[side], side, candidate_side, role)
            }),
            52 => training::battle_review::caption(&lab, &scene.sim),
            56 => if lab.training_sample.as_ref().is_some_and(|sample| sample.probe.is_some()) {
                "Проба / правила".into()
            } else {
                "Модель / правила".into()
            },
            57 => if lab.training_sample.as_ref().is_some_and(|sample| sample.probe.is_some()) {
                "Записи 3D".into()
            } else {
                "Метрики".into()
            },
            58 => if lab.training_watch.support_camera_locked {
                "Камера закреплена".into()
            } else {
                "Закрепить камеру".into()
            },
            59 => choices.as_ref().map(|choices| choices.title(lab.replay.live_unsealed()))
                .unwrap_or_default(),
            70..=76 => choices.as_ref().and_then(|choices| choices.label(usize::from(*kind - 70)))
                .unwrap_or_default(),
            13 if locomotion::tracing_needed(&lab) && scene.sim.tick > 0 => {
                locomotion::hud_banner_text(&lab, &scene.sim)
            }
            12..=20 => ui::text(&lab, *kind),
            _ => constructor::text(&lab, *kind),
        };
        text.set_if_neq(Text::new(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dune_experiment_roundtrips_through_the_constructor_and_shared_engine() {
        let mut lab = Laboratory::new(false);
        let index = lab
            .experiments
            .iter()
            .position(|e| e.id == "dune-rockfall")
            .unwrap();
        let expected = lab.experiments[index].layout.clone();
        experiments::select(&mut lab, index).unwrap();
        let (mut sim, _) = lab.prepare().unwrap();
        assert_eq!(sim.layout.as_ref().unwrap().blocks, expected.blocks);
        assert!(experiments::commands(lab.constructor.experiment.as_ref().unwrap()).is_empty());
        sim.set_physics_workers(1);
        sim.set_navigation_workers(1);
        for _ in 0..8 {
            sim.step();
        }
        assert!(
            sim.bodies
                .list
                .iter()
                .any(|b| b.voxels.iter().all(|v| v.mat == 6)),
            "suspended constructor rocks must fall without a shot"
        );
    }
    #[test]
    fn stand_is_pristine_and_recipe_override_is_local() {
        let mut lab = Laboratory::new(false);
        let (sim, _) = lab.prepare().unwrap();
        let pristine = sim.snapshot();
        lab.recipe.strength = 2;
        let (hard, _) = lab.prepare().unwrap();
        assert_eq!(hard.matter.economy.mats.get(3).unwrap().strength, 1000);
        assert_eq!(sim.matter.economy.mats.get(3).unwrap().strength, 500);
        lab.recipe.strength = 1;
        let (again, _) = lab.prepare().unwrap();
        assert_eq!(again.snapshot(), pristine);
        assert!(sim.ready());
        assert_eq!(sim.fire_tick, u32::MAX);
    }
}
