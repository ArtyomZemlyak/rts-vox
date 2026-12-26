//! Deployable 3D Seismic Geo-Beacon (`[H]` / `Геозонд`) and terrain-conforming
//! acoustic scan-wave visualization (`16-ui.md`, `ui-optical-work.md`, `ADR-932`).
//!
//! Strictly read-only on `sim-core` (`BlastRange::world`, `survey_geology`,
//! `column_dominant_ore`): zero simulation mutation, zero `GOLDEN_600` drift.
use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::render::render_resource::PrimitiveTopology;
use panel::theme;
use sim_core::blast::economy::mining_region::GeologicalSurvey;

pub const MAX_BEACONS: usize = 3;
pub const SCAN_RADIUS_CELLS: i32 = 280;
pub const SCAN_RADIUS_F: f32 = SCAN_RADIUS_CELLS as f32;
pub const BEACON_LIFETIME_S: f32 = 45.0;
pub const BEACON_COOLDOWN_S: f32 = 4.0;

const GRID_HALF: i32 = 14;
const GRID_SIDE: usize = (GRID_HALF * 2 + 1) as usize;
const GRID_STEP: i32 = 20;
const INITIAL_SWEEP_S: f32 = 1.65;
const PULSE_INTERVAL_S: f32 = 4.2;
const PULSE_SWEEP_S: f32 = 1.55;
const EMBED_DROP_S: f32 = 0.22;

const STRATUM_RGB: [[f32; 3]; 3] = [
    [0.92, 0.54, 0.20], // 17 Ferrite (ochre)
    [0.44, 0.86, 1.00], // 18 Rich deep vein (ice-cyan)
    [0.18, 0.94, 0.64], // 19 Energy seam (emerald)
];

/// Richest subsurface ore cluster detected inside a beacon's acoustic footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotspotSample {
    pub xz: [i32; 2],
    pub mat: u16,
    pub ore_vox: u32,
    pub depth_vox: i32,
}

#[derive(Clone, Copy, Debug)]
struct ScanVertex {
    pos: Vec3,
    dist: f32,
    mat: u16,
    strength: f32,
    depth_vox: i32,
}

/// Live deployed 3D Seismic Geo-Beacon (`Сейсмомаяк`).
pub struct GeoBeacon {
    pub id: u16,
    pub pos: [i32; 3],
    pub age_s: f32,
    pub lifetime_s: f32,
    pub wave_r: f32,
    pub reveal_r: f32,
    pub pulse_clock_s: f32,
    pub survey: GeologicalSurvey,
    pub hotspot: Option<HotspotSample>,
    samples: Vec<ScanVertex>,
    world_epoch: u64,
    field_mesh: Handle<Mesh>,
    field_entity: Entity,
    rig_root: Entity,
    collar_entity: Entity,
    ring_mat: Handle<StandardMaterial>,
}

impl GeoBeacon {
    pub fn remaining_s(&self) -> f32 {
        (self.lifetime_s - self.age_s).max(0.0)
    }

    pub fn retrigger_pulse(&mut self) {
        self.pulse_clock_s = 0.0;
        self.wave_r = 0.0;
    }
}

/// Authoritative UI & 3D state for the deployable Seismic Geo-Beacon ability (`[H]`).
#[derive(Resource, Default)]
pub struct GeoScanState {
    pub placing_beacon: bool,
    pub beacons: Vec<GeoBeacon>,
    pub selected_beacon: Option<u16>,
    pub cooldown_s: f32,
    pub hover_xz: Option<[i32; 2]>,
    pub pending_deploy: Option<[i32; 2]>,
    pub pending_remove: Option<u16>,
    pub demo_enabled: bool,
    demo_spawned: bool,
    next_id: u16,
    last_generation: Option<u64>,
}

impl GeoScanState {
    pub fn with_demo(demo_enabled: bool) -> Self {
        Self {
            demo_enabled,
            ..Self::default()
        }
    }

    pub fn cancel_placing(&mut self) {
        self.placing_beacon = false;
        self.hover_xz = None;
    }

    pub fn selected(&self) -> Option<&GeoBeacon> {
        let id = self.selected_beacon?;
        self.beacons.iter().find(|b| b.id == id)
    }

    pub fn can_deploy(&self) -> bool {
        self.cooldown_s <= 0.01
    }
}

#[derive(Component)]
struct GeoBeaconRig;

#[derive(Component)]
struct GeoBeaconCollar;

#[derive(Component)]
struct GeoScanField;

/// Cached shared meshes & materials for the 3D PBR Seismic Beacon rig.
struct BeaconArt {
    foot_mesh: Handle<Mesh>,
    leg_mesh: Handle<Mesh>,
    mast_mesh: Handle<Mesh>,
    collar_mesh: Handle<Mesh>,
    ring_mesh: Handle<Mesh>,
    cap_mesh: Handle<Mesh>,
    whip_mesh: Handle<Mesh>,
    strobe_mesh: Handle<Mesh>,
    dark_steel: Handle<StandardMaterial>,
    mid_steel: Handle<StandardMaterial>,
    hazard_amber: Handle<StandardMaterial>,
    field_mat: Handle<StandardMaterial>,
}

impl BeaconArt {
    fn get_or_init<'a>(
        slot: &'a mut Option<Self>,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) -> &'a Self {
        slot.get_or_insert_with(|| Self {
            foot_mesh: meshes.add(Cylinder::new(7.4, 3.4)),
            leg_mesh: meshes.add(Cuboid::new(2.8, 16.5, 3.2)),
            mast_mesh: meshes.add(Cylinder::new(3.1, 30.0)),
            collar_mesh: meshes.add(Cylinder::new(4.9, 6.2)),
            ring_mesh: meshes.add(Torus::new(1.05, 5.8)),
            cap_mesh: meshes.add(Cylinder::new(4.2, 4.4)),
            whip_mesh: meshes.add(Cylinder::new(0.65, 19.0)),
            strobe_mesh: meshes.add(Sphere::new(1.85)),
            dark_steel: materials.add(StandardMaterial {
                base_color: Color::srgb(0.15, 0.19, 0.23),
                metallic: 0.78,
                perceptual_roughness: 0.40,
                ..default()
            }),
            mid_steel: materials.add(StandardMaterial {
                base_color: Color::srgb(0.32, 0.37, 0.43),
                metallic: 0.84,
                perceptual_roughness: 0.30,
                ..default()
            }),
            hazard_amber: materials.add(StandardMaterial {
                base_color: Color::srgb(0.92, 0.54, 0.14),
                metallic: 0.24,
                perceptual_roughness: 0.42,
                ..default()
            }),
            field_mat: materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                double_sided: true,
                cull_mode: None,
                ..default()
            }),
        })
    }
}

pub fn install(app: &mut App) {
    app.init_resource::<GeoScanState>().add_systems(
        Update,
        (
            update_beacons_and_meshes
                .run_if(frontend::in_session)
                .after(mining_regions::MiningInputSet),
            draw_geo_scan_gizmos
                .run_if(frontend::in_session)
                .after(update_beacons_and_meshes),
        ),
    );
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn terrain_y(sim: &BlastRange, x: i32, z: i32) -> f32 {
    let cx = x.clamp(1, sim.size()[0] as i32 - 2);
    let cz = z.clamp(1, sim.size()[2] as i32 - 2);
    sim_core::blast::motion::floor(&sim.world, cx, cz) as f32 + 0.55
}

fn stratum_color(mat: u16) -> Color {
    match mat {
        17 => Color::srgb(STRATUM_RGB[0][0], STRATUM_RGB[0][1], STRATUM_RGB[0][2]),
        18 => Color::srgb(STRATUM_RGB[1][0], STRATUM_RGB[1][1], STRATUM_RGB[1][2]),
        _ => Color::srgb(STRATUM_RGB[2][0], STRATUM_RGB[2][1], STRATUM_RGB[2][2]),
    }
}

pub fn stratum_name_ru(mat: u16) -> &'static str {
    match mat {
        17 => "Феррит",
        18 => "Богатая жила",
        19 => "Энергопласт",
        _ => "Порода",
    }
}

/// Computes a ready-to-excavate `26 × 26 m` quarry footprint centered on the
/// beacon's richest detected ore hotspot (or beacon center if barren), clamped
/// safely inside the playable arena margins.
pub fn recommended_quarry_rect(sim: &BlastRange, beacon: &GeoBeacon) -> ([i32; 2], [i32; 2]) {
    let center = beacon
        .hotspot
        .map_or([beacon.pos[0], beacon.pos[2]], |h| h.xz);
    let half = 130_i32; // 26 x 26 m — wide enough for automatic 1:6 two-lane haul ramp.
    let size = sim.size();
    let lo_x = (center[0] - half).clamp(64, (size[0] as i32 - 64 - half * 2).max(64));
    let lo_z = (center[1] - half).clamp(64, (size[2] as i32 - 64 - half * 2).max(64));
    let hi_x = (lo_x + half * 2).min(size[0] as i32 - 64);
    let hi_z = (lo_z + half * 2).min(size[2] as i32 - 64);
    ([lo_x, lo_z], [hi_x, hi_z])
}

/// Samples the `29 × 29` terrain-conforming geology grid around `center_xz` and
/// finds the richest subsurface ore hotspot.
fn sample_beacon_grid(sim: &BlastRange, center_xz: [i32; 2]) -> (Vec<ScanVertex>, Option<HotspotSample>) {
    let mut samples = Vec::with_capacity(GRID_SIDE * GRID_SIDE);
    let mut best: Option<(u64, HotspotSample)> = None;
    let size = sim.size();
    let max_x = size[0] as i32 - 2;
    let max_z = size[2] as i32 - 2;

    for gz in -GRID_HALF..=GRID_HALF {
        for gx in -GRID_HALF..=GRID_HALF {
            let dx = gx * GRID_STEP;
            let dz = gz * GRID_STEP;
            let dist = ((dx * dx + dz * dz) as f32).sqrt();
            let wx = (center_xz[0] + dx).clamp(1, max_x);
            let wz = (center_xz[1] + dz).clamp(1, max_z);
            let surf_y = sim_core::blast::motion::floor(&sim.world, wx, wz);
            let (mat, ore_vox, depth_vox) = if dist <= SCAN_RADIUS_F + GRID_STEP as f32 {
                if let Some((m, vox, top_ore_y)) = sim.column_dominant_ore(wx, wz) {
                    (m, vox, (surf_y - top_ore_y).max(0))
                } else {
                    (0, 0, 0)
                }
            } else {
                (0, 0, 0)
            };
            let strength = (ore_vox as f32 / 22.0).clamp(0.0, 1.0);
            if mat != 0 && dist <= SCAN_RADIUS_F - 24.0 {
                // Prioritize higher-tier seams (`18` rich & `19` energy) alongside thickness.
                let tier_w: u64 = match mat {
                    18 => 145,
                    19 => 135,
                    _ => 100,
                };
                let score = u64::from(ore_vox) * tier_w;
                if best.is_none_or(|(b_score, _)| score > b_score) {
                    best = Some((
                        score,
                        HotspotSample {
                            xz: [wx, wz],
                            mat,
                            ore_vox,
                            depth_vox,
                        },
                    ));
                }
            }
            samples.push(ScanVertex {
                pos: Vec3::new(wx as f32, surf_y as f32 + 0.55, wz as f32),
                dist,
                mat,
                strength,
                depth_vox,
            });
        }
    }
    (samples, best.map(|(_, h)| h))
}

fn build_scan_field_mesh(samples: &[ScanVertex]) -> Mesh {
    let mut positions = Vec::with_capacity(samples.len());
    let mut normals = Vec::with_capacity(samples.len());
    let mut colors = Vec::with_capacity(samples.len());
    for s in samples {
        positions.push(s.pos.to_array());
        normals.push([0.0_f32, 1.0, 0.0]);
        colors.push([0.0_f32, 0.0, 0.0, 0.0]);
    }
    let mut indices = Vec::with_capacity((GRID_SIDE - 1) * (GRID_SIDE - 1) * 6);
    let max_r = SCAN_RADIUS_F + GRID_STEP as f32 * 0.75;
    for rz in 0..(GRID_SIDE - 1) {
        for rx in 0..(GRID_SIDE - 1) {
            let i00 = rz * GRID_SIDE + rx;
            let i10 = i00 + 1;
            let i01 = i00 + GRID_SIDE;
            let i11 = i01 + 1;
            if samples[i00].dist <= max_r
                && samples[i10].dist <= max_r
                && samples[i01].dist <= max_r
                && samples[i11].dist <= max_r
            {
                indices.push(i00 as u32);
                indices.push(i01 as u32);
                indices.push(i10 as u32);
                indices.push(i10 as u32);
                indices.push(i01 as u32);
                indices.push(i11 as u32);
            }
        }
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn compute_vertex_rgba(s: &ScanVertex, wave_r: f32, reveal_r: f32, static_mode: bool) -> [f32; 4] {
    let edge = 1.0 - smoothstep(SCAN_RADIUS_F - 28.0, SCAN_RADIUS_F, s.dist);
    if edge <= 0.001 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let revealed = if static_mode {
        1.0
    } else {
        1.0 - smoothstep(reveal_r - 12.0, reveal_r + 8.0, s.dist)
    };

    // Keep interior wash crystal-clear and saturated over real ore pockets so terrain & units
    // remain razor-sharp underneath instead of milky grey haze.
    let (mut r, mut g, mut b, mut a) = match s.mat {
        17 => (
            STRATUM_RGB[0][0],
            STRATUM_RGB[0][1],
            STRATUM_RGB[0][2],
            (0.06 + 0.17 * s.strength) * revealed,
        ),
        18 => (
            STRATUM_RGB[1][0],
            STRATUM_RGB[1][1],
            STRATUM_RGB[1][2],
            (0.06 + 0.17 * s.strength) * revealed,
        ),
        19 => (
            STRATUM_RGB[2][0],
            STRATUM_RGB[2][1],
            STRATUM_RGB[2][2],
            (0.07 + 0.19 * s.strength) * revealed,
        ),
        _ => (0.16, 0.68, 0.82, 0.015 * revealed),
    };

    if !static_mode && wave_r > 0.5 && wave_r <= SCAN_RADIUS_F + 26.0 {
        let wave_fade = 1.0 - smoothstep(SCAN_RADIUS_F - 24.0, SCAN_RADIUS_F + 22.0, wave_r);
        let d_behind = wave_r - s.dist;
        // Tight optical leading crest (`8` cells = `0.8 m`) + sleek cyan acoustic wake (`38` cells).
        let crest = (1.0 - smoothstep(0.0, 8.5, d_behind.abs())) * wave_fade;
        let wake = if d_behind >= 0.0 && d_behind <= 38.0 {
            let t = 1.0 - d_behind / 38.0;
            t * t * wave_fade
        } else {
            0.0
        };
        if s.mat != 0 {
            let flare = (crest * 0.55 + wake * 0.35) * (0.45 + 0.55 * s.strength);
            r = (r + 0.14 * crest).min(1.0);
            g = (g + 0.18 * crest).min(1.0);
            b = (b + 0.20 * crest).min(1.0);
            a += flare * 0.20;
        } else {
            let cyan_w = crest * 0.26 + wake * 0.09;
            r = r + (0.36 - r) * crest;
            g = g + (0.90 - g) * crest;
            b = b + (0.98 - b) * crest;
            a = a.max(cyan_w);
        }
    }

    [r, g, b, (a * edge).clamp(0.0, 0.38)]
}

fn despawn_beacon_entities(commands: &mut Commands, beacon: &GeoBeacon) {
    commands.entity(beacon.rig_root).despawn();
    commands.entity(beacon.field_entity).despawn();
}

/// Deploys a new 3D Seismic Geo-Beacon (`Сейсмомаяк`) at `xz`.
#[allow(clippy::too_many_arguments)]
fn deploy_beacon(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    art: &BeaconArt,
    state: &mut GeoScanState,
    sim: &BlastRange,
    xz: [i32; 2],
    initial_wave_r: Option<f32>,
) -> u16 {
    let size = sim.size();
    let cx = xz[0].clamp(48, size[0] as i32 - 48);
    let cz = xz[1].clamp(48, size[2] as i32 - 48);
    let cy = sim_core::blast::motion::floor(&sim.world, cx, cz);

    // Retire oldest beacon cleanly when exceeding `MAX_BEACONS`.
    while state.beacons.len() >= MAX_BEACONS {
        let old = state.beacons.remove(0);
        despawn_beacon_entities(commands, &old);
        if state.selected_beacon == Some(old.id) {
            state.selected_beacon = None;
        }
    }

    let id = state.next_id;
    state.next_id = state.next_id.wrapping_add(1);

    let min = [
        (cx - SCAN_RADIUS_CELLS).max(1),
        (cz - SCAN_RADIUS_CELLS).max(1),
    ];
    let max = [
        (cx + SCAN_RADIUS_CELLS).min(size[0] as i32 - 2),
        (cz + SCAN_RADIUS_CELLS).min(size[2] as i32 - 2),
    ];
    let survey = sim.survey_geology(min, max, 2);
    let (samples, hotspot) = sample_beacon_grid(sim, [cx, cz]);
    let field_mesh = meshes.add(build_scan_field_mesh(&samples));

    let ring_mat = materials.add(StandardMaterial {
        base_color: theme::CYAN,
        emissive: LinearRgba::new(0.42, 3.2, 3.8, 1.0),
        unlit: false,
        perceptual_roughness: 0.20,
        ..default()
    });

    // Spawn heroic 3D PBR Seismic Beacon rig (`5.3 m` spire) on default RenderLayers::layer(0) (lit + shadowed!).
    let mut collar_entity = Entity::PLACEHOLDER;
    let start_y = if initial_wave_r.is_some() {
        cy as f32
    } else {
        cy as f32 + 32.0
    };
    let rig_root = commands
        .spawn((
            GeoBeaconRig,
            Transform::from_xyz(cx as f32, start_y, cz as f32),
            Visibility::Visible,
        ))
        .with_children(|root| {
            // Heavy armored base impact shoe.
            root.spawn((
                Mesh3d(art.foot_mesh.clone()),
                MeshMaterial3d(art.dark_steel.clone()),
                Transform::from_xyz(0.0, 1.7, 0.0),
            ));
            // 3 splayed industrial tripod legs at 120 deg intervals biting into the ground.
            for k in 0..3 {
                let ang = k as f32 * (std::f32::consts::TAU / 3.0) + 0.35;
                let dir = Vec3::new(ang.cos(), 0.0, ang.sin());
                let rot = Quat::from_rotation_y(-ang) * Quat::from_rotation_z(-0.58);
                root.spawn((
                    Mesh3d(art.leg_mesh.clone()),
                    MeshMaterial3d(art.dark_steel.clone()),
                    Transform::from_translation(dir * 6.4 + Vec3::Y * 6.2).with_rotation(rot),
                ));
            }
            // Central pneumatic steel column.
            root.spawn((
                Mesh3d(art.mast_mesh.clone()),
                MeshMaterial3d(art.mid_steel.clone()),
                Transform::from_xyz(0.0, 16.5, 0.0),
            ));
            // Reciprocating hazard-amber seismic thumper collar.
            collar_entity = root
                .spawn((
                    GeoBeaconCollar,
                    Mesh3d(art.collar_mesh.clone()),
                    MeshMaterial3d(art.hazard_amber.clone()),
                    Transform::from_xyz(0.0, 18.8, 0.0),
                ))
                .id();
            // Wide emissive cyan optical telemetry resonator torus.
            root.spawn((
                Mesh3d(art.ring_mesh.clone()),
                MeshMaterial3d(ring_mat.clone()),
                Transform::from_xyz(0.0, 28.0, 0.0),
            ));
            // Upper armored telemetry sensor head.
            root.spawn((
                Mesh3d(art.cap_mesh.clone()),
                MeshMaterial3d(art.dark_steel.clone()),
                Transform::from_xyz(0.0, 32.8, 0.0),
            ));
            // Slender telemetry whip mast + glowing strobe beacon crown (`5.3 m`).
            root.spawn((
                Mesh3d(art.whip_mesh.clone()),
                MeshMaterial3d(art.mid_steel.clone()),
                Transform::from_xyz(0.0, 42.5, 0.0),
            ));
            root.spawn((
                Mesh3d(art.strobe_mesh.clone()),
                MeshMaterial3d(ring_mat.clone()),
                Transform::from_xyz(0.0, 52.5, 0.0),
            ));
        })
        .id();

    // Spawn terrain-conforming 3D holographic scan surface on RenderLayers::layer(1).
    let field_entity = commands
        .spawn((
            GeoScanField,
            Mesh3d(field_mesh.clone()),
            MeshMaterial3d(art.field_mat.clone()),
            Transform::IDENTITY,
            Visibility::Visible,
            RenderLayers::layer(1),
            NotShadowCaster,
            NotShadowReceiver,
        ))
        .id();

    let wave_r = initial_wave_r.unwrap_or(0.0);
    let reveal_r = initial_wave_r.unwrap_or(0.0);
    let age_s = if initial_wave_r.is_some() { 1.15 } else { 0.0 };

    state.beacons.push(GeoBeacon {
        id,
        pos: [cx, cy, cz],
        age_s,
        lifetime_s: BEACON_LIFETIME_S,
        wave_r,
        reveal_r,
        pulse_clock_s: age_s,
        survey,
        hotspot,
        samples,
        world_epoch: sim.world.mutation_epoch(),
        field_mesh,
        field_entity,
        rig_root,
        collar_entity,
        ring_mat,
    });
    state.selected_beacon = Some(id);
    state.cooldown_s = BEACON_COOLDOWN_S;
    id
}

/// Click-test in XZ against deployed allied Seismic Beacons (`r <= 24` cells).
pub fn pick_beacon_xz(state: &GeoScanState, xz: [i32; 2]) -> Option<u16> {
    state
        .beacons
        .iter()
        .filter_map(|b| {
            let dx = i64::from(b.pos[0] - xz[0]);
            let dz = i64::from(b.pos[2] - xz[1]);
            let d2 = dx * dx + dz * dz;
            (d2 <= 24 * 24).then_some((d2, b.id))
        })
        .min_by_key(|x| x.0)
        .map(|(_, id)| id)
}

pub fn remove_beacon(commands: &mut Commands, state: &mut GeoScanState, id: u16) -> bool {
    let Some(idx) = state.beacons.iter().position(|b| b.id == id) else {
        return false;
    };
    let old = state.beacons.remove(idx);
    despawn_beacon_entities(commands, &old);
    if state.selected_beacon == Some(id) {
        state.selected_beacon = state.beacons.last().map(|b| b.id);
    }
    true
}

/// Handles beacon deployment requests from input, demo bootstrap, lifecycle decay,
/// rig drop/thumper animation, and zero-allocation GPU vertex color updates.
#[allow(clippy::too_many_arguments)]
fn update_beacons_and_meshes(
    mut commands: Commands,
    mut geo: ResMut<GeoScanState>,
    mut mining: ResMut<mining_regions::ToolState>,
    scene: Res<Scene>,
    lab: Option<Res<laboratory::Laboratory>>,
    menu: Option<Res<frontend::Menu>>,
    pilot: Option<Res<pilot::Pilot>>,
    motion: Option<Res<ui_motion::Settings>>,
    time: Option<Res<Time>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut art_slot: Local<Option<BeaconArt>>,
    mut rig_q: Query<&mut Transform, (With<GeoBeaconRig>, Without<GeoBeaconCollar>)>,
    mut collar_q: Query<&mut Transform, (With<GeoBeaconCollar>, Without<GeoBeaconRig>)>,
    mut vis_q: Query<&mut Visibility, Or<(With<GeoBeaconRig>, With<GeoScanField>)>>,
) {
    let art = BeaconArt::get_or_init(&mut art_slot, &mut meshes, &mut materials);
    let in_battle = !lab.as_ref().is_some_and(|l| l.active())
        && !menu.as_ref().is_some_and(|m| m.shown())
        && !pilot.as_ref().is_some_and(|p| p.active())
        && scene.sim.battle_mode();

    // Clear beacons when switching map/session generation.
    if geo.last_generation != Some(scene.generation) {
        geo.last_generation = Some(scene.generation);
        let old = std::mem::take(&mut geo.beacons);
        for b in &old {
            despawn_beacon_entities(&mut commands, b);
        }
        geo.selected_beacon = None;
        geo.cooldown_s = 0.0;
        geo.pending_deploy = None;
        geo.pending_remove = None;
        geo.demo_spawned = false;
        geo.cancel_placing();
    }

    // Consume pending removal or deployment queued by `mining_regions` input on the same frame.
    if let Some(rm_id) = geo.pending_remove.take() {
        remove_beacon(&mut commands, &mut geo, rm_id);
    }
    if let Some(xz) = geo.pending_deploy.take() {
        deploy_beacon(
            &mut commands,
            &mut meshes,
            &mut materials,
            art,
            &mut geo,
            &scene.sim,
            xz,
            None,
        );
    }

    // Optional deterministic showcase bootstrap (`--geo-beacon-demo`): plants a Seismic Beacon
    // right on the quarry rim with wavefront at mid-sweep (`r = 19.5 m`) so native GPU captures
    // validate the 3D rig, holographic mineral field, sweeping laser grid, and beacon card together.
    if geo.demo_enabled && !geo.demo_spawned && in_battle {
        geo.demo_spawned = true;
        let tgt = scene.sim.target();
        // Plant demo beacon on the sunlit rim beside the quarry pit so the full 3D PBR rig
        // casts a shadow on solid ground while its seismic wave sweeps down into the quarry!
        let anchor = scene
            .sim
            .mining_regions()
            .first()
            .map_or([tgt[0], tgt[2]], |r| {
                [r.min[0] + 150, r.min[1] + 155]
            });
        deploy_beacon(
            &mut commands,
            &mut meshes,
            &mut materials,
            art,
            &mut geo,
            &scene.sim,
            anchor,
            Some(195.0),
        );
        mining.selected_region = None;
        mining.cancel_tool();
    }

    // Toggle beacon rig/field visibility when entering menu/lab/pilot.
    let want_vis = if in_battle {
        Visibility::Visible
    } else {
        Visibility::Hidden
    };
    for mut v in &mut vis_q {
        if *v != want_vis {
            *v = want_vis;
        }
    }
    if !in_battle {
        return;
    }

    let dt = if scene.paused || geo.demo_enabled {
        0.0
    } else {
        time.as_ref().map_or(0.0, |t| t.delta_secs().min(0.1))
    };
    let static_mode = motion.as_ref().is_some_and(|m| m.percent == 0);
    if geo.cooldown_s > 0.0 {
        geo.cooldown_s = (geo.cooldown_s - dt).max(0.0);
    }

    let world_epoch = scene.sim.world.mutation_epoch();
    let demo_enabled = geo.demo_enabled;
    let mut expired = Vec::new();
    for b in &mut geo.beacons {
        b.age_s += dt;
        if b.age_s >= b.lifetime_s {
            expired.push(b.id);
            continue;
        }
        // Refresh cached terrain elevations & geology if the ground was dug under this beacon.
        if b.world_epoch != world_epoch {
            b.world_epoch = world_epoch;
            let (samples, hotspot) = sample_beacon_grid(&scene.sim, [b.pos[0], b.pos[2]]);
            b.samples = samples;
            b.hotspot = hotspot;
            b.pos[1] = sim_core::blast::motion::floor(&scene.sim.world, b.pos[0], b.pos[2]);
            if let Some(mut mesh) = meshes.get_mut(&b.field_mesh) {
                let positions: Vec<[f32; 3]> = b.samples.iter().map(|s| s.pos.to_array()).collect();
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            }
        }

        // Advance expanding seismic wave & progressive geological reveal.
        if static_mode {
            b.reveal_r = SCAN_RADIUS_F + 20.0;
            b.wave_r = 0.0;
        } else if !demo_enabled {
            b.pulse_clock_s += dt;
            if b.age_s <= INITIAL_SWEEP_S {
                let t = (b.age_s / INITIAL_SWEEP_S).clamp(0.0, 1.0);
                // Ease-out acoustic expansion from the beacon spike.
                let eased = 1.0 - (1.0 - t) * (1.0 - t);
                b.wave_r = eased * (SCAN_RADIUS_F + 24.0);
                b.reveal_r = b.reveal_r.max(b.wave_r);
            } else {
                b.reveal_r = SCAN_RADIUS_F + 24.0;
                let phase = b.pulse_clock_s % PULSE_INTERVAL_S;
                if phase <= PULSE_SWEEP_S {
                    let t = (phase / PULSE_SWEEP_S).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - t) * (1.0 - t);
                    b.wave_r = eased * (SCAN_RADIUS_F + 24.0);
                } else {
                    b.wave_r = 0.0;
                }
            }
        }

        // Pneumatic embed drop-in animation (`0..0.22s`).
        if let Ok(mut tf) = rig_q.get_mut(b.rig_root) {
            let drop_t = (b.age_s / EMBED_DROP_S).clamp(0.0, 1.0);
            let drop_y = (1.0 - drop_t * drop_t) * 24.0;
            tf.translation = Vec3::new(b.pos[0] as f32, b.pos[1] as f32 + drop_y, b.pos[2] as f32);
        }

        // Reciprocating hazard-amber thumper collar + emissive cyan pulse synced to wavefront.
        let pulse_kick = if !static_mode && b.wave_r > 0.0 && b.wave_r < 90.0 {
            1.0 - b.wave_r / 90.0
        } else {
            0.0
        };
        if let Ok(mut ctf) = collar_q.get_mut(b.collar_entity) {
            ctf.translation.y = 18.8 - pulse_kick * 5.2;
        }
        if let Some(mut rmat) = materials.get_mut(&b.ring_mat) {
            let glow = 1.0 + pulse_kick * 1.4;
            rmat.emissive = LinearRgba::new(0.42 * glow, 3.2 * glow, 3.8 * glow, 1.0);
        }

        // Zero-allocation per-frame holographic vertex color update.
        if let Some(mut mesh) = meshes.get_mut(&b.field_mesh) {
            if let Some(VertexAttributeValues::Float32x4(cols)) =
                mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
            {
                for (dst, s) in cols.iter_mut().zip(&b.samples) {
                    *dst = compute_vertex_rgba(s, b.wave_r, b.reveal_r, static_mode);
                }
            }
        }
    }

    for id in expired {
        remove_beacon(&mut commands, &mut geo, id);
    }
}

fn draw_terrain_circle(
    giz: &mut Gizmos,
    sim: &BlastRange,
    cx: f32,
    cz: f32,
    radius: f32,
    segments: usize,
    y_bias: f32,
    color: Color,
) {
    let segs = segments.max(12);
    let mut prev = None;
    for i in 0..=segs {
        let ang = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let x = cx + ang.cos() * radius;
        let z = cz + ang.sin() * radius;
        let p = Vec3::new(x, terrain_y(sim, x.round() as i32, z.round() as i32) + y_bias, z);
        if let Some(a) = prev {
            giz.line(a, p, color);
        }
        prev = Some(p);
    }
}

fn draw_diamond(giz: &mut Gizmos, c: Vec3, r: f32, color: Color) {
    let n = c + Vec3::new(0.0, 0.0, -r);
    let e = c + Vec3::new(r, 0.0, 0.0);
    let s = c + Vec3::new(0.0, 0.0, r);
    let w = c + Vec3::new(-r, 0.0, 0.0);
    giz.line(n, e, color);
    giz.line(e, s, color);
    giz.line(s, w, color);
    giz.line(w, n, color);
}

fn draw_geo_scan_gizmos(
    geo: Res<GeoScanState>,
    scene: Res<Scene>,
    lab: Option<Res<laboratory::Laboratory>>,
    motion: Option<Res<ui_motion::Settings>>,
    mut giz: Gizmos,
) {
    if lab.as_ref().is_some_and(|l| l.active()) || !scene.sim.battle_mode() {
        return;
    }
    let static_mode = motion.as_ref().is_some_and(|m| m.percent == 0);

    // 1. Draw deployed Seismic Beacons' polar optical compass, dual wavefront crest,
    // trailing laser topo-grid ribbon, 3D subsurface ore depth pillars, and hotspot crown.
    for b in &geo.beacons {
        let is_sel = geo.selected_beacon == Some(b.id);
        let cx = b.pos[0] as f32;
        let cz = b.pos[2] as f32;

        // Outer polar optical ring + subtle inner range rings (`10 m`, `20 m`).
        let outer_c = theme::CYAN.with_alpha(if is_sel { 0.64 } else { 0.36 });
        draw_terrain_circle(&mut giz, &scene.sim, cx, cz, SCAN_RADIUS_F, 64, 0.25, outer_c);
        draw_terrain_circle(
            &mut giz,
            &scene.sim,
            cx,
            cz,
            100.0,
            40,
            0.18,
            theme::CYAN.with_alpha(if is_sel { 0.20 } else { 0.11 }),
        );
        draw_terrain_circle(
            &mut giz,
            &scene.sim,
            cx,
            cz,
            200.0,
            48,
            0.18,
            theme::CYAN.with_alpha(if is_sel { 0.20 } else { 0.11 }),
        );

        // 12 compass azimuth ticks + 4 bold cardinal optical brackets (`N/E/S/W`).
        for k in 0..12 {
            let ang = k as f32 * (std::f32::consts::TAU / 12.0);
            let dir = Vec2::new(ang.cos(), ang.sin());
            let cardinal = k % 3 == 0;
            let len = if cardinal { 16.0 } else { 8.0 };
            let r_in = SCAN_RADIUS_F - len;
            let p0x = cx + dir.x * r_in;
            let p0z = cz + dir.y * r_in;
            let p1x = cx + dir.x * SCAN_RADIUS_F;
            let p1z = cz + dir.y * SCAN_RADIUS_F;
            let a = Vec3::new(p0x, terrain_y(&scene.sim, p0x as i32, p0z as i32) + 0.3, p0z);
            let b_pt = Vec3::new(p1x, terrain_y(&scene.sim, p1x as i32, p1z as i32) + 0.3, p1z);
            let tick_c = if cardinal && is_sel {
                Color::WHITE.with_alpha(0.85)
            } else {
                outer_c
            };
            giz.line(a, b_pt, tick_c);
        }

        // Ground optical collar + subtle vertical telemetry beam anchoring the 3D Seismic Beacon.
        let bc_y = terrain_y(&scene.sim, b.pos[0], b.pos[2]) + 0.25;
        let bc_base = Vec3::new(cx, bc_y, cz);
        draw_terrain_circle(
            &mut giz,
            &scene.sim,
            cx,
            cz,
            13.5,
            24,
            0.25,
            theme::AMBER.with_alpha(if is_sel { 0.85 } else { 0.55 }),
        );
        giz.line(
            bc_base + Vec3::Y * 53.0,
            bc_base + Vec3::Y * 72.0,
            theme::CYAN.with_alpha(if is_sel { 0.55 } else { 0.30 }),
        );

        // Animated dual-crest seismic wavefront + sweeping polar/topographic laser grid ribbon.
        if !static_mode && b.wave_r > 6.0 && b.wave_r <= SCAN_RADIUS_F + 20.0 {
            let wave_fade = 1.0 - smoothstep(SCAN_RADIUS_F - 24.0, SCAN_RADIUS_F + 18.0, b.wave_r);
            let r_main = b.wave_r.min(SCAN_RADIUS_F);
            draw_terrain_circle(
                &mut giz,
                &scene.sim,
                cx,
                cz,
                r_main,
                64,
                0.45,
                Color::WHITE.with_alpha(0.92 * wave_fade),
            );
            if r_main > 16.0 {
                draw_terrain_circle(
                    &mut giz,
                    &scene.sim,
                    cx,
                    cz,
                    r_main - 12.0,
                    56,
                    0.35,
                    theme::CYAN.with_alpha(0.62 * wave_fade),
                );
            }
            if r_main > 34.0 {
                draw_terrain_circle(
                    &mut giz,
                    &scene.sim,
                    cx,
                    cz,
                    r_main - 30.0,
                    52,
                    0.28,
                    theme::CYAN.with_alpha(0.28 * wave_fade),
                );
            }
            // 24 short acoustic radial wave ticks + polar spokes inside the wake ribbon.
            for k in 0..24 {
                let ang = k as f32 * (std::f32::consts::TAU / 24.0);
                let dir = Vec2::new(ang.cos(), ang.sin());
                let r_inner = (r_main - if k % 2 == 0 { 42.0 } else { 12.0 }).max(14.0);
                let r_outer = (r_main + 3.0).min(SCAN_RADIUS_F);
                let segs = if k % 2 == 0 { 3 } else { 1 };
                let alpha = if k % 2 == 0 { 0.42 } else { 0.72 } * wave_fade;
                let mut prev = None;
                for si in 0..=segs {
                    let r = r_inner + (r_outer - r_inner) * (si as f32 / segs as f32);
                    let px = cx + dir.x * r;
                    let pz = cz + dir.y * r;
                    let pt = Vec3::new(px, terrain_y(&scene.sim, px as i32, pz as i32) + 0.40, pz);
                    if let Some(a) = prev {
                        giz.line(a, pt, theme::CYAN.with_alpha(alpha));
                    }
                    prev = Some(pt);
                }
            }

            // Sweeping 4.0 m laser topographic grid strictly inside the trailing ribbon `[wave_r - 68 .. wave_r]`.
            let ribbon_lo = (b.wave_r - 68.0).max(16.0);
            let ribbon_hi = b.wave_r.min(SCAN_RADIUS_F);
            for rz in (0..GRID_SIDE).step_by(2) {
                for rx in (0..GRID_SIDE).step_by(2) {
                    let s = b.samples[rz * GRID_SIDE + rx];
                    if s.dist < ribbon_lo || s.dist > ribbon_hi {
                        continue;
                    }
                    let wake_t = 1.0 - ((ribbon_hi - s.dist) / 68.0).clamp(0.0, 1.0);
                    let line_c = theme::CYAN.with_alpha(0.42 * wake_t * wave_fade);
                    if rx + 2 < GRID_SIDE {
                        let nx = b.samples[rz * GRID_SIDE + rx + 2];
                        if nx.dist <= ribbon_hi {
                            giz.line(s.pos + Vec3::Y * 0.2, nx.pos + Vec3::Y * 0.2, line_c);
                        }
                    }
                    if rz + 2 < GRID_SIDE {
                        let nz = b.samples[(rz + 2) * GRID_SIDE + rx];
                        if nz.dist <= ribbon_hi {
                            giz.line(s.pos + Vec3::Y * 0.2, nz.pos + Vec3::Y * 0.2, line_c);
                        }
                    }
                }
            }
        }

        // 3D subsurface ore depth pillars over revealed ore clusters (`6.0 m` stride — crisp, zero clutter).
        let reveal_limit = if static_mode {
            SCAN_RADIUS_F
        } else {
            b.reveal_r.min(SCAN_RADIUS_F - 8.0)
        };
        for rz in (2..(GRID_SIDE - 2)).step_by(3) {
            for rx in (2..(GRID_SIDE - 2)).step_by(3) {
                let s = b.samples[rz * GRID_SIDE + rx];
                if s.mat == 0 || s.dist < 22.0 || s.dist > reveal_limit || s.strength < 0.16 {
                    continue;
                }
                let col = stratum_color(s.mat);
                let base = s.pos + Vec3::Y * 0.1;
                let h = 4.2 + s.strength * 9.5;
                let top = base + Vec3::Y * h;
                draw_diamond(&mut giz, base, 3.2, col.with_alpha(0.72));
                giz.line(base, top, col.with_alpha(0.88));
                // Depth indicator cross-notch along the pillar (high = shallow seam, low = deep).
                let shallow_frac = (1.0 - s.depth_vox as f32 / 38.0).clamp(0.20, 0.84);
                let notch = base + Vec3::Y * (h * shallow_frac);
                giz.line(
                    notch + Vec3::new(-2.2, 0.0, 0.0),
                    notch + Vec3::new(2.2, 0.0, 0.0),
                    col.with_alpha(0.85),
                );
                giz.line(
                    notch + Vec3::new(0.0, 0.0, -2.2),
                    notch + Vec3::new(0.0, 0.0, 2.2),
                    col.with_alpha(0.85),
                );
            }
        }

        // Highlight the single richest vein hotspot ("Эпицентр жилы") once revealed.
        if let Some(hot) = b.hotspot {
            let hdx = (hot.xz[0] - b.pos[0]) as f32;
            let hdz = (hot.xz[1] - b.pos[2]) as f32;
            if (hdx * hdx + hdz * hdz).sqrt() <= reveal_limit {
                let hy = terrain_y(&scene.sim, hot.xz[0], hot.xz[1]) + 0.35;
                let hc = Vec3::new(hot.xz[0] as f32, hy, hot.xz[1] as f32);
                let col = stratum_color(hot.mat);
                draw_diamond(&mut giz, hc, 6.8, Color::WHITE.with_alpha(0.92));
                draw_diamond(&mut giz, hc + Vec3::Y * 0.15, 4.0, col);
                giz.line(hc, hc + Vec3::Y * 15.0, col.with_alpha(0.92));
                giz.line(
                    hc + Vec3::new(-3.2, 15.0, 0.0),
                    hc + Vec3::new(3.2, 15.0, 0.0),
                    Color::WHITE.with_alpha(0.90),
                );
                giz.line(
                    hc + Vec3::new(0.0, 15.0, -3.2),
                    hc + Vec3::new(0.0, 15.0, 3.2),
                    Color::WHITE.with_alpha(0.90),
                );
            }
        }
    }

    // 2. Placement targeting reticle & acoustic radius preview while `[H] ГЕОЗОНД` is armed.
    if geo.placing_beacon {
        if let Some([hx, hz]) = geo.hover_xz {
            let ready = geo.can_deploy();
            let ring_c = if ready {
                theme::CYAN.with_alpha(0.85)
            } else {
                theme::AMBER.with_alpha(0.70)
            };
            let cx = hx as f32;
            let cz = hz as f32;
            draw_terrain_circle(&mut giz, &scene.sim, cx, cz, SCAN_RADIUS_F, 56, 0.3, ring_c);
            draw_terrain_circle(
                &mut giz,
                &scene.sim,
                cx,
                cz,
                140.0,
                40,
                0.22,
                ring_c.with_alpha(0.30),
            );
            let cy = terrain_y(&scene.sim, hx, hz) + 0.3;
            let center = Vec3::new(cx, cy, cz);
            draw_diamond(&mut giz, center, 6.0, Color::WHITE.with_alpha(0.92));
            giz.line(center, center + Vec3::Y * 26.0, ring_c);
            draw_diamond(&mut giz, center + Vec3::Y * 17.0, 3.2, Color::WHITE.with_alpha(0.85));
            for k in 0..4 {
                let ang = k as f32 * std::f32::consts::FRAC_PI_2;
                let dir = Vec2::new(ang.cos(), ang.sin());
                let p0x = cx + dir.x * (SCAN_RADIUS_F - 18.0);
                let p0z = cz + dir.y * (SCAN_RADIUS_F - 18.0);
                let p1x = cx + dir.x * SCAN_RADIUS_F;
                let p1z = cz + dir.y * SCAN_RADIUS_F;
                giz.line(
                    Vec3::new(p0x, terrain_y(&scene.sim, p0x as i32, p0z as i32) + 0.35, p0z),
                    Vec3::new(p1x, terrain_y(&scene.sim, p1x as i32, p1z as i32) + 0.35, p1z),
                    Color::WHITE.with_alpha(0.88),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_vertex_rgba_reveals_ore_behind_wavefront_and_fades_at_edge() {
        let ore = ScanVertex {
            pos: Vec3::ZERO,
            dist: 120.0,
            mat: 18,
            strength: 0.8,
            depth_vox: 14,
        };
        let ahead = compute_vertex_rgba(&ore, 60.0, 60.0, false);
        assert!(ahead[3] < 0.01, "unreached ore must stay hidden ahead of wave: {ahead:?}");

        let on_crest = compute_vertex_rgba(&ore, 120.0, 120.0, false);
        assert!(on_crest[3] > 0.20, "wavefront crest should flare cleanly: {on_crest:?}");

        let revealed = compute_vertex_rgba(&ore, 0.0, 280.0, false);
        assert!(revealed[3] > 0.14 && revealed[3] < 0.35, "revealed ore wash: {revealed:?}");

        let static_col = compute_vertex_rgba(&ore, 0.0, 0.0, true);
        assert!(static_col[3] > 0.14, "ui-effects=0 static mode shows full scan: {static_col:?}");

        let edge = ScanVertex { dist: SCAN_RADIUS_F, ..ore };
        assert_eq!(compute_vertex_rgba(&edge, 280.0, 280.0, false)[3], 0.0);
    }

    #[test]
    fn scan_field_mesh_builds_bounded_circular_topology() {
        let mut samples = Vec::with_capacity(GRID_SIDE * GRID_SIDE);
        for gz in -GRID_HALF..=GRID_HALF {
            for gx in -GRID_HALF..=GRID_HALF {
                let dx = (gx * GRID_STEP) as f32;
                let dz = (gz * GRID_STEP) as f32;
                samples.push(ScanVertex {
                    pos: Vec3::new(dx, 80.5, dz),
                    dist: (dx * dx + dz * dz).sqrt(),
                    mat: 17,
                    strength: 0.5,
                    depth_vox: 10,
                });
            }
        }
        let mesh = build_scan_field_mesh(&samples);
        assert_eq!(mesh.count_vertices(), GRID_SIDE * GRID_SIDE);
        let Some(Indices::U32(idx)) = mesh.indices() else {
            panic!("expected U32 indices");
        };
        assert!(idx.len() > 2000 && idx.len() < 6000, "unexpected triangle index count {}", idx.len());
    }
}
