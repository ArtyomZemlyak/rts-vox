//! Interpolated actors and incremental shadow / gas occupancy.
use super::*;

use render::footing::Contact;
use render::gait::{self, LegRig, Pose, PoseTangent};
use sim_core::blast::RangeUnit;

#[cfg(test)]
#[path = "moving/history_tests.rs"]
mod history_tests;
#[path = "moving/coverage.rs"]
mod coverage;
#[path = "moving/packed.rs"]
mod packed;
#[cfg(test)]
#[path = "moving/pose_tests.rs"]
mod pose_tests;

#[derive(Resource, Default)]
pub struct Visual {
    pub previous: Vec<Pose>,
    /// Two-ticks-ago actor poses, feeding causal 3-point `C^1` Hermite tangents.
    prev_previous: Vec<Pose>,
    /// Previous tick's end tangents (`m_0` at `t = 0`), preserving `C^1` velocity continuity.
    previous_tangents: Vec<PoseTangent>,
    /// Previous tick's `(translating, turning)` drive flags for braking-to-rest tangent zeroing.
    previous_driving: Vec<(bool, bool)>,
    /// Foot contacts of the previous tick, per unit and leg (ADR-279).
    previous_feet: Vec<Vec<Option<Contact>>>,
    /// Previous tick airborne foot swing arcs for analytic sub-tick evaluation and cross-fade.
    previous_swings: Vec<Vec<Option<SwingArc>>>,
    /// Previous tick end world foot velocities (`d(pos)/dtick` at `t = 1`) for causal `C^1` handover.
    previous_foot_vels: Vec<Vec<Vec3>>,
    /// Previous physical drill position, for tick-rate-independent rendering.
    previous_bores: Vec<Option<(f32, Vec3)>>,
    pub fragments: super::fragments::history::History,
    pub gpu_fragments: bool,
    pub turret: Option<i32>,
    pub battle_turrets: Vec<i32>,
    /// Previous authoritative weapon frames, including the fixed-point angle
    /// table and the hull-local traverse. Interpolate their picture only.
    battle_heads: Vec<(Quat, Vec3)>,
    previous_arms: Vec<Option<[Transform; 20]>>,
    previous_siege_pitches: Vec<i32>,
    gun_head: Option<(Quat, Vec3)>,
    occupied: Vec<packed::Word>,
    /// Reuse the merged occupancy allocation from the previous tick.
    scratch: Vec<packed::Word>,
    sort_cells: Vec<usize>,
    sort_scratch: Vec<usize>,
    sort_counts: Vec<usize>,
    union_scratch: packed::Scratch,
    #[cfg(test)]
    occupancy_rebuilds: usize,
    cached: Vec<Occupied>,
    window: Option<TerrainWindow>,
    rigs: Vec<Vec<LegRig>>,
    frame_poses: Vec<ActorFrame>,
    pose_caches: Vec<UnitPoseCache>,
    #[cfg(test)]
    pose_rebuilds: usize,
    cutter_clock: Option<(u64, AnimationTime)>,
    cutters: Vec<(f32, f32)>,
    cutter_depths: Vec<f32>,
    cutter_offsets: Vec<Vec3>,
    mechanism_generation: Option<u64>,
    mechanism_count: usize,
    jet_generation: Option<u64>,
    jet_count: usize,
    recoil_generation: Option<u64>,
    recoil: Vec<Recoil>,
    /// Render-only tracked/wheeled chassis recoil kick trackers (synced to `AnimationTime`).
    chassis_recoil: Vec<Recoil>,
    /// Render-only per-unit barrel thermal & muzzle carbon soot trackers (synced to `AnimationTime`).
    barrel_thermal: Vec<BarrelThermal>,
    /// Accumulated ground travel distance (world units, 10 units = 1 m) per unit for track-scroll kinematics.
    track_distances: Vec<f32>,
}

impl Visual {
    /// Final render-space hull, after the same Hermite blend as the witnesses.
    /// A link must not reuse a pose from a previous scene or a recycled unit.
    pub(super) fn displayed_hull(
        &self,
        id: usize,
        kind: RangeUnitKind,
        generation: u64,
    ) -> Option<(Vec3, Quat)> {
        let stamp = self.pose_caches.get(id)?.stamp.as_ref()?;
        let frame = self.frame_poses.get(id)?;
        (stamp.generation == generation && stamp.kind == kind).then_some((frame.pos, frame.hull))
    }

    /// Pack live opaque-vehicle kinematics (`track_distance`, `load_heat`, `hull_base_y = 0.0`)
    /// into the shared `@binding(109)` slot (`layered_mode < 1.5`), or return
    /// [`render::model::armor_ext::SHIELD_IMPACT_IDLE`] for non-vehicles / out-of-range units.
    pub fn vehicle_kinematics(&self, unit_id: usize) -> Vec4 {
        let Some(frame) = self.frame_poses.get(unit_id) else {
            return render::model::armor_ext::SHIELD_IMPACT_IDLE;
        };
        if !frame.has_vehicle_suspension {
            return render::model::armor_ext::SHIELD_IMPACT_IDLE;
        }
        render::model::armor_ext::vehicle_kinematics(frame.track_distance, frame.load_heat, 0.0)
    }

    /// Read live render-only `(barrel_heat, shots_carbon)` in `[0.0, 1.0]` for unit `unit_id`.
    pub fn barrel_thermal(&self, unit_id: usize) -> (f32, f32) {
        self.frame_poses
            .get(unit_id)
            .map_or((0.0, 0.0), |f| (f.barrel_heat, f.shots_carbon))
    }

    #[cfg(test)]
    pub(super) fn set_test_vehicle_kinematics(
        &mut self,
        unit_id: usize,
        active: bool,
        track_distance: f32,
        load_heat: f32,
    ) {
        if self.frame_poses.len() <= unit_id {
            self.frame_poses.resize_with(unit_id + 1, ActorFrame::default);
        }
        let frame = &mut self.frame_poses[unit_id];
        frame.has_vehicle_suspension = active;
        frame.track_distance = track_distance;
        frame.load_heat = load_heat;
    }

    #[cfg(test)]
    pub(super) fn set_test_barrel_thermal(
        &mut self,
        unit_id: usize,
        barrel_heat: f32,
        shots_carbon: f32,
    ) {
        if self.frame_poses.len() <= unit_id {
            self.frame_poses.resize_with(unit_id + 1, ActorFrame::default);
        }
        let frame = &mut self.frame_poses[unit_id];
        frame.barrel_heat = barrel_heat.clamp(0.0, 1.0);
        frame.shots_carbon = shots_carbon.clamp(0.0, 1.0);
    }
}

#[derive(Component)]
pub(super) struct CrawlerMechanism { unit: usize, side: f32, piston: bool }
#[derive(Component)]
pub(super) struct GrebenConnector { dock: usize, bay: usize, section: u8 }

fn link_transform(a: Vec3, b: Vec3, width: f32) -> Transform {
    let delta = b - a;
    let len = delta.length().max(0.001);
    Transform::from_translation((a + b) * 0.5)
        .with_rotation(Quat::from_rotation_arc(Vec3::Y, delta / len))
        .with_scale(Vec3::new(width, len, width))
}

/// Low-cost mesh linkages and docking couplers; physical bodies remain the
/// destructible voxel models. They follow the same interpolated unit pose.
pub fn crawler_mechanisms(
    mut commands: Commands, scene: Res<Scene>, art: Res<Art>, mut visual: ResMut<Visual>,
    mut arms: Query<(Entity, &CrawlerMechanism, &mut Transform, &mut Visibility), Without<GrebenConnector>>,
    mut sockets: Query<(Entity, &GrebenConnector, &mut Transform, &mut Visibility), Without<CrawlerMechanism>>,
) {
    if visual.mechanism_generation != Some(scene.generation) || visual.mechanism_count > scene.sim.units.len() {
        for (e, _, _, _) in &mut arms { commands.entity(e).despawn(); }
        for (e, _, _, _) in &mut sockets { commands.entity(e).despawn(); }
        visual.mechanism_generation = Some(scene.generation);
        visual.mechanism_count = 0;
    }
    for id in visual.mechanism_count..scene.sim.units.len() {
        match scene.sim.units[id].kind {
            RangeUnitKind::Crawler => for side in [-1.0, 1.0] {
                for piston in [false, true] {
                    commands.spawn((Mesh3d(art.cube.clone()), MeshMaterial3d(art.rock.clone()),
                        Transform::default(), CrawlerMechanism { unit: id, side, piston }));
                }
            },
            RangeUnitKind::GrebenStorage => for bay in 0..2 {
                for section in 0..5 {
                    let material = if section == 0 { art.rock.clone() } else { art.coil.clone() };
                    commands.spawn((Mesh3d(art.cube.clone()), MeshMaterial3d(material),
                        Transform::default(), GrebenConnector { dock: id, bay, section }));
                }
            },
            _ => {}
        }
    }
    visual.mechanism_count = scene.sim.units.len();
    for (_, arm, mut tr, mut visibility) in &mut arms {
        let Some(unit) = scene.sim.units.get(arm.unit) else { *visibility = Visibility::Hidden; continue; };
        let Some(frame) = visual.frame_poses.get(arm.unit) else { *visibility = Visibility::Hidden; continue; };
        if !unit.status.alive || !unit.status.weapon { *visibility = Visibility::Hidden; continue; }
        *visibility = Visibility::Visible;
        let pivot = Vec3::new(70.0, 26.0, 0.0);
        let tilt = Quat::from_rotation_z(-frame.cutter.0 * std::f32::consts::FRAC_PI_2);
        let start = if arm.piston { Vec3::new(38.0, 37.0, arm.side * 30.0) }
            else { Vec3::new(39.0, 30.0, arm.side * 32.0) };
        let end = pivot + tilt * if arm.piston { Vec3::new(-7.0, 8.0, arm.side * 15.0) }
            else { Vec3::new(-4.0, 0.0, arm.side * 15.0) };
        *tr = link_transform(frame.pos + frame.hull * start, frame.pos + frame.hull * end - Vec3::Y * frame.cutter_depth + frame.cutter_offset,
            if arm.piston { 3.0 } else { 6.0 });
    }
    for (_, socket, mut tr, mut visibility) in &mut sockets {
        *visibility = Visibility::Hidden;
        let Some(dock) = scene.sim.units.get(socket.dock) else { continue; };
        if !dock.status.alive || dock.seg_gone.get(socket.bay).copied().unwrap_or(true) { continue; }
        let Some(bays) = scene.sim.greben_crawler_bays(socket.dock) else { continue; };
        let bay = bays[socket.bay];
        let crawler = scene.sim.units.iter().enumerate().find_map(|(id, u)| {
            let (assigned, point) = scene.sim.crawler_unloading_bay(id)?;
            if assigned != socket.dock || point != bay || !u.status.alive { return None; }
            let frame = visual.frame_poses.get(id)?;
            let dx = frame.pos.x - bay[0] as f32;
            let dz = frame.pos.z - bay[1] as f32;
            let distance = (dx * dx + dz * dz).sqrt();
            let heading = fx::angle::diff(dock.motion.drive.head, u.motion.drive.head).abs();
            (distance < 35.0 && heading < fx::angle::FULL * 25 / 360).then_some((frame, distance))
        });
        let Some((frame, distance)) = crawler else { continue; };
        let mouth = dock.greben_crawler_mouth(socket.bay);
        let a = Vec3::new(mouth[0] as f32, mouth[1] as f32, mouth[2] as f32);
        let b = frame.pos + frame.hull * Vec3::new(61.0, 28.0, 0.0);
        let end = a.lerp(b, ((35.0 - distance) / 23.0).clamp(0.0, 1.0));
        *visibility = Visibility::Visible;
        *tr = if socket.section == 0 {
            link_transform(a, end, 7.0)
        } else {
            let t = f32::from(socket.section) / 5.0;
            link_transform(a.lerp(end, (t - 0.035).max(0.0)), a.lerp(end, (t + 0.035).min(1.0)), 11.0)
        };
    }
}

#[derive(Component)]
pub(super) struct SkobaJet { unit: usize, nozzle: usize, core: bool }

fn skoba_jet_cell(unit: &RangeUnit, nozzle: usize) -> Option<[usize; 3]> {
    if unit.authored_template().is_some() {
        let nx = usize::from(unit.body.vol.nx);
        let ny = usize::from(unit.body.vol.ny);
        let nz = usize::from(unit.body.vol.nz);
        if nx == 0 || ny == 0 || nz == 0 { return None; }
        let xs = [nx / 6, nx / 2, (nx * 5 / 6).min(nx - 1)];
        let zs = [nz / 4, (nz * 3 / 4).min(nz - 1)];
        let x = xs[nozzle % 3];
        let z = zs[nozzle / 3];
        let y = (0..ny).find(|&y| unit.body.vol.try_get(x, y, z))?;
        Some([x, y, z])
    } else {
        let compact = unit.body.vol.try_get(64, 16, 26) && !unit.body.vol.try_get(64, 16, 5);
        let z = if compact { [24usize, 38] } else { [2usize, 59] }[nozzle / 3];
        let x = [18usize, 66, 110][nozzle % 3];
        unit.body.vol.try_get(x, 12, z).then_some([x, 12, z])
    }
}

/// Reusable emissive voxel jets. They contain no physics or per-frame entity
/// creation; all drones share one mesh and two materials.
pub fn skoba_thrusters(
    mut commands: Commands, scene: Res<Scene>, art: Res<Art>, mut visual: ResMut<Visual>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut shared: Local<Option<[Handle<StandardMaterial>; 2]>>,
    mut jets: Query<(Entity, &SkobaJet, &mut Transform, &mut Visibility)>,
) {
    let material = shared.get_or_insert_with(|| [
        materials.add(StandardMaterial {
            base_color: Color::srgba(0.10, 0.52, 1.0, 0.35),
            emissive: LinearRgba::new(0.08, 0.60, 2.4, 1.0),
            alpha_mode: AlphaMode::Blend, unlit: true, ..default()
        }),
        materials.add(StandardMaterial {
            base_color: Color::srgb(0.63, 0.92, 1.0),
            emissive: LinearRgba::new(1.0, 3.0, 5.0, 1.0),
            unlit: true, ..default()
        }),
    ]);
    if visual.jet_generation != Some(scene.generation) || visual.jet_count > scene.sim.units.len() {
        for (entity, _, _, _) in &mut jets { commands.entity(entity).despawn(); }
        visual.jet_generation = Some(scene.generation);
        visual.jet_count = 0;
    }
    for id in visual.jet_count..scene.sim.units.len() {
        if scene.sim.units[id].kind != RangeUnitKind::SkobaDrone { continue; }
        for nozzle in 0..6 {
            for core in [false, true] {
                commands.spawn((Mesh3d(art.cube.clone()), MeshMaterial3d(material[usize::from(core)].clone()),
                    Transform::default(), Visibility::Hidden, bevy::light::NotShadowCaster,
                    SkobaJet { unit: id, nozzle, core }));
            }
        }
    }
    visual.jet_count = scene.sim.units.len();
    for (_, jet, mut transform, mut visibility) in &mut jets {
        *visibility = Visibility::Hidden;
        let Some(unit) = scene.sim.units.get(jet.unit) else { continue; };
        if !unit.status.alive || !unit.status.engine { continue; }
        let Some(previous) = visual.previous.get(jet.unit) else { continue; };
        let current = pose(unit);
        if (current.pos - previous.pos).length_squared() < 0.04 { continue; }
        let Some(frame) = visual.frame_poses.get(jet.unit) else { continue; };
        let Some([x, y, z]) = skoba_jet_cell(unit, jet.nozzle) else { continue; };
        let at = Vec3::from(unit.world_pos([x, y, z]).map(|v| v as f32)) + frame.pos - current.pos;
        let flicker = ((scene.sim.tick as usize + jet.unit * 7 + jet.nozzle * 3) % 5) as f32;
        let length = if jet.core { 3.0 + flicker * 0.25 } else { 6.0 + flicker * 0.5 };
        let width = if jet.core { 1.0 } else { 2.6 };
        *transform = Transform::from_translation(at - Vec3::Y * (length * 0.5))
            .with_rotation(frame.hull).with_scale(Vec3::new(width, length, width));
        *visibility = Visibility::Visible;
    }
}

#[derive(Component)]
pub(super) struct AegisHoverGlow {
    unit: usize,
}

/// Strictly bounded cap on unit-attached non-shadow-casting ambient `PointLight` beacons
/// (hover grav-drive bounce + Citadel Base + PowerPlant + KilFactory + GrebenStorage
/// + LightningTank + NimbusT4 + Tier-4/Hero structures & flagships).
pub const MAX_UNIT_GLOWS: usize = 16;

// World coordinates are 100 mm voxels (10 units = 1 m); AegisVortexT1 / EidolonTank hulls span
// ~36-54 units wide so a 34-unit radius ventral emitter casts a crisp cyan hover puddle past
// the skirt edges without blowing out Golden daylight.
const AEGIS_HOVER_GLOW_INTENSITY: f32 = 145_000.0;
const AEGIS_HOVER_GLOW_RANGE: f32 = 34.0;

const HOVER_GLOW_COLOR: Color = Color::srgb(0.22, 0.85, 1.0);
const BASE_BEACON_COLOR: Color = Color::srgb(0.24, 0.88, 1.0);
const POWER_PLANT_BEACON_COLOR: Color = Color::srgb(0.18, 0.82, 1.0);
const KIL_FACTORY_BEACON_COLOR: Color = Color::srgb(1.0, 0.62, 0.22);
const GREBEN_STORAGE_BEACON_COLOR: Color = Color::srgb(1.0, 0.68, 0.28);
const LIGHTNING_TANK_BEACON_COLOR: Color = Color::srgb(0.26, 0.88, 1.0);
const NIMBUS_T4_BEACON_COLOR: Color = Color::srgb(0.20, 0.84, 1.0);
const KUPEL_T4_BEACON_COLOR: Color = Color::srgb(0.20, 0.86, 1.0);
const PRYAHA_T4_BEACON_COLOR: Color = Color::srgb(0.22, 0.88, 1.0);
const RAZLOM_T3_BEACON_COLOR: Color = Color::srgb(0.28, 0.90, 1.0);
const NUCLEAR_SILO_BEACON_COLOR: Color = Color::srgb(0.88, 0.76, 0.48);
const FLAGSHIP_CORE_BEACON_COLOR: Color = Color::srgb(0.22, 0.88, 1.0);
const FUMAROLE_VENT_BEACON_COLOR: Color = Color::srgb(1.0, 0.46, 0.14);

/// Enemy IFF beacon/hover tints (`P0-05`): warm crimson/amber spectrum instead of allied cyan-blue.
const ENEMY_HOVER_GLOW_COLOR: Color = Color::srgb(1.0, 0.28, 0.14);
const ENEMY_BEACON_COLOR: Color = Color::srgb(1.0, 0.22, 0.12);
const ENEMY_INDUSTRIAL_BEACON_COLOR: Color = Color::srgb(1.0, 0.40, 0.12);

#[inline]
fn enemy_beacon_color(kind: RangeUnitKind) -> Color {
    match kind {
        RangeUnitKind::AegisVortexT1 | RangeUnitKind::EidolonTank => ENEMY_HOVER_GLOW_COLOR,
        RangeUnitKind::KilFactoryT1
        | RangeUnitKind::KilFactoryT2
        | RangeUnitKind::KilFactoryT3
        | RangeUnitKind::KilFactoryT4
        | RangeUnitKind::GrebenStorage
        | RangeUnitKind::NuclearSilo
        | RangeUnitKind::Fumarole => ENEMY_INDUSTRIAL_BEACON_COLOR,
        _ => ENEMY_BEACON_COLOR,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct UnitGlowProfile {
    color: Color,
    intensity: f32,
    range: f32,
    radius: f32,
    local_offset: Vec3,
    priority: u8,
    requires_engine: bool,
}

#[inline]
fn unit_glow_profile(kind: RangeUnitKind) -> Option<UnitGlowProfile> {
    match kind {
        RangeUnitKind::AegisVortexT1 | RangeUnitKind::EidolonTank => Some(UnitGlowProfile {
            color: HOVER_GLOW_COLOR,
            intensity: AEGIS_HOVER_GLOW_INTENSITY,
            range: AEGIS_HOVER_GLOW_RANGE,
            radius: 2.5,
            local_offset: Vec3::new(0.0, 2.2, 0.0),
            priority: 2,
            requires_engine: true,
        }),
        RangeUnitKind::Base => Some(UnitGlowProfile {
            color: BASE_BEACON_COLOR,
            intensity: 420_000.0,
            range: 92.0,
            radius: 5.0,
            local_offset: Vec3::new(0.0, 26.0, 0.0),
            priority: 0,
            requires_engine: false,
        }),
        RangeUnitKind::PowerPlantT1 => Some(UnitGlowProfile {
            color: POWER_PLANT_BEACON_COLOR,
            intensity: 180_000.0,
            range: 48.0,
            radius: 3.0,
            local_offset: Vec3::new(0.0, 14.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::PowerPlantT2 => Some(UnitGlowProfile {
            color: POWER_PLANT_BEACON_COLOR,
            intensity: 240_000.0,
            range: 56.0,
            radius: 3.0,
            local_offset: Vec3::new(0.0, 16.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::PowerPlantT3 => Some(UnitGlowProfile {
            color: POWER_PLANT_BEACON_COLOR,
            intensity: 300_000.0,
            range: 64.0,
            radius: 3.0,
            local_offset: Vec3::new(0.0, 18.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::KilFactoryT1 => Some(UnitGlowProfile {
            color: KIL_FACTORY_BEACON_COLOR,
            intensity: 210_000.0,
            range: 52.0,
            radius: 3.5,
            local_offset: Vec3::new(0.0, 11.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::KilFactoryT2 => Some(UnitGlowProfile {
            color: KIL_FACTORY_BEACON_COLOR,
            intensity: 260_000.0,
            range: 60.0,
            radius: 3.5,
            local_offset: Vec3::new(0.0, 13.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::KilFactoryT3 => Some(UnitGlowProfile {
            color: KIL_FACTORY_BEACON_COLOR,
            intensity: 310_000.0,
            range: 68.0,
            radius: 3.5,
            local_offset: Vec3::new(0.0, 15.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::KilFactoryT4 => Some(UnitGlowProfile {
            color: KIL_FACTORY_BEACON_COLOR,
            intensity: 380_000.0,
            range: 78.0,
            radius: 3.5,
            local_offset: Vec3::new(0.0, 18.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::KupelT4 => Some(UnitGlowProfile {
            color: KUPEL_T4_BEACON_COLOR,
            intensity: 340_000.0,
            range: 76.0,
            radius: 4.5,
            local_offset: Vec3::new(0.0, 28.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::PryahaT4 => Some(UnitGlowProfile {
            color: PRYAHA_T4_BEACON_COLOR,
            intensity: 320_000.0,
            range: 72.0,
            radius: 4.0,
            local_offset: Vec3::new(0.0, 26.0, 0.0),
            priority: 1,
            requires_engine: false,
        }),
        RangeUnitKind::RazlomT3 => Some(UnitGlowProfile {
            color: RAZLOM_T3_BEACON_COLOR,
            intensity: 210_000.0,
            range: 54.0,
            radius: 3.0,
            local_offset: Vec3::new(0.0, 18.0, 0.0),
            priority: 2,
            requires_engine: false,
        }),
        RangeUnitKind::NuclearSilo => Some(UnitGlowProfile {
            color: NUCLEAR_SILO_BEACON_COLOR,
            intensity: 220_000.0,
            range: 56.0,
            radius: 3.2,
            local_offset: Vec3::new(0.0, 22.0, 0.0),
            priority: 2,
            requires_engine: false,
        }),
        RangeUnitKind::GrebenStorage => Some(UnitGlowProfile {
            color: GREBEN_STORAGE_BEACON_COLOR,
            intensity: 165_000.0,
            range: 46.0,
            radius: 3.0,
            local_offset: Vec3::new(0.0, 12.0, 0.0),
            priority: 2,
            requires_engine: false,
        }),
        RangeUnitKind::LightningTank => Some(UnitGlowProfile {
            color: LIGHTNING_TANK_BEACON_COLOR,
            intensity: 135_000.0,
            range: 36.0,
            radius: 2.2,
            local_offset: Vec3::new(0.0, 16.0, 0.0),
            priority: 2,
            requires_engine: true,
        }),
        RangeUnitKind::NimbusT4 => Some(UnitGlowProfile {
            color: NIMBUS_T4_BEACON_COLOR,
            intensity: 280_000.0,
            range: 68.0,
            radius: 4.0,
            local_offset: Vec3::new(0.0, 18.0, 0.0),
            priority: 1,
            requires_engine: true,
        }),
        RangeUnitKind::Commander => Some(UnitGlowProfile {
            color: FLAGSHIP_CORE_BEACON_COLOR,
            intensity: 290_000.0,
            range: 70.0,
            radius: 4.0,
            local_offset: Vec3::new(0.0, 44.0, 0.0),
            priority: 1,
            requires_engine: true,
        }),
        RangeUnitKind::Walker04 => Some(UnitGlowProfile {
            color: FLAGSHIP_CORE_BEACON_COLOR,
            intensity: 390_000.0,
            range: 96.0,
            radius: 5.5,
            local_offset: Vec3::new(0.0, 120.0, 0.0),
            priority: 1,
            requires_engine: true,
        }),
        RangeUnitKind::Fumarole => Some(UnitGlowProfile {
            color: FUMAROLE_VENT_BEACON_COLOR,
            intensity: 175_000.0,
            range: 46.0,
            radius: 2.8,
            local_offset: Vec3::new(0.0, 18.0, 0.0),
            priority: 2,
            requires_engine: true,
        }),
        RangeUnitKind::RailLoco => Some(UnitGlowProfile {
            color: Color::srgb(1.0, 0.90, 0.72),
            intensity: 240_000.0,
            range: 72.0,
            radius: 2.6,
            local_offset: Vec3::new(53.0, 18.0, 0.0),
            priority: 2,
            requires_engine: true,
        }),
        RangeUnitKind::RailBorer => Some(UnitGlowProfile {
            color: Color::srgb(1.0, 0.76, 0.36),
            intensity: 260_000.0,
            range: 68.0,
            radius: 3.0,
            local_offset: Vec3::new(56.0, 20.0, 0.0),
            priority: 2,
            requires_engine: true,
        }),
        RangeUnitKind::RailDepot | RangeUnitKind::RailFieldFactory | RangeUnitKind::RailLoader => {
            Some(UnitGlowProfile {
                color: KIL_FACTORY_BEACON_COLOR,
                intensity: 190_000.0,
                range: 52.0,
                radius: 3.2,
                local_offset: Vec3::new(0.0, 22.0, 0.0),
                priority: 1,
                requires_engine: false,
            })
        }
        _ => None,
    }
}

#[inline]
fn unit_glow_active(unit: &RangeUnit, profile: UnitGlowProfile) -> bool {
    unit.status.alive
        && unit.status.get(voxel::unit::Part::Core)
        && (!profile.requires_engine || unit.status.engine)
}

#[derive(Clone, Copy)]
struct UnitGlowCandidate {
    unit: usize,
    profile: UnitGlowProfile,
    world_pos: Vec3,
    dist_sq: f32,
}

#[derive(Default)]
pub struct UnitGlowState {
    generation: Option<u64>,
    candidates: Vec<UnitGlowCandidate>,
    assigned: Vec<bool>,
}

#[inline]
fn apply_unit_glow(candidate: &UnitGlowCandidate, light: &mut PointLight, transform: &mut Transform) {
    light.color = candidate.profile.color;
    light.intensity = candidate.profile.intensity;
    light.range = candidate.profile.range;
    light.radius = candidate.profile.radius;
    light.shadow_maps_enabled = false;
    *transform = Transform::from_translation(candidate.world_pos);
}

/// Strictly bounded (`MAX_UNIT_GLOWS = 16`, zero shadow maps) unit-attached ambient
/// `PointLight` beacons covering `AegisVortexT1`/`EidolonTank` ventral cyan hover bounce,
/// `Base` Citadel cyan dome beacons, `PowerPlantT1..T3` cyan plasma-condenser glows,
/// `KilFactoryT1..T4` warm amber furnace/welding-bay glows, `KupelT4`/`PryahaT4` cyan
/// shield/flux core glows, `RazlomT3` cyan tectonic rail & `NuclearSilo` tactical status
/// beacons, `GrebenStorage` industrial amber dock markers, `LightningTank` electric-cyan
/// Tesla coil auras, `NimbusT4`/`Commander`/`Walker04` flagship cyan core auras, and
/// `Fumarole` volcanic molten-orange vent glows. Gated off when dead, unpowered, in `F3`
/// voxel mode, or in metric diagnostic overlays.
#[allow(clippy::too_many_arguments)]
pub fn aegis_hover_glow(
    mut commands: Commands,
    scene: Res<Scene>,
    visual: Res<Visual>,
    geometry: Option<Res<PolygonModels>>,
    lab: Option<Res<laboratory::Laboratory>>,
    cameras: Query<&Transform, (With<GasCamera>, Without<AegisHoverGlow>)>,
    mut state: Local<UnitGlowState>,
    mut lights: Query<(Entity, &mut AegisHoverGlow, &mut PointLight, &mut Transform)>,
) {
    let reset = state.generation != Some(scene.generation);
    if reset {
        for (entity, _, _, _) in &mut lights {
            commands.entity(entity).despawn();
        }
        state.generation = Some(scene.generation);
    }

    let diagnostic = geometry.is_some_and(|g| !g.0)
        || lab.as_ref().is_some_and(|l| l.metric_mode() != 0);
    let cam_pos = cameras.iter().next().map(|t| t.translation);

    state.candidates.clear();
    if !diagnostic {
        let battle = scene.sim.battle_mode();
        for (id, unit) in scene.sim.units.iter().enumerate() {
            let Some(mut profile) = unit_glow_profile(unit.kind) else {
                continue;
            };
            // A living Studio holdfast has no stock command-base lantern.
            if unit.kind == RangeUnitKind::Base && witness::holdfast::supports(&scene.sim, id)
                && unit_names::picture(&scene.sim, id).is_none() {
                continue;
            }
            if !unit_glow_active(unit, profile) {
                continue;
            }
            let enemy = battle && scene.sim.unit_def(id).is_some_and(|def| !def.allied);
            if enemy {
                profile.color = enemy_beacon_color(unit.kind);
            }
            let (pos, rot) = visual.frame_poses.get(id).map_or_else(
                || {
                    let p = pose(unit);
                    (p.pos, Quat::from_rotation_y(p.yaw))
                },
                |f| (f.pos, f.hull),
            );
            let world_pos = pos + rot * profile.local_offset;
            let dist_sq = cam_pos.map_or(0.0, |c| world_pos.distance_squared(c));
            state.candidates.push(UnitGlowCandidate {
                unit: id,
                profile,
                world_pos,
                dist_sq,
            });
        }
        state.candidates.sort_by(|a, b| {
            a.profile
                .priority
                .cmp(&b.profile.priority)
                .then_with(|| a.dist_sq.total_cmp(&b.dist_sq))
                .then_with(|| a.unit.cmp(&b.unit))
        });
        state.candidates.truncate(MAX_UNIT_GLOWS);
    }

    let UnitGlowState {
        ref candidates,
        ref mut assigned,
        ..
    } = *state;
    assigned.clear();
    assigned.resize(candidates.len(), false);

    if !reset {
        // Pass 1: preserve existing `(entity, unit)` assignments in-place.
        for (_, glow, mut light, mut transform) in &mut lights {
            if let Some(idx) = candidates
                .iter()
                .enumerate()
                .find_map(|(idx, c)| (!assigned[idx] && c.unit == glow.unit).then_some(idx))
            {
                assigned[idx] = true;
                apply_unit_glow(&candidates[idx], &mut light, &mut transform);
            }
        }
        // Pass 2: reuse idle entities for newly prioritized units, or gate remaining slots off.
        for (_, mut glow, mut light, mut transform) in &mut lights {
            if candidates.iter().any(|c| c.unit == glow.unit) {
                continue;
            }
            if let Some(idx) = assigned.iter().position(|used| !*used) {
                assigned[idx] = true;
                glow.unit = candidates[idx].unit;
                apply_unit_glow(&candidates[idx], &mut light, &mut transform);
            } else {
                light.intensity = 0.0;
                light.shadow_maps_enabled = false;
            }
        }
    }

    // Pass 3: spawn entities only up to `candidates.len() <= MAX_UNIT_GLOWS`.
    for (idx, &used) in assigned.iter().enumerate() {
        if used {
            continue;
        }
        let candidate = &candidates[idx];
        let mut light = PointLight {
            shadow_maps_enabled: false,
            ..default()
        };
        let mut transform = Transform::default();
        apply_unit_glow(candidate, &mut light, &mut transform);
        commands.spawn((light, transform, AegisHoverGlow { unit: candidate.unit }));
    }
}

#[path = "moving/buildings.rs"]
pub(crate) mod buildings;
#[path = "moving/sky_mask.rs"]
pub(crate) mod sky_mask;
#[path = "moving/pryaha.rs"]
pub(crate) mod pryaha;
#[path = "moving/kupel.rs"]
pub(crate) mod kupel;

fn gate_open(active: bool, elapsed: f32) -> f32 {
    if active {
        if elapsed.is_finite() { (elapsed / 0.25).clamp(0.0, 1.0) } else { 1.0 }
    } else if elapsed.is_finite() { (1.0 - elapsed / 0.25).clamp(0.0, 1.0) } else { 0.0 }
}

fn segment_picture(frame: &sim_core::damage::Frame) -> Transform {
    let scalar = |v: fx::Fx| v.raw() as f32 / fx::ONE_RAW as f32;
    let vector = |v: sim_core::damage::V3| Vec3::new(scalar(v.x), scalar(v.y), scalar(v.z));
    let rotation = Quat::from_mat3(&Mat3::from_cols(
        vector(frame.x),
        vector(frame.y),
        vector(frame.z),
    ))
    .normalize();
    // Witness meshes are already scaled to world units and centred on the
    // attachment pivot by witness::build. Applying the frame scale and
    // subtracting the pivot again enlarges and displaces articulated parts.
    Transform::from_translation(vector(frame.base)).with_rotation(rotation)
}

type PoseBits = ([u32; 3], u32, [u32; 3], u32, bool);
type TangentBits = ([u32; 3], u32, [u32; 3]);
type HeadBits = ([u32; 4], [u32; 3]);
type ContactBits = ([u32; 3], [u32; 4]);
type SwingBits = ([u32; 3], [u32; 3], u32, u32, bool, Option<([u32; 3], u32)>);
type TransformBits = ([u32; 3], [u32; 4], [u32; 3]);
type SimFootSwing = (
    sim_core::gait::Contact,
    sim_core::gait::Contact,
    fx::Fx,
    fx::Fx,
    Option<(sim_core::damage::V3, fx::Fx)>,
    Option<bool>,
);

#[derive(Clone, Copy, Debug, PartialEq)]
struct SwingArc {
    from: Vec3,
    goal: Vec3,
    progress: f32,
    clearance: f32,
    ledge_mode: bool,
    pivot: Option<(Vec3, f32)>,
}

fn pose_bits(p: Pose) -> PoseBits {
    (
        p.pos.to_array().map(f32::to_bits),
        p.yaw.to_bits(),
        p.up.to_array().map(f32::to_bits),
        p.phase.to_bits(),
        p.alive,
    )
}

fn tangent_bits(t: PoseTangent) -> TangentBits {
    (
        t.vel.to_array().map(f32::to_bits),
        t.yaw_rate.to_bits(),
        t.up_rate.to_array().map(f32::to_bits),
    )
}

fn head_bits((rot, offset): (Quat, Vec3)) -> HeadBits {
    (
        rot.to_array().map(f32::to_bits),
        offset.to_array().map(f32::to_bits),
    )
}

fn contact_bits(c: Contact) -> ContactBits {
    (
        c.pos.to_array().map(f32::to_bits),
        c.rot.to_array().map(f32::to_bits),
    )
}

fn swing_bits(s: SwingArc) -> SwingBits {
    (
        s.from.to_array().map(f32::to_bits),
        s.goal.to_array().map(f32::to_bits),
        s.progress.to_bits(),
        s.clearance.to_bits(),
        s.ledge_mode,
        s.pivot
            .map(|(p, q)| (p.to_array().map(f32::to_bits), q.to_bits())),
    )
}

fn transform_bits(t: Transform) -> TransformBits {
    (
        t.translation.to_array().map(f32::to_bits),
        t.rotation.to_array().map(f32::to_bits),
        t.scale.to_array().map(f32::to_bits),
    )
}

#[derive(Clone, Copy, Debug, Eq)]
struct PoseStamp {
    generation: u64,
    kind: RangeUnitKind,
    studio: bool,
    articulated_siege: bool,
    prev_pose: Option<PoseBits>,
    cur_pose: PoseBits,
    pose_tangents: Option<(TangentBits, TangentBits)>,
    was_head: Option<HeadBits>,
    now_head: HeadBits,
    prev_pitch: i32,
    cur_pitch: i32,
    fraction_bits: Option<u32>,
    feet_epoch: u64,
    was_feet_epoch: u64,
    seg_epoch: u64,
    prev_arms_epoch: u64,
    crawler_idle: bool,
    crawler_cutter: [u32; 2],
    crawler_depth: u32,
    crawler_offset: [u32; 3],
    foundry_drum: bool,
    recoil_bits: [u32; 2],
    chassis_recoil_bits: u32,
    has_foundry_cannons: bool,
}

impl PartialEq for PoseStamp {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation
            && self.kind == other.kind
            && self.studio == other.studio
            && self.articulated_siege == other.articulated_siege
            && self.prev_pose == other.prev_pose
            && self.cur_pose == other.cur_pose
            && self.pose_tangents == other.pose_tangents
            && self.was_head == other.was_head
            && self.now_head == other.now_head
            && self.prev_pitch == other.prev_pitch
            && self.cur_pitch == other.cur_pitch
            && self.fraction_bits == other.fraction_bits
            && self.feet_epoch == other.feet_epoch
            && self.was_feet_epoch == other.was_feet_epoch
            && self.seg_epoch == other.seg_epoch
            && self.prev_arms_epoch == other.prev_arms_epoch
            && self.crawler_idle == other.crawler_idle
            && self.crawler_cutter == other.crawler_cutter
            && self.crawler_depth == other.crawler_depth
            && self.crawler_offset == other.crawler_offset
            && self.foundry_drum == other.foundry_drum
            && self.recoil_bits == other.recoil_bits
            && self.chassis_recoil_bits == other.chassis_recoil_bits
            && self.has_foundry_cannons == other.has_foundry_cannons
    }
}

#[derive(Default)]
struct UnitPoseCache {
    stamp: Option<PoseStamp>,
    witness_synced: bool,
    weapon_key: Option<(u64, bool, RangeUnitKind, u8, sim_core::damage::Frame, i32, i32)>,
    now_head: (Quat, Vec3),
    now_head_bits: Option<HeadBits>,
    sim_feet: Vec<(Option<sim_core::gait::Contact>, Option<SimFootSwing>)>,
    now_feet: Vec<Option<Contact>>,
    now_feet_bits: Vec<Option<ContactBits>>,
    now_swings: Vec<Option<SwingArc>>,
    feet_epoch: u64,
    was_feet_bits: Vec<Option<ContactBits>>,
    was_swings_bits: Vec<Option<SwingBits>>,
    was_foot_vels_bits: Vec<[u32; 3]>,
    was_feet_epoch: u64,
    seg_kind: Option<RangeUnitKind>,
    seg_studio: bool,
    seg_generation: u64,
    seg_turret: Vec<bool>,
    seg_frames: Vec<sim_core::damage::Frame>,
    seg_rigs: Vec<LegRig>,
    current_arms_bits: Option<Box<[TransformBits; 20]>>,
    seg_epoch: u64,
    has_prev_arms: bool,
    prev_arms_bits: Option<Box<[TransformBits; 20]>>,
    prev_arms_epoch: u64,
}

#[derive(Default)]
struct ActorFrame {
    pos: Vec3,
    hull: Quat,
    turret: Quat,
    turret_offset: Vec3,
    kind: usize,
    legs: Vec<gait::LegPose>,
    walker_segments: Vec<Transform>,
    cutter: (f32, f32),
    cutter_depth: f32,
    cutter_offset: Vec3,
    foundry_drum_pivot: Option<Vec3>,
    foundry_bore_pivot: Option<Vec3>,
    barrel_recoil: [f32; 2],
    has_foundry_cannons: bool,
    has_vehicle_suspension: bool,
    suspension_pitch: f32,
    suspension_roll: f32,
    suspension_heave: f32,
    track_distance: f32,
    load_heat: f32,
    barrel_heat: f32,
    shots_carbon: f32,
    unchanged: bool,
}
impl ActorFrame {
    fn transform(&self, witness: &Witness, rigs: &[Vec<LegRig>]) -> Transform {
        use render::model::polygon::series::rolling as rail;
        let wheel = |axle: f32| {
            let radius = 4.49 * (1. - render::model::polygon::series::RAIL_HEAD_Y / axle);
            Quat::from_rotation_z(-self.track_distance / radius)
        };
        let rotation = match witness.2 {
            Some(rail::WHEEL) => Some(wheel(8.)),
            Some(rail::LOW_WHEEL) => Some(wheel(7.)),
            Some(rail::WIDE_WHEEL) => Some(wheel(6.)),
            Some(rail::FAN) => Some(Quat::from_rotation_y(self.cutter.1)),
            Some(rail::CUTTER) => Some(Quat::from_rotation_x(self.cutter.1)),
            _ => None,
        };
        if let Some(rotation) = rotation {
            return Transform::from_translation(self.pos + self.hull * witness.1.translation)
                .with_rotation(self.hull * rotation);
        }
        if self.kind == RangeUnitKind::Crawler.index() {
            match witness.2 {
                Some(crate::witness::FOUNDRY_CRAWLER_DRUM_SEG) => {
                    if let Some(pivot) = self.foundry_drum_pivot {
                        let rotation = Quat::from_rotation_z(-self.cutter.1);
                        return Transform::from_translation(
                            self.pos + self.hull * (pivot - rotation * pivot),
                        )
                        .with_rotation(self.hull * rotation);
                    }
                    let (deployment, spin) = self.cutter;
                    let pivot = Vec3::new(70.0, 26.0, 0.0);
                    let rotation = Quat::from_rotation_z(-deployment * std::f32::consts::FRAC_PI_2)
                        * Quat::from_rotation_x(spin);
                    return Transform::from_translation(
                        self.pos + self.hull * (pivot - rotation * pivot)
                            - Vec3::Y * self.cutter_depth
                            + self.cutter_offset,
                    )
                    .with_rotation(self.hull * rotation);
                }
                Some(crate::witness::FOUNDRY_CRAWLER_MAST_SEG)
                    if self.foundry_bore_pivot.is_some() =>
                {
                    return Transform::from_translation(self.pos + self.cutter_offset)
                        .with_rotation(self.hull);
                }
                Some(crate::witness::FOUNDRY_CRAWLER_BORE_SEG) => {
                    if let Some(pivot) = self.foundry_bore_pivot {
                        let rotation = Quat::from_rotation_y(self.cutter.1);
                        return Transform::from_translation(
                            self.pos + self.hull * (pivot - rotation * pivot)
                                - Vec3::Y * self.cutter_depth
                                + self.cutter_offset,
                        )
                        .with_rotation(self.hull * rotation);
                    }
                }
                _ => {}
            }
        }
        let rotation = if witness.3 { self.turret } else { self.hull };
        let mut local = witness.1;
        if self.has_foundry_cannons && witness.3 && matches!(
            witness.2,
            Some(crate::witness::FOUNDRY_CANNON_0_SEG..=crate::witness::FOUNDRY_CANNON_1_SEG)
        ) {
            let index = witness.2.unwrap() - crate::witness::FOUNDRY_CANNON_0_SEG;
            local.translation.x -= self.barrel_recoil[index];
        } else if let Some(segment) = witness.2 {
            let mut posed_leg = false;
            if !self.legs.is_empty() {
                if let Some(kind_rigs) = rigs.get(self.kind) {
                    for (rig, leg) in kind_rigs.iter().zip(&self.legs) {
                        if let Some(role) = rig.role(segment) {
                            let part = leg.part(role);
                            local.translation = part.pos;
                            local.rotation = part.rot;
                            posed_leg = true;
                            break;
                        }
                    }
                }
            }
            if !posed_leg {
                if let Some(tr) = self.walker_segments.get(segment) {
                    let mut out = *tr;
                    if self.barrel_recoil[0] > 0.0
                        && self.kind == RangeUnitKind::ArtilleryTurretT3.index()
                        && segment == 0
                    {
                        out.translation -= out.rotation * (Vec3::X * self.barrel_recoil[0]);
                    }
                    return out;
                }
            }
        }
        local.translation = self.pos
            + if witness.3 {
                self.turret_offset
            } else {
                Vec3::ZERO
            }
            + rotation * local.translation;
        local.rotation = rotation * local.rotation;
        local
    }
}

// Keep the integral tick separate so long sessions retain sub-tick precision.
// A paused frame repeats the last displayed sample until a real single-step.
#[derive(Clone, Copy)]
struct AnimationTime {
    tick: u32,
    alpha: f32,
    stepped: bool,
}

impl AnimationTime {
    fn sample(previous: Option<Self>, tick: u32, fraction: f32, realtime: bool, paused: bool) -> Self {
        if let Some(last) = previous.filter(|last| paused && last.tick == tick) {
            return last;
        }
        let alpha = if tick == 0 {
            1.0
        } else {
            previous
                .filter(|last| last.tick == tick)
                .map_or(fraction, |last| last.alpha.max(fraction))
        };
        Self {
            tick,
            alpha,
            stepped: !realtime || paused,
        }
    }

    fn elapsed(self, start: Self) -> f32 {
        if self.tick < start.tick { return 0.0; }
        let ticks = self.tick - start.tick;
        (ticks as f32 + (self.alpha - start.alpha)).max(0.0) / sim_core::TICKS_PER_SECOND as f32
    }
}

#[derive(Clone, Copy, Default)]
struct Recoil {
    last: Option<(RangeUnitKind, u32)>,
    shot: Option<AnimationTime>,
    age: f32,
}

impl Recoil {
    fn observe(&mut self, kind: RangeUnitKind, fired: u32, enabled: bool, now: AnimationTime) -> f32 {
        let last = self.last.replace((kind, fired));
        if !enabled || self.shot.is_some_and(|start| start.tick > now.tick)
            || last.is_none_or(|(k, n)| k != kind || n > fired)
        {
            self.shot = None;
        } else if last != self.last {
            // A capture has only one sample per tick. Align that sample with
            // peak blowback. Live frames traverse the complete kick instead.
            let alpha = if now.stepped {
                now.alpha - BARREL_RECOIL_KICK_SEC * sim_core::TICKS_PER_SECOND as f32
            } else { 0.0 };
            self.shot = Some(AnimationTime { alpha, ..now });
            self.age = 0.0;
        }
        let Some(start) = self.shot else { return 0.0 };
        // Resuming a stepped sample may expose a smaller alpha in this tick.
        self.age = self.age.max(now.elapsed(start));
        let age = self.age;
        if age >= BARREL_RECOIL_WINDOW_SEC {
            self.shot = None;
        }
        barrel_recoil_displacement(recoil_stroke_for_kind(kind), age)
    }
}

#[derive(Clone, Copy, Default)]
struct BarrelThermal {
    last: Option<(RangeUnitKind, u32)>,
    heat: f32,
    carbon: f32,
}

fn barrel_heat_per_shot(kind: RangeUnitKind) -> f32 {
    match kind {
        RangeUnitKind::BehemothT3
        | RangeUnitKind::NimbusT4
        | RangeUnitKind::Artillery
        | RangeUnitKind::ArtilleryT2
        | RangeUnitKind::ArtilleryTurretT2
        | RangeUnitKind::ArtilleryTurretT3
        | RangeUnitKind::Fumarole
        | RangeUnitKind::RazlomT3 => 0.30,
        RangeUnitKind::Tank
        | RangeUnitKind::EidolonTank
        | RangeUnitKind::EclipseT1
        | RangeUnitKind::Meridian
        | RangeUnitKind::TurretT1
        | RangeUnitKind::TurretT2
        | RangeUnitKind::AegisVortexT1 => 0.24,
        RangeUnitKind::Commander | RangeUnitKind::Walker04 | RangeUnitKind::Strider => 0.18,
        RangeUnitKind::LightningTank => 0.14,
        _ => 0.16,
    }
}

impl BarrelThermal {
    /// Observe authoritative shot counter `fired` and simulation elapsed `dt` (`0.0` while paused).
    /// Returns `(barrel_heat, shots_carbon)` in `[0.0, 1.0]`. Strictly freezes when `dt == 0.0`
    /// and `fired` is unchanged.
    fn observe(&mut self, kind: RangeUnitKind, fired: u32, alive: bool, dt: f32) -> (f32, f32) {
        let prev = self.last.replace((kind, fired));
        let reset = prev.is_some_and(|(k, n)| k != kind || n > fired);
        if reset {
            self.heat = 0.0;
            self.carbon = 0.0;
        }
        if !alive {
            self.heat = 0.0;
            self.carbon = (1.0 - (-0.14 * fired as f32).exp()).clamp(0.0, 1.0);
            return (0.0, self.carbon);
        }
        if dt > 0.0 && self.heat > 0.0 {
            self.heat *= (-dt * 0.22).exp();
            if self.heat < 0.002 {
                self.heat = 0.0;
            }
        }
        if let Some((k, prev_fired)) = prev {
            if k == kind && fired > prev_fired {
                let delta = (fired - prev_fired).min(8) as f32;
                self.heat = (self.heat + delta * barrel_heat_per_shot(kind)).clamp(0.0, 1.0);
            }
        }
        self.carbon = (1.0 - (-0.14 * fired as f32).exp()).clamp(0.0, 1.0);
        (self.heat, self.carbon)
    }
}

const BARREL_RECOIL_KICK_SEC: f32 = 0.042;
const BARREL_RECOIL_WINDOW_SEC: f32 = 0.85;

/// Render-only physical barrel blowback + critically damped hydraulic recuperator
/// return curve. Pure function of simulation age (`age_sec`), so recoil freezes
/// cleanly mid-stroke when paused and never alters physics, hitboxes, or muzzles.
fn barrel_recoil_displacement(stroke: f32, age_sec: f32) -> f32 {
    if stroke <= 0.0 || !(0.0..BARREL_RECOIL_WINDOW_SEC).contains(&age_sec) {
        return 0.0;
    }
    if age_sec < BARREL_RECOIL_KICK_SEC {
        let u = (age_sec / BARREL_RECOIL_KICK_SEC).clamp(0.0, 1.0);
        let one_minus = 1.0 - u;
        stroke * (1.0 - one_minus * one_minus * one_minus)
    } else {
        let r = age_sec - BARREL_RECOIL_KICK_SEC;
        let disp = stroke * (-r * 5.6).exp() * (1.0 + 3.8 * r);
        let tail = ((BARREL_RECOIL_WINDOW_SEC - age_sec) / 0.18).clamp(0.0, 1.0);
        disp * tail * tail * (3.0 - 2.0 * tail)
    }
}

fn recoil_stroke_for_kind(kind: RangeUnitKind) -> f32 {
    match kind {
        RangeUnitKind::BehemothT3 => 2.8,
        RangeUnitKind::NimbusT4 => 2.6,
        RangeUnitKind::Artillery
        | RangeUnitKind::ArtilleryT2
        | RangeUnitKind::ArtilleryTurretT2
        | RangeUnitKind::ArtilleryTurretT3
        | RangeUnitKind::Fumarole => 2.2,
        RangeUnitKind::EclipseT1 => 1.7,
        RangeUnitKind::Tank
        | RangeUnitKind::EidolonTank
        | RangeUnitKind::Meridian
        | RangeUnitKind::TurretT1
        | RangeUnitKind::TurretT2 => 1.3,
        RangeUnitKind::AegisVortexT1 => 1.15,
        RangeUnitKind::LightningTank => 0.32,
        _ => 0.0,
    }
}

/// World-to-meter scale (`100 mm` voxels => `10` world units = `1.0 m`).
const SUSPENSION_WORLD_UNITS_PER_METER: f32 = 10.0;
/// Maximum acceleration squat / braking nose-dive pitch (`±2.6°`).
const SUSPENSION_MAX_PITCH_RAD: f32 = 2.6 * std::f32::consts::PI / 180.0;
/// Maximum turn centrifugal body roll (`±2.2°`).
const SUSPENSION_MAX_ROLL_RAD: f32 = 2.2 * std::f32::consts::PI / 180.0;
/// Maximum cannon recoil chassis kick (`<= 3.2°`).
const SUSPENSION_MAX_RECOIL_RAD: f32 = 3.2 * std::f32::consts::PI / 180.0;
/// Maximum micro-terrain rumble heave (`±0.03 m` = `±0.30` world units).
const SUSPENSION_MAX_HEAVE_UNITS: f32 = 0.03 * SUSPENSION_WORLD_UNITS_PER_METER;
const SUSPENSION_TOTAL_PITCH_MAX_RAD: f32 = 4.8 * std::f32::consts::PI / 180.0;
const SUSPENSION_TOTAL_ROLL_MAX_RAD: f32 = 4.0 * std::f32::consts::PI / 180.0;
const CHASSIS_RECOIL_KICK_SEC: f32 = 0.065;
const CHASSIS_RECOIL_WINDOW_SEC: f32 = 0.95;
const SUSPENSION_PITCH_ACCEL_GAIN: f32 = 0.055;
const SUSPENSION_ROLL_TURN_GAIN: f32 = 0.32;

/// Tracked, wheeled, and ground-skimming heavy vehicles that receive render-only
/// torsion-bar suspension pitch/roll/heave and cannon recoil rock. Legged walkers
/// (`has_legs`), stationary buildings/turrets, and airborne drones are excluded.
pub(super) fn has_vehicle_suspension(kind: RangeUnitKind, has_legs: bool) -> bool {
    !has_legs
        && matches!(
            kind,
            RangeUnitKind::Tank
                | RangeUnitKind::Artillery
                | RangeUnitKind::ArtilleryT2
                | RangeUnitKind::Crawler
                | RangeUnitKind::LightningTank
                | RangeUnitKind::EidolonTank
                | RangeUnitKind::EclipseT1
                | RangeUnitKind::AegisVortexT1
                | RangeUnitKind::BehemothT3
                | RangeUnitKind::NimbusT4
                | RangeUnitKind::Meridian
        )
}

fn chassis_recoil_peak_rad(kind: RangeUnitKind) -> f32 {
    let deg: f32 = match kind {
        RangeUnitKind::Artillery | RangeUnitKind::ArtilleryT2 => 3.1,
        RangeUnitKind::BehemothT3 | RangeUnitKind::NimbusT4 => 2.9,
        RangeUnitKind::EclipseT1
        | RangeUnitKind::Tank
        | RangeUnitKind::EidolonTank
        | RangeUnitKind::Meridian => 2.2,
        RangeUnitKind::AegisVortexT1 => 1.8,
        RangeUnitKind::LightningTank => 0.65,
        _ => 0.0,
    };
    (deg * std::f32::consts::PI / 180.0).min(SUSPENSION_MAX_RECOIL_RAD)
}

/// Smooth render-only cannon recoil chassis kick curve (radians, strictly `<= 3.2°`).
/// Pure function of simulation age (`age_sec`), freezing cleanly on pause.
fn chassis_recoil_kick_rad(kind: RangeUnitKind, age_sec: f32) -> f32 {
    let peak = chassis_recoil_peak_rad(kind);
    if peak <= 0.0 || !age_sec.is_finite() || !(0.0..CHASSIS_RECOIL_WINDOW_SEC).contains(&age_sec) {
        return 0.0;
    }
    if age_sec < CHASSIS_RECOIL_KICK_SEC {
        let u = (age_sec / CHASSIS_RECOIL_KICK_SEC).clamp(0.0, 1.0);
        let one_minus = 1.0 - u;
        (peak * (1.0 - one_minus * one_minus * one_minus))
            .clamp(-SUSPENSION_MAX_RECOIL_RAD, SUSPENSION_MAX_RECOIL_RAD)
    } else {
        let r = age_sec - CHASSIS_RECOIL_KICK_SEC;
        let wave = (-r * 4.4).exp() * (r * 6.8).cos();
        let tail = ((CHASSIS_RECOIL_WINDOW_SEC - age_sec) / 0.20).clamp(0.0, 1.0);
        let smooth_tail = tail * tail * (3.0 - 2.0 * tail);
        (peak * wave * smooth_tail).clamp(-SUSPENSION_MAX_RECOIL_RAD, SUSPENSION_MAX_RECOIL_RAD)
    }
}

impl Recoil {
    fn observe_chassis_kick(
        &mut self,
        kind: RangeUnitKind,
        fired: u32,
        enabled: bool,
        now: AnimationTime,
    ) -> f32 {
        let last = self.last.replace((kind, fired));
        if !enabled
            || chassis_recoil_peak_rad(kind) <= 0.0
            || self.shot.is_some_and(|start| start.tick > now.tick)
            || last.is_none_or(|(k, n)| k != kind || n > fired)
        {
            self.shot = None;
        } else if last != self.last {
            let alpha = if now.stepped {
                now.alpha - CHASSIS_RECOIL_KICK_SEC * sim_core::TICKS_PER_SECOND as f32
            } else {
                0.0
            };
            self.shot = Some(AnimationTime { alpha, ..now });
            self.age = 0.0;
        }
        let Some(start) = self.shot else {
            return 0.0;
        };
        self.age = self.age.max(now.elapsed(start));
        let age = self.age;
        if age >= CHASSIS_RECOIL_WINDOW_SEC {
            self.shot = None;
        }
        chassis_recoil_kick_rad(kind, age)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct SuspensionResponse {
    /// Forward-accel squat (+) / braking nose-dive (-) in radians, clamped to `±2.6°`.
    drive_pitch: f32,
    /// Centrifugal turn roll in radians (`+` leans right on left turn), clamped to `±2.2°`.
    drive_roll: f32,
    /// Directional cannon recoil pitch component (radians), magnitude `<= 3.2°`.
    recoil_pitch: f32,
    /// Directional cannon recoil roll component (radians), magnitude `<= 3.2°`.
    recoil_roll: f32,
    /// Micro-terrain rumble heave along hull up (world units, `<= ±0.30` = `±0.03 m`, `0` at rest).
    heave_units: f32,
    /// Normalized engine thermal/drive load `[0.0, 1.0]` for shader vent warmth.
    load_heat: f32,
}

impl SuspensionResponse {
    #[inline]
    fn total_pitch(self) -> f32 {
        (self.drive_pitch + self.recoil_pitch)
            .clamp(-SUSPENSION_TOTAL_PITCH_MAX_RAD, SUSPENSION_TOTAL_PITCH_MAX_RAD)
    }

    #[inline]
    fn total_roll(self) -> f32 {
        (self.drive_roll + self.recoil_roll)
            .clamp(-SUSPENSION_TOTAL_ROLL_MAX_RAD, SUSPENSION_TOTAL_ROLL_MAX_RAD)
    }

    #[inline]
    fn local_rotation(self) -> Quat {
        let pitch = self.total_pitch();
        let roll = self.total_roll();
        if pitch.abs() <= 1e-6 && roll.abs() <= 1e-6 {
            Quat::IDENTITY
        } else {
            (Quat::from_rotation_z(pitch) * Quat::from_rotation_x(roll)).normalize()
        }
    }
}

/// Deterministic, render-only damped torsion-bar suspension response computed solely from
/// causal pose/tangent history and `Recoil` kick. Guaranteed `0` at rest, dead, pinned,
/// paused-stationary, or on walkers/buildings, and `C^0` continuous across 50 ms tick bounds.
#[allow(clippy::too_many_arguments)]
fn evaluate_vehicle_suspension(
    unit_id: usize,
    kind: RangeUnitKind,
    has_legs: bool,
    pinned: bool,
    prev_prev: Option<&Pose>,
    prev: Option<&Pose>,
    cur: &Pose,
    m0: PoseTangent,
    m1: PoseTangent,
    pose_interpolating: bool,
    unit_t: f32,
    vis_pos: Vec3,
    base_hull: Quat,
    base_turret: Quat,
    recoil_kick_rad: f32,
) -> SuspensionResponse {
    if !has_vehicle_suspension(kind, has_legs) || !cur.alive || pinned {
        return SuspensionResponse::default();
    }
    let t = unit_t.clamp(0.0, 1.0);
    let w = t * t * (3.0 - 2.0 * t);

    let mut out = SuspensionResponse::default();
    if pose_interpolating {
        if let Some(p0) = prev.filter(|p| p.alive) {
            let d1 = cur.pos - p0.pos;
            if d1.length_squared() <= 1600.0 {
                let d0 = prev_prev
                    .filter(|pp| pp.alive && (p0.pos - pp.pos).length_squared() <= 1600.0)
                    .map_or(Vec3::ZERO, |pp| p0.pos - pp.pos);
                let f0 = Vec3::new(p0.yaw.cos(), 0.0, -p0.yaw.sin());
                let f1 = Vec3::new(cur.yaw.cos(), 0.0, -cur.yaw.sin());

                // Causal endpoint forward accelerations (u/tick^2):
                // m - d equals +0.5 * accel during smooth acceleration/deceleration and -d on hard stop.
                let a0 = if d0.length_squared() > 1e-8 || m0.vel.length_squared() > 1e-8 {
                    2.0 * (m0.vel - d0).dot(f0)
                } else {
                    0.0
                };
                let a1 = if d1.length_squared() > 1e-8 || m1.vel.length_squared() > 1e-8 {
                    2.0 * (m1.vel - d1).dot(f1)
                } else {
                    0.0
                };
                let d0_fwd = d0.dot(f0);
                let d1_fwd = d1.dot(f1);
                // Symmetric interior squat pulse on the initial launch-from-rest tick (0 at t=0 and t=1).
                let launch_pitch = if d0_fwd.abs() < 0.05
                    && m0.vel.length_squared() < 1e-6
                    && d1_fwd.abs() > 0.05
                {
                    let bell = 4.0 * t * (1.0 - t);
                    d1_fwd * SUSPENSION_PITCH_ACCEL_GAIN * 0.85 * bell
                } else {
                    0.0
                };
                let pitch0 = (a0 * SUSPENSION_PITCH_ACCEL_GAIN)
                    .clamp(-SUSPENSION_MAX_PITCH_RAD, SUSPENSION_MAX_PITCH_RAD);
                let pitch1 = (a1 * SUSPENSION_PITCH_ACCEL_GAIN)
                    .clamp(-SUSPENSION_MAX_PITCH_RAD, SUSPENSION_MAX_PITCH_RAD);
                out.drive_pitch = (pitch0 + (pitch1 - pitch0) * w + launch_pitch)
                    .clamp(-SUSPENSION_MAX_PITCH_RAD, SUSPENSION_MAX_PITCH_RAD);

                // Centrifugal turn roll: +v_fwd * yaw_rate leans toward the outside of the turn.
                let v0_fwd = m0.vel.dot(f0);
                let v1_fwd = m1.vel.dot(f1);
                let roll0 = (v0_fwd * m0.yaw_rate * SUSPENSION_ROLL_TURN_GAIN)
                    .clamp(-SUSPENSION_MAX_ROLL_RAD, SUSPENSION_MAX_ROLL_RAD);
                let roll1 = (v1_fwd * m1.yaw_rate * SUSPENSION_ROLL_TURN_GAIN)
                    .clamp(-SUSPENSION_MAX_ROLL_RAD, SUSPENSION_MAX_ROLL_RAD);
                out.drive_roll = (roll0 + (roll1 - roll0) * w)
                    .clamp(-SUSPENSION_MAX_ROLL_RAD, SUSPENSION_MAX_ROLL_RAD);

                // Terrain-locked micro-rumble heave (<= +-0.03 m = +-0.30 world units, strictly 0 at rest).
                let v_interp = m0.vel.lerp(m1.vel, t);
                let speed = Vec2::new(v_interp.x, v_interp.z).length();
                let move_t = ((speed - 0.05) / 0.80).clamp(0.0, 1.0);
                let move_gain = move_t * move_t * (3.0 - 2.0 * move_t);
                if move_gain > 0.0 {
                    let seed = (unit_id as f32) * 1.618_034;
                    let bump = 0.62 * (vis_pos.x * 0.42 + vis_pos.z * 0.37 + seed).sin()
                        + 0.38 * (vis_pos.x * 0.91 - vis_pos.z * 0.83 + seed * 1.73).sin();
                    out.heave_units = (bump * 0.26 * move_gain)
                        .clamp(-SUSPENSION_MAX_HEAVE_UNITS, SUSPENSION_MAX_HEAVE_UNITS);
                }

                let accel_mag = (a0 + (a1 - a0) * w).abs();
                let turn_mag = (m0.yaw_rate + (m1.yaw_rate - m0.yaw_rate) * t).abs();
                out.load_heat = (speed * 0.24 + accel_mag * 0.35 + turn_mag * 3.5).clamp(0.0, 1.0);
            }
        }
    }

    let kick = if recoil_kick_rad.is_finite() {
        recoil_kick_rad.clamp(-SUSPENSION_MAX_RECOIL_RAD, SUSPENSION_MAX_RECOIL_RAD)
    } else {
        0.0
    };
    if kick.abs() > 1e-6 {
        let local_fire = base_hull.inverse() * (base_turret * Vec3::X);
        let horiz = Vec2::new(local_fire.x, local_fire.z).normalize_or(Vec2::X);
        // Firing forward (+X) lifts nose (+pitch about +Z); firing right (+Z) rolls left (-roll about +X).
        out.recoil_pitch = kick * horiz.x;
        out.recoil_roll = -kick * horiz.y;
        out.load_heat = out
            .load_heat
            .max((kick.abs() / SUSPENSION_MAX_RECOIL_RAD).clamp(0.0, 1.0) * 0.85);
    }

    out
}

fn step_foundry_drum_spin(
    current: f32,
    dt: f32,
    intact: bool,
    mode: Option<sim_core::blast::economy::CrawlerToolMode>,
) -> (f32, bool) {
    use sim_core::blast::economy::CrawlerToolMode;
    if !intact {
        return (0.0, true);
    }
    if dt <= 0.0 {
        return (current, true);
    }
    let Some(mode) = mode else {
        return (current, true);
    };
    let rate = if mode == CrawlerToolMode::Drill {
        3.6
    } else {
        2.4
    };
    ((current + dt * rate) % std::f32::consts::TAU, false)
}

fn step_foundry_crawler_tools(
    cutter: &mut (f32, f32),
    cutter_depth: &mut f32,
    cutter_offset: &mut Vec3,
    dt: f32,
    t: f32,
    intact: bool,
    mode: Option<sim_core::blast::economy::CrawlerToolMode>,
    cutting: bool,
    current_bore: Option<(f32, Vec3)>,
    previous_bore: Option<(f32, Vec3)>,
) -> bool {
    use sim_core::blast::economy::CrawlerToolMode;
    if !intact {
        *cutter = (0.0, 0.0);
        *cutter_depth = 0.0;
        *cutter_offset = Vec3::ZERO;
        return true;
    }
    let idle = mode.is_none()
        && !cutting
        && cutter.0 == 0.0
        && *cutter_depth == 0.0
        && *cutter_offset == Vec3::ZERO;
    if dt <= 0.0 {
        return true;
    }
    if !idle {
        let (deployment, spin) = cutter;
        let target = if mode == Some(CrawlerToolMode::Drill) {
            1.0
        } else {
            0.0
        };
        *deployment += (target - *deployment).clamp(-dt * 1.5, dt * 1.5);
        let (next_spin, _) = step_foundry_drum_spin(*spin, dt, intact, mode);
        *spin = next_spin;
        if cutting {
            // Terrain already reflects this tick. Follow its real front;
            // do not cap descent to an unrelated render-time speed.
            *deployment = 1.0;
            if let Some((depth, offset)) = current_bore {
                let (old_depth, old_offset) = previous_bore.unwrap_or((depth, offset));
                *cutter_depth = old_depth + (depth - old_depth) * t;
                *cutter_offset = old_offset.lerp(offset, t);
            }
        } else {
            let target_depth = current_bore.map_or(0.0, |b| b.0) * *deployment;
            *cutter_depth += (target_depth - *cutter_depth).clamp(-dt * 80.0, dt * 80.0);
            let target_offset = current_bore.map_or(Vec3::ZERO, |b| b.1) * *deployment;
            let delta = target_offset - *cutter_offset;
            *cutter_offset += delta.clamp_length_max(dt * 80.0);
        }
    }
    idle
}

#[cfg(test)]
mod foundry_crawler_drum_pose_tests {
    use super::*;
    use sim_core::blast::economy::CrawlerToolMode;

    #[test]
    fn foundry_drum_rotates_around_local_z_without_tilt_or_offset() {
        let pivot = Vec3::new(14.5, 3.25, 0.0);
        let bore_pivot = Vec3::new(2.5, -6.25, 0.0);
        let hull = (Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.2)).normalize();
        let mut frame = ActorFrame {
            pos: Vec3::new(10.0, 2.0, -5.0),
            hull,
            kind: RangeUnitKind::Crawler.index(),
            cutter: (1.0, 0.0),
            cutter_depth: 12.0,
            cutter_offset: Vec3::new(3.0, 0.0, 4.0),
            foundry_drum_pivot: Some(pivot),
            foundry_bore_pivot: Some(bore_pivot),
            ..ActorFrame::default()
        };
        let witness = Witness(0, Transform::IDENTITY, Some(255), false);

        let rest = frame.transform(&witness, &[]);
        assert!((rest.translation - frame.pos).length() < 1e-5);
        assert!(rest.rotation.angle_between(frame.hull) < 1e-5);

        frame.cutter.1 = std::f32::consts::FRAC_PI_2;
        let spun = frame.transform(&witness, &[]);
        assert!((spun.transform_point(pivot) - (frame.pos + frame.hull * pivot)).length() < 1e-4);
        let axle = pivot + Vec3::Z * 5.0;
        assert!((spun.transform_point(axle) - (frame.pos + frame.hull * axle)).length() < 1e-4);
        let front = pivot + Vec3::X * 4.0;
        let down = frame.pos + frame.hull * (pivot - Vec3::Y * 4.0);
        assert!((spun.transform_point(front) - down).length() < 1e-4);

        frame.foundry_drum_pivot = None;
        let legacy = frame.transform(&witness, &[]);
        assert!((legacy.translation - spun.translation).length() > 1.0);
    }

    #[test]
    fn foundry_mast_and_bore_transforms_follow_offset_depth_and_y_spin() {
        let drum_pivot = Vec3::new(14.5, 3.25, 0.0);
        let bore_pivot = Vec3::new(2.5, -6.25, 0.0);
        let hull = (Quat::from_rotation_y(0.55) * Quat::from_rotation_x(0.15)).normalize();
        let pos = Vec3::new(12.0, 4.0, -8.0);
        let drum_w = Witness(0, Transform::IDENTITY, Some(255), false);
        let mast_w = Witness(0, Transform::IDENTITY, Some(254), false);
        let bore_w = Witness(0, Transform::IDENTITY, Some(253), false);

        // Rest identity for all three tools.
        let rest_frame = ActorFrame {
            pos,
            hull,
            kind: RangeUnitKind::Crawler.index(),
            foundry_drum_pivot: Some(drum_pivot),
            foundry_bore_pivot: Some(bore_pivot),
            ..ActorFrame::default()
        };
        for w in [&drum_w, &mast_w, &bore_w] {
            let tr = rest_frame.transform(w, &[]);
            assert!((tr.translation - pos).length() < 1e-5);
            assert!(tr.rotation.angle_between(hull) < 1e-5);
        }

        // Active Drill pose: mast follows only X/Z offset (no spin, no depth);
        // bore spins around local Y about bore_pivot, descends by depth, and translates by offset.
        let depth = 9.5;
        let offset = Vec3::new(3.25, 0.0, -4.5);
        let active = ActorFrame {
            pos,
            hull,
            kind: RangeUnitKind::Crawler.index(),
            cutter: (1.0, std::f32::consts::FRAC_PI_2),
            cutter_depth: depth,
            cutter_offset: offset,
            foundry_drum_pivot: Some(drum_pivot),
            foundry_bore_pivot: Some(bore_pivot),
            ..ActorFrame::default()
        };
        let mast = active.transform(&mast_w, &[]);
        assert!((mast.translation - (pos + offset)).length() < 1e-5);
        assert!(mast.rotation.angle_between(hull) < 1e-5);

        let bore = active.transform(&bore_w, &[]);
        let expected_tip = pos + hull * bore_pivot - Vec3::Y * depth + offset;
        assert!((bore.transform_point(bore_pivot) - expected_tip).length() < 1e-4);
        let spindle_top = bore_pivot + Vec3::Y * 5.0;
        assert!(
            (bore.transform_point(spindle_top) - (expected_tip + hull * (Vec3::Y * 5.0))).length()
                < 1e-4
        );
        // +X radial point rotated +pi/2 around local Y lands at -Z.
        let tooth = bore_pivot + Vec3::X * 3.0;
        let expected_tooth = expected_tip + hull * (Vec3::NEG_Z * 3.0);
        assert!((bore.transform_point(tooth) - expected_tooth).length() < 1e-4);
    }

    #[test]
    fn foundry_drum_spin_freezes_on_pause_and_resets_on_damage() {
        let (spin, idle) = step_foundry_drum_spin(0.0, 0.25, true, Some(CrawlerToolMode::Drill));
        assert!(spin > 0.0 && !idle);
        let (reclaim, idle) =
            step_foundry_drum_spin(0.0, 0.25, true, Some(CrawlerToolMode::Reclaim));
        assert!(reclaim > 0.0 && reclaim < spin && !idle);
        assert_eq!(
            step_foundry_drum_spin(spin, 0.0, true, Some(CrawlerToolMode::Drill)),
            (spin, true)
        );
        assert_eq!(step_foundry_drum_spin(spin, 0.25, true, None), (spin, true));
        assert_eq!(
            step_foundry_drum_spin(spin, 0.25, false, Some(CrawlerToolMode::Drill)),
            (0.0, true)
        );
        assert_eq!(
            step_foundry_drum_spin(spin, 0.0, false, Some(CrawlerToolMode::Drill)),
            (0.0, true)
        );
    }

    #[test]
    fn foundry_crawler_tools_state_descends_freezes_retracts_and_resets() {
        let mut cutter = (0.0, 0.0);
        let mut depth = 0.0;
        let mut offset = Vec3::ZERO;

        // Zero idle drift.
        assert!(step_foundry_crawler_tools(
            &mut cutter,
            &mut depth,
            &mut offset,
            0.25,
            0.5,
            true,
            None,
            false,
            None,
            None,
        ));
        assert_eq!(cutter, (0.0, 0.0));
        assert_eq!(depth, 0.0);
        assert_eq!(offset, Vec3::ZERO);

        // Active cutting immediately deploys and interpolates depth/offset from terrain front.
        assert!(!step_foundry_crawler_tools(
            &mut cutter,
            &mut depth,
            &mut offset,
            0.25,
            0.5,
            true,
            Some(CrawlerToolMode::Drill),
            true,
            Some((10.0, Vec3::new(4.0, 0.0, -2.0))),
            Some((6.0, Vec3::new(2.0, 0.0, 0.0))),
        ));
        assert_eq!(cutter.0, 1.0);
        assert!(cutter.1 > 0.0);
        assert!((depth - 8.0).abs() < 1e-5);
        assert!((offset - Vec3::new(3.0, 0.0, -1.0)).length() < 1e-5);

        // Pause freezes all tool state.
        let saved = (cutter, depth, offset);
        assert!(step_foundry_crawler_tools(
            &mut cutter,
            &mut depth,
            &mut offset,
            0.0,
            0.75,
            true,
            Some(CrawlerToolMode::Drill),
            true,
            Some((12.0, Vec3::new(6.0, 0.0, -4.0))),
            Some((10.0, Vec3::new(4.0, 0.0, -2.0))),
        ));
        assert_eq!((cutter, depth, offset), saved);

        // Switching to Reclaim retracts deployment, depth, and offset while still spinning.
        assert!(!step_foundry_crawler_tools(
            &mut cutter,
            &mut depth,
            &mut offset,
            0.25,
            1.0,
            true,
            Some(CrawlerToolMode::Reclaim),
            false,
            None,
            None,
        ));
        assert!(cutter.0 < 1.0);
        assert!(depth < saved.1);
        assert!(offset.length() < saved.2.length());

        // Damage resets every Foundry tool back to rest pose even at dt == 0.
        assert!(step_foundry_crawler_tools(
            &mut cutter,
            &mut depth,
            &mut offset,
            0.0,
            0.0,
            false,
            Some(CrawlerToolMode::Drill),
            true,
            Some((10.0, Vec3::new(4.0, 0.0, -2.0))),
            None,
        ));
        assert_eq!(cutter, (0.0, 0.0));
        assert_eq!(depth, 0.0);
        assert_eq!(offset, Vec3::ZERO);
    }

    #[test]
    fn recoil_freezes_at_fraction_and_resets_on_death_replacement_or_counter_reset() {
        let mut r = Recoil::default();
        let kind = RangeUnitKind::EclipseT1;
        let live = |tick, alpha| AnimationTime::sample(None, tick, alpha, true, false);
        assert_eq!(r.observe(kind, 3, true, live(20, 1.0)), 0.0);
        let now = live(21, 0.57);
        let hit = r.observe(kind, 4, true, now);
        assert!(hit > 0.0);
        let paused = AnimationTime::sample(Some(now), 21, 1.0, true, true);
        assert_eq!(paused.elapsed(now), 0.0);
        assert_eq!(r.observe(kind, 4, true, paused), hit);
        assert_eq!(r.observe(kind, 4, false, paused), 0.0);
        assert_eq!(r.observe(kind, 4, true, live(22, 1.0)), 0.0);
        assert_eq!(r.observe(kind, 0, true, live(23, 1.0)), 0.0);
        assert_eq!(r.observe(RangeUnitKind::NimbusT4, 1, true, live(24, 1.0)), 0.0);
    }

    #[test]
    fn recoil_unpause_and_first_tick_preserve_elapsed_time() {
        let start = AnimationTime::sample(None, 0, 0.0, true, false);
        let hit = AnimationTime::sample(Some(start), 1, 1.0, true, true);
        assert_eq!(hit.elapsed(start), 0.05);
        let mut r = Recoil::default();
        let k = RangeUnitKind::BehemothT3;
        r.observe(k, 0, true, start);
        let peak = r.observe(k, 1, true, hit);
        assert!(peak > 0.0);
        assert_eq!(
            r.observe(
                k,
                1,
                true,
                AnimationTime::sample(None, 1, 0.01, true, false)
            ),
            peak
        );
    }

    #[test]
    fn recoil_capture_and_single_step_hit_peak_while_live_kick_is_continuous() {
        let kind = RangeUnitKind::BehemothT3;
        let peak = recoil_stroke_for_kind(kind);
        for (rt, paused) in [(false, false), (true, true), (true, false)] {
            let mut r = Recoil::default();
            let start = AnimationTime::sample(None, 20, 1.0, rt, paused);
            r.observe(kind, 0, true, start);
            let hit = AnimationTime::sample(Some(start), 21, 1.0, rt, paused);
            let stroke = r.observe(kind, 1, true, hit);
            if rt && !paused {
                assert!(stroke < peak);
                assert_eq!(stroke, barrel_recoil_displacement(peak, 0.05));
            } else {
                assert!((stroke - peak).abs() < 1e-5);
            }
            let next = AnimationTime::sample(Some(hit), 22, 1.0, rt, paused);
            assert!(r.observe(kind, 1, true, next) < stroke);
        }
    }

    #[test]
    fn barrel_recoil_kicks_fast_returns_critically_damped_and_slides_along_turret_axis() {
        let stroke = recoil_stroke_for_kind(RangeUnitKind::BehemothT3);
        assert!(stroke > 2.0);
        assert_eq!(barrel_recoil_displacement(stroke, 0.0), 0.0);
        let peak = barrel_recoil_displacement(stroke, BARREL_RECOIL_KICK_SEC);
        assert!((peak - stroke).abs() < 1e-4);
        let mid = barrel_recoil_displacement(stroke, 0.18);
        let late = barrel_recoil_displacement(stroke, 0.45);
        assert!(mid < peak && mid > late && late > 0.0);
        assert_eq!(barrel_recoil_displacement(stroke, BARREL_RECOIL_WINDOW_SEC), 0.0);

        let turret_rot = (Quat::from_rotation_y(0.65) * Quat::from_rotation_z(0.22)).normalize();
        let frame = ActorFrame {
            pos: Vec3::new(100.0, 16.0, 200.0),
            hull: Quat::from_rotation_y(0.30),
            turret: turret_rot,
            turret_offset: Vec3::new(0.0, 4.0, 0.0),
            kind: RangeUnitKind::EclipseT1.index(),
            barrel_recoil: [1.5; 2],
            has_foundry_cannons: true,
            ..ActorFrame::default()
        };
        let turret_witness = Witness(0, Transform::IDENTITY, None, true);
        let cannon0_witness = Witness(
            0,
            Transform::IDENTITY,
            Some(crate::witness::FOUNDRY_CANNON_0_SEG),
            true,
        );
        let cannon1_witness = Witness(
            0,
            Transform::IDENTITY,
            Some(crate::witness::FOUNDRY_CANNON_1_SEG),
            true,
        );
        let tr_turret = frame.transform(&turret_witness, &[]);
        let tr_c0 = frame.transform(&cannon0_witness, &[]);
        let tr_c1 = frame.transform(&cannon1_witness, &[]);
        let expected_shift = -(turret_rot * (Vec3::X * 1.5));
        assert!((tr_turret.translation - Vec3::new(100.0, 20.0, 200.0)).length() < 1e-5);
        assert!(((tr_c0.translation - tr_turret.translation) - expected_shift).length() < 1e-5);
        assert!(((tr_c1.translation - tr_turret.translation) - expected_shift).length() < 1e-5);
        let mut frame = frame;
        frame.barrel_recoil[1] = 0.0;
        assert_eq!(frame.transform(&cannon1_witness, &[]), tr_turret);
        assert_eq!(frame.transform(&cannon0_witness, &[]), tr_c0);
        frame.has_foundry_cannons = false;
        frame.walker_segments.resize(253, Transform::from_xyz(8.0, 1.0, 3.0));
        assert_eq!(frame.transform(&cannon0_witness, &[]), frame.walker_segments[251]);
        assert_eq!(frame.transform(&cannon1_witness, &[]), frame.walker_segments[252]);
        assert_eq!(frame.transform(&turret_witness, &[]), tr_turret);
    }
}
/// Keep the previous shadow cells so replacement actors remove old silhouettes.
pub fn reset(v: &mut Visual) {
    *v = Visual {
        gpu_fragments: v.gpu_fragments,
        occupied: std::mem::take(&mut v.occupied),
        scratch: std::mem::take(&mut v.scratch),
        sort_cells: std::mem::take(&mut v.sort_cells),
        sort_scratch: std::mem::take(&mut v.sort_scratch),
        sort_counts: std::mem::take(&mut v.sort_counts),
        union_scratch: std::mem::take(&mut v.union_scratch),
        window: v.window,
        ..default()
    };
}
/// A staged raw window has no actor shadows. Reapply them without discarding
/// posed geometry caches, animation history or allocations of the live scene.
/// Scene replacement uses `reset` separately before publishing its window.
pub fn replace_terrain(v: &mut Visual) {
    v.occupied.clear();
    v.window = None;
}
/// A range contact as the picture uses it: the ankle point and the sole's
/// rotation, heading then tilt, the same composition as `footing::Sole`.
fn foot_of(c: &sim_core::gait::Contact) -> Contact {
    let f = |v: fx::Fx| v.to_f64_lossy() as f32;
    let normal = Vec3::new(f(c.normal.x), f(c.normal.y), f(c.normal.z))
        .try_normalize()
        .unwrap_or(Vec3::Y);
    Contact {
        pos: Vec3::new(f(c.pos.x), f(c.pos.y), f(c.pos.z)),
        rot: Quat::from_rotation_y(render::yaw_of(c.head))
            * Quat::from_rotation_arc(Vec3::Y, normal),
    }
}
fn foot_of_leg(foot: &sim_core::gait::Foot) -> Option<Contact> {
    let mut c = foot_of(foot.contact.as_ref()?);
    if let Some((_, _, progress, _)) = foot.swing_state() {
        let p = (progress.to_f64_lossy() as f32).clamp(0.0, 1.0);
        let pitch = gait::swing_ankle_pitch(p);
        if pitch != 0.0 {
            c.rot = (c.rot * Quat::from_rotation_z(pitch)).normalize();
        }
    }
    Some(c)
}
fn feet_of(u: &RangeUnit) -> Vec<Option<Contact>> {
    u.motion.feet.iter().map(foot_of_leg).collect()
}
fn swing_arc_of(foot: &sim_core::gait::Foot) -> Option<SwingArc> {
    let (from, goal, progress, clearance) = foot.swing_state()?;
    let f = |v: fx::Fx| v.to_f64_lossy() as f32;
    let from_pos = Vec3::new(f(from.pos.x), f(from.pos.y), f(from.pos.z));
    let goal_pos = Vec3::new(f(goal.pos.x), f(goal.pos.y), f(goal.pos.z));
    let moving_recovery = foot.support.reason == sim_core::gait::SupportReason::Moving;
    let pivot = (!moving_recovery)
        .then(|| foot.swing_pivot())
        .flatten()
        .map(|(p0, q0)| (Vec3::new(f(p0.x), f(p0.y), f(p0.z)), f(q0).clamp(0.0, 1.0)));
    Some(SwingArc {
        from: from_pos,
        goal: goal_pos,
        progress: f(progress).clamp(0.0, 1.0),
        clearance: f(clearance).max(0.0),
        ledge_mode: !moving_recovery && foot.swing_ledge_mode().unwrap_or(false),
        pivot,
    })
}
fn swings_of(u: &RangeUnit) -> Vec<Option<SwingArc>> {
    u.motion.feet.iter().map(swing_arc_of).collect()
}
fn template_rigs() -> &'static [Vec<LegRig>] {
    static RIGS: std::sync::OnceLock<Vec<Vec<LegRig>>> = std::sync::OnceLock::new();
    RIGS.get_or_init(|| {
        let templates: [voxel::unit::UnitBody; RangeUnitKind::COUNT] = [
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
            RangeUnit::of_kind(RangeUnitKind::Meridian, [0; 3]).body,
            RangeUnit::of_kind(RangeUnitKind::Iris, [0; 3]).body,
            RangeUnit::of_kind(RangeUnitKind::Fumarole, [0; 3]).body,
            RangeUnit::of_kind(RangeUnitKind::EclipseT1, [0; 3]).body,
            RangeUnit::of_kind(RangeUnitKind::AegisVortexT1, [0; 3]).body,
            RangeUnit::of_kind(RangeUnitKind::BehemothT3, [0; 3]).body,
            RangeUnit::of_kind(RangeUnitKind::NimbusT4, [0; 3]).body,
            voxel::unit::rail_loco(),
            voxel::unit::rail_wagon(),
            voxel::unit::rail_deck(1, 2),
            voxel::unit::rail_borer(),
            voxel::unit::rail_loader(),
            voxel::unit::rail_depot(2),
            voxel::unit::rail_field_factory(),
        ];
        templates
            .iter()
            .map(|b| gait::rigs_of(b, 0.01, &render::model::segment_frames(b, 0.01)))
            .collect()
    })
}
fn ensure_rigs(rigs: &mut Vec<Vec<LegRig>>) {
    if rigs.is_empty() {
        rigs.extend_from_slice(template_rigs());
    }
}
/// Bound single-tick (`50 ms`) visual ankle displacement on `planted -> planted`
/// reprojections and `swing -> planted` landings so any residual simulation step
/// never whips across the screen at unphysical speed, while leaving normal steps exact.
fn clamp_visual_foot_step(
    was_foot: Option<Contact>,
    prev_swing: Option<SwingArc>,
    now_foot: Contact,
    cur_swing: Option<SwingArc>,
    leg_len: f32,
    continuous_hull: bool,
) -> Contact {
    if !continuous_hull {
        return now_foot;
    }
    let Some(w) = was_foot else {
        return now_foot;
    };
    let max_step = if cur_swing.is_some() {
        (leg_len * 0.45).max(12.0)
    } else if prev_swing.is_some() {
        (leg_len * 0.40).max(10.0)
    } else {
        (leg_len * 0.25).max(6.0)
    };
    let delta = now_foot.pos - w.pos;
    let dist_sq = delta.length_squared();
    if dist_sq <= max_step * max_step {
        return now_foot;
    }
    let u = max_step / dist_sq.sqrt();
    Contact {
        pos: w.pos + delta * u,
        rot: w.rot.slerp(now_foot.rot, u),
    }
}
/// Sub-tick foot contact interpolation preserving exact `20 Hz` tick endpoints
/// (`t = 0` matches `was_foot`, `t = 1` matches `now_foot`) while evaluating
/// `sim-core`'s exact analytic `swing_point` curve (including ledge envelopes)
/// at `200 FPS`, smoothstep cross-fading mid-swing retargets without velocity
/// corners, and settling touchdowns monotonically without overshoot or whip.
/// Causal `C^1` foot position + end-velocity evaluator over one `50 ms` tick `t ∈ [0, 1]`.
/// Preserves exact `20 Hz` endpoints (`pos(0) == w.pos`, `pos(1) == now_pos`) while matching
/// incoming tick-boundary velocity `v0` (`pos'(0+) == v0`) and handing off exact analytical
/// swing velocity `v1` at `t = 1` (`0` on touchdown and stance).
fn interpolate_foot_pos_and_end_vel(
    was_pos: Vec3,
    was_vel: Vec3,
    prev_swing: Option<SwingArc>,
    now_pos: Vec3,
    cur_swing: Option<SwingArc>,
    t: f32,
) -> (Vec3, Vec3) {
    if let Some(arc) = cur_swing {
        let prev_p = match prev_swing {
            Some(old) if old.progress < arc.progress => old.progress.clamp(0.0, arc.progress),
            Some(old) => match arc.pivot {
                Some((_, q0)) if q0 < arc.progress && (arc.progress - q0) <= 0.35 => q0.max(0.0),
                _ if arc.progress <= 0.35 && old.progress > 0.50 => 0.0,
                _ => arc.progress.clamp(0.0, 1.0),
            },
            None => 0.0,
        };
        if arc.progress > prev_p + 1e-6 {
            let p0_arc = gait::swing_point_pivoted(
                arc.from,
                arc.goal,
                arc.clearance,
                arc.ledge_mode,
                arc.pivot,
                prev_p,
            );
            let p1_arc = gait::swing_point_pivoted(
                arc.from,
                arc.goal,
                arc.clearance,
                arc.ledge_mode,
                arc.pivot,
                arc.progress,
            );
            let d0_arc = gait::swing_arc_tick_deriv(
                arc.from,
                arc.goal,
                arc.clearance,
                arc.ledge_mode,
                arc.pivot,
                prev_p,
                arc.progress,
                false,
            );
            let d1_arc = gait::swing_arc_tick_deriv(
                arc.from,
                arc.goal,
                arc.clearance,
                arc.ledge_mode,
                arc.pivot,
                prev_p,
                arc.progress,
                true,
            );
            let r0 = was_pos - p0_arc;
            let r1 = now_pos - p1_arc;
            let v0_eff = if prev_swing.is_some() { was_vel } else { Vec3::ZERO };
            let max_m0 = (2.5 * (r1 - r0).length() + v0_eff.length() + d0_arc.length())
                .min(12.0)
                .max(0.05);
            let m_r1 = if r1.length_squared() > 1e-6 {
                (r1 - r0) * 0.25
            } else {
                Vec3::ZERO
            };
            let end_vel = d1_arc + m_r1;
            if t <= 0.0 {
                return (was_pos, end_vel);
            }
            if t >= 1.0 {
                return (now_pos, end_vel);
            }
            let t = t.clamp(0.0, 1.0);
            let q_t = prev_p + (arc.progress - prev_p) * t;
            let p_arc = gait::swing_point_pivoted(
                arc.from,
                arc.goal,
                arc.clearance,
                arc.ledge_mode,
                arc.pivot,
                q_t,
            );
            let res = gait::hermite_residual_vec3(r0, r1, v0_eff - d0_arc, m_r1, max_m0, t);
            return (p_arc + res, end_vel);
        }
        let chord = now_pos - was_pos;
        if chord.length_squared() <= 1e-10 {
            return (now_pos, Vec3::ZERO);
        }
        let v0_eff = if prev_swing.is_some() { was_vel } else { Vec3::ZERO };
        let end_vel = chord * 0.75;
        if t <= 0.0 {
            return (was_pos, end_vel);
        }
        if t >= 1.0 {
            return (now_pos, end_vel);
        }
        let t = t.clamp(0.0, 1.0);
        let max_m0 = (1.5 * chord.length() + v0_eff.length()).min(12.0).max(0.05);
        let res = gait::hermite_residual_vec3(
            Vec3::ZERO,
            Vec3::ZERO,
            v0_eff - chord,
            chord * -0.25,
            max_m0,
            t,
        );
        return (was_pos.lerp(now_pos, t) + res, end_vel);
    }
    if let Some(old) = prev_swing {
        let prev_p = old.progress.clamp(0.0, 1.0);
        if prev_p < 1.0 - 1e-5 && (now_pos - old.goal).length_squared() <= 8.0 * 8.0 {
            if t <= 0.0 {
                return (was_pos, Vec3::ZERO);
            }
            if t >= 1.0 {
                return (now_pos, Vec3::ZERO);
            }
            let t = t.clamp(0.0, 1.0);
            let q_t = prev_p + (1.0 - prev_p) * t;
            let p_arc = gait::swing_point_pivoted(
                old.from,
                old.goal,
                old.clearance,
                old.ledge_mode,
                old.pivot,
                q_t,
            );
            let p0_arc = gait::swing_point_pivoted(
                old.from,
                old.goal,
                old.clearance,
                old.ledge_mode,
                old.pivot,
                prev_p,
            );
            let d0_arc = gait::swing_arc_tick_deriv(
                old.from,
                old.goal,
                old.clearance,
                old.ledge_mode,
                old.pivot,
                prev_p,
                1.0,
                false,
            );
            let r0 = was_pos - p0_arc;
            let r1 = now_pos - old.goal;
            let max_m0 = (2.5 * (r1 - r0).length() + was_vel.length() + d0_arc.length())
                .min(12.0)
                .max(0.05);
            let res = gait::hermite_residual_vec3(r0, r1, was_vel - d0_arc, Vec3::ZERO, max_m0, t);
            let mut p = p_arc + res;
            p.y = p.y.max(was_pos.y.min(now_pos.y));
            return (p, Vec3::ZERO);
        }
    }
    if (now_pos - was_pos).length_squared() <= 1e-10 {
        return (now_pos, Vec3::ZERO);
    }
    if t <= 0.0 {
        return (was_pos, Vec3::ZERO);
    }
    if t >= 1.0 {
        return (now_pos, Vec3::ZERO);
    }
    let t = t.clamp(0.0, 1.0);
    let pos = Vec3::new(
        gait::hermite_monotone_scalar(was_pos.x, now_pos.x, was_vel.x, 0.0, t),
        gait::hermite_monotone_scalar(was_pos.y, now_pos.y, was_vel.y, 0.0, t),
        gait::hermite_monotone_scalar(was_pos.z, now_pos.z, was_vel.z, 0.0, t),
    );
    (pos, Vec3::ZERO)
}

fn interpolate_foot_contact(
    was_foot: Option<Contact>,
    was_vel: Vec3,
    prev_swing: Option<SwingArc>,
    now_foot: Contact,
    cur_swing: Option<SwingArc>,
    t: f32,
) -> Contact {
    if t >= 1.0 {
        return now_foot;
    }
    let Some(w) = was_foot else {
        return now_foot;
    };
    let (pos, _) =
        interpolate_foot_pos_and_end_vel(w.pos, was_vel, prev_swing, now_foot.pos, cur_swing, t);
    if let Some(arc) = cur_swing {
        let prev_p = match prev_swing {
            Some(old) if old.progress < arc.progress => old.progress.clamp(0.0, arc.progress),
            Some(old) => match arc.pivot {
                Some((_, q0)) if q0 < arc.progress && (arc.progress - q0) <= 0.35 => q0.max(0.0),
                _ if arc.progress <= 0.35 && old.progress > 0.50 => 0.0,
                _ => arc.progress.clamp(0.0, 1.0),
            },
            None => 0.0,
        };
        if arc.progress > prev_p + 1e-6 {
            if t <= 0.0 {
                return w;
            }
            let t = t.clamp(0.0, 1.0);
            let s = t * t * (3.0 - 2.0 * t);
            let q_t = prev_p + (arc.progress - prev_p) * t;
            let ease_0 = gait::swing_ease(prev_p);
            let ease_1 = gait::swing_ease(arc.progress);
            let ease_p = gait::swing_ease(q_t);
            let u_rot = if ease_1 > ease_0 + 1e-4 {
                ((ease_p - ease_0) / (ease_1 - ease_0)).clamp(0.0, 1.0)
            } else {
                s
            };
            let pitch_0 = prev_swing.map_or(0.0, |old| gait::swing_ankle_pitch(old.progress));
            let pitch_1 = gait::swing_ankle_pitch(arc.progress);
            let base_rot_0 = if pitch_0 != 0.0 {
                w.rot * Quat::from_rotation_z(-pitch_0)
            } else {
                w.rot
            };
            let base_rot_1 = if pitch_1 != 0.0 {
                now_foot.rot * Quat::from_rotation_z(-pitch_1)
            } else {
                now_foot.rot
            };
            let mut rot = base_rot_0.slerp(base_rot_1, u_rot);
            let pitch_t = gait::swing_ankle_pitch(q_t);
            if pitch_t != 0.0 {
                rot = (rot * Quat::from_rotation_z(pitch_t)).normalize();
            } else {
                rot = rot.normalize();
            }
            return Contact { pos, rot };
        }
    }
    if let Some(old) = prev_swing {
        if contact_bits(w) == contact_bits(now_foot) {
            return now_foot;
        }
        if t <= 0.0 {
            return w;
        }
        let t = t.clamp(0.0, 1.0);
        let s = t * t * (3.0 - 2.0 * t);
        let prev_p = old.progress.clamp(0.0, 1.0);
        let q_t = prev_p + (1.0 - prev_p) * t;
        let ease_0 = gait::swing_ease(prev_p);
        let ease_p = gait::swing_ease(q_t);
        let u_rot = if ease_0 < 0.92 {
            ((ease_p - ease_0) / (1.0 - ease_0)).clamp(0.0, 1.0)
        } else {
            s
        };
        let pitch_0 = gait::swing_ankle_pitch(prev_p);
        let base_rot_0 = if pitch_0 != 0.0 {
            w.rot * Quat::from_rotation_z(-pitch_0)
        } else {
            w.rot
        };
        let mut rot = base_rot_0.slerp(now_foot.rot, u_rot);
        let pitch_t = gait::swing_ankle_pitch(q_t);
        if pitch_t != 0.0 {
            rot = (rot * Quat::from_rotation_z(pitch_t)).normalize();
        } else {
            rot = rot.normalize();
        }
        return Contact { pos, rot };
    }
    if contact_bits(w) == contact_bits(now_foot) {
        return now_foot;
    }
    let s = t.clamp(0.0, 1.0);
    let s = s * s * (3.0 - 2.0 * s);
    Contact {
        pos,
        rot: w.rot.slerp(now_foot.rot, s),
    }
}
/// Share of the tick elapsed on this frame; a whole tick outside realtime.
fn fraction(scene: &Scene) -> f32 {
    scene.visual_fraction()
}
pub fn pose(u: &RangeUnit) -> Pose {
    let m = &u.motion;
    Pose {
        pos: Vec3::from(m.pos.map(|v| v.to_f64_lossy() as f32)),
        yaw: render::yaw_of(m.drive.head),
        up: Vec3::new(
            m.hull.up.x.to_f64_lossy() as f32,
            m.hull.up.y.to_f64_lossy() as f32,
            m.hull.up.z.to_f64_lossy() as f32,
        ),
        phase: gait::phase_of(m.phase),
        alive: u.status.alive,
    }
}
#[inline]
fn unit_drive_state(u: &RangeUnit) -> (bool, bool) {
    let m = &u.motion;
    (
        m.drive.vel != fx::Fx::ZERO || m.shove != sim_core::damage::V3::ZERO,
        m.drive.yaw_rate != 0,
    )
}
pub fn visible(u: &RangeUnit, previous: Option<&Pose>, scene: &Scene) -> Pose {
    let current = pose(u);
    let t = fraction(scene);
    previous.map_or(current, |p| gait::lerp(p, &current, t))
}
pub fn before(sim: &BlastRange, v: &mut Visual, window: &render::gas::TerrainWindow) {
    v.turret = Some(sim.turret.angle);
    v.battle_turrets = sim.battle.actors.iter().map(|a| a.turret.angle).collect();
    v.battle_heads = sim.units.iter().map(weapon_picture).collect();
    v.previous_arms = sim.units.iter().chain(std::iter::once(&sim.gun)).map(|u| {
        ((u.kind == RangeUnitKind::Walker04 && u.seg_frames.len() >= 30)
            || (u.kind == RangeUnitKind::Commander && u.seg_frames.len() >= 18))
            .then(|| std::array::from_fn(|i| segment_picture(&u.seg_frames[
                if u.kind == RangeUnitKind::Commander { 10 + i.min(7) } else if i < 16 { 10 + i } else { 26 + i - 16 }])))
    }).collect();
    v.gun_head = Some(weapon_picture(&sim.gun));
    v.previous_siege_pitches = sim.units.iter().chain(std::iter::once(&sim.gun)).map(|u| u.turret_pitch).collect();
    // When the GPU fragment instancer is active, `chunk.is_none()` pieces read
    // pre-wake poses directly from the persistent slot mirror, so `History` only
    // captures the `< 300` detached multi-material `chunk.is_some()` sections.
    let gpu_fragments = v.gpu_fragments;
    if gpu_fragments {
        let mut chunk_poses = Vec::new();
        sim.matter.debris.for_each_chunk_fragment(|_, f| {
            chunk_poses.push((
                f.id,
                super::fragments::pos([f.position.x, f.position.y, f.position.z]),
            ));
        });
        v.fragments.capture(chunk_poses.into_iter());
    } else {
        v.fragments.capture(
            sim.matter.debris.fragments.iter().map(|f| {
                (
                    f.id,
                    super::fragments::pos([f.position.x, f.position.y, f.position.z]),
                )
            }),
        );
    }
    let actors = sim
        .units
        .iter()
        .chain((!sim.battle_mode()).then_some(&sim.gun));
    let cur_poses: Vec<Pose> = actors.clone().map(pose).collect();
    let cur_driving: Vec<(bool, bool)> = actors.map(unit_drive_state).collect();
    v.previous_tangents.clear();
    v.previous_tangents.reserve(cur_poses.len());
    v.track_distances.resize(cur_poses.len(), 0.0);
    for (idx, &cur_p) in cur_poses.iter().enumerate() {
        let prev_p = v.previous.get(idx).copied();
        let prev_prev_p = v.prev_previous.get(idx).copied();
        let (was_trans, was_turn) = v
            .previous_driving
            .get(idx)
            .copied()
            .unwrap_or((false, false));
        let (now_trans, now_turn) = cur_driving[idx];
        let tangent = prev_p.map_or_else(PoseTangent::default, |p0| {
            PoseTangent::causal_split(
                prev_prev_p.as_ref(),
                &p0,
                &cur_p,
                was_trans && !now_trans,
                was_turn && !now_turn,
            )
        });
        v.previous_tangents.push(tangent);
        if let Some(p0) = prev_p.filter(|p| p.alive && cur_p.alive) {
            let step = cur_p.pos - p0.pos;
            if step.length_squared() <= 1600.0 {
                let fwd = Vec3::new(cur_p.yaw.cos(), 0.0, -cur_p.yaw.sin());
                v.track_distances[idx] += step.dot(fwd);
            } else {
                v.track_distances[idx] = 0.0;
            }
        } else if !cur_p.alive {
            v.track_distances[idx] = 0.0;
        }
    }
    v.prev_previous = std::mem::replace(&mut v.previous, cur_poses);
    v.previous_driving = cur_driving;
    v.previous_bores = sim.units.iter().enumerate().map(|(id, unit)| {
        let p = sim.crawler_bore_position(id)?;
        let tip = unit.world_pos(unit.crawler_bore_tip());
        Some(((tip[1] - p[1]).max(0) as f32,
            Vec3::new((p[0] - tip[0]) as f32, 0.0, (p[2] - tip[2]) as f32)))
    }).collect();
    if !v.previous_feet.is_empty() {
        ensure_rigs(&mut v.rigs);
    }
    let next_swings: Vec<Vec<Option<SwingArc>>> = sim
        .units
        .iter()
        .chain((!sim.battle_mode()).then_some(&sim.gun))
        .map(swings_of)
        .collect();
    let mut next_foot_vels: Vec<Vec<Vec3>> = Vec::with_capacity(next_swings.len());
    let next_feet: Vec<Vec<Option<Contact>>> = sim
        .units
        .iter()
        .chain((!sim.battle_mode()).then_some(&sim.gun))
        .enumerate()
        .map(|(idx, u)| {
            let raw_feet = feet_of(u);
            let Some(was_unit_feet) = v.previous_feet.get(idx) else {
                next_foot_vels.push(vec![Vec3::ZERO; raw_feet.len()]);
                return raw_feet;
            };
            let prev_pose_opt = v.prev_previous.get(idx).copied();
            let cur_pose_opt = v.previous.get(idx).copied();
            let was_unit_swings = v.previous_swings.get(idx).map(Vec::as_slice).unwrap_or(&[]);
            let was_unit_vels = v.previous_foot_vels.get(idx).map(Vec::as_slice).unwrap_or(&[]);
            let cur_unit_swings = next_swings.get(idx).map(Vec::as_slice).unwrap_or(&[]);
            let mut unit_end_vels = Vec::with_capacity(raw_feet.len());
            let clamped = raw_feet
                .into_iter()
                .enumerate()
                .map(|(j, opt_now)| {
                    let Some(now_foot) = opt_now else {
                        unit_end_vels.push(Vec3::ZERO);
                        return None;
                    };
                    let leg_len = u.motion.rigs().get(j).map_or(30.0, |rig| {
                        rig.l1.add(rig.l2).to_f64_lossy() as f32
                    });
                    let continuous_hull = match (prev_pose_opt, cur_pose_opt) {
                        (Some(p0), Some(p1)) => {
                            !(!p0.alive && p1.alive)
                                && (p1.pos - p0.pos).length_squared()
                                    <= (leg_len * 2.0).max(20.0).powi(2)
                        }
                        _ => false,
                    };
                    let was_foot = was_unit_feet.get(j).copied().flatten();
                    let prev_swing = was_unit_swings.get(j).copied().flatten();
                    let cur_swing = cur_unit_swings.get(j).copied().flatten();
                    let was_vel = was_unit_vels.get(j).copied().unwrap_or(Vec3::ZERO);
                    let clamped_now = clamp_visual_foot_step(
                        was_foot,
                        prev_swing,
                        now_foot,
                        cur_swing,
                        leg_len,
                        continuous_hull,
                    );
                    let end_vel = match was_foot {
                        Some(w) if continuous_hull => {
                            interpolate_foot_pos_and_end_vel(
                                w.pos,
                                was_vel,
                                prev_swing,
                                clamped_now.pos,
                                cur_swing,
                                1.0,
                            )
                            .1
                        }
                        _ => Vec3::ZERO,
                    };
                    unit_end_vels.push(end_vel);
                    Some(clamped_now)
                })
                .collect();
            next_foot_vels.push(unit_end_vels);
            clamped
        })
        .collect();
    v.previous_feet = next_feet;
    v.previous_swings = next_swings;
    v.previous_foot_vels = next_foot_vels;
    // An initialized clip can legitimately contain no actors. Re-enumerating
    // the whole army on every such tick makes empty camera sectors expensive.
    if v.window.is_none() && v.occupied.is_empty() {
        packed::pack_sorted(&cells(sim, window), &mut v.occupied);
    }
}
/// World cells the bodies occupy, for the terrain's shadow rays: the root
/// in its pose and every segment in the frame the simulation posed it in
/// (ADR-282), so a walker's legs and a tank's plates shade the ground
/// under them rather than only the high root far downsun.
#[cfg_attr(test, derive(Clone, Debug, PartialEq, Eq))]
struct Occupied {
    /// The body left the terrain window; its world cells must be rebuilt on
    /// re-entry because its pose or damage may have changed offscreen.
    hidden: bool,
    turret_delta: i32,
    turret_pitch: i32,
    pose: sim_core::damage::Frame,
    segments: Vec<sim_core::damage::Frame>,
    revision: u64,
    root_bits: Vec<u64>,
    segment_bits: Vec<Vec<u64>>,
    gone: Vec<bool>,
    // At native scale cache the sampled positions across camera shifts.
    // Scaled bodies keep compact world-grid runs in words instead.
    scaled: bool,
    world_cells: Vec<[i32; 3]>,
    bounds: Option<([i32; 3], [i32; 3])>,
    cells: Vec<usize>,
    words: Vec<(usize, u64)>,
    packed: bool,
}
impl Occupied {
    fn same_clip(&mut self, old: TerrainWindow, new: TerrainWindow) -> bool {
        if old.dims != new.dims {
            return false;
        }
        // Bounds are a camera optimization. Avoid adding a reduction to every
        // simulation tick when moving actors never need their clip compared.
        let (lo, hi) = *self.bounds.get_or_insert_with(|| {
            self.world_cells
                .iter()
                .fold(([i32::MAX; 3], [i32::MIN; 3]), |(lo, hi), p| {
                    (
                        std::array::from_fn(|a| lo[a].min(p[a])),
                        std::array::from_fn(|a| hi[a].max(p[a])),
                    )
                })
        });
        let contains = |w: TerrainWindow| w.holds(lo) && w.holds(hi);
        let excludes =
            |w: TerrainWindow| (0..3).any(|a| hi[a] < w.origin[a] || lo[a] >= w.span(a).end);
        // Toroidal addresses depend on dimensions and world position, not
        // the origin. Fully contained or fully excluded bodies keep theirs.
        (contains(old) && contains(new)) || (excludes(old) && excludes(new))
    }
    fn same_geometry(&self, u: &RangeUnit) -> bool {
        self.root_bits == u.body.vol.cols
            && self.gone == u.seg_gone
            && self.segment_bits.len() == u.body.segments.len()
            && self
                .segment_bits
                .iter()
                .zip(&u.body.segments)
                .all(|(bits, segment)| *bits == segment.body.vol.cols)
    }
}
fn unit_cells(u: &RangeUnit, window: &TerrainWindow, out: &mut Vec<usize>) {
    let end = [0, 1, 2].map(|i| window.span(i).end);
    u.occupied_world_rows(window.origin, end, |[x, y, z], until| {
        out.extend((x..until).filter_map(|i| window.index([i, y, z])));
    });
}

// A native 10 cm body has at most one world sample per cell on average.
// Retain those addresses across camera shifts for the serial radix path.
fn cache_native_cells(u: &RangeUnit, lo: [i32; 3], hi: [i32; 3], out: &mut Vec<[i32; 3]>) {
    u.occupied_world_rows(lo, hi.map(|v| v.saturating_add(1)), |[x, y, z], until| {
        out.extend((x..until).map(|i| [i, y, z]));
    });
}
pub(super) fn cells(sim: &BlastRange, window: &TerrainWindow) -> Vec<usize> {
    let mut out = Vec::new();
    for u in sim
        .units
        .iter()
        .chain((!sim.battle_mode()).then_some(&sim.gun))
    {
        unit_cells(u, window, &mut out);
    }
    out.sort_unstable();
    out.dedup();
    out
}
/// Populate both limits from the same clipped rows as material 15, including
/// the range gun. A rotated segment can exceed its forward-mapped box.
pub(super) fn write_initial_shadows(
    sim: &BlastRange,
    window: TerrainWindow,
    words: &mut [u32],
    tops: &mut [u16],
    highest: &mut i32,
) {
    let index = WindowIndex::new(window);
    let mut row = WindowRow::default();
    for i in cells(sim, &window) {
        if i >= row.end {
            row = index.row(i);
            *highest = (*highest).max(row.world_y + 1);
        }
        let top = &mut tops[row.column_base + (i - row.start)];
        *top = (*top).max((row.world_y + 1) as u16);
        let shift = (i % 8) * 4;
        words[i / 8] = (words[i / 8] & !(15 << shift)) | (15 << shift);
    }
}
fn radix_pass(input: &[usize], output: &mut [usize], counts: &mut [usize], shift: usize) {
    counts.fill(0);
    for &v in input {
        counts[(v >> shift) & (counts.len() - 1)] += 1;
    }
    let mut start = 0;
    for count in counts.iter_mut() {
        let n = *count;
        *count = start;
        start += n;
    }
    for &v in input {
        let bucket = (v >> shift) & (counts.len() - 1);
        output[counts[bucket]] = v;
        counts[bucket] += 1;
    }
}
fn sort_unique_cells(values: &mut Vec<usize>, scratch: &mut Vec<usize>, counts: &mut Vec<usize>) {
    if values.len() < 4096 || values.iter().any(|&v| v > u32::MAX as usize) {
        values.sort_unstable();
        values.dedup();
        return;
    }
    scratch.resize(values.len(), 0);
    counts.resize(1 << 16, 0);
    radix_pass(values, scratch, counts, 0);
    radix_pass(scratch, values, counts, 16);
    values.dedup();
}
/// A batch maps many voxels through one immutable window. The floor reciprocal
/// underestimates u32 division by at most one, so one remainder correction
/// exactly reproduces `%`, including non-power-of-two dimensions.
struct WindowIndex {
    window: TerrainWindow,
    reciprocal: [u64; 3],
    wrapped_origin: [usize; 3],
}

#[derive(Default)]
struct WindowRow {
    start: usize,
    end: usize,
    column_base: usize,
    world_y: i32,
    world_z: i32,
}

impl WindowIndex {
    fn new(window: TerrainWindow) -> Self {
        debug_assert!(window.origin.iter().all(|&a| a >= 0));
        Self {
            reciprocal: window.dims.map(|d| {
                if d == 0 {
                    0
                } else {
                    (1u64 << 32) / u64::from(d)
                }
            }),
            wrapped_origin: std::array::from_fn(|axis| {
                let dim = window.dims[axis] as usize;
                if dim == 0 { 0 } else { window.origin[axis] as usize % dim }
            }),
            window,
        }
    }
    #[inline]
    fn div_rem(n: u32, d: u32, reciprocal: u64) -> (u32, u32) {
        let quotient = (u64::from(n) * reciprocal) >> 32;
        let remainder = u64::from(n) - quotient * u64::from(d);
        if remainder >= u64::from(d) {
            ((quotient + 1) as u32, (remainder - u64::from(d)) as u32)
        } else {
            (quotient as u32, remainder as u32)
        }
    }
    fn index(&self, p: [i32; 3]) -> Option<usize> {
        self.window.holds(p).then(|| {
            let m = [0, 1, 2].map(|a| {
                Self::div_rem(p[a] as u32, self.window.dims[a], self.reciprocal[a]).1
            });
            (m[0] + self.window.dims[0] * (m[1] + self.window.dims[1] * m[2])) as usize
        })
    }

    #[inline]
    fn storage_coords(&self, index: usize) -> [usize; 3] {
        let [nx, ny, _] = self.window.dims;
        if let Ok(index) = u32::try_from(index) {
            let (yz, x) = Self::div_rem(index, nx, self.reciprocal[0]);
            let (z, y) = Self::div_rem(yz, ny, self.reciprocal[1]);
            [x as usize, y as usize, z as usize]
        } else {
            let yz = index / nx as usize;
            [index % nx as usize, yz % ny as usize, yz / ny as usize]
        }
    }

    #[inline]
    fn world_coord(&self, axis: usize, wrapped: usize) -> i32 {
        let origin = self.wrapped_origin[axis];
        let offset = if wrapped >= origin {
            wrapped - origin
        } else {
            wrapped + self.window.dims[axis] as usize - origin
        };
        self.window.origin[axis] + offset as i32
    }

    fn row(&self, cell: usize) -> WindowRow {
        let [x, y, z] = self.storage_coords(cell);
        let width = self.window.dims[0] as usize;
        let start = cell - x;
        WindowRow {
            start,
            end: start + width,
            column_base: z * width,
            world_y: self.world_coord(1, y),
            world_z: self.world_coord(2, z),
        }
    }
}
fn new_occupied(u: &RangeUnit, index: &WindowIndex, packed: bool) -> Occupied {
    let (lo, hi) = u.occupancy_bounds();
    let hidden =
        (0..3).any(|a| hi[a] < index.window.origin[a] || lo[a] >= index.window.span(a).end);
    let scaled = coverage::scaled(u);
    let mut world_cells = Vec::new();
    if !hidden && !scaled {
        cache_native_cells(u, lo, hi, &mut world_cells);
    }
    let mut cells = world_cells.iter().filter_map(|&p| index.index(p)).collect();
    let mut words = Vec::new();
    if scaled && !hidden {
        coverage::encode(u, index, &mut words);
    } else if packed {
        packed::pack(&mut cells, &mut words);
    }
    Occupied {
        hidden,
        turret_delta: u.turret_delta,
        turret_pitch: u.turret_pitch,
        pose: u.pose,
        segments: u.seg_frames.clone(),
        revision: u.revision,
        root_bits: u.body.vol.cols.clone(),
        segment_bits: u
            .body
            .segments
            .iter()
            .map(|s| s.body.vol.cols.clone())
            .collect(),
        gone: u.seg_gone.clone(),
        scaled,
        world_cells,
        bounds: scaled.then_some((lo, hi)),
        cells,
        words,
        packed,
    }
}
/// One actor owns its cache. Preparing it reads no other actor and does not
/// write terrain, GPU patches or the authoritative simulation.
fn update_occupied(
    u: &RangeUnit,
    old: &mut Occupied,
    index: &WindowIndex,
    previous_window: Option<TerrainWindow>,
    packed: bool,
) -> bool {
    let window = &index.window;
    let (lo, hi) = u.occupancy_bounds();
    if (0..3).any(|a| hi[a] < window.origin[a] || lo[a] >= window.origin[a] + window.dims[a] as i32)
    {
        old.hidden = true;
        old.cells.clear();
        old.words.clear();
        return false;
    }
    let changed = old.hidden
        || old.turret_delta != u.turret_delta
        || old.turret_pitch != u.turret_pitch
        || old.pose != u.pose
        || old.segments != u.seg_frames
        // Dents/heat update appearance but keep occupancy. Compare the small
        // packed geometry only when its revision changed.
        || (old.revision != u.revision && !old.same_geometry(u));
    if changed {
        old.world_cells.clear();
        old.scaled = coverage::scaled(u);
        if !old.scaled {
            cache_native_cells(u, lo, hi, &mut old.world_cells);
        }
        old.hidden = false;
        old.turret_delta = u.turret_delta;
        old.turret_pitch = u.turret_pitch;
        old.pose = u.pose;
        old.segments.clone_from(&u.seg_frames);
        // Pose changes do not require copying intact packed geometry.
        if old.revision != u.revision {
            old.root_bits.clone_from(&u.body.vol.cols);
            if old.segment_bits.len() != u.body.segments.len() {
                old.segment_bits
                    .resize_with(u.body.segments.len(), Vec::new);
            }
            for (bits, segment) in old.segment_bits.iter_mut().zip(&u.body.segments) {
                bits.clone_from(&segment.body.vol.cols);
            }
            old.gone.clone_from(&u.seg_gone);
        }
        old.bounds = old.scaled.then_some((lo, hi));
    }
    if changed
        || old.packed != packed
        || (previous_window != Some(*window)
            && previous_window.is_none_or(|was| !old.same_clip(was, *window)))
    {
        old.cells.clear();
        old.cells
            .extend(old.world_cells.iter().filter_map(|&p| index.index(p)));
        old.words.clear();
        if old.scaled {
            coverage::encode(u, index, &mut old.words);
        } else if packed {
            packed::pack(&mut old.cells, &mut old.words);
        }
        old.packed = packed;
    }
    old.revision = u.revision;
    changed
}
fn cached_words(
    sim: &BlastRange,
    window: &TerrainWindow,
    visual: &mut Visual,
    pool: Option<&bevy::tasks::TaskPool>,
) -> Vec<packed::Word> {
    let index = WindowIndex::new(*window);
    let previous_window = visual.window;
    let actor_count = sim.units.len() + usize::from(!sim.battle_mode());
    let actors = sim
        .units
        .iter()
        .chain((!sim.battle_mode()).then_some(&sim.gun));
    // Reuse Bevy's persistent pool; small rosters and standalone callers keep
    // the serial path. Scope results follow direct spawn order, not completion.
    let pool = pool.filter(|_| actor_count >= 4);
    // Two workers benefit from local packing on a small roster. With more
    // actors, the global radix sort still beats a serial merge on that pool.
    let packed = pool.is_some_and(|pool| {
        pool.thread_num() >= 4 || (pool.thread_num() >= 2 && actor_count <= 8)
    });
    let rebuilds = if visual.cached.len() != actor_count {
        visual.cached = if let Some(pool) = pool {
            pool.scope(|scope| {
                for u in actors.clone() {
                    let index = &index;
                    scope.spawn(async move { new_occupied(u, index, packed) });
                }
            })
        } else {
            actors
                .clone()
                .map(|u| new_occupied(u, &index, packed))
                .collect()
        };
        actor_count
    } else if let Some(pool) = pool {
        pool.scope(|scope| {
            for (u, old) in actors.clone().zip(&mut visual.cached) {
                let index = &index;
                scope.spawn(async move { update_occupied(u, old, index, previous_window, packed) });
            }
        })
        .into_iter()
        .filter(|rebuilt| *rebuilt)
        .count()
    } else {
        actors
            .zip(&mut visual.cached)
            .map(|(u, old)| update_occupied(u, old, &index, previous_window, packed))
            .filter(|rebuilt| *rebuilt)
            .count()
    };
    #[cfg(test)]
    {
        visual.occupancy_rebuilds += rebuilds;
    }
    #[cfg(not(test))]
    let _ = rebuilds;
    visual.window = Some(*window);
    let mut next = std::mem::take(&mut visual.scratch);
    next.clear();
    next.reserve(visual.occupied.len());
    // Do not expand a large actor to feed the small-roster radix path.
    // Pack any native-scale neighbours just once for a mixed union.
    let mixed = !packed && visual.cached.iter().any(|c| c.scaled && !c.words.is_empty());
    if mixed {
        for c in &mut visual.cached {
            if !c.scaled && c.words.is_empty() && !c.cells.is_empty() {
                packed::pack(&mut c.cells, &mut c.words);
            }
        }
    }
    if packed || mixed {
        packed::union_in(
            visual.cached.iter().map(|cached| cached.words.as_slice()),
            &mut next,
            pool,
            &mut visual.union_scratch,
        );
    } else {
        visual.sort_cells.clear();
        for cached in &visual.cached {
            visual.sort_cells.extend_from_slice(&cached.cells);
        }
        sort_unique_cells(
            &mut visual.sort_cells,
            &mut visual.sort_scratch,
            &mut visual.sort_counts,
        );
        packed::pack_sorted(&visual.sort_cells, &mut next);
    }
    next
}
pub(super) struct PreparedOccupancy {
    next: Vec<packed::Word>,
    shifted: bool,
}

pub(super) fn prepare_occupancy(
    sim: &BlastRange,
    window: TerrainWindow,
    v: &mut Visual,
) -> PreparedOccupancy {
    let shifted = v.window != Some(window);
    let next = cached_words(
        sim,
        &window,
        v,
        bevy::tasks::ComputeTaskPool::try_get().map(|pool| &**pool),
    );
    PreparedOccupancy { next, shifted }
}

pub(super) fn finish_occupancy(
    sim: &BlastRange,
    gas: &mut GasInput,
    v: &mut Visual,
    prepared: PreparedOccupancy,
) {
    let window = gas.window;
    let PreparedOccupancy { next, shifted } = prepared;
    gas.terrain_column_top
        .resize((window.dims[0] * window.dims[2]) as usize, 0);
    if !shifted && next == v.occupied {
        v.scratch = next;
        return;
    }
    let mut spans = Vec::new();
    let words = Arc::make_mut(&mut gas.terrain_words);
    let tops = &mut gas.terrain_column_top;
    let index = WindowIndex::new(window);
    // The mask merge visits ascending addresses. A whole row shares its
    // world Y/Z and column-top offset even when the window wraps in X.
    let mut row = WindowRow::default();
    // The ceiling can only rise until the volume is replaced. A replacement
    // forces shifted=true, visiting every occupied cell even at the same origin.
    let mut ceiling = gas.params.terrain_origin.w as i32;
    packed::visit_changes(&v.occupied, &next, shifted, |i, occupied| {
        if i >= row.end {
            row = index.row(i);
        }
        let x = i - row.start;
        let m = if occupied {
            ceiling = ceiling.max(row.world_y + 1);
            let top = &mut tops[row.column_base + x];
            *top = (*top).max((row.world_y + 1) as u16);
            15
        } else {
            let p = [index.world_coord(0, x), row.world_y, row.world_z];
            surface_material(sim, p, sim_core::blast::material(&sim.world, p))
        };
        let shift = (i % 8) * 4;
        let word = &mut words[i / 8];
        let new = (*word & !(15 << shift)) | (m << shift);
        if new == *word {
            return;
        }
        *word = new;
        // Changed addresses are already ordered, including duplicates.
        append_dirty_word(&mut spans, i / 8);
    });
    gas.params.terrain_origin.w = ceiling as f32;
    gas.publish_occupancy(spans);
    v.scratch = std::mem::replace(&mut v.occupied, next);
}

pub fn occupancy(sim: &BlastRange, gas: &mut GasInput, v: &mut Visual) {
    let prepared = prepare_occupancy(sim, gas.window, v);
    finish_occupancy(sim, gas, v, prepared);
}

/// Coalesce the ordered dirty words as they are emitted by the cell merge.
/// Matches sorting/deduplicating first, including the existing 16-word gap.
fn append_dirty_word(spans: &mut Vec<std::ops::Range<usize>>, word: usize) {
    if let Some(last) = spans.last_mut() {
        debug_assert!(word >= last.end - 1, "dirty words must be ordered");
        if word < last.end {
            return;
        }
        if word <= last.end + 16 {
            last.end = word + 1;
            return;
        }
    }
    spans.push(word..word + 1);
}
pub(super) fn weapon_picture(u: &RangeUnit) -> (Quat, Vec3) {
    let f = if u.kind == RangeUnitKind::Walker04 { u.pose }
        else { u.root_frame(usize::from(u.body.turret_y)) };
    let vec = |v: sim_core::damage::V3| {
        Vec3::new(
            v.x.to_f64_lossy() as f32,
            v.y.to_f64_lossy() as f32,
            v.z.to_f64_lossy() as f32,
        )
    };
    (
        Quat::from_mat3(&Mat3::from_cols(vec(f.x), vec(f.y), vec(f.z))).normalize(),
        vec(f.base.sub(u.pose.base)),
    )
}
/// Express a birth-tick muzzle point and barrel axis in the unit's local weapon frame
/// so multi-frame muzzle flashes stay locked to moving, recoiling barrels across ticks.
pub(super) fn muzzle_local_frame(u: &RangeUnit, at: Vec3, axis: Vec3) -> (Vec3, Vec3) {
    let now = weapon_picture(u);
    let inv = now.0.inverse();
    (inv * (at - pose(u).pos - now.1), (inv * axis).normalize_or(Vec3::X))
}

/// Transform a birth-captured local muzzle offset & axis into the interpolated weapon frame.
pub(super) fn visible_muzzle_frame(
    scene: &Scene,
    v: &Visual,
    id: usize,
    local: Vec3,
    local_axis: Vec3,
    fallback_at: Vec3,
    fallback_axis: Vec3,
) -> (Vec3, Vec3) {
    let Some(u) = scene.sim.units.get(id) else {
        return (fallback_at, fallback_axis);
    };
    let now = weapon_picture(u);
    let was = v.battle_heads.get(id).copied().unwrap_or(now);
    let f = fraction(scene);
    let rot = was.0.slerp(now.0, f);
    let world_axis = (rot * local_axis).normalize_or(fallback_axis);
    let centre = visible(u, v.previous.get(id), scene).pos + was.1.lerp(now.1, f);
    let displacement = v
        .recoil
        .get(id)
        .filter(|r| r.shot.is_some())
        .map_or(0.0, |r| {
            barrel_recoil_displacement(recoil_stroke_for_kind(u.kind), r.age)
        });
    (centre + rot * local - world_axis * displacement, world_axis)
}
pub(super) fn visible_gun_frame(scene: &Scene, visual: &Visual) -> (Quat, Vec3) {
    let now = weapon_picture(&scene.sim.gun);
    let was = visual.gun_head.unwrap_or(now);
    let t = fraction(scene);
    (was.0.slerp(now.0, t), was.1.lerp(now.1, t))
}
pub fn animate(
    scene: Res<Scene>,
    mut v: ResMut<Visual>,
    mut query: Query<(Ref<Witness>, &mut Transform)>,
) {
    ensure_rigs(&mut v.rigs);
    let live_playback = scene.realtime && !scene.paused;
    let t = fraction(&scene);
    let has_any_witness = !query.is_empty();
    let Visual {
        previous,
        prev_previous,
        previous_tangents,
        previous_driving,
        previous_feet,
        previous_swings,
        previous_foot_vels,
        previous_bores,
        battle_heads,
        previous_arms,
        previous_siege_pitches,
        rigs,
        frame_poses,
        pose_caches,
        #[cfg(test)]
        pose_rebuilds,
        cutter_clock,
        cutters,
        cutter_depths,
        cutter_offsets,
        recoil_generation,
        recoil,
        chassis_recoil,
        barrel_thermal,
        track_distances,
        ..
    } = &mut *v;
    let unit_count = scene.sim.units.len();
    frame_poses.resize_with(unit_count, ActorFrame::default);
    pose_caches.resize_with(unit_count, UnitPoseCache::default);
    cutters.resize(unit_count, (0.0, 0.0));
    cutter_depths.resize(unit_count, 0.0);
    cutter_offsets.resize(unit_count, Vec3::ZERO);
    if *recoil_generation != Some(scene.generation) {
        *recoil_generation = Some(scene.generation);
        recoil.clear();
        chassis_recoil.clear();
        barrel_thermal.clear();
    }
    recoil.resize(unit_count, Recoil::default());
    chassis_recoil.resize(unit_count, Recoil::default());
    barrel_thermal.resize(unit_count, BarrelThermal::default());
    let previous_time = cutter_clock.filter(|(generation, _)| *generation == scene.generation)
        .map(|(_, time)| time);
    let clock = AnimationTime::sample(previous_time, scene.sim.tick, t, scene.realtime, scene.paused);
    let dt = previous_time.map_or(0.0, |previous| clock.elapsed(previous));
    *cutter_clock = Some((scene.generation, clock));
    for (i, u) in scene.sim.units.iter().enumerate() {
        let frame = &mut frame_poses[i];
        let cache = &mut pose_caches[i];
        let kind_idx = u.kind.index();
        let cur_pose = pose(u);
        let cur_pose_bits = pose_bits(cur_pose);
        let prev_pose_opt = previous.get(i).copied();
        let prev_pose_bits = prev_pose_opt.map(pose_bits);
        let pose_interpolating = prev_pose_opt.is_some_and(|prev| {
            !(!prev.alive && cur_pose.alive)
                && (cur_pose.pos - prev.pos).length_squared() <= 1600.0
                && pose_bits(prev) != cur_pose_bits
        });
        let (pose_tangents, pose_tangents_bits) =
            if pose_interpolating && prev_pose_opt.is_some_and(|prev| prev.alive && cur_pose.alive)
            {
            if let Some(&m0) = previous_tangents.get(i) {
                let prev = prev_pose_opt.unwrap();
                let prev_prev = prev_previous.get(i);
                let (was_trans, was_turn) =
                    previous_driving.get(i).copied().unwrap_or((false, false));
                let (now_trans, now_turn) = unit_drive_state(u);
                let m1 = PoseTangent::causal_split(
                    prev_prev,
                    &prev,
                    &cur_pose,
                    was_trans && !now_trans,
                    was_turn && !now_turn,
                );
                (Some((m0, m1)), Some((tangent_bits(m0), tangent_bits(m1))))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        let studio = u.authored_template().is_some() && !u.seg_frames.is_empty();
        let w_key = (
            scene.generation,
            studio,
            u.kind,
            u.body.turret_y,
            u.pose,
            u.turret_delta,
            u.turret_pitch,
        );
        if cache.weapon_key != Some(w_key) {
            let computed = weapon_picture(u);
            cache.weapon_key = Some(w_key);
            cache.now_head = computed;
            cache.now_head_bits = Some(head_bits(computed));
        }
        let now = cache.now_head;
        let now_head_bits = cache.now_head_bits.unwrap();
        let was_opt = battle_heads.get(i).copied();
        let was_head_bits = was_opt.map(head_bits);
        let head_interpolating = was_head_bits.is_some_and(|w| w != now_head_bits);

        let cur_pitch = u.turret_pitch;
        let articulated_siege = u.articulated_siege();
        let prev_pitch = if articulated_siege {
            previous_siege_pitches.get(i).copied().unwrap_or(cur_pitch)
        } else {
            cur_pitch
        };
        let pitch_interpolating = prev_pitch != cur_pitch;

        let foundry_tools = if u.kind == RangeUnitKind::Crawler {
            u.authored_template()
                .and_then(crate::witness::foundry_crawler_tools)
        } else {
            None
        };
        let foundry_drum_pivot = foundry_tools.map(crate::witness::FoundryCrawlerTools::drum_pivot);
        let foundry_bore_pivot = foundry_tools.map(crate::witness::FoundryCrawlerTools::bore_pivot);
        let has_foundry_cannons = u.status.alive
            && u.authored_template()
                .and_then(crate::witness::foundry_cannons)
                .is_some();
        let cur_fired = scene.sim.battle.actors.get(i).map_or(0, |a| a.fired);
        let (barrel_heat, shots_carbon) =
            barrel_thermal[i].observe(u.kind, cur_fired, u.status.alive, dt);
        frame.barrel_heat = barrel_heat;
        frame.shots_carbon = shots_carbon;
        let displacement = recoil[i].observe(
            u.kind, cur_fired, u.status.alive && u.status.weapon
                && (has_foundry_cannons || articulated_siege),
            clock,
        );
        // A disconnected barrel can remain visible until the mesh job finishes.
        // Never translate a severed shell or a real Studio segment numbered 251/252.
        let barrel_recoil = std::array::from_fn(|barrel| {
            if displacement > 0.0 && u.barrel_connected(barrel) { displacement } else { 0.0 }
        });
        let recoil_bits = barrel_recoil.map(f32::to_bits);
        let crawler_idle = if foundry_tools.is_some() {
            let active = u.status.alive;
            let mode = active.then(|| scene.sim.crawler_tool_mode(i)).flatten();
            let cutting = active && scene.sim.crawler_bore_cutting(i);
            let current_bore = active
                .then(|| {
                    let tip = u.world_pos(u.crawler_bore_tip());
                    scene.sim.crawler_bore_position(i).map(|p| {
                        (
                            (tip[1] - p[1]).max(0) as f32,
                            Vec3::new((p[0] - tip[0]) as f32, 0.0, (p[2] - tip[2]) as f32),
                        )
                    })
                })
                .flatten();
            let previous_bore = previous_bores.get(i).copied().flatten();
            step_foundry_crawler_tools(
                &mut cutters[i],
                &mut cutter_depths[i],
                &mut cutter_offsets[i],
                dt,
                t,
                active,
                mode,
                cutting,
                current_bore,
                previous_bore,
            )
        } else if u.kind == RangeUnitKind::Crawler && u.authored_template().is_none() {
            use sim_core::blast::economy::CrawlerToolMode;
            let mode = scene.sim.crawler_tool_mode(i);
            let cutting = scene.sim.crawler_bore_cutting(i);
            let idle = mode.is_none()
                && !cutting
                && cutters[i].0 == 0.0
                && cutter_depths[i] == 0.0
                && cutter_offsets[i] == Vec3::ZERO;
            if !idle {
                let (deployment, spin) = &mut cutters[i];
                let target = if mode == Some(CrawlerToolMode::Drill) {
                    1.0
                } else {
                    0.0
                };
                *deployment += (target - *deployment).clamp(-dt * 1.5, dt * 1.5);
                if let Some(mode) = mode {
                    *spin = (*spin
                        + dt * if mode == CrawlerToolMode::Drill {
                            7.0
                        } else {
                            4.5
                        })
                        % std::f32::consts::TAU;
                }
                let tip = u.world_pos(u.crawler_bore_tip());
                let current_bore = scene.sim.crawler_bore_position(i).map(|p| {
                    (
                        (tip[1] - p[1]).max(0) as f32,
                        Vec3::new((p[0] - tip[0]) as f32, 0.0, (p[2] - tip[2]) as f32),
                    )
                });
                if cutting {
                    // Terrain already reflects this tick. Follow its real front;
                    // do not cap descent to an unrelated render-time speed.
                    *deployment = 1.0;
                    if let Some((depth, offset)) = current_bore {
                        let (old_depth, old_offset) = previous_bores
                            .get(i)
                            .copied()
                            .flatten()
                            .unwrap_or((depth, offset));
                        cutter_depths[i] = old_depth + (depth - old_depth) * t;
                        cutter_offsets[i] = old_offset.lerp(offset, t);
                    }
                } else {
                    let target_depth = current_bore.map_or(0.0, |b| b.0) * *deployment;
                    cutter_depths[i] +=
                        (target_depth - cutter_depths[i]).clamp(-dt * 80.0, dt * 80.0);
                    let target_offset = current_bore.map_or(Vec3::ZERO, |b| b.1) * *deployment;
                    let delta = target_offset - cutter_offsets[i];
                    cutter_offsets[i] += delta.clamp_length_max(dt * 80.0);
                }
            }
            idle
        } else if u.kind.rail_car() && cur_pose.alive {
            // Use the same interpolated simulation clock as the crawler.
            // A stopped borer holds its angle. Pausing freezes both drives.
            let rate = match u.kind {
                RangeUnitKind::RailLoco => 5.0,
                RangeUnitKind::RailBorer => {
                    use sim_core::blast::rail::TrainState;
                    let boring = scene.sim.consist_of(i).is_some_and(|tid| {
                        if let Some(rails) = &scene.sim.rails {
                            rails.trains.get(usize::from(tid)).and_then(Option::as_ref)
                                .is_some_and(|t| t.state == TrainState::Boring)
                        } else {
                            scene.sim.published_rail.as_ref().is_some_and(|rails| {
                                rails.trains.iter().any(|t| t.id == tid && t.state == TrainState::Boring)
                            })
                        }
                    });
                    if boring { 1.55 } else { 0. }
                }
                _ => 0.,
            };
            cutters[i].1 = (cutters[i].1 + rate * dt).rem_euclid(std::f32::consts::TAU);
            rate == 0. || dt == 0.
        } else {
            true
        };
        let crawler_cutter = [cutters[i].0.to_bits(), cutters[i].1.to_bits()];
        let crawler_depth = cutter_depths[i].to_bits();
        let crawler_offset = cutter_offsets[i].to_array().map(f32::to_bits);

        let has_arms = (u.kind == RangeUnitKind::Walker04 && u.seg_frames.len() >= 30)
            || (u.kind == RangeUnitKind::Commander && u.seg_frames.len() >= 18);
        let arms_interpolating = if studio || has_arms {
            let seg_layout_changed = cache.seg_kind != Some(u.kind)
                || cache.seg_studio != studio
                || cache.seg_generation != scene.generation
                || cache.seg_turret.len() != u.body.segments.len();
            if seg_layout_changed {
                cache.seg_generation = scene.generation;
                cache.seg_turret.clear();
                cache.seg_turret.extend(
                    render::model::segment_frames(&u.body, 0.01)
                        .into_iter()
                        .map(|f| f.turret),
                );
                cache.seg_rigs = if studio {
                    gait::rigs_of(
                        &u.body,
                        0.01,
                        &render::model::segment_frames(&u.body, 0.01),
                    )
                } else {
                    Vec::new()
                };
            }
            if seg_layout_changed || cache.seg_frames != u.seg_frames {
                cache.seg_kind = Some(u.kind);
                cache.seg_studio = studio;
                cache.seg_frames.clone_from(&u.seg_frames);
                let computed = has_arms.then(|| {
                    std::array::from_fn(|k| {
                        let idx = if u.kind == RangeUnitKind::Commander {
                            10 + k.min(7)
                        } else if k < 16 {
                            10 + k
                        } else {
                            26 + k - 16
                        };
                        transform_bits(segment_picture(&u.seg_frames[idx]))
                    })
                });
                cache.current_arms_bits = computed.map(Box::new);
                cache.seg_epoch = cache.seg_epoch.wrapping_add(1);
            }
            if has_arms {
                match previous_arms.get(i).and_then(Option::as_ref) {
                    None => {
                        if cache.has_prev_arms {
                            cache.has_prev_arms = false;
                            cache.prev_arms_bits = None;
                            cache.prev_arms_epoch = cache.prev_arms_epoch.wrapping_add(1);
                        }
                    }
                    Some(arr) => {
                        let bits = arr.map(transform_bits);
                        if !cache.has_prev_arms || cache.prev_arms_bits.as_deref() != Some(&bits) {
                            cache.has_prev_arms = true;
                            match cache.prev_arms_bits.as_mut() {
                                Some(dst) => **dst = bits,
                                None => cache.prev_arms_bits = Some(Box::new(bits)),
                            }
                            cache.prev_arms_epoch = cache.prev_arms_epoch.wrapping_add(1);
                        }
                    }
                }
                cache.has_prev_arms
                    && (head_interpolating || cache.prev_arms_bits != cache.current_arms_bits)
            } else {
                if cache.has_prev_arms {
                    cache.has_prev_arms = false;
                    cache.prev_arms_bits = None;
                    cache.prev_arms_epoch = cache.prev_arms_epoch.wrapping_add(1);
                }
                false
            }
        } else {
            if cache.seg_kind.is_some() || cache.seg_studio || !cache.seg_turret.is_empty() {
                cache.seg_kind = None;
                cache.seg_studio = false;
                cache.seg_turret.clear();
                cache.seg_frames.clear();
                cache.seg_rigs.clear();
                cache.current_arms_bits = None;
                cache.seg_epoch = cache.seg_epoch.wrapping_add(1);
            }
            if cache.has_prev_arms {
                cache.has_prev_arms = false;
                cache.prev_arms_bits = None;
                cache.prev_arms_epoch = cache.prev_arms_epoch.wrapping_add(1);
            }
            false
        };

        let rigs_for_unit = if studio {
            cache.seg_rigs.as_slice()
        } else {
            rigs[kind_idx].as_slice()
        };
        let has_legs = !u.motion.feet.is_empty() && !rigs_for_unit.is_empty();
        let feet_interpolating = if !has_legs {
            if !cache.sim_feet.is_empty() {
                cache.sim_feet.clear();
                cache.now_feet.clear();
                cache.now_feet_bits.clear();
                cache.now_swings.clear();
                cache.feet_epoch = cache.feet_epoch.wrapping_add(1);
            }
            if !cache.was_feet_bits.is_empty()
                || !cache.was_swings_bits.is_empty()
                || !cache.was_foot_vels_bits.is_empty()
            {
                cache.was_feet_bits.clear();
                cache.was_swings_bits.clear();
                cache.was_foot_vels_bits.clear();
                cache.was_feet_epoch = cache.was_feet_epoch.wrapping_add(1);
            }
            false
        } else {
            let rig_count = rigs_for_unit.len();
            let sim_same = cache.sim_feet.len() == rig_count
                && (0..rig_count).all(|j| {
                    let foot = u.motion.feet.get(j);
                    let sim_s = foot.and_then(|f| {
                        let (a, b, c, d) = f.swing_state()?;
                        Some((a, b, c, d, f.swing_pivot(), f.swing_ledge_mode()))
                    });
                    cache.sim_feet[j] == (foot.and_then(|f| f.contact), sim_s)
                });
            if !sim_same {
                cache.sim_feet.clear();
                cache.now_feet.clear();
                cache.now_feet_bits.clear();
                cache.now_swings.clear();
                for j in 0..rig_count {
                    let foot = u.motion.feet.get(j);
                    let sim_c = foot.and_then(|f| f.contact);
                    let sim_s = foot.and_then(|f| {
                        let (a, b, c, d) = f.swing_state()?;
                        Some((a, b, c, d, f.swing_pivot(), f.swing_ledge_mode()))
                    });
                    cache.sim_feet.push((sim_c, sim_s));
                    let now_c = foot.and_then(foot_of_leg);
                    cache.now_feet.push(now_c);
                    cache.now_feet_bits.push(now_c.map(contact_bits));
                    cache.now_swings.push(foot.and_then(swing_arc_of));
                }
                cache.feet_epoch = cache.feet_epoch.wrapping_add(1);
            }
            let was_slice = previous_feet.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let was_swing_slice = previous_swings.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let was_vel_slice = previous_foot_vels.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let was_same = cache.was_feet_bits.len() == rig_count
                && cache.was_swings_bits.len() == rig_count
                && cache.was_foot_vels_bits.len() == rig_count
                && (0..rig_count).all(|j| {
                    let vb = was_vel_slice
                        .get(j)
                        .copied()
                        .unwrap_or(Vec3::ZERO)
                        .to_array()
                        .map(f32::to_bits);
                    cache.was_feet_bits[j]
                        == was_slice.get(j).copied().flatten().map(contact_bits)
                        && cache.was_swings_bits[j]
                            == was_swing_slice.get(j).copied().flatten().map(swing_bits)
                        && cache.was_foot_vels_bits[j] == vb
                });
            if !was_same {
                cache.was_feet_bits.clear();
                cache.was_swings_bits.clear();
                cache.was_foot_vels_bits.clear();
                for j in 0..rig_count {
                    cache
                        .was_feet_bits
                        .push(was_slice.get(j).copied().flatten().map(contact_bits));
                    cache
                        .was_swings_bits
                        .push(was_swing_slice.get(j).copied().flatten().map(swing_bits));
                    cache.was_foot_vels_bits.push(
                        was_vel_slice
                            .get(j)
                            .copied()
                            .unwrap_or(Vec3::ZERO)
                            .to_array()
                            .map(f32::to_bits),
                    );
                }
                cache.was_feet_epoch = cache.was_feet_epoch.wrapping_add(1);
            }
            let mut interp = false;
            for j in 0..rig_count {
                let Some(now_b) = cache.now_feet_bits[j] else {
                    break;
                };
                let Some(was_b) = cache.was_feet_bits[j] else {
                    continue;
                };
                let vel_nonzero = was_vel_slice
                    .get(j)
                    .copied()
                    .unwrap_or(Vec3::ZERO)
                    .length_squared()
                    > 1e-12;
                if was_b != now_b
                    || cache.now_swings[j].is_some()
                    || cache.was_swings_bits[j].is_some()
                    || vel_nonzero
                {
                    interp = true;
                    break;
                }
            }
            interp
        };

        let susp_enabled = has_vehicle_suspension(u.kind, has_legs);
        let susp_pinned = u.kind == RangeUnitKind::Crawler && cutter_depths[i] > 0.0;
        let chassis_kick_rad = chassis_recoil[i].observe_chassis_kick(
            u.kind,
            cur_fired,
            susp_enabled && !susp_pinned && u.status.alive && u.status.weapon,
            clock,
        );
        let chassis_recoil_bits = chassis_kick_rad.to_bits();

        let interpolating = pose_interpolating
            || head_interpolating
            || pitch_interpolating
            || feet_interpolating
            || arms_interpolating
            || !crawler_idle;
        let stamp = PoseStamp {
            generation: scene.generation,
            kind: u.kind,
            studio,
            articulated_siege,
            prev_pose: prev_pose_bits,
            cur_pose: cur_pose_bits,
            pose_tangents: pose_tangents_bits,
            was_head: was_head_bits,
            now_head: now_head_bits,
            prev_pitch,
            cur_pitch,
            fraction_bits: interpolating.then(|| t.to_bits()),
            feet_epoch: cache.feet_epoch,
            was_feet_epoch: cache.was_feet_epoch,
            seg_epoch: cache.seg_epoch,
            prev_arms_epoch: cache.prev_arms_epoch,
            crawler_idle,
            crawler_cutter,
            crawler_depth,
            crawler_offset,
            foundry_drum: foundry_drum_pivot.is_some(),
            recoil_bits,
            chassis_recoil_bits,
            has_foundry_cannons,
        };
        if cache.stamp == Some(stamp) && cache.witness_synced && has_any_witness {
            frame.unchanged = true;
            continue;
        }
        frame.unchanged = false;
        cache.stamp = Some(stamp);
        cache.witness_synced = has_any_witness;
        #[cfg(test)]
        {
            *pose_rebuilds += 1;
        }

        let unit_t = if interpolating { t } else { 1.0 };
        let p = match (prev_pose_opt, pose_tangents) {
            (Some(prev), Some((m0, m1))) => gait::hermite(&prev, &cur_pose, m0, m1, unit_t),
            (Some(prev), None) => gait::lerp(&prev, &cur_pose, unit_t),
            (None, _) => cur_pose,
        };
        let base_hull = render::realtime::hull_rotation(p.up, p.yaw);
        let was = was_opt.unwrap_or(now);
        let base_turret = if let Some(prev) = prev_pose_opt.filter(|pr| pr.alive && cur_pose.alive)
        {
            let prev_hull = render::realtime::hull_rotation(prev.up, prev.yaw);
            let cur_hull = render::realtime::hull_rotation(cur_pose.up, cur_pose.yaw);
            let rel_rot_0 = prev_hull.inverse() * was.0;
            let rel_rot_1 = cur_hull.inverse() * now.0;
            (base_hull * rel_rot_0.slerp(rel_rot_1, unit_t)).normalize()
        } else {
            was.0.slerp(now.0, unit_t)
        };
        let (susp_m0, susp_m1) = pose_tangents.unwrap_or_else(|| {
            if let Some(prev) = prev_pose_opt.filter(|pr| pose_interpolating && pr.alive && cur_pose.alive) {
                let (was_trans, was_turn) =
                    previous_driving.get(i).copied().unwrap_or((false, false));
                let (now_trans, now_turn) = unit_drive_state(u);
                (
                    PoseTangent::default(),
                    PoseTangent::causal_split(
                        prev_previous.get(i),
                        &prev,
                        &cur_pose,
                        was_trans && !now_trans,
                        was_turn && !now_turn,
                    ),
                )
            } else {
                (PoseTangent::default(), PoseTangent::default())
            }
        });
        let susp = evaluate_vehicle_suspension(
            i,
            u.kind,
            has_legs,
            susp_pinned,
            prev_previous.get(i),
            prev_pose_opt.as_ref(),
            &cur_pose,
            susp_m0,
            susp_m1,
            pose_interpolating,
            unit_t,
            p.pos,
            base_hull,
            base_turret,
            chassis_kick_rad,
        );
        let susp_rot = susp.local_rotation();
        frame.pos = if susp.heave_units.abs() > 1e-6 {
            p.pos + base_hull * Vec3::new(0.0, susp.heave_units, 0.0)
        } else {
            p.pos
        };
        frame.hull = if susp_rot == Quat::IDENTITY {
            base_hull
        } else {
            (base_hull * susp_rot).normalize()
        };
        if let Some(prev) = prev_pose_opt.filter(|pr| pr.alive && cur_pose.alive) {
            let prev_hull = render::realtime::hull_rotation(prev.up, prev.yaw);
            let cur_hull = render::realtime::hull_rotation(cur_pose.up, cur_pose.yaw);
            let rel_rot_0 = prev_hull.inverse() * was.0;
            let rel_rot_1 = cur_hull.inverse() * now.0;
            let rel_off_0 = prev_hull.inverse() * was.1;
            let rel_off_1 = cur_hull.inverse() * now.1;
            frame.turret = (frame.hull * rel_rot_0.slerp(rel_rot_1, unit_t)).normalize();
            frame.turret_offset = frame.hull * rel_off_0.lerp(rel_off_1, unit_t);
        } else if susp_rot != Quat::IDENTITY {
            let susp_world = frame.hull * base_hull.inverse();
            frame.turret = (susp_world * was.0.slerp(now.0, unit_t)).normalize();
            frame.turret_offset = susp_world * was.1.lerp(now.1, unit_t);
        } else {
            frame.turret = was.0.slerp(now.0, unit_t);
            frame.turret_offset = was.1.lerp(now.1, unit_t);
        }
        frame.has_vehicle_suspension = susp_enabled && u.status.alive;
        frame.suspension_pitch = susp.total_pitch();
        frame.suspension_roll = susp.total_roll();
        frame.suspension_heave = susp.heave_units;
        frame.load_heat = susp.load_heat;
        let base_track_dist = track_distances.get(i).copied().unwrap_or(0.0);
        let step_track = if (susp_enabled || u.kind.rail_car()) && pose_interpolating {
            prev_pose_opt
                .filter(|pr| pr.alive && cur_pose.alive)
                .map_or(0.0, |pr| {
                    let step = cur_pose.pos - pr.pos;
                    let fwd = Vec3::new(cur_pose.yaw.cos(), 0.0, -cur_pose.yaw.sin());
                    step.dot(fwd) * unit_t
                })
        } else {
            0.0
        };
        frame.track_distance = base_track_dist + step_track;
        frame.kind = kind_idx;
        frame.foundry_drum_pivot = foundry_drum_pivot;
        frame.foundry_bore_pivot = foundry_bore_pivot;
        frame.barrel_recoil = barrel_recoil;
        frame.has_foundry_cannons = has_foundry_cannons;
        if u.kind == RangeUnitKind::Crawler || u.kind.rail_car() {
            frame.cutter = cutters[i];
            frame.cutter_depth = cutter_depths[i];
            frame.cutter_offset = cutter_offsets[i];
        } else {
            frame.cutter = (0.0, 0.0);
            frame.cutter_depth = 0.0;
            frame.cutter_offset = Vec3::ZERO;
        }
        let cur_hull = render::realtime::hull_rotation(cur_pose.up, cur_pose.yaw);
        let prev_arm = previous_arms.get(i).and_then(Option::as_ref);
        populate_walker_segments(
            &mut frame.walker_segments,
            u,
            studio,
            &cache.seg_turret,
            cur_pose.pos,
            cur_hull,
            now,
            frame.pos,
            frame.hull,
            frame.turret,
            frame.turret_offset,
            prev_pitch,
            prev_arm,
            was.0,
            unit_t,
        );
        frame.legs.clear();
        // The range plants the feet (ADR-279); the picture interpolates
        // their contacts between ticks and poses the links with the same
        // two-link solve the simulation uses.
        if has_legs {
            let rot = frame.hull;
            let was_slice = previous_feet.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let was_swing_slice = previous_swings.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let was_vel_slice = previous_foot_vels.get(i).map(Vec::as_slice).unwrap_or(&[]);
            for (j, rig) in rigs_for_unit.iter().enumerate() {
                let Some(raw_now_foot) = cache.now_feet[j] else {
                    break;
                };
                let was_foot = was_slice.get(j).copied().flatten();
                let prev_swing = was_swing_slice.get(j).copied().flatten();
                let was_vel = was_vel_slice.get(j).copied().unwrap_or(Vec3::ZERO);
                let cur_swing = cache.now_swings[j];
                let leg_len = rig.l1 + rig.l2;
                let continuous_hull = live_playback
                    && prev_pose_opt.is_some_and(|prev| {
                        !(!prev.alive && cur_pose.alive)
                            && (cur_pose.pos - prev.pos).length_squared()
                                <= (leg_len * 2.0).max(20.0).powi(2)
                    });
                let now_foot = clamp_visual_foot_step(
                    was_foot,
                    prev_swing,
                    raw_now_foot,
                    cur_swing,
                    leg_len,
                    continuous_hull,
                );
                let c = interpolate_foot_contact(
                    was_foot,
                    was_vel,
                    prev_swing,
                    now_foot,
                    cur_swing,
                    unit_t,
                );
                let mut pose = rig.solve_contact(rot.inverse() * (c.pos - p.pos), rot);
                pose.foot.rot = rot.inverse() * c.rot;
                if studio {
                    apply_leg_pose(&mut frame.walker_segments, rig, &pose, p.pos, rot);
                } else {
                    frame.legs.push(pose);
                }
            }
        }
    }
    let frames = &*frame_poses;
    let rigs = &*rigs;
    let apply = |(w, mut transform): (Ref<Witness>, Mut<Transform>)| {
        if let Some(frame) = frames.get(w.0) {
            if frame.unchanged && !w.is_added() {
                return;
            }
            let next = frame.transform(&w, rigs);
            transform.set_if_neq(next);
        }
    };
    if bevy::tasks::ComputeTaskPool::try_get().is_some() {
        query.par_iter_mut().for_each(apply);
    } else {
        query.iter_mut().for_each(apply);
    }
}

/// Interpolate the bearing, then each joint relative to its parent. Moving
/// endpoints linearly would shorten links or separate a bending elbow.
fn walker_arm_picture(u: &RangeUnit, index: usize, hull: Quat, pos: Vec3,
    old: Option<&[Transform; 20]>, old_hull: Quat, t: f32) -> Transform {
    let arm = if index >= 26 { index - 26 } else { (index - 10) / 4 };
    let mount = segment_picture(&u.seg_frames[26 + arm]);
    let shoulder = segment_picture(&u.seg_frames[10 + arm * 4]);
    let now_hull = weapon_picture(u).0;
    let relative = now_hull.inverse() * mount.rotation;
    let relative = old.map_or(relative, |o| (old_hull.inverse() * o[16 + arm].rotation).slerp(relative, t));
    let rotation = hull * relative;
    let centre = pos + hull * now_hull.inverse() * (mount.translation - pose(u).pos);
    if index >= 26 { return Transform::from_translation(centre).with_rotation(rotation); }
    let relative = mount.rotation.inverse() * shoulder.rotation;
    let relative = old.map_or(relative, |o| (o[16 + arm].rotation.inverse() * o[arm * 4].rotation).slerp(relative, t));
    let arm_rotation = rotation * relative;
    let at = centre + rotation * mount.rotation.inverse() * (shoulder.translation - mount.translation);
    let first = 10 + arm * 4;
    let mut drawn = Transform::from_translation(at).with_rotation(arm_rotation);
    for child in first + 1..=index {
        let parent = segment_picture(&u.seg_frames[child - 1]);
        let current = segment_picture(&u.seg_frames[child]);
        let relative = parent.rotation.inverse() * current.rotation;
        let relative = old.map_or(relative, |o| {
            (o[child - 11].rotation.inverse() * o[child - 10].rotation).slerp(relative, t)
        });
        let local = parent.rotation.inverse() * (current.translation - parent.translation);
        drawn = Transform::from_translation(drawn.translation + drawn.rotation * local)
            .with_rotation(drawn.rotation * relative);
    }
    drawn
}

/// Commander shoulders ride the crown, while elbow and wrist interpolate in
/// their parent's space. Never interpolate joint endpoints independently.
fn commander_arm_picture(u: &RangeUnit, index: usize, crown: Quat, origin: Vec3,
    old: Option<&[Transform; 20]>, old_crown: Quat, t: f32) -> Transform {
    let first = 10 + (index - 10) / 4 * 4;
    let current = segment_picture(&u.seg_frames[first]);
    let now = weapon_picture(u);
    let relative = now.0.inverse() * current.rotation;
    let relative = old.map_or(relative, |o| (old_crown.inverse() * o[first - 10].rotation).slerp(relative, t));
    let at = origin + crown * now.0.inverse() * (current.translation - (pose(u).pos + now.1));
    let mut drawn = Transform::from_translation(at).with_rotation(crown * relative);
    for child in first + 1..=index {
        let parent = segment_picture(&u.seg_frames[child - 1]);
        let current = segment_picture(&u.seg_frames[child]);
        let relative = parent.rotation.inverse() * current.rotation;
        let relative = old.map_or(relative, |o| (o[child - 11].rotation.inverse() * o[child - 10].rotation).slerp(relative, t));
        let local = parent.rotation.inverse() * (current.translation - parent.translation);
        drawn = Transform::from_translation(drawn.translation + drawn.rotation * local)
            .with_rotation(drawn.rotation * relative);
    }
    drawn
}

/// Interpolate elevation about the physical bearing, retaining its position.
fn siege_barrel_picture(u: &RangeUnit, deck: Quat, origin: Vec3, previous_pitch: i32, t: f32) -> Transform {
    let root = weapon_picture(u).0;
    let relative = |pitch| root.inverse() * segment_picture(&u.muzzle_frame(&u.pose, u.turret_delta, pitch)).rotation;
    let rotation = deck * relative(previous_pitch).slerp(relative(u.turret_pitch), t);
    let a = u.body.segments[0].attach;
    let at = Vec3::new(a.at.0 as f32, a.at.1 as f32, a.at.2 as f32)
        - Vec3::from(render::model::root_centre(&u.body));
    Transform::from_translation(origin + deck * at * (u.body.mm as f32 / voxel::unit::WORLD_MM as f32))
        .with_rotation(rotation)
}

/// Populate articulated segment transforms in place for studio rigs, arms and siege barrels.
#[allow(clippy::too_many_arguments)]
fn populate_walker_segments(
    out: &mut Vec<Transform>,
    u: &RangeUnit,
    studio: bool,
    seg_turret: &[bool],
    cur_pos: Vec3,
    cur_hull: Quat,
    now_head: (Quat, Vec3),
    vis_pos: Vec3,
    vis_hull: Quat,
    vis_turret: Quat,
    vis_turret_offset: Vec3,
    prev_pitch: i32,
    prev_arm: Option<&[Transform; 20]>,
    was_head_rot: Quat,
    unit_t: f32,
) {
    out.clear();
    let has_walker_arms = u.kind == RangeUnitKind::Walker04 && u.seg_frames.len() >= 30;
    let has_commander_arms = u.kind == RangeUnitKind::Commander && u.seg_frames.len() >= 18;
    let visible_origin = vis_pos + vis_turret_offset;
    if studio || has_walker_arms || has_commander_arms {
        // Non-leg studio parts keep the simulation's local pose, carried by
        // interpolated hull or turret transforms. Leg poses are replaced below
        // by sub-tick contact IK; wheels and trailers use this same carrier path.
        let hull_delta = vis_hull * cur_hull.inverse();
        let turret_delta = vis_turret * now_head.0.inverse();
        let actual_origin = cur_pos + now_head.1;
        out.extend(u.seg_frames.iter().enumerate().map(|(index, f)| {
            if has_walker_arms && (10..30).contains(&index) {
                return walker_arm_picture(
                    u,
                    index,
                    vis_hull,
                    vis_pos,
                    prev_arm,
                    was_head_rot,
                    unit_t,
                );
            }
            if has_commander_arms && (10..18).contains(&index) {
                return commander_arm_picture(
                    u,
                    index,
                    vis_turret,
                    visible_origin,
                    prev_arm,
                    was_head_rot,
                    unit_t,
                );
            }
            let mut tr = segment_picture(f);
            if seg_turret.get(index).copied().unwrap_or(false) {
                tr.translation = visible_origin + turret_delta * (tr.translation - actual_origin);
                tr.rotation = turret_delta * tr.rotation;
            } else {
                tr.translation = vis_pos + hull_delta * (tr.translation - cur_pos);
                tr.rotation = hull_delta * tr.rotation;
            }
            tr
        }));
    }
    if u.articulated_siege() && !u.body.segments.is_empty() {
        let barrel = siege_barrel_picture(u, vis_turret, visible_origin, prev_pitch, unit_t);
        if let Some(slot) = out.first_mut() {
            *slot = barrel;
        } else {
            out.push(barrel);
        }
    }
}

fn apply_leg_pose(
    out: &mut [Transform],
    rig: &LegRig,
    pose: &gait::LegPose,
    pos: Vec3,
    hull: Quat,
) {
    for (seg, tr) in out.iter_mut().enumerate() {
        if let Some(role) = rig.role(seg) {
            let part = pose.part(role);
            *tr = Transform::from_translation(pos + hull * part.pos)
                .with_rotation(hull * part.rot);
        }
    }
}

fn gun_leg_pose(
    scene: &Scene,
    v: &Visual,
    u: &RangeUnit,
    rig: &LegRig,
    index: usize,
    p: Pose,
    root: Quat,
    t: f32,
) -> Option<gait::LegPose> {
    let sim_foot = u.motion.feet.get(index)?;
    let raw_now = foot_of_leg(sim_foot)?;
    let old = v
        .previous_feet
        .last()
        .and_then(|f| f.get(index))
        .copied()
        .flatten();
    let prev_swing = v
        .previous_swings
        .last()
        .and_then(|f| f.get(index))
        .copied()
        .flatten();
    let was_vel = v
        .previous_foot_vels
        .last()
        .and_then(|f| f.get(index))
        .copied()
        .unwrap_or(Vec3::ZERO);
    let cur_swing = swing_arc_of(sim_foot);
    let leg_len = rig.l1 + rig.l2;
    let gun_cur_pose = pose(u);
    let gun_prev_pose = v.previous.last().copied();
    let continuous_hull = scene.realtime
        && !scene.paused
        && gun_prev_pose.is_some_and(|prev| {
            prev.alive
                && gun_cur_pose.alive
                && (gun_cur_pose.pos - prev.pos).length_squared()
                    <= (leg_len * 2.0).max(20.0).powi(2)
        });
    let now = clamp_visual_foot_step(old, prev_swing, raw_now, cur_swing, leg_len, continuous_hull);
    let c = interpolate_foot_contact(old, was_vel, prev_swing, now, cur_swing, t);
    let mut solved = rig.solve_contact(root.inverse() * (c.pos - p.pos), root);
    solved.foot.rot = root.inverse() * c.rot;
    Some(solved)
}

/// Player links use the same foot interpolation as target walkers.
pub fn gun_segments(scene: &Scene, v: &Visual, p: Pose) -> Vec<Transform> {
    let u = &scene.sim.gun;
    let studio = u.authored_template().is_some() && !u.seg_frames.is_empty();
    if !studio
        && matches!(
            u.kind,
            RangeUnitKind::Tank
                | RangeUnitKind::Artillery
                | RangeUnitKind::ArtilleryT2
                | RangeUnitKind::TurretT1
                | RangeUnitKind::TurretT2
                | RangeUnitKind::Base
        )
    {
        return Vec::new();
    }
    let root = render::realtime::hull_rotation(p.up, p.yaw);
    let (weapon, weapon_offset) = visible_gun_frame(scene, v);
    let gun_t = fraction(scene);
    if studio {
        let cur_pose = pose(u);
        let cur_hull = render::realtime::hull_rotation(cur_pose.up, cur_pose.yaw);
        let now = weapon_picture(u);
        let seg_turret: Vec<bool> = render::model::segment_frames(&u.body, 0.01)
            .into_iter()
            .map(|f| f.turret)
            .collect();
        let mut out = Vec::with_capacity(u.seg_frames.len());
        populate_walker_segments(
            &mut out,
            u,
            true,
            &seg_turret,
            cur_pose.pos,
            cur_hull,
            now,
            p.pos,
            root,
            weapon,
            weapon_offset,
            v.previous_siege_pitches
                .get(scene.sim.units.len())
                .copied()
                .unwrap_or(u.turret_pitch),
            v.previous_arms
                .get(scene.sim.units.len())
                .and_then(Option::as_ref),
            v.gun_head.map_or(weapon, |head| head.0),
            gun_t,
        );
        let rigs = gait::rigs_of(
            &u.body,
            0.01,
            &render::model::segment_frames(&u.body, 0.01),
        );
        for (index, rig) in rigs.iter().enumerate() {
            if let Some(solved) = gun_leg_pose(scene, v, u, rig, index, p, root, gun_t) {
                apply_leg_pose(&mut out, rig, &solved, p.pos, root);
            }
        }
        return out;
    }
    if u.articulated_siege() {
        return vec![siege_barrel_picture(
            u,
            weapon,
            p.pos + weapon_offset,
            v.previous_siege_pitches
                .get(scene.sim.units.len())
                .copied()
                .unwrap_or(u.turret_pitch),
            gun_t,
        )];
    }
    let frames = render::model::segment_frames(&u.body, 0.01);
    let rigs = gait::rigs_of(&u.body, 0.01, &frames);
    let mut out: Vec<_> = frames
        .iter()
        .map(|f| {
            let (rot, offset) = if f.turret {
                (weapon, weapon_offset)
            } else {
                (root, Vec3::ZERO)
            };
            Transform::from_translation(p.pos + offset + rot * f.pos).with_rotation(rot * f.rot)
        })
        .collect();
    if u.kind == RangeUnitKind::Walker04 && u.seg_frames.len() >= 30 {
        let old = v.previous_arms.get(scene.sim.units.len()).and_then(Option::as_ref);
        let old_hull = v.gun_head.map_or(weapon, |p| p.0);
        for index in 10..30.min(out.len()) {
            out[index] = walker_arm_picture(u, index, root, p.pos, old, old_hull, gun_t);
        }
    } else if u.kind == RangeUnitKind::Commander && u.seg_frames.len() >= 18 {
        let old = v.previous_arms.get(scene.sim.units.len()).and_then(Option::as_ref);
        let old_crown = v.gun_head.map_or(weapon, |p| p.0);
        for index in 10..18.min(out.len()) {
            out[index] = commander_arm_picture(
                u,
                index,
                weapon,
                p.pos + weapon_offset,
                old,
                old_crown,
                gun_t,
            );
        }
    }
    for (index, rig) in rigs.iter().enumerate() {
        if let Some(solved) = gun_leg_pose(scene, v, u, rig, index, p, root, gun_t) {
            apply_leg_pose(&mut out, rig, &solved, p.pos, root);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached_cells(sim: &BlastRange, window: &TerrainWindow, visual: &mut Visual) -> Vec<usize> {
        let next = cached_words(
            sim,
            window,
            visual,
            bevy::tasks::ComputeTaskPool::try_get().map(|pool| &**pool),
        );
        let cells = packed::cells(&next);
        visual.scratch = next;
        cells
    }

    #[test]
    fn siege_barrel_picture_matches_physical_mount_and_keeps_the_deck_level() {
        let mut u = RangeUnit::of_kind(RangeUnitKind::ArtilleryTurretT3, [200, 16, 200]);
        let deck = weapon_picture(&u);
        u.turret_pitch = fx::angle::FULL / 8;
        u.update_pose(0);
        assert_eq!(deck, weapon_picture(&u));
        let origin = pose(&u).pos;
        let flat = siege_barrel_picture(&u, deck.0, origin, 0, 0.0);
        let mid = siege_barrel_picture(&u, deck.0, origin, 0, 0.5);
        let raised = siege_barrel_picture(&u, deck.0, origin, 0, 1.0);
        let physical = segment_picture(&u.seg_frames[0]);
        assert!(raised.translation.distance(physical.translation) < 0.001);
        assert!(raised.rotation.angle_between(physical.rotation) < 0.001);
        assert_eq!(flat.translation, mid.translation);
        assert_eq!(mid.translation, raised.translation);
        assert!((mid.rotation * Vec3::X).y > 0.3);
        assert!((raised.rotation * Vec3::X).y > 0.7);
    }

    #[test]
    fn rail_shell_drives_keep_local_pivots_and_roll_about_the_correct_axis() {
        use render::model::polygon::series::rolling;
        let mut frame = ActorFrame::default();
        frame.kind = RangeUnitKind::RailBorer.index();
        frame.pos = Vec3::new(21., 7., 8.);
        frame.hull = Quat::from_rotation_y(0.37);
        frame.track_distance = 4.49 * 0.75 * std::f32::consts::FRAC_PI_2;
        frame.cutter = (0., std::f32::consts::FRAC_PI_2);
        let local = Transform::from_translation(Vec3::new(-6., 3., 1.));
        for (drive, axis, spoke, rotated) in [
            (rolling::WHEEL, Vec3::Z, Vec3::X, Vec3::NEG_Y),
            (rolling::CUTTER, Vec3::X, Vec3::Y, Vec3::Z),
            (rolling::FAN, Vec3::Y, Vec3::Z, Vec3::X),
        ] {
            let t = frame.transform(&Witness(0, local, Some(drive), false), &[]);
            assert!(t.translation.distance(frame.pos + frame.hull * local.translation) < 0.001);
            assert!((t.rotation * axis).distance(frame.hull * axis) < 0.001);
            assert!((t.rotation * spoke).distance(frame.hull * rotated) < 0.001);
        }
    }

    #[test]
    fn actor_frame_transform_uses_studio_segments_for_all_kinds_and_keeps_crawler_cutter() {
        let rest = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0));
        let segments: Vec<Transform> = (0..20)
            .map(|idx| {
                Transform::from_translation(Vec3::new(100.0 + idx as f32, 20.0, 50.0))
                    .with_rotation(Quat::from_rotation_y(0.1 * (idx + 1) as f32))
            })
            .collect();
        for kind in 0..32 {
            let mut frame = ActorFrame::default();
            frame.kind = kind;
            frame.pos = Vec3::new(10.0, 0.0, 10.0);
            frame.hull = Quat::IDENTITY;
            frame.turret = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
            frame.turret_offset = Vec3::new(0.0, 3.0, 0.0);
            frame.walker_segments = segments.clone();
            for seg in [0usize, 4, 9, 10, 17, 19] {
                for on_turret in [false, true] {
                    let witness = Witness(0, rest, Some(seg), on_turret);
                    assert_eq!(frame.transform(&witness, &[]), segments[seg]);
                }
            }
            let root = frame.transform(&Witness(0, rest, None, false), &[]);
            assert_eq!(root.translation, frame.pos + rest.translation);
            let turret_root = frame.transform(&Witness(0, rest, None, true), &[]);
            assert_eq!(
                turret_root.translation,
                frame.pos + frame.turret_offset + frame.turret * rest.translation
            );
        }
        let mut crawler = ActorFrame::default();
        crawler.kind = RangeUnitKind::Crawler.index();
        crawler.hull = Quat::IDENTITY;
        crawler.cutter = (1.0, 0.5);
        crawler.walker_segments = segments.clone();
        let cutter = crawler.transform(&Witness(0, Transform::default(), Some(255), false), &[]);
        assert!((cutter.rotation * Vec3::X - Vec3::NEG_Y).length() < 0.001);
        assert_eq!(
            crawler.transform(&Witness(0, rest, Some(0), false), &[]),
            segments[0]
        );
    }

    #[test]
    fn actor_frame_transform_keeps_classic_leg_rigs_ahead_of_walker_segments() {
        let mut u = RangeUnit::of_kind(RangeUnitKind::Commander, [200, 16, 200]);
        u.update_pose(0);
        let frames = render::model::segment_frames(&u.body, 0.01);
        let kind_rigs = gait::rigs_of(&u.body, 0.01, &frames);
        let Some(leg_seg) = (0..u.body.segments.len())
            .find(|&seg| kind_rigs.iter().any(|rig| rig.role(seg).is_some()))
        else {
            return;
        };
        let kind_idx = RangeUnitKind::Commander.index();
        let mut all_rigs = vec![Vec::new(); kind_idx + 1];
        all_rigs[kind_idx] = kind_rigs;
        let sentinel = Transform::from_translation(Vec3::new(900.0, 800.0, 700.0));
        let mut frame = ActorFrame::default();
        frame.kind = kind_idx;
        frame.pos = Vec3::new(10.0, 2.0, 20.0);
        frame.hull = Quat::IDENTITY;
        frame.walker_segments = vec![sentinel; u.body.segments.len().max(11)];
        frame.legs = all_rigs[kind_idx]
            .iter()
            .map(|rig| rig.solve_contact(Vec3::new(1.0, -1.0, 1.0), frame.hull))
            .collect();
        let classic_leg = frame.transform(&Witness(0, Transform::default(), Some(leg_seg), false), &all_rigs);
        assert!(classic_leg.translation.distance(sentinel.translation) > 100.0);
        let arm_seg = (0..frame.walker_segments.len())
            .find(|&seg| all_rigs[kind_idx].iter().all(|rig| rig.role(seg).is_none()))
            .expect("non-leg segment");
        assert_eq!(
            frame.transform(&Witness(0, Transform::default(), Some(arm_seg), false), &all_rigs),
            sentinel
        );
        frame.legs.clear();
        assert_eq!(
            frame.transform(&Witness(0, Transform::default(), Some(leg_seg), false), &all_rigs),
            sentinel
        );
    }

    #[test]
    fn studio_walker_and_commander_arms_populate_in_place_without_duplication() {
        let prev_arm = [Transform::from_rotation(Quat::from_rotation_y(0.35)); 20];
        for kind in [RangeUnitKind::Walker04, RangeUnitKind::Commander] {
            let mut u = RangeUnit::of_kind(kind, [200, 16, 200]);
            u.update_pose(fx::angle::FULL / 8);
            let cur_pose = pose(&u);
            let cur_hull = render::realtime::hull_rotation(cur_pose.up, cur_pose.yaw);
            let now = weapon_picture(&u);
            let vis_pos = cur_pose.pos + Vec3::new(2.0, 0.0, -1.0);
            let vis_hull = Quat::from_rotation_y(0.2) * cur_hull;
            let vis_turret = Quat::from_rotation_y(0.3) * now.0;
            let vis_offset = now.1 + Vec3::new(0.0, 1.0, 0.0);
            let seg_turret: Vec<bool> = render::model::segment_frames(&u.body, 0.01)
                .into_iter()
                .map(|f| f.turret)
                .collect();
            let mut out = Vec::new();
            populate_walker_segments(
                &mut out,
                &u,
                true,
                &seg_turret,
                cur_pose.pos,
                cur_hull,
                now,
                vis_pos,
                vis_hull,
                vis_turret,
                vis_offset,
                0,
                Some(&prev_arm),
                now.0,
                0.5,
            );
            assert_eq!(out.len(), u.seg_frames.len());
            if !u.seg_frames.is_empty() && !seg_turret.first().copied().unwrap_or(false) {
                let hull_delta = vis_hull * cur_hull.inverse();
                let seg0 = segment_picture(&u.seg_frames[0]);
                let expected = vis_pos + hull_delta * (seg0.translation - cur_pose.pos);
                assert!(out[0].translation.distance(expected) < 0.001);
            }
            if kind == RangeUnitKind::Walker04 && u.seg_frames.len() >= 30 {
                let expected_arm =
                    walker_arm_picture(&u, 10, vis_hull, vis_pos, Some(&prev_arm), now.0, 0.5);
                let expected_mount =
                    walker_arm_picture(&u, 26, vis_hull, vis_pos, Some(&prev_arm), now.0, 0.5);
                assert!(out[10].translation.distance(expected_arm.translation) < 0.001);
                assert!(out[10].rotation.angle_between(expected_arm.rotation) < 0.001);
                assert!(out[26].rotation.angle_between(expected_mount.rotation) < 0.001);
            }
            if kind == RangeUnitKind::Commander && u.seg_frames.len() >= 18 {
                let expected_arm = commander_arm_picture(
                    &u,
                    10,
                    vis_turret,
                    vis_pos + vis_offset,
                    Some(&prev_arm),
                    now.0,
                    0.5,
                );
                assert!(out[10].translation.distance(expected_arm.translation) < 0.001);
                assert!(out[10].rotation.angle_between(expected_arm.rotation) < 0.001);
            }
        }
    }

    #[test]
    fn studio_siege_barrel_replaces_index_zero_and_keeps_extra_segments() {
        let mut u = RangeUnit::of_kind(RangeUnitKind::ArtilleryTurretT3, [200, 16, 200]);
        u.turret_pitch = fx::angle::FULL / 8;
        u.update_pose(0);
        let mut extra = u.pose;
        extra.base.x = fx::Fx::from_int(212);
        u.seg_frames.push(extra);
        let cur_pose = pose(&u);
        let cur_hull = render::realtime::hull_rotation(cur_pose.up, cur_pose.yaw);
        let now = weapon_picture(&u);
        let vis_pos = cur_pose.pos + Vec3::new(3.0, 0.0, 0.0);
        let mut out = Vec::new();
        populate_walker_segments(
            &mut out,
            &u,
            true,
            &[true, false],
            cur_pose.pos,
            cur_hull,
            now,
            vis_pos,
            cur_hull,
            now.0,
            now.1,
            0,
            None,
            now.0,
            0.5,
        );
        assert_eq!(out.len(), u.seg_frames.len());
        let expected_barrel = siege_barrel_picture(&u, now.0, vis_pos + now.1, 0, 0.5);
        assert!(out[0].translation.distance(expected_barrel.translation) < 0.001);
        assert!(out[0].rotation.angle_between(expected_barrel.rotation) < 0.001);
        let expected_extra = segment_picture(&extra).translation + Vec3::new(3.0, 0.0, 0.0);
        assert!(out[1].translation.distance(expected_extra) < 0.001);
    }

    #[test]
    fn studio_segments_interpolate_turret_preserve_hull_roll_and_invalidate_stamp() {
        let mut u = RangeUnit::of_kind(RangeUnitKind::Tank, [200, 16, 200]);
        u.update_pose(0);
        let mut wheel_a = u.pose;
        wheel_a.base.x = fx::Fx::from_int(205);
        wheel_a.x = sim_core::damage::V3::new(fx::Fx::ZERO, fx::Fx::ONE, fx::Fx::ZERO);
        wheel_a.y = sim_core::damage::V3::new(fx::Fx::from_int(-1), fx::Fx::ZERO, fx::Fx::ZERO);
        wheel_a.z = sim_core::damage::V3::new(fx::Fx::ZERO, fx::Fx::ZERO, fx::Fx::ONE);
        let mut turret_seg = u.pose;
        turret_seg.base.z = fx::Fx::from_int(208);
        u.seg_frames = vec![wheel_a, turret_seg];
        let cur_pose = pose(&u);
        let cur_hull = render::realtime::hull_rotation(cur_pose.up, cur_pose.yaw);
        let now = weapon_picture(&u);
        let vis_turret = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4) * now.0;
        let vis_offset = now.1 + Vec3::new(0.0, 2.0, 0.0);
        let mut out = Vec::new();
        populate_walker_segments(
            &mut out,
            &u,
            true,
            &[false, true],
            cur_pose.pos,
            cur_hull,
            now,
            cur_pose.pos,
            cur_hull,
            vis_turret,
            vis_offset,
            0,
            None,
            now.0,
            0.5,
        );
        let wheel_pic = segment_picture(&wheel_a);
        assert!(out[0].translation.distance(wheel_pic.translation) < 0.001);
        assert!(out[0].rotation.angle_between(wheel_pic.rotation) < 0.001);
        let turret_delta = vis_turret * now.0.inverse();
        let turret_pic = segment_picture(&turret_seg);
        let expected_turret_pos =
            cur_pose.pos + vis_offset + turret_delta * (turret_pic.translation - (cur_pose.pos + now.1));
        assert!(out[1].translation.distance(expected_turret_pos) < 0.001);
        assert!(out[1].translation.distance(turret_pic.translation) > 1.0);
        let prev_wheel_rot = out[0].rotation;
        let mut wheel_b = wheel_a;
        wheel_b.x = sim_core::damage::V3::new(fx::Fx::from_int(-1), fx::Fx::ZERO, fx::Fx::ZERO);
        wheel_b.y = sim_core::damage::V3::new(fx::Fx::ZERO, fx::Fx::from_int(-1), fx::Fx::ZERO);
        u.seg_frames[0] = wheel_b;
        populate_walker_segments(
            &mut out,
            &u,
            true,
            &[false, true],
            cur_pose.pos,
            cur_hull,
            now,
            cur_pose.pos,
            cur_hull,
            vis_turret,
            vis_offset,
            0,
            None,
            now.0,
            0.5,
        );
        assert!(out[0].rotation.angle_between(prev_wheel_rot) > 1.0);

        let base_stamp = PoseStamp {
            generation: 0,
            kind: RangeUnitKind::Tank,
            studio: false,
            articulated_siege: false,
            prev_pose: None,
            cur_pose: pose_bits(cur_pose),
            pose_tangents: None,
            was_head: None,
            now_head: head_bits(now),
            prev_pitch: 0,
            cur_pitch: 0,
            fraction_bits: None,
            feet_epoch: 0,
            was_feet_epoch: 0,
            seg_epoch: 0,
            prev_arms_epoch: 0,
            crawler_idle: true,
            crawler_cutter: [0, 0],
            crawler_depth: 0,
            crawler_offset: [0, 0, 0],
            foundry_drum: false,
            recoil_bits: [0; 2],
            chassis_recoil_bits: 0,
            has_foundry_cannons: false,
        };
        let mut studio_stamp = base_stamp;
        studio_stamp.studio = true;
        assert_ne!(base_stamp, studio_stamp);
        let mut siege_stamp = base_stamp;
        siege_stamp.articulated_siege = true;
        assert_ne!(base_stamp, siege_stamp);
        let mut drum_stamp = base_stamp;
        drum_stamp.foundry_drum = true;
        assert_ne!(base_stamp, drum_stamp);
    }

    #[test]
    fn prepared_window_index_matches_modulo_at_edges_and_full_u32_range() {
        for divisor in [1, 2, 3, 7, 64, 127, 192, 1001, 1280, 1 << 31, u32::MAX] {
            let reciprocal = (1u64 << 32) / u64::from(divisor);
            for value in [
                0,
                1,
                divisor - 1,
                divisor,
                divisor.saturating_add(1),
                u32::MAX,
            ] {
                assert_eq!(
                    WindowIndex::div_rem(value, divisor, reciprocal),
                    (value / divisor, value % divisor)
                );
            }
            let mut value = 0u32;
            for _ in 0..10_000 {
                value = value.wrapping_mul(1664525).wrapping_add(1013904223);
                assert_eq!(
                    WindowIndex::div_rem(value, divisor, reciprocal),
                    (value / divisor, value % divisor)
                );
            }
        }
        for dims in [
            [1280, 192, 1280],
            [512, 128, 512],
            [1001, 127, 913],
            [1, 2, 4],
            [0, 0, 0],
        ] {
            for origin in [[0, 0, 0], [64, 8, 128], [8768, 0, 8640], [-64, -1, -160]] {
                let window = TerrainWindow { origin, dims };
                let index = WindowIndex::new(window);
                if dims.iter().all(|&dim| dim > 0) {
                    let [nx, ny, nz] = dims.map(|dim| dim as usize);
                    let volume = nx * ny * nz;
                    for cell in [0, nx - 1, nx, nx * ny, volume - 1, volume, usize::MAX / 4] {
                        assert_eq!(
                            index.storage_coords(cell),
                            [cell % nx, cell / nx % ny, cell / nx / ny],
                        );
                        if cell < volume {
                            let row = index.row(cell);
                            let x = cell - row.start;
                            assert_eq!(row.end - row.start, nx);
                            assert_eq!(row.column_base + x, cell % nx + cell / (nx * ny) * nx);
                            assert_eq!(
                                [index.world_coord(0, x), row.world_y, row.world_z],
                                window.position(cell),
                                "origin={origin:?}, dims={dims:?}, cell={cell}",
                            );
                        }
                    }
                }
                for x in [
                    -1,
                    0,
                    1,
                    dims[0] as i32 - 1,
                    dims[0] as i32,
                    dims[0] as i32 + 1,
                ] {
                    for y in [
                        -1,
                        0,
                        1,
                        dims[1] as i32 - 1,
                        dims[1] as i32,
                        dims[1] as i32 + 1,
                    ] {
                        for z in [
                            -1,
                            0,
                            1,
                            dims[2] as i32 - 1,
                            dims[2] as i32,
                            dims[2] as i32 + 1,
                        ] {
                            let p = [origin[0] + x, origin[1] + y, origin[2] + z];
                            assert_eq!(
                                index.index(p),
                                window.index(p),
                                "dims={dims:?} origin={origin:?} p={p:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn ordered_dirty_spans_match_sorted_deduplicated_reference() {
        for stride in [0, 1, 2, 16, 17, 18, 64, 1024] {
            for duplicates in [1, 2, 8] {
                for count in [0, 1, 2, 10_000] {
                    let words: Vec<_> = (0..count)
                        .flat_map(|i| std::iter::repeat_n(i * stride + i / 11, duplicates))
                        .collect();
                    let mut actual = Vec::new();
                    for &word in &words {
                        append_dirty_word(&mut actual, word);
                    }
                    let mut sorted = words;
                    sorted.reverse();
                    sorted.sort_unstable();
                    sorted.dedup();
                    let mut expected: Vec<std::ops::Range<usize>> = Vec::new();
                    for word in sorted {
                        if let Some(last) = expected.last_mut() {
                            if word <= last.end + 16 {
                                last.end = word + 1;
                                continue;
                            }
                        }
                        expected.push(word..word + 1);
                    }
                    assert_eq!(
                        actual, expected,
                        "stride={stride} duplicates={duplicates} count={count}"
                    );
                }
            }
        }
    }
    pub(super) fn occupancy_roster(count: usize) -> BlastRange {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.unit_yaws = vec![0; layout.units.len()];
        layout.battle = true;
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let kinds = [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Spider,
            RangeUnitKind::Artillery,
            RangeUnitKind::TurretT1,
            RangeUnitKind::TurretT2,
            RangeUnitKind::Base,
            RangeUnitKind::ArtilleryT2,
        ];
        sim.units = (0..count)
            .map(|i| {
                RangeUnit::of_kind(
                    kinds[i % kinds.len()],
                    [160 + (i % 10) as i32 * 35, 16, 290 + (i / 10) as i32 * 35],
                )
            })
            .collect();
        sim
    }

    #[test]
    fn clipped_gun_sets_exact_shadow_ceiling_and_leaves_no_actor_on_exit() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = false;
        layout.unit_yaws = vec![0; layout.units.len()];
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        sim.units.clear();
        sim.gun = RangeUnit::of_kind(RangeUnitKind::Strider, [176, 48, 304]);
        let window = TerrainWindow {
            origin: [120, 32, 248],
            dims: [120, 88, 104],
        };
        let mut gas = GasInput::default();
        gas.window = window;
        gas.terrain_words = Arc::new(vec![0; window.words()]);
        let mut visual = Visual::default();
        let indices = cells(&sim, &window);
        let ceiling = indices
            .iter()
            .map(|&i| window.position(i)[1] + 1)
            .max()
            .unwrap();
        assert!(ceiling > window.origin[1] + 1);
        let mut tops = vec![0; (window.dims[0] * window.dims[2]) as usize];
        let mut words = vec![0; window.words()];
        let mut highest = 0;
        write_initial_shadows(&sim, window, &mut words, &mut tops, &mut highest);
        assert_eq!(highest, ceiling);
        occupancy(&sim, &mut gas, &mut visual);
        assert_eq!(gas.params.terrain_origin.w, ceiling as f32);
        assert_eq!(*gas.terrain_words, words);
        assert_eq!(gas.terrain_column_top, tops);
        assert_eq!(i32::from(*tops.iter().max().unwrap()), ceiling);

        // A raw window can replace the old one at the same origin.
        gas.params.terrain_origin.w = 0.;
        gas.terrain_words = Arc::new(vec![0; window.words()]);
        replace_terrain(&mut visual);
        occupancy(&sim, &mut gas, &mut visual);
        assert_eq!(gas.params.terrain_origin.w, ceiling as f32);
        assert_eq!(*gas.terrain_words, words);
        sim.gun = RangeUnit::of_kind(RangeUnitKind::Strider, [320, 48, 304]);
        occupancy(&sim, &mut gas, &mut visual);
        assert!(visual.occupied.is_empty());
        for i in indices {
            assert_ne!((gas.terrain_words[i / 8] >> (4 * (i % 8))) & 15, 15);
        }
    }

    #[test]
    fn valid_empty_clip_keeps_old_shadows_until_reentry_is_applied() {
        let mut sim = occupancy_roster(8);
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [128, 64, 128],
        };
        let mut gas = GasInput::default();
        gas.terrain_words = Arc::new(vec![0; window.words()]);
        write_window(&sim, &mut gas, window, None);
        let mut visual = Visual::default();
        occupancy(&sim, &mut gas, &mut visual);
        assert!(visual.occupied.is_empty());
        assert!(visual
            .cached
            .iter()
            .all(|c| c.hidden && c.world_cells.is_empty()));
        assert!(visual.window == Some(window));
        for _ in 0..3 {
            before(&sim, &mut visual, &window);
            assert!(visual.occupied.is_empty());
        }
        // A roster change can introduce a body before the next history capture.
        // History must preserve the actually uploaded empty state, otherwise
        // occupancy incorrectly decides that the new shadow is already there.
        sim.units[0] = RangeUnit::of_kind(RangeUnitKind::Tank, [64, 16, 64]);
        assert!(!cells(&sim, &window).is_empty());
        before(&sim, &mut visual, &window);
        assert!(visual.occupied.is_empty());
        occupancy(&sim, &mut gas, &mut visual);
        let mut fresh = GasInput::default();
        fresh.terrain_words = Arc::new(vec![0; window.words()]);
        write_window(&sim, &mut fresh, window, None);
        assert_eq!(gas.terrain_words, fresh.terrain_words);
    }

    #[test]
    fn staged_raw_window_reuses_geometry_and_reapplies_shadows_after_damage_and_reset() {
        let mut sim = occupancy_roster(8);
        let window = TerrainWindow {
            origin: [128, 0, 256],
            dims: [512, 192, 256],
        };
        let mut visual = Visual::default();
        let mut gas = GasInput::default();
        gas.terrain_words = Arc::new(vec![0; window.words()]);
        write_window(&sim, &mut gas, window, None);
        before(&sim, &mut visual, &window);
        occupancy(&sim, &mut gas, &mut visual);
        let previous = visual.previous.clone();
        let rebuilt = visual.occupancy_rebuilds;
        let cache_buffers: Vec<_> = visual
            .cached
            .iter()
            .map(|c| c.world_cells.as_ptr())
            .collect();
        for (stage, origin) in [
            [128, 0, 256],
            [136, 0, 264],
            [1024, 0, 1024],
            [128, 0, 256],
            [128, 0, 256],
        ]
        .into_iter()
        .enumerate()
        {
            if stage == 3 {
                // Geometry changed while hidden; both damage and mount angle
                // must refresh on reentry, rather than restoring stale shadows.
                sim.units[0].body.vol.cols.fill(0);
                sim.units[0].seg_gone.fill(true);
                sim.units[0].revision += 1;
                sim.units[1].turret_delta += 1000;
            }
            if stage == 4 {
                reset(&mut visual);
                sim.units[0] = RangeUnit::of_kind(RangeUnitKind::Tank, [180, 16, 290]);
            }
            let next = TerrainWindow { origin, ..window };
            // A raw staged publication has terrain without actor shadows.
            gas.terrain_words = Arc::new(vec![0; next.words()]);
            write_window(&sim, &mut gas, next, None);
            // Remove all inserted shadows to model a raw staged publication.
            for i in cells(&sim, &next) {
                let p = next.position(i);
                let shift = (i % 8) * 4;
                let word = &mut Arc::make_mut(&mut gas.terrain_words)[i / 8];
                *word = (*word & !(15 << shift))
                    | (surface_material(&sim, p, sim_core::blast::material(&sim.world, p))
                        << shift);
            }
            gas.terrain_dirty.clear();
            let mut delivered = gas.terrain_words.as_ref().clone();
            replace_terrain(&mut visual);
            occupancy(&sim, &mut gas, &mut visual);
            for span in &gas.terrain_dirty {
                delivered[span.clone()].copy_from_slice(&gas.terrain_words[span.clone()]);
            }
            let mut reference = GasInput::default();
            reference.terrain_words = Arc::new(vec![0; next.words()]);
            write_window(&sim, &mut reference, next, None);
            assert_eq!(gas.terrain_words, reference.terrain_words, "stage {stage}");
            assert_eq!(delivered, *reference.terrain_words, "patches stage {stage}");
            if stage == 0 {
                assert_eq!(visual.occupancy_rebuilds, rebuilt);
                assert_eq!(
                    cache_buffers,
                    visual
                        .cached
                        .iter()
                        .map(|c| c.world_cells.as_ptr())
                        .collect::<Vec<_>>()
                );
                assert_eq!(visual.previous, previous);
            }
        }
    }

    #[test]
    fn pooled_occupancy_matches_exact_cells_and_serial_caches_across_workers() {
        for workers in [1, 2, 4, 8] {
            let pool = bevy::tasks::TaskPoolBuilder::new()
                .num_threads(workers)
                .build();
            let mut sim = occupancy_roster(8);
            let mut serial = Visual::default();
            let mut parallel = Visual::default();
            for stage in 0..11 {
                let mut window = TerrainWindow {
                    origin: [96, 0, 256],
                    dims: [512, 192, 512],
                };
                match stage {
                    2 => {
                        for (i, u) in sim.units.iter_mut().enumerate() {
                            u.motion.drive.head = fx::angle::FULL / (9 + i as i32);
                            u.update_pose(fx::angle::FULL / (7 + i as i32));
                        }
                    }
                    3 => {
                        sim.units[0].body.vol.cols.fill(0);
                        sim.units[0].revision += 1;
                        sim.units[1].seg_gone[0] = true;
                        sim.units[1].revision += 1;
                        sim.units[2].revision += 1; // appearance without geometry
                    }
                    4 => window.origin = [104, 0, 264],
                    5 | 6 => {
                        window.origin = [0, 0, 0];
                        window.dims = [64, 64, 64];
                        if stage == 6 {
                            sim.units[2].body.vol.cols.fill(0);
                            sim.units[2].seg_gone.fill(true);
                            sim.units[2].revision += 1;
                        }
                    }
                    8 => {
                        reset(&mut serial);
                        reset(&mut parallel);
                    }
                    9 => {
                        sim.units.pop();
                    }
                    10 => sim
                        .units
                        .push(RangeUnit::of_kind(RangeUnitKind::Spider, [210, 16, 340])),
                    _ => {}
                }
                let reference = cached_words(&sim, &window, &mut serial, None);
                let result = cached_words(&sim, &window, &mut parallel, Some(&pool));
                assert_eq!(result, reference, "workers={workers} stage={stage}");
                assert_eq!(packed::cells(&result), cells(&sim, &window));
                let canonical = |cache: &Occupied| {
                    let mut cache = cache.clone();
                    if !cache.scaled {
                        packed::pack(&mut cache.cells, &mut cache.words);
                    }
                    cache.packed = true;
                    cache
                };
                assert_eq!(
                    parallel.cached.iter().map(canonical).collect::<Vec<_>>(),
                    serial.cached.iter().map(canonical).collect::<Vec<_>>()
                );
                assert_eq!(parallel.occupancy_rebuilds, serial.occupancy_rebuilds);
                serial.scratch = std::mem::replace(&mut serial.occupied, reference);
                parallel.scratch = std::mem::replace(&mut parallel.occupied, result);
            }
        }
    }

    #[test]
    fn pooled_occupancy_completes_inside_an_existing_compute_task() {
        // A real ECS system may already run on this pool. One worker must
        // make progress too, without waiting for another OS thread to exist.
        for workers in [1, 4] {
            let pool = bevy::tasks::TaskPoolBuilder::new()
                .num_threads(workers)
                .build();
            let sim = occupancy_roster(8);
            let window = TerrainWindow {
                origin: [96, 0, 256],
                dims: [512, 192, 512],
            };
            let expected = cells(&sim, &window);
            let result = pool.scope(|scope| {
                scope.spawn(async {
                    let mut visual = Visual::default();
                    cached_words(&sim, &window, &mut visual, Some(&pool));
                    packed::cells(&cached_words(&sim, &window, &mut visual, Some(&pool)))
                });
            });
            assert_eq!(result, [expected]);
        }
    }

    #[test]
    fn occupancy_cache_switches_between_radix_and_packed_pools_without_stale_cells() {
        let pools: Vec<_> = [1, 2, 4, 8]
            .into_iter()
            .map(|workers| {
                bevy::tasks::TaskPoolBuilder::new()
                    .num_threads(workers)
                    .build()
            })
            .collect();
        let mut sim = occupancy_roster(8);
        let mut visual = Visual::default();
        let mut window = TerrainWindow {
            origin: [96, 0, 256],
            dims: [512, 192, 512],
        };
        for (step, (pool, expect_packed)) in [
            (None, false),
            (Some(1), true),
            (Some(0), false),
            (Some(2), true),
            (Some(3), true),
            (None, false),
            (Some(1), false),
            (Some(1), true),
        ]
            .into_iter()
            .enumerate()
        {
            if step == 3 {
                window.origin[0] += 8;
                sim.units[1].body.vol.cols.fill(0);
                sim.units[1].revision += 1;
            }
            if step == 6 {
                sim.units.push(RangeUnit::of_kind(RangeUnitKind::Tank, [430, 16, 310]));
            } else if step == 7 {
                sim.units.pop();
            }
            let result = cached_words(&sim, &window, &mut visual, pool.map(|i| &pools[i]));
            assert_eq!(packed::cells(&result), cells(&sim, &window), "mode change {step}");
            assert!(visual.cached.iter().all(|actor| actor.packed == expect_packed));
            visual.scratch = std::mem::replace(&mut visual.occupied, result);
        }
    }

    #[test]
    #[ignore = "manual sixty-actor occupancy timing without competing workloads"]
    fn bench_occupancy_pool() {
        let window = TerrainWindow {
            origin: [96, 0, 256],
            dims: [640, 192, 640],
        };
        for workers in [0, 1, 2, 4, 8] {
            let pool = (workers > 0).then(|| {
                bevy::tasks::TaskPoolBuilder::new()
                    .num_threads(workers)
                    .build()
            });
            let mut sim = occupancy_roster(60);
            let mut visual = Visual::default();
            cached_words(&sim, &window, &mut visual, pool.as_ref());
            let mut times = Vec::new();
            for tick in 0..120 {
                for (i, u) in sim.units.iter_mut().enumerate() {
                    u.motion.drive.head = (tick * 113 + i as i32 * 79) % fx::angle::FULL;
                    u.update_pose((tick * 173) % fx::angle::FULL);
                }
                let start = std::time::Instant::now();
                let next = cached_words(&sim, &window, &mut visual, pool.as_ref());
                times.push(start.elapsed().as_micros());
                visual.scratch = std::mem::replace(&mut visual.occupied, next);
            }
            let mean = times.iter().sum::<u128>() / times.len() as u128;
            times.sort_unstable();
            println!(
                "OCCUPANCY workers={workers} mean_us={mean} p50_us={} p99_us={} cells={} cached_cells={} packed_words={}",
                times[60],
                times[118],
                visual.occupied.iter().map(|(_, mask)| mask.count_ones() as usize).sum::<usize>(),
                visual.cached.iter().map(|c| c.cells.len()).sum::<usize>(),
                visual.cached.iter().map(|c| c.words.len()).sum::<usize>(),
            );
        }
    }

    #[test]
    fn integer_occupancy_sort_matches_comparison_sort_with_duplicates() {
        let mut scratch = Vec::new();
        let mut counts = Vec::new();
        for len in [0, 1, 4095, 4096, 100_000] {
            let mut seed = 0x9e37_79b9u32;
            let mut values: Vec<usize> = (0..len)
                .map(|i| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    if i % 3 == 0 {
                        (seed % 2048) as usize
                    } else {
                        seed as usize
                    }
                })
                .collect();
            let mut expected = values.clone();
            expected.sort_unstable();
            expected.dedup();
            sort_unique_cells(&mut values, &mut scratch, &mut counts);
            assert_eq!(values, expected, "len={len}");
        }
        if usize::BITS > 32 {
            let mut values = vec![u32::MAX as usize + 1; 4096];
            values.push(0);
            sort_unique_cells(&mut values, &mut scratch, &mut counts);
            assert_eq!(values, [0, u32::MAX as usize + 1]);
        }
    }

    #[test]
    fn packed_shadow_cells_match_multiword_volume_after_damage() {
        let mut v = voxel::topo::unit::UnitVol::new(139, 7, 5);
        let mut expected = Vec::new();
        for z in 0..5 {
            for y in 0..7 {
                for x in 0..139 {
                    if (x + 7 * y + 11 * z) % 5 == 0 || [0, 63, 64, 127, 128, 138].contains(&x) {
                        v.set(x, y, z, true);
                        expected.push([x, y, z]);
                    }
                }
            }
        }
        let mut u = RangeUnit::of_kind(RangeUnitKind::Tank, [215, 8, 217]);
        u.body.vol = v;
        u.body.mm = 100;
        u.body.turret_y = 7;
        u.seg_gone.fill(true);
        u.update_pose(0);
        // Keep the synthetic three-word grid aligned to a cell boundary.
        u.pose.centre = [fx::Fx::ZERO; 3];
        let base = u.motion.pos.map(|c| c.to_int_trunc());
        let mut actual = Vec::new();
        let (lo, hi) = u.occupancy_bounds();
        cache_native_cells(&u, lo, hi, &mut actual);
        let expected = expected.into_iter().map(|p| {
            [0, 1, 2].map(|i| base[i] + p[i] as i32)
        }).collect::<Vec<_>>();
        assert_eq!(actual, expected);
        u.body.vol.cols.fill(0);
        actual.clear();
        cache_native_cells(&u, lo, hi, &mut actual);
        assert!(actual.is_empty());
    }

    #[test]
    fn factored_cell_frames_match_fixed_point_transforms_exactly() {
        use fx::Fx;
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let mut u = RangeUnit::of_kind(kind, [-73, 19, -21]);
            u.motion.drive.head = fx::angle::FULL / 7;
            u.motion.hull.up =
                sim_core::damage::V3::new(Fx::from_ratio(1, 7), Fx::ONE, Fx::from_ratio(-1, 5));
            u.update_pose(-fx::angle::FULL / 9);
            let (lo, hi) = u.occupancy_bounds();
            let mut got = Vec::new();
            cache_native_cells(&u, lo, hi, &mut got);
            got.sort_unstable();
            got.dedup();
            assert!(!got.is_empty());
            let mut seen = 0;
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    for z in lo[2]..=hi[2] {
                        if u.hit([x, y, z]).is_some() {
                            assert_eq!(got.get(seen), Some(&[x, y, z]));
                            seen += 1;
                        }
                    }
                }
            }
            assert_eq!(got.len(), seen);
        }
    }

    #[test]
    fn battle_occupancy_reuses_unchanged_units_and_invalidates_damage_and_aim() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.unit_yaws = vec![0; layout.units.len()];
        layout.battle = true;
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let window = TerrainWindow::around(sim.size(), [320, 96, 320], [640, 192, 640], 64);
        let mut v = Visual::default();
        assert_eq!(cached_cells(&sim, &window, &mut v), cells(&sim, &window));
        let initial = v.occupancy_rebuilds;
        assert_eq!(initial, sim.units.len());
        assert_eq!(cached_cells(&sim, &window, &mut v), cells(&sim, &window));
        assert_eq!(
            v.occupancy_rebuilds, initial,
            "unchanged battle re-created every shadow"
        );
        sim.units[0].revision += 1; // appearance-only dent, no removed voxel
        assert_eq!(cached_cells(&sim, &window, &mut v), cells(&sim, &window));
        assert_eq!(
            v.occupancy_rebuilds, initial,
            "a dent rebuilt unchanged occupancy"
        );
        sim.units[0].update_pose(fx::angle::FULL / 4);
        assert_eq!(cached_cells(&sim, &window, &mut v), cells(&sim, &window));
        assert_eq!(v.occupancy_rebuilds, initial + 1);
        sim.units[0].body.vol.cols.fill(0);
        sim.units[0].revision += 1;
        assert_eq!(cached_cells(&sim, &window, &mut v), cells(&sim, &window));
        assert_eq!(v.occupancy_rebuilds, initial + 2);
    }

    #[test]
    fn camera_shifts_cull_and_restore_shadows_without_stale_poses() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let mut visual = Visual::default();
        let windows = [
            TerrainWindow {
                origin: [96, 0, 256],
                dims: [256, 192, 256],
            },
            TerrainWindow {
                origin: [104, 0, 264],
                dims: [256, 192, 256],
            },
            TerrainWindow {
                origin: [360, 0, 264],
                dims: [256, 192, 256],
            },
            TerrainWindow {
                origin: [0, 0, 0],
                dims: [64, 64, 64],
            },
            TerrainWindow {
                origin: [96, 0, 256],
                dims: [256, 192, 256],
            },
        ];
        let initial = sim.units.len() + 1;
        for (step, window) in windows.iter().enumerate() {
            let before = visual.occupancy_rebuilds;
            assert_eq!(cached_cells(&sim, window, &mut visual), cells(&sim, window));
            if step == 0 {
                assert_eq!(visual.occupancy_rebuilds, initial);
            } else if step == 3 {
                assert_eq!(visual.occupancy_rebuilds, before);
            }
        }
        assert!(visual.occupancy_rebuilds > initial);
        let restored = visual.occupancy_rebuilds;
        // A body damaged while out of view must not return with old shadows.
        let outside = windows[3];
        sim.units[0].body.vol.cols.fill(0);
        sim.units[0].seg_gone.fill(true);
        sim.units[0].revision += 1;
        assert_eq!(
            cached_cells(&sim, &outside, &mut visual),
            cells(&sim, &outside)
        );
        assert_eq!(
            cached_cells(&sim, &windows[0], &mut visual),
            cells(&sim, &windows[0])
        );
        assert!(visual.occupancy_rebuilds > restored);
        let returned = visual.occupancy_rebuilds;
        assert_eq!(
            cached_cells(&sim, &windows[0], &mut visual),
            cells(&sim, &windows[0])
        );
        assert_eq!(visual.occupancy_rebuilds, returned);
    }

    #[test]
    fn prepared_occupancy_matches_sequential_publication() {
        let mut sim = occupancy_roster(8);
        let window = TerrainWindow {
            origin: [96, 0, 256],
            dims: [256, 192, 256],
        };
        let mut sequential = GasInput::default();
        let mut prepared = GasInput::default();
        sequential.terrain_words = Arc::new(vec![0; window.words()]);
        prepared.terrain_words = Arc::new(vec![0; window.words()]);
        write_window(&sim, &mut sequential, window, None);
        write_window(&sim, &mut prepared, window, None);
        let mut sequential_visual = Visual::default();
        let mut prepared_visual = Visual::default();
        for stage in 0..3 {
            if stage == 1 {
                sim.units[0].turret_delta += 1000;
            } else if stage == 2 {
                sim.units[0].body.vol.cols.fill(0);
                sim.units[0].revision += 1;
            }
            occupancy(&sim, &mut sequential, &mut sequential_visual);
            let next = prepare_occupancy(&sim, window, &mut prepared_visual);
            finish_occupancy(&sim, &mut prepared, &mut prepared_visual, next);
            assert_eq!(
                prepared.terrain_words, sequential.terrain_words,
                "stage {stage}"
            );
            assert_eq!(
                prepared.terrain_dirty, sequential.terrain_dirty,
                "stage {stage}"
            );
            assert_eq!(prepared.terrain_column_top, sequential.terrain_column_top);
            assert_eq!(prepared.terrain_revision, sequential.terrain_revision);
            assert_eq!(prepared_visual.occupied, sequential_visual.occupied);
            assert_eq!(prepared_visual.cached, sequential_visual.cached);
        }
    }

    #[test]
    fn moving_shadows_equal_a_fresh_volume_in_a_shifted_window() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let mut sim =
            range_sim(scaled_config(true, false, 1000), Some(&layout), false, None).unwrap();
        sim.control();
        sim.order_move([235, 365]);
        let window = TerrainWindow {
            origin: [96, 0, 256],
            dims: [256, 192, 256],
        };
        let mut gas = GasInput::default();
        gas.terrain_words = Arc::new(vec![0; window.words()]);
        write_window(&sim, &mut gas, window, None);
        let mut visual = Visual::default();
        packed::pack_sorted(&cells(&sim, &window), &mut visual.occupied);
        for _ in 0..8 {
            sim.step();
            occupancy(&sim, &mut gas, &mut visual);
        }
        // Cached stationary units must invalidate on damage as well as pose.
        sim.units[0].body.vol.cols.fill(0);
        sim.units[0].seg_gone.fill(true);
        sim.units[0].revision += 1;
        occupancy(&sim, &mut gas, &mut visual);
        let mut reference = GasInput::default();
        reference.terrain_words = Arc::new(vec![0; window.words()]);
        write_window(&sim, &mut reference, window, None);
        assert_eq!(gas.terrain_words, reference.terrain_words);
        for origin in [[104, 0, 264], [360, 0, 264], [96, 0, 256], [96, 0, 256]] {
            let had = gas.window;
            let next = TerrainWindow { origin, ..window };
            gas.terrain_dirty.clear();
            let uploaded = gas.terrain_words.as_ref().clone();
            write_window(&sim, &mut gas, next, Some(had));
            occupancy(&sim, &mut gas, &mut visual);
            let mut delivered = uploaded;
            for span in &gas.terrain_dirty {
                delivered[span.clone()].copy_from_slice(&gas.terrain_words[span.clone()]);
            }
            assert_eq!(
                delivered, *gas.terrain_words,
                "missing GPU patch at {origin:?}"
            );
            if origin == [104, 0, 264] {
                let changed: usize = gas.terrain_dirty.iter().map(|r| r.len()).sum();
                assert!(
                    changed < next.words() / 4,
                    "a short shift uploaded the full window"
                );
            }
            let mut fresh = GasInput::default();
            fresh.terrain_words = Arc::new(vec![0; next.words()]);
            write_window(&sim, &mut fresh, next, None);
            assert_eq!(
                gas.terrain_words, fresh.terrain_words,
                "shift to {origin:?}"
            );
        }
    }
    /// The shadow occupancy holds a walker's legs down to the ground, not
    /// only its root high above it (ADR-282).
    #[test]
    fn a_walker_shades_the_ground_with_its_legs() {
        let sim = BlastRange::with_layout(
            ExplosionConfig::from_ron(include_str!("../../../../../data/energy-cannon.ron"))
                .unwrap(),
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap(),
        )
        .unwrap();
        let (walker, u) = sim
            .units
            .iter()
            .enumerate()
            .find(|(_, u)| u.kind == RangeUnitKind::Strider)
            .expect("the cover range has a walker");
        let _ = walker;
        let low = u.at[1] + 12;
        let near = |i: usize| {
            let (x, y, z) = (
                (i % 640) as i32,
                (i / 640 % 192) as i32,
                (i / 640 / 192) as i32,
            );
            y < low && (x - u.at[0]).abs() <= 16 && (z - u.at[2]).abs() <= 16
        };
        let window =
            render::gas::TerrainWindow::around(sim.size(), [320, 96, 320], [640, 192, 640], 64);
        let legs = cells(&sim, &window)
            .into_iter()
            .filter(|&i| near(i))
            .count();
        let min_legs = if u.body.mm >= 200 { 250 } else { 500 };
        assert!(legs > min_legs, "only {legs} occupied cells under the walker");
        // The root alone reaches no lower than its belly.
        let root_low = (0..u.body.vol.ny as usize)
            .find(|&y| {
                (0..u.body.vol.nz as usize)
                    .any(|z| (0..u.body.vol.nx as usize).any(|x| u.body.vol.get(x, y, z)))
            })
            .unwrap();
        let world_low = root_low as i32 * i32::from(u.body.mm) / i32::from(voxel::unit::WORLD_MM);
        assert!(
            world_low >= 12,
            "the root itself reaches y {root_low} (world {world_low})"
        );
    }

    #[derive(Resource, Default)]
    struct PoseDirtyTracker {
        local: Vec<usize>,
        global: Vec<usize>,
    }

    fn record_pose_dirty(
        local: Query<&Witness, Changed<Transform>>,
        global: Query<&Witness, Changed<GlobalTransform>>,
        mut tracker: ResMut<PoseDirtyTracker>,
    ) {
        tracker.local = local.iter().map(|w| w.0).collect();
        tracker.global = global.iter().map(|w| w.0).collect();
    }

    fn stationary_test_scene() -> Scene {
        use fx::Fx;
        use sim_core::damage::V3;

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        let mut sim = BlastRange::new(config(false, false));
        let kinds = [
            RangeUnitKind::Tank,
            RangeUnitKind::Strider,
            RangeUnitKind::Walker04,
            RangeUnitKind::Commander,
            RangeUnitKind::KilFactoryT1,
            RangeUnitKind::ArtilleryTurretT3,
        ];
        layout.units = kinds
            .iter()
            .enumerate()
            .map(|(i, &kind)| modding::range::RangeUnitDef {
                weapon: None,
                kind,
                at: [160 + i as i32 * 80, 16, 280],
                allied: true,
            })
            .collect();
        sim.layout = Some(layout);
        sim.units = kinds
            .iter()
            .enumerate()
            .map(|(i, &kind)| {
                let at = [160 + i as i32 * 80, 16, 280];
                let mut u = RangeUnit::of_kind(kind, at);
                u.motion.drive.head = (i as i32 + 1) * 977;
                u.motion.hull.up =
                    V3::new(Fx::from_ratio(1, 20), Fx::ONE, Fx::from_ratio(-1, 25));
                for (j, foot) in u.motion.feet.iter_mut().enumerate() {
                    foot.contact = Some(sim_core::gait::Contact {
                        pos: V3::new(
                            Fx::from_int(at[0] + j as i32 * 3 - 4),
                            Fx::from_int(16),
                            Fx::from_int(at[2] + j as i32 * 2 - 3),
                        ),
                        head: u.motion.drive.head + j as i32 * 311,
                        normal: V3::new(Fx::from_ratio(1, 16), Fx::ONE, Fx::ZERO),
                    });
                }
                if kind == RangeUnitKind::ArtilleryTurretT3 {
                    u.turret_pitch = fx::angle::FULL / 18;
                }
                let turret_yaw = u.motion.drive.head + fx::angle::FULL / 15;
                u.update_pose(turret_yaw);
                if kind == RangeUnitKind::Walker04 {
                    u.set_arm_targets([[900, 120, 320]; 4], turret_yaw);
                } else if kind == RangeUnitKind::Commander {
                    u.set_arm_targets(
                        [[720, 110, 340], [720, 110, 340], [0, 0, 0], [0; 3]],
                        turret_yaw,
                    );
                }
                u
            })
            .collect();
        sim.battle =
            sim_core::blast::battle::Battle::new(&sim.units, sim.config.unit_ablation_resistance);
        Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 420,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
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

    #[test]
    fn foundry_studio_gun_subtick_foot_swing_arc() {
        let mut scene = stationary_test_scene();
        let mut unit = RangeUnit::of_kind(RangeUnitKind::Spider, [256, 16, 256]);
        assert!(unit.authored_template().is_some());
        let sim_rig = unit.motion.rigs()[0].clone();
        let gait = sim_core::gait::Gait {
            stride: fx::Fx::from_int(16),
            duty: fx::Fx::from_ratio(3, 4),
            lift: fx::Fx::from_int(4),
            offset: [0; 4],
        };
        let floor = |_: fx::Fx, _: fx::Fx| fx::Fx::from_int(16);
        let root = unit.pose;
        let stance = sim_core::gait::Stance {
            grounded: true,
            root: &root,
            head: 0,
            phase: 0,
            lift_scale: fx::Fx::ONE,
            linear: sim_core::damage::V3::ZERO,
            angular: 0,
            cycles: fx::Fx::ZERO,
            gait: &gait,
            floor: &floor,
        };
        unit.motion.feet[0].step(&sim_rig, &stance);
        let previous_feet = feet_of(&unit);
        let swing_stance = sim_core::gait::Stance {
            phase: fx::angle::FULL * 9 / 10,
            cycles: fx::Fx::from_ratio(1, 20),
            ..stance
        };
        unit.motion.feet[0].step(&sim_rig, &swing_stance);
        unit.motion.feet[0].step(&sim_rig, &swing_stance);
        assert!(unit.motion.feet[0].swing_state().is_some());
        unit.update_pose(0);
        let foot_index = usize::from(unit.body.legs[0].foot.expect("Spider foot"));
        let other_foot = usize::from(unit.body.legs[1].foot.expect("second Spider foot"));
        scene.sim.gun = unit;
        let p = pose(&scene.sim.gun);
        let leg_count = scene.sim.gun.motion.feet.len();
        let visual = Visual {
            previous: vec![p],
            previous_feet: vec![previous_feet],
            previous_swings: vec![vec![None; leg_count]],
            previous_foot_vels: vec![vec![Vec3::ZERO; leg_count]],
            ..Visual::default()
        };
        scene.acc = 0.1 / sim_core::TICKS_PER_SECOND as f32;
        let early = gun_segments(&scene, &visual, p);
        scene.acc = 0.8 / sim_core::TICKS_PER_SECOND as f32;
        let late = gun_segments(&scene, &visual, p);
        assert!(
            early[foot_index]
                .translation
                .distance(late[foot_index].translation)
                > 0.0001,
            "studio foot stayed at its 20 Hz pose: swing={:?}, early={:?}, late={:?}",
            scene.sim.gun.motion.feet[0].swing_state(),
            early[foot_index].translation,
            late[foot_index].translation,
        );
        assert_eq!(early[other_foot], late[other_foot]);
    }

    fn fresh_uncached_transforms(
        source_scene: &Scene,
        source_visual: &Visual,
        specs: &[(usize, Transform, Option<usize>, bool)],
    ) -> Vec<TransformBits> {
        let mut fresh_scene = stationary_test_scene();
        fresh_scene.sim.units = source_scene
            .sim
            .units
            .iter()
            .map(|u| {
                let mut copy = RangeUnit::of_kind(u.kind, u.at);
                copy.motion = u.motion.clone();
                copy.pose = u.pose;
                copy.turret_delta = u.turret_delta;
                copy.turret_pitch = u.turret_pitch;
                copy.seg_frames = u.seg_frames.clone();
                copy.arm_targets = u.arm_targets;
                copy.status = u.status;
                copy
            })
            .collect();
        fresh_scene.generation = source_scene.generation;
        fresh_scene.paused = source_scene.paused;
        fresh_scene.realtime = source_scene.realtime;
        fresh_scene.acc = source_scene.acc;
        fresh_scene.sim.tick = source_scene.sim.tick;

        let fresh_visual = Visual {
            previous: source_visual.previous.clone(),
            prev_previous: source_visual.prev_previous.clone(),
            previous_tangents: source_visual.previous_tangents.clone(),
            previous_driving: source_visual.previous_driving.clone(),
            previous_feet: source_visual.previous_feet.clone(),
            previous_swings: source_visual.previous_swings.clone(),
            previous_bores: source_visual.previous_bores.clone(),
            battle_turrets: source_visual.battle_turrets.clone(),
            battle_heads: source_visual.battle_heads.clone(),
            previous_arms: source_visual.previous_arms.clone(),
            previous_siege_pitches: source_visual.previous_siege_pitches.clone(),
            rigs: source_visual.rigs.clone(),
            ..default()
        };

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::transform::TransformPlugin))
            .insert_resource(fresh_scene)
            .insert_resource(fresh_visual)
            .add_systems(Update, animate);
        let entities: Vec<_> = specs
            .iter()
            .map(|&(unit, local, seg, turret)| {
                app.world_mut()
                    .spawn((Witness(unit, local, seg, turret), Transform::default()))
                    .id()
            })
            .collect();
        app.update();
        entities
            .into_iter()
            .map(|e| transform_bits(*app.world().get::<Transform>(e).unwrap()))
            .collect()
    }

    #[test]
    fn stationary_roster_skips_pose_and_ik_with_bit_identical_transforms_and_wakes_on_changes() {
        use fx::Fx;

        let scene = stationary_test_scene();
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };
        let mut visual = Visual::default();
        before(&scene.sim, &mut visual, &window);

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::transform::TransformPlugin));
        let mut specs = Vec::new();
        let mut entities = Vec::new();
        for (i, unit) in scene.sim.units.iter().enumerate() {
            for segment in [None]
                .into_iter()
                .chain((0..unit.body.segments.len()).map(Some))
            {
                for turret in [false, true] {
                    let local = Transform::from_xyz(0.4, -0.25, 1.1)
                        .with_rotation(Quat::from_rotation_x(0.13))
                        .with_scale(Vec3::new(1.0, 1.5, 0.75));
                    specs.push((i, local, segment, turret));
                    entities.push(
                        app.world_mut()
                            .spawn((Witness(i, local, segment, turret), Transform::default()))
                            .id(),
                    );
                }
            }
        }
        app.insert_resource(scene)
            .insert_resource(visual)
            .init_resource::<PoseDirtyTracker>()
            .add_systems(Update, animate)
            .add_systems(
                PostUpdate,
                record_pose_dirty.after(bevy::transform::TransformSystems::Propagate),
            );

        let assert_bit_identical =
            |app: &App, specs: &[(usize, Transform, Option<usize>, bool)], entities: &[Entity]| {
                let s = app.world().resource::<Scene>();
                let v = app.world().resource::<Visual>();
                let expected = fresh_uncached_transforms(s, v, specs);
                let actual: Vec<_> = entities
                    .iter()
                    .map(|&e| transform_bits(*app.world().get::<Transform>(e).unwrap()))
                    .collect();
                assert_eq!(actual, expected);
            };

        // Frame 1: initial placement builds all 6 ActorFrames and matches uncached transforms bit-for-bit.
        app.update();
        assert_eq!(app.world().resource::<Visual>().pose_rebuilds, 6);
        assert!(app
            .world()
            .resource::<Visual>()
            .frame_poses
            .iter()
            .all(|f| !f.unchanged));
        assert_bit_identical(&app, &specs, &entities);

        // Stationary subsequent frames across varying realtime fractions hit `unchanged` with 0 rebuilds.
        for alpha in [0.0, 0.17, 0.37, 0.63, 0.91, 1.0] {
            app.world_mut().resource_mut::<Scene>().acc =
                alpha / sim_core::TICKS_PER_SECOND as f32;
            app.world_mut().clear_trackers();
            app.update();
            let v = app.world().resource::<Visual>();
            assert_eq!(v.pose_rebuilds, 6, "rebuilt stationary unit at alpha={alpha}");
            assert!(
                v.frame_poses.iter().all(|f| f.unchanged),
                "expected all 6 kinds unchanged at alpha={alpha}"
            );
            assert!(app.world().resource::<PoseDirtyTracker>().local.is_empty());
            assert!(app.world().resource::<PoseDirtyTracker>().global.is_empty());
            assert_bit_identical(&app, &specs, &entities);
        }

        // Newly spawned Witness on a stationary Strider gets transformed via Added<Witness> without waking any ActorFrame.
        {
            let extra_local = Transform::from_xyz(1.2, 0.8, -0.5);
            specs.push((1, extra_local, Some(0), false));
            entities.push(
                app.world_mut()
                    .spawn((Witness(1, extra_local, Some(0), false), Transform::default()))
                    .id(),
            );
        }
        app.world_mut().clear_trackers();
        app.update();
        assert_eq!(app.world().resource::<Visual>().pose_rebuilds, 6);
        assert!(app
            .world()
            .resource::<Visual>()
            .frame_poses
            .iter()
            .all(|f| f.unchanged));
        assert_eq!(app.world().resource::<PoseDirtyTracker>().local, vec![1]);
        assert_bit_identical(&app, &specs, &entities);

        // Helper: settle history so all 6 units return to stationary `unchanged == true`.
        let settle = |app: &mut App| {
            let w = app.world_mut();
            w.resource_scope(|w, scene: Mut<Scene>| {
                let mut v = w.resource_mut::<Visual>();
                before(&scene.sim, &mut v, &window);
            });
            app.world_mut().resource_mut::<Scene>().acc =
                0.25 / sim_core::TICKS_PER_SECOND as f32;
            app.update();
            app.world_mut().clear_trackers();
            app.update();
            assert!(app
                .world()
                .resource::<Visual>()
                .frame_poses
                .iter()
                .all(|f| f.unchanged));
        };

        // 1. Move Tank (slot 0) -> only slot 0 wakes, bit-identical to uncached animate.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.acc = 0.42 / sim_core::TICKS_PER_SECOND as f32;
            let u = &mut s.sim.units[0];
            u.motion.pos[0] = u.motion.pos[0].add(Fx::from_int(14));
            let head = u.motion.drive.head;
            u.update_pose(head);
        }
        let prior_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        app.world_mut().clear_trackers();
        app.update();
        assert_eq!(
            app.world().resource::<Visual>().pose_rebuilds,
            prior_rebuilds + 1
        );
        assert!(!app.world().resource::<Visual>().frame_poses[0].unchanged);
        assert!(app.world().resource::<Visual>().frame_poses[1..]
            .iter()
            .all(|f| f.unchanged));
        assert!(app
            .world()
            .resource::<PoseDirtyTracker>()
            .local
            .iter()
            .all(|&id| id == 0));
        assert_bit_identical(&app, &specs, &entities);
        settle(&mut app);

        // 2. Rotate KilFactoryT1 (slot 4) -> only slot 4 wakes.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.acc = 0.35 / sim_core::TICKS_PER_SECOND as f32;
            let u = &mut s.sim.units[4];
            u.motion.drive.head += fx::angle::FULL / 12;
            let head = u.motion.drive.head;
            u.update_pose(head);
        }
        let prior_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        app.world_mut().clear_trackers();
        app.update();
        assert_eq!(
            app.world().resource::<Visual>().pose_rebuilds,
            prior_rebuilds + 1
        );
        assert!(!app.world().resource::<Visual>().frame_poses[4].unchanged);
        assert_bit_identical(&app, &specs, &entities);
        settle(&mut app);

        // 3. Aim ArtilleryTurretT3 elevation & traverse (slot 5) -> only slot 5 wakes.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.acc = 0.58 / sim_core::TICKS_PER_SECOND as f32;
            let u = &mut s.sim.units[5];
            u.turret_pitch = fx::angle::FULL / 9;
            let yaw = u.motion.drive.head + fx::angle::FULL / 6;
            u.update_pose(yaw);
        }
        let prior_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        app.world_mut().clear_trackers();
        app.update();
        assert_eq!(
            app.world().resource::<Visual>().pose_rebuilds,
            prior_rebuilds + 1
        );
        assert!(!app.world().resource::<Visual>().frame_poses[5].unchanged);
        assert_bit_identical(&app, &specs, &entities);
        settle(&mut app);

        // 4. Step Strider foot (slot 1) -> only slot 1 wakes.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.acc = 0.47 / sim_core::TICKS_PER_SECOND as f32;
            let c = s.sim.units[1].motion.feet[0].contact.as_mut().unwrap();
            c.pos.x = c.pos.x.add(Fx::from_int(5));
            c.pos.y = c.pos.y.add(Fx::from_int(2));
            let yaw1 = s.sim.units[1].motion.drive.head;
            s.sim.units[1].update_pose(yaw1);
        }
        let prior_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        app.world_mut().clear_trackers();
        app.update();
        assert_eq!(
            app.world().resource::<Visual>().pose_rebuilds,
            prior_rebuilds + 1
        );
        assert!(!app.world().resource::<Visual>().frame_poses[1].unchanged);
        assert_bit_identical(&app, &specs, &entities);
        settle(&mut app);

        // 5. Aim Walker04 arms (slot 2) and Commander arms (slot 3) -> only slots 2 and 3 wake.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.acc = 0.66 / sim_core::TICKS_PER_SECOND as f32;
            let yaw2 = s.sim.units[2].motion.drive.head;
            s.sim.units[2].set_arm_targets([[980, 175, 510]; 4], yaw2);
            let yaw3 = s.sim.units[3].motion.drive.head;
            s.sim.units[3].set_arm_targets(
                [[810, 165, 490], [810, 165, 490], [1, 0, 0], [0; 3]],
                yaw3,
            );
        }
        let prior_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        app.world_mut().clear_trackers();
        app.update();
        assert_eq!(
            app.world().resource::<Visual>().pose_rebuilds,
            prior_rebuilds + 2
        );
        assert!(!app.world().resource::<Visual>().frame_poses[2].unchanged);
        assert!(!app.world().resource::<Visual>().frame_poses[3].unchanged);
        assert_bit_identical(&app, &specs, &entities);

        // Reset clears cached PoseStamps and rebuilds all 6 cleanly on the next frame.
        reset(&mut app.world_mut().resource_mut::<Visual>());
        assert_eq!(app.world().resource::<Visual>().pose_rebuilds, 0);
        assert!(app.world().resource::<Visual>().pose_caches.is_empty());
        app.update();
        assert_eq!(app.world().resource::<Visual>().pose_rebuilds, 6);
        assert_bit_identical(&app, &specs, &entities);
    }

    #[test]
    #[ignore = "manual R&D micro-benchmark"]
    fn bench_animate_512_stationary_vs_moving_units() {
        use bevy::ecs::schedule::Schedule;
        use fx::Fx;
        use std::time::Instant;

        let mut scene = stationary_test_scene();
        scene.sim.units.clear();
        for i in 0..512usize {
            let kind = if i % 2 == 0 {
                RangeUnitKind::Tank
            } else {
                RangeUnitKind::Strider
            };
            let at = [80 + (i % 32) as i32 * 30, 16, 80 + (i / 32) as i32 * 30];
            scene.sim.units.push(RangeUnit::of_kind(kind, at));
        }
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };
        let mut visual = Visual::default();
        before(&scene.sim, &mut visual, &window);

        let mut world = World::new();
        let mut witness_count = 0usize;
        for (i, unit) in scene.sim.units.iter().enumerate() {
            for segment in [None]
                .into_iter()
                .chain((0..unit.body.segments.len()).map(Some))
            {
                let local = Transform::from_xyz(0.3, 0.1, -0.4);
                world.spawn((Witness(i, local, segment, segment.is_none()), Transform::default()));
                witness_count += 1;
            }
        }
        world.insert_resource(scene);
        world.insert_resource(visual);
        let mut schedule = Schedule::default();
        schedule.add_systems(animate);

        // Initial frame populates PoseStamps and transforms Added<Witness>.
        schedule.run(&mut world);
        world.clear_trackers();

        // 1) Stationary 512 units across 64 varying interpolation fractions.
        let rebuilds_before_idle = world.resource::<Visual>().pose_rebuilds;
        let mut stationary_us = Vec::with_capacity(64);
        for step in 0..64u32 {
            let alpha = (step as f32 + 0.5) / 64.0;
            world.resource_mut::<Scene>().acc = alpha / sim_core::TICKS_PER_SECOND as f32;
            let t0 = Instant::now();
            schedule.run(&mut world);
            stationary_us.push(t0.elapsed().as_secs_f64() * 1e6);
            world.clear_trackers();
        }
        assert_eq!(world.resource::<Visual>().pose_rebuilds, rebuilds_before_idle);

        // 2) Moving 512 units (advancing pose & foot contact every step) across 64 frames.
        let mut moving_us = Vec::with_capacity(64);
        for step in 0..64u32 {
            world.resource_scope(|w, mut s: Mut<Scene>| {
                let mut v = w.resource_mut::<Visual>();
                before(&s.sim, &mut v, &window);
                s.sim.tick += 1;
                s.acc = 0.45 / sim_core::TICKS_PER_SECOND as f32;
                for u in &mut s.sim.units {
                    u.motion.pos[0] = u.motion.pos[0].add(Fx::from_int(3));
                    u.motion.drive.head += 64;
                    if let Some(c) = u.motion.feet.get_mut(0).and_then(|f| f.contact.as_mut()) {
                        c.pos.x = c.pos.x.add(Fx::from_int(2 + (step & 1) as i32));
                    }
                    let head = u.motion.drive.head;
                    u.update_pose(head);
                }
            });
            let t0 = Instant::now();
            schedule.run(&mut world);
            moving_us.push(t0.elapsed().as_secs_f64() * 1e6);
            world.clear_trackers();
        }

        stationary_us.sort_by(f64::total_cmp);
        moving_us.sort_by(f64::total_cmp);
        let stat_med = stationary_us[stationary_us.len() / 2];
        let mov_med = moving_us[moving_us.len() / 2];
        println!(
            "BENCH moving::animate 512 units (256 Tank + 256 Strider, {witness_count} Witness parts): stationary_median_us={stat_med:.2} moving_median_us={mov_med:.2} speedup={:.2}x",
            mov_med / stat_med.max(0.01)
        );
    }

    #[test]
    fn subtick_foot_swing_arc_lifts_above_chord_and_preserves_stationary_skip() {
        use fx::Fx;
        use sim_core::damage::V3;

        let mut scene = stationary_test_scene();
        scene.sim.units.truncate(1);
        scene.sim.units[0] = RangeUnit::with_body(
            RangeUnitKind::Strider,
            [200, 16, 280],
            voxel::unit::strider(),
        );
        scene.sim.battle = sim_core::blast::battle::Battle::new(
            &scene.sim.units,
            scene.sim.config.unit_ablation_resistance,
        );

        let sim_rigs = sim_core::gait::rigs_of(&scene.sim.units[0].body);
        assert!(!sim_rigs.is_empty());
        let gait_cfg = sim_core::gait::Gait {
            stride: Fx::from_int(8),
            duty: Fx::from_ratio(1, 2),
            lift: Fx::from_int(2),
            offset: [0; 4],
        };
        let floor = |_: Fx, _: Fx| Fx::from_int(16);
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };

        // Tick 0: plant all feet cleanly on flat ground at y = 16.
        {
            let u = &mut scene.sim.units[0];
            u.motion.drive.head = 0;
            u.motion.hull.up = V3::UP;
            u.update_pose(0);
            let root = u.pose;
            for (j, rig) in sim_rigs.iter().enumerate() {
                let stance_phase =
                    gait_cfg.offset[rig.support.min(3)].wrapping_add(rig.phase_shift);
                let stance = sim_core::gait::Stance {
                    grounded: true,
                    root: &root,
                    head: 0,
                    phase: stance_phase,
                    lift_scale: Fx::ONE,
                    linear: V3::ZERO,
                    angular: 0,
                    cycles: Fx::ZERO,
                    gait: &gait_cfg,
                    floor: &floor,
                };
                u.motion.feet[j].step(rig, &stance);
                assert!(u.motion.feet[j].planted());
                assert!(u.motion.feet[j].swing_state().is_none());
            }
        }

        let swing_phase = gait_cfg.offset[sim_rigs[0].support.min(3)]
            .wrapping_add(sim_rigs[0].phase_shift)
            .wrapping_add(fx::angle::HALF);

        // Tick 1 & 2: initiate swing on leg 0 (progress = 0.0) and step to progress = 0.25.
        for _ in 0..2 {
            let u = &mut scene.sim.units[0];
            u.motion.pos[0] = u.motion.pos[0].add(Fx::ONE);
            u.update_pose(0);
            let root = u.pose;
            let stance = sim_core::gait::Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: swing_phase,
                lift_scale: Fx::ONE,
                linear: V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
                angular: 0,
                cycles: Fx::from_ratio(1, 8),
                gait: &gait_cfg,
                floor: &floor,
            };
            u.motion.feet[0].step(&sim_rigs[0], &stance);
        }
        assert!(scene.sim.units[0].motion.feet[0].swing_state().is_some());

        // Capture tick history at progress = 0.25, then step across the apex to progress = 0.75.
        let mut visual = Visual::default();
        before(&scene.sim, &mut visual, &window);
        assert!(visual.previous_swings[0][0].is_some());
        {
            let u = &mut scene.sim.units[0];
            u.motion.pos[0] = u.motion.pos[0].add(Fx::from_int(2));
            u.update_pose(0);
            let root = u.pose;
            let stance = sim_core::gait::Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: swing_phase,
                lift_scale: Fx::ONE,
                linear: V3::new(Fx::from_int(2), Fx::ZERO, Fx::ZERO),
                angular: 0,
                cycles: Fx::from_ratio(1, 4),
                gait: &gait_cfg,
                floor: &floor,
            };
            u.motion.feet[0].step(&sim_rigs[0], &stance);
        }
        assert!(scene.sim.units[0].motion.feet[0].swing_state().is_some());

        let w = visual.previous_feet[0][0].unwrap();
        let was_vel = visual.previous_foot_vels[0][0];
        let prev_swing = visual.previous_swings[0][0];
        let now = foot_of(&scene.sim.units[0].motion.feet[0].contact.unwrap());
        let cur_swing = swing_arc_of(&scene.sim.units[0].motion.feet[0]);

        let c0 = interpolate_foot_contact(Some(w), was_vel, prev_swing, now, cur_swing, 0.0);
        let cmid = interpolate_foot_contact(Some(w), was_vel, prev_swing, now, cur_swing, 0.5);
        let c1 = interpolate_foot_contact(Some(w), was_vel, prev_swing, now, cur_swing, 1.0);
        assert_eq!(contact_bits(c0), contact_bits(w));
        assert_eq!(contact_bits(c1), contact_bits(now));
        let chord_mid_y = (w.pos.y + now.pos.y) * 0.5;
        assert!(
            cmid.pos.y > chord_mid_y + 0.25,
            "sub-tick swing at t=0.5 must lift above linear chord: {} vs {}",
            cmid.pos.y,
            chord_mid_y
        );

        // Verify full ECS animate pipeline across t = 0.0, 0.5, 1.0, touchdown, and stationary skip.
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::transform::TransformPlugin));
        for segment in [None]
            .into_iter()
            .chain((0..scene.sim.units[0].body.segments.len()).map(Some))
        {
            app.world_mut()
                .spawn((Witness(0, Transform::default(), segment, false), Transform::default()));
        }
        app.insert_resource(scene)
            .insert_resource(visual)
            .add_systems(Update, animate);

        let sample_ankle = |app: &mut App, alpha: f32| -> Vec3 {
            app.world_mut().resource_mut::<Scene>().acc =
                alpha / sim_core::TICKS_PER_SECOND as f32;
            app.update();
            let af = &app.world().resource::<Visual>().frame_poses[0];
            af.pos + af.hull * af.legs[0].ankle.pos
        };

        let a0 = sample_ankle(&mut app, 0.0);
        let amid = sample_ankle(&mut app, 0.5);
        let a1 = sample_ankle(&mut app, 1.0);
        assert!((a0 - w.pos).length() < 1e-3);
        assert!((a1 - now.pos).length() < 1e-3);
        assert!(amid.y > (a0.y + a1.y) * 0.5 + 0.25);

        // Touchdown tick (0.75 -> 1.0): cushioned ease-out settle onto ground.
        app.world_mut().resource_scope(|world, mut s: Mut<Scene>| {
            let mut v = world.resource_mut::<Visual>();
            before(&s.sim, &mut v, &window);
            let u = &mut s.sim.units[0];
            u.motion.pos[0] = u.motion.pos[0].add(Fx::ONE);
            u.update_pose(0);
            let root = u.pose;
            let stance = sim_core::gait::Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: swing_phase,
                lift_scale: Fx::ONE,
                linear: V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
                angular: 0,
                cycles: Fx::from_ratio(1, 4),
                gait: &gait_cfg,
                floor: &floor,
            };
            u.motion.feet[0].step(&sim_rigs[0], &stance);
            assert!(u.motion.feet[0].planted());
            assert!(u.motion.feet[0].swing_state().is_none());
        });

        let w_td = app.world().resource::<Visual>().previous_feet[0][0].unwrap();
        let now_td =
            foot_of(&app.world().resource::<Scene>().sim.units[0].motion.feet[0].contact.unwrap());
        let td0 = sample_ankle(&mut app, 0.0);
        let td_mid = sample_ankle(&mut app, 0.5);
        let td1 = sample_ankle(&mut app, 1.0);
        assert!((td0 - w_td.pos).length() < 1e-3);
        assert!((td1 - now_td.pos).length() < 1e-3);
        assert!(td_mid.y >= now_td.pos.y - 1e-4 && td_mid.y < (w_td.pos.y + now_td.pos.y) * 0.5);

        // Once settled and stationary, PoseStamp skips rebuilds across all sub-tick fractions.
        app.world_mut().resource_scope(|world, s: Mut<Scene>| {
            let mut v = world.resource_mut::<Visual>();
            before(&s.sim, &mut v, &window);
            assert!(v.previous_swings[0].iter().all(Option::is_none));
        });
        let _ = sample_ankle(&mut app, 0.25);
        let settled_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        for alpha in [0.0, 0.2, 0.5, 0.8, 1.0] {
            let _ = sample_ankle(&mut app, alpha);
            let v = app.world().resource::<Visual>();
            assert_eq!(v.pose_rebuilds, settled_rebuilds);
            assert!(v.frame_poses[0].unchanged);
        }
    }

    #[test]
    fn hermite_curved_turn_eliminates_200fps_hull_kinks_without_overshoot_or_stationary_rebuilds() {
        use fx::Fx;
        use sim_core::damage::V3;

        let mut scene = stationary_test_scene();
        scene.sim.units.truncate(1);
        scene.sim.units[0] = RangeUnit::of_kind(RangeUnitKind::Strider, [200, 16, 280]);
        scene.sim.battle = sim_core::blast::battle::Battle::new(
            &scene.sim.units,
            scene.sim.config.unit_ablation_resistance,
        );
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };

        let set_arc_tick = |u: &mut RangeUnit, theta: f32, driving: bool| {
            let x = 200.0 + 30.0 * theta.sin();
            let z = 280.0 + 30.0 * (1.0 - theta.cos());
            let y = 16.0 + 1.5 * theta;
            let q = |v: f32| Fx::from_ratio((v * 1000.0).round() as i32, 1000);
            u.motion.pos = [q(x), q(y), q(z)];
            u.motion.drive.head =
                ((theta / std::f32::consts::TAU) * fx::angle::FULL as f32).round() as i32;
            u.motion.drive.vel = if driving { Fx::from_int(60) } else { Fx::ZERO };
            u.motion.drive.yaw_rate = if driving { 1600 } else { 0 };
            u.motion.hull.up = V3::new(q(0.04 * theta.cos()), Fx::ONE, q(0.03 * theta.sin()));
            let head = u.motion.drive.head;
            u.update_pose(head);
            // Keep planted feet stable on ground so only hull motion is isolated.
            for (j, foot) in u.motion.feet.iter_mut().enumerate() {
                foot.contact = Some(sim_core::gait::Contact {
                    pos: V3::new(
                        Fx::from_int(205 + j as i32 * 4),
                        Fx::from_int(16),
                        Fx::from_int(278 + j as i32 * 3),
                    ),
                    head,
                    normal: V3::UP,
                });
            }
        };

        set_arc_tick(&mut scene.sim.units[0], 0.0, true);
        let mut visual = Visual::default();
        before(&scene.sim, &mut visual, &window);
        set_arc_tick(&mut scene.sim.units[0], 0.16, true);
        before(&scene.sim, &mut visual, &window);
        set_arc_tick(&mut scene.sim.units[0], 0.34, true);

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::transform::TransformPlugin));
        for segment in [None]
            .into_iter()
            .chain((0..scene.sim.units[0].body.segments.len()).map(Some))
        {
            app.world_mut()
                .spawn((Witness(0, Transform::default(), segment, false), Transform::default()));
        }
        app.insert_resource(scene)
            .insert_resource(visual)
            .add_systems(Update, animate);

        let sample_hull = |app: &mut App, alpha: f32| -> (Vec3, Quat) {
            app.world_mut().resource_mut::<Scene>().acc =
                alpha / sim_core::TICKS_PER_SECOND as f32;
            app.update();
            let af = &app.world().resource::<Visual>().frame_poses[0];
            (af.pos, af.hull)
        };

        let dt_tick = 1.0 / sim_core::TICKS_PER_SECOND as f32;
        let eps = 0.01_f32;
        let p1 = app.world().resource::<Visual>().previous[0].pos;
        let p2 = pose(&app.world().resource::<Scene>().sim.units[0]).pos;
        let (h_2_pre, q_2_pre) = sample_hull(&mut app, 1.0 - eps);
        let (h_2_end, q_2_end) = sample_hull(&mut app, 1.0);
        assert!((h_2_end - p2).length() < 1e-4);

        // Advance to tick 3 along the curved turn.
        app.world_mut().resource_scope(|world, mut s: Mut<Scene>| {
            let mut v = world.resource_mut::<Visual>();
            before(&s.sim, &mut v, &window);
            s.sim.tick += 1;
            set_arc_tick(&mut s.sim.units[0], 0.54, true);
        });
        let p3 = pose(&app.world().resource::<Scene>().sim.units[0]).pos;
        let (h_3_start, q_3_start) = sample_hull(&mut app, 0.0);
        let (h_3_post, q_3_post) = sample_hull(&mut app, eps);
        assert!((h_3_start - p2).length() < 1e-4);

        let lin_v_in = (p2 - p1) / dt_tick;
        let lin_v_out = (p3 - p2) / dt_tick;
        let lin_kink = (lin_v_out - lin_v_in).length();
        let herm_v_in = (h_2_end - h_2_pre) / (eps * dt_tick);
        let herm_v_out = (h_3_post - h_3_start) / (eps * dt_tick);
        let herm_kink = (herm_v_out - herm_v_in).length();
        assert!(lin_kink > 20.0, "expected curved chord kink > 20 u/s, got {lin_kink}");
        assert!(
            herm_kink < 1.0,
            "Hermite hull velocity kink across 50 ms tick must be ~0, got {herm_kink} vs {lin_kink}"
        );
        assert!(q_2_end.angle_between(q_3_start) < 1e-5);
        let w_in = q_2_pre.angle_between(q_2_end) / (eps * dt_tick);
        let w_out = q_3_start.angle_between(q_3_post) / (eps * dt_tick);
        assert!((w_out - w_in).abs() < 0.5, "hull orientation rate kink: {w_in} -> {w_out}");

        // Braking stop tick: drive.vel drops to 0 -> zero overshoot past stop_pos.
        app.world_mut().resource_scope(|world, mut s: Mut<Scene>| {
            let mut v = world.resource_mut::<Visual>();
            before(&s.sim, &mut v, &window);
            s.sim.tick += 1;
            set_arc_tick(&mut s.sim.units[0], 0.60, false);
        });
        let stop_pos = pose(&app.world().resource::<Scene>().sim.units[0]).pos;
        for sub in 0..=10 {
            let (p_sub, _) = sample_hull(&mut app, sub as f32 * 0.1);
            assert!(p_sub.x <= stop_pos.x + 1e-4, "overshot x: {} > {}", p_sub.x, stop_pos.x);
            assert!(p_sub.y <= stop_pos.y + 1e-4, "overshot y: {} > {}", p_sub.y, stop_pos.y);
            assert!(p_sub.z <= stop_pos.z + 1e-4, "overshot z: {} > {}", p_sub.z, stop_pos.z);
        }

        // Stationary tick after stop: 0 overshoot and 0 PoseStamp rebuilds across 200 FPS sub-frames.
        app.world_mut().resource_scope(|world, mut s: Mut<Scene>| {
            let mut v = world.resource_mut::<Visual>();
            before(&s.sim, &mut v, &window);
            s.sim.tick += 1;
        });
        let _ = sample_hull(&mut app, 0.0);
        let stationary_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        for sub in 0..=10 {
            let (p_stat, _) = sample_hull(&mut app, sub as f32 * 0.1);
            assert!((p_stat - stop_pos).length() < 1e-5);
            let v = app.world().resource::<Visual>();
            assert_eq!(v.pose_rebuilds, stationary_rebuilds);
            assert!(v.frame_poses[0].unchanged);
        }

        // 3-phase swing ankle pitch in `interpolate_foot_contact` preserves exact t=0/t=1 endpoints.
        let w_flat = Contact {
            pos: Vec3::ZERO,
            rot: Quat::IDENTITY,
        };
        let now_p30 = Contact {
            pos: Vec3::new(2.0, 0.6, 0.0),
            rot: (Quat::IDENTITY * Quat::from_rotation_z(gait::swing_ankle_pitch(0.30))).normalize(),
        };
        let arc_early = SwingArc {
            from: Vec3::ZERO,
            goal: Vec3::new(6.0, 0.0, 0.0),
            progress: 0.30,
            clearance: 1.5,
            ledge_mode: false,
            pivot: None,
        };
        assert_eq!(
            contact_bits(interpolate_foot_contact(
                Some(w_flat),
                Vec3::ZERO,
                None,
                now_p30,
                Some(arc_early),
                0.0
            )),
            contact_bits(w_flat)
        );
        assert_eq!(
            contact_bits(interpolate_foot_contact(
                Some(w_flat),
                Vec3::ZERO,
                None,
                now_p30,
                Some(arc_early),
                1.0
            )),
            contact_bits(now_p30)
        );
        let c_toe_off = interpolate_foot_contact(
            Some(w_flat),
            Vec3::ZERO,
            None,
            now_p30,
            Some(arc_early),
            0.5,
        );
        assert!(
            (c_toe_off.rot * Vec3::X).y < -0.14,
            "expected toe-off plantarflexion at p=0.15, got {:?}",
            c_toe_off.rot * Vec3::X
        );

        let now_p80 = Contact {
            pos: Vec3::new(5.2, 0.2, 0.0),
            rot: Quat::IDENTITY,
        };
        let arc_mid = SwingArc {
            from: Vec3::ZERO,
            goal: Vec3::new(6.0, 0.0, 0.0),
            progress: 0.80,
            clearance: 1.5,
            ledge_mode: false,
            pivot: None,
        };
        let v_p30 = interpolate_foot_pos_and_end_vel(
            w_flat.pos,
            Vec3::ZERO,
            None,
            now_p30.pos,
            Some(arc_early),
            1.0,
        )
        .1;
        let c_toe_up = interpolate_foot_contact(
            Some(now_p30),
            v_p30,
            Some(arc_early),
            now_p80,
            Some(arc_mid),
            0.5,
        );
        assert!(
            (c_toe_up.rot * Vec3::X).y > 0.12,
            "expected mid-swing dorsiflexion at p=0.55, got {:?}",
            c_toe_up.rot * Vec3::X
        );
    }

    #[test]
    fn subtick_swing_has_no_tick_boundary_velocity_corner() {
        use fx::Fx;

        let dt_tick = 1.0_f32 / sim_core::TICKS_PER_SECOND as f32;
        let eps = 2e-3_f32;
        let mk_contact = |pos: Vec3, q: Option<f32>| Contact {
            pos,
            rot: q
                .map(|p| Quat::from_rotation_z(gait::swing_ankle_pitch(p)).normalize())
                .unwrap_or(Quat::IDENTITY),
        };

        // 1. Multi-tick swing across flat ground, +6 ledge step-up, and -6 ledge step-down:
        //    verify zero 50ms tick-boundary velocity corners (liftoff, all interior ticks,
        //    and touchdown) and strict ledge clearance across q in [0.22, 0.78].
        let profiles = [
            (Vec3::new(0.0, 16.0, 0.0), Vec3::new(12.0, 16.0, 1.5), 4.0_f32, false),
            (Vec3::new(0.0, 16.0, 0.0), Vec3::new(10.0, 22.0, 0.0), 4.0_f32, true),
            (Vec3::new(0.0, 22.0, 0.0), Vec3::new(10.0, 16.0, 0.0), 4.0_f32, true),
        ];
        let ticks = 8usize;
        for (from, goal, clearance, ledge_mode) in profiles {
            let high_y = from.y.max(goal.y);
            let mut max_chord_corner = 0.0_f32;
            let mut max_analytic_corner = 0.0_f32;
            let mut prev_end_vel = Vec3::ZERO;
            let mut prev_tick_vel = Vec3::ZERO;

            for k in 1..=ticks {
                let q0 = (k - 1) as f32 / ticks as f32;
                let q1 = k as f32 / ticks as f32;
                let prev_sw = (k > 1).then_some(SwingArc {
                    from,
                    goal,
                    progress: q0,
                    clearance,
                    ledge_mode,
                    pivot: None,
                });
                let cur_sw = (k < ticks).then_some(SwingArc {
                    from,
                    goal,
                    progress: q1,
                    clearance,
                    ledge_mode,
                    pivot: None,
                });
                let w = mk_contact(
                    gait::swing_point(from, goal, clearance, ledge_mode, q0),
                    prev_sw.map(|s| s.progress),
                );
                let now = mk_contact(
                    gait::swing_point(from, goal, clearance, ledge_mode, q1),
                    cur_sw.map(|s| s.progress),
                );

                // Exact endpoint preservation.
                assert_eq!(
                    contact_bits(interpolate_foot_contact(
                        Some(w),
                        prev_tick_vel,
                        prev_sw,
                        now,
                        cur_sw,
                        0.0
                    )),
                    contact_bits(w)
                );
                assert_eq!(
                    contact_bits(interpolate_foot_contact(
                        Some(w),
                        prev_tick_vel,
                        prev_sw,
                        now,
                        cur_sw,
                        1.0
                    )),
                    contact_bits(now)
                );

                // 200 FPS sub-step sampling (10 sub-frames per 50ms tick).
                for sub in 0..=10 {
                    let t = sub as f32 * 0.1;
                    let c_sub =
                        interpolate_foot_contact(Some(w), prev_tick_vel, prev_sw, now, cur_sw, t);
                    let q_t = q0 + (q1 - q0) * t;
                    if ledge_mode && (0.22..=0.78).contains(&q_t) {
                        assert!(
                            c_sub.pos.y > high_y,
                            "200 FPS subtick dipped into ledge lip {high_y} at q_t={q_t}: y={}",
                            c_sub.pos.y
                        );
                    }
                }

                let p_start =
                    interpolate_foot_contact(Some(w), prev_tick_vel, prev_sw, now, cur_sw, 0.0).pos;
                let p_post =
                    interpolate_foot_contact(Some(w), prev_tick_vel, prev_sw, now, cur_sw, eps).pos;
                let p_pre = interpolate_foot_contact(
                    Some(w),
                    prev_tick_vel,
                    prev_sw,
                    now,
                    cur_sw,
                    1.0 - eps,
                )
                .pos;
                let p_end =
                    interpolate_foot_contact(Some(w), prev_tick_vel, prev_sw, now, cur_sw, 1.0).pos;
                let v_start = (p_post - p_start) / (eps * dt_tick);
                let v_end = (p_end - p_pre) / (eps * dt_tick);

                let corner = (v_start - prev_end_vel).length();
                max_analytic_corner = max_analytic_corner.max(corner);
                if k > 1 {
                    let prev_q0 = (k - 2) as f32 / ticks as f32;
                    let prev_w = gait::swing_point(from, goal, clearance, ledge_mode, prev_q0);
                    let chord_in = (w.pos - prev_w) / dt_tick;
                    let chord_out = (now.pos - w.pos) / dt_tick;
                    max_chord_corner = max_chord_corner.max((chord_out - chord_in).length());
                }
                prev_end_vel = v_end;
                prev_tick_vel = interpolate_foot_pos_and_end_vel(
                    w.pos,
                    prev_tick_vel,
                    prev_sw,
                    now.pos,
                    cur_sw,
                    1.0,
                )
                .1;
            }
            // Touchdown ends with zero velocity matching subsequent planted stance.
            assert!(
                prev_end_vel.length() < 0.6,
                "non-zero touchdown velocity: {prev_end_vel:?}"
            );
            assert!(
                max_chord_corner > 25.0,
                "expected substantial polyline chord velocity corner, got {max_chord_corner}"
            );
            assert!(
                max_analytic_corner < 0.6 && max_analytic_corner < max_chord_corner * 0.025,
                "analytic sub-tick swing left a tick-boundary velocity corner: {max_analytic_corner} vs chord {max_chord_corner}"
            );
        }

        // 2. Mid-swing retarget cross-fade (`goal` shifts at q = 0.40 -> 0.60):
        //    verify exact t=0/t=1 endpoints, C1 velocity continuity across both
        //    the pre-retarget and post-retarget tick boundaries, and bounded 200 FPS accel.
        let from_a = Vec3::new(0.0, 16.0, 0.0);
        let goal_a = Vec3::new(12.0, 16.0, 0.0);
        let goal_b = Vec3::new(10.5, 18.5, 3.2);
        let arc_20 = SwingArc {
            from: from_a,
            goal: goal_a,
            progress: 0.20,
            clearance: 4.0,
            ledge_mode: false,
            pivot: None,
        };
        let arc_40 = SwingArc {
            from: from_a,
            goal: goal_a,
            progress: 0.40,
            clearance: 4.0,
            ledge_mode: false,
            pivot: None,
        };
        let c_20 = mk_contact(
            gait::swing_point(from_a, goal_a, 4.0, false, 0.20),
            Some(0.20),
        );
        let c_40 = mk_contact(
            gait::swing_point(from_a, goal_a, 4.0, false, 0.40),
            Some(0.40),
        );
        let arc_60_retarget = SwingArc {
            from: from_a,
            goal: goal_b,
            progress: 0.60,
            clearance: 4.8,
            ledge_mode: true,
            pivot: Some((c_40.pos, 0.40)),
        };
        let arc_80_retarget = SwingArc {
            from: from_a,
            goal: goal_b,
            progress: 0.80,
            clearance: 4.8,
            ledge_mode: true,
            pivot: Some((c_40.pos, 0.40)),
        };
        // Simulate an exact C0-pivoted sim contact at q=0.60 and q=0.80.
        let c_60 = mk_contact(
            gait::swing_point_pivoted(
                from_a,
                goal_b,
                4.8,
                true,
                Some((c_40.pos, 0.40)),
                0.60,
            ),
            Some(0.60),
        );
        let c_80 = mk_contact(
            gait::swing_point_pivoted(
                from_a,
                goal_b,
                4.8,
                true,
                Some((c_40.pos, 0.40)),
                0.80,
            ),
            Some(0.80),
        );

        let v_at_20 = interpolate_foot_pos_and_end_vel(
            from_a,
            Vec3::ZERO,
            None,
            c_20.pos,
            Some(arc_20),
            1.0,
        )
        .1;
        let v_at_40 = interpolate_foot_pos_and_end_vel(
            c_20.pos,
            v_at_20,
            Some(arc_20),
            c_40.pos,
            Some(arc_40),
            1.0,
        )
        .1;
        let v_at_60 = interpolate_foot_pos_and_end_vel(
            c_40.pos,
            v_at_40,
            Some(arc_40),
            c_60.pos,
            Some(arc_60_retarget),
            1.0,
        )
        .1;

        assert_eq!(
            contact_bits(interpolate_foot_contact(
                Some(c_40),
                v_at_40,
                Some(arc_40),
                c_60,
                Some(arc_60_retarget),
                0.0
            )),
            contact_bits(c_40)
        );
        assert_eq!(
            contact_bits(interpolate_foot_contact(
                Some(c_40),
                v_at_40,
                Some(arc_40),
                c_60,
                Some(arc_60_retarget),
                1.0
            )),
            contact_bits(c_60)
        );

        let v_pre_retarget_end = (interpolate_foot_contact(
            Some(c_20),
            v_at_20,
            Some(arc_20),
            c_40,
            Some(arc_40),
            1.0,
        )
        .pos - interpolate_foot_contact(
            Some(c_20),
            v_at_20,
            Some(arc_20),
            c_40,
            Some(arc_40),
            1.0 - eps,
        )
        .pos)
            / (eps * dt_tick);
        let v_retarget_start = (interpolate_foot_contact(
            Some(c_40),
            v_at_40,
            Some(arc_40),
            c_60,
            Some(arc_60_retarget),
            eps,
        )
        .pos - c_40.pos)
            / (eps * dt_tick);
        let v_retarget_end = (c_60.pos
            - interpolate_foot_contact(
                Some(c_40),
                v_at_40,
                Some(arc_40),
                c_60,
                Some(arc_60_retarget),
                1.0 - eps,
            )
            .pos)
            / (eps * dt_tick);
        let v_post_retarget_start = (interpolate_foot_contact(
            Some(c_60),
            v_at_60,
            Some(arc_60_retarget),
            c_80,
            Some(arc_80_retarget),
            eps,
        )
        .pos - c_60.pos)
            / (eps * dt_tick);

        assert!(
            (v_retarget_start - v_pre_retarget_end).length() < 0.6,
            "retarget entry velocity corner: {:?} vs {:?}",
            v_pre_retarget_end,
            v_retarget_start
        );
        assert!(
            (v_post_retarget_start - v_retarget_end).length() < 0.6,
            "retarget exit velocity corner: {:?} vs {:?}",
            v_retarget_end,
            v_post_retarget_start
        );

        // 2b. Held-progress swing at progress == 1.0 (e.g. riser wait / sole placement hold)
        //     must glide smoothly along the chord without replaying the 0 -> 1 parabolic hop.
        let arc_hold_0 = SwingArc {
            from: Vec3::new(100.0, 16.0, 200.0),
            goal: Vec3::new(186.0, 16.0, 200.0),
            progress: 1.0,
            clearance: 5.6,
            ledge_mode: false,
            pivot: None,
        };
        let arc_hold_1 = SwingArc {
            goal: Vec3::new(192.0, 16.0, 200.0),
            ..arc_hold_0
        };
        let c_hold_0 = Contact {
            pos: Vec3::new(186.0, 16.0, 200.0),
            rot: Quat::IDENTITY,
        };
        let c_hold_1 = Contact {
            pos: Vec3::new(192.0, 16.0, 200.0),
            rot: Quat::IDENTITY,
        };
        let c_hold_mid = interpolate_foot_contact(
            Some(c_hold_0),
            Vec3::new(6.0, 0.0, 0.0),
            Some(arc_hold_0),
            c_hold_1,
            Some(arc_hold_1),
            0.5,
        );
        assert!(
            (c_hold_mid.pos.y - 16.0).abs() < 0.05,
            "held-progress swing replayed vertical clearance hop: {:?}",
            c_hold_mid.pos
        );
        assert!(
            c_hold_mid.pos.x > 186.5 && c_hold_mid.pos.x < 191.5,
            "held-progress swing did not glide monotonically along X: {:?}",
            c_hold_mid.pos
        );

        // 3. Visual ankle anti-whip velocity bound across planted -> planted reprojection:
        //    a residual 24-unit (2.4 m, > 3x max_planted_step) simulation jump is slewed
        //    smoothly at bounded 200 FPS speed with C0 tick-boundary continuity, then settles
        //    to exact contact and stationary PoseStamp skip.
        let mut scene = stationary_test_scene();
        scene.sim.units.truncate(1);
        let mut cmd = RangeUnit::of_kind(RangeUnitKind::Commander, [200, 16, 280]);
        for (j, foot) in cmd.motion.feet.iter_mut().enumerate() {
            foot.contact = Some(sim_core::gait::Contact {
                pos: sim_core::damage::V3::new(
                    Fx::from_int(188),
                    Fx::from_int(16),
                    Fx::from_int(280 + if j == 0 { -4 } else { 4 }),
                ),
                head: 0,
                normal: sim_core::damage::V3::UP,
            });
        }
        cmd.update_pose(0);
        scene.sim.units[0] = cmd;
        scene.sim.battle = sim_core::blast::battle::Battle::new(
            &scene.sim.units,
            scene.sim.config.unit_ablation_resistance,
        );
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };
        let mut visual = Visual::default();
        before(&scene.sim, &mut visual, &window);
        before(&scene.sim, &mut visual, &window);
        // Inject a synthetic 24-unit planted reprojection jump on leg 0 (188 -> 212).
        let target_x = {
            let c = scene.sim.units[0].motion.feet[0].contact.as_mut().unwrap();
            c.pos.x = c.pos.x.add(Fx::from_int(24));
            c.pos.x.to_f64_lossy() as f32
        };

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::transform::TransformPlugin));
        for segment in [None]
            .into_iter()
            .chain((0..scene.sim.units[0].body.segments.len()).map(Some))
        {
            app.world_mut()
                .spawn((Witness(0, Transform::default(), segment, false), Transform::default()));
        }
        app.insert_resource(scene)
            .insert_resource(visual)
            .add_systems(Update, animate);

        let rig_len = {
            let rigs = template_rigs();
            let r = &rigs[RangeUnitKind::Commander.index()][0];
            r.l1 + r.l2
        };
        let max_planted_step = (rig_len * 0.25).max(6.0);
        let mut prev_ankle: Option<Vec3> = None;
        for tick in 0..10 {
            if tick > 0 {
                app.world_mut().resource_scope(|world, mut s: Mut<Scene>| {
                    let mut v = world.resource_mut::<Visual>();
                    before(&s.sim, &mut v, &window);
                    s.sim.tick += 1;
                });
            }
            for sub in 0..=10 {
                if tick > 0 && sub == 0 {
                    // Verify exact C0 continuity between t=1.0 of previous tick and t=0.0 of new tick.
                    app.world_mut().resource_mut::<Scene>().acc = 0.0;
                    app.update();
                    let af = &app.world().resource::<Visual>().frame_poses[0];
                    let a0 = af.pos + af.hull * af.legs[0].ankle.pos;
                    assert!(
                        (a0 - prev_ankle.unwrap()).length() < 1e-3,
                        "tick-boundary jump during anti-whip slew: {:?} -> {:?}",
                        prev_ankle.unwrap(),
                        a0
                    );
                    continue;
                }
                app.world_mut().resource_mut::<Scene>().acc =
                    (sub as f32 * 0.1) / sim_core::TICKS_PER_SECOND as f32;
                app.update();
                let af = &app.world().resource::<Visual>().frame_poses[0];
                let ankle = af.pos + af.hull * af.legs[0].ankle.pos;
                if let Some(pa) = prev_ankle {
                    let sub_step = (ankle - pa).length();
                    assert!(
                        sub_step <= max_planted_step * 0.12 + 0.05,
                        "visual ankle whipped {sub_step} units in 5ms (cap ~ {})",
                        max_planted_step * 0.1
                    );
                }
                prev_ankle = Some(ankle);
            }
        }
        assert!(
            (prev_ankle.unwrap().x - target_x).abs() < 0.5,
            "anti-whip slew did not converge to target: {:?} vs {target_x}",
            prev_ankle
        );
        // Once converged, stationary PoseStamp skip engages again.
        app.world_mut().resource_scope(|world, mut s: Mut<Scene>| {
            let mut v = world.resource_mut::<Visual>();
            before(&s.sim, &mut v, &window);
            s.sim.tick += 1;
        });
        app.world_mut().resource_mut::<Scene>().acc = 0.25 / sim_core::TICKS_PER_SECOND as f32;
        app.update();
        let settled_rebuilds = app.world().resource::<Visual>().pose_rebuilds;
        app.world_mut().resource_mut::<Scene>().acc = 0.75 / sim_core::TICKS_PER_SECOND as f32;
        app.update();
        assert_eq!(app.world().resource::<Visual>().pose_rebuilds, settled_rebuilds);
        assert!(app.world().resource::<Visual>().frame_poses[0].unchanged);
    }

    #[test]
    fn skoba_jets_handles_moving_default_drone_without_oob() {
        let drone = RangeUnit::of_kind(RangeUnitKind::SkobaDrone, [200, 30, 200]);
        let active: Vec<_> = (0..6).filter_map(|n| skoba_jet_cell(&drone, n)).collect();
        assert!(!active.is_empty(), "default SkobaDrone must resolve at least one thruster cell");
        for [x, y, z] in active {
            assert!(drone.body.vol.try_get(x, y, z));
        }
        let classic = RangeUnit::with_body(
            RangeUnitKind::SkobaDrone,
            [200, 30, 200],
            voxel::unit::skoba(),
        );
        let classic_active: Vec<_> = (0..6).filter_map(|n| skoba_jet_cell(&classic, n)).collect();
        assert_eq!(classic_active.len(), 6);
    }

    #[test]
    fn aegis_hover_glow_syncs_and_disables_on_dead_unpowered_and_f3() {
        let mut scene = stationary_test_scene();
        scene.sim.units = vec![
            RangeUnit::of_kind(RangeUnitKind::AegisVortexT1, [200, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::EidolonTank, [212, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::Tank, [224, 16, 200]),
        ];
        let mut app = App::new();
        app.insert_resource(scene)
            .init_resource::<Visual>()
            .insert_resource(PolygonModels(true))
            .add_systems(Update, aegis_hover_glow);

        let query_lights = |app: &mut App| -> Vec<(usize, f32, f32, bool)> {
            let mut q = app.world_mut().query::<(&AegisHoverGlow, &PointLight)>();
            let mut rows: Vec<_> = q
                .iter(app.world())
                .map(|(g, l)| (g.unit, l.intensity, l.range, l.shadow_maps_enabled))
                .collect();
            rows.sort_by_key(|r| r.0);
            rows
        };

        // Alive + powered + polygonal -> active cyan PointLight on Aegis & Eidolon only (not Tank).
        app.update();
        assert_eq!(
            query_lights(&mut app),
            vec![
                (0, AEGIS_HOVER_GLOW_INTENSITY, AEGIS_HOVER_GLOW_RANGE, false),
                (1, AEGIS_HOVER_GLOW_INTENSITY, AEGIS_HOVER_GLOW_RANGE, false),
            ]
        );

        // F3 voxel inspection active -> both hover lights drop to 0.0.
        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        assert_eq!(query_lights(&mut app)[0].1, 0.0);
        assert_eq!(query_lights(&mut app)[1].1, 0.0);

        // Restoring polygonal mode -> both return.
        app.world_mut().resource_mut::<PolygonModels>().0 = true;
        app.update();
        assert_eq!(query_lights(&mut app)[0].1, AEGIS_HOVER_GLOW_INTENSITY);
        assert_eq!(query_lights(&mut app)[1].1, AEGIS_HOVER_GLOW_INTENSITY);

        // Engine destroyed on EidolonTank only -> Eidolon drops to 0.0 while Aegis stays lit.
        app.world_mut().resource_mut::<Scene>().sim.units[1].status.engine = false;
        app.update();
        assert_eq!(query_lights(&mut app)[0].1, AEGIS_HOVER_GLOW_INTENSITY);
        assert_eq!(query_lights(&mut app)[1].1, 0.0);

        // Engine destroyed on Aegis -> both off.
        app.world_mut().resource_mut::<Scene>().sim.units[0].status.engine = false;
        app.update();
        assert_eq!(query_lights(&mut app)[0].1, 0.0);
        assert_eq!(query_lights(&mut app)[1].1, 0.0);

        // Restore engines, then kill both units -> both drop to 0.0.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.units[0].status.engine = true;
            s.sim.units[0].status.alive = false;
            s.sim.units[1].status.engine = true;
            s.sim.units[1].status.alive = false;
        }
        app.update();
        assert_eq!(query_lights(&mut app)[0].1, 0.0);
        assert_eq!(query_lights(&mut app)[1].1, 0.0);
    }

    #[test]
    fn aegis_hover_glow_industrial_base_beacons_colors_elevation_and_shutdown() {
        let mut scene = stationary_test_scene();
        scene.sim.units = vec![
            RangeUnit::of_kind(RangeUnitKind::Base, [200, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::PowerPlantT1, [260, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::PowerPlantT3, [300, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::KilFactoryT1, [340, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::KilFactoryT4, [400, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::Tank, [460, 16, 200]),
        ];
        // Buildings must stay lit even when `status.engine` is false (gated on core/alive, not mobile engine).
        scene.sim.units[0].status.engine = false;
        scene.sim.units[3].status.engine = false;

        let mut app = App::new();
        app.insert_resource(scene)
            .init_resource::<Visual>()
            .insert_resource(PolygonModels(true))
            .add_systems(Update, aegis_hover_glow);

        let snapshot = |app: &mut App| -> Vec<(usize, Color, f32, bool, Vec3)> {
            let mut q = app
                .world_mut()
                .query::<(&AegisHoverGlow, &PointLight, &Transform)>();
            let mut rows: Vec<_> = q
                .iter(app.world())
                .map(|(g, l, t)| (g.unit, l.color, l.intensity, l.shadow_maps_enabled, t.translation))
                .collect();
            rows.sort_by_key(|r| r.0);
            rows
        };

        app.update();
        let rows = snapshot(&mut app);
        assert_eq!(rows.len(), 5, "Base + 2 PowerPlants + 2 KilFactories (no Tank)");
        assert!(rows.iter().all(|r| !r.3), "shadow_maps_enabled must be false");
        assert!(rows.iter().all(|r| r.2 > 0.0), "all 5 alive buildings must glow");

        // Verify exact calibrated colors & elevated Base core dome position.
        assert_eq!(rows[0].1, BASE_BEACON_COLOR);
        assert!(
            rows[0].4.y >= 16.0 + 25.0,
            "Base beacon must be elevated above plinth, got y={}",
            rows[0].4.y
        );
        assert_eq!(rows[1].1, POWER_PLANT_BEACON_COLOR);
        assert_eq!(rows[2].1, POWER_PLANT_BEACON_COLOR);
        assert_eq!(rows[3].1, KIL_FACTORY_BEACON_COLOR);
        assert_eq!(rows[4].1, KIL_FACTORY_BEACON_COLOR);

        // Kill Base and KilFactoryT1 -> their lights drop to 0.0 while others remain active.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.units[0].status.alive = false;
            s.sim.units[3].status.alive = false;
        }
        app.update();
        let after_kill = snapshot(&mut app);
        assert_eq!(after_kill[0].2, 0.0);
        assert!(after_kill[1].2 > 0.0);
        assert!(after_kill[2].2 > 0.0);
        assert_eq!(after_kill[3].2, 0.0);
        assert!(after_kill[4].2 > 0.0);

        // F3 voxel mode -> ALL beacons shut off immediately!
        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        assert!(snapshot(&mut app).iter().all(|r| r.2 == 0.0));
    }

    #[test]
    fn aegis_hover_glow_separates_ally_cyan_and_enemy_crimson_iff() {
        let mut layout = fire::effects_battle_layout();
        layout.units = vec![
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::AegisVortexT1,
                allied: true,
                at: [180, 16, 200],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::AegisVortexT1,
                allied: false,
                at: [280, 16, 200],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: true,
                at: [140, 16, 260],
                weapon: None,
            },
            modding::range::RangeUnitDef {
                kind: RangeUnitKind::Base,
                allied: false,
                at: [340, 16, 260],
                weapon: None,
            },
        ];
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        sim.start_battle().unwrap();
        let mut scene = stationary_test_scene();
        scene.sim = sim;

        let mut app = App::new();
        app.insert_resource(scene)
            .init_resource::<Visual>()
            .insert_resource(PolygonModels(true))
            .add_systems(Update, aegis_hover_glow);

        app.update();
        let mut q = app
            .world_mut()
            .query::<(&AegisHoverGlow, &PointLight)>();
        let mut by_unit: Vec<_> = q.iter(app.world()).map(|(g, l)| (g.unit, l.color)).collect();
        by_unit.sort_by_key(|r| r.0);
        assert_eq!(by_unit.len(), 4);
        assert_eq!(by_unit[0].1, HOVER_GLOW_COLOR, "allied Aegis keeps cyan hover glow");
        assert_eq!(by_unit[1].1, ENEMY_HOVER_GLOW_COLOR, "enemy Aegis uses crimson/amber IFF glow");
        assert_eq!(by_unit[2].1, BASE_BEACON_COLOR, "allied Base keeps cyan beacon");
        assert_eq!(by_unit[3].1, ENEMY_BEACON_COLOR, "enemy Base uses crimson/amber IFF beacon");
    }

    #[test]
    fn aegis_hover_glow_enforces_max_unit_glows_cap_priority_and_camera_distance() {
        let mut scene = stationary_test_scene();
        let mut units = Vec::new();
        // 12 Aegis hover tanks near camera (priority 2)
        for i in 0..12 {
            units.push(RangeUnit::of_kind(
                RangeUnitKind::AegisVortexT1,
                [100 + i * 6, 16, 100],
            ));
        }
        // 10 KilFactories at increasing X distances from camera at (100, 80, 100) (priority 1)
        for i in 0..10 {
            units.push(RangeUnit::of_kind(
                RangeUnitKind::KilFactoryT2,
                [120 + i * 40, 16, 100],
            ));
        }
        // 6 PowerPlants at moderate distances (priority 1)
        for i in 0..6 {
            units.push(RangeUnit::of_kind(
                RangeUnitKind::PowerPlantT2,
                [140 + i * 35, 16, 140],
            ));
        }
        // 2 Bases placed far away (priority 0 -> MUST still claim top slots!)
        let base_a = units.len();
        units.push(RangeUnit::of_kind(RangeUnitKind::Base, [900, 16, 900]));
        let base_b = units.len();
        units.push(RangeUnit::of_kind(RangeUnitKind::Base, [960, 16, 960]));
        scene.sim.units = units;

        let mut app = App::new();
        app.insert_resource(scene)
            .init_resource::<Visual>()
            .insert_resource(PolygonModels(true))
            .add_systems(Update, aegis_hover_glow);
        app.world_mut()
            .spawn((GasCamera, Transform::from_xyz(100.0, 80.0, 100.0)));

        app.update();
        let mut q = app
            .world_mut()
            .query::<(Entity, &AegisHoverGlow, &PointLight)>();
        let rows: Vec<_> = q
            .iter(app.world())
            .map(|(e, g, l)| (e, g.unit, l.intensity, l.shadow_maps_enabled))
            .collect();
        assert_eq!(
            rows.len(),
            MAX_UNIT_GLOWS,
            "total spawned unit glow PointLights must never exceed MAX_UNIT_GLOWS ({MAX_UNIT_GLOWS})"
        );
        assert!(rows.iter().all(|r| r.2 > 0.0 && !r.3));
        let lit_units: std::collections::BTreeSet<usize> = rows.iter().map(|r| r.1).collect();
        assert!(lit_units.contains(&base_a) && lit_units.contains(&base_b), "both Bases must win top priority slots");
        // Remaining 14 slots must go to the 14 closest priority-1 industrial buildings (none to priority-2 Aegis tanks).
        assert!(
            lit_units.iter().all(|&u| u >= 12),
            "priority-0 Bases + 14 priority-1 buildings should fill all 16 slots ahead of priority-2 hover tanks"
        );
        let entities_before: std::collections::BTreeSet<Entity> = rows.iter().map(|r| r.0).collect();

        // Kill both Bases -> 2 slots are reused in-place with ZERO entity churn!
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.units[base_a].status.alive = false;
            s.sim.units[base_b].status.alive = false;
        }
        app.update();
        let mut q2 = app
            .world_mut()
            .query::<(Entity, &AegisHoverGlow, &PointLight)>();
        let rows2: Vec<_> = q2.iter(app.world()).map(|(e, g, l)| (e, g.unit, l.intensity)).collect();
        assert_eq!(rows2.len(), MAX_UNIT_GLOWS);
        let entities_after: std::collections::BTreeSet<Entity> = rows2.iter().map(|r| r.0).collect();
        assert_eq!(
            entities_before, entities_after,
            "reprioritizing beacons must reuse existing pool entities with zero spawn/despawn churn"
        );
        assert!(rows2.iter().all(|r| r.2 > 0.0));
        assert!(rows2.iter().all(|r| r.1 != base_a && r.1 != base_b));
    }

    #[test]
    fn aegis_hover_glow_phase8_greben_lightning_nimbus_and_hover_scale() {
        // Verify audited world-unit scale of hover ventral bounce (`10 units = 1 m`).
        let hover = unit_glow_profile(RangeUnitKind::AegisVortexT1).expect("hover profile");
        assert_eq!(hover, unit_glow_profile(RangeUnitKind::EidolonTank).unwrap());
        assert!(
            hover.range >= 24.0 && hover.range <= 48.0,
            "hover glow range must span hull footprint in world voxels, got {}",
            hover.range
        );
        assert!(
            hover.intensity >= 80_000.0 && hover.intensity < 180_000.0,
            "hover glow intensity must illuminate ventral bounce without overpowering PowerPlantT1, got {}",
            hover.intensity
        );
        assert!(hover.local_offset.y >= 1.5);

        let greben = unit_glow_profile(RangeUnitKind::GrebenStorage).expect("GrebenStorage profile");
        assert_eq!(greben.color, GREBEN_STORAGE_BEACON_COLOR);
        assert_eq!(greben.priority, 2);
        assert!(!greben.requires_engine);

        let lightning = unit_glow_profile(RangeUnitKind::LightningTank).expect("LightningTank profile");
        assert_eq!(lightning.color, LIGHTNING_TANK_BEACON_COLOR);
        assert_eq!(lightning.priority, 2);
        assert!(lightning.requires_engine);

        let nimbus = unit_glow_profile(RangeUnitKind::NimbusT4).expect("NimbusT4 profile");
        assert_eq!(nimbus.color, NIMBUS_T4_BEACON_COLOR);
        assert_eq!(nimbus.priority, 1);
        assert!(nimbus.requires_engine);

        let mut scene = stationary_test_scene();
        scene.sim.units = vec![
            RangeUnit::of_kind(RangeUnitKind::GrebenStorage, [200, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::LightningTank, [280, 16, 200]),
            RangeUnit::of_kind(RangeUnitKind::NimbusT4, [360, 16, 200]),
        ];
        // GrebenStorage is a static building: stays lit when `status.engine == false`.
        scene.sim.units[0].status.engine = false;

        let mut app = App::new();
        app.insert_resource(scene)
            .init_resource::<Visual>()
            .insert_resource(PolygonModels(true))
            .add_systems(Update, aegis_hover_glow);

        let snapshot = |app: &mut App| -> Vec<(usize, Color, f32, bool)> {
            let mut q = app.world_mut().query::<(&AegisHoverGlow, &PointLight)>();
            let mut rows: Vec<_> = q
                .iter(app.world())
                .map(|(g, l)| (g.unit, l.color, l.intensity, l.shadow_maps_enabled))
                .collect();
            rows.sort_by_key(|r| r.0);
            rows
        };

        app.update();
        let rows = snapshot(&mut app);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| !r.3 && r.2 > 0.0));
        assert_eq!(rows[0].1, GREBEN_STORAGE_BEACON_COLOR);
        assert_eq!(rows[1].1, LIGHTNING_TANK_BEACON_COLOR);
        assert_eq!(rows[2].1, NIMBUS_T4_BEACON_COLOR);

        // Unpower mobile units -> LightningTank & NimbusT4 drop to 0.0 while GrebenStorage stays lit.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.units[1].status.engine = false;
            s.sim.units[2].status.engine = false;
        }
        app.update();
        let unpowered = snapshot(&mut app);
        assert!(unpowered[0].2 > 0.0, "GrebenStorage must remain lit without engine");
        assert_eq!(unpowered[1].2, 0.0, "LightningTank must shut off when unpowered");
        assert_eq!(unpowered[2].2, 0.0, "NimbusT4 must shut off when unpowered");

        // F3 voxel mode -> all beacons shut off cleanly.
        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        assert!(snapshot(&mut app).iter().all(|r| r.2 == 0.0));
    }

    #[test]
    fn aegis_hover_glow_phase9_10_t4_and_hero_beacons_priority_and_off_gating() {
        let kil4 = unit_glow_profile(RangeUnitKind::KilFactoryT4).expect("KilFactoryT4 profile");
        assert_eq!(kil4.color, KIL_FACTORY_BEACON_COLOR);
        assert_eq!(kil4.priority, 1);
        assert!(!kil4.requires_engine);

        let kupel = unit_glow_profile(RangeUnitKind::KupelT4).expect("KupelT4 profile");
        assert_eq!(kupel.color, KUPEL_T4_BEACON_COLOR);
        assert_eq!(kupel.priority, 1);
        assert!(!kupel.requires_engine);

        let pryaha = unit_glow_profile(RangeUnitKind::PryahaT4).expect("PryahaT4 profile");
        assert_eq!(pryaha.color, PRYAHA_T4_BEACON_COLOR);
        assert_eq!(pryaha.priority, 1);
        assert!(!pryaha.requires_engine);

        let razlom = unit_glow_profile(RangeUnitKind::RazlomT3).expect("RazlomT3 profile");
        assert_eq!(razlom.color, RAZLOM_T3_BEACON_COLOR);
        assert_eq!(razlom.priority, 2);
        assert!(!razlom.requires_engine);

        let silo = unit_glow_profile(RangeUnitKind::NuclearSilo).expect("NuclearSilo profile");
        assert_eq!(silo.color, NUCLEAR_SILO_BEACON_COLOR);
        assert_eq!(silo.priority, 2);
        assert!(!silo.requires_engine);

        let commander = unit_glow_profile(RangeUnitKind::Commander).expect("Commander profile");
        assert_eq!(commander.color, FLAGSHIP_CORE_BEACON_COLOR);
        assert_eq!(commander.priority, 1);
        assert!(commander.requires_engine);

        let walker04 = unit_glow_profile(RangeUnitKind::Walker04).expect("Walker04 profile");
        assert_eq!(walker04.color, FLAGSHIP_CORE_BEACON_COLOR);
        assert_eq!(walker04.priority, 1);
        assert!(walker04.requires_engine);
        assert!(walker04.local_offset.y > commander.local_offset.y);

        let fumarole = unit_glow_profile(RangeUnitKind::Fumarole).expect("Fumarole profile");
        assert_eq!(fumarole.color, FUMAROLE_VENT_BEACON_COLOR);
        assert_eq!(fumarole.priority, 2);
        assert!(fumarole.requires_engine);

        // Spawn all 8 Phase 9-10 kinds and verify colors, zero shadows, static vs mobile engine gating,
        // death shutdown, F3 shutdown, and metric diagnostic shutdown.
        let mut scene = stationary_test_scene();
        scene.sim.units = vec![
            RangeUnit::of_kind(RangeUnitKind::KilFactoryT4, [100, 16, 100]),
            RangeUnit::of_kind(RangeUnitKind::KupelT4, [180, 16, 100]),
            RangeUnit::of_kind(RangeUnitKind::PryahaT4, [260, 16, 100]),
            RangeUnit::of_kind(RangeUnitKind::RazlomT3, [340, 16, 100]),
            RangeUnit::of_kind(RangeUnitKind::NuclearSilo, [420, 16, 100]),
            RangeUnit::of_kind(RangeUnitKind::Commander, [500, 16, 100]),
            RangeUnit::of_kind(RangeUnitKind::Walker04, [580, 16, 100]),
            RangeUnit::of_kind(RangeUnitKind::Fumarole, [660, 16, 100]),
        ];
        // Static structures (0..5) must stay lit even with status.engine = false.
        for id in 0..5 {
            scene.sim.units[id].status.engine = false;
        }

        let mut app = App::new();
        app.insert_resource(scene)
            .init_resource::<Visual>()
            .insert_resource(PolygonModels(true))
            .add_systems(Update, aegis_hover_glow);

        let snapshot = |app: &mut App| -> Vec<(usize, Color, f32, bool)> {
            let mut q = app.world_mut().query::<(&AegisHoverGlow, &PointLight)>();
            let mut rows: Vec<_> = q
                .iter(app.world())
                .map(|(g, l)| (g.unit, l.color, l.intensity, l.shadow_maps_enabled))
                .collect();
            rows.sort_by_key(|r| r.0);
            rows
        };

        app.update();
        let rows = snapshot(&mut app);
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|r| !r.3 && r.2 > 0.0));
        assert_eq!(rows[0].1, KIL_FACTORY_BEACON_COLOR);
        assert_eq!(rows[1].1, KUPEL_T4_BEACON_COLOR);
        assert_eq!(rows[2].1, PRYAHA_T4_BEACON_COLOR);
        assert_eq!(rows[3].1, RAZLOM_T3_BEACON_COLOR);
        assert_eq!(rows[4].1, NUCLEAR_SILO_BEACON_COLOR);
        assert_eq!(rows[5].1, FLAGSHIP_CORE_BEACON_COLOR);
        assert_eq!(rows[6].1, FLAGSHIP_CORE_BEACON_COLOR);
        assert_eq!(rows[7].1, FUMAROLE_VENT_BEACON_COLOR);

        // Unpower mobile units (5..8) -> Commander, Walker04, Fumarole drop to 0 while static buildings stay lit.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            for id in 5..8 {
                s.sim.units[id].status.engine = false;
            }
        }
        app.update();
        let after_engine = snapshot(&mut app);
        assert!(after_engine[0..5].iter().all(|r| r.2 > 0.0));
        assert!(after_engine[5..8].iter().all(|r| r.2 == 0.0));

        // Kill KupelT4 and PryahaT4 -> they drop to 0 while KilFactoryT4/RazlomT3/NuclearSilo stay lit.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.units[1].status.alive = false;
            s.sim.units[2].status.alive = false;
        }
        app.update();
        let after_kill = snapshot(&mut app);
        assert!(after_kill[0].2 > 0.0);
        assert_eq!(after_kill[1].2, 0.0);
        assert_eq!(after_kill[2].2, 0.0);
        assert!(after_kill[3].2 > 0.0);
        assert!(after_kill[4].2 > 0.0);

        // Priority ordering under MAX_UNIT_GLOWS = 16:
        // 16 priority-1 units (KupelT4/PryahaT4/Commander/Walker04) far from camera MUST beat
        // closer priority-2 units (RazlomT3/NuclearSilo/Fumarole).
        let mut prio_scene = stationary_test_scene();
        let mut prio_units = Vec::new();
        for i in 0..6 {
            prio_units.push(RangeUnit::of_kind(RangeUnitKind::RazlomT3, [100 + i * 10, 16, 100]));
            prio_units.push(RangeUnit::of_kind(RangeUnitKind::NuclearSilo, [100 + i * 10, 16, 110]));
            prio_units.push(RangeUnit::of_kind(RangeUnitKind::Fumarole, [100 + i * 10, 16, 120]));
        }
        let first_p1 = prio_units.len();
        for i in 0..4 {
            prio_units.push(RangeUnit::of_kind(RangeUnitKind::KupelT4, [800 + i * 20, 16, 800]));
            prio_units.push(RangeUnit::of_kind(RangeUnitKind::PryahaT4, [800 + i * 20, 16, 840]));
            prio_units.push(RangeUnit::of_kind(RangeUnitKind::Commander, [800 + i * 20, 16, 880]));
            prio_units.push(RangeUnit::of_kind(RangeUnitKind::Walker04, [800 + i * 20, 16, 920]));
        }
        prio_scene.sim.units = prio_units;
        let mut prio_app = App::new();
        prio_app
            .insert_resource(prio_scene)
            .init_resource::<Visual>()
            .insert_resource(PolygonModels(true))
            .add_systems(Update, aegis_hover_glow);
        prio_app
            .world_mut()
            .spawn((GasCamera, Transform::from_xyz(100.0, 80.0, 100.0)));
        prio_app.update();
        let prio_rows = snapshot(&mut prio_app);
        assert_eq!(prio_rows.len(), MAX_UNIT_GLOWS);
        assert!(
            prio_rows.iter().all(|r| r.0 >= first_p1 && r.2 > 0.0 && !r.3),
            "all 16 priority-1 T4/flagship beacons must outrank closer priority-2 beacons"
        );

        // F3 voxel mode -> all beacons shut off cleanly.
        prio_app.world_mut().resource_mut::<PolygonModels>().0 = false;
        prio_app.update();
        assert!(snapshot(&mut prio_app).iter().all(|r| r.2 == 0.0));
    }

    #[test]
    fn damaged_foundry_crawler_keeps_animating_tools_until_destroyed() {
        let mut scene = stationary_test_scene();
        let mut crawler = RangeUnit::of_kind(RangeUnitKind::Crawler, [120, 20, 120]);
        if crawler
            .authored_template()
            .and_then(crate::witness::foundry_crawler_tools)
            .is_none()
        {
            return;
        }
        // Apply superficial combat damage (dents + removed hull voxel) while alive.
        crawler.dents.insert([0, 0, 0], 45);
        crawler.removed.push([0, 0, 0]);
        assert!(crawler.status.alive);
        scene.sim.units = vec![crawler];

        let mut visual = Visual::default();
        visual.cutters = vec![(1.0, 1.25)];
        visual.cutter_depths = vec![7.5];
        visual.cutter_offsets = vec![Vec3::new(3.0, 0.0, -2.0)];

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::transform::TransformPlugin))
            .insert_resource(scene)
            .insert_resource(visual)
            .add_systems(Update, animate);
        let bore = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, Some(crate::witness::FOUNDRY_CRAWLER_BORE_SEG), false),
                Transform::default(),
            ))
            .id();
        let mast = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, Some(crate::witness::FOUNDRY_CRAWLER_MAST_SEG), false),
                Transform::default(),
            ))
            .id();
        let drum = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, Some(crate::witness::FOUNDRY_CRAWLER_DRUM_SEG), false),
                Transform::default(),
            ))
            .id();

        app.update();

        // Damaged but alive Crawler must preserve tool state instead of snapping to (0, 0).
        {
            let v = app.world().resource::<Visual>();
            assert!(
                v.cutters[0].0 > 0.5 && (v.cutters[0].1 - 1.25).abs() < 1e-4,
                "superficial dent/voxel loss must not zero active Crawler cutter state: {:?}",
                v.cutters[0]
            );
            assert!(
                v.cutter_depths[0] > 4.0,
                "superficial dent must not snap deployed bore drill depth to 0: {}",
                v.cutter_depths[0]
            );
            assert!(
                v.cutter_offsets[0].length() > 1.0,
                "superficial dent must not snap deployed mast/bore offset to 0: {:?}",
                v.cutter_offsets[0]
            );
            let mast_tr = app.world().get::<Transform>(mast).unwrap();
            let bore_tr = app.world().get::<Transform>(bore).unwrap();
            let drum_tr = app.world().get::<Transform>(drum).unwrap();
            assert!((mast_tr.translation.x - (120.0 + v.cutter_offsets[0].x)).abs() < 1.0);
            assert!(bore_tr.translation.y < mast_tr.translation.y - 4.0);
            assert!(drum_tr.rotation != mast_tr.rotation);
        }

        // Destroying the Crawler resets all three tool state fields back to rest pose.
        app.world_mut().resource_mut::<Scene>().sim.units[0].status.alive = false;
        app.update();
        {
            let v = app.world().resource::<Visual>();
            assert_eq!(v.cutters[0], (0.0, 0.0));
            assert_eq!(v.cutter_depths[0], 0.0);
            assert_eq!(v.cutter_offsets[0], Vec3::ZERO);
        }
    }

    #[test]
    fn barrel_thermal_tracks_rapid_fire_carbon_cools_and_freezes_on_pause() {
        let mut tracker = BarrelThermal::default();
        // Initial observation at 0 shots: cold & clean.
        assert_eq!(tracker.observe(RangeUnitKind::Tank, 0, true, 0.0), (0.0, 0.0));
        // Rapid 3-shot burst raises incandescent heat and monotonically darkens muzzle carbon.
        let (h1, c1) = tracker.observe(RangeUnitKind::Tank, 1, true, 0.05);
        assert!(h1 > 0.20 && c1 > 0.10);
        let (h2, c2) = tracker.observe(RangeUnitKind::Tank, 3, true, 0.05);
        assert!(h2 > h1 && c2 > c1);
        // Pause (dt == 0.0, unchanged fired): strictly frozen!
        assert_eq!(tracker.observe(RangeUnitKind::Tank, 3, true, 0.0), (h2, c2));
        // Cooling over elapsed simulation time reduces heat while preserving accumulated carbon soot.
        let (h_cool, c_cool) = tracker.observe(RangeUnitKind::Tank, 3, true, 2.0);
        assert!(h_cool < h2 && h_cool > 0.0);
        assert_eq!(c_cool, c2);
        // Long idle cools completely back to exact 0.0.
        let (h_cold, _) = tracker.observe(RangeUnitKind::Tank, 3, true, 40.0);
        assert_eq!(h_cold, 0.0);
        // Unit death clears incandescent heat immediately.
        let _ = tracker.observe(RangeUnitKind::Tank, 4, true, 0.05);
        let (h_dead, _) = tracker.observe(RangeUnitKind::Tank, 4, false, 0.05);
        assert_eq!(h_dead, 0.0);
    }
}
