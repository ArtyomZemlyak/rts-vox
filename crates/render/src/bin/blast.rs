// One siege gun, one real shell, a destructible target and an obstructed gas plume.
// `blast --capture out/blast --frames 330` writes reproducible PNG frames.
// `--weapon energy` selects the long range and seven energy stages.
// `--shots out/blast` writes key stages. Space pauses, R restarts, Esc exits.
// `--load out/x/fixture.bin` opens a range snapshot (`sim-cli` fixtures).
// `--play-recording FILE.rtsr` replays existing lab inputs on a matching --load snapshot.
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::DirectionalLightShadowMap;
use bevy::mesh::Indices;
use bevy::prelude::*;
use bevy::render::render_resource::PrimitiveTopology;
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use bevy::window::PresentMode;
use modding::explosion::{Delivery, ExplosionConfig};
use modding::range::{RangeLayout, RangeUnitKind};
use render::gas::{GasCamera, GasInput, GasPlugin, TerrainWindow};
use render::geom::MeshBuf;
/// Presentation only. Physical cell inspection remains available with F3.
#[derive(Resource, Clone, Copy, Default)]
struct PolygonModels(bool);

/// Presentation only. A clean frame still needs the world, mission markers,
/// scanner fields and combat effects. Explicit UI inspections keep their tools.
#[derive(Resource, Default, Clone, Copy)]
struct CaptureGuides {
    hide_tactical: bool,
    hide_inspection: bool,
}

impl CaptureGuides {
    fn new(clean: bool, inspection: bool) -> Self {
        Self { hide_tactical: clean, hide_inspection: clean && !inspection }
    }

    fn inspections_visible(policy: Option<Res<Self>>) -> bool {
        !policy.is_some_and(|p| p.hide_inspection)
    }
}

#[test]
fn clean_capture_only_omits_unrequested_world_guides() {
    for inspection in [false, true] {
        let play = CaptureGuides::new(false, inspection);
        assert!(!play.hide_tactical && !play.hide_inspection);
        let capture = CaptureGuides::new(true, inspection);
        assert!(capture.hide_tactical);
        assert_eq!(capture.hide_inspection, !inspection);
    }
}

#[path = "blast/world_bindings.rs"]
mod world_bindings;
#[path = "blast/colony_camera.rs"]
mod colony_camera;
#[path = "blast/range_landscape.rs"]
mod range_landscape;
#[path = "blast/reflectors.rs"]
mod reflectors;
#[path = "blast/range_fringes.rs"]
mod range_fringes;
#[path = "blast/range_woods.rs"]
mod range_woods;
#[path = "blast/range_scrub.rs"]
mod range_scrub;
#[path = "blast/model_grid.rs"]
mod model_grid;
#[path = "blast/model_atlas.rs"]
mod model_atlas;
#[path = "blast/studio_models.rs"]
mod studio_models;
#[path = "blast/mycelium.rs"]
mod mycelium;
#[path = "blast/symbiosis.rs"]
mod symbiosis;

use render::model::weather;
use render::occlusion::OcclusionPlugin;
use render::recording::Recording;
use render::{look, presentation};
use sim_core::blast::{BlastRange, SnapshotLimits, GUN};
#[path = "../../../snapshot_file.rs"]
mod snapshot_file;
#[path = "blast/audio.rs"]
mod audio;
#[path = "blast/bodies.rs"]
mod bodies;
#[cfg(test)]
#[path = "blast/camera_edges_tests.rs"]
mod camera_edges_tests;
#[path = "blast/compute.rs"]
mod compute;
#[path = "blast/damage_art.rs"]
mod damage_art;
#[path = "blast/fire.rs"]
mod fire;
#[path = "blast/camera_impulse.rs"]
mod camera_impulse;
#[path = "blast/combat_lights.rs"]
mod combat_lights;
#[path = "blast/fragments.rs"]
mod fragments;
#[path = "../../../battle_maps.rs"]
mod battle_maps;
#[path = "blast/expedition.rs"]
mod expedition;
#[path = "blast/frontend.rs"]
mod frontend;
#[path = "blast/construction.rs"]
mod construction;
#[path = "blast/economy_display.rs"]
mod economy_display;
#[path = "blast/frame_limit.rs"]
mod frame_limit;
#[path = "blast/grass.rs"]
mod grass;
#[path = "blast/gun_art.rs"]
mod gun_art;
#[cfg(test)]
#[path = "blast/interaction_tests.rs"]
mod interaction_tests;
#[path = "blast/knobs.rs"]
mod knobs;
#[path = "blast/light_meter.rs"]
mod light_meter;
#[path = "blast/meter_linear.rs"]
mod meter_linear;
#[path = "blast/water_probe.rs"]
mod water_probe;
#[path = "blast/world_aa.rs"]
mod world_aa;
#[path = "blast/world_quality.rs"]
mod world_quality;
#[path = "blast/range_probe.rs"]
mod range_probe;
#[path = "blast/range_clouds.rs"]
mod range_clouds;
#[path = "blast/laboratory.rs"]
mod laboratory;
#[path = "blast/moving.rs"]
mod moving;
#[path = "blast/overview.rs"]
mod overview;
#[path = "blast/panel.rs"]
mod panel;
#[path = "blast/pilot.rs"]
mod pilot;
#[path = "blast/profile.rs"]
mod profile;
#[path = "blast/session_input.rs"]
mod session_input;
#[path = "blast/sim_worker.rs"]
mod sim_worker;
#[path = "blast/status_log.rs"]
mod status_log;
#[path = "blast/strategic_icons.rs"]
mod strategic_icons;
#[path = "blast/spatial_ui.rs"]
mod spatial_ui;
#[path = "blast/mining_regions.rs"]
mod mining_regions;
#[path = "blast/rail.rs"]
mod rail;
#[path = "blast/geo_scan.rs"]
mod geo_scan;
#[path = "blast/optical_ui.rs"]
mod optical_ui;
#[path = "blast/ui_layout.rs"]
mod ui_layout;
#[path="blast/ui_motion.rs"]
mod ui_motion;
#[path="blast/ui_acceptance.rs"]mod ui_acceptance;
#[path = "blast/streaming.rs"]
mod streaming;
#[path = "blast/surround.rs"]
mod surround;
#[path = "blast/terrain_columns.rs"]
mod terrain_columns;
#[path = "blast/terrain_positions.rs"]
mod terrain_positions;
#[cfg(test)]
#[path = "blast/terrain_publication_tests.rs"]
mod terrain_publication_tests;
#[path = "blast/terrain_units.rs"]
mod terrain_units;
#[path = "blast/ui_snapshot.rs"]
mod ui_snapshot;
#[path = "blast/unit_names.rs"]
mod unit_names;
#[path = "blast/water.rs"]
mod water;
#[path = "blast/witness.rs"]
mod witness;
#[path = "blast/workbench.rs"]
mod workbench;
#[path = "blast/wreck.rs"]
mod wreck;
use damage_art::SkinBindings;
use std::collections::BTreeSet;
use std::sync::{atomic::Ordering, Arc};
use workbench::Workshop;

#[derive(Resource, Default)]
struct RuntimeLog(status_log::Log);

#[derive(Resource)]
struct FrameLimit(frame_limit::Limiter);

fn limit_frames(mut limit: ResMut<FrameLimit>) {
    limit.0.wait();
}

#[derive(Resource)]
struct Scene {
    sim: BlastRange,
    generation: u64,
    energy: bool,
    /// The annihilation bolt: an energy weapon for the picture, its own
    /// preset for the simulation (ADR-285).
    anni: bool,
    paused: bool,
    frame: u32,
    finish: u32,
    out: Option<String>,
    all_frames: bool,
    wait: u32,
    captured: usize,
    acc: f32,
    /// Latch the last presented fraction for this exact generation, tick and debt.
    /// Automatically falls back to `(acc * 20.0).clamp(0.0, 1.0)` whenever `acc`
    /// is overwritten directly by resets, F9 seek, or unit tests.
    present_alpha: Option<(u64, u32, u32, f32)>,
    repeat: bool,
    view: u8,
    /// Deterministic zoom and pan path for the native camera stability capture.
    camera_sweep: bool,
    /// Номер маршрута для `--view target`, считая с единицы.
    patrol: usize,
    previous_shell: Option<Vec3>,
    fps: f32,
    /// The slowest simulation tick of the last thirty frames, microseconds.
    step_us: u128,
    /// Which burning voxel gets this tick's flame (P-22): the picture
    /// walks the fire rather than lighting all of it at once.
    flame: usize,
    realtime: bool,
    live_elapsed: f32,
    last_capture: u32,
    layout_file: Option<LayoutSource>,
    power: u32,
    uncovered: bool,
    unit_override: Option<RangeUnitKind>,
    skip_delta: bool,
    notice: String,
}
#[derive(Component)]
struct Witness(usize, Transform, Option<usize>, bool);
#[derive(Resource)]
struct WitnessArt {
    materials: [Handle<StandardMaterial>; look::FINISHES],
    burned_materials: [Handle<StandardMaterial>; look::FINISHES],
    pristine: Arc<[voxel::unit::UnitBody; RangeUnitKind::COUNT]>,
    skins: Arc<[SkinBindings; RangeUnitKind::COUNT]>,
    seen: Vec<Option<witness::Revision>>,
    pending: Vec<Option<witness::Pending>>,
    emitted: Vec<usize>,
    cuts: Vec<Option<u32>>,
    geometry: sim_core::blast::read_model::geometry::View,
    next_mesh: usize,
    generation: u64,
}
#[derive(Component)]
struct Gun {
    base: Transform,
    turret: bool,
    segment: Option<usize>,
}
#[derive(Component)]
struct Shell;
#[derive(Component)]
struct BlastLight;
#[derive(Component)]
struct MuzzleFlash;
#[derive(Component)]
struct Emitter(usize);
#[derive(Component)]
struct Ejecta {
    velocity: Vec3,
    life: f32,
}
const EJECTA_CAP: usize = 256;
#[derive(Resource)]
struct Art {
    cube: Handle<Mesh>,
    rock: Handle<StandardMaterial>,
    ember: Handle<StandardMaterial>,
    coil: Handle<StandardMaterial>,
}

fn config(energy: bool, anni: bool) -> ExplosionConfig {
    ExplosionConfig::from_ron(if anni {
        include_str!("../../../../data/anni-cannon.ron")
    } else if energy {
        include_str!("../../../../data/energy-cannon.ron")
    } else {
        include_str!("../../../../data/explosion.ron")
    })
    .expect("weapon RON")
}
fn scaled_config(energy: bool, anni: bool, power: u32) -> ExplosionConfig {
    let mut c = config(energy, anni).at_power(power);
    c.gas_pressure_milli = (c.gas_pressure_milli * power as i32 / 1000).min(10000);
    c.gas_source_radius = c.gas_radius_at_power(power);
    c
}
fn weapon_config(energy: bool, anni: bool, power: u32, delivery: Delivery) -> ExplosionConfig {
    if delivery == Delivery::Blast {
        return scaled_config(energy, anni, power);
    }
    let mut c = ExplosionConfig::from_ron(match delivery {
        Delivery::Flame => include_str!("../../../../data/flamethrower.ron"),
        Delivery::MachineGun => include_str!("../../../../data/machine-gun.ron"),
        Delivery::Kinetic => include_str!("../../../../data/kinetic-shell.ron"),
        Delivery::Laser => include_str!("../../../../data/laser.ron"),
        Delivery::Blast => unreachable!(),
    })
    .expect("weapon RON");
    if delivery == Delivery::Kinetic {
        c = c.at_power(power);
    } else {
        c.energy = power;
    }
    c
}
/// What the gas shader reads as the weapon: shell 0, energy bolt 1, the
/// annihilation bolt 2 (ADR-285), which the shader treats as an energy bolt
/// that also bends the picture.
fn weapon_code(energy: bool, anni: bool) -> f32 {
    if anni {
        2.0
    } else if energy {
        1.0
    } else {
        0.0
    }
}
fn playable_layout(source: &str) -> Result<RangeLayout, String> {
    let layout = RangeLayout::from_ron(source)?;
    let editor = modding::range::RangeEditor::from_ron(include_str!(
        "../../../../data/range-editor.ron"
    ))?;
    let level = layout
        .ground_level
        .max(sim_core::blast::FLOOR + editor.subsoil_units);
    layout.with_ground_level(level)
}
/// Remember the exact launch source, including the selected ore layout.
/// Reopening an embedded trial must not resurrect a previous sandbox.
enum LayoutSource {
    File { path: String, ore_blocks: Option<usize> },
    Trial(frontend::Trial),
}

impl From<&str> for LayoutSource {
    fn from(path: &str) -> Self {
        Self::File { path: path.into(), ore_blocks: None }
    }
}

impl LayoutSource {
    fn read(&self) -> Result<RangeLayout, String> {
        let (path, ore_blocks) = match self {
            Self::File { path, ore_blocks } => (path, ore_blocks),
            Self::Trial(trial) => return trial.layout().map(|(_, layout)| layout),
        };
        let map = read_layout(Some(path))?.ok_or("missing scene")?;
        match *ore_blocks {
            Some(n) => modding::range_colony::ore_prefix(map, n),
            None => Ok(map),
        }
    }
}

fn read_layout(file: Option<&str>) -> Result<Option<RangeLayout>, String> {
    file.map(|path| playable_layout(&std::fs::read_to_string(path).map_err(|e| e.to_string())?))
        .transpose()
}
/// A range snapshot written by `BlastRange::snapshot` (the `sim-cli`
/// fixtures, ADR-671). The file is read here, in the render binary; the
/// simulation decodes bytes with the window's weapon configuration.
fn read_snapshot(file: &str, c: ExplosionConfig) -> Result<BlastRange, String> {
    let limits = SnapshotLimits::DEFAULT;
    let bytes = snapshot_file::read_file(std::path::Path::new(file), limits.encoded_bytes)
        .map_err(|e| format!("{file}: {e}"))?;
    BlastRange::restore_with_limits(c, &bytes, limits).map_err(|e| format!("{file}: {e}"))
}
/// The fixtures write with `explosion.ron` as it stands: the window's
/// default weapon must be that preset, or `--load` would read their saves
/// with another configuration.
#[test]
fn a_fixture_save_loads_with_the_default_weapon() {
    let c = weapon_config(false, false, 1000, Delivery::Blast);
    assert!(c == config(false, false));
    let layout = RangeLayout::from_ron(include_str!("../../../../data/fixture-turn.ron")).unwrap();
    let r = BlastRange::with_layout(c, layout).unwrap();
    let file = std::env::temp_dir().join(format!("blast-load-{}.bin", std::process::id()));
    std::fs::write(&file, r.snapshot()).unwrap();
    let loaded = read_snapshot(file.to_str().unwrap(), c);
    std::fs::remove_file(&file).unwrap();
    assert_eq!(loaded.unwrap().snapshot(), r.snapshot());
    assert!(read_snapshot(file.to_str().unwrap(), c).is_err());
}
impl Scene {
    #[inline]
    fn visual_fraction(&self) -> f32 {
        if self.realtime {
            self.present_alpha
                .filter(|&(generation, tick, bits, _)| {
                    generation == self.generation
                        && tick == self.sim.tick
                        && bits == self.acc.to_bits()
                })
                .map_or_else(
                    || {
                        if self.paused {
                            1.0
                        } else {
                            (self.acc * sim_core::TICKS_PER_SECOND as f32).clamp(0.0, 1.0)
                        }
                    },
                    |(_, _, _, alpha)| alpha.clamp(0.0, 1.0),
                )
        } else {
            1.0
        }
    }

    fn replace_sim(&mut self, next: BlastRange) {
        self.sim = next;
    }

    #[cfg(test)]
    fn reset_world(
        &mut self,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &sim_core::blast::placement::Validator,
    ) -> Result<(), String> {
        self.reset_world_with_worker(config, layout, validator, None, None, None, None)
    }

    fn reset_world_with_worker(
        &mut self,
        config: ExplosionConfig,
        layout: Option<RangeLayout>,
        validator: &sim_core::blast::placement::Validator,
        worker: Option<&mut sim_worker::SimWorkerClient>,
        gas: Option<&mut render::gas::GasInput>,
        prof: Option<&mut profile::Profile>,
        streaming: Option<&mut streaming::Streaming>,
    ) -> Result<(), String> {
        let cur_gen = self.generation;
        let generation = cur_gen
            .checked_add(1)
            .ok_or_else(|| "Scene generation exhausted".to_string())?;
        if let Some(w) = worker {
            w.reset_world_observing(
                &mut self.sim,
                config,
                layout,
                validator,
                gas,
                prof,
                streaming.map(|s| (s, cur_gen)),
            )?;
        } else {
            self.sim.reset_world(config, layout, validator)?;
        }
        self.generation = generation;
        Ok(())
    }
}

#[cfg(test)]
fn range_sim(
    c: ExplosionConfig,
    layout: Option<&RangeLayout>,
    uncovered: bool,
    kind: Option<RangeUnitKind>,
) -> Result<BlastRange, String> {
    range_sim_observed(c, layout, uncovered, kind, |_| {})
}

fn range_sim_observed(
    c: ExplosionConfig,
    layout: Option<&RangeLayout>,
    uncovered: bool,
    kind: Option<RangeUnitKind>,
    completed: impl FnMut(&'static str),
) -> Result<BlastRange, String> {
    if let Some(layout) = layout {
        let mut layout = layout.clone();
        if uncovered {
            layout.blocks.clear();
        }
        if let Some(kind) = kind {
            for u in &mut layout.units {
                u.kind = kind;
            }
        }
        BlastRange::with_layout_observed(c, layout, completed)
    } else {
        Ok(BlastRange::new(c))
    }
}
fn gun_rotation(sim: &BlastRange) -> Quat {
    if !sim.point_gun() {
        return moving::weapon_picture(&sim.gun).0;
    }
    let d = sim.heading();
    Quat::from_rotation_y(-(d[2].to_f64_lossy() as f32).atan2(d[0].to_f64_lossy() as f32))
}
fn visible_gun_rotation(scene: &Scene, visual: &moving::Visual) -> Quat {
    if scene.sim.point_gun() {
        gun_rotation(&scene.sim)
    } else {
        moving::visible_gun_frame(scene, visual).0
    }
}
fn muzzle_vec(sim: &BlastRange) -> Vec3 {
    Vec3::from(sim.muzzle().map(|v| v.to_f64_lossy() as f32))
}
fn visible_muzzle(scene: &Scene, visual: &moving::Visual) -> Vec3 {
    if scene.sim.point_gun() {
        return muzzle_vec(&scene.sim);
    }
    let visible = moving::visible(&scene.sim.gun, visual.previous.last(), scene);
    let current = moving::pose(&scene.sim.gun);
    let (current_rotation, current_offset) = moving::weapon_picture(&scene.sim.gun);
    let (visible_rotation, visible_offset) = moving::visible_gun_frame(scene, visual);
    visible.pos
        + visible_offset
        + visible_rotation
            * (current_rotation.inverse() * (muzzle_vec(&scene.sim) - current.pos - current_offset))
}
/// Radius of one burning voxel's flame, world units (P-22).
const FLAME_RADIUS: f32 = 2.4;
fn configure_gas(sim: &BlastRange, energy: bool, anni: bool, gas: &mut GasInput) {
    let c = if sim.battle_mode() {
        &sim.battle.shell_config
    } else {
        &sim.config
    };
    let target = sim.layout.as_ref().map_or(
        if energy {
            sim_core::blast::ENERGY_TARGET
        } else {
            sim_core::blast::TARGET
        },
        |r| r.target,
    );
    gas.params.origin = Vec4::new(
        target[0] as f32 - 120.0,
        0.0,
        target[2] as f32 - 120.0,
        c.gas_cell_units as f32,
    );
    gas.params.chemistry = Vec4::new(
        c.reaction_milli as f32 / 1000.0,
        c.cooling_milli as f32 / 1000.0,
        c.buoyancy_milli as f32 / 1000.0,
        c.gas_temperature_k as f32 / 1000.0,
    );
    gas.set_display_edge(c.gas_display_mm as f32 / voxel::unit::WORLD_MM as f32);
    gas.params.charge = Vec4::new(
        c.gas_fuel_milli as f32 / 1000.0,
        c.gas_pressure_milli as f32 / 1000.0,
        c.gas_display_mm as f32 / voxel::unit::WORLD_MM as f32,
        0.0,
    );
    gas.params.beam = (muzzle_vec(sim) + gun_rotation(sim) * Vec3::X * 2.0).extend(0.0);
    gas.params.energy = Vec4::ZERO;
    gas.params.source = Vec4::ZERO;
    gas.params.control.y = 0.0;
    gas.params.weapon.x = if sim.battle_mode() {
        0.0
    } else {
        weapon_code(energy, anni)
    };
    gas.params.weapon.z = if sim.layout.is_some() { 1.0 } else { 0.0 };
    gas.params.weapon.w = look::scene().smoke_extinction;
    gas.params.look.x = look::scene().ground_glow;
    if gas.params.terrain_wrap.w >= 0.0 {
        gas.params.terrain_wrap.w = sim.ground_level() as f32 + 1.0;
    }
}

#[derive(Resource, Default)]
struct ModelFeedback {
    badge: Option<(Entity, f64)>,
    target: Option<&'static str>,
    waiting_sections: bool,
}

impl ModelFeedback {
    fn resolve(&mut self, waiting_units: bool, now: f64) -> Option<(Entity, &'static str)> {
        let target = self.target?;
        let (id, until) = self.badge.as_mut()?;
        // A very large damaged fleet can span multiple bounded mesh jobs.
        // Never announce completion while any old part is still visible.
        if std::mem::take(&mut self.waiting_sections) || waiting_units {
            *until = now + 1.3;
            return Some((*id, "Обновление вида…"));
        }
        self.target = None;
        *until = now + 1.3;
        Some((*id, target))
    }
}

fn model_feedback(
    mut feedback: ResMut<ModelFeedback>,
    time: Res<Time<Real>>,
    art: Res<WitnessArt>,
    scene: Res<Scene>,
    mut texts: Query<&mut Text>,
) {
    if feedback.target.is_none() { return; }
    let waiting_units = art.seen.iter().enumerate().any(|(i, seen)| {
        seen.is_none() && unit_names::supports_models(&scene.sim, i)
    });
    if let Some((id, message)) = feedback.resolve(waiting_units, time.elapsed_secs_f64()) {
        if let Ok(mut text) = texts.get_mut(id) {
            if text.0 != message { text.0 = message.to_owned(); }
        }
    }
}

#[test]
fn view_badge_waits_for_the_last_unit_and_section_to_change() {
    let id = Entity::PLACEHOLDER;
    let mut feedback = ModelFeedback {
        target: Some("F3"),
        badge: Some((id, 1.3)),
        waiting_sections: true,
    };
    assert_eq!(feedback.resolve(false, 0.1), Some((id, "Обновление вида…")));
    assert_eq!(feedback.resolve(true, 0.2), Some((id, "Обновление вида…")));
    assert_eq!(feedback.resolve(false, 0.3), Some((id, "F3")));
    assert!(feedback.target.is_none());
    assert!(feedback.badge.unwrap().1 > 1.5);
}

/// Short-lived feedback lives on the UI camera and cannot intercept commands.
fn model_shortcut(
    keys: Res<ButtonInput<KeyCode>>,
    mut geometry: ResMut<PolygonModels>,
    mut grid: ResMut<model_grid::Grid>,
    scene: Option<Res<Scene>>,
    mut commands: Commands,
    cameras: Query<Entity, With<Camera2d>>,
    fonts: Option<Res<panel::theme::Fonts>>,
    time: Res<Time<Real>>,
    mut feedback: ResMut<ModelFeedback>,
) {
    let grid_pressed = keys.just_pressed(KeyCode::F4);
    // Optional native A/B/A capture goes through the same shortcut and publication as F3.
    let inspect = scene.as_ref().is_some_and(|s| s.paused && s.out.is_some()
        && matches!(s.wait, 6 | 20) && s.captured > 0
        && std::env::var_os("RTS_VOX_WORLD_INSPECT").is_some());
    let pressed = keys.just_pressed(KeyCode::F3) || grid_pressed || inspect;
    if let Some((id, until)) = feedback.badge {
        if pressed || time.elapsed_secs_f64() >= until {
            commands.entity(id).try_despawn();
            *feedback = ModelFeedback::default();
        }
    }
    if !pressed || grid_pressed && scene.as_ref().is_some_and(|s| {
        !(0..s.sim.units.len()).any(|i| unit_names::supports_models(&s.sim, i))
    }) {
        return;
    }
    let label = if grid_pressed {
        grid.0 = !grid.0;
        if grid.0 { "Физическая сетка  /  Вкл" } else { "Физическая сетка  /  Выкл" }
    } else {
        geometry.0 = !geometry.0;
        if geometry.0 { "3D-модель" } else { "Физические воксели" }
    };
    info!("{label}");
    let (Ok(camera), Some(fonts)) = (cameras.single(), fonts) else {
        return;
    };
    let id = commands
        .spawn((
            UiTargetCamera(camera),
            Node {
                position_type: PositionType::Absolute,
                top: percent(13.0),
                right: px(24.0),
                padding: UiRect::axes(px(14.0), px(8.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.015, 0.06, 0.10, 0.92)),
            GlobalZIndex(5000),
            Pickable::IGNORE,
            Text::new(label),
            fonts.pixel.clone(),
            TextColor(panel::theme::TEXT),
        ))
        .id();
    feedback.badge = Some((id, time.elapsed_secs_f64() + 1.3));
    feedback.target = (!grid_pressed).then_some(label);
}

#[test]
fn model_shortcut_toggles_on_pause_and_replaces_then_expires_the_badge() {
    let mut app = App::new();
    app.init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<Time<Real>>()
        .init_resource::<PolygonModels>()
        .init_resource::<ModelFeedback>()
        .init_resource::<model_grid::Grid>()
        .insert_resource(panel::theme::Fonts {
            pixel: default(),
            data: default(),
            optical: default(),
            service: default(),
        })
        .add_systems(Update, model_shortcut);
    app.world_mut().spawn(Camera2d);
    let badges = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&Text>().iter(world).count()
    };
    for (key, mesh, overlay) in [
        (KeyCode::F3, true, false),
        (KeyCode::F4, true, true),
        (KeyCode::F3, false, true),
        (KeyCode::F4, false, false),
    ] {
        let mut keys = ButtonInput::default();
        keys.press(key);
        app.insert_resource(keys).update();
        assert_eq!(app.world().resource::<PolygonModels>().0, mesh);
        assert_eq!(app.world().resource::<model_grid::Grid>().0, overlay);
        assert_eq!(badges(&mut app), 1);
    }
    app.insert_resource(ButtonInput::<KeyCode>::default());
    app.world_mut()
        .resource_mut::<Time<Real>>()
        .advance_by(std::time::Duration::from_secs(2));
    app.update();
    assert_eq!(badges(&mut app), 0);
}

#[path = "blast/startup_marks.rs"]
mod startup_marks;

/// Optional wall-clock landmarks. Only the initial client reports them.
/// The first captured frame and battle throughput are separate measures.
#[derive(Resource, Clone, Copy)]
struct StartupClock(Option<std::time::Instant>);

impl StartupClock {
    fn start() -> Self {
        Self((std::env::var("RTS_VOX_PROFILE_START").as_deref() == Ok("1"))
            .then(std::time::Instant::now))
    }

    fn record(self, name: &str) {
        if let Some(start) = self.0 {
            eprintln!("BOOT {name} {:.3}s", start.elapsed().as_secs_f64());
        }
    }

    fn observe(self, app: &mut App) {
        use bevy::ecs::schedule::common_conditions::run_once;
        if self.0.is_none() {
            return;
        }
        startup_marks::install(app, self);
        app.add_systems(PreStartup, move || self.record("renderer"))
            .add_systems(PostStartup, move || self.record("startup"))
            .add_systems(
                PostUpdate,
                (
                    (move || self.record("survey"))
                        .after(world_quality::publish)
                        .before(range_probe::synchronize)
                        .run_if(run_once),
                    (move || self.record("probe"))
                        .after(range_clouds::synchronize)
                        .before(world_bindings::publish)
                        .run_if(run_once),
                    (move || self.record("models"))
                        .after(world_bindings::publish)
                        .before(range_landscape::publish)
                        .run_if(run_once),
                    (move || self.record("landscape"))
                        .after(range_scrub::publish)
                        .before(world_bindings::animate)
                        .run_if(run_once),
                ),
            )
            .add_systems(Last, move |
                mut round: Local<u32>,
                mut seen: Local<u8>,
                scene: Res<Scene>,
                gas: Res<GasInput>,
                far: Res<overview::Distant>,
                streaming: Res<streaming::Streaming>,
            | {
                *round = (*round).saturating_add(1);
                if *round <= 4 {
                    self.record(&format!("update-{}", *round));
                }
                // Observe the first paused camera only. These are independent
                // milestones, never waits or changes to capture eligibility.
                if *seen & 32 != 0 || !scene.paused || scene.out.is_none()
                    || world_bindings::camera_count() == 0
                {
                    return;
                }
                for (flag, label, reached) in [
                    (1u8, "far-staging", far.staging_started()),
                    (2, "far-published", gas.params.distant.w >= 0.5),
                    (4, "gas-ready", gas.ready.load(Ordering::Relaxed)),
                    (8, "target", streaming.at_camera_target(gas.window)),
                    (16, "settling", scene.wait > 0),
                    (32, "shot-queued", scene.captured > 0),
                ] {
                    if reached && *seen & flag == 0 {
                        *seen |= flag;
                        self.record(&format!("{}-update-{}", label, *round));
                    }
                }
            });
    }
}

fn main() {
    let boot = StartupClock::start();
    let mut mood = render::world_light::Mood::default();
    let mut fps_limit = 200u32;
    let mut surround_enabled = true;
    let mut start_laboratory = false;
    let mut select_unit = None;
    let mut start_layout_battle = false;
    let mut pause_at_start = false;
    let mut object_catalog = false;
    let mut object_sequence = false;
    let mut material_sequence = false;
    let mut motion_sequence = None;
    let mut ui_acceptance_mode=None;
    let mut ui_effects=None;
    let mut production_details=false;
    let mut screen_ui=false;
    let mut object_tools = false;
    let mut object_tooltip = None;
    let mut profile_background = false;
    let mut audio_muted = false;
    let mut out = None;
    let mut all_frames = false;
    let mut finish = None;
    let mut delivery = Delivery::Blast;
    let mut gun_kind = None;
    let mut energy = false;
    let mut anni = false;
    let mut repeat = false;
    let mut view = 0;
    let mut camera_sweep = false;
    let mut zone = None;
    let mut colony_ore_blocks = None;
    let mut requested_view = None;
    let mut patrol = None;
    let mut close_view = None;
    let mut realtime = false;
    // The live tuning menu open from the first frame (ADR-298), for a
    // capture of it.
    let mut settings = false;
    let mut menu_capture_page = None;
    let mut stock_tuning = false;
    let mut layout_file = None;
    let mut survey_file = None;
    let mut material_folder = None;
    let mut studio_dir = None;
    let mut studio_models_dir = None;
    let mut world_kit = None;
    let mut tree_preview = world_bindings::tree_preview::Request::default();
    let mut load_file: Option<String> = None;
    let mut play_recording: Option<String> = None;
    let mut power = 1000;
    let mut uncovered = false;
    let mut edit = false;
    let mut map_studio = false;
    let mut studio_bases = false;
    let mut drive = false;
    let mut demo = false;
    let mut battle_preset = false;
    let mut battle_weapon = None;
    let mut battle_eight = false;
    let mut world_battle = false;
    let mut commander_battle = false;
    let mut start_expedition = false;
    let mut frontier_player = None;
    let mut frontier_rival = None;
    let mut ai_vs_ai = false;
    let mut skirmish = None;
    let mut hud_drawer = 0;
    let mut clean_capture = false;
    let mut temporal_aa = true;
    let mut world_aa_explicit = false;
    let mut dev_knobs = false;
    let mut meter = None;
    let mut water_study = None;
    let mut camera_zoom = 1.0;
    let mut projectile_markers = true;
    let mut window_size = [1600, 900];
    let mut maximized = false;
    let mut ai_rules_file = None;
    let mut battle_ai_mode: Option<modding::battle_ai_ml::BattleAiMode> = None;
    let mut locomotion_mode: Option<modding::walking_ml::LocomotionMode> = None;
    let mut disable_walking_ml_flag = false;
    let mut explicit_locomotion_mode = false;
    let mut attack_unit: Option<usize> = None;
    let mut go: Option<[i32; 2]> = None;
    let mut record_dir = None;
    let mut record_seconds = 10.0;
    let mut profile_output = None;
    let mut profile_seconds = 20.0;
    let mut profile_clouds = 0;
    let mut profile_gpu = false;
    let mut profile_render = false;
    let mut profile_render_tasks = false;
    let mut profile_render_spans = None;
    let mut profile_actions = false;
    let mut profile_camera_tour = false;
    let mut profile_core = false;
    let mut profile_trigger_ms = None;
    let mut navigation_workers = None;
    let mut physics_workers = None;
    let mut compute_workers = None;
    let mut gas_cell_mm = None;
    let mut verify_packs = false;
    let mut geo_beacon_demo: u8 = 0;
    let mut geo_slice = geo_scan::Slice::All;
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--geo-beacon-demo" => geo_beacon_demo = 1,
            "--geo-beacon-demo-t2" => geo_beacon_demo = 2,
            "--geo-slice" => {
                i += 1;
                geo_slice = args.get(i).and_then(|value| geo_scan::Slice::parse(value))
                    .expect("--geo-slice all|top|mid|deep");
            }
            "--look" => {
                i += 1;
                mood = knobs::world_mood(&args[i]);
            }
            "--main-menu" | "--skip-menu" => {},
            "--menu-page" => {
                i += 1;
                let page = args.get(i).expect("--menu-page home, trials, factions, rivals, room, help or settings");
                assert!(["home", "trials", "factions", "rivals", "room", "help", "settings"].contains(&page.as_str()), "invalid --menu-page");
                settings |= page == "settings";
                menu_capture_page = Some(page.clone());
            },
            "--select-unit" => {i+=1;select_unit=Some(args[i].parse::<usize>().expect("--select-unit zero-based unit index"));},
            "--start-battle" => start_layout_battle=true,
            "--paused" => pause_at_start=true,
            "--object-catalog" => object_catalog=true,
            "--object-sequence" => object_sequence=true,
            "--material-sequence" => material_sequence=true,
            "--ui-motion-sequence" => {i+=1;let mode=args[i].as_str();assert!(matches!(mode,"work"|"nav"|"nav-clip"));motion_sequence=Some(mode);},
            "--ui-acceptance" => {i+=1;ui_acceptance_mode=Some(args[i].as_str());},
            "--ui-effects" => {i+=1;let level=args[i].parse::<u8>().expect("--ui-effects 0..100");assert!(level<=100);ui_effects=Some(level);},
            "--production-details" => production_details=true,
            "--screen-ui" => screen_ui=true,
            "--object-tools" => object_tools=true,
            "--object-tooltip" => {i+=1;object_tooltip=Some(args[i].parse::<usize>().expect("--object-tooltip recipe slot 0..3"));assert!(object_tooltip.unwrap()<4);},
            "--laboratory" => start_laboratory = true,
            "--disable-walking-ml" => {
                assert!(
                    !explicit_locomotion_mode
                        || matches!(
                            locomotion_mode,
                            Some(modding::walking_ml::LocomotionMode::Classical)
                        ),
                    "--disable-walking-ml conflicts with --locomotion-mode"
                );
                disable_walking_ml_flag = true;
                locomotion_mode = Some(modding::walking_ml::LocomotionMode::Classical);
            }
            "--locomotion-mode" => {
                i += 1;
                let raw = args
                    .get(i)
                    .expect("--locomotion-mode classical, hybrid or ml");
                let parsed = modding::walking_ml::LocomotionMode::from_token(raw)
                    .expect("--locomotion-mode classical, hybrid or ml");
                assert!(
                    !disable_walking_ml_flag
                        || matches!(parsed, modding::walking_ml::LocomotionMode::Classical),
                    "--locomotion-mode conflicts with --disable-walking-ml"
                );
                explicit_locomotion_mode = true;
                locomotion_mode = Some(parsed);
            }
            "--battle-ai-mode" => {
                i += 1;
                let raw = args
                    .get(i)
                    .expect("--battle-ai-mode rules, hybrid or ml");
                let parsed = modding::battle_ai_ml::BattleAiMode::from_token(raw)
                    .expect("--battle-ai-mode rules, hybrid or ml");
                battle_ai_mode = Some(parsed);
            }
            "--profile" => {
                i += 1;
                profile_output = Some(args[i].clone());
            }
            "--profile-gpu" => profile_gpu = true,
            "--profile-render" => profile_render = true,
            "--profile-render-tasks" => profile_render_tasks = true,
            "--profile-render-spans" => {
                i += 1;
                let spans = args
                    .get(i)
                    .expect("--profile-render-spans 1..=1000000")
                    .parse::<usize>()
                    .expect("--profile-render-spans 1..=1000000");
                assert!((1..=render::timeline::MAX_SPANS).contains(&spans));
                profile_render_spans = Some(spans);
            }
            "--profile-actions" => profile_actions = true,
            "--profile-camera-tour" => profile_camera_tour = true,
            "--profile-core" => profile_core = true,
            "--profile-trigger-ms" => {
                i += 1;
                let ms = args
                    .get(i)
                    .expect("--profile-trigger-ms 1..=10000")
                    .parse::<u32>()
                    .expect("--profile-trigger-ms 1..=10000");
                assert!((1..=10000).contains(&ms), "--profile-trigger-ms 1..=10000");
                profile_trigger_ms = Some(ms);
            }
            "--compute-workers" => {
                i += 1;
                let workers = args
                    .get(i)
                    .expect("--compute-workers 1..=16")
                    .parse::<usize>()
                    .expect("--compute-workers 1..=16");
                assert!((1..=16).contains(&workers), "--compute-workers 1..=16");
                compute_workers = Some(workers);
            }
            "--physics-workers" => {
                i += 1;
                let workers = args
                    .get(i)
                    .expect("--physics-workers 1..=8")
                    .parse::<usize>()
                    .expect("--physics-workers 1..=8");
                assert!((1..=8).contains(&workers), "--physics-workers 1..=8");
                physics_workers = Some(workers);
            }
            "--nav-workers" => {
                i += 1;
                let workers = args
                    .get(i)
                    .expect("--nav-workers 1..=8")
                    .parse::<usize>()
                    .expect("--nav-workers 1..=8");
                assert!((1..=8).contains(&workers), "--nav-workers 1..=8");
                navigation_workers = Some(workers);
            }
            "--camera-sweep" => camera_sweep = true,
            "--stock-tuning" => stock_tuning = true,
            "--gas-cell-mm" => {
                i += 1;
                let mm = args[i].parse::<u32>().expect("visible gas cube edge in mm");
                assert!((100..=1600).contains(&mm));
                gas_cell_mm = Some(mm);
            }
            "--profile-clouds" => {
                i += 1;
                profile_clouds = args[i].parse::<usize>().expect("cloud count");
                assert!(profile_clouds <= 8);
            }
            "--profile-seconds" => {
                i += 1;
                profile_seconds = args[i].parse().expect("profile seconds");
            }
            "--path-tracing" => render::gas::path_lighting::enable(),
            "--profile-background" => profile_background = true,
            "--mute" => audio_muted = true,
            "--fps-limit" => {
                i += 1;
                fps_limit = args
                    .get(i)
                    .expect("--fps-limit 0..=1000")
                    .parse()
                    .expect("--fps-limit 0..=1000");
                assert!(fps_limit <= 1000, "--fps-limit 0..=1000");
            }
            "--maximized" => maximized = true,
            "--window" => {
                i += 1;
                let (w, h) = args[i].split_once(',').expect("--window width,height");
                window_size = [w.parse().expect("width"), h.parse().expect("height")];
                assert!(window_size[0] >= 960 && window_size[1] >= 540);
            }
            "--battle" => battle_preset = true,
            "--world-battle" => world_battle = true,
            "--commander-battle" => commander_battle = true,
            "--frontier" | "--rival" => {
                let is_player = args[i] == "--frontier";
                i += 1;
                let faction = args.get(i).and_then(|v| frontend::faction_arg(v))
                    .expect("--frontier and --rival take terrans, cybers, aliens or mycelium");
                let seat = if is_player { &mut frontier_player } else { &mut frontier_rival };
                assert!(seat.replace(faction).is_none(), "duplicate faction selection");
            }
            "--expedition" => start_expedition = true,
            "--ai-vs-ai" => ai_vs_ai = true,
            "--battle-weapon" => {
                i += 1;
                battle_weapon = Some(match args[i].as_str() {
                    "energy" => sim_core::blast::battle::Weapon::Energy,
                    "anni" => sim_core::blast::battle::Weapon::Annihilation,
                    _ => panic!("--battle-weapon energy|anni"),
                });
            }
            "--skirmish" => {
                i += 1;
                skirmish = Some(args[i].parse::<u8>().expect("skirmish catalog ID"));
            }
            "--no-surround" => surround_enabled = false,
            "--no-projectile-markers" => projectile_markers = false,
            "--zoom" => {
                i += 1;
                camera_zoom = args[i].parse::<f32>().expect("camera zoom factor");
                assert!(
                    camera_zoom.is_finite() && (0.0001..=32.0).contains(&camera_zoom),
                    "--zoom 0.0001..=32"
                );
            }
            "--clean-capture" => clean_capture = true,
            "--world-aa" => {
                i += 1;
                temporal_aa = match args.get(i).map(String::as_str) {
                    Some("temporal") => true,
                    Some("spatial") => false,
                    _ => panic!("--world-aa spatial|temporal"),
                };
                world_aa_explicit = true;
            }
            "--no-taa" => {
                temporal_aa = false;
                world_aa_explicit = true;
            }
            "--dev-knobs" => dev_knobs = true,
            "--water-contact" => {
                i += 1;
                water_study = args.get(i).and_then(|s| water_probe::Settings::parse(s));
                if water_study.is_none() {
                    eprintln!("--water-contact expects X,Y,Z,ring|flux|pair at the water surface (dm)");
                    std::process::exit(2);
                }
            }
            "--light-meter" => {
                i += 1;
                meter = args.get(i).and_then(|s| light_meter::LightMeter::parse(s));
                if meter.is_none() {
                    eprintln!("--light-meter needs the centre of a flat patch as X,Y,Z (dm)");
                    std::process::exit(2);
                }
            }
            "--hud-drawer" => {
                i += 1;
                hud_drawer = args[i].parse::<u8>().expect("drawer number");
            }
            "--ai-rules" => {
                i += 1;
                ai_rules_file = Some(args[i].clone());
            }
            "--battle-eight" => {
                battle_preset = true;
                battle_eight = true;
            }
            "--edit" => edit = true,
            "--map-studio" => {
                map_studio = true;
                studio_bases = false;
                edit = true;
            }
            "--map-studio-bases" => {
                map_studio = true;
                studio_bases = true;
                edit = true;
            }
            "--attack-unit" => {
                i += 1;
                attack_unit = Some(
                    args[i]
                        .parse::<usize>()
                        .expect("unit number (1-based)")
                        .checked_sub(1)
                        .expect("unit numbers start at 1"),
                );
                drive = true;
            }
            "--drive" => drive = true,
            // Order the player's tank to a point at start, for scripted
            // captures such as a run through the woods (ADR-271).
            "--move" => {
                i += 1;
                let (x, z) = args[i].split_once(',').expect("--move x,z");
                go = Some([x.trim().parse().expect("x"), z.trim().parse().expect("z")]);
                drive = true;
            }
            "--drive-demo" => {
                drive = true;
                demo = true;
            }
            "--record" => {
                i += 1;
                record_dir = Some(args[i].clone());
            }
            "--record-seconds" => {
                i += 1;
                record_seconds = args[i].parse().expect("seconds");
            }
            "--colony-ore-blocks" => {
                i += 1;
                colony_ore_blocks = Some(args.get(i).and_then(|n| n.parse::<usize>().ok()).unwrap_or_else(|| {
                    eprintln!("--colony-ore-blocks requires a non-negative integer");
                    std::process::exit(2)
                }));
            }
            "--zone" => {
                i += 1;
                zone = Some(args[i].parse::<usize>().expect("zone number (1-based)"));
            }
            "--tree-library" | "--tree-needles" | "--tree-pines" | "--tree-leaves" => {
                tree_preview.parse_arg(&args, &mut i);
            }
            "--world-kit" => {
                i += 1;
                world_kit = Some(std::path::PathBuf::from(&args[i]));
            }
            "--studio-models" => studio_models::parse_arg(&args, &mut i, &mut studio_models_dir),
            "--studio" => {
                i += 1;
                let Some(dir) = args.get(i).filter(|s| !s.starts_with("--")) else {
                    eprintln!("--studio DIRECTORY requires a folder with scene.ron and model.vxm or model.vxp");
                    std::process::exit(2);
                };
                studio_dir = Some(std::path::PathBuf::from(dir));
            }
            "--ground-materials" => {
                i += 1;
                let Some(dir) = args.get(i).filter(|s| !s.starts_with("--")) else {
                    eprintln!("--ground-materials requires a candidate directory");
                    std::process::exit(2);
                };
                material_folder = Some(std::path::PathBuf::from(dir));
            }
            "--ground-survey" => {
                i += 1;
                survey_file = Some(args.get(i).unwrap_or_else(|| {
                    eprintln!("--ground-survey requires a file");
                    std::process::exit(2)
                }).clone());
            }
            "--range" | "--scene" => {
                i += 1;
                layout_file = Some(args[i].clone());
            }
            "--load" => {
                i += 1;
                load_file = Some(args.get(i).expect("--load FILE").clone());
            }
            "--play-recording" => {
                i += 1;
                play_recording = Some(args.get(i).expect("--play-recording FILE.rtsr").clone());
            }
            "--power" => {
                i += 1;
                power = args[i].parse().expect("power in thousandths");
                assert!((100..=4000).contains(&power));
            }
            "--open" => uncovered = true,
            "--loop" => repeat = true,
            "--close" => close_view = Some(2),
            "--view" => {
                i += 1;
                requested_view = Some(match args.get(i).map(String::as_str) {
                    Some("auto") => 0,
                    Some("overview") => 1,
                    Some("exposed") => 2,
                    Some("sheltered") => 3,
                    Some("gun") => 4,
                    Some("target") => 5,
                    Some("map") => 6,
                    Some("first-person") => 7,
                    _ => panic!(
                        "--view expects auto, overview, exposed, sheltered, gun, target, map or first-person"
                    ),
                });
            }
            "--patrol" => {
                i += 1;
                patrol = Some(args[i].parse().expect("patrol number"));
                assert!(patrol != Some(0), "--patrol counts routes from 1");
            }
            "--realtime" => realtime = true,
            "--settings" => settings = true,
            "--chassis" => {
                i += 1;
                gun_kind = Some(match args[i].as_str() {
                    "tank" => RangeUnitKind::Tank,
                    "walker" => RangeUnitKind::Strider,
                    "spider" => RangeUnitKind::Spider,
                    "artillery" => RangeUnitKind::Artillery,
                    "t1" => RangeUnitKind::TurretT1,
                    "t2" => RangeUnitKind::TurretT2,
                    _ => panic!("--chassis tank|walker|spider|artillery|t1|t2"),
                });
            }
            "--weapon" => {
                i += 1;
                (energy, anni) = match args.get(i).map(String::as_str) {
                    Some("energy") => {
                        delivery = Delivery::Blast;
                        (true, false)
                    }
                    Some("anni") => {
                        delivery = Delivery::Blast;
                        (true, true)
                    }
                    Some("shell") => {
                        delivery = Delivery::Blast;
                        (false, false)
                    }
                    Some("kinetic") => {
                        delivery = Delivery::Kinetic;
                        (false, false)
                    }
                    Some("laser") => {
                        delivery = Delivery::Laser;
                        (false, false)
                    }
                    Some("flame") => {
                        delivery = Delivery::Flame;
                        (false, false)
                    }
                    Some("machine-gun") => {
                        delivery = Delivery::MachineGun;
                        (false, false)
                    }
                    _ => panic!(
                        "--weapon expects shell, kinetic, energy, anni, laser, flame or machine-gun"
                    ),
                };
            }
            "--capture" | "--shots" => {
                all_frames = args[i] == "--capture";
                i += 1;
                out = Some(args.get(i).expect("output path").clone());
            }
            "--frames" => {
                i += 1;
                finish = Some(args[i].parse().expect("frame count"));
            }
            "--verify-packs" => verify_packs = true,
            _ => panic!("unknown argument {}", args[i]),
        };
        i += 1;
    }
    tree_preview.install(verify_packs);
    studio_models::check_args(studio_dir.is_some(), studio_models_dir.as_deref());
    if verify_packs && studio_models_dir.is_some() {
        eprintln!("--verify-packs does not load a scene. Run --studio-models with --scene instead.");
        std::process::exit(2);
    }
    if verify_packs {
        match render::model::vpak::verify_default_fleet_pack() {
            Ok(Some((path, count))) => {
                println!("VERIFY_PACKS ok fleet={} entries={count}", path.display());
            }
            Ok(None) => {
                println!("VERIFY_PACKS ok fleet=absent");
            }
            Err((path, err)) => {
                eprintln!(
                    "VERIFY_PACKS failed fleet={} error={err:?}",
                    path.display()
                );
                std::process::exit(2);
            }
        }
        if let Some(path) = render::world_props::vpak::candidate_paths()
            .into_iter()
            .find(|p| p.exists())
        {
            match std::fs::read(&path)
                .map_err(|e| format!("{e}"))
                .and_then(|bytes| {
                    render::world_props::vpak::parse(&bytes).map_err(|e| format!("{e:?}"))
                }) {
                Ok(pack) => {
                    println!(
                        "VERIFY_PACKS ok world_props={} surfaces={}",
                        path.display(),
                        pack.vpak_surface_count
                    );
                }
                Err(err) => {
                    eprintln!(
                        "VERIFY_PACKS failed world_props={} error={err}",
                        path.display()
                    );
                    std::process::exit(2);
                }
            }
        } else {
            println!("VERIFY_PACKS ok world_props=absent");
        }
        std::process::exit(0);
    }
    if let Some(p) = &out {
        std::fs::create_dir_all(p).expect("capture directory");
    }
    let studio_camera = studio_dir.as_ref().and_then(|_| std::env::var("RTS_VOX_STUDIO_CAMERA").ok())
        .map(|s| {
            let xyz: [f32;6] = s.split(',').map(|x| x.parse().expect("camera coordinate"))
                .collect::<Vec<_>>().try_into().expect("studio eye and target in local metres");
            let eye = Vec3::from_slice(&xyz);
            let aim = Vec3::from_slice(&xyz[3..]);
            assert!(eye.is_finite() && aim.is_finite() && (eye-aim).cross(Vec3::Y).length() > 0.0001);
            (eye,aim)
        });
    let requested_pack = studio_dir.map(|dir| {
        if layout_file.is_none() && load_file.is_none() && play_recording.is_none() {
            layout_file = Some(dir.join("scene.ron").to_string_lossy().into_owned());
        }
        let pack_path = if dir.join("model.vxm").exists() {
            dir.join("model.vxm")
        } else {
            dir.join("model.vxp")
        };
        render::model::polygon::preload_pack(&pack_path).unwrap_or_else(|message| {
            eprintln!("{message}");
            std::process::exit(2);
        })
    });
    assert!(geo_slice == geo_scan::Slice::All || geo_beacon_demo > 0,
        "--geo-slice needs --geo-beacon-demo or --geo-beacon-demo-t2");
    let start_menu = frontend::requested(&args);
    if start_menu {
        drive = true;
        view = 1;
        repeat = false;
        if layout_file.is_none() && load_file.is_none() { layout_file = Some("data/range-km.ron".into()); }
    }
    assert!(!material_sequence || (out.is_some() && pause_at_start && !object_sequence), "--material-sequence requires paused native capture, without --object-sequence");
    assert!(motion_sequence.is_none() || (out.is_some() && pause_at_start && !object_sequence && !material_sequence),"--ui-motion-sequence requires exclusive paused native capture");
    let usability=ui_acceptance::Acceptance::new(ui_acceptance_mode,out.as_deref());
    assert!(ui_acceptance_mode.is_none()||ui_acceptance_mode==Some("battle")||(out.is_some()&&pause_at_start&&!object_sequence&&!material_sequence&&motion_sequence.is_none()));
    assert!(!object_sequence || (out.is_some() && pause_at_start && select_unit.is_some() && !screen_ui), "--object-sequence requires paused native capture with a selected actor");
    // `--edit` включает паузу (`paused: edit`), а шаг симуляции выходит по
    // `scene.paused` — запись писала бы неподвижный кадр сколько угодно секунд
    // и завершалась кодом 0 с валидным timeline (ADR-269). Редактор живёт
    // в интерактивном запуске, где паузу снимает человек.
    assert!(
        record_dir.is_none() || (out.is_none() && !repeat && !edit),
        "--record needs one realtime session, without --capture/--shots/--loop/--edit"
    );
    let recording = Recording::new(record_dir, record_seconds).expect("record setup");
    assert!(!clean_capture || out.is_some(), "--clean-capture requires --capture or --shots");
    if !world_aa_explicit && water_study.as_ref().is_some_and(|s| s.requires_spatial_aa()) {
        temporal_aa = false;
    }
    if water_study.as_ref().is_some_and(|study| {
        !all_frames || out.is_none() || !pause_at_start || meter.is_some()
            || !study.accepts(world_bindings::camera_count(), world_bindings::fixed_camera(), temporal_aa)
    }) {
        eprintln!("--water-contact needs --paused --capture without --light-meter and at least six camera samples. Pair needs exactly 144 identical cameras with spatial AA.");
        std::process::exit(2);
    }
    if meter.is_some() && out.is_none() {
        eprintln!("--light-meter is for captures only");
        std::process::exit(2);
    }
    realtime |= out.is_none();
    assert!(
        !(realtime && all_frames),
        "--realtime supports --shots; use offline capture for a gap-free movie"
    );
    if start_laboratory && layout_file.is_none() {
        layout_file = Some("data/range-km.ron".into());
    }
    assert!(
        !map_studio || (layout_file.is_none() && load_file.is_none() && zone.is_none()),
        "--map-studio excludes --range, --load and --zone"
    );
    if colony_ore_blocks.is_some() {
        // A published kit and ground survey are tied to an exact block list.
        if world_kit.is_some() || survey_file.is_some() || load_file.is_some() || map_studio || edit || layout_file.is_none() {
            eprintln!("--colony-ore-blocks works with a standalone colony scene");
            std::process::exit(2);
        }
    }
    assert!(frontier_rival.is_none() || frontier_player.is_some(), "--rival requires --frontier");
    let layout_source = if let Some(player) = frontier_player {
        use modding::range_frontier::Faction;
        assert!(load_file.is_none() && layout_file.is_none() && !start_expedition && !map_studio
            && !edit && !battle_preset && !world_battle && !commander_battle && skirmish.is_none()
            && play_recording.is_none() && !start_laboratory && gun_kind.is_none(),
            "--frontier is a separate mineral contest");
        let rival = frontier_rival.unwrap_or_else(|| battle_maps::default_rival(player));
        assert_ne!(player, rival, "choose two distinct factions");
        assert!(zone.is_none() || [player, rival].contains(&Faction::Mycelium),
            "automatic commander starts have no colony camera");
        start_layout_battle = true;
        drive = true;
        energy = false;
        anni = false;
        repeat = false;
        view = 1;
        Some(LayoutSource::Trial(frontend::Trial::Frontier(player, rival)))
    } else {
        layout_file.as_ref().map(|path| LayoutSource::File {
            path: path.clone(), ore_blocks: colony_ore_blocks,
        })
    };
    let mut layout = layout_source.as_ref().map(LayoutSource::read).transpose().unwrap_or_else(|message| {
        eprintln!("Cannot load {}: {message}", layout_file.as_deref().unwrap_or("range"));
        std::process::exit(2);
    });
    if map_studio {
        layout = Some(if studio_bases {
            modding::map_studio::bases(4096, 80).expect("map studio bases template")
        } else {
            modding::map_studio::plain(4096, 80).expect("map studio plain template")
        });
    }
    // The save carries its own layout and state. It starts running; R
    // restarts its layout from scratch.
    boot.record("layout");
    let loaded = load_file.as_deref().map(|file| {
        assert!(
            layout_file.is_none()
                && zone.is_none()
                && gun_kind.is_none()
                && !edit
                && !battle_preset
                && !world_battle
                && skirmish.is_none(),
            "--load excludes --range, --zone, --chassis, --edit and the battle presets"
        );
        let sim = read_snapshot(file, weapon_config(energy, anni, power, delivery))
            .expect("--load snapshot");
        boot.record("snapshot");
        // Hash the authoritative save here, before any presentation replica
        // exists. Paused checkpoint views need the same proof as active film.
        if out.is_some() && std::env::var("RTS_VOX_CAPTURE_VERIFY_STATE").as_deref() == Ok("1") {
            println!("REPLAY_STATE start tick={} hash={:016x}", sim.tick, sim.state_hash());
        }
        boot.record("snapshot-verify");
        layout = sim.layout.clone();
        view = 1;
        drive = sim.player;
        sim
    });
    let colony_zone = colony_camera::initial(layout.as_ref(), edit, &mut zone, &mut view);
    if let Some(id) = zone {
        let r = layout.as_mut().expect("--zone needs --range");
        let z = r
            .zones
            .get(id.checked_sub(1).expect("zones start at 1"))
            .expect("zone in layout");
        r.gun = z.spawn;
        r.target = z.target;
        view = 1;
    }
    assert!(!edit || layout.is_some(), "--edit needs --range");
    if let Some(kind) = gun_kind {
        layout.as_mut().expect("--chassis needs --range").gun_kind = kind;
    }
    let mut workshop = Workshop::new(layout, edit);
    if let Some(index) = colony_zone {
        colony_camera::select(&mut workshop, index);
    }
    if battle_preset {
        workshop
            .battle_preset(config(false, false))
            .expect("battle preset needs the kilometre range");
        workshop.pending = None;
        if battle_eight {
            let layout = workshop.layout.as_mut().expect("battle layout");
            let more = layout
                .units
                .iter()
                .cloned()
                .map(|mut u| {
                    u.at[2] += 90;
                    u
                })
                .collect::<Vec<_>>();
            layout.units.extend(more);
        }
        workshop.editing = edit;
        view = 1;
        repeat = false;
        energy = false;
        anni = false;
        drive = true;
    }
    let mut battle_briefing = String::new();
    if start_expedition {
        assert!(loaded.is_none() && !edit && !battle_preset && !world_battle && !commander_battle
            && skirmish.is_none() && !map_studio && !ai_vs_ai && layout_file.is_none(),
            "--expedition requires a direct, player-controlled campaign");
        workshop.expedition(config(false, false)).expect("Amber expedition layout");
        workshop.pending = None;
        battle_preset = true;
        drive = true;
        energy = false;
        anni = false;
        view = 1;
        repeat = false;
    }
    if world_battle {
        battle_briefing = workshop
            .battle_world(config(false, false))
            .expect("world battle needs the kilometre range");
        workshop.pending = None;
        workshop.editing = edit;
        battle_preset = true;
        drive = true;
        energy = false;
        anni = false;
        view = 1;
    }
    if commander_battle {
        battle_briefing = workshop
            .commander_battle(config(false, false))
            .expect("commander battle needs a sufficiently large range");
        workshop.pending = None;
        workshop.editing = edit;
        battle_preset = true;
        drive = true;
        energy = false;
        anni = false;
        view = 1;
    }
    if let Some(id) = skirmish {
        battle_briefing = workshop
            .skirmish(id, config(false, false))
            .expect("valid skirmish");
        workshop.pending = None;
        workshop.editing = edit;
        battle_preset = true;
        drive = true;
        energy = false;
        anni = false;
        view = 1;
    }
    let mut hud = panel::Panel::new(drive, demo);
    let frontier_session = workshop.layout.as_ref().and_then(|l| l.frontier);
    if frontier_session.is_some() && !edit {
        workshop.frontier_focus();
        repeat = false;
    }
    let expedition_session = workshop.layout.as_ref().is_some_and(|l| l.expedition.is_some());
    if expedition_session && !start_expedition {
        workshop.expedition_focus();
        repeat = false;
    }
    hud.sandbox = frontier_session.is_none() && colony_zone.is_none() && !expedition_session && !battle_preset && !world_battle && skirmish.is_none() && !start_layout_battle;
    hud.script = skirmish
        .and_then(|id| modding::range_skirmish::stock(id as usize).ok())
        .map_or_else(Vec::new, |preset| preset.script);
    hud.briefing = battle_briefing;
    hud.mission = skirmish
        .and_then(|id| modding::range_skirmish::stock(id as usize).ok())
        .and_then(|s| s.mission)
        .map(panel::MissionRun::new);
    hud.battle_name = if let Some(rules) = frontier_session {
        frontend::mineral_title(rules.player).into()
    } else if expedition_session {
        expedition::TITLE.into()
    } else if commander_battle {
        if ai_vs_ai { "Командиры · ИИ × ИИ".into() } else { "Бой командиров".into() }
    } else if world_battle {
        if ai_vs_ai {
            "Война за базы · ИИ × ИИ".into()
        } else {
            "Война за базы".into()
        }
    } else if skirmish.is_some() {
        workshop
            .sector()
            .map_or_else(String::new, |z| z.name.clone())
    } else if battle_preset {
        "Бой 2×2 / расстановка".into()
    } else if workshop.layout.as_ref().is_some_and(|layout| layout.battle) {
        workshop
            .sector()
            .map_or_else(|| "Свой бой".into(), |zone| zone.name.clone())
    } else {
        String::new()
    };
    hud.drawer = hud_drawer;
    let inspect = edit || start_laboratory || object_sequence || object_catalog || object_tools
        || object_tooltip.is_some() || ui_acceptance_mode.is_some() || motion_sequence.is_some()
        || (clean_capture && (std::env::var_os("RTS_VOX_WORLD_INSPECT").is_some()
            || std::env::var_os("RTS_BUILD_CAPTURE_CASE").is_some_and(|v| !v.is_empty())));
    let guides = CaptureGuides::new(clean_capture, inspect);
    // Only the screen-sized ammunition dots, never the munition or its trail.
    hud.projectile_markers = projectile_markers && !guides.hide_tactical;
    if hud.mission.is_none() || args.iter().any(|arg| arg == "--zoom") {
        workshop.zoom = camera_zoom;
    }
    let material_preview = material_folder
        .as_deref()
        .map(render::gas::terrain_pbr::MaterialPreview::load)
        .transpose()
        .unwrap_or_else(|message| {
            eprintln!("Cannot load --ground-materials: {message}");
            std::process::exit(2)
        });
    let survey_override = world_quality::SurveyOverride::load(
        survey_file.as_deref(), workshop.layout.as_ref(),
    ).unwrap_or_else(|message| {
        eprintln!("Cannot load --ground-survey: {message}");
        std::process::exit(2)
    });
    boot.record("recipe");
    let mut sim = match loaded {
        Some(sim) => sim,
        None => range_sim_observed(
            weapon_config(energy, anni, power, delivery),
            workshop.layout.as_ref(),
            uncovered,
            None,
            |phase| boot.record(phase),
        )
        .unwrap_or_else(|message| {
            eprintln!("Cannot initialise range: {message}");
            std::process::exit(2);
        }),
    };
    boot.record("simulation");
    let polygon_models = std::env::var("RTS_VOX_MODEL").as_deref() != Ok("voxels");
    studio_models::preload(&sim, studio_models_dir.as_deref(), polygon_models);
    let studio_maps = if polygon_models || requested_pack.is_some() {
        model_atlas::StudioMaps::scene(&sim, requested_pack)
    } else {
        model_atlas::StudioMaps::default()
    };
    boot.record("atlas");
    let preloaded_faction = PreloadedFactionPbr(
        std::thread::Builder::new()
            .name("faction-pbr".into())
            .spawn(render::model::vpak::load_faction_pbr_compressed)
            .ok(),
    );
    if let Some(selected) = requested_pack {
        let count = (0..sim.units.len()).filter(|&id|
            unit_names::picture(&sim, id).is_some_and(|p| p.catalog_index() == selected)
        ).count();
        if count == 0 {
            eprintln!("Studio model does not match any physical template in this scene");
            std::process::exit(2);
        }
        println!("STUDIO matched={count}");
    }
    if ai_vs_ai {
        assert!(sim.battle_mode(), "--ai-vs-ai requires a battle preset");
        assert!(sim.set_ai_vs_ai(true));
    }
    if let Some(file) = ai_rules_file {
        let source = std::fs::read_to_string(&file).expect("--ai-rules file");
        let tuning = modding::battle_ai::Tuning::from_ron(&source).expect("--ai-rules RON");
        sim.configure_enemy_ai(tuning).expect("valid AI rules");
    }
    if let Some(mode) = battle_ai_mode {
        sim.set_battle_ai_mode(mode);
    }
    if let Some(mode) = locomotion_mode {
        let ovr = std::sync::Arc::new(
            sim_core::blast::motion::stock_walking_ml().with_mode(mode),
        );
        sim.set_walking_ml_override(Some(ovr));
    }
    if let Some(weapon) = battle_weapon {
        assert!(
            sim.battle_mode(),
            "--battle-weapon requires a battle layout"
        );
        for id in 0..sim.units.len() {
            if sim.allied(id) && sim.units[id].kind == RangeUnitKind::Tank {
                assert!(sim.set_battle_weapon(id, Some(weapon)));
            }
        }
    }
    if (battle_preset || start_layout_battle) && !edit {
        sim.start_battle().expect("two battle teams");
        if let Some(mission) = &mut hud.mission {
            mission.begin(&mut sim, 0);
        }
    }
    if let Some(id)=select_unit {
        assert!(sim.units.get(id).is_some_and(|u|u.status.alive)&&sim.allied(id),"--select-unit needs a living allied unit");
        workshop.controlled=Some(id);workshop.selected=Some(workbench::Selection::Unit(id));workshop.selected_units=vec![id];
    }
    if let Some(mm) = gas_cell_mm {
        sim.config.gas_display_mm = mm;
    }
    if drive {
        sim.control();
        if !world_battle {
            view = 1;
        }
    }
    if let Some(p) = go {
        assert!(sim.order_move(p), "--move: no route to {p:?}");
    }
    if let Some(id) = attack_unit {
        assert!(
            !battle_preset && id < sim.units.len(),
            "--attack-unit needs a range target"
        );
        assert!(
            sim.order_attack(id),
            "--attack-unit: target cannot be attacked"
        );
    }
    if let Some(id) = skirmish {
        if let Some(focus) = modding::range_skirmish::stock(id as usize)
            .ok()
            .and_then(|preset| preset.focus)
        {
            if let Some(target) = (0..sim.units.len()).find(|&unit| !sim.allied(unit)) {
                let _ =
                    sim.battle_order(focus, sim_core::blast::battle::Order::Attack(target), None);
            }
        }
    }
    if edit {
        repeat = false;
        view = 1;
    }
    let mut lab = laboratory::Laboratory::new(start_laboratory);
    if let Some(path) = play_recording {
        assert!(load_file.is_some() && !start_laboratory, "--play-recording needs --load outside the laboratory");
        lab.play_loaded_recording(&path, &mut sim).expect("--play-recording matching tape");
        if !laboratory::replay_playing(&lab) {
            pause_at_start = true;
        }
    }
    // Один ярус приоритета на оба написания камеры: `--close` — то же, что
    // `--view exposed`, и оба сильнее камеры режима. Порядок ключей в строке
    // ничего не решает; при обоих побеждает явный `--view` (ADR-268).
    view = requested_view.or(close_view).unwrap_or(view);
    // Укрытый танк, орудие и мишень существуют только внутри разложенного
    // полигона. Без `--range` ключ разбирался и молча ничего не делал —
    // запись уходила с автоматической камеры и кодом возврата 0 (ADR-268).
    assert!(
        !(3..=6).contains(&view) || workshop.layout.is_some(),
        "--view sheltered/gun/target/map needs --range"
    );
    // Раскладка держит до восьми маршрутов, а ключ `--view target` сам по себе
    // называет только первый. `--patrol` называет остальные — и отказывает
    // сразу, а не снимает молча чужую мишень (ADR-269).
    if let Some(n) = patrol {
        let routes = workshop
            .layout
            .as_ref()
            .and_then(|l| l.course.as_ref())
            .map_or(0, |c| c.patrols.len());
        assert!(
            n <= routes,
            "--patrol {n} needs a range with at least {n} route(s), found {routes}"
        );
    }
    let patrol = patrol.unwrap_or(1);
    let finish = finish.unwrap_or(if energy { 420 } else { 330 });
    assert!(
        profile_clouds == 0 || profile_output.is_some(),
        "--profile-clouds requires --profile"
    );
    assert!(
        !profile_gpu || profile_output.is_some(),
        "--profile-gpu requires --profile"
    );
    assert!(
        !profile_render || profile_output.is_some(),
        "--profile-render requires --profile"
    );
    assert!(
        profile_render_spans.is_none() || profile_render,
        "--profile-render-spans requires --profile-render"
    );
    assert!(
        !profile_render_tasks || (profile_render && cfg!(feature = "render-tasks")),
        "--profile-render-tasks requires --profile-render and a build with --features render-tasks"
    );
    let mut profiler = profile::Profile::new(profile_output.clone(), profile_seconds);
    if profile_output.is_some() {
        println!("PROFILE compute_override={compute_workers:?}");
        println!(
            "PROFILE render_tasks_build={}",
            cfg!(feature = "render-tasks")
        );
    }
    profiler.navigation_workers = navigation_workers;
    profiler.physics_workers = physics_workers;
    profiler.configure_workers(&mut sim);
    profiler.clouds = profile_clouds;
    profiler.gpu = profile_gpu;
    assert!(
        !profile_core || profile_output.is_some(),
        "--profile-core requires --profile"
    );
    profiler.core = profile_core;
    if let Some(ms) = profile_trigger_ms {
        profiler.configure_trigger(ms);
    }
    assert!(
        !profile_actions || profile_output.is_some(),
        "--profile-actions requires --profile"
    );
    profiler.actions = profile_actions;
    assert!(
        !profile_camera_tour || (profile_output.is_some() && !camera_sweep),
        "--profile-camera-tour requires --profile and excludes --camera-sweep"
    );
    profiler.camera_tour = profile_camera_tour;
    let mut gas = GasInput::default();
    gas.timings
        .enabled
        .store(profile_output.is_some(), Ordering::Relaxed);
    boot.record("commands");
    let (replica_sim, world_recipes) = std::thread::scope(|scope| {
        let replica = scope.spawn(|| {
            let copy = sim.build_replica().expect("initial client replica simulation");
            boot.record("replica");
            copy
        });
        let recipes = scope.spawn(|| {
            let recipes = world_bindings::Recipes::load(world_kit, &sim);
            boot.record("kit");
            recipes
        });
        // A paused camera route can start kilometres away from the gun.
        // Seed the same local window that streaming will request on frame 0.
        let mut pose = Transform::default();
        let mut projection = Projection::Perspective(PerspectiveProjection::default());
        if out.is_some() && pause_at_start && !start_laboratory && studio_camera.is_none()
            && world_bindings::witness(&mut pose, &mut projection, 1.0, 0)
        {
            let centre = streaming::plain_window_focus(
                sim.size(), sim.ground_level(), &pose, &projection,
            );
            let window = TerrainWindow::around(sim.size(), centre, TERRAIN_WINDOW, WINDOW_STEP);
            fill_terrain_window(&sim, &mut gas, window);
        } else {
            fill_terrain(&sim, &mut gas);
        }
        boot.record("terrain_window");
        gas.ground_detail.observe_sim(&sim, 0);
        boot.record("terrain");
        (
            replica.join().expect("client replica worker"),
            recipes.join().expect("world recipes worker"),
        )
    });
    if profile_output.is_some() {
        println!(
            "OCCUPANCY simulation_bytes={} reader_bytes={}",
            sim.world.bit_bytes(),
            replica_sim.world.bit_bytes()
        );
    }
    boot.record("scene");
    let lighting = mood.apply(look::scene(), &mut gas.params);
    look::override_scene(Some(lighting));
    if requested_pack.is_some() {
        gas.params.terrain_wrap.w = -1.0;
    }
    configure_gas(&sim, energy, anni, &mut gas);
    let mut app = App::new();
    #[cfg(feature = "render-tasks")]
    if profile_render_tasks {
        app.insert_resource(render::timeline::tasks::Tasks::new(
            profile::render_sample,
            profile_seconds,
        ));
    }
    let log_plugin = bevy::log::LogPlugin::default();
    #[cfg(feature = "render-tasks")]
    let log_plugin = bevy::log::LogPlugin {
        custom_layer: render::timeline::tasks::layer,
        ..log_plugin
    };
    assert!(
        !profile_background || profile_output.is_some() || out.is_some(),
        "--profile-background requires --profile or --shots"
    );
    // Winit's native maximize path uses SW_MAXIMIZE on Windows, which can
    // activate even a window created with with_active(false). Background
    // captures use an explicit client resolution instead.
    assert!(
        !profile_background || !maximized,
        "background profiling uses --window width,height instead of --maximized"
    );
    if profile_background {
        app.insert_resource(bevy::winit::WinitSettings::continuous());
    }
    let mut primary_window = Window {
        title: "RTS VOX".into(),
        resolution: bevy::window::WindowResolution::new(window_size[0], window_size[1])
            .with_scale_factor_override(1.0),
        focused: !profile_background,
        window_level: if profile_background {
            bevy::window::WindowLevel::AlwaysOnBottom
        } else {
            bevy::window::WindowLevel::Normal
        },
        present_mode: if realtime && profile_output.is_none() {
            PresentMode::AutoVsync
        } else {
            PresentMode::AutoNoVsync
        },
        ..default()
    };
    if maximized {
        primary_window.set_maximized(true);
    }
    if profile_output.is_some() {
        println!("PROFILE window_maximize_requested={maximized}");
        println!("PROFILE fps_limit={fps_limit}");
        println!("PROFILE background={profile_background}");
    }
    let headless_audio_silent = out.is_some() || profile_background || profile_output.is_some();
    let default_plugins = DefaultPlugins
        .set(compute::plugin(compute_workers))
        // Offline camera cuts can expose a newly specialised mesh depth pass
        // before its matching colour pass is compiled. Never record that frame.
        .set(bevy::render::RenderPlugin {
            synchronous_pipeline_compilation: out.is_some() && !realtime && profile_output.is_none(),
            ..default()
        })
        .set(log_plugin)
        .set(WindowPlugin {
            primary_window: Some(primary_window),
            ..default()
        });
    // In the paired still-capture experiment, Update must observe a
    // completed render frame, never a readiness transition mid-Update.
    // Compilation is already synchronous. The normal renderer and movies
    // keep their regular overlap unless this paused test is requested.
    let serial_stills = out.is_some()
        && pause_at_start
        && !realtime
        && profile_output.is_none()
        && world_bindings::camera_count() > 0
        && world_bindings::settle_camera(1)
        && std::env::var("RTS_VOX_CAPTURE_SERIAL").as_deref() == Ok("1");
    let default_plugins = if serial_stills {
        println!("CAPTURE_ORDER serial");
        default_plugins.disable::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>()
    } else {
        default_plugins
    };
    if headless_audio_silent {
        app.add_plugins(default_plugins.disable::<bevy::audio::AudioPlugin>());
    } else {
        app.add_plugins(default_plugins);
    }
    if let Some(preview) = material_preview {
        app.sub_app_mut(bevy::render::RenderApp)
            .insert_resource(preview);
    }
    if profile_render {
        app.add_plugins(render::timeline::TimelinePlugin {
            sample: profile::render_sample,
            gas_details: true,
            span_limit: profile_render_spans
                .unwrap_or_else(|| render::timeline::span_limit_for_seconds(profile_seconds)),
        });
    }
    if profile_gpu {
        app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
    }
    if let Some(settings) = water_study {
        let Some(probe) = settings.contact(&sim) else {
            eprintln!("--water-contact missed the surface of the simulation water");
            std::process::exit(2);
        };
        app.insert_resource(probe);
    }
    boot.record("plugins");
    let sim_worker_client = sim_worker::SimWorkerClient::spawn(sim, 0);
    let sim = replica_sim;
    app.insert_resource(ClearColor(Color::srgb(0.12, 0.15, 0.19)))
        .insert_resource(DirectionalLightShadowMap {
            size: look::scene().shadow_map,
        })
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.65, 0.78, 1.0),
            brightness: look::scene().ambient_brightness,
            ..default()
        })
        .init_resource::<world_bindings::Batch>()
        .init_resource::<world_bindings::VillageLightPool>()
        .insert_resource(world_recipes)
        .insert_resource(sim_worker_client)
        .insert_resource(Scene {
            sim,
            generation: 0,
            energy,
            anni,
            paused: edit || start_menu || pause_at_start,
            frame: 0,
            finish,
            out,
            all_frames,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat,
            view,
            camera_sweep,
            patrol,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: layout_source,
            power,
            uncovered,
            unit_override: None,
            skip_delta: true,
            notice: String::new(),
        })
        .insert_resource(surround::Enabled(surround_enabled))
        .insert_resource(guides)
        .insert_resource(hud)
        .insert_resource(frontend::Menu::new(start_menu).with_capture_page(menu_capture_page.as_deref()))
        .init_resource::<construction::Catalog>()
        .insert_resource(ui_motion::Settings::load(ui_effects))
        .insert_resource(optical_ui::acceptance::Sequence::new(material_sequence))
        .insert_resource(ui_motion::acceptance::Sequence::new(motion_sequence))
        .insert_resource(usability)
        .insert_resource(spatial_ui::acceptance::Sequence::new(object_sequence))
        .insert_resource(spatial_ui::State::initial(object_catalog, object_tools).with_tooltip_preview(object_tooltip).screen_mode(screen_ui))
        .insert_resource(construction::production_hud::State::initial(production_details))
        .init_resource::<construction::plans::Visuals>()
        .insert_resource(lab)
        .insert_resource({
            let mut initial_knobs = knobs::Overrides::new(settings, stock_tuning);
            initial_knobs.cli_dev_knobs = dev_knobs;
            initial_knobs.dev_knobs = dev_knobs || start_laboratory;
            if !initial_knobs.dev_knobs || menu_capture_page.as_deref() == Some("settings") {
                initial_knobs.group = knobs::Group::ALL
                    .iter()
                    .position(|g| *g == knobs::Group::Interface)
                    .unwrap();
            }
            initial_knobs
        })
        .insert_resource(pilot::Pilot::requested(view == 7))
        .insert_resource({
            let mut visual = moving::Visual::default();
            visual.gpu_fragments = true;
            visual
        })
        .init_resource::<fragments::batches::Enabled>()
        .init_resource::<fire::Effects>()
        .init_resource::<combat_lights::CombatLightPool>()
        .init_resource::<camera_impulse::ImpulseState>()
        .init_resource::<workbench::ShieldFlashes>()
        .init_resource::<workbench::ControlGroups>()
        .insert_resource(workshop)
        .insert_resource(recording)
        .insert_resource(profiler)
        .init_resource::<RuntimeLog>()
        .insert_resource(FrameLimit(frame_limit::Limiter::new(fps_limit)))
        .add_systems(First, (limit_frames.before(bevy::time::TimeSystems), camera_impulse::restore))
        .insert_resource(gas)
        .init_resource::<streaming::Streaming>()
        .init_resource::<overview::Distant>()
        .init_resource::<ui_snapshot::UiSnapshot>()
        .add_plugins((
            GasPlugin,
            render::model::armor_ext::ArmorPlugin,
            render::fragment_gpu::FragmentGpuPlugin,
            OcclusionPlugin,
            render::splat::SplatPlugin,
            optical_ui::OpticalUiPlugin,
            ui_motion::MotionPlugin,
            ui_acceptance::AcceptancePlugin,
            audio::plugin(audio::AudioConfig::new(headless_audio_silent, audio_muted)),
            grass::plugin,
            world_bindings::stone::plugin,
        ))
        .init_resource::<model_atlas::PbrMaterialBank>()
        .add_systems(
            PostUpdate,
            model_atlas::prepare_shell_changes
                .before(model_atlas::sync_field_shield_domes)
                .before(bevy::asset::AssetEventSystems),
        )
        .add_systems(Last, model_atlas::sync_armor)
        .add_systems(
            PostUpdate,
            model_atlas::sync_field_shield_domes
                .before(bevy::asset::AssetEventSystems)
                .before(bevy::transform::TransformSystems::Propagate)
                .before(bevy::camera::visibility::VisibilitySystems::CalculateBounds)
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                .before(bevy::camera::visibility::VisibilitySystems::CheckVisibility),
        )
        .insert_resource(StudioCamera(studio_camera))
        .insert_resource(studio_maps)
        .insert_resource(preloaded_faction)
        .insert_resource(mood)
        .insert_resource(survey_override)
        .add_systems(PostUpdate, (world_quality::sync_lighting, world_quality::publish, range_probe::synchronize, range_clouds::synchronize, world_bindings::publish, range_landscape::publish, range_woods::publish, range_scrub::publish, world_bindings::animate, world_bindings::sync_village_lights, camera_impulse::post_apply)
            .chain().before(bevy::transform::TransformSystems::Propagate))
        .insert_resource(PolygonModels(polygon_models))
        .init_resource::<ModelFeedback>()
        .insert_resource(model_grid::Grid(std::env::var("RTS_VOX_GRID").as_deref() == Ok("1")))
        .add_systems(PreUpdate, model_shortcut.after(bevy::input::InputSystems))
        .add_plugins(ui_layout::install)
        .add_plugins(mining_regions::install)
        .add_plugins(rail::install)
        .add_plugins(geo_scan::install)
        .insert_resource(geo_scan::GeoScanState::with_demo_mode(geo_beacon_demo, geo_slice))
        .add_systems(Startup, (setup, workbench::setup, panel::setup, range_clouds::detect))
        .add_systems(
            PreUpdate,
            laboratory::training_keyboard.after(bevy::input::InputSystems),
        )
        .add_systems(
            Update,
            (
                frontend::input,
                profile::begin,
                profile::actions,
                (
                    (
                        laboratory::first_person_input.run_if(frontend::in_session),
                        laboratory::tools_input.run_if(frontend::in_session),
                        spatial_ui::acceptance::drive,
                        spatial_ui::input,
                        panel::actions,
                        construction::input.run_if(frontend::in_session),
                        laboratory::actions,
                    )
                        .chain(),
                    panel::minimap::input.run_if(frontend::in_session),
                    (panel::scroll.run_if(frontend::can_scroll), panel::scrolling::update).chain(),
                    knobs::actions,
                    pilot::input.run_if(frontend::in_session),
                    (
                        workbench::input.run_if(frontend::in_session),
                        laboratory::pointer.run_if(frontend::in_session),
                        laboratory::flush_live.run_if(frontend::in_session),
                    )
                        .chain(),
                    advance.run_if(frontend::in_session),
                    (panel::scenario_progress.run_if(frontend::in_session), laboratory::measure.run_if(frontend::in_session)).chain(),
                    panel::minimap::update_terrain,
                    profile::stamp,
                    gun_art::refresh,
                    orient_gun,
                    witness::update,
                    profile::stamp,
                    (
                        moving::animate,
                        moving::sky_mask::publish,
                        moving::buildings::animate,
                        moving::crawler_mechanisms,
                        moving::skoba_thrusters,
                        moving::aegis_hover_glow,
                        moving::pryaha::animate,
                        moving::kupel::animate,
                        laboratory::section_clip_units,
                        laboratory::section_unit_caps,
                    )
                        .chain(),
                    (fragments::draw, model_feedback).chain(),
                    bodies::draw,
                    water::draw,
                    (
                        model_grid::sync,
                        model_grid::clip,
                        laboratory::section_debris_draw,
                        laboratory::highlight,
                    )
                        .chain(),
                    profile::stamp,
                )
                    .chain(),
                (
                    (
                        laboratory::locomotion_camera,
                        framing,
                        laboratory::section_camera,
                        laboratory::metrics_terrain_offset,
                        streaming::camera,
                    )
                        .chain(),
                    (fire::draw, weapon_art, animate_energy, combat_lights::sync).chain(),
                    overview::sync,
                    overview::atmosphere,
                    workbench::camera.run_if(frontend::in_session),
                    surround::update,
                    laboratory::first_person_draw,
                    (laboratory::collectors_draw, laboratory::locomotion_draw, laboratory::battle_ai_draw).chain(),
                    (workbench::ghost::update, construction::plans::update)
                        .chain().run_if(CaptureGuides::inspections_visible),
                    (workbench::overlay, strategic_icons::update).chain(),
                    (
                        ui_snapshot::publish,
                        (
                            panel::refresh,
                            panel::minimap::refresh_markers,
                            panel::minimap::update_view,
                            panel::hud::grow_roster_pool,
                            panel::hud::refresh,
                        ).chain().run_if(panel::chrome_visible),
                        (expedition::refresh, panel::colony::refresh, panel::colony::dock::refresh).chain(),
                        (panel::hud::resource_graphs::refresh, construction::refresh, construction::responsive).chain(),
                        knobs::refresh,
                        pilot::hud,
                        (
                            laboratory::battle_ai_inspector,
                            laboratory::battle_ai_comparison,
                            laboratory::refresh,
                            laboratory::sync_ui,
                            laboratory::replay_input.run_if(frontend::in_session),
                            laboratory::training_ui,
                            laboratory::fit_watch_panes,
                            laboratory::sync_training_numbers,
                            laboratory::sync_training_progress,
                            laboratory::refresh_attempt_ticks,
                            laboratory::training_spatial_draw,
                            laboratory::responsive_ui,
                            laboratory::sync_parameters,
                            laboratory::sync_scenario,
                            laboratory::scroll_ui.run_if(frontend::in_session),
                            laboratory::battle_ai_transport.run_if(frontend::in_session),
                        )
                            .chain(),
                    )
                        .chain(),
                    panel::hud::refresh_selection_box,
                    (panel::release_keys, frontend::sync, frontend::skin_sync, frontend::readability, construction::sync_visibility, construction::production_hud::refresh, construction::tooltip, spatial_ui::update).chain(),
                    record,
                    // Keep the same-generation F3 / section publication current.
                    capture.after(water::draw),
                    profile::render_context,
                    profile::end,
                )
                    .chain(),
            )
                .chain(),
        );
    laboratory::training_spatial_register(&mut app);
    laboratory::register_support_markers(&mut app);
    if let Some(meter) = meter {
        meter_linear::install(&mut app);
        app.insert_resource(meter).add_systems(
            PostUpdate,
            light_meter::publish
                .after(world_quality::sync_lighting)
                .before(bevy::transform::TransformSystems::Propagate),
        );
    }
    if temporal_aa {
        world_aa::configure(&mut app);
    }
    if clean_capture {
        // Camera2d owns panel chrome. CaptureGuides handles the independent 3D hints.
        app.add_systems(PostStartup, |mut ui: Query<&mut Camera, With<Camera2d>>| {
            for mut camera in &mut ui {
                camera.is_active = false;
            }
        });
    }
    if render::gas::water_rays::requested() {
        app.add_systems(
            PostUpdate,
            reflectors::publish
                .after(bevy::camera::visibility::VisibilitySystems::CheckVisibility)
                .after(bevy::asset::AssetEventSystems),
        );
    }
    reflectors::forest_proof::install(&mut app);
    mycelium::install(&mut app);
    symbiosis::install(&mut app);
    boot.observe(&mut app);
    boot.record("launch");
    app.run();
}

// Work measures damage in the simulation. Only concrete and steel have
// distinct worn codes in the four-bit terrain ABI. In particular, 12 is
// a hard barrier to terrain fitting: a dent in rock must stay rock (6)
// even below a soil or ore surface. The relief pass tracks excavation.
#[inline]
fn has_damage_tint(m: u16) -> bool {
    matches!(m, 2 | 3)
}

#[derive(Default)]
pub(crate) struct SurfacePalette {
    work: std::collections::BTreeMap<[i32; 3], u32>,
    steel_cost: u32,
}

impl SurfacePalette {
    pub(crate) fn capture(sim: &BlastRange) -> Self {
        Self {
            work: sim.surface_work.clone(),
            steel_cost: sim_core::blast::material_work(3, &sim.config),
        }
    }

    #[inline]
    pub(crate) fn is_default_remap(&self) -> bool {
        self.work.is_empty()
    }

    #[inline]
    pub(crate) fn map(&self, p: [i32; 3], m: u16) -> u16 {
        if !has_damage_tint(m) || self.work.is_empty() {
            return render::gas::distant::terrain_nibble(m) as u16;
        }
        let work = self.work.get(&p).copied().unwrap_or(0);
        surface_tint(m, work, self.steel_cost) as u16
    }
}

fn surface_material(sim: &BlastRange, p: [i32; 3], m: u16) -> u32 {
    if !has_damage_tint(m) {
        return render::gas::distant::terrain_nibble(m);
    }
    let work = sim.surface_work.get(&p).copied().unwrap_or(0);
    if work == 0 {
        return u32::from(m);
    }
    let cost = sim_core::blast::material_work(m, &sim.config).max(1);
    surface_tint(m, work, cost)
}
fn surface_tint(m: u16, work: u32, cost: u32) -> u32 {
    if work == 0 || !has_damage_tint(m) {
        return render::gas::distant::terrain_nibble(m);
    }
    if m == 2 {
        12
    } else if u64::from(work) * 3 >= u64::from(cost.max(1)) {
        10
    } else {
        3
    }
}
/// The window of terrain the picture keeps, in world units (ADR-318).
/// Wide enough for the whole reach of the ray march, which stops after
/// about a thousand voxels: a narrower window would cut the view short
/// of what the shader can already draw.
const TERRAIN_WINDOW: [u32; 3] = [1280, 192, 1280];
/// The window's corner moves in steps of this many voxels.
const WINDOW_STEP: i32 = 8;

/// Initial terrain window before the first camera update.
fn focus(sim: &BlastRange) -> [i32; 3] {
    if sim.point_gun() {
        return sim.layout.as_ref().expect("point layout").gun;
    }
    let p = sim.gun.motion.pos;
    [p[0], p[1], p[2]].map(|v| v.to_int_trunc())
}
fn wanted_window(sim: &BlastRange) -> TerrainWindow {
    TerrainWindow::around(sim.size(), focus(sim), TERRAIN_WINDOW, WINDOW_STEP)
}

fn fill_terrain(sim: &BlastRange, gas: &mut GasInput) {
    fill_terrain_window(sim, gas, wanted_window(sim));
}

fn fill_terrain_window(sim: &BlastRange, gas: &mut GasInput, window: TerrainWindow) {
    gas.terrain_words = Arc::new(vec![0u32; window.words()]);
    gas.terrain_column_top = vec![0; (window.dims[0] * window.dims[2]) as usize];
    write_window(sim, gas, window, None);
}

/// Write every voxel of `window` that `had` did not already hold, and
/// put the moving bodies back on top. Without an earlier window that is
/// the whole volume; with one it is only the slabs that came into view.
fn write_window(
    sim: &BlastRange,
    gas: &mut GasInput,
    window: TerrainWindow,
    had: Option<TerrainWindow>,
) {
    write_window_for(sim, 0, gas, window, had);
}
fn write_window_for(
    sim: &BlastRange,
    generation: u64,
    gas: &mut GasInput,
    window: TerrainWindow,
    had: Option<TerrainWindow>,
) {
    write_window_in_for(
        sim,
        generation,
        gas,
        window,
        had,
        had.and_then(|_| bevy::tasks::ComputeTaskPool::try_get().map(|p| &**p)),
    );
}

#[cfg(test)]
fn write_window_in(
    sim: &BlastRange,
    gas: &mut GasInput,
    window: TerrainWindow,
    had: Option<TerrainWindow>,
    pool: Option<&bevy::tasks::TaskPool>,
) {
    write_window_in_for(sim, 0, gas, window, had, pool);
}
fn write_window_in_for(
    sim: &BlastRange,
    generation: u64,
    gas: &mut GasInput,
    window: TerrainWindow,
    had: Option<TerrainWindow>,
    pool: Option<&bevy::tasks::TaskPool>,
) {
    let words = Arc::make_mut(&mut gas.terrain_words);
    let tops = &mut gas.terrain_column_top;
    tops.resize((window.dims[0] * window.dims[2]) as usize, 0);
    // Above a column's ceiling there is nothing to ask about (ADR-313):
    // the volume is 192 cells tall and the ground stands at twenty to
    // sixty, so four fifths of every column is sky and costs a nibble
    // rather than a material.
    let mut highest = if had.is_some() {
        gas.params.terrain_origin.w as i32
    } else {
        0
    };
    let mut dirty: Vec<std::ops::Range<usize>> = Vec::new();
    let mut write = |xs: std::ops::Range<i32>, zs: std::ops::Range<i32>, highest: &mut i32| {
        let (top, patches) = streaming::write_slab(
            sim,
            generation,
            window,
            words,
            tops,
            xs.clone(),
            zs.clone(),
            had.is_some(),
            pool,
        );
        *highest = (*highest).max(top);
        dirty.extend(patches);
    };
    match had {
        None => write(window.span(0), window.span(2), &mut highest),
        Some(had) => {
            // At most one slab an axis comes into view. The slab along x
            // spans the new window's depth; the one along z covers only
            // the part of it the first has not already written.
            let fresh = |new: std::ops::Range<i32>, old: std::ops::Range<i32>| {
                if new.start >= old.end || new.end <= old.start {
                    new
                } else if new.start < old.start {
                    new.start..old.start
                } else {
                    old.end..new.end
                }
            };
            let (nx, nz) = (window.span(0), window.span(2));
            let (ox, oz) = (had.span(0), had.span(2));
            let sx = fresh(nx.clone(), ox.clone());
            let sz = fresh(nz.clone(), oz);
            if !sx.is_empty() {
                write(sx, nz, &mut highest);
            }
            if !sz.is_empty() {
                let rest = nx.start.max(ox.start)..nx.end.min(ox.end);
                if !rest.is_empty() {
                    write(rest, sz, &mut highest);
                }
            }
        }
    }
    // The unit remains PBR geometry. Its voxel body only supplies occupancy to
    // the terrain's shadow rays (reserved presentation material 15): the root
    // and every segment in the frames the simulation posed them in (ADR-282).
    if had.is_none() {
        moving::write_initial_shadows(sim, window, words, tops, &mut highest);
    }
    gas.window = window;
    // Occupancy restores moving bodies after a shift; only the newly exposed
    // rows are uploaded, not the 157 MB volume.
    if had.is_none() {
        let len = gas.terrain_words.len();
        gas.replace_terrain_dirty(0..len);
    } else {
        gas.publish_terrain(dirty);
    }
    let d = window.dims;
    gas.params.terrain = Vec4::new(d[0] as f32, d[1] as f32, d[2] as f32, 0.0);
    let o = window.origin;
    // The `w` of the corner is the top of everything the window holds
    // (ADR-321): the march above it meets nothing. A slab that came into
    // view can only raise it; a dig can only lower it, and a stale top is
    // merely a march that skips a little less.
    let ceiling = highest.max(sim.gun.at[1] + 64).min(window.span(1).end) as f32;
    gas.params.terrain_origin = Vec4::new(o[0] as f32, o[1] as f32, o[2] as f32, ceiling);
}

/// Move the window when the camera has left the middle of it, writing only
/// what came into view (ADR-318).
#[cfg(test)]
fn recentre_terrain(sim: &BlastRange, gas: &mut GasInput, focus: [i32; 3]) -> bool {
    let had = gas.window;
    let want = TerrainWindow::around(sim.size(), focus, TERRAIN_WINDOW, WINDOW_STEP);
    if want != had {
        write_window(sim, gas, want, Some(had));
        return true;
    }
    false
}
/// Publish authoritative terrain and surface damage to the visible window.
pub(crate) fn apply_terrain(sim: &BlastRange, gas: &mut GasInput, unit_start: &[usize]) {
    let unit_edits: Vec<_> = sim
        .units
        .iter()
        .enumerate()
        .flat_map(|(id, u)| terrain_positions::removed(u, unit_start.get(id).copied().unwrap_or(0)))
        .collect();
    let has_static_terrain_edits =
        !sim.world.edits().is_empty() || !sim.surface_changed.is_empty();
    if !has_static_terrain_edits && unit_edits.is_empty() {
        return;
    }
    // A tall arch or a crown can still own a mesh when the edited voxel is
    // above/below the packed slice. A simultaneous in-slice edit must not
    // hide this fact by leaving us a nonempty set of dirty terrain words.
    let window = gas.window;
    let world_y = window.span(1);
    let spans_full_height = world_y.start <= 0 && world_y.end >= sim.size()[1] as i32;
    if !gas.prop_vertical_dirty && !(gas.prop_dirty && spans_full_height) {
        for p in sim.world.edits().iter()
            .map(|e| [e.x as i32, e.y as i32, e.z as i32])
            .chain(sim.surface_changed.iter().copied())
        {
            if window.span(0).contains(&p[0]) && window.span(2).contains(&p[2]) {
                gas.prop_dirty = true;
                if !world_y.contains(&p[1]) {
                    gas.prop_vertical_dirty = true;
                    break;
                }
                if spans_full_height {
                    break;
                }
            }
        }
    }
    // Distant columns must also receive edits outside the detailed window.
    if gas.params.distant.z > 0.0 {
        let step = gas.params.distant.z as u32;
        let mut columns = terrain_columns::Columns::default();
        let mut mark = |p| {
            if columns.visit(p) {
                gas.distant_edits.insert(p);
            }
        };
        for e in sim.world.edits() {
            mark([e.x / step, e.z / step]);
        }
        for p in &sim.surface_changed {
            if p[0] >= 0 && p[2] >= 0 {
                mark([p[0] as u32 / step, p[2] as u32 / step]);
            }
        }
    }
    // Most crater edits are nowhere near a unit. Its enclosing box also
    // includes the turned turret and articulated segments, so rejecting here
    // preserves every actual voxel hit without transforming empty space.
    let unit_boxes: Vec<_> = sim.units.iter().map(|u| u.bounds()).collect();
    let mut unit_candidates = terrain_units::Candidates::new(&unit_boxes);
    let window = gas.window;
    let mut dirty = Vec::new();
    let edits = sim
        .world
        .edits()
        .iter()
        .map(|e| ([e.x as i32, e.y as i32, e.z as i32], Some(e.mat)))
        .chain(sim.surface_changed.iter().map(|p| (*p, None)))
        .chain(unit_edits.iter().map(|p| (*p, None)));
    let resolve = |p: [i32; 3], mat: Option<u16>, candidates: &mut terrain_units::Candidates| {
        if candidates.at(p).iter().any(|&id| {
            let (lo, hi) = unit_boxes[id];
            (0..3).all(|a| p[a] >= lo[a] && p[a] <= hi[a]) && sim.units[id].solid(p)
        }) {
            15
        } else {
            surface_material(
                sim,
                p,
                mat.unwrap_or_else(|| sim_core::blast::material(&sim.world, p)),
            )
        }
    };
    // Arc::make_mut copies the full GPU upload while the render world still
    // shares it. Check first: repeated or off-window edits must not copy it.
    let mut changed = false;
    for (p, mat) in edits.clone() {
        let Some(i) = window.index(p) else {
            continue;
        };
        let m = resolve(p, mat, &mut unit_candidates);
        if m != 0 {
            gas.params.terrain_origin.w = gas.params.terrain_origin.w.max((p[1] + 1) as f32);
            let slot = (p[0] as u32 % window.dims[0]
                + window.dims[0] * (p[2] as u32 % window.dims[2])) as usize;
            gas.terrain_column_top[slot] = gas.terrain_column_top[slot].max((p[1] + 1) as u16);
        }
        let shift = (i % 8) * 4;
        let word = gas.terrain_words[i / 8];
        if (word & !(15 << shift)) | (m << shift) != word {
            changed = true;
            break;
        }
    }
    if !changed {
        if has_static_terrain_edits {
            gas.publish_terrain(std::iter::empty());
        } else {
            gas.publish_occupancy(std::iter::empty());
        }
        return;
    }
    let words = Arc::make_mut(&mut gas.terrain_words);
    for (p, mat) in edits {
        let Some(i) = window.index(p) else {
            continue;
        };
        let shift = (i % 8) * 4;
        let m = resolve(p, mat, &mut unit_candidates);
        if m != 0 {
            gas.params.terrain_origin.w = gas.params.terrain_origin.w.max((p[1] + 1) as f32);
            let slot = (p[0] as u32 % window.dims[0]
                + window.dims[0] * (p[2] as u32 % window.dims[2])) as usize;
            gas.terrain_column_top[slot] = gas.terrain_column_top[slot].max((p[1] + 1) as u16);
        }
        let word = &mut words[i / 8];
        let next = (*word & !(15 << shift)) | (m << shift);
        if *word == next {
            continue;
        }
        *word = next;
        dirty.push(i / 8);
    }
    // Craters touch the same packed word repeatedly; batch ordering avoids
    // maintaining a tree for every edit while preserving sorted dirty spans.
    dirty.sort_unstable();
    dirty.dedup();
    let mut spans: Vec<std::ops::Range<usize>> = Vec::new();
    for i in dirty {
        if let Some(r) = spans.last_mut() {
            if i <= r.end + 16 {
                r.end = i + 1;
                continue;
            }
        }
        spans.push(i..i + 1);
    }
    if has_static_terrain_edits {
        gas.publish_terrain(spans);
    } else {
        gas.publish_occupancy(spans);
    }
}
fn mesh(b: &MeshBuf) -> Mesh {
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, b.pos.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, b.nrm.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, b.col.clone())
    .with_inserted_indices(Indices::U32(b.idx.clone()));
    if b.uv.len() == b.pos.len() && !b.uv.is_empty() {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, b.uv.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, b.tan.clone());
    }
    mesh
}
#[derive(Resource, Default)]
struct PreloadedFactionPbr(Option<std::thread::JoinHandle<render::model::vpak::FactionPbrSet>>);

fn setup(
    mut commands: Commands,
    boot: Option<Res<StartupClock>>,
    device: Res<bevy::render::renderer::RenderDevice>,
    mut studio_maps: ResMut<model_atlas::StudioMaps>,
    mut preloaded_faction: ResMut<PreloadedFactionPbr>,
    mut pbr_bank: ResMut<model_atlas::PbrMaterialBank>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut mediums: ResMut<Assets<ScatteringMedium>>,
    scene: Res<Scene>,
    profile: Res<profile::Profile>,
    models: Res<PolygonModels>,
    grid: Res<model_grid::Grid>,
) {
    let boot = boot.as_deref().copied().unwrap_or(StartupClock(None));
    boot.record("setup");
    frontend::setup_menu_target(&mut commands, &mut images);
    let finishes = render::unit_surface::materials(&mut images, &mut materials);
    let bound = |&i: &usize| unit_names::picture(&scene.sim, i).is_some();
    let first = (0..scene.sim.units.len()).find(bound);
    // A unit can be placed or built after the menu has loaded.
    let atlas = std::env::var("RTS_VOX_MODEL_ATLAS").as_deref() != Ok("off");
    if let Some(i) = first.filter(|_| profile.output.is_some()) {
        let count = (i..scene.sim.units.len()).filter(bound).count();
        println!(
            "PROFILE model_match={count} pitch_mm={} mesh={} atlas={} overlay={}",
            scene.sim.units[i].body.mm, models.0, models.0 && atlas, grid.0
        );
    }
    let atlas_clean = if atlas {
        let a = model_atlas::Atlas::from_materials(&mut images, &mut materials, &finishes);
        let clean = a.clean.clone();
        commands.insert_resource(a);
        Some(clean)
    } else {
        None
    };
    pbr_bank.hardware_bc = device.features().contains(
        bevy::render::render_resource::WgpuFeatures::TEXTURE_COMPRESSION_BC);
    boot.record("unit-materials");
    let faction_handles = match preloaded_faction
        .0
        .take()
        .and_then(|worker| worker.join().ok())
    {
        Some(mut faction_set) => {
            faction_set.expand_if_needed(pbr_bank.hardware_bc);
            model_atlas::FactionPbrHandles {
                albedo: images.add(faction_set.albedo),
                normal: images.add(faction_set.normal),
                orm: images.add(faction_set.orm),
                grime: images.add(faction_set.grime),
            }
        }
        None => model_atlas::FactionPbrHandles::load(&mut images, pbr_bank.hardware_bc),
    };
    boot.record("faction");
    commands.insert_resource(faction_handles);
    let [meridian, iris, fumarole, eclipse, aegis, behemoth, nimbus] =
        [RangeUnitKind::Meridian, RangeUnitKind::Iris, RangeUnitKind::Fumarole,
         RangeUnitKind::EclipseT1, RangeUnitKind::AegisVortexT1,
         RangeUnitKind::BehemothT3, RangeUnitKind::NimbusT4]
            .map(|kind| sim_core::blast::RangeUnit::of_kind(kind, [0; 3]).body);
    boot.record("preset-bodies");
    commands.insert_resource(WitnessArt {
        materials: finishes.clone(),
        burned_materials: wreck::materials(&finishes, &mut materials),
        skins: Arc::new([
            SkinBindings::new(&voxel::unit::tank()),
            SkinBindings::new(&voxel::unit::strider()),
            SkinBindings::new(&voxel::unit::spider()),
            SkinBindings::new(&voxel::unit::artillery()),
            SkinBindings::new(&voxel::unit::turret_t1()),
            SkinBindings::new(&voxel::unit::turret_t2()),
            SkinBindings::new(&voxel::unit::command_base()),
            SkinBindings::new(&voxel::unit::artillery_t2()),
            SkinBindings::new(&voxel::unit::artillery_turret_t2()),
            SkinBindings::new(&voxel::unit::artillery_turret_t3()),
            SkinBindings::new(&voxel::unit::nuclear_silo()),
            SkinBindings::new(&voxel::unit::crawler()),
            SkinBindings::new(&voxel::unit::lightning_tank()),
            SkinBindings::new(&voxel::unit::eidolon_tank()),
            SkinBindings::structural(&voxel::unit::walker04()),
            SkinBindings::new(&voxel::unit::razlom_t3()),
            SkinBindings::structural(&voxel::unit::greben_storage()),
            SkinBindings::new(&voxel::unit::kil_factory(1)),
            SkinBindings::new(&voxel::unit::kil_factory(2)),
            SkinBindings::new(&voxel::unit::kil_factory(3)),
            SkinBindings::new(&voxel::unit::kil_factory(4)),
            SkinBindings::new(&voxel::unit::skoba()),
            SkinBindings::new(&voxel::unit::commander()),
            SkinBindings::new(&voxel::unit::power_plant_t1()),
            SkinBindings::new(&voxel::unit::power_plant_t2()),
            SkinBindings::new(&voxel::unit::power_plant_t3()),
            SkinBindings::new(&voxel::unit::pryaha()),
            SkinBindings::new(&voxel::unit::kupel()),
            SkinBindings::structural(&meridian),
            SkinBindings::structural(&iris),
            SkinBindings::structural(&fumarole),
            SkinBindings::structural(&eclipse),
            SkinBindings::structural(&aegis),
            SkinBindings::structural(&behemoth),
            SkinBindings::structural(&nimbus),
            SkinBindings::new(&voxel::unit::rail_loco()),
            SkinBindings::new(&voxel::unit::rail_wagon()),
            SkinBindings::new(&voxel::unit::rail_deck(1, 2)),
            SkinBindings::new(&voxel::unit::rail_borer()),
            SkinBindings::structural(&voxel::unit::rail_loader()),
            SkinBindings::structural(&voxel::unit::rail_depot(2)),
            SkinBindings::structural(&voxel::unit::rail_field_factory()),
        ]),
        pristine: Arc::new([
            voxel::unit::tank(),
            voxel::unit::strider(),
            voxel::unit::spider(),
            voxel::unit::artillery(),
            voxel::unit::turret_t1(),
            voxel::unit::turret_t2(),
            voxel::unit::command_base(),
            voxel::unit::artillery_t2(),
            voxel::unit::artillery_turret_t2(),
            voxel::unit::artillery_turret_t3(),
            voxel::unit::nuclear_silo(),
            voxel::unit::crawler(),
            voxel::unit::lightning_tank(),
            voxel::unit::eidolon_tank(),
            voxel::unit::walker04(),
            voxel::unit::razlom_t3(),
            voxel::unit::greben_storage(),
            voxel::unit::kil_factory(1),
            voxel::unit::kil_factory(2),
            voxel::unit::kil_factory(3),
            voxel::unit::kil_factory(4),
            voxel::unit::skoba(),
            voxel::unit::commander(),
            voxel::unit::power_plant_t1(),
            voxel::unit::power_plant_t2(),
            voxel::unit::power_plant_t3(),
            voxel::unit::pryaha(),
            voxel::unit::kupel(),
            meridian, iris, fumarole, eclipse, aegis, behemoth, nimbus,
            voxel::unit::rail_loco(),
            voxel::unit::rail_wagon(),
            voxel::unit::rail_deck(1, 2),
            voxel::unit::rail_borer(),
            voxel::unit::rail_loader(),
            voxel::unit::rail_depot(2),
            voxel::unit::rail_field_factory(),
        ]),
        seen: Vec::new(),
        pending: Vec::new(),
        emitted: Vec::new(),
        cuts: Vec::new(),
        geometry: default(),
        next_mesh: 0,
        generation: scene.generation,
    });
    boot.record("witness");
    // Join background scene-pbr workers after WitnessArt construction so skin
    // binding preparation overlaps with remaining KTX2/QOI decoding, while
    // guaranteeing all PBR materials are published before frame 0 captures.
    studio_maps.finish(&mut pbr_bank, &mut images, &mut materials);
    boot.record("atlas-finish");
    gun_art::spawn(
        &mut commands,
        &mut meshes,
        &finishes,
        &scene,
        models.0,
        Some((&mut pbr_bank, &mut images, &mut materials)),
        atlas_clean.as_ref(),
    );
    commands.insert_resource(gun_art::Chassis::new(scene.sim.gun.kind, models.0));
    let cube = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let coil = materials.add(StandardMaterial {
        base_color: Color::srgb(0.05, 0.20, 0.38),
        emissive: LinearRgba::new(0.10, 0.38, 0.85, 1.0),
        metallic: 0.7,
        perceptual_roughness: 0.24,
        ..default()
    });
    gun_art::emitters(&mut commands, &scene, &cube, &coil);
    let ember = materials.add(StandardMaterial {
        base_color: if scene.energy {
            Color::srgb(0.15, 0.5, 1.0)
        } else {
            Color::srgb(1.0, 0.6, 0.12)
        },
        emissive: if scene.energy {
            LinearRgba::new(3.0, 4.5, 7.0, 1.0)
        } else {
            LinearRgba::new(32.0, 6.4, 0.2, 1.0)
        },
        ..default()
    });
    let rock = materials.add(StandardMaterial {
        base_color: Color::srgb(0.32, 0.29, 0.24),
        perceptual_roughness: 1.0,
        ..default()
    });
    commands.spawn((
        Mesh3d(cube.clone()),
        MeshMaterial3d(ember.clone()),
        Transform::from_xyz(0.0, -1000.0, 0.0).with_scale(Vec3::new(3.0, 1.4, 1.4)),
        Shell,
        NoFrustumCulling,
    ));
    commands.spawn((
        Mesh3d(cube.clone()),
        MeshMaterial3d(ember.clone()),
        Transform::from_xyz(0.0, -1000.0, 0.0),
        MuzzleFlash,
        NoFrustumCulling,
    ));
    commands.insert_resource(moving::buildings::BuildingArt::new(&mut meshes, &mut materials));
    commands.insert_resource(Art {
        cube,
        rock,
        ember,
        coil,
    });
    presentation::daylight(&mut commands, &mut mediums, scene.sim.ground_level() as f32);
    commands.spawn((
        PointLight {
            color: if scene.energy {
                Color::srgb(0.60, 0.78, 1.0)
            } else {
                Color::srgb(1.0, 0.4, 0.08)
            },
            intensity: 0.0,
            range: 240.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(232.0, 34.0, 336.0),
        BlastLight,
    ));
    let camera = commands
        .spawn((
            Camera3d::default(),
            GasCamera,
            Msaa::Off,
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                    viewport_height: 160.0,
                },
                near: 1.0,
                far: 1200.0,
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_xyz(48.0, 240.0, 593.0)
                .looking_at(Vec3::new(207.0, 34.0, 336.0), Vec3::Y),
        ))
        .id();
    presentation::camera(&mut commands, camera, 366.0);
    if profile.output.is_some() {
        // Isolate cubemap resolution in a paired profile of the same build.
        let mut size = look::scene().sky_ibl_size;
        if std::env::var("RTS_VOX_PROFILE_IBL").as_deref() == Ok("128") {
            size = 128;
            commands.entity(camera).insert(bevy::light::AtmosphereEnvironmentMapLight {
                intensity: look::scene().sky_ibl,
                size: UVec2::splat(size),
                ..default()
            });
        }
        println!("PROFILE sky_ibl_size={size}");
    }
    // One live-range grade for both weapons. Changing the projectile must not
    // silently replace the established camera stack with default grading.
    commands
        .entity(camera)
        .insert((
            bevy::core_pipeline::tonemapping::Tonemapping::AgX,
            presentation::grading(look::range_grade()),
            render::occlusion::Occlusion {
                radius: 5.5,
                strength: 0.65,
                bias: 0.06,
                power: 1.45,
            },
        ))
        .remove::<bevy::post_process::dof::DepthOfField>();
}

/// Rebuild only after authoritative geometry changes, including its exposed cuts.
// Explicit ECS inputs and disjoint filters describe the visual update borrows.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn emit_battle_impacts_to_gas(sim: &BlastRange, gas: &mut GasInput) {
    let charge = fire::charge_this_tick(sim);
    let ordnance = sim.battle.impacts.iter()
        .filter(|i| i.weapon.bursts())
        .map(|i| (i, sim.battle.config(i.weapon)));
    for (impact, c) in ordnance.chain(charge.as_ref().map(|(i, c)| (i, c))) {
        if impact.weapon != sim_core::blast::battle::Weapon::Nuclear
            && fire::submerged_contact(sim, Vec3::from(impact.from.map(|v|v as f32)), Vec3::from(impact.at.map(|v|v as f32))) {
            continue;
        }
        let mut params = gas.params;
        params.origin.w = c.gas_cell_units as f32;
        params.control.z = 1.0;
        params.control.y = 0.0;
        params.weapon.x = match impact.weapon {
            sim_core::blast::battle::Weapon::Energy => 1.0,
            sim_core::blast::battle::Weapon::Annihilation => 2.0,
            _ => 0.0,
        };
        params.chemistry = Vec4::new(
            c.reaction_milli as f32 / 1000.0,
            c.cooling_milli as f32 / 1000.0,
            c.buoyancy_milli as f32 / 1000.0,
            c.gas_temperature_k as f32 / 1000.0,
        );
        params.charge = Vec4::new(
            c.gas_fuel_milli as f32 / 1000.0,
            c.gas_pressure_milli as f32 / 1000.0,
            c.gas_display_mm as f32 / voxel::unit::WORLD_MM as f32,
            0.0,
        );
        params.energy = Vec3::from(impact.at.map(|v| v as f32)).extend(0.0);
        params.beam = Vec4::ZERO;
        params.source = gas
            .surface_source_for(
                Vec3::from(impact.at.map(|v| v as f32)),
                Vec3::from(std::array::from_fn::<_, 3, _>(|a| {
                    (impact.from[a] - impact.at[a]) as f32
                })),
                c.gas_cell_units,
            )
            .extend(c.gas_source_radius as f32);
        gas.atmosphere
            .emit_at(params, render::gas::gas_clock(sim.tick));
    }
}

fn emit_vapors_and_advance_gas(sim: &BlastRange, gas: &mut GasInput) -> f32 {
    let vapors = &sim.water.vapor_events;
    if !vapors.is_empty() {
        let cap = sim.water.tuning.units_per_voxel.max(1) as f32;
        let pick = (sim.tick as usize) % vapors.len();
        let (p, units) = vapors[pick];
        let mut params = gas.params;
        params.control.z = 0.85;
        params.weapon.x = -1.0;
        params.weapon.z = 0.0;
        params.chemistry = Vec4::new(0.0, 1.35, 22.0, 0.48);
        params.charge = Vec4::new(0.0, 0.12, gas.params.charge.z * 0.65, 1.0);
        let radius = (2.4 + (units as f32 / cap).sqrt() * 2.2).clamp(2.4, 5.5);
        params.source = gas
            .surface_source(Vec3::from(p.map(|v| v as f32)), Vec3::Y)
            .extend(radius);
        gas.atmosphere
            .emit_at(params, render::gas::gas_clock(sim.tick));
    }
    gas.advance(render::gas::gas_clock(sim.tick));
    let charge_start = sim.fire_tick.saturating_sub(sim.config.charge_ticks);
    let charging = if sim.tick <= sim.fire_tick {
        (sim.tick.saturating_sub(charge_start) as f32 / sim.config.charge_ticks.max(1) as f32)
            .clamp(0.0, 1.0)
    } else {
        0.0
    };
    gas.params.weapon.y = sim.tick as f32 / sim_core::TICKS_PER_SECOND as f32;
    gas.params.beam.w = charging;
    gas.params.energy.w = 0.0;
    if let Some(v) = sim.shell {
        gas.params.energy = Vec4::new(
            v[0].raw() as f32 / 4294967296.0,
            v[1].raw() as f32 / 4294967296.0,
            v[2].raw() as f32 / 4294967296.0,
            2.8,
        );
    } else if let Some(at) = sim.impact {
        gas.params.energy = Vec4::new(at[0] as f32, at[1] as f32, at[2] as f32, 0.0);
    }
    charging
}

fn emit_standalone_impact_and_fire_gas(
    sim: &BlastRange,
    before_impact: (Option<[i32; 3]>, u32),
    previous_shell: Option<Vec3>,
    flame_cursor: &mut usize,
    gas: &mut GasInput,
    runtime_log: Option<&mut RuntimeLog>,
) {
    // Placed charges already used their own gas profile in the battle loop.
    // They can precede both the snapshot and the client's before-step sample.
    let placed = fire::charge_this_tick(sim).is_some();
    if placed || (sim.impact, sim.impact_tick) != before_impact {
        if let Some(at) = sim.impact {
            // Solid shot contacts use their own bounded spark/spall layer.
            // An empty cold gas field still adds explosion lighting/soot,
            // so do not deposit one for a non-explosive projectile.
            let point = Vec3::from(at.map(|v| v as f32));
            if !placed && sim.config.delivery != Delivery::Kinetic &&
                !fire::submerged_contact(sim,previous_shell.unwrap_or(point),point) {
                gas.params.control.z = 1.0;
                let outward = previous_shell.map_or(Vec3::Y, |p| p - point);
                gas.params.source = gas
                    .surface_source(point, outward)
                    .extend(sim.config.gas_source_radius as f32);
                let params = gas.params;
                gas.atmosphere
                    .emit_at(params, render::gas::gas_clock(sim.impact_tick));
            }
            if let Some(log) = runtime_log {
                log.0.emit(status_log::Status::Impact {
                    tick: sim.impact_tick,
                    at,
                });
            }
        }
    }
    if sim.impact.is_some() {
        gas.params.control.y = render::gas::gas_clock(sim.tick - sim.impact_tick) as f32;
    }
    // Fire is decided by the authoritative heat (ADR-277); the image
    // follows it. One small plume a tick where a voxel lights, and one
    // where a voxel keeps burning, walking the fire voxel by voxel so
    // a tree alight shows a flame and not a single puff (P-22). The
    // flame's own chemistry is hotter and its plume smaller than the
    // weapon's, so every flame shares one region of gas.
    if let Some(p) = sim.heat.ignited.first() {
        let mut params = gas.params;
        params.control.z = 1.0;
        params.weapon.x = 0.0;
        params.chemistry.w = 2.7;
        params.charge.x = 0.6;
        params.charge.y = 0.06;
        params.charge.w = 1.0; // Continuous surface fire, not an impact flash.
        params.source = gas
            .surface_source(Vec3::from(p.map(|v| v as f32)), Vec3::Y)
            .extend(3.0);
        gas.atmosphere
            .emit_at(params, render::gas::gas_clock(sim.tick));
    }
    let alight = sim.heat.burning();
    if alight > 0 {
        *flame_cursor = (*flame_cursor + 1) % alight;
        if let Some(p) = sim.heat.burning_cells().nth(*flame_cursor) {
            let mut params = gas.params;
            params.control.z = 1.0;
            params.weapon.x = 0.0;
            // Hot, little pressure and half the fuel: a flame, not a burst.
            params.chemistry.w = (params.chemistry.w * 1.8).max(2.2);
            params.charge = Vec4::new(
                gas.params.charge.x * 0.5,
                gas.params.charge.y * 0.2,
                gas.params.charge.z * 0.5,
                1.0,
            );
            params.source = gas
                .surface_source(Vec3::from(p.map(|v| v as f32)), Vec3::Y)
                .extend(FLAME_RADIUS);
            gas.atmosphere
                .emit_at(params, render::gas::gas_clock(sim.tick));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn drain_inflight_full(
    w: &mut sim_worker::SimWorkerClient,
    scene: &mut Scene,
    gas: &mut GasInput,
    visual: &mut moving::Visual,
    fire_fx: &mut fire::Effects,
    profile: Option<&mut profile::Profile>,
    streaming: &mut streaming::Streaming,
    runtime_log: Option<&mut RuntimeLog>,
) {
    drain_inflight_full_inner(
        w,
        scene,
        gas,
        visual,
        fire_fx,
        profile,
        None,
        streaming,
        runtime_log,
    );
}

#[allow(clippy::too_many_arguments)]
fn drain_inflight_full_inner(
    w: &mut sim_worker::SimWorkerClient,
    scene: &mut Scene,
    gas: &mut GasInput,
    visual: &mut moving::Visual,
    fire_fx: &mut fire::Effects,
    profile: Option<&mut profile::Profile>,
    deferred_profile: Option<&mut Vec<(std::time::Duration, Option<profile::CoreTick>)>>,
    streaming: &mut streaming::Streaming,
    mut runtime_log: Option<&mut RuntimeLog>,
) {
    let gen = scene.generation;
    let mut prev_shell = scene.previous_shell;
    let mut flame_cursor = scene.flame;
    let mut step_before_impact = (None, 0u32);
    let drained = w.drain_inflight_with_deferred_profile(
        &mut scene.sim,
        Some(gas),
        profile,
        deferred_profile,
        Some((streaming, gen)),
        |phase, sim, mut gas_opt| match phase {
            sim_worker::DrainedStepPhase::BeforeAdvanced => {
                step_before_impact = (sim.impact, sim.impact_tick);
                prev_shell = sim
                    .shell
                    .map(|v| Vec3::from(v.map(|f| f.raw() as f32 / 4294967296.0)));
                if sim.tick == sim.fire_tick {
                    prev_shell = Some(muzzle_vec(sim));
                }
                if let Some(g) = gas_opt {
                    moving::before(sim, visual, &g.window);
                    fire_fx.capture_tree_felling(sim, g);
                }
                fire_fx.before(sim);
            }
            sim_worker::DrainedStepPhase::AfterApply { advanced } => {
                if advanced {
                    if let Some(g) = &mut gas_opt {
                        emit_battle_impacts_to_gas(sim, g);
                        g.ground_detail.observe_sim(sim, gen);
                    }
                    fire_fx.capture(sim);
                }
                if let Some(g) = gas_opt {
                    fire_fx.capture_tree_felling(sim, g);
                }
            }
            sim_worker::DrainedStepPhase::AfterTerrain { advanced } => {
                if advanced {
                    if let Some(g) = gas_opt {
                        moving::occupancy(sim, g, visual);
                        emit_standalone_impact_and_fire_gas(
                            sim,
                            step_before_impact,
                            prev_shell,
                            &mut flame_cursor,
                            g,
                            runtime_log.as_deref_mut(),
                        );
                        emit_vapors_and_advance_gas(sim, g);
                    }
                }
            }
        },
    );
    if drained > 0 {
        if scene.realtime {
            scene.acc =
                (scene.acc - drained as f32 / sim_core::TICKS_PER_SECOND as f32).max(0.0);
        }
        scene.frame += drained;
        scene.previous_shell = prev_shell;
        scene.flame = flame_cursor;
    }
    fire_fx.capture_tree_felling(&mut scene.sim, gas);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn drain_and_reset_world_with_worker(
    scene: &mut Scene,
    config: ExplosionConfig,
    layout: Option<RangeLayout>,
    validator: &sim_core::blast::placement::Validator,
    mut sim_worker: Option<&mut sim_worker::SimWorkerClient>,
    gas: &mut GasInput,
    visual: &mut moving::Visual,
    fire_fx: &mut fire::Effects,
    profile: &mut profile::Profile,
    streaming: &mut streaming::Streaming,
    runtime_log: Option<&mut RuntimeLog>,
) -> Result<bool, String> {
    let mut deferred_profile_steps = Vec::new();
    if let Some(w) = sim_worker.as_deref_mut() {
        if !w.is_exclusive() {
            drain_inflight_full_inner(
                w,
                scene,
                gas,
                visual,
                fire_fx,
                None,
                Some(&mut deferred_profile_steps),
                streaming,
                runtime_log,
            );
        }
    }
    let keep_terrain = layout.as_ref().is_some_and(|l| {
        !streaming.loading()
            && scene.sim.same_authored_terrain(l)
            && scene.sim.world.touched_chunks() == 0
            && scene.sim.surface_work.is_empty()
    });
    let res = scene.reset_world_with_worker(
        config,
        layout,
        validator,
        sim_worker,
        Some(gas),
        None,
        Some(streaming),
    );
    if res.is_ok() {
        // Discarded pre-reset ticks never enter `profile` (`simulation_ticks`, `core_rows`,
        // or the stall `Trigger`), preventing post-reset generation/frame-row mismatches.
        Ok(keep_terrain)
    } else {
        for (dur, core_tick) in deferred_profile_steps {
            profile.record_worker_step(dur, core_tick);
        }
        res.map(|()| false)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_exclusive_mode(
    sim_worker: Option<&mut sim_worker::SimWorkerClient>,
    exclusive_needed: bool,
    scene: &mut Scene,
    gas: &mut GasInput,
    visual: &mut moving::Visual,
    fire_fx: &mut fire::Effects,
    profile: &mut profile::Profile,
    streaming: &mut streaming::Streaming,
    runtime_log: Option<&mut RuntimeLog>,
) {
    if let Some(w) = sim_worker {
        if exclusive_needed && !w.is_exclusive() {
            enter_exclusive_full(
                w,
                scene,
                gas,
                visual,
                fire_fx,
                profile,
                streaming,
                runtime_log,
            );
        } else if !exclusive_needed && w.is_exclusive() {
            w.leave_exclusive(scene);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn enter_exclusive_full(
    w: &mut sim_worker::SimWorkerClient,
    scene: &mut Scene,
    gas: &mut GasInput,
    visual: &mut moving::Visual,
    fire_fx: &mut fire::Effects,
    profile: &mut profile::Profile,
    streaming: &mut streaming::Streaming,
    mut runtime_log: Option<&mut RuntimeLog>,
) {
    let gas_ready = gas.ready.load(Ordering::Relaxed);
    let gen = scene.generation;
    let mut prev_shell = scene.previous_shell;
    let mut flame_cursor = scene.flame;
    let mut step_before_impact = (None, 0u32);
    let drained = w.enter_exclusive_with_hooks(
        scene,
        Some(gas),
        Some(profile),
        Some(streaming),
        |phase, sim, mut gas_opt| match phase {
            sim_worker::DrainedStepPhase::BeforeAdvanced => {
                step_before_impact = (sim.impact, sim.impact_tick);
                prev_shell = sim
                    .shell
                    .map(|v| Vec3::from(v.map(|f| f.raw() as f32 / 4294967296.0)));
                if sim.tick == sim.fire_tick {
                    prev_shell = Some(muzzle_vec(sim));
                }
                if gas_ready {
                    if let Some(g) = gas_opt {
                        moving::before(sim, visual, &g.window);
                        fire_fx.capture_tree_felling(sim, g);
                    }
                    fire_fx.before(sim);
                }
            }
            sim_worker::DrainedStepPhase::AfterApply { advanced } => {
                if advanced && gas_ready {
                    if let Some(g) = &mut gas_opt {
                        emit_battle_impacts_to_gas(sim, g);
                        g.ground_detail.observe_sim(sim, gen);
                    }
                    fire_fx.capture(sim);
                }
                if gas_ready {
                    if let Some(g) = gas_opt {
                        fire_fx.capture_tree_felling(sim, g);
                    }
                }
            }
            sim_worker::DrainedStepPhase::AfterTerrain { advanced } => {
                if advanced && gas_ready {
                    if let Some(g) = gas_opt {
                        moving::occupancy(sim, g, visual);
                        emit_standalone_impact_and_fire_gas(
                            sim,
                            step_before_impact,
                            prev_shell,
                            &mut flame_cursor,
                            g,
                            runtime_log.as_deref_mut(),
                        );
                        emit_vapors_and_advance_gas(sim, g);
                    }
                }
            }
        },
    );
    if drained > 0 {
        scene.previous_shell = prev_shell;
        scene.flame = flame_cursor;
    }
    if gas_ready {
        fire_fx.capture_tree_felling(&mut scene.sim, gas);
    }
}

#[allow(clippy::too_many_arguments)]
fn drain_worker_outbox_full(
    w: &mut sim_worker::SimWorkerClient,
    scene: &mut Scene,
    gas: &mut GasInput,
    visual: &mut moving::Visual,
    fire_fx: &mut fire::Effects,
    profile: &mut profile::Profile,
    streaming: &mut streaming::Streaming,
    mut runtime_log: Option<&mut RuntimeLog>,
    drain_idle_lookahead: bool,
) {
    let gen = scene.generation;
    let mut prev_shell = scene.previous_shell;
    let mut flame_cursor = scene.flame;
    let mut step_before_impact = (None, 0u32);
    let drained = w.drain_paused_outbox_with_hooks(
        &mut scene.sim,
        Some(gas),
        Some(profile),
        Some((streaming, gen)),
        drain_idle_lookahead,
        |phase, sim, mut gas_opt| match phase {
            sim_worker::DrainedStepPhase::BeforeAdvanced => {
                step_before_impact = (sim.impact, sim.impact_tick);
                prev_shell = sim
                    .shell
                    .map(|v| Vec3::from(v.map(|f| f.raw() as f32 / 4294967296.0)));
                if sim.tick == sim.fire_tick {
                    prev_shell = Some(muzzle_vec(sim));
                }
                if let Some(g) = gas_opt {
                    moving::before(sim, visual, &g.window);
                    fire_fx.capture_tree_felling(sim, g);
                }
                fire_fx.before(sim);
            }
            sim_worker::DrainedStepPhase::AfterApply { advanced } => {
                if advanced {
                    if let Some(g) = &mut gas_opt {
                        emit_battle_impacts_to_gas(sim, g);
                        g.ground_detail.observe_sim(sim, gen);
                    }
                    fire_fx.capture(sim);
                }
                if let Some(g) = gas_opt {
                    fire_fx.capture_tree_felling(sim, g);
                }
            }
            sim_worker::DrainedStepPhase::AfterTerrain { advanced } => {
                if advanced {
                    if let Some(g) = gas_opt {
                        moving::occupancy(sim, g, visual);
                        emit_standalone_impact_and_fire_gas(
                            sim,
                            step_before_impact,
                            prev_shell,
                            &mut flame_cursor,
                            g,
                            runtime_log.as_deref_mut(),
                        );
                        emit_vapors_and_advance_gas(sim, g);
                    }
                }
            }
        },
    );
    if drained > 0 {
        if scene.realtime {
            scene.acc =
                (scene.acc - drained as f32 / sim_core::TICKS_PER_SECOND as f32).max(0.0);
        }
        scene.frame += drained;
        scene.previous_shell = prev_shell;
        scene.flame = flame_cursor;
    }
}

// Catalogue images and newly streamed meshes can take several renders to
// settle after a side change. Never leave a numbered step behind while
// capture() is still waiting. Realtime already excludes --capture.
fn awaiting_movie_frame(all_frames: bool, frame: u32, last_capture: u32) -> bool {
    all_frames && frame > last_capture
}

fn advance(
    mut commands: Commands,
    mut scene: ResMut<Scene>,
    mut workshop: ResMut<Workshop>,
    mut visual: ResMut<moving::Visual>,
    mut panel: ResMut<panel::Panel>,
    (
        recording,
        pilot,
        mut profile,
        mut fire_fx,
        mut streaming,
        mut runtime_log,
        _main_thread,
        mut laboratory,
        mut sim_worker,
        rail_planner,
    ): (
        Res<Recording>,
        Res<pilot::Pilot>,
        ResMut<profile::Profile>,
        ResMut<fire::Effects>,
        ResMut<streaming::Streaming>,
        ResMut<RuntimeLog>,
        // Keep the synchronous tick coordinator out of the shared compute
        // executor used by pipelined render preparation. Physics/navigation
        // still fan out into their own persistent pools before ordered join.
        bevy::ecs::system::NonSendMarker,
        Option<ResMut<laboratory::Laboratory>>,
        Option<ResMut<sim_worker::SimWorkerClient>>,
        Option<Res<rail::RailPlanner>>,
    ),
    mut gas: ResMut<GasInput>,
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time<Real>>,
    art: Res<Art>,
    mut gun: Query<(&Gun, &mut Transform), (Without<Shell>, Without<Ejecta>, Without<BlastLight>)>,
    mut shell: Query<
        &mut Transform,
        (
            With<Shell>,
            Without<Gun>,
            Without<Ejecta>,
            Without<BlastLight>,
        ),
    >,
    mut light: Query<
        (&mut PointLight, &mut Transform),
        (
            With<BlastLight>,
            Without<Gun>,
            Without<Shell>,
            Without<Ejecta>,
        ),
    >,
    mut debris: Query<
        (Entity, &mut Transform, &mut Ejecta),
        (Without<Shell>, Without<Gun>, Without<BlastLight>),
    >,
    mut flash: Query<
        &mut Transform,
        (
            With<MuzzleFlash>,
            Without<Gun>,
            Without<Shell>,
            Without<Ejecta>,
            Without<BlastLight>,
        ),
    >,
    mut exit: MessageWriter<AppExit>,
) {
    gas.begin_frame();
    let rail_planning = rail_planner.as_ref().is_some_and(|r| r.active);
    let lab_active = laboratory.as_ref().is_some_and(|l| l.active());
    let gas_ready = gas.ready.load(Ordering::Relaxed);
    let ui_scene_request = if gas_ready {
        let req = panel.scene_request.take();
        if workshop.pending.is_some() {
            None
        } else {
            req
        }
    } else {
        None
    };
    let input_ctx = session_input::Context {
        battle_mode: scene.sim.battle_mode(),
        pilot_active: pilot.active(),
        pilot_consumed_escape: pilot.consumed_escape,
        workshop_editing: workshop.editing,
        rail_planning,
        lab_active,
        has_layout_file: scene.layout_file.is_some(),
        has_selection: workshop.controlled.is_some() || !workshop.selected_units.is_empty(),
        ui_scene_request,
    };
    let shortcuts = session_input::evaluate(&keys, input_ctx, gas_ready);
    if shortcuts.quit_requested {
        exit.write(AppExit::Success);
        return;
    }
    if !gas_ready {
        if shortcuts.escape == session_input::EscapeEffect::ExitApp {
            exit.write(AppExit::Success);
        }
        return;
    }
    let exclusive_needed = laboratory
        .as_ref()
        .is_some_and(|l| l.active() || laboratory::replay_playing(l))
        || pilot.active()
        || panel.needs_exclusive_sim();
    match shortcuts.escape {
        session_input::EscapeEffect::None => {}
        session_input::EscapeEffect::ExitApp => {
            exit.write(AppExit::Success);
        }
        session_input::EscapeEffect::ClearSelection => {
            workshop.controlled = None;
            workshop.selected_units.clear();
            workshop.selected = None;
        }
        session_input::EscapeEffect::TogglePause => {
            scene.paused = !scene.paused;
            scene.notice = if scene.paused {
                "Пауза (Esc — продолжить, Ctrl+Q — выход)".into()
            } else {
                String::new()
            };
        }
    }
    if !pilot.active()
        && !lab_active
        && !workshop.editing
        && !rail_planning
        && keys.just_pressed(KeyCode::KeyF)
        && scene.sim.refire()
    {
        scene.paused = false;
        scene.notice.clear();
        println!(
            "REFIRE tick={} fire={}",
            scene.sim.tick, scene.sim.fire_tick
        );
    }
    if shortcuts.toggle_pause {
        scene.paused = !scene.paused;
    }
    if let Some(view) = shortcuts.view_override {
        scene.view = view;
    }
    let (mut energy, mut anni) = (scene.energy, scene.anni);
    if shortcuts.cycle_weapon_tier {
        (energy, anni) = session_input::next_weapon_tier(energy, anni);
    }
    let delivery = session_input::next_delivery(shortcuts, scene.sim.config.delivery);
    let mut power = scene.power;
    let mut changed = shortcuts.reset_scene;
    if shortcuts.cycle_power {
        if let Some(r) = &scene.sim.layout {
            let i = r.power_milli.iter().position(|p| *p == power).unwrap_or(0);
            power = r.power_milli[(i + 1) % r.power_milli.len()];
            changed = true;
        }
    }
    let mut uncovered = if shortcuts.toggle_uncovered {
        !scene.uncovered
    } else {
        scene.uncovered
    };
    let mut kind = if shortcuts.toggle_unit_kind {
        session_input::toggled_unit_kind(scene.unit_override)
    } else {
        scene.unit_override
    };
    if changed
        || workshop.pending.is_some()
        || (scene.repeat
            && !scene.paused
            && scene.sim.tick >= scene.finish
            && scene.out.is_none()
            && !laboratory.as_ref().is_some_and(|lab| laboratory::replay_playing(lab)))
    {
        if scene.generation == u64::MAX {
            sync_exclusive_mode(
                sim_worker.as_deref_mut(),
                exclusive_needed,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut profile,
                &mut streaming,
                Some(&mut runtime_log),
            );
            scene.notice = "Исчерпан счётчик поколений сцены".into();
            return;
        }
        let reloaded = if shortcuts.reload_from_disk {
            match scene.layout_file.as_ref().map(LayoutSource::read).transpose() {
                Ok(r) => r,
                Err(e) => {
                    sync_exclusive_mode(
                        sim_worker.as_deref_mut(),
                        exclusive_needed,
                        &mut scene,
                        &mut gas,
                        &mut visual,
                        &mut fire_fx,
                        &mut profile,
                        &mut streaming,
                        Some(&mut runtime_log),
                    );
                    scene.notice = e;
                    return;
                }
            }
        } else {
            workshop.layout.clone()
        };
        let authored = workshop.pending.clone();
        if authored.is_some() || workshop.editing {
            uncovered = false;
            kind = None;
        }
        // Drain any in-flight worker steps with full presentation BEFORE testing
        // `keep_terrain` or attempting the reset: if validation rejects the layout,
        // the continuing scene retains `scene.frame`, `scene.acc`, shell/flame
        // tracking, gas deposits, and `RuntimeLog` events for completed lookahead
        // ticks; if the reset succeeds, `drain_and_reset_world_with_worker` rolls
        // back pre-reset `profile` frame step counters before the new generation runs.
        let (reset_cfg, reset_layout) = if let Some((config, layout)) = authored.filter(|_| !changed) {
            (config, Some(layout))
        } else if let Some(mut layout) = reloaded.clone() {
            if uncovered {
                layout.blocks.clear();
            }
            if let Some(kind) = kind {
                for u in &mut layout.units {
                    u.kind = kind;
                }
            }
            (weapon_config(energy, anni, power, delivery), Some(layout))
        } else {
            (weapon_config(energy, anni, power, delivery), None)
        };
        let next = drain_and_reset_world_with_worker(
            &mut scene,
            reset_cfg,
            reset_layout,
            &workshop.validator,
            sim_worker.as_deref_mut(),
            &mut gas,
            &mut visual,
            &mut fire_fx,
            &mut profile,
            &mut streaming,
            Some(&mut runtime_log),
        );
        let Ok(keep_terrain) = next else {
            let _ = workshop.pending.take();
            sync_exclusive_mode(
                sim_worker.as_deref_mut(),
                exclusive_needed,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut profile,
                &mut streaming,
                Some(&mut runtime_log),
            );
            scene.notice = format!("Раскладка отклонена: {}", next.err().unwrap());
            eprintln!("{}", scene.notice);
            return;
        };
        let _ = workshop.pending.take();
        profile.configure_workers(&mut scene.sim);
        if let Some(w) = sim_worker.as_deref_mut() {
            w.configure_workers(profile.physics_workers, profile.navigation_workers);
        }
        scene.notice.clear();
        if shortcuts.reload_from_disk {
            *workshop = Workshop::new(reloaded, workshop.editing);
        }
        fire_fx.clear();
        if panel.drive {
            scene.sim.control();
        }
        if let Some(w) = sim_worker.as_deref_mut() {
            let gen = scene.generation;
            w.drain_paused_outbox_observing(
                &mut scene.sim,
                Some(&mut gas),
                Some(&mut profile),
                Some((&mut streaming, gen)),
            );
        }
        sync_exclusive_mode(
            sim_worker.as_deref_mut(),
            exclusive_needed,
            &mut scene,
            &mut gas,
            &mut visual,
            &mut fire_fx,
            &mut profile,
            &mut streaming,
            Some(&mut runtime_log),
        );
        moving::reset(&mut visual);
        scene.energy = energy;
        scene.anni = anni;
        scene.power = power;
        scene.uncovered = uncovered;
        scene.unit_override = kind;
        scene.frame = 0;
        scene.wait = 0;
        scene.acc = 0.0;
        scene.paused = workshop.editing;
        scene.previous_shell = None;
        scene.live_elapsed = 0.0;
        scene.last_capture = 0;
        scene.skip_delta = true;
        gas.params.control.z = 0.0;
        gas.atmosphere.clear();
        configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
        gas.ground_detail.observe_sim(&scene.sim, scene.generation);
        if keep_terrain && !streaming.loading() {
            moving::occupancy(&scene.sim, &mut gas, &mut visual);
        } else {
            gas.invalidate_terrain();
            streaming.invalidate();
        }
        let rotation = gun_rotation(&scene.sim);
        let pivot = Vec3::from(GUN.map(|v| v as f32));
        for (g, mut tr) in &mut gun {
            *tr = g.base;
            tr.translation = pivot + rotation * (g.base.translation - pivot);
            tr.rotation = rotation * g.base.rotation;
        }
        for mut tr in &mut shell {
            tr.translation = Vec3::new(0.0, -1000.0, 0.0);
        }
        for mut tr in &mut flash {
            tr.translation = Vec3::new(0.0, -1000.0, 0.0);
        }
        for (e, _, _) in &debris {
            commands.entity(e).despawn();
        }
        return;
    }
    sync_exclusive_mode(
        sim_worker.as_deref_mut(),
        exclusive_needed,
        &mut scene,
        &mut gas,
        &mut visual,
        &mut fire_fx,
        &mut profile,
        &mut streaming,
        Some(&mut runtime_log),
    );
    if streaming.loading()
        || (scene.out.is_some() && gas.params.distant.z > 0.0 && gas.params.distant.w < 0.5)
    {
        if !scene.skip_delta {
            scene.skip_delta = true;
        }
        if let Some(w) = sim_worker.as_deref_mut() {
            drain_worker_outbox_full(
                w,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut profile,
                &mut streaming,
                Some(&mut runtime_log),
                false,
            );
        }
        fire_fx.capture_tree_felling(&mut scene.sim, &gas);
        return;
    }
    if !recording.running() || !profile.running() {
        if scene.skip_delta {
            scene.skip_delta = false;
        }
        if let Some(w) = sim_worker.as_deref_mut() {
            drain_worker_outbox_full(
                w,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut profile,
                &mut streaming,
                Some(&mut runtime_log),
                false,
            );
        }
        fire_fx.capture_tree_felling(&mut scene.sim, &gas);
        return;
    }
    let single_step = laboratory
        .as_ref()
        .is_some_and(|l| l.active() && l.step_requested);
    if scene.out.is_some()
        && (scene.frame >= scene.finish
            || (!scene.paused && awaiting_movie_frame(scene.all_frames, scene.frame, scene.last_capture)))
    {
        if let Some(w) = sim_worker.as_deref_mut() {
            drain_worker_outbox_full(
                w,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut profile,
                &mut streaming,
                Some(&mut runtime_log),
                false,
            );
        }
        fire_fx.capture_tree_felling(&mut scene.sim, &gas);
        return;
    }
    if scene.paused && !single_step {
        if let Some(w) = sim_worker.as_deref_mut() {
            drain_worker_outbox_full(
                w,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut profile,
                &mut streaming,
                Some(&mut runtime_log),
                false,
            );
        }
        fire_fx.prime_paused_fuel(&scene.sim);
        gas.ground_detail.observe_sim(&scene.sim, scene.generation);
        fire_fx.capture_tree_felling(&mut scene.sim, &gas);
        return;
    }
    if scene.skip_delta && !single_step {
        scene.skip_delta = false;
        if let Some(w) = sim_worker.as_deref_mut() {
            drain_worker_outbox_full(
                w,
                &mut scene,
                &mut gas,
                &mut visual,
                &mut fire_fx,
                &mut profile,
                &mut streaming,
                Some(&mut runtime_log),
                false,
            );
        }
        fire_fx.capture_tree_felling(&mut scene.sim, &gas);
        return;
    }
    if single_step {
        laboratory.as_mut().unwrap().step_requested = false;
        scene.skip_delta = false;
    }
    let worker_active = sim_worker.as_ref().is_some_and(|w| !w.is_exclusive());
    let lab_scale = laboratory
        .as_ref()
        .filter(|l| l.active())
        .map_or(1.0, |l| l.time_scale());
    let mut raw_next_alpha = 1.0f32;
    let step_alpha = scene.visual_fraction();
    let steps = if single_step {
        1
    } else if scene.realtime {
        // Retain the fractional remainder and run every elapsed fixed tick.
        // At low FPS the old single-step path silently slowed the whole scene.
        let prev_alpha = scene.visual_fraction();
        let dt_scaled = time.delta_secs() * lab_scale;
        scene.acc += dt_scaled;
        let max_debt = render::realtime::MAX_DEBT_TICKS as f32 * lab_scale.max(1.0)
            / sim_core::TICKS_PER_SECOND as f32;
        profile.record_dropped_ticks(
            (scene.acc - max_debt).max(0.0) * sim_core::TICKS_PER_SECOND as f32,
        );
        // Bounded debt (analysis 240, B5): a long overload slows the scene
        // rather than replaying the backlog as a later fast-forward.
        scene.acc = scene.acc.min(max_debt);
        scene.live_elapsed += time.delta_secs();
        let debt_ticks = scene.acc * sim_core::TICKS_PER_SECOND as f32;
        let dt_ticks = dt_scaled * sim_core::TICKS_PER_SECOND as f32;
        let pace = 1.0 + 0.28 * (debt_ticks - 1.0).clamp(0.0, 2.0);
        raw_next_alpha = prev_alpha + dt_ticks * pace;
        if worker_active && !profile.nearing_cutoff(time.elapsed_secs_f64()) {
            let trace = profile.step_trace_mode(scene.generation);
            let max_buf = if debt_ticks >= 0.80 {
                2
            } else {
                1
            };
            sim_worker
                .as_mut()
                .unwrap()
                .ensure_lookahead_bounded(&mut scene.sim, trace, max_buf);
        }
        if debt_ticks + f32::EPSILON * 8.0 < 1.0 {
            let alpha = raw_next_alpha.max(debt_ticks).clamp(0.0, 1.0);
            scene.present_alpha =
                Some((scene.generation, scene.sim.tick, scene.acc.to_bits(), alpha));
            return;
        }
        let max_catchup = if worker_active && lab_scale <= 1.0 {
            1.0
        } else {
            (8.0 * lab_scale.max(1.0)).min(16.0)
        };
        (debt_ticks + f32::EPSILON * 8.0)
            .floor()
            .min(max_catchup) as u32
    } else {
        1
    };
    let steps = laboratory
        .as_ref()
        .map_or(steps, |l| l.limit_steps(scene.sim.tick, steps));
    // A long tick must not be multiplied by an eight-tick catch-up burst.
    // Debt is subtracted only for completed work and stays for later frames.
    let batch_started = std::time::Instant::now();
    let batch_budget = std::time::Duration::from_millis(if lab_scale > 1.0 { 10 } else { 4 });
    let mut completed = 0;
    let mut budget_limited = 0;
    for batch_step in 0..steps {
        if scene.realtime
            && batch_step > 0
            && batch_started.elapsed() >= batch_budget
        {
            budget_limited = steps - batch_step;
            break;
        }
        let mut worker_done = if worker_active {
            if scene.realtime && !single_step {
                let Some(done) = sim_worker.as_mut().unwrap().take_ready_realtime() else {
                    break;
                };
                Some(done)
            } else {
                let trace = profile.step_trace_mode(scene.generation);
                Some(
                    sim_worker
                        .as_mut()
                        .unwrap()
                        .step_blocking(&mut scene.sim, trace),
                )
            }
        } else {
            None
        };
        if let Some(mut done) = worker_done.take() {
            if !done.advanced {
                let patch_start = gas.terrain_dirty.len();
                let unit_start: Vec<_> = scene.sim.units.iter().map(|u| u.removed.len()).collect();
                scene.sim.apply_published_frame(&mut done.frame);
                fire_fx.capture_tree_felling(&mut scene.sim, &gas);
                apply_terrain(&scene.sim, &mut gas, &unit_start);
                streaming.observe(
                    &scene.sim,
                    scene.generation,
                    &gas.terrain_dirty[patch_start..],
                );
                let w = sim_worker.as_mut().unwrap();
                w.recycle_frame(done.frame);
                if scene.realtime && !single_step && !profile.nearing_cutoff(time.elapsed_secs_f64()) {
                    let trace = profile.step_trace_mode(scene.generation);
                    w.ensure_lookahead_bounded(&mut scene.sim, trace, 1);
                }
                break;
            }
            worker_done = Some(done);
        }
        if scene.realtime && !single_step {
            scene.acc = (scene.acc - 1.0 / sim_core::TICKS_PER_SECOND as f32).max(0.0);
        }
        let before = (scene.sim.impact, scene.sim.impact_tick);
        let weapon_before = (scene.sim.config, scene.energy, scene.anni);
        let replaying = laboratory
            .as_ref()
            .is_some_and(|lab| laboratory::replay_playing(lab));
        if let Some(lab) = laboratory.as_mut() {
            if !laboratory::tick_live(lab, &mut scene) {
                break;
            }
        }
        if weapon_before != (scene.sim.config, scene.energy, scene.anni) {
            configure_gas(&scene.sim, scene.energy, scene.anni, &mut gas);
        }
        let unit_start: Vec<_> = scene.sim.units.iter().map(|u| u.removed.len()).collect();
        scene.previous_shell = scene
            .sim
            .shell
            .map(|v| Vec3::from(v.map(|f| f.raw() as f32 / 4294967296.0)));
        if scene.sim.tick == scene.sim.fire_tick {
            scene.previous_shell = Some(muzzle_vec(&scene.sim));
        }
        moving::before(&scene.sim, &mut visual, &gas.window);
        fire_fx.capture_tree_felling(&mut scene.sim, &gas);
        fire_fx.before(&scene.sim);
        if !replaying {
            if panel.demo {
                if scene.sim.tick == 20 {
                    scene.sim.order_move([235, 365]);
                }
                if scene.sim.tick == 220 {
                    scene.sim.order_attack(2);
                }
            }
            pilot.tick(&mut scene);
        }
        let started = std::time::Instant::now();
        let generation = scene.generation;
        let step_us_override = if let Some(mut done) = worker_done {
            let step_us = done.step_duration.as_micros();
            scene.sim.apply_published_frame(&mut done.frame);
            profile.record_worker_step(done.step_duration, done.core_tick);
            let w = sim_worker.as_mut().unwrap();
            w.recycle_frame(done.frame);
            if scene.realtime && !single_step && !profile.nearing_cutoff(time.elapsed_secs_f64()) {
                let trace = profile.step_trace_mode(generation);
                let max_buf = if scene.acc * sim_core::TICKS_PER_SECOND as f32 >= 0.80 {
                    2
                } else {
                    1
                };
                w.ensure_lookahead_bounded(&mut scene.sim, trace, max_buf);
            }
            Some(step_us)
        } else {
            if let Some(w) = sim_worker.as_deref_mut() {
                w.before_exclusive_step(&mut scene.sim, generation);
            }
            profile.step(&mut scene.sim, generation);
            if let Some(w) = sim_worker.as_deref_mut() {
                w.after_exclusive_step(&mut scene.sim, generation);
            }
            profile.record_tick(started.elapsed());
            None
        };
        emit_battle_impacts_to_gas(&scene.sim, &mut gas);
        gas.ground_detail.observe_sim(&scene.sim, scene.generation);
        fire_fx.capture(&scene.sim);
        let us = step_us_override.unwrap_or_else(|| started.elapsed().as_micros());
        let lab_stopped = laboratory
            .as_mut()
            .is_some_and(|lab| laboratory::after_tick(lab, &mut scene, us));
        profile.measure(0, started.elapsed());
        scene.step_us = if scene.frame.is_multiple_of(30) {
            us
        } else {
            scene.step_us.max(us)
        };
        scene.frame += 1;
        // Offline numbered captures finish one step after the last saved
        // image. At this barrier the worker has no speculative tick ahead.
        // Query its authoritative state, never hash the display replica.
        if !scene.realtime
            && scene.all_frames
            && scene.out.is_some()
            && scene.frame.checked_add(1) == Some(scene.finish)
            && std::env::var("RTS_VOX_CAPTURE_VERIFY_STATE").as_deref() == Ok("1")
        {
            let hash = match sim_worker.as_deref_mut() {
                Some(worker) => worker.authoritative_state_hash(&scene.sim),
                None => scene.sim.state_hash(),
            };
            println!("REPLAY_STATE frame={} tick={} hash={hash:016x}", scene.frame, scene.sim.tick);
        }
        fire_fx.capture_tree_felling(&mut scene.sim, &gas);
        let terrain_started = std::time::Instant::now();
        let patch_start = gas.terrain_dirty.len();
        let prepared = if let Some(pool) = bevy::tasks::ComputeTaskPool::try_get()
            .filter(|pool| pool.thread_num() > 1 && scene.sim.units.len() >= 4)
        {
            let sim = &scene.sim;
            let window = gas.window;
            pool.scope(|scope| {
                let visual = &mut *visual;
                let gas = &mut *gas;
                scope.spawn(async move { moving::prepare_occupancy(sim, window, visual) });
                apply_terrain(sim, gas, &unit_start);
            })
            .pop()
        } else {
            apply_terrain(&scene.sim, &mut gas, &unit_start);
            None
        };
        let occupancy_started = std::time::Instant::now();
        if let Some(prepared) = prepared {
            moving::finish_occupancy(&scene.sim, &mut gas, &mut visual, prepared);
        } else {
            moving::occupancy(&scene.sim, &mut gas, &mut visual);
        }
        profile.measure(3, occupancy_started.elapsed());
        let observe_started = profile.camera_tour.then(std::time::Instant::now);
        streaming.observe(
            &scene.sim,
            scene.generation,
            &gas.terrain_dirty[patch_start..],
        );
        if let Some(start) = observe_started {
            profile.measure_camera(0, start.elapsed());
        }
        profile.measure(1, terrain_started.elapsed());
        let scene_ref = &mut *scene;
        emit_standalone_impact_and_fire_gas(
            &scene_ref.sim,
            before,
            scene_ref.previous_shell,
            &mut scene_ref.flame,
            &mut gas,
            Some(&mut runtime_log),
        );
        // Water-quench and laser/blast evaporation emit cool, buoyant steam
        // plumes (`weapon.x = -1.0`) sharing one compatible atmosphere region.
        let gas_started = std::time::Instant::now();
        let charging = emit_vapors_and_advance_gas(&scene.sim, &mut gas);
        profile.measure(2, gas_started.elapsed());
        let age = if scene.sim.impact.is_some() {
            (scene.sim.tick - scene.sim.impact_tick) as f32 / sim_core::TICKS_PER_SECOND as f32
        } else {
            100.0
        };
        for (mut l, mut t) in &mut light {
            l.color = if scene.energy {
                Color::srgb(0.60, 0.78, 1.0)
            } else {
                Color::srgb(1.0, 0.4, 0.08)
            };
            l.intensity = 280_000_000.0 * (-age * 1.8).exp();
            if scene.sim.config.delivery == Delivery::Kinetic {
                l.color = Color::srgb(1.0, 0.82, 0.55);
                l.intensity = 6_000_000.0 * (-age * 28.0).exp();
            }
            if scene.energy {
                l.intensity = if scene.sim.impact.is_some() {
                    150_000_000.0 * (-age * 5.0).exp()
                } else {
                    25_000_000.0
                        * (charging * charging + if scene.sim.shell.is_some() { 1.0 } else { 0.0 })
                };
                t.translation = if scene.sim.shell.is_some() {
                    gas.params.energy.truncate()
                } else {
                    gas.params.beam.truncate()
                };
            }
            if let Some(at) = scene.sim.impact {
                t.translation = Vec3::new(at[0] as f32 - 4.0, at[1] as f32 + 12.0, at[2] as f32);
            }
            // PBR shadow maps do not contain raymarched world geometry. The
            // range composite instead traces the wall before adding this light.
            if scene.sim.layout.is_some() {
                l.intensity = 0.0;
            }
        }
        for mut tr in &mut shell {
            tr.translation = if scene.energy {
                Vec3::new(0.0, -1000.0, 0.0)
            } else {
                scene
                    .sim
                    .shell
                    .map(|p| {
                        Vec3::new(
                            p[0].raw() as f32 / 4294967296.0,
                            p[1].raw() as f32 / 4294967296.0,
                            p[2].raw() as f32 / 4294967296.0,
                        )
                    })
                    .unwrap_or(Vec3::new(0.0, -1000.0, 0.0))
            };
        }
        let recoil_age = (i64::from(scene.sim.tick) - i64::from(scene.sim.fire_tick)) as f32
            / sim_core::TICKS_PER_SECOND as f32;
        let recoil = if (0.0..0.6).contains(&recoil_age) {
            (recoil_age * 14.0).sin() * (-recoil_age * 8.0).exp() * 3.0
        } else {
            0.0
        };
        for mut tr in &mut flash {
            // Battle actors emit their own flashes. The range gun is only a
            // layout anchor here, even when its configured fire tick elapses.
            if !scene.sim.battle_mode() && matches!(
                scene.sim.config.delivery,
                Delivery::Blast | Delivery::Kinetic
            ) && !scene.energy
                && (0.0..0.1).contains(&recoil_age)
            {
                tr.translation =
                    muzzle_vec(&scene.sim) + gun_rotation(&scene.sim) * Vec3::X * (2.0 - recoil);
                tr.rotation = gun_rotation(&scene.sim);
                tr.scale = Vec3::new(5.0, 2.4, 2.4) * (1.0 - recoil_age * 7.0);
            } else {
                tr.translation = Vec3::new(0.0, -1000.0, 0.0);
            }
        }
        let rotation = gun_rotation(&scene.sim);
        let pivot = Vec3::from(GUN.map(|v| v as f32));
        for (g, mut tr) in &mut gun {
            *tr = g.base;
            tr.translation = pivot + rotation * (g.base.translation - pivot - Vec3::X * recoil);
            tr.rotation = rotation * g.base.rotation;
        }
        // Small cosmetic chips are sampled only from actual terrain edits.
        // Larger conserved pieces remain owned by the fragment simulation.
        if let Some(at) = scene.sim.impact.filter(|_| fire::legacy_ejecta(&scene.sim)) {
            let room = EJECTA_CAP.saturating_sub(debris.iter_mut().count());
            let per_tick = if scene.sim.config.material_energy_j == 0 {
                16
            } else {
                8
            };
            let edits = scene.sim.world.edits();
            for e in edits
                .iter()
                .step_by((edits.len() / per_tick).max(1))
                .take(room.min(per_tick))
            {
                if e.mat != 0 {
                    continue;
                }
                let pos = Vec3::new(e.x as f32, e.y as f32 + 1.0, e.z as f32);
                let hash = e.x.wrapping_mul(73856093)
                    ^ e.y.wrapping_mul(19349663)
                    ^ e.z.wrapping_mul(83492791);
                let seed = hash as f32 / u32::MAX as f32;
                let delta =
                    (pos - Vec3::new(at[0] as f32, at[1] as f32, at[2] as f32)).normalize_or_zero();
                let edge = if hash.is_multiple_of(13) {
                    2.4 + seed * 1.8
                } else if hash.is_multiple_of(3) {
                    1.1 + seed * 1.3
                } else {
                    0.35 + seed * 0.8
                };
                let speed = 1.0 / (1.0 + edge * 0.18);
                let v = (delta * (33.0 + seed * 54.0) + Vec3::Y * (27.0 + seed * 35.0)) * speed;
                commands.spawn((
                    Mesh3d(art.cube.clone()),
                    MeshMaterial3d(if hash.is_multiple_of(if scene.energy { 17 } else { 11 }) {
                        art.ember.clone()
                    } else {
                        art.rock.clone()
                    }),
                    Transform::from_translation(pos).with_scale(Vec3::new(
                        edge,
                        edge * (0.65 + seed * 0.5),
                        edge * (0.75 + (1.0 - seed) * 0.5),
                    )),
                    Ejecta {
                        velocity: v,
                        life: 2.4 + edge * 0.55,
                    },
                ));
            }
        }
        for (e, mut t, mut b) in &mut debris {
            b.life -= 1.0 / sim_core::TICKS_PER_SECOND as f32;
            if b.life <= 0.0 {
                commands.entity(e).despawn();
                continue;
            }
            b.velocity.y -= scene.sim.config.gravity as f32 / sim_core::TICKS_PER_SECOND as f32;
            let old = t.translation;
            let new = old + b.velocity / sim_core::TICKS_PER_SECOND as f32;
            let mut hit = false;
            for i in 1..=8 {
                let v = old.lerp(new, i as f32 / 8.0);
                if sim_core::blast::material(&scene.sim.world, [v.x as i32, v.y as i32, v.z as i32])
                    != 0
                {
                    hit = true;
                    break;
                }
            }
            if hit {
                b.velocity *= Vec3::new(0.45, -0.26, 0.45);
                b.life = b.life.min(1.2);
            } else {
                t.translation = new;
                t.rotate_local_x(0.11);
                t.rotate_local_z(0.07);
            }
        }
        if scene.frame.is_multiple_of(30) {
            runtime_log.0.emit(status_log::Status::Progress {
                frame: scene.frame,
                age,
                removed: scene.sim.removed,
                pending: scene.sim.world.queued(),
                bodies: scene.sim.bodies.list.len(),
                tick_us: scene.step_us,
            });
        }
        completed += 1;
        if lab_stopped {
            break;
        }
        if let Some(lab) = laboratory.as_mut() {
            if laboratory::finish_replay_tick(lab, &mut scene) {
                break;
            }
        }
    }
    if single_step {
        scene.present_alpha = Some((
            scene.generation,
            scene.sim.tick,
            scene.acc.to_bits(),
            step_alpha,
        ));
    }
    if scene.realtime && !single_step {
        let alpha = if completed > 0 {
            let debt_after = (scene.acc * sim_core::TICKS_PER_SECOND as f32).max(0.0);
            if debt_after < 1.0 && raw_next_alpha <= 1.05 {
                debt_after.clamp(0.0, 1.0)
            } else {
                (raw_next_alpha - 1.0).clamp(0.0, 0.35)
            }
        } else {
            raw_next_alpha.clamp(0.0, 1.0)
        };
        scene.present_alpha = Some((scene.generation, scene.sim.tick, scene.acc.to_bits(), alpha));
    }
    profile.record_batch(
        batch_started.elapsed(),
        if worker_active {
            budget_limited
        } else {
            steps - completed
        },
    );
}

fn orient_gun(
    scene: Res<Scene>,
    visual: Res<moving::Visual>,
    mut gun: Query<(&Gun, &mut Transform, &mut Visibility, Option<&Emitter>)>,
) {
    let pose = moving::visible(&scene.sim.gun, visual.previous.last(), &scene);
    let pivot = pose.pos;
    let origin = Vec3::from(GUN.map(|v| v as f32));
    // The turret turns about the hull's own up, not the world's (P-28): on
    // a tilted hull a level turret left a gap at the ring.
    let (aim, aim_offset) = moving::visible_gun_frame(&scene, &visual);
    let hull = render::realtime::hull_rotation(pose.up, pose.yaw);
    let segments = moving::gun_segments(&scene, &visual, pose);
    let age = (i64::from(scene.sim.tick) - i64::from(scene.sim.fire_tick)) as f32
        / sim_core::TICKS_PER_SECOND as f32;
    let recoil = if (0.0..0.6).contains(&age) {
        (age * 14.0).sin() * (-age * 8.0).exp() * 3.0
    } else {
        0.0
    };
    for (g, mut tr, mut visible, emitter) in &mut gun {
        let connected = emitter.is_none_or(|e| scene.sim.gun.barrel_connected(e.0));
        *visible =
            if !scene.sim.physical_gun() || (emitter.is_some() && (!scene.energy || !connected)) {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
        if let Some(seg) = g.segment {
            if let Some(local) = segments.get(seg) {
                *tr = *local;
                continue;
            }
        }
        let rotation = if g.turret { aim } else { hull };
        *tr = g.base;
        tr.translation = pivot
            + if g.turret { aim_offset } else { Vec3::ZERO }
            + rotation
                * (g.base.translation - origin - Vec3::X * if g.turret { recoil } else { 0.0 });
        tr.rotation = rotation * g.base.rotation;
    }
}

fn weapon_art(
    scene: Res<Scene>,
    art: Res<Art>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut last: Local<Option<bool>>,
) {
    if *last == Some(scene.energy) {
        return;
    }
    *last = Some(scene.energy);
    if let Some(mut m) = materials.get_mut(&art.ember) {
        m.base_color = if scene.energy {
            Color::srgb(0.15, 0.5, 1.0)
        } else {
            Color::srgb(1.0, 0.6, 0.12)
        };
        m.emissive = if scene.energy {
            LinearRgba::new(3.0, 4.5, 7.0, 1.0)
        } else {
            LinearRgba::new(32.0, 6.4, 0.2, 1.0)
        };
    }
}
#[allow(clippy::too_many_arguments)]
fn animate_energy(
    effects: Res<fire::Effects>,
    scene: Res<Scene>,
    mut waves: Local<render::gas::water_waves::Player>,
    water_study: Option<Res<water_probe::Probe>>,
    mut smoothed_fps: Local<Option<f32>>,
    mut cached_biome: Local<Option<(u64, f32)>>,
    visual: Res<moving::Visual>,
    workshop: Res<Workshop>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut gas: ResMut<GasInput>,
    time: Res<Time<Real>>,
    cameras: Query<(&Transform, &Projection), With<GasCamera>>,
    mut windows: Query<&mut Window>,
) {
    if !gas.ready.load(Ordering::Relaxed) {
        return;
    }
    let prev_fps = smoothed_fps.unwrap_or(scene.fps).max(0.1);
    let fps = 1.0 / ((1.0 / prev_fps) * 0.95 + time.delta_secs().max(0.0001) * 0.05);
    *smoothed_fps = Some(fps);
    let biome_mat = match *cached_biome {
        Some((gen, mat)) if gen == scene.generation => mat,
        _ => {
            let [nx, ny, nz] = scene.sim.size();
            let mut counts = [0u32; 16];
            if nx > 4 && ny > 2 && nz > 4 {
                let step_x = ((nx - 4) / 8).max(1);
                let step_z = ((nz - 4) / 8).max(1);
                for ix in 0..=8 {
                    let x = (2 + ix * step_x).min(nx - 2);
                    for &z in &[2, nz - 2] {
                        for y in (1..ny).rev() {
                            let m = scene.sim.world.material(x, y, z) as usize;
                            if matches!(m, 1 | 6 | 7 | 8) {
                                counts[m] += 1;
                                break;
                            }
                        }
                    }
                }
                for iz in 1..8 {
                    let z = (2 + iz * step_z).min(nz - 2);
                    for &x in &[2, nx - 2] {
                        for y in (1..ny).rev() {
                            let m = scene.sim.world.material(x, y, z) as usize;
                            if matches!(m, 1 | 6 | 7 | 8) {
                                counts[m] += 1;
                                break;
                            }
                        }
                    }
                }
            }
            let best = [1usize, 6, 7, 8]
                .into_iter()
                .max_by_key(|&m| counts[m])
                .filter(|&m| counts[m] > 0)
                .unwrap_or(1) as f32;
            *cached_biome = Some((scene.generation, best));
            best
        }
    };
    gas.params.gi_knobs.w = biome_mat;
    if let Some((tr, proj)) = cameras.iter().next() {
        let focus = match proj {
            Projection::Orthographic(_) => {
                let dir = tr.rotation * -Vec3::Z;
                let plane_y = scene.sim.ground_level() as f32 + 12.0;
                if dir.y.abs() > 0.05 {
                    let t = ((plane_y - tr.translation.y) / dir.y).clamp(0.0, 40_000.0);
                    tr.translation + dir * t
                } else {
                    tr.translation
                }
            }
            _ => tr.translation,
        };
        gas.params.camera = focus.extend(1.0);
    }
    // Interpolation is presentation only; collision and ablation use the fixed simulation clock.
    let fraction = scene.visual_fraction();
    effects.battle_energy(&scene.sim, fraction, &mut gas.params);
    let visual_tick = fire::timeline::ticks(scene.sim.tick, fraction);
    gas.params.weapon.y = visual_tick / sim_core::TICKS_PER_SECOND as f32;
    if let Some(probe) = water_study {
        probe.publish(&scene, &mut gas, &mut waves);
    } else if gas.params.world_quality.w > 0.5 && gas.params.ripples[0].w > 0.0 {
        let now = gas.params.weapon.y;
        gas.water_waves = waves.sample(scene.generation, &scene.sim.water, now, effects.shell_splashes(now));
    } else {
        waves.reset();
        gas.water_waves = default();
    }
    let emitter =
        visible_muzzle(&scene, &visual) + visible_gun_rotation(&scene, &visual) * Vec3::X * 2.0;
    gas.params.beam = emitter.extend(gas.params.beam.w);
    if let (Some(a), Some(b)) = (scene.previous_shell, scene.sim.shell) {
        let next = Vec3::from(b.map(|v| v.raw() as f32 / 4294967296.0));
        gas.params.energy = a.lerp(next, fraction).extend(2.8);
    }
    let lab_scale = lab.as_ref().filter(|l| l.active()).map(|l| l.time_scale_label());
    let title = session_input::format_window_title(session_input::TitleState {
        studio_active: workshop.studio.active,
        lab_active: lab_scale.is_some(),
        lab_scale_label: lab_scale.as_deref(),
        frontier_active: scene.sim.frontier().is_some(),
        battle_mode: scene.sim.battle_mode(),
        editing: workshop.editing,
        paused: scene.paused,
        fps,
        pt_tag: render::gas::path_lighting::window_tag(),
    });
    for mut w in &mut windows {
        w.title.clone_from(&title);
    }
}

fn overview_frame(sim: &BlastRange, aim: Vec3, offset: Vec3, aspect: f32) -> (Vec3, f32) {
    let rotation = Transform::from_translation(offset)
        .looking_at(Vec3::ZERO, Vec3::Y)
        .rotation;
    let right = rotation * Vec3::X;
    let up = rotation * Vec3::Y;
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = Vec2::splat(f32::NEG_INFINITY);
    let mut include = |lo: Vec3, hi: Vec3| {
        for i in 0..8 {
            let p = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            ) - aim;
            let q = Vec2::new(right.dot(p), up.dot(p));
            min = min.min(q);
            max = max.max(q);
        }
    };
    let gun = Vec3::from(sim.gun.at.map(|v| v as f32));
    include(
        gun - Vec3::new(45.0, 2.0, 30.0),
        gun + Vec3::new(45.0, 50.0, 30.0),
    );
    for (i, u) in sim.units.iter().enumerate() {
        let base = sim
            .layout
            .as_ref()
            .and_then(|l| l.units.get(i))
            .map_or(u.at, |d| d.at);
        let size = Vec3::new(
            u.body.vol.nx as f32,
            u.body.vol.ny as f32,
            u.body.vol.nz as f32,
        );
        let lo = Vec3::from(base.map(|v| v as f32)) - Vec3::new(size.x * 0.5, 0.0, size.z * 0.5);
        include(lo, lo + size);
    }
    if let Some(layout) = &sim.layout {
        if let Some(c) = &layout.course {
            include(
                Vec3::new(c.min[0] as f32, layout.ground_level as f32, c.min[1] as f32),
                Vec3::new(
                    c.max[0] as f32,
                    layout.ground_level as f32 + 39.0,
                    c.max[1] as f32,
                ),
            );
        }
        for b in &layout.blocks {
            include(
                Vec3::from(b.min.map(|v| v as f32)),
                Vec3::from(b.max.map(|v| v as f32)),
            );
        }
        let target = Vec3::from(layout.target.map(|v| v as f32));
        include(target, target);
    }
    let aspect = aspect.max(0.1);
    let half = Vec2::new(120.0 * aspect, 120.0) - Vec2::splat(8.0);
    let centre = (min + max) * 0.5;
    let shift = Vec2::new(
        if min.x < -half.x || max.x > half.x {
            centre.x
        } else {
            0.0
        },
        if min.y < -half.y || max.y > half.y {
            centre.y
        } else {
            0.0
        },
    );
    let extent = (min - shift).abs().max((max - shift).abs()) + Vec2::splat(8.0);
    (
        aim + right * shift.x + up * shift.y,
        240.0f32.max(extent.y * 2.0).max(extent.x * 2.0 / aspect),
    )
}

/// Fit only the selected sector, never all objects across a kilometre.
#[cfg(test)]
fn sector_frame(z: &modding::range::RangeZone, offset: Vec3, aspect: f32) -> (Vec3, f32) {
    sector_frame_with_top(z, offset, aspect, 110)
}

fn sector_frame_with_top(
    z: &modding::range::RangeZone,
    offset: Vec3,
    aspect: f32,
    top: i32,
) -> (Vec3, f32) {
    let aim = Vec3::new(
        (z.min[0] + z.max[0]) as f32 * 0.5,
        z.spawn[1] as f32 + 18.0,
        (z.min[1] + z.max[1]) as f32 * 0.5,
    );
    let rotation = Transform::from_translation(offset)
        .looking_at(Vec3::ZERO, Vec3::Y)
        .rotation;
    let mut extent = Vec2::ZERO;
    for x in [z.min[0], z.max[0]] {
        for y in [0, top] {
            for zz in [z.min[1], z.max[1]] {
                let p = Vec3::new(x as f32, y as f32 + (z.spawn[1] - 16) as f32, zz as f32) - aim;
                extent = extent
                    .max(Vec2::new((rotation * Vec3::X).dot(p), (rotation * Vec3::Y).dot(p)).abs());
            }
        }
    }
    (
        aim,
        (extent.y * 2.0).max(extent.x * 2.0 / aspect.max(0.1)) + 24.0,
    )
}

fn fit_map_frame(
    size: [u32; 3],
    ground: i32,
    offset: Vec3,
    aspect: f32,
    drawable: Vec2,
) -> (Vec3, f32) {
    let aim = Vec3::new(
        size[0] as f32 * 0.5,
        ground as f32 + 18.0,
        size[2] as f32 * 0.5,
    );
    let rotation = Transform::from_translation(offset)
        .looking_at(Vec3::ZERO, Vec3::Y)
        .rotation;
    let right = rotation * Vec3::X;
    let up = rotation * Vec3::Y;
    let mut extent = Vec2::ZERO;
    for x in [0.0, size[0] as f32] {
        for y in [0.0, size[1] as f32] {
            for z in [0.0, size[2] as f32] {
                let p = Vec3::new(x, y, z) - aim;
                extent = extent.max(Vec2::new(right.dot(p), up.dot(p)).abs());
            }
        }
    }
    // Top and bottom bars do not consume horizontal space. Fit both
    // projections independently, keeping the logical focus at ground
    // level so a subsequent edge pan or zoom retains its anchor.
    let height = (extent.y * 2.0 + 80.0) / drawable.y.max(0.2);
    let width = (extent.x * 2.0 / aspect.max(0.1) + 80.0) / drawable.x.max(0.2);
    (aim, height.max(width))
}

#[cfg(test)]
fn whole_map_frame(size: [u32; 3], ground: i32, offset: Vec3, aspect: f32) -> (Vec3, f32) {
    fit_map_frame(size, ground, offset, aspect, Vec2::ONE)
}

fn proving_map_offset(zone: usize) -> Vec3 {
    // Stay on the player's side when switching to the overview. Align
    // with the valley so that the oblique projection uses the wide axis.
    let eye_z = if matches!(zone, 0..=2 | 6) { -1110.0 } else { 1110.0 };
    Vec3::new(0.0, 692.0, eye_z)
}

#[cfg(test)]
fn orbit_offset(offset: Vec3, orbit: f32, pitch: f32) -> Vec3 {
    orbit_offset_mode(offset, orbit, pitch, false, false)
}
fn orbit_offset_mode(offset: Vec3, orbit: f32, pitch: f32, editor: bool, battle: bool) -> Vec3 {
    let radius = offset.length();
    let (min, max) = if editor {
        (5.0f32, 85.0f32)
    } else if battle {
        (3.0f32, 85.0f32)
    } else {
        (20.0f32, 80.0f32)
    };
    let angle = (offset.y.atan2(Vec2::new(offset.x, offset.z).length()) + pitch)
        .clamp(min.to_radians(), max.to_radians());
    let horizontal = Quat::from_rotation_y(orbit) * Vec3::new(offset.x, 0.0, offset.z).normalize();
    horizontal * (radius * angle.cos()) + Vec3::Y * (radius * angle.sin())
}

fn window_height_limit(offset: Vec3, aspect: f32, size: [u32; 3]) -> f32 {
    let rotation = Transform::from_translation(offset)
        .looking_at(Vec3::ZERO, Vec3::Y)
        .rotation;
    let right = rotation * Vec3::X;
    let up = rotation * Vec3::Y;
    let forward = rotation * Vec3::NEG_Z;
    let ground_up = up - forward * (up.y / forward.y);
    let extent = right.abs() * aspect + ground_up.abs();
    let dims = [
        size[0].min(TERRAIN_WINDOW[0]),
        size[2].min(TERRAIN_WINDOW[2]),
    ];
    ((dims[0] as f32 - 16.0) / extent.x.max(0.01)).min((dims[1] as f32 - 16.0) / extent.z.max(0.01))
}

/// Keep the battle camera outside the current destructible terrain and unit
/// geometry. The column height is cached by the world; only nearby unit
/// volumes need the more precise voxel test.
fn battle_camera_clearance(sim: &BlastRange, mut eye: Vec3) -> Vec3 {
    let size = sim.size();
    let (x, z) = (eye.x.floor() as i32, eye.z.floor() as i32);
    let mut floor = None::<i32>;
    for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
        let (x, z) = (x + dx, z + dz);
        if x >= 0 && z >= 0 && x < size[0] as i32 && z < size[2] as i32 {
            let top = sim_core::blast::motion::floor(&sim.world, x, z);
            floor = Some(floor.map_or(top, |was| was.max(top)));
        }
    }
    if let Some(floor) = floor { eye.y = eye.y.max(floor as f32 + 3.0); }
    for unit in &sim.units {
        if !unit.status.alive { continue; }
        let (sx, sy, sz) = unit.body.extent_mm();
        let reach = (sx.max(sz) as f32 / voxel::unit::WORLD_MM as f32) * 2.0 + 64.0;
        let pos = Vec3::from(unit.motion.pos.map(|v| v.to_f64_lossy() as f32));
        if (eye.x - pos.x).abs() > reach || (eye.z - pos.z).abs() > reach
            || eye.y < pos.y - reach || eye.y > pos.y + sy as f32 / voxel::unit::WORLD_MM as f32 + reach { continue; }
        if unit.solid([eye.x.floor() as i32, eye.y.floor() as i32, eye.z.floor() as i32]) {
            eye.y = eye.y.max(unit.bounds().1[1] as f32 + 3.0);
        }
    }
    eye
}

fn framing_far(base: f32, eye_offset: Vec3, height: f32, terrain_height: u32) -> f32 {
    // Zoom pulls the eye back even on legacy small layouts. A fixed 1200
    // plane can then clip the terrain and every depth-tested projectile.
    base.max(eye_offset.length() + height + terrain_height as f32)
}

/// Clamp the requested focus, not an offset measured from another view's
/// sector centre. Retain the corrected offset so outward dragging cannot
/// accumulate hidden travel that must be undone before reversing direction.
fn map_pan(base: Vec3, pan: &mut Vec2, size: [u32; 3]) -> Vec3 {
    let origin = Vec2::new(base.x, base.z);
    let focus = (origin + *pan).clamp(Vec2::ZERO, Vec2::new(size[0] as f32, size[2] as f32));
    *pan = focus - origin;
    Vec3::new(focus.x, base.y, focus.y)
}

/// Optional studio close-up, relative to the rendered turret in metres.
#[derive(Resource)]
struct StudioCamera(Option<(Vec3,Vec3)>);

/// Clip against the terrain that can actually enter the picture. Keep
/// the eye, aim, screen scale and pick axes fixed. Old heightfields have
/// no local bounds, so retain their overview distance.
fn survey_clip(
    transform: &Transform,
    projection: &mut Projection,
    survey: Option<&render::ground_survey::GroundSurvey>,
    map_span: u32,
    aspect: f32,
) {
    landscape_clip(transform, projection, survey.and_then(|s| s.exterior), map_span);
    let Some(s) = survey else { return };
    let Projection::Orthographic(ortho) = projection else { return };
    let bevy::camera::ScalingMode::FixedVertical { viewport_height } = ortho.scaling_mode else {
        return;
    };
    let back = transform.rotation * Vec3::Z;
    if back.y <= 0. { return; }
    // Witnesses and orbit views are level. For any camera roll use
    // the enclosing rectangle in the horizon-aligned basis.
    let half = viewport_height * 0.5;
    let level = back.x.hypot(back.z).max(0.000001);
    let a = ((transform.rotation * Vec3::Y).y.abs() / level).min(1.);
    let b = ((transform.rotation * Vec3::X).y.abs() / level).min(1.);
    if let Some(near) = s.terrain_near(
        transform.translation.to_array(), back.to_array(),
        half * (a * aspect + b), half * (a + b * aspect),
    ) {
        ortho.near = near;
    }
}

/// In an orthographic overview the near plane spans the full width of
/// the picture. The downhill edge can lie below an exterior ridge even
/// when the eye clears the playable ground. Extend the depth interval
/// along the ray. Keep the eye, aim, screen scale and pick axes fixed.
fn landscape_clip(
    transform: &Transform,
    projection: &mut Projection,
    exterior: Option<[u16; 2]>,
    map_span: u32,
) {
    let Projection::Orthographic(ortho) = projection else { return };
    let bevy::camera::ScalingMode::FixedVertical { viewport_height } = ortho.scaling_mode else {
        return;
    };
    ortho.near = 1.;
    let Some([low, top]) = exterior else { return };
    let down = (transform.rotation * Vec3::Z).y;
    if down <= 0. || top == 0 || map_span == 0 {
        return;
    }
    let zoom = viewport_height / map_span as f32;
    let t = ((zoom - 0.19) / 0.27).clamp(0., 1.);
    let w = t * t * (3. - 2. * t);
    let half = viewport_height * 0.5 * (transform.rotation * Vec3::Y).y.abs();
    let delta = transform.translation.y - half - f32::from(top) - 16.;
    // Avoid pulling in an entire opposite range when looking along a
    // nearly horizontal ray in the commander view.
    let extension = (1. - delta / down.max(0.25)).clamp(0., 1.65 * viewport_height);
    ortho.near = 1. - w * extension;
    // The top edge of the opposite plane can cut away the range when
    // the eye is pulled back past the default recording distance. Take
    // the downward ray as far as the bottom of the real heightfield. At
    // grazing angles bound its travel by the full exterior diagonal.
    let travel = (transform.translation.y + half - f32::from(low) + 16.)
        / down.max(0.001);
    let extent = 5. * map_span as f32;
    let centre = Vec3::new(0.5 * map_span as f32, f32::from(low), 0.5 * map_span as f32);
    let limit = transform.translation.distance(centre) + extent * std::f32::consts::FRAC_1_SQRT_2;
    ortho.far = ortho.far.max(travel.min(limit));
}

// frontend::sync restores the window after framing. On the first visible
// frame the camera can still report the menu's 32x32 atmosphere target.
fn framing_viewport(
    menu_target: Option<&frontend::MenuTarget>,
    window: Option<&Window>,
    camera: Option<Vec2>,
) -> Vec2 {
    let size = if menu_target.is_some_and(|target| target.original.is_some()) {
        window.map(|w| Vec2::new(w.width(), w.height()))
    } else {
        camera
    };
    size.unwrap_or(Vec2::new(1600.0, 900.0))
}

#[allow(clippy::too_many_arguments)]
fn framing(
    (mut colony_focus, menu_target, windows): (
        Local<colony_camera::Focus>,
        Option<Res<frontend::MenuTarget>>,
        Query<&Window, With<bevy::window::PrimaryWindow>>,
    ),
    studio: Option<Res<StudioCamera>>,
    gas: Option<Res<GasInput>>,
    parts: Query<(&Witness, &Transform), Without<GasCamera>>,
    scene: Res<Scene>,
    mut pilot: ResMut<pilot::Pilot>,
    effects: Res<fire::Effects>,
    mut impulse: ResMut<camera_impulse::ImpulseState>,
    mut workshop: ResMut<Workshop>,
    visual: Res<moving::Visual>,
    stream: Res<streaming::Streaming>,
    profile: Res<profile::Profile>,
    time: Res<Time<Real>>,
    laboratory: Option<Res<laboratory::Laboratory>>,
    panel: Option<Res<panel::Panel>>,
    mut camera: Query<(&mut Transform, &mut Projection, &Camera), With<GasCamera>>,
) {
    impulse.active = false;
    let age = if scene.sim.impact.is_some() {
        (scene.sim.tick - scene.sim.impact_tick) as f32 / sim_core::TICKS_PER_SECOND as f32
    } else {
        0.0
    };
    // Ease back after the fireball, keeping the rising column and gun in frame.
    let u = ((age - 1.3) / 3.0).clamp(0.0, 1.0);
    let pullback = u * u * (3.0 - 2.0 * u);
    let aim_x = if scene.energy { 285.0 } else { 207.0 };
    let rise = if scene.energy { 20.0 } else { 34.0 };
    let survey = gas.as_ref().and_then(|g| g.ground_survey.as_deref());
    let span = scene.sim.size()[0].max(scene.sim.size()[2]);
    for (mut transform, mut projection, camera) in &mut camera {
        let viewport = framing_viewport(
            menu_target.as_deref(),
            windows.single().ok(),
            camera.logical_viewport_size(),
        );
        let aspect = viewport.x / viewport.y.max(1.0);
        if laboratory
            .as_ref()
            .is_some_and(|l| l.tool_camera(&mut transform, &mut projection, aspect))
        {
            continue;
        }
        if let Some((eye, target)) = studio.as_ref().and_then(|s| s.0) {
            if let Some((_, part)) = parts.iter().find(|(w,_)| w.0 == 0 && w.3 && w.2.is_none()) {
                let world = |p| part.transform_point(p * (1000.0 / voxel::unit::WORLD_MM as f32));
                *transform = Transform::from_translation(world(eye)).looking_at(world(target), Vec3::Y);
                *projection = Projection::Perspective(PerspectiveProjection {
                    fov: 20_f32.to_radians(), aspect_ratio: aspect, near: 0.1, ..default()
                });
                continue;
            }
        }
        // Reproducible world-space witnesses, including maps with no controllable unit.
        let view = if scene.paused && scene.out.is_some() { scene.captured } else { 0 };
        if (scene.out.is_some() || scene.realtime) && world_bindings::witness(&mut transform, &mut projection, aspect, view) {
            if survey.is_some_and(|s| s.exterior.is_some()) {
                survey_clip(&transform, &mut projection, survey, span, aspect);
            }
            continue;
        }
        if pilot.camera(&scene, &visual, &mut transform, &mut projection, aspect) {
            impulse.focus = transform.translation;
            impulse.ortho_height = 220.0;
            impulse.pilot = true;
            impulse.active = true;
            continue;
        }
        *transform = Transform::from_xyz(aim_x - 159.0, 240.0 + pullback * rise, 593.0)
            .looking_at(Vec3::new(aim_x, 34.0 + pullback * rise, 336.0), Vec3::Y);
        if let Projection::Orthographic(p) = &mut *projection {
            p.scaling_mode = bevy::camera::ScalingMode::FixedVertical {
                viewport_height: if scene.energy {
                    220.0 + pullback * 20.0
                } else {
                    160.0 + pullback * 45.0
                },
            };
        }
        if scene.energy || scene.sim.layout.is_some() {
            let u = ((age - 2.5) / 3.0).clamp(0.0, 1.0);
            let close = match scene.view {
                1 => 0.0,
                2 => 1.0,
                _ => u * u * (3.0 - 2.0 * u),
            };
            let unit_at = scene.sim.units.first().map_or([377, 16, 305], |u| u.at);
            let aim = Vec3::new(285.0, 34.0, 336.0).lerp(
                Vec3::new(unit_at[0] as f32, 29.0, unit_at[2] as f32 + 9.0),
                close,
            );
            let offset =
                Vec3::new(-159.0, 206.0, 257.0).lerp(Vec3::new(-200.0, 160.0, 245.0), close);
            *transform = Transform::from_translation(aim + offset).looking_at(aim, Vec3::Y);
            if let Projection::Orthographic(p) = &mut *projection {
                p.scaling_mode = bevy::camera::ScalingMode::FixedVertical {
                    viewport_height: 220.0 - close * 133.0,
                };
            }
            if let Some(layout) = &scene.sim.layout {
                let centre = Vec3::from(layout.target.map(|v| v as f32));
                let mut aim = Vec3::new(
                    (layout.gun[0] as f32 + centre.x) * 0.5 + 35.0,
                    layout.ground_level as f32 + 18.0,
                    centre.z,
                );
                let mut offset = Vec3::new(-155.0, 250.0, 320.0);
                if workshop.sector().is_some() {
                    offset.y = 420.0;
                }
                let map_only = scene.view == 6 && !workshop.editing && laboratory.is_none()
                    && world_bindings::proving_ground(layout);
                let former_map_eye = offset;
                // Face the open rim of the quarry. The default eye behind
                // the west wall hides the banks at low pitch. This is only
                // the starting orbit. Zoom, panning and clearance still apply.
                if scene.view == 1 && !workshop.editing && world_bindings::proving_ground(layout) {
                    offset = match workshop.zone {
                        6 => Vec3::new(575.0, 765.0, -1040.0),
                        0..=2 => Vec3::new(162.0, 692.0, -1110.0),
                        _ => offset,
                    };
                } else if map_only {
                    offset = proving_map_offset(workshop.zone);
                }
                let colony_frame = if !profile.camera_tour
                    && !laboratory.as_ref().is_some_and(|lab| lab.active())
                {
                    colony_focus.frame(layout, &scene, &workshop, viewport)
                } else {
                    None
                };
                if let Some(frame) = colony_frame {
                    offset = frame.offset;
                }
                offset = orbit_offset_mode(
                    offset,
                    workshop.orbit,
                    workshop.pitch,
                    laboratory.as_ref().is_some_and(|l| l.editor_camera()),
                    scene.sim.battle_mode(),
                );
                let sector_top = scene
                    .sim
                    .units
                    .iter()
                    .map(|unit| (unit.body.extent_mm().1 / 100) as i32)
                    .max()
                    .unwrap_or(110)
                    .max(110);
                let (fitted, mut height) = workshop.sector().map_or_else(
                    || overview_frame(&scene.sim, aim, offset, aspect),
                    |z| sector_frame_with_top(z, offset, aspect, sector_top),
                );
                aim = fitted;
                if scene.view == 2 || scene.view == 3 {
                    let id = if scene.view == 3 { 1 } else { 0 };
                    let unit_top = scene
                        .sim
                        .units
                        .get(id)
                        .map(|unit| (unit.body.extent_mm().1 / 100) as i32)
                        .unwrap_or(100);
                    aim = scene
                        .sim
                        .units
                        .get(id)
                        .map_or(centre, |u| Vec3::from(u.at.map(|v| v as f32)))
                        + Vec3::Y * (unit_top / 2).max(14) as f32;
                    // Keep both apertures visible in the wide loom's close-up, and look
                    // down into Kupel T4's sunken step-well amphitheatre and four bells.
                    offset = if scene.sim.units.get(id).is_some_and(|u|
                        u.kind == modding::range::RangeUnitKind::PryahaT4) {
                        Vec3::new(340.0, 117.0, 112.0)
                    } else if scene.sim.units.get(id).is_some_and(|u|
                        u.kind == modding::range::RangeUnitKind::KupelT4) {
                        Vec3::new(225.0, 196.0, 210.0)
                    } else {
                        Vec3::new(if id == 1 { 190.0 } else { -190.0 }, 170.0, 245.0)
                    };
                    height = (unit_top + 30).max(100) as f32;
                } else if scene.view == 0 {
                    let v = ((age - 2.1) / 2.4).clamp(0.0, 1.0);
                    let zoom = v * v * (3.0 - 2.0 * v);
                    let v = ((age - 6.2) / 2.5).clamp(0.0, 1.0);
                    let orbit = v * v * (3.0 - 2.0 * v);
                    aim = aim.lerp(centre + Vec3::new(6.0, 7.0, -4.0), zoom);
                    offset = offset.lerp(Vec3::new(-170.0 + orbit * 360.0, 200.0, 285.0), zoom);
                    height -= zoom * 88.0;
                }
                if scene.view == 4 {
                    // Камера обязана смотреть туда, где тело **нарисовано**:
                    // `animate` рисует по `visible`, интерполируя между тиками,
                    // и прицел по `pose` отставал бы на кадр (ADR-268).
                    aim = moving::visible(
                        &scene.sim.gun,
                        visual.previous.get(scene.sim.units.len()),
                        &scene,
                    )
                    .pos + Vec3::Y * 14.0;
                    height = 150.0;
                }
                if scene.view == 5 {
                    // Explicit attack wins. Otherwise inspect a target in the
                    // selected sector; old layouts retain their named patrol.
                    let id = workshop.target_unit(&scene.sim.units, scene.sim.attack, scene.patrol);
                    // Мишени может не быть вовсе: сохранённая раскладка
                    // допускает ноль тел. Тогда остаётся общий план, а не
                    // кроп в 150 единиц по пустому рельефу.
                    if let Some((i, u)) = id.and_then(|i| Some((i, scene.sim.units.get(i)?))) {
                        let y_off = ((u.body.extent_mm().1 as f32) / 100.0 * 0.35).clamp(14.0, 75.0);
                        aim = moving::visible(u, visual.previous.get(i), &scene).pos + Vec3::Y * y_off;
                        height = 150.0_f32.max(y_off * 2.6);
                    }
                }
                // Reserve the top bar and command deck; the map stays centred
                // in the usable field instead of beside the old left sidebar.
                let ui_scale = panel::hud::scale(viewport);
                let lab_margins = laboratory
                    .as_ref()
                    .and_then(|lab| lab.viewport_margins(viewport));
                let [top, bottom, left, right] = lab_margins.unwrap_or([
                    72.0 * ui_scale, 238.0 * ui_scale, 0.0, 0.0,
                ]);
                let drawable = Vec2::ONE - (Vec2::new(left + right, top + bottom)
                    / viewport.max(Vec2::ONE)).clamp(Vec2::ZERO, Vec2::splat(0.8));
                let (whole_aim, full_height) = fit_map_frame(
                    scene.sim.size(), scene.sim.ground_level(), offset, aspect, drawable,
                );
                if scene.view == 6 {
                    (aim, height) = (whole_aim, full_height);
                } else if let Some(frame) = colony_frame {
                    (aim, height) = (frame.aim, frame.height);
                } else if scene.view == 1 {
                    height /= drawable.min_element();
                }
                let screen_up = Transform::from_translation(offset)
                    .looking_at(Vec3::ZERO, Vec3::Y)
                    .rotation
                    * Vec3::Y;
                let local_limit = window_height_limit(offset, aspect, scene.sim.size());
                let (zoom, pan) = if scene.camera_sweep {
                    let frame = scene.frame as f32;
                    let zoom = if frame < 80.0 {
                        1.0 + frame / 80.0 * 5.0
                    } else if frame < 160.0 {
                        6.0 - (frame - 80.0) / 80.0 * 5.0
                    } else {
                        1.0
                    };
                    (
                        zoom,
                        Vec2::new((frame - 160.0).clamp(0.0, 140.0) * 10.0, 0.0),
                    )
                } else {
                    (workshop.zoom, workshop.pan)
                };
                height =
                    if scene.view == 1 && (laboratory.as_ref().is_some_and(|l| l.editor_camera())
                        || scene.sim.battle_mode() && zoom < 1.0) {
                        // Keep zoom proportional even when the default frame is
                        // wider than the detailed streaming window. Otherwise the
                        // first wheel steps pan without actually changing scale.
                        height.min(local_limit) * zoom
                    } else if scene.view == 1 {
                        // The authored sector is wider than the detailed GPU
                        // window. Its default overview used to stop at this
                        // limit; keep that sharp local view until the player
                        // actually zooms out, then progress toward the map.
                        (height * zoom).min(local_limit) + local_limit * (zoom - 1.0).max(0.0)
                    } else {
                        height * zoom
                    };
                if scene.view == 1 && height > local_limit * 1.25 {
                    let start = local_limit * 1.25;
                    let t = ((height - start) / (full_height - start).max(1.0)).clamp(0.0, 1.0);
                    let progress = t * t * (3.0 - 2.0 * t);
                    aim = aim.lerp(whole_aim, progress);
                }
                // The first strategic view now fits more tightly. Keep
                // the previous manual wheel range at the same orbit.
                let mut zoom_limit = full_height;
                if height > full_height || profile.camera_tour {
                    let outer = if map_only {
                        orbit_offset_mode(
                            former_map_eye,
                            workshop.orbit,
                            workshop.pitch,
                            false,
                            scene.sim.battle_mode(),
                        )
                    } else { offset };
                    let prior = fit_map_frame(
                        scene.sim.size(), scene.sim.ground_level(), outer, aspect, Vec2::ONE,
                    ).1 / drawable.min_element();
                    zoom_limit = zoom_limit.max(prior);
                }
                height = height.min(zoom_limit * 1.1);
                let tour = profile.camera_sample(time.elapsed_secs_f64(), scene.sim.size());
                if let Some(tour) = tour {
                    aim = Vec3::new(
                        tour.focus.x,
                        scene.sim.ground_level() as f32 + 18.0,
                        tour.focus.y,
                    );
                    height = tour.height.min(zoom_limit * 1.1);
                }
                // The nuclear test range's default overview follows the rising
                // cloud. Explicit views, zoom and pan keep the player's framing.
                if scene.view == 1
                    && layout.idle_enemies
                    && !panel.as_ref().is_some_and(|p| p.sandbox_placement)
                    && (zoom - 1.0).abs() < 0.01
                    && pan.length_squared() < 1.0
                {
                    if let Some((at, blend)) = effects
                        .nuclear_focus(scene.sim.tick as f32 / sim_core::TICKS_PER_SECOND as f32)
                    {
                        aim = aim.lerp(at + Vec3::Y * 850.0, blend);
                        height = height.lerp(height.max(3800.0), blend);
                    }
                }
                if let Some(at) = workshop.initial_commander_focus {
                    let loaded = workshop.pending.is_none() && scene.sim.battle_mode()
                        && scene.sim.layout.as_ref().and_then(|l| l.units.first())
                            .is_some_and(|u| u.allied && u.kind == RangeUnitKind::Commander && u.at == at);
                    if loaded {
                        // The overview may have been fitted high above the
                        // ground. Place its focus on the camera ray through
                        // the commander, so its actual position is centred.
                        let focus_y = at[1] as f32 + 18.0;
                        let direction = offset.normalize();
                        let along = (aim.y - focus_y) / direction.y.max(0.001);
                        workshop.pan = Vec2::new(
                            at[0] as f32 + direction.x * along - aim.x,
                            at[2] as f32 + direction.z * along - aim.z,
                        );
                        workshop.initial_commander_focus = None;
                    }
                }
                aim = if scene.camera_sweep || tour.is_some() {
                    aim + Vec3::new(pan.x, 0.0, pan.y)
                } else {
                    workshop.frame_pan(scene.generation, scene.view, aim, scene.sim.size())
                };
                if let Some([top, bottom, left, right]) = lab_margins {
                    aim -= screen_up * height * (bottom - top) / viewport.y.max(1.0) * 0.5;
                    let screen_right = Transform::from_translation(offset)
                        .looking_at(Vec3::ZERO, Vec3::Y)
                        .rotation
                        * Vec3::X;
                    aim +=
                        screen_right * height * aspect * (right - left) / viewport.x.max(1.0) * 0.5;
                } else {
                    aim -=
                        screen_up * height * (238.0 - 72.0) * ui_scale / viewport.y.max(1.0) * 0.5;
                }
                // Continuous at the local-window limit: the old branch jumped
                // the eye hundreds of units, abruptly changing atmospheric depth.
                let eye_offset =
                    offset.normalize() * (offset.length() + (height - local_limit).max(0.0) * 1.15);
                let eye = if scene.sim.battle_mode()
                    && !laboratory.as_ref().is_some_and(|l| l.editor_camera()) {
                    battle_camera_clearance(&scene.sim, aim + eye_offset)
                } else { aim + eye_offset };
                *transform = Transform::from_translation(eye).looking_at(aim, Vec3::Y);
                if let Projection::Orthographic(p) = &mut *projection {
                    p.scaling_mode = bevy::camera::ScalingMode::FixedVertical {
                        viewport_height: height,
                    };
                    // The kilometre overview needs a distant plane, but
                    // using it in the local battle wastes depth precision
                    // on tank panels and thin terrain faces while panning.
                    let base = if streaming::map_scale(
                        scene.sim.size(),
                        height,
                        local_limit,
                        stream.map_scale,
                    ) {
                        30_000.0
                    } else {
                        1200.0
                    };
                    p.far = framing_far(base, eye - aim, height, scene.sim.size()[1]);
                }
            }
        }
        survey_clip(&transform, &mut projection, survey, span, aspect);
        if !workshop.editing && !laboratory.as_ref().is_some_and(|lab| lab.active()) {
            let ortho_height = match &*projection {
                Projection::Orthographic(p) => match p.scaling_mode {
                    bevy::camera::ScalingMode::FixedVertical { viewport_height } => viewport_height,
                    _ => 220.0,
                },
                _ => 220.0,
            };
            let dir = transform.rotation * -Vec3::Z;
            let plane_y = scene.sim.ground_level() as f32 + 12.0;
            let focus = if dir.y.abs() > 0.05 {
                let t = ((plane_y - transform.translation.y) / dir.y).clamp(0.0, 40_000.0);
                transform.translation + dir * t
            } else {
                transform.translation
            };
            impulse.focus = focus;
            impulse.ortho_height = ortho_height;
            impulse.pilot = false;
            impulse.active = true;
        }
    }
}

fn record(
    mut commands: Commands,
    scene: Res<Scene>,
    gas: Res<GasInput>,
    time: Res<Time<Real>>,
    mut recording: ResMut<Recording>,
    mut exit: MessageWriter<AppExit>,
) {
    if !gas.ready.load(Ordering::Relaxed) {
        return;
    }
    if let Some(done) = recording.capture(
        &mut commands,
        time.elapsed_secs_f64(),
        u64::from(scene.sim.tick),
        scene.live_elapsed as f64,
    ) {
        exit.write(done);
    }
}

/// This timeout is local to paused screenshot requests. It must never
/// participate in Streaming::loading or change a live recording's timeline.
const WATER_CAPTURE_LIMIT: u32 = 1800;

#[derive(Default)]
struct WaterCaptureWait(u32);

impl WaterCaptureWait {
    fn requested(paused: bool, captured: usize, cameras: usize, wait: u32, inspect: bool) -> bool {
        paused && (captured == 0 || captured < cameras
            || (inspect && matches!(wait, 12 | 26)))
    }

    fn poll(&mut self, generation: u64, gas: &GasInput) -> Result<bool, ()> {
        if gas.water_generation == Some(generation)
            && gas.water_publication.ready_for_capture(gas.params.look.y)
        {
            self.0 = 0;
            return Ok(true);
        }
        self.0 += 1;
        if self.0 >= WATER_CAPTURE_LIMIT { Err(()) } else { Ok(false) }
    }
}

fn capture(
    mut commands: Commands,
    mut recorded_removal: Local<bool>,
    effects: Res<fire::Effects>,
    mut witness: Local<fire::timeline::Showcase>,
    mut scene: ResMut<Scene>,
    (gas, far): (Res<GasInput>, Res<overview::Distant>),
    streaming: Res<streaming::Streaming>,
    laboratory: Option<Res<laboratory::Laboratory>>,
    mut exit: MessageWriter<AppExit>,
    catalog: Option<Res<construction::Catalog>>,
    spatial: Res<spatial_ui::State>,
    mut sequence: ResMut<spatial_ui::acceptance::Sequence>,
    mut material_sequence: ResMut<optical_ui::acceptance::Sequence>,
    mut motion_sequence: ResMut<ui_motion::acceptance::Sequence>,
    mut usability:ResMut<ui_acceptance::Acceptance>,
    mut water_wait: Local<WaterCaptureWait>,
) {
    if catalog.is_some_and(|c| !c.capture_ready()) { return; }
    // A map-scale camera can be ready before the asynchronous world columns.
    // Paused captures must wait for that publication instead of saving sky.
    if scene.out.is_some() && scene.paused
        && (scene.sim.size()[0] > TERRAIN_WINDOW[0] || scene.sim.size()[2] > TERRAIN_WINDOW[2])
        && (gas.params.distant.w < 0.5 || !far.capture_ready(scene.sim.size(), scene.generation)) {
        return;
    }
    if !gas.ready.load(Ordering::Relaxed) || streaming.loading() {
        return;
    }
    let Some(dir) = scene.out.clone() else {
        return;
    };
    // Wait before starting a camera's settle counter. The F3 A/B/A shortcut
    // toggles on wait == 6/20, so hold only immediately before shots 13/27,
    // never on those trigger frames. Leave live frame-indexed events alone.
    if WaterCaptureWait::requested(
        scene.paused, scene.captured, world_bindings::camera_count(), scene.wait,
        matches!(scene.wait, 12 | 26) && std::env::var_os("RTS_VOX_WORLD_INSPECT").is_some(),
    ) {
        match water_wait.poll(scene.generation, &gas) {
            Ok(true) => {}
            Ok(false) => return,
            Err(()) => {
                eprintln!(
                    "CAPTURE water timeout after {} frames: scene={} water={:?} publication={:?} regions={}",
                    water_wait.0, scene.generation, gas.water_generation,
                    gas.water_publication, gas.water_regions.len(),
                );
                exit.write(AppExit::error());
                return;
            }
        }
    }
    if laboratory
        .as_ref()
        .is_some_and(|lab| !laboratory::capture_ready(lab))
    {
        return;
    }
    if material_sequence.enabled {material_sequence.ready=true;return;}
    if usability.enabled(){usability.mark_ready();return;}
    if motion_sequence.enabled {motion_sequence.ready(&dir);return;}
    if sequence.enabled {sequence.capture(&dir,&spatial,&mut commands,&mut exit);return;}
    // Let camera moves publish their new window, LODs, shadows and history
    // before each frame. Share a single physical world across the whole set.
    if scene.paused && scene.captured < world_bindings::camera_count()
        && world_bindings::settle_camera(scene.captured) {
        if !streaming.at_camera_target(gas.window) {
            scene.wait = 0;
            return;
        }
        // Single poses have no multi-view branch to warm them up. A moving
        // rail settles only its first pose and retains its exact frame cadence.
        if world_bindings::camera_count() == 1 {
            scene.wait += 1;
            if (scene.wait as usize) < world_bindings::camera_delay(0) { return; }
            scene.wait = 0;
        }
    }
    // Emit the same terrain witness for standalone cards and camera routes.
    // The marker must correspond to this screenshot, after any streaming wait.
    let generation = scene.generation;
    let record_terrain = |index: usize| {
        if std::env::var("RTS_VOX_CAPTURE_VERIFY_STATE").as_deref() == Ok("1") {
            let [x, y, z] = gas.window.origin;
            println!(
                "TERRAIN_FRAME index={} origin={x},{y},{z} high={} ready={} distant={} quality={}",
                index,
                gas.window.span(1).end,
                streaming.at_camera_target(gas.window),
                gas.params.distant.w,
                gas.params.world_quality.z,
            );
            println!(
                "WATER_FRAME index={} generation={} regions={} publication={:?}",
                index, generation, gas.water_regions.len(), gas.water_publication
            );
        }
    };
    if scene.paused && world_bindings::camera_count() > 1 {
        scene.wait += 1;
        if scene.captured < world_bindings::camera_count() {
            if scene.wait as usize >= world_bindings::camera_delay(scene.captured) {
                record_terrain(scene.captured);
                let path = format!("{dir}/{:04}.png", scene.captured);
                commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path));
                scene.captured += 1;
                scene.wait = 0;
            }
        } else if scene.wait >= 35 {
            println!("CAPTURE complete: {} images", scene.captured);
            exit.write(AppExit::Success);
        }
        return;
    }
    // Editor captures have no simulation ticks. Save the actual paused UI
    // once and give the asynchronous screenshot writer time to finish.
    if scene.paused {
        if scene.captured == 0 {
            record_terrain(scene.captured);
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(format!("{dir}/0000.png")));
            scene.captured = 1;
        } else {
            scene.wait += 1;
            if matches!(scene.wait, 13 | 27) && std::env::var_os("RTS_VOX_WORLD_INSPECT").is_some() {
                record_terrain(scene.captured);
                let label=if scene.wait==13 {"01-F3"} else {"02-restored"};
                commands.spawn(Screenshot::primary_window()).observe(save_to_disk(format!("{dir}/{label}.png")));
                scene.captured+=1;
            }
            if scene.wait == 35 {
                println!("CAPTURE complete: {} images", scene.captured);
                exit.write(AppExit::Success);
            }
        }
        return;
    }
    if scene.frame >= scene.finish {
        scene.wait += 1;
        if scene.wait == 35 {
            println!(
                "CLOCK realtime={} wall={:.3}s sim={:.3}s remainder={:.4}s",
                scene.realtime,
                scene.live_elapsed,
                scene.sim.tick as f32 / sim_core::TICKS_PER_SECOND as f32,
                scene.acc
            );
            println!(
                "CAPTURE complete: {} images, {} removed voxels",
                scene.captured, scene.sim.removed
            );
            exit.write(AppExit::Success);
        }
        return;
    }
    if scene.last_capture == scene.frame {
        return;
    }
    let fire = if matches!(
        scene.sim.config.delivery,
        Delivery::Blast | Delivery::Kinetic
    ) {
        scene.sim.fire_tick
    } else {
        scene.sim.config.fire_tick
    };
    let impact = if scene.sim.impact.is_some() {
        scene.sim.impact_tick
    } else {
        u32::MAX - 1000
    };
    let phases = if scene.sim.battle_mode() {
        [
            (30, "00-ready"),
            (60, "01-aim"),
            (90, "02-flight"),
            (120, "03-contact"),
            (180, "04-exchange"),
            (240, "05-damage"),
            (360, "06-battle"),
            (540, "07-survivors"),
            (720, "08-aftermath"),
        ]
    } else if !matches!(
        scene.sim.config.delivery,
        Delivery::Blast | Delivery::Kinetic
    ) {
        [
            (30, "00-ready"),
            (fire.saturating_sub(1), "01-aim"),
            (fire.saturating_add(2), "02-launch"),
            (fire.saturating_add(10), "03-flight"),
            (fire.saturating_add(20), "04-contact"),
            (fire.saturating_add(38), "05-stream"),
            (fire.saturating_add(72), "06-smoke"),
            (fire.saturating_add(100), "07-damage"),
            (fire.saturating_add(140), "08-after"),
        ]
    } else {
        [
            (30, "00-ready"),
            (fire.saturating_sub(10), "01-charge"),
            (fire.saturating_add(2), "02-launch"),
            (fire.saturating_add(4), "03-flight"),
            (impact + 1, "04-impact"),
            (impact + 8, "05-discharge"),
            (impact + 48, "06-dust"),
            (impact + 140, "07-wall-and-damage"),
            (impact + 280, "08-sheltered-unit"),
        ]
    };
    let mut stage = phases
        .iter()
        .find(|(tick, _)| *tick > scene.last_capture && *tick <= scene.frame)
        .map(|(_, name)| *name);
    if let Ok(mode) = std::env::var("RTS_VOX_FX_SHOTS") {
        stage = witness.stage(&mode, &effects, &scene);
        if let Some(name) = stage {
            println!("FX_SHOT {name} frame={} tick={} seconds={:.4} rounds={} particles_peak={} evictions={} duplicate_ticks={}",
                scene.frame,scene.sim.tick,water::water_sim_time(&scene),scene.sim.battle.rounds.len(),
                effects.timeline.peak,effects.timeline.evictions,effects.timeline.duplicates);
        }
    }
    scene.last_capture = scene.frame;
    if scene.all_frames {
        if !*recorded_removal && scene.sim.removed > 0 {
            println!("CAPTURE first removal frame={} tick={} revision={} removed={}",
                scene.frame, scene.sim.tick, gas.terrain_revision, scene.sim.removed);
            *recorded_removal = true;
        }
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(format!("{dir}/{:04}.png", scene.frame)));
        scene.captured += 1;
    } else if let Some(name) = stage {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(format!("{dir}/{name}.png")));
        scene.captured += 1;
    }
}
