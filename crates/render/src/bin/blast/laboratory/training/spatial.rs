use super::{Laboratory, Training, hidden};
use crate::{frontend, panel::theme};
use bevy::asset::RenderAssetUsages;
use bevy::camera::{RenderTarget, ScalingMode, visibility::RenderLayers};
use bevy::gizmos::config::GizmoConfigStore;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;
use bevy::render::render_resource::{TextureDimension, TextureFormat, TextureUsages};
use bevy::ui::RelativeCursorPosition;
use serde::Deserialize;
use sim_core::blast::walking_arenas::EngineSurface;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "spatial/framing.rs"]
mod framing;
#[path = "spatial/history.rs"]
mod history;
#[path = "spatial/rig.rs"]
mod rig;
#[path = "spatial/terrain.rs"]
mod terrain;
use framing::scale_length;

pub(super) const OVERLAY: usize = 2;
const VIEW_LAYERS: [usize; 3] = [9, 10, 11];
const GROUND: Color = Color::srgb(0.036, 0.057, 0.070);
pub(super) const COLORS: [Color; 2] = [theme::CYAN, theme::AMBER];
pub(super) const DELTA: Color = Color::srgb(0.78, 0.63, 1.0);
pub(super) const CONTACT: Color = Color::srgb(0.48, 0.90, 0.54);
pub(super) const PENDING: Color = Color::srgb(0.98, 0.78, 0.42);
pub(super) const HISTORY_MARK: Color = Color::srgb(0.62, 0.82, 0.68);
pub(super) use history::COUNT as HISTORY_COUNT;
pub(super) const SCENARIOS: [&str; 7] = [
    "Потеря лапы",
    "Кратеры",
    "Ступени",
    "Валуны",
    "Толчок в шаге",
    "Каньон",
    "Косогор",
];
const COURSES: [(EngineSurface, &str, bool); SCENARIOS.len()] = [
    (EngineSurface::SoilGrass, "solo", true),
    (EngineSurface::CratersDynamic, "solo", false),
    (EngineSurface::ConcreteSteelStairs, "solo", false),
    (EngineSurface::RockyBoulders, "solo", false),
    (EngineSurface::SoilGrass, "shove-midswing", false),
    (EngineSurface::SCanyonCauseway, "solo", false),
    (EngineSurface::CrossSideSlope, "solo", false),
];
pub(super) const WALKERS: [&str; 3] = ["Страйдер", "Паук", "Командир"];
const WALKER_IDS: [&str; 3] = ["strider", "spider", "commander"];

#[derive(Reflect, Default, GizmoConfigGroup)]
pub(crate) struct MotionGizmos;

#[derive(Reflect, Default, GizmoConfigGroup)]
pub(crate) struct MotionReference;

#[derive(Reflect, Default, GizmoConfigGroup)]
pub(crate) struct MotionGrid;

#[derive(Reflect, Default, GizmoConfigGroup)]
pub(crate) struct MotionDisplacement;

#[derive(Reflect, Default, GizmoConfigGroup)]
pub(crate) struct MotionHistoryA;

#[derive(Reflect, Default, GizmoConfigGroup)]
pub(crate) struct MotionHistoryB;

pub fn register(app: &mut App) {
    app.init_gizmo_group::<MotionGizmos>();
    app.init_gizmo_group::<MotionReference>();
    app.init_gizmo_group::<MotionGrid>();
    app.init_gizmo_group::<MotionDisplacement>();
    app.init_gizmo_group::<MotionHistoryA>();
    app.init_gizmo_group::<MotionHistoryB>();
    let mut store = app.world_mut().resource_mut::<GizmoConfigStore>();
    let (style, _) = store.config_mut::<MotionGizmos>();
    style.render_layers = RenderLayers::from_layers(&[VIEW_LAYERS[0], VIEW_LAYERS[OVERLAY]]);
    style.line.width = 3.0;
    let (style, _) = store.config_mut::<MotionReference>();
    style.render_layers = RenderLayers::from_layers(&[VIEW_LAYERS[1], VIEW_LAYERS[OVERLAY]]);
    style.line.width = 3.0;
    let (style, _) = store.config_mut::<MotionGrid>();
    style.render_layers = RenderLayers::from_layers(&VIEW_LAYERS);
    style.line.width = 1.0;
    let (style, _) = store.config_mut::<MotionDisplacement>();
    style.render_layers = RenderLayers::layer(VIEW_LAYERS[OVERLAY]);
    style.line.width = 4.0;
    style.depth_bias = -0.025;
    let (style, _) = store.config_mut::<MotionHistoryA>();
    // Split cameras filter by side, and overlay sees both histories.
    style.render_layers = RenderLayers::from_layers(&[VIEW_LAYERS[0], VIEW_LAYERS[OVERLAY]]);
    style.line.width = 1.6;
    let (style, _) = store.config_mut::<MotionHistoryB>();
    style.render_layers = RenderLayers::from_layers(&[VIEW_LAYERS[1], VIEW_LAYERS[OVERLAY]]);
    style.line.width = 1.6;
}

#[derive(Component)]
pub(crate) struct CameraMarker {
    slot: usize,
    fitted_height: f32,
    centre: Vec3,
}

#[derive(Component)]
pub(crate) struct Viewport(pub usize);

#[derive(Component)]
pub(crate) struct Timeline;

#[derive(Component)]
pub(crate) enum TimelineCursor {
    Current,
    Previous(usize),
}

#[derive(Component)]
pub(crate) struct HistoryTag {
    pub slot: usize,
    pub index: usize,
}

#[derive(Component)]
pub(crate) struct ScaleBar(pub usize);

#[derive(Component)]
pub(crate) enum LiveText {
    Time,
    Attempt(usize),
    Delta,
    Foot(usize, usize),
    FootDetail(usize),
    Scale,
    HistoryTime(usize),
}

pub(super) fn cameras(commands: &mut Commands) -> [Entity; 3] {
    let cameras = std::array::from_fn(|slot| camera(commands, slot));
    commands.queue(terrain::spawn);
    commands.queue(rig::spawn);
    cameras
}

fn camera(commands: &mut Commands, slot: usize) -> Entity {
    let entity = commands
        .spawn((
            CameraMarker {
                slot,
                fitted_height: 0.,
                centre: Vec3::ZERO,
            },
            Camera3d::default(),
            Camera {
                order: -3 + slot as isize,
                is_active: false,
                clear_color: ClearColorConfig::Custom(GROUND),
                ..default()
            },
            RenderLayers::layer(VIEW_LAYERS[slot]),
            Msaa::Off,
            Projection::Orthographic(OrthographicProjection::default_3d()),
            bevy::core_pipeline::tonemapping::Tonemapping::None,
        ))
        .id();
    commands.queue(move |world: &mut World| {
        let Some(mut images) = world.get_resource_mut::<Assets<Image>>() else {
            return;
        };
        let mut image = Image::new_uninit(
            default(),
            TextureDimension::D2,
            TextureFormat::Bgra8UnormSrgb,
            RenderAssetUsages::all(),
        );
        image.texture_descriptor.usage = TextureUsages::TEXTURE_BINDING
            | TextureUsages::COPY_DST
            | TextureUsages::RENDER_ATTACHMENT;
        let image = images.add(image);
        world
            .entity_mut(entity)
            .insert(RenderTarget::Image(image.into()));
    });
    entity
}

#[derive(Deserialize)]
struct Trace {
    schema_version: u32,
    tick_rate: u32,
    cases: Vec<Attempt>,
}

#[derive(Deserialize)]
struct Attempt {
    key: String,
    walker: String,
    surface: String,
    goal_mm: [f32; 2],
    frames: Vec<Frame>,
}

#[derive(Deserialize)]
struct Frame {
    tick: u32,
    root_mm: [f32; 3],
    ground_y_mm: f32,
    head_rad: f32,
    up: Option<[f32; 3]>,
    tilt_deg: f32,
    speed_pct: f32,
    com_margin_mm: f32,
    #[serde(default)]
    twitch_flag: u8,
    #[serde(default)]
    support_poly_xz_mm: Vec<[f32; 2]>,
    #[serde(default)]
    events: Vec<Event>,
    legs: Vec<Leg>,
    terrain: Option<terrain::Patch>,
}

#[derive(Deserialize, PartialEq)]
struct Event {
    leg: usize,
    reason: String,
}

#[derive(Deserialize, PartialEq)]
struct Leg {
    leg: usize,
    hip_mm: [f32; 3],
    knee_mm: [f32; 3],
    ankle_mm: [f32; 3],
    foot_floor_mm: Option<f32>,
    foot_gap_mm: Option<f32>,
    planted: u8,
    ready: u8,
    severed: u8,
    #[serde(default)]
    swing_progress: f32,
    swing_goal_mm: Option<[f32; 3]>,
    swing_from_mm: Option<[f32; 3]>,
    swing_clearance_mm: Option<f32>,
}

#[derive(Clone, Copy)]
enum FootPhase {
    Contact,
    Pending,
    Swing(f32),
    Airborne,
    Lost,
}

impl Leg {
    fn phase(&self) -> FootPhase {
        if self.severed != 0 {
            FootPhase::Lost
        } else if self.planted != 0 {
            if self.ready != 0 {
                FootPhase::Contact
            } else {
                FootPhase::Pending
            }
        } else if self.swing_goal_mm.is_some() {
            FootPhase::Swing(self.swing_progress.clamp(0., 1.))
        } else {
            FootPhase::Airborne
        }
    }
}

impl Frame {
    fn leg(&self, id: usize) -> Option<&Leg> {
        self.legs.iter().find(|leg| leg.leg == id)
    }

    fn pelvis_mm(&self) -> Vec3 {
        self.legs
            .iter()
            .map(|leg| Vec3::from(leg.hip_mm))
            .reduce(|a, b| a + b)
            .map_or(Vec3::from(self.root_mm), |sum| sum / self.legs.len() as f32)
    }
}

#[derive(Clone, Copy, Debug)]
struct FootDelta {
    id: usize,
    ankles_mm: [Vec3; 2],
    distance_mm: f32,
}

fn largest_foot_delta(a: &Frame, b: &Frame) -> Option<FootDelta> {
    a.legs
        .iter()
        .filter_map(|leg| foot_delta(leg, b.leg(leg.leg)?))
        .max_by(|a, b| {
            a.distance_mm
                .total_cmp(&b.distance_mm)
                .then_with(|| b.id.cmp(&a.id))
        })
}

fn foot_delta(a: &Leg, b: &Leg) -> Option<FootDelta> {
    if a.severed != 0 || b.severed != 0 {
        return None;
    }
    let ankles_mm = [Vec3::from(a.ankle_mm), Vec3::from(b.ankle_mm)];
    Some(FootDelta {
        id: a.leg,
        distance_mm: ankles_mm[0].distance(ankles_mm[1]),
        ankles_mm,
    })
}

impl Attempt {
    fn at_index(&self, tick: u32) -> usize {
        self.frames
            .partition_point(|frame| frame.tick <= tick)
            .saturating_sub(1)
    }

    fn at(&self, tick: u32) -> &Frame {
        &self.frames[self.at_index(tick)]
    }

    fn last(&self) -> u32 {
        self.frames.last().unwrap().tick
    }
}

struct Pair {
    attempts: [Attempt; 2],
    rate: u32,
    origin: Vec3,
    events: Vec<u32>,
    foot_deltas: Vec<(u32, f32)>,
    first_difference: Option<u32>,
}

impl Pair {
    fn load(paths: [&Path; 2]) -> Result<Self, String> {
        let parse = |path: &Path| -> Result<(Attempt, u32), String> {
            let input = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut trace: Trace =
                serde_json::from_slice(&input).map_err(|e| format!("{}: {e}", path.display()))?;
            if trace.schema_version != 1 || trace.tick_rate == 0 || trace.cases.len() != 1 {
                return Err("Нужна одна попытка формата walking_lab v1".into());
            }
            let attempt = trace.cases.pop().unwrap();
            if attempt.frames.is_empty()
                || !attempt
                    .frames
                    .windows(2)
                    .all(|pair| pair[0].tick < pair[1].tick)
            {
                return Err("В попытке отсутствуют упорядоченные кадры".into());
            }
            Ok((attempt, trace.tick_rate))
        };
        Self::align(parse(paths[0])?, parse(paths[1])?)
    }

    fn align((a, rate): (Attempt, u32), (b, rate_b): (Attempt, u32)) -> Result<Self, String> {
        if rate != rate_b
            || a.key != b.key
            || a.surface != b.surface
            || a.walker != b.walker
            || a.frames[0].tick != b.frames[0].tick
        {
            return Err("Попытки должны иметь общий стенд, ходока и шкалу тиков".into());
        }
        let [x, _, z] = a.frames[0].root_mm;
        let origin = Vec3::new(x, a.frames[0].ground_y_mm, z);
        let mut events: Vec<_> = [&a, &b]
            .into_iter()
            .flat_map(|attempt| attempt.frames.iter())
            .filter(|frame| frame.twitch_flag != 0 || !frame.events.is_empty())
            .map(|frame| frame.tick)
            .collect();
        let first_difference = a
            .frames
            .iter()
            .zip(&b.frames)
            .find_map(|(a, b)| {
                (a.tick != b.tick
                    || a.root_mm != b.root_mm
                    || a.head_rad != b.head_rad
                    || a.tilt_deg != b.tilt_deg
                    || a.legs != b.legs
                    || a.events != b.events)
                    .then_some(a.tick.min(b.tick))
            })
            .or_else(|| (a.last() != b.last()).then(|| a.last().min(b.last()) + 1));
        events.extend(first_difference);
        events.sort_unstable();
        events.dedup();
        // Use ticks recorded by both sides. Holding the last pose is useful for
        // playback, but there is no paired measurement after either run ends.
        let foot_deltas = a
            .frames
            .iter()
            .filter_map(|frame| {
                let other = b.at(frame.tick);
                (frame.tick == other.tick)
                    .then(|| {
                        largest_foot_delta(frame, other)
                            .map(|delta| (frame.tick, delta.distance_mm))
                    })
                    .flatten()
            })
            .collect();
        Ok(Self {
            attempts: [a, b],
            rate,
            origin,
            events,
            foot_deltas,
            first_difference,
        })
    }

    fn first(&self) -> u32 {
        self.attempts[0].frames[0].tick
    }
    fn last(&self) -> u32 {
        self.attempts[0].last().max(self.attempts[1].last())
    }
    fn frames(&self, tick: u32) -> [&Frame; 2] {
        self.attempts.each_ref().map(|attempt| attempt.at(tick))
    }
    fn point(&self, mm: [f32; 3]) -> Vec3 {
        (Vec3::from(mm) - self.origin) * 0.001
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Control {
    Close,
    Course(usize),
    Walker(usize),
    Run,
    Play,
    Speed(u8),
    Step(i32),
    Event(i8),
    Difference,
    Overlay(bool),
    Displacement,
    Terrain,
    FocusFoot(usize),
    CloseUp,
    Volume(bool),
    History,
    Layer(usize),
    View(usize),
}

#[derive(Clone)]
pub(super) struct Input {
    pub weights: Option<PathBuf>,
    pub label: String,
}

pub(super) struct Stage {
    pub open: bool,
    pub cameras: Option<[Entity; 3]>,
    pub course: usize,
    pub walker: usize,
    pub overlay: bool,
    pub displacement: bool,
    pub layers: [bool; 5],
    pub terrain: bool,
    pub focus_foot: Option<usize>,
    pub close_up: bool,
    pub volume: bool,
    pub history: bool,
    pub labels: [String; 2],
    pub message: String,
    pub running: bool,
    pub playing: bool,
    pub autoplay: bool,
    pub speed: u8,
    pub completed: bool,
    pub tick: u32,
    phase: f32,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    display_height: f32,
    orbiting: bool,
    pair: Option<Pair>,
    inputs: Option<[Input; 2]>,
    job: Mutex<Option<mpsc::Receiver<Result<Pair, String>>>>,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            open: false,
            cameras: None,
            course: 3,
            walker: 0,
            overlay: false,
            displacement: true,
            layers: [true, true, true, true, false],
            terrain: true,
            focus_foot: None,
            close_up: false,
            volume: true,
            history: false,
            labels: [String::new(), String::new()],
            message: String::new(),
            running: false,
            playing: false,
            autoplay: false,
            speed: 1,
            completed: false,
            tick: 0,
            phase: 0.,
            yaw: -0.72,
            pitch: 0.70,
            zoom: 1.,
            display_height: 4.,
            orbiting: false,
            pair: None,
            inputs: None,
            job: Mutex::default(),
        }
    }
}

impl Stage {
    pub fn ready(&self) -> bool {
        self.pair.is_some()
    }

    pub fn bounds(&self) -> Option<(u32, u32)> {
        self.pair.as_ref().map(|pair| (pair.first(), pair.last()))
    }

    pub fn events(&self) -> &[u32] {
        self.pair
            .as_ref()
            .map_or(&[], |pair| pair.events.as_slice())
    }

    pub fn difference(&self) -> Option<u32> {
        self.pair.as_ref()?.first_difference
    }

    pub fn foot_deltas(&self) -> &[(u32, f32)] {
        self.pair.as_ref().map_or(&[], |pair| &pair.foot_deltas)
    }

    pub fn events_for(&self, side: usize) -> impl Iterator<Item = u32> + '_ {
        self.pair.iter().flat_map(move |pair| {
            pair.attempts[side]
                .frames
                .iter()
                .filter(|frame| frame.twitch_flag != 0 || !frame.events.is_empty())
                .map(|frame| frame.tick)
        })
    }

    pub fn has_terrain(&self) -> bool {
        self.pair.as_ref().is_some_and(|pair| {
            pair.attempts[0].frames[0]
                .terrain
                .as_ref()
                .is_some_and(terrain::Patch::valid)
        })
    }

    pub fn legs(&self, side: usize) -> impl Iterator<Item = usize> + '_ {
        self.pair
            .iter()
            .flat_map(move |pair| pair.attempts[side].frames[0].legs.iter().map(|leg| leg.leg))
    }

    fn delta(&self, [a, b]: [&Frame; 2]) -> Option<FootDelta> {
        match self.focus_foot {
            Some(id) => foot_delta(a.leg(id)?, b.leg(id)?),
            None => largest_foot_delta(a, b),
        }
    }

    pub fn input(&self, side: usize) -> Option<&Input> {
        self.inputs.as_ref()?.get(side)
    }

    pub fn open(&mut self, repo: Option<&Path>, inputs: [Input; 2]) {
        self.open = true;
        if !self.running {
            self.inputs = Some(inputs);
            self.run(repo);
        }
    }

    fn run(&mut self, repo: Option<&Path>) {
        if self.running {
            return;
        }
        let (Some(repo), Some(inputs)) = (repo, self.inputs.as_ref()) else {
            self.completed = false;
            self.message = "Для прогона нужен проект с бинарником walking_lab".into();
            return;
        };
        let repo = repo.to_owned();
        let weights = inputs.each_ref().map(|input| input.weights.clone());
        self.labels = inputs.each_ref().map(|input| input.label.clone());
        let walker = WALKER_IDS[self.walker];
        let course = COURSES[self.course];
        self.launch(move || run_pair(&repo, walker, course, weights));
    }

    fn launch(&mut self, work: impl FnOnce() -> Result<Pair, String> + Send + 'static) {
        self.pair = None;
        self.playing = false;
        self.completed = false;
        self.running = true;
        self.message = "Симулятор записывает две попытки…".into();
        let (tx, rx) = mpsc::channel();
        *self.job.get_mut().unwrap() = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }

    pub fn poll(&mut self) -> bool {
        let job = self.job.get_mut().unwrap();
        let result = match job.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(result)) => result,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                Err("Не удалось прочитать попытки".into())
            }
            _ => return false,
        };
        *job = None;
        self.running = false;
        match result {
            Ok(pair) => {
                let preview = pair.first() + (pair.last() - pair.first()) / 3;
                self.tick = if self.autoplay {
                    pair.first()
                } else {
                    pair
                        .first_difference
                        .map(|tick| tick.saturating_add(9).min(pair.last()))
                        .unwrap_or(preview)
                };
                self.playing = self.autoplay;
                self.message = if pair.first_difference.is_none() {
                    "Позы и события A/B совпали на всём отрезке".into()
                } else {
                    String::new()
                };
                self.pair = Some(pair);
            }
            Err(error) => self.message = error,
        }
        true
    }

    pub fn control(&mut self, action: Control, repo: Option<&Path>) {
        match action {
            Control::Close => {
                self.open = false;
                self.playing = false;
            }
            Control::Course(index) => {
                if self.course != index {
                    self.course = index;
                    self.run(repo);
                }
            }
            Control::Walker(index) => {
                if self.walker != index {
                    self.walker = index;
                    self.focus_foot = None;
                    self.close_up = false;
                    self.run(repo);
                }
            }
            Control::Run => self.run(repo),
            Control::Play => {
                if let Some(pair) = &self.pair {
                    if self.tick >= pair.last() {
                        self.tick = pair.first();
                    }
                    self.completed = false;
                    self.phase = 0.;
                    self.playing = !self.playing;
                }
            }
            Control::Speed(speed) => self.speed = speed,
            Control::Step(delta) => self.seek(self.tick.saturating_add_signed(delta)),
            Control::Difference => {
                if let Some(tick) = self.difference() {
                    self.seek(tick);
                }
            }
            Control::Event(delta) => {
                if let Some(pair) = &self.pair {
                    let tick = if delta < 0 {
                        pair.events.iter().rev().find(|tick| **tick < self.tick)
                    } else {
                        pair.events.iter().find(|tick| **tick > self.tick)
                    };
                    if let Some(&tick) = tick {
                        self.seek(tick);
                    }
                }
            }
            Control::Overlay(overlay) => self.overlay = overlay,
            Control::Displacement => self.displacement = !self.displacement,
            Control::Terrain => self.terrain = !self.terrain,
            Control::FocusFoot(id) => {
                self.focus_foot = (self.focus_foot != Some(id)).then_some(id);
                if self.focus_foot.is_none() {
                    self.close_up = false;
                }
            }
            Control::CloseUp => {
                if self.focus_foot.is_some() {
                    self.close_up = !self.close_up;
                    self.zoom = 1.;
                }
            }
            Control::Volume(volume) => self.volume = volume,
            Control::History => self.history = !self.history,
            Control::Layer(index) => self.layers[index] = !self.layers[index],
            Control::View(index) => {
                let heading = self
                    .pair
                    .as_ref()
                    .map_or(0., |pair| pair.attempts[0].at(self.tick).head_rad);
                (self.yaw, self.pitch) = [
                    (-heading - 0.72, 0.70),
                    (-heading, 0.18),
                    (-heading - 0.24, 1.54),
                ][index];
                self.zoom = 1.;
            }
        }
    }

    pub fn seek(&mut self, tick: u32) {
        if let Some((first, last)) = self.bounds() {
            self.tick = tick.clamp(first, last);
        }
        self.playing = false;
        self.completed = false;
        self.phase = 0.;
    }

    fn tick(&mut self, dt: f32) {
        let Some(pair) = &self.pair else { return };
        if !self.playing {
            return;
        }
        self.phase += dt.min(0.25) * pair.rate as f32 * f32::from(self.speed);
        let steps = self.phase.floor() as u32;
        self.phase -= steps as f32;
        self.tick = self.tick.saturating_add(steps).min(pair.last());
        self.playing = self.tick < pair.last();
        self.completed = !self.playing;
    }

    fn label(&self, field: &LiveText) -> String {
        match field {
            LiveText::HistoryTime(_) => String::new(),
            LiveText::Scale => {
                let size = scale_length(self.display_height);
                if size < 1. { format!("{:.0} см", size * 100.) } else { format!("{size:.0} м") }
            }
            LiveText::FootDetail(side) => {
                let Some(id) = self.focus_foot else { return String::new() };
                let Some(leg) = self.pair.as_ref().and_then(|pair| pair.attempts[*side].at(self.tick).leg(id)) else {
                    return format!("Лапа {} · нет записи", id + 1);
                };
                if leg.severed != 0 {
                    return format!("Лапа {} потеряна", id + 1);
                }
                let mut summary = format!("Лапа {}", id + 1);
                if let Some(gap) = leg.foot_gap_mm {
                    summary.push_str(&format!("  ·  Зазор {gap:+.0} мм"));
                }
                if let Some(goal) = leg.swing_goal_mm.filter(|_| matches!(leg.phase(), FootPhase::Swing(_))) {
                    let distance = Vec3::from(leg.ankle_mm).distance(Vec3::from(goal));
                    summary.push_str(&format!("  ·  До цели {distance:.0} мм"));
                }
                summary
            }
            LiveText::Foot(side, id) => {
                let phase = self.foot_phase(*side, *id);
                let status = match phase {
                    Some(FootPhase::Contact) => "Опора".into(),
                    Some(FootPhase::Pending) => "Проверка".into(),
                    Some(FootPhase::Swing(progress)) => format!("Перенос {:.0}%", progress * 100.),
                    Some(FootPhase::Airborne) => "Без опоры".into(),
                    Some(FootPhase::Lost) => "Потеряна".into(),
                    None => "Нет данных".into(),
                };
                format!("{} {status}", id + 1)
            }
            LiveText::Delta => self.pair.as_ref().map_or_else(String::new, |pair| {
                let [a, b] = pair.frames(self.tick);
                if a.tick != self.tick || b.tick != self.tick {
                    return "Смещение · нужен кадр обеих попыток".into();
                }
                let body = a.pelvis_mm().distance(b.pelvis_mm());
                if let Some(id) = self.focus_foot {
                    return match self.delta([a, b]) {
                        Some(foot) => format!("Таз Δ {body:.0} мм   ·   Лапа {} Δ {:.0} мм", id + 1, foot.distance_mm),
                        None => format!("Лапа {} · нет пары целых лап", id + 1),
                    };
                }
                match self.delta([a, b]) {
                    Some(foot) if foot.distance_mm >= 0.5 => format!(
                        "Таз Δ {:.0} мм   ·   Макс. Δ лапы {:.0} мм (№{})", body, foot.distance_mm, foot.id + 1
                    ),
                    Some(_) => format!("Таз Δ {body:.0} мм   ·   Лапы совпадают в пределах 1 мм"),
                    None => format!("Таз Δ {body:.0} мм   ·   Нет общих целых лап"),
                }
            }),
            LiveText::Time => self.pair.as_ref().map_or_else(String::new, |pair| format!("Тик {} / {}  ·  {:.2} с", self.tick, pair.last(), (self.tick - pair.first()) as f32 / pair.rate as f32)),
            LiveText::Attempt(side) => self.pair.as_ref().map_or_else(String::new, |pair| {
                let attempt = &pair.attempts[*side];
                let frame = attempt.at(self.tick);
                let planted = frame.legs.iter().filter(|leg| leg.planted != 0 && leg.ready != 0 && leg.severed == 0).count();
                let event = frame.events.first().map(|event| format!("  ·  Лапа {}: {}", event.leg + 1, event_reason(&event.reason))).unwrap_or_default();
                let end = if self.tick > attempt.last() { "  ·  Последний кадр" } else { "" };
                format!("Опор {planted}/{}  ·  Наклон {:.1}°  ·  Запас опоры {:+.0} мм  ·  Ход {:.0}%{event}{end}", frame.legs.len(), frame.tilt_deg, frame.com_margin_mm, frame.speed_pct)
            }),
        }
    }

    fn foot_phase(&self, side: usize, id: usize) -> Option<FootPhase> {
        self.pair.as_ref()?.attempts[side]
            .at(self.tick)
            .leg(id)
            .map(Leg::phase)
    }

    fn foot_color(&self, side: usize, id: usize) -> Color {
        match self.foot_phase(side, id) {
            Some(FootPhase::Contact) => CONTACT,
            Some(FootPhase::Pending) => PENDING,
            Some(FootPhase::Swing(_)) => COLORS[side],
            Some(FootPhase::Lost) => theme::DANGER_TEXT,
            _ => theme::MUTED,
        }
    }
}

fn event_reason(reason: &str) -> &str {
    match reason {
        "Reset" => "сброс шага",
        "LaneFit" => "цель смещена в коридор шага",
        "Reproject" => "цель привязана к рельефу",
        "SideGuard" => "выход из коридора шага",
        "LandingBlocked" => "посадку перекрыло препятствие",
        "LandingRejected" => "посадка отклонена",
        "SupportRecovery" => "восстановление опоры",
        "SupportReady" => "опора подтверждена",
        "SupportChanged" => "опора изменилась",
        "SupportMoving" => "опора движется",
        "SupportRemoved" => "опора исчезла",
        "SupportRejected" => "опора отклонена",
        "SupportAlternative" => "выбрана запасная опора",
        "GoalEnvelope" => "цель ограничена досягаемостью",
        "LiftPhase" => "начало переноса по фазе",
        "LiftUrgent" => "досрочный перенос",
        "Supported" => "опора принята",
        "SourceChanged" => "сменилась поверхность",
        "PartialSole" => "частичная опора",
        "Moving" => "перенос",
        "Removed" => "опора разрушена",
        "Unsupported" => "опора потеряна",
        "Obstructed" => "препятствие",
        "Unreachable" => "цель вне досягаемости",
        "Normal" => "наклон опоры",
        _ => reason,
    }
}

fn run_pair(
    repo: &Path,
    walker: &str,
    (surface, scenario, leg_loss): (EngineSurface, &str, bool),
    weights: [Option<PathBuf>; 2],
) -> Result<Pair, String> {
    let worker = std::env::var_os("RTS_ML_WALKING_LAB")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            repo.join(if cfg!(windows) {
                "target/sim-test/walking_lab.exe"
            } else {
                "target/sim-test/walking_lab"
            })
        });
    if !worker.is_file() {
        return Err(
            "Соберите walking_lab в профиле sim-test или задайте RTS_ML_WALKING_LAB".into(),
        );
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let ticks = match surface {
        EngineSurface::SCanyonCauseway | EngineSurface::CrossSideSlope => surface.default_ticks(),
        _ => 240,
    }.to_string();
    let surface = surface.slug();
    let dir = repo
        .join("out/ml-spatial")
        .join(format!("{stamp}-{walker}-{surface}-{scenario}"));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let paths = [dir.join("a.json"), dir.join("b.json")];
    for (path, weights) in paths.iter().zip(weights) {
        let mut command = Command::new(&worker);
        command
            .current_dir(repo)
            .env("RTS_WALK_TRACE_TERRAIN", "1")
            .args([
                "--walkers",
                walker,
                "--surfaces",
                surface,
                "--scenario",
                scenario,
                "--ticks",
                &ticks,
                "--jobs",
                "1",
                "--quiet",
            ])
            .arg("--trace-out")
            .arg(path)
            .arg("--locomotion-mode")
            .arg(if weights.is_some() {
                "hybrid"
            } else {
                "classical"
            });
        if let Some(weights) = weights {
            command.arg("--walking-ml").arg(weights);
        }
        if leg_loss {
            command.args(["--fault-tick", "58", "--sever-legs", "0"]);
        }
        let result = hidden(&mut command)
            .output()
            .map_err(|e| format!("walking_lab: {e}"))?;
        if !result.status.success() {
            let text = String::from_utf8_lossy(&result.stderr);
            return Err(format!(
                "walking_lab {}: {}",
                result.status,
                text.lines().last().unwrap_or("ошибка прогона")
            ));
        }
    }
    Pair::load([&paths[0], &paths[1]])
}

pub fn draw(
    lab: Res<Laboratory>,
    menu: Option<Res<frontend::Menu>>,
    time: Res<Time>,
    training: Option<ResMut<Training>>,
    mut cameras: Query<(
        &mut CameraMarker,
        &mut Camera,
        &mut Transform,
        &mut Projection,
    )>,
    viewport: Query<(&Viewport, &RelativeCursorPosition, &ComputedNode)>,
    timeline: Query<(&RelativeCursorPosition, &Interaction), With<Timeline>>,
    mut timeline_cursor: Query<(&TimelineCursor, &mut Node)>,
    (mut rulers, mut history_tags): (
        Query<(&ScaleBar, &mut Node), Without<TimelineCursor>>,
        Query<(&HistoryTag, &mut Node), (Without<TimelineCursor>, Without<ScaleBar>)>,
    ),
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut labels: Query<(&LiveText, &mut Text, &mut TextColor)>,
    (mut land, mut rig): (terrain::DisplayTiles, rig::DisplayRig),
    (mut gizmos, mut reference, mut grid, mut delta_lines, mut past_a, mut past_b): (
        Gizmos<MotionGizmos>,
        Gizmos<MotionReference>,
        Gizmos<MotionGrid>,
        Gizmos<MotionDisplacement>,
        Gizmos<MotionHistoryA>,
        Gizmos<MotionHistoryB>,
    ),
) {
    let Some(mut training) = training else { return };
    let stage = &mut training.spatial;
    let active =
        lab.active() && lab.training_open && stage.open && !menu.is_some_and(|menu| menu.shown());
    for (mut mark, mut camera, ..) in &mut cameras {
        let visible = active && stage.overlay == (mark.slot == OVERLAY);
        if camera.is_active != visible {
            camera.is_active = visible;
            mark.fitted_height = 0.;
        }
    }
    if !active {
        stage.orbiting = false;
        return;
    }
    stage.tick(time.delta_secs());
    if let Some((first, last)) = stage.bounds() {
        if let Ok((cursor, interaction)) = timeline.single() {
            if *interaction == Interaction::Pressed && mouse.pressed(MouseButton::Left) {
                if let Some(position) = cursor.normalized {
                    let fraction = (position.x + 0.5).clamp(0., 1.);
                    stage.seek(first + (fraction * (last - first) as f32).round() as u32);
                }
            }
        }
    }
    let mut over = false;
    let mut aspect = [2.; 3];
    let mut logical_height = [0.; 3];
    for (pane, cursor, bounds) in &viewport {
        over |= cursor.cursor_over();
        let size = bounds.size();
        if size.y > 0. && size.x > 0. {
            aspect[pane.0] = size.x / size.y;
            logical_height[pane.0] = size.y * bounds.inverse_scale_factor();
        }
    }
    if mouse.just_pressed(MouseButton::Right) && over {
        stage.orbiting = true;
    }
    if !mouse.pressed(MouseButton::Right) {
        stage.orbiting = false;
    }
    if stage.orbiting {
        stage.yaw -= motion.delta.x * 0.012;
        stage.pitch = (stage.pitch + motion.delta.y * 0.010).clamp(0.12, 1.54);
    }
    if over {
        let dy = scroll.delta.y
            * if scroll.unit == MouseScrollUnit::Pixel {
                0.02
            } else {
                1.
            };
        stage.zoom = (stage.zoom * (-dy * 0.10).exp()).clamp(0.42, 3.5);
    }
    land.show(stage, stage.pair.as_ref());
    rig.show(stage, stage.pair.as_ref());
    let Some(pair) = &stage.pair else { return };
    let poses = pair.frames(stage.tick);
    let previous = if stage.history {
        history::samples(pair, stage.tick)
    } else {
        [None; HISTORY_COUNT]
    };
    let first = pair.first();
    let span = (pair.last() - first).max(1) as f32;
    for (marker, mut node) in &mut timeline_cursor {
        let tick = match *marker {
            TimelineCursor::Current => Some(stage.tick),
            TimelineCursor::Previous(index) => previous[index].map(|poses| poses[0].tick),
        };
        let display = if tick.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if let Some(tick) = tick {
            let left = percent((100. * (tick - first) as f32 / span).min(99.8));
            if node.left != left {
                node.left = left;
            }
        }
    }
    let eye = Vec3::new(
        stage.yaw.sin() * stage.pitch.cos(),
        stage.pitch.sin(),
        stage.yaw.cos() * stage.pitch.cos(),
    );
    let rotation = Transform::from_translation(eye)
        .looking_at(Vec3::ZERO, Vec3::Y)
        .rotation;
    let fits = framing::fit(pair, poses, stage, rotation, aspect, &previous);
    let mut size = [0.; 3];
    for (mut mark, camera, mut transform, mut projection) in &mut cameras {
        if !camera.is_active {
            continue;
        }
        let fit = fits[mark.slot];
        let smooth = stage.playing && !stage.orbiting && mark.fitted_height > 0.;
        let ease = 1. - (-8. * time.delta_secs()).exp();
        mark.centre = if smooth {
            let shift = (mark.centre - fit.centre) * (1. - ease);
            let local = rotation.inverse() * shift;
            let extent = local.y.abs().max(local.x.abs() / aspect[mark.slot].max(0.4));
            let padding = (fit.height - fit.height / 1.35) * 0.5;
            // Use the fit's padding for camera lag while keeping the same
            // scale in both comparison panes.
            fit.centre + shift * (padding / extent.max(padding)).min(1.)
        } else {
            fit.centre
        };
        mark.fitted_height = if smooth {
            (mark.fitted_height + (fit.height - mark.fitted_height) * ease).max(fit.height)
        } else {
            fit.height
        };
        let height = mark.fitted_height * stage.zoom;
        size[mark.slot] = height;
        transform.set_if_neq(
            Transform::from_translation(mark.centre + eye * 38.).with_rotation(rotation),
        );
        if let Projection::Orthographic(ortho) = &mut *projection {
            ortho.scaling_mode = ScalingMode::FixedVertical {
                viewport_height: height,
            };
        }
    }
    let display_height = size[if stage.overlay { OVERLAY } else { 0 }].max(0.01);
    for (bar, mut node) in &mut rulers {
        let width = scale_length(display_height) * logical_height[bar.0] / display_height;
        if node.width != px(width) {
            node.width = px(width);
        }
    }
    {
        let to_camera = rotation.inverse();
        for (tag, mut node) in &mut history_tags {
            let slot = tag.slot;
            let position = previous[tag.index]
                .filter(|_| size[slot] > 0.)
                .and_then(|frames| {
                    let to_view = |poses| {
                        let anchor = history::anchor(poses, slot, stage)?;
                        let local = to_camera * (pair.point(anchor.to_array()) - fits[slot].centre);
                        Some(
                            Vec2::new(local.x / (size[slot] * aspect[slot]), -local.y / size[slot])
                                + Vec2::splat(0.5),
                        )
                    };
                    let p = to_view(frames)?;
                    let width = logical_height[slot] * aspect[slot];
                    let separated = to_view(poses).is_none_or(|current| {
                        let displacement = (p - current).abs();
                        displacement.x * width > 25. || displacement.y * logical_height[slot] > 22.
                    });
                    (separated && (0.015..=0.88).contains(&p.x) && (0.16..=0.88).contains(&p.y))
                        .then_some(p)
                });
            let display = if position.is_some() {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
            if let Some(position) = position {
                let offset = (tag.index + 1) % 2;
                let left = percent(100. * position.x);
                let top = percent(100. * position.y - 8. + offset as f32 * 3.);
                if node.left != left {
                    node.left = left;
                }
                if node.top != top {
                    node.top = top;
                }
            }
        }
    }
    draw_grid(&mut grid, fits[OVERLAY].centre, fits[OVERLAY].height);
    if stage.history {
        history::draw(&mut past_a, pair, stage, &previous, 0);
        history::draw(&mut past_b, pair, stage, &previous, 1);
    }
    draw_attempt(&mut gizmos, stage, pair, 0, &pair.attempts[0], poses[0]);
    draw_attempt(&mut reference, stage, pair, 1, &pair.attempts[1], poses[1]);
    if stage.layers[0] {
        draw_skeleton(&mut gizmos, pair, stage, 0, poses);
        draw_skeleton(&mut reference, pair, stage, 1, poses);
    }
    if stage.overlay && stage.displacement && poses.iter().all(|pose| pose.tick == stage.tick) {
        if let Some(delta) = stage.delta(poses) {
            if delta.distance_mm >= 45. {
                let [from, to] = delta.ankles_mm.map(|point| pair.point(point.to_array()));
                delta_lines
                    .arrow(from, to, DELTA)
                    .with_tip_length((delta.distance_mm * 0.00035).min(0.19));
                if delta.distance_mm >= 180. {
                    ring(&mut delta_lines, from, 0.076, DELTA, 14);
                    ring(&mut delta_lines, to, 0.076, DELTA, 4);
                }
            }
        }
    }
    let age = previous.map(|past| {
        past.map(|poses| {
            let elapsed = (stage.tick - poses[0].tick) as f32 / pair.rate as f32;
            format!("-{elapsed:.2} с").replace('.', ",")
        })
    });
    stage.display_height = display_height;
    for (field, mut text, mut color) in &mut labels {
        let value = match *field {
            LiveText::HistoryTime(index) => age[index].clone().unwrap_or_default(),
            _ => stage.label(field),
        };
        if text.0 != value {
            text.0 = value;
        }
        if let LiveText::Foot(side, id) = *field {
            color.set_if_neq(TextColor(stage.foot_color(side, id)));
        }
    }
}

fn draw_grid(gizmos: &mut Gizmos<MotionGrid>, centre: Vec3, radius: f32) {
    let width = (radius * 1.8).ceil().clamp(14., 48.) as i32;
    let origin = Vec3::new(centre.x.round(), -0.055, centre.z.round());
    for step in -width..=width {
        let f = step as f32;
        let w = width as f32;
        let ink = if step % 5 == 0 {
            Color::srgb(0.13, 0.19, 0.23)
        } else {
            Color::srgb(0.055, 0.09, 0.11)
        };
        gizmos.line(
            origin + Vec3::new(f, 0., -w),
            origin + Vec3::new(f, 0., w),
            ink,
        );
        gizmos.line(
            origin + Vec3::new(-w, 0., f),
            origin + Vec3::new(w, 0., f),
            ink,
        );
    }
}

fn same_bone(a: [Vec3; 2], b: [Vec3; 2]) -> bool {
    const MERGE_DISTANCE_SQUARED: f32 = 0.04 * 0.04;
    a.into_iter()
        .zip(b)
        .all(|(a, b)| a.distance_squared(b) <= MERGE_DISTANCE_SQUARED)
}

fn draw_skeleton<C: GizmoConfigGroup>(
    gizmos: &mut Gizmos<C>,
    pair: &Pair,
    stage: &Stage,
    side: usize,
    frames: [&Frame; 2],
) {
    let overlay = stage.overlay;
    let lines = overlay || !stage.volume;
    let pose = frames[side];
    let other = frames[1 - side];
    let color = COLORS[side];
    let point = |mm| pair.point(mm);
    let stroke = |gizmos: &mut Gizmos<C>,
                  points: [[f32; 3]; 2],
                  reference: Option<[[f32; 3]; 2]>,
                  opacity: f32| {
        let [from, to] = points.map(point);
        let shared = overlay
            && reference.is_some_and(|reference| same_bone([from, to], reference.map(point)));
        if (overlay && side == 1) || shared {
            // Exact overlaps are submitted once, with alternating colors.
            // This keeps both sources visible independently of depth order.
            if shared && side == 1 {
                return;
            }
            let segments = (from.distance(to) / 0.14).ceil().clamp(2., 28.) as usize;
            for index in 0..segments {
                if !shared && index % 2 != 0 {
                    continue;
                }
                let ink = if shared { COLORS[index % 2] } else { color };
                gizmos.line(
                    from.lerp(to, index as f32 / segments as f32),
                    from.lerp(to, (index + 1) as f32 / segments as f32),
                    ink.with_alpha(opacity),
                );
            }
        } else {
            gizmos.line(from, to, color.with_alpha(opacity));
        }
    };
    if lines && !stage.close_up && pose.legs.len() > 1 {
        let edges = if pose.legs.len() == 2 {
            1
        } else {
            pose.legs.len()
        };
        for (a, b) in pose
            .legs
            .iter()
            .zip(pose.legs.iter().cycle().skip(1))
            .take(edges)
        {
            let reference = other
                .leg(a.leg)
                .zip(other.leg(b.leg))
                .map(|(a, b)| [a.hip_mm, b.hip_mm]);
            stroke(gizmos, [a.hip_mm, b.hip_mm], reference, 0.84);
        }
    }
    for leg in &pose.legs {
        let emphasis = if stage.focus_foot.is_none_or(|id| id == leg.leg) {
            1.
        } else {
            0.27
        };
        if leg.severed != 0 {
            let hip = point(leg.hip_mm);
            for axis in [Vec3::X, Vec3::Z] {
                gizmos.line(
                    hip - axis * 0.12,
                    hip + axis * 0.12,
                    theme::DANGER_TEXT.with_alpha(emphasis),
                );
            }
            continue;
        }
        if !lines {
            continue;
        }
        let reference = other.leg(leg.leg).filter(|leg| leg.severed == 0);
        stroke(
            gizmos,
            [leg.hip_mm, leg.knee_mm],
            reference.map(|r| [r.hip_mm, r.knee_mm]),
            emphasis,
        );
        stroke(
            gizmos,
            [leg.knee_mm, leg.ankle_mm],
            reference.map(|r| [r.knee_mm, r.ankle_mm]),
            emphasis * if leg.planted != 0 { 0.94 } else { 0.73 },
        );
        let centre = point(leg.knee_mm);
        if overlay && side == 1 {
            ring(gizmos, centre, 0.10, color.with_alpha(emphasis), 4);
        } else {
            gizmos
                .sphere(centre, 0.065, color.with_alpha(emphasis))
                .resolution(6);
        }
    }
    if !stage.close_up {
        let pelvis = point(pose.pelvis_mm().to_array()) + Vec3::Y * if lines { 0. } else { 0.32 };
        let forward = Vec3::new(pose.head_rad.cos(), 0., pose.head_rad.sin());
        gizmos
            .arrow(pelvis, pelvis + forward * 0.86 + Vec3::Y * 0.12, color)
            .with_tip_length(0.17);
    }
}

fn draw_attempt<C: GizmoConfigGroup>(
    gizmos: &mut Gizmos<C>,
    stage: &Stage,
    pair: &Pair,
    side: usize,
    attempt: &Attempt,
    frame: &Frame,
) {
    let color = COLORS[side];
    let point = |mm| pair.point(mm);
    let [x, _, z] = frame.root_mm;
    let base = point([x, frame.ground_y_mm, z]);
    let root = point(frame.root_mm);
    if stage.layers[1] {
        let emphasis = if stage.close_up {
            0.19
        } else if stage.focus_foot.is_some() {
            0.46
        } else {
            1.
        };
        let stride = attempt.frames.len().div_ceil(68).max(1);
        let route = |f: &Frame| {
            let [x, _, z] = f.root_mm;
            point([x, f.ground_y_mm + 35., z])
        };
        let last = attempt.frames.len() - 1;
        for index in (0..last).step_by(stride) {
            let from = &attempt.frames[index];
            let to = &attempt.frames[(index + stride).min(last)];
            let opacity = match stage.tick.checked_sub(to.tick) {
                Some(age) if age < pair.rate * 2 => 0.70,
                Some(_) => 0.28,
                None => 0.17,
            };
            gizmos.line(route(from), route(to), color.with_alpha(opacity * emphasis));
        }
        let [gx, gz] = attempt.goal_mm;
        let goal = point([gx, frame.ground_y_mm + 80., gz]);
        let direction = (goal - base).normalize_or_zero() * 1.35;
        if direction.length_squared() > 0. {
            gizmos.arrow(
                base + Vec3::Y * 0.08,
                base + Vec3::Y * 0.08 + direction,
                color.with_alpha(0.55 * emphasis),
            );
        }
    }
    if stage.layers[2] && !stage.close_up {
        let ground = |at: [f32; 2]| point([at[0], frame.ground_y_mm + 24., at[1]]);
        let ink = if frame.com_margin_mm < 0. {
            theme::DANGER_TEXT
        } else {
            CONTACT
        };
        let polygon = &frame.support_poly_xz_mm;
        if polygon.len() > 1 {
            for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
                gizmos.line(ground(*a), ground(*b), ink.with_alpha(0.78));
            }
        }
        gizmos.line(
            root + Vec3::Y * 0.06,
            base + Vec3::Y * 0.04,
            ink.with_alpha(0.56),
        );
        ring(gizmos, base + Vec3::Y * 0.035, 0.16, ink, 18);
    }
    for leg in &frame.legs {
        if leg.severed != 0 || stage.focus_foot.is_some_and(|id| id != leg.leg) {
            continue;
        }
        let phase = leg.phase();
        let foot = point(leg.ankle_mm);
        let sides = if stage.overlay && side == 1 { 4 } else { 18 };
        if stage.layers[4] {
            let end = attempt.at_index(frame.tick);
            let start = attempt.at_index(frame.tick.saturating_sub(pair.rate));
            for history in attempt.frames[start..=end].windows(2) {
                let past = |sample: &Frame| {
                    sample
                        .legs
                        .iter()
                        .find(|past| past.leg == leg.leg && past.severed == 0)
                        .map(|past| point(past.ankle_mm))
                };
                if let (Some(from), Some(to)) = (past(&history[0]), past(&history[1])) {
                    let age = (frame.tick - history[1].tick) as f32 / pair.rate as f32;
                    gizmos.line(from, to, color.with_alpha(0.8 - 0.55 * age));
                }
            }
        }
        if matches!(phase, FootPhase::Contact | FootPhase::Pending) && stage.layers[2] {
            let [x, _, z] = leg.ankle_mm;
            let floor = point([x, leg.foot_floor_mm.unwrap_or(frame.ground_y_mm) + 25., z]);
            let ink = if matches!(phase, FootPhase::Contact) {
                CONTACT
            } else {
                PENDING
            };
            ring(gizmos, floor, 0.17, ink, sides);
            gizmos.line(foot, floor, ink.with_alpha(0.68));
        }
        if stage.layers[3] {
            if let (FootPhase::Swing(progress), Some(goal)) = (phase, leg.swing_goal_mm) {
                let target = point(goal);
                let earlier = leg.swing_from_mm.map(point).unwrap_or(foot);
                let peak = leg.swing_clearance_mm.unwrap_or_default() * 0.001;
                // Schematic swing guide between the recorded endpoints and clearance.
                let arc = |t: f32| earlier.lerp(target, t) + Vec3::Y * (4. * t * (1. - t) * peak);
                for i in 0..12 {
                    let t = i as f32 / 12.;
                    let end = (i + 1) as f32 / 12.;
                    if t < progress {
                        gizmos.line(arc(t), arc(end.min(progress)), color.with_alpha(0.90));
                    }
                    if end > progress && i % 2 == 0 {
                        gizmos.line(arc(t.max(progress)), arc(end), color.with_alpha(0.45));
                    }
                }
                ring(gizmos, target, 0.21, color.with_alpha(0.70), sides);
                gizmos.line(
                    target - Vec3::Y * 0.08,
                    target + Vec3::Y * 0.08,
                    color.with_alpha(0.70),
                );
            }
            if frame.events.iter().any(|event| {
                event.leg == leg.leg
                    && matches!(
                        event.reason.as_str(),
                        "SideGuard"
                            | "LandingBlocked"
                            | "LandingRejected"
                            | "SupportRemoved"
                            | "SupportRejected"
                            | "LiftUrgent"
                    )
            }) {
                gizmos.sphere(foot, 0.22, theme::DANGER_TEXT).resolution(8);
            }
        }
    }
}

fn ring<C: GizmoConfigGroup>(
    gizmos: &mut Gizmos<C>,
    centre: Vec3,
    radius: f32,
    ink: Color,
    sides: u32,
) {
    gizmos
        .circle(
            Isometry3d::new(centre, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
            radius,
            ink,
        )
        .resolution(sides);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn attempt(ticks: &[u32], x: f32) -> Attempt {
        let frames: Vec<_> = ticks
            .iter()
            .map(|&tick| {
                json!({
                    "tick": tick, "root_mm": [x, 1050., 7000.], "ground_y_mm": 900.,
                    "head_rad": 0., "tilt_deg": 2., "speed_pct": 33., "com_margin_mm": 10.,
                    "legs": [{
                        "leg": 0, "planted": 1, "ready": 1, "severed": 0,
                        "hip_mm": [x, 1100., 7050.], "knee_mm": [x, 1250., 7200.],
                        "ankle_mm": [x, 1000., 7300.], "foot_floor_mm": 900.
                    }]
                })
            })
            .collect();
        serde_json::from_value(json!({
            "key": "SoilGrass/Strider", "walker": "Strider", "surface": "SoilGrass",
            "goal_mm": [5000., 7000.], "frames": frames
        }))
        .unwrap()
    }

    #[test]
    fn sparse_replay_uses_worker_flags_and_holds_the_earlier_attempt() {
        let pair = Pair::align(
            (attempt(&[1, 8], 4000.), 20),
            (attempt(&[1, 8, 9, 18], 4000.), 20),
        )
        .unwrap();
        assert_eq!(pair.last(), 18);
        assert_eq!(pair.attempts[0].at(18).tick, 8);
        assert_eq!(pair.attempts[1].at(2).legs[0].ready, 1);
        assert_eq!(pair.first_difference, Some(9));
        assert_eq!(pair.foot_deltas, [(1, 0.), (8, 0.)]);
        let mut stage = Stage {
            pair: Some(pair),
            ..default()
        };
        stage.seek(50);
        assert_eq!(stage.tick, 18);
        stage.control(Control::Play, None);
        assert_eq!(stage.tick, 1);
        stage.tick(0.25);
        assert_eq!(stage.tick, 6);
    }

    #[test]
    fn overlay_uses_a_shared_origin_and_rejects_different_scenes() {
        let pair = Pair::align((attempt(&[1], 4000.), 20), (attempt(&[1], 4200.), 20)).unwrap();
        assert_eq!(pair.first_difference, Some(1));
        let a = pair.point(pair.attempts[0].at(1).root_mm);
        let b = pair.point(pair.attempts[1].at(1).root_mm);
        assert!(((b - a) - 0.2 * Vec3::X).length() < 0.0001);
        let mut other = attempt(&[1], 4200.);
        other.key = "Another/Strider".into();
        assert!(Pair::align((attempt(&[1], 4000.), 20), (other, 20)).is_err());
    }

    #[test]
    fn separated_panes_keep_one_scale_when_walkers_drift_apart() {
        let pair = Pair::align((attempt(&[1], 4000.), 20), (attempt(&[1], 39_000.), 20)).unwrap();
        let stage = Stage::default();
        let [a, b, overlay] = framing::fit(
            &pair,
            pair.frames(1),
            &stage,
            Quat::IDENTITY,
            [1.1, 1.1, 2.2],
            &[None; HISTORY_COUNT],
        );
        assert_eq!(a.height, b.height);
        assert!((b.centre.x - a.centre.x - 35.).abs() < 0.001);
        assert!(overlay.height > a.height * 4.);
    }

    #[test]
    fn close_up_keeps_the_recorded_goal_and_contact_in_the_same_view() {
        let a = attempt(&[1], 4000.);
        let mut b = attempt(&[1], 4200.);
        let leg = &mut b.frames[0].legs[0];
        leg.planted = 0;
        let goal = [5_400., 980., 7400.];
        leg.swing_goal_mm = Some(goal);
        let pair = Pair::align((a, 20), (b, 20)).unwrap();
        let stage = Stage {
            close_up: true,
            focus_foot: Some(0),
            ..default()
        };
        let [a, b, overlay] = framing::fit(
            &pair,
            pair.frames(1),
            &stage,
            Quat::IDENTITY,
            [1., 1., 2.],
            &[None; HISTORY_COUNT],
        );
        let goal = pair.point(goal);
        assert!(a.height < 3.15 && (goal.x - b.centre.x).abs() < b.height * 0.5);
        let first_contact = pair.point([4000., 900., 7300.]);
        assert!((first_contact.x - overlay.centre.x).abs() < overlay.height);
    }

    #[test]
    fn history_uses_common_recorded_ticks_and_omits_expired_or_duplicate_poses() {
        let pair = Pair::align(
            (attempt(&[1, 4, 5, 8, 9, 12, 13, 16, 17, 20], 4000.), 20),
            (attempt(&[1, 2, 4, 8, 12, 14], 4200.), 20),
        )
        .unwrap();
        let ticks = |at| {
            history::samples(&pair, at).map(|poses| poses.map(|poses| poses.map(|pose| pose.tick)))
        };
        assert_eq!(ticks(17), [Some([12, 12]), Some([8, 8]), Some([4, 4])]);
        assert_eq!(ticks(5), [Some([1, 1]), None, None]);
        assert_eq!(ticks(1), [None; HISTORY_COUNT]);
        assert_eq!(ticks(40), [None; HISTORY_COUNT]);
    }

    #[test]
    fn displacement_uses_matching_leg_ids_and_ignores_severed_limbs() {
        let mut a = attempt(&[1], 4000.);
        let mut b = attempt(&[1], 4200.);
        a.frames[0].legs.insert(0, Leg {
            leg: 3, ..serde_json::from_value(json!({
                "leg": 0, "planted": 0, "ready": 0, "severed": 1,
                "hip_mm": [0., 2000., 0.], "knee_mm": [0., 1200., 0.], "ankle_mm": [0., 1000., 0.]
            })).unwrap()
        });
        b.frames[0].legs.push(serde_json::from_value(json!({
            "leg": 3, "planted": 0, "ready": 0, "severed": 0,
            "hip_mm": [500., 2000., 0.], "knee_mm": [500., 1200., 0.], "ankle_mm": [500., 1000., 0.]
        })).unwrap());
        let delta = largest_foot_delta(a.at(1), b.at(1)).unwrap();
        assert_eq!(delta.id, 0);
        assert_eq!(delta.distance_mm, 200.);
        assert!(same_bone([Vec3::ZERO, Vec3::X], [Vec3::Y * 0.02, Vec3::X]));
        assert!(!same_bone([Vec3::ZERO, Vec3::X], [Vec3::Y * 0.06, Vec3::X]));
    }

    #[test]
    fn live_preview_starts_a_new_checkpoint_from_the_first_frame() {
        let pair = Pair::align((attempt(&[1, 8], 4000.), 20), (attempt(&[1, 8], 4200.), 20)).unwrap();
        let first = pair.first();
        let (sender, receiver) = mpsc::channel();
        sender.send(Ok(pair)).unwrap();
        let mut stage = Stage {
            autoplay: true,
            job: Mutex::new(Some(receiver)),
            ..default()
        };
        assert!(stage.poll());
        assert!(stage.playing);
        assert_eq!(stage.tick, first);
        stage.control(Control::Play, None);
        assert!(!stage.playing);
        assert!(stage.autoplay);
    }

    #[test]
    fn foot_status_distinguishes_tentative_ground_and_measured_swing() {
        let mut attempt = attempt(&[1], 4000.);
        let leg = &mut attempt.frames[0].legs[0];
        assert!(matches!(leg.phase(), FootPhase::Contact));
        leg.ready = 0;
        assert!(matches!(leg.phase(), FootPhase::Pending));
        leg.planted = 0;
        assert!(matches!(leg.phase(), FootPhase::Airborne));
        leg.swing_goal_mm = Some([100., 900., 0.]);
        leg.swing_progress = 0.45;
        assert!(matches!(leg.phase(), FootPhase::Swing(progress) if progress == 0.45));
        leg.severed = 1;
        assert!(matches!(leg.phase(), FootPhase::Lost));
    }
}
