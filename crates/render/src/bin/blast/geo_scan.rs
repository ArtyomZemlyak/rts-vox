//! Deployable 3D Seismic Geo-Beacon (`[H]` / `Геозонд`) with volumetric
//! subsurface X-ray tomography, peripheral signal-attenuation static, and
//! Tier 1 → Tier 2 calibration (`16-ui.md`, `ui-optical-work.md`, `ADR-932`).
//!
//! Strictly read-only on `sim-core` (`BlastRange::world`, `survey_geology_disc`):
//! zero simulation mutation, zero `GOLDEN_600` drift.
use super::*;
#[path = "geo_scan/domain.rs"]
mod domain;
#[path = "geo_scan/scope.rs"]
pub(super) mod scope;
pub(super) use scope::Slice;
use domain::{Domain, Ground, Pulse};
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::render::render_resource::{Face, PrimitiveTopology};
use modding::range::strata::{MAT_ORE_ENERGY, MAT_ORE_FERRITE, MAT_ORE_RICH};
use panel::theme;
use sim_core::blast::economy::mining_region::GeologicalSurvey;

pub const MAX_BEACONS: usize = 3;

// Tier 1 ("Сейсмозонд Т1"): wide 64 m radius (`128 m` sweep), crisp 40 m core,
// 40..64 m peripheral signal-attenuation & interference fringe, qualitative UI.
pub const T1_RADIUS_CELLS: i32 = 640;
pub const T1_CLEAR_RADIUS_F: f32 = 400.0;
pub const T1_LIFETIME_S: f32 = 55.0;

// Tier 2 ("Томограф Т2"): calibrated 84 m radius (`168 m` sweep), crisp 62 m core,
// 62..84 m fringe, +25 s longevity, unlocks quantitative tonnage estimates.
pub const T2_RADIUS_CELLS: i32 = 840;
pub const T2_CLEAR_RADIUS_F: f32 = 620.0;
pub const T2_CALIBRATE_S: f32 = 2.6;
pub const T2_BONUS_LIFETIME_S: f32 = 25.0;

pub const BEACON_COOLDOWN_S: f32 = 4.0;

const APERTURE_HALF: i32 = 16;
const APERTURE_SIDE: usize = (APERTURE_HALF * 2 + 1) as usize;
const T1_STRATA_HALF: i32 = 20;
const T1_STRATA_STEP: i32 = 32; // 3.2 m tomographic voxel column
const T2_STRATA_HALF: i32 = 21;
const T2_STRATA_STEP: i32 = 40; // 4.0 m tomographic voxel column
const COHERENT: u16 = 6;

const INITIAL_SWEEP_S: f32 = 2.1;
const PULSE_INTERVAL_S: f32 = 5.2;
const PULSE_SWEEP_S: f32 = 1.9;
const EMBED_DROP_S: f32 = 0.24;

// Depth-ordered strata presentation: [0] 18 Deep Rich Vein, [1] 19 Mid Energy Seam, [2] 17 Shallow Ferrite.
const LAYER_MATS: [u16; 3] = [MAT_ORE_RICH, MAT_ORE_ENERGY, MAT_ORE_FERRITE];

const STRATUM_RGB: [[f32; 3]; 3] = [
    [0.95, 0.56, 0.20], // 17 Ferrite (warm oxidized ochre-amber)
    [0.42, 0.84, 1.00], // 18 Rich deep vein (luminous ice-titanium blue)
    [0.18, 0.96, 0.64], // 19 Energy seam (vivid emerald-jade)
];

/// Richest subsurface ore body detected inside a beacon's acoustic footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotspotSample {
    pub xz: [i32; 2],
    pub mat: u16,
    pub ore_vox: u32,
    pub surface_y: i32,
    pub ore_hi: i32,
    pub ore_lo: i32,
    pub depth_vox: i32,
}

#[derive(Clone, Copy, Debug, Default)]
struct BandSpan {
    y_lo: i32,
    y_hi: i32,
    count: u16,
}

#[derive(Clone, Copy, Debug)]
struct RimEdge {
    layers: u8,
    a: Vec3,
    b: Vec3,
    dist: f32,
    mat: u16,
    noise_hash: f32,
}

#[derive(Clone, Copy, Debug)]
enum VertexKind {
    Aperture {
        dist: f32,
        noise_hash: f32,
    },
    Stratum {
        layers: u8,
        dist: f32,
        mat: u16,
        strength: f32,
        is_wall: bool,
        face_shade: f32,
        noise_hash: f32,
    },
}

/// Live deployed 3D Seismic Geo-Beacon (`Сейсмомаяк Т1` → `Томограф Т2`).
pub struct GeoBeacon {
    pub id: u16,
    pub pos: [i32; 3],
    pub tier: u8,
    pub calibrating_s: f32,
    pub radius_cells: i32,
    pub clear_radius_f: f32,
    pub age_s: f32,
    pub lifetime_s: f32,
    pub wave_r: f32,
    pub reveal_r: f32,
    pub pulse_clock_s: f32,
    pub survey: GeologicalSurvey,
    pub hotspot: Option<HotspotSample>,
    pub secondary_hotspot: Option<HotspotSample>,
    scope: scope::Probe,
    vertex_meta: Vec<VertexKind>,
    rim_edges: Vec<RimEdge>,
    domain: Domain,
    next_scan_s: f32,
    last_pulse: Option<Pulse>,
    field_mesh: Handle<Mesh>,
    field_entity: Entity,
    rig_root: Entity,
    collar_entity: Entity,
    t2_halo_entity: Entity,
    ring_mat: Handle<StandardMaterial>,
}

impl GeoBeacon {
    pub fn radius_f(&self) -> f32 {
        self.radius_cells as f32
    }

    pub fn remaining_s(&self) -> f32 {
        (self.lifetime_s - self.age_s).max(0.0)
    }

    pub fn is_calibrating(&self) -> bool {
        self.calibrating_s > 0.0
    }

    pub fn is_calibrated_t2(&self) -> bool {
        self.tier >= 2 && self.calibrating_s <= 0.0
    }

    pub fn start_t2_calibration(&mut self) -> bool {
        if self.tier >= 2 || self.calibrating_s > 0.0 {
            return false;
        }
        self.calibrating_s = T2_CALIBRATE_S;
        self.pulse_clock_s = 0.0;
        self.wave_r = 0.0;
        true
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
    pub demo_mode: u8, // 0 = off, 1 = T1 showcase, 2 = T2 calibrated showcase
    demo_slice: Slice,
    demo_spawned: bool,
    next_id: u16,
    last_generation: Option<u64>,
}

impl GeoScanState {
    pub fn with_demo_mode(demo_mode: u8, demo_slice: Slice) -> Self {
        Self {
            demo_mode,
            demo_slice,
            ..Self::default()
        }
    }

    pub fn demo_active(&self) -> bool {
        self.demo_mode > 0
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
struct GeoBeaconT2Halo;

#[derive(Component)]
struct GeoScanField;

/// Cached shared meshes & materials for the 3D PBR Seismic Beacon rig.
struct BeaconArt {
    foot_mesh: Handle<Mesh>,
    leg_mesh: Handle<Mesh>,
    mast_mesh: Handle<Mesh>,
    collar_mesh: Handle<Mesh>,
    ring_mesh: Handle<Mesh>,
    t2_halo_mesh: Handle<Mesh>,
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
            foot_mesh: meshes.add(Cylinder::new(7.6, 3.4)),
            leg_mesh: meshes.add(Cuboid::new(2.8, 16.5, 3.2)),
            mast_mesh: meshes.add(Cylinder::new(3.1, 30.0)),
            collar_mesh: meshes.add(Cylinder::new(4.9, 6.2)),
            ring_mesh: meshes.add(Torus::new(1.05, 5.8)),
            t2_halo_mesh: meshes.add(Torus::new(0.75, 8.6)),
            cap_mesh: meshes.add(Cylinder::new(4.2, 4.4)),
            whip_mesh: meshes.add(Cylinder::new(0.65, 20.0)),
            strobe_mesh: meshes.add(Sphere::new(1.9)),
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
                double_sided: false,
                cull_mode: Some(Face::Back),
                ..default()
            }),
        })
    }
}

pub fn install(app: &mut App) {
    install_probe(app);
    app.add_systems(
        Update,
        draw_geo_scan_gizmos
            .run_if(frontend::in_session)
            .after(update_beacons_and_meshes),
    );
}

fn install_probe(app: &mut App) {
    app.init_resource::<GeoScanState>().add_systems(
        Update,
        (
            update_beacons_and_meshes
                .run_if(frontend::in_session)
                .after(mining_regions::MiningInputSet),
            scope::refresh.after(update_beacons_and_meshes),
        ),
    );
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

#[inline]
fn hash_2d(gx: i32, gz: i32, salt: u32) -> f32 {
    let h = hash_u32(
        (gx as u32).wrapping_mul(0x9e37_79b1)
            ^ (gz as u32).wrapping_mul(0x85eb_ca77)
            ^ salt.wrapping_mul(0xc2b2_ae3d),
    );
    (h & 0x00ff_ffff) as f32 / 16_777_215.0
}

#[inline]
fn terrain_y(sim: &BlastRange, x: i32, z: i32) -> f32 {
    let cx = x.clamp(1, sim.size()[0] as i32 - 2);
    let cz = z.clamp(1, sim.size()[2] as i32 - 2);
    sim_core::blast::motion::floor(&sim.world, cx, cz) as f32 + 0.55
}

fn stratum_rgb(mat: u16) -> [f32; 3] {
    match mat {
        MAT_ORE_FERRITE => STRATUM_RGB[0],
        MAT_ORE_RICH => STRATUM_RGB[1],
        _ => STRATUM_RGB[2],
    }
}

fn stratum_color(mat: u16) -> Color {
    let [r, g, b] = stratum_rgb(mat);
    Color::srgb(r, g, b)
}

fn stratum_noise(gx: i32, gz: i32, layer: usize) -> f32 {
    hash_2d(gx, gz, 37 + layer as u32 * 13)
}

fn dropped_signal(attenuation: f32, jitter: f32) -> bool {
    attenuation > 0.02 && jitter < attenuation * 0.80
}

pub fn stratum_short_name_ru(mat: u16) -> &'static str {
    match mat {
        MAT_ORE_FERRITE => "Феррит",
        MAT_ORE_RICH => "Жила",
        MAT_ORE_ENERGY => "Энерго",
        _ => "Порода",
    }
}

/// Qualitative geological density class for uncalibrated Tier 1 Seismic Beacons
/// (hides numerical estimates until upgraded to Tier 2 Tomograph).
pub fn qualitative_band_ru(iu: u64, is_rock: bool) -> &'static str {
    if is_rock {
        return if iu > 0 { "основа" } else { "нет" };
    }
    match iu {
        0 => "нет",
        1..=25_000_000 => "следы",
        25_000_001..=180_000_000 => "линза",
        180_000_001..=650_000_000 => "средне",
        _ => "обильно",
    }
}

/// Overall qualitative richness rating for Tier 1 Beacon card summary.
pub fn qualitative_sector_rating_ru(survey: &GeologicalSurvey) -> &'static str {
    let ore_iu = survey.strata_iu[2]
        .saturating_add(survey.strata_iu[3])
        .saturating_add(survey.strata_iu[4]);
    match ore_iu {
        0 => "пустая порода",
        1..=250_000_000 => "бедный сектор",
        250_000_001..=1_100_000_000 => "перспективный сектор",
        _ => "богатый сектор",
    }
}

/// Prefer the richest detected seam and leave room for the crawler ramp.
pub fn recommended_quarry_rect(sim: &BlastRange, beacon: &GeoBeacon) -> Option<([i32; 2], [i32; 2])> {
    let center = beacon
        .hotspot
        .map_or([beacon.pos[0], beacon.pos[2]], |h| h.xz);
    let bounds = super::mining_regions::draft::Draft::from_sim(sim);
    let rect = bounds.centered(center, 260);
    bounds.valid(rect).then_some(rect)
}

#[inline]
fn in_map_bounds(sim: &BlastRange, x: f32, z: f32) -> bool {
    let size = sim.size();
    x >= 12.0 && z >= 12.0 && x <= size[0] as f32 - 12.0 && z <= size[2] as f32 - 12.0
}

/// Splits a vertical sequence of ore hit intervals into contiguous geological
/// seams and picks the dominant seam (`y_lo..y_hi`), so stacked beds separated by
/// barren rock render as true `1..2.5 m` strata rather than a single tall pillar.
fn pick_dominant_contiguous_band(
    hits: &[(i32, i32, u16)],
    max_gap: i32,
) -> BandSpan {
    let mut best = BandSpan::default();
    let mut cur = BandSpan::default();
    let mut active = false;
    for &(lo, hi, cnt) in hits {
        if !active {
            cur = BandSpan {
                y_lo: lo,
                y_hi: hi,
                count: cnt,
            };
            active = true;
        } else if lo <= cur.y_hi + max_gap {
            cur.y_hi = cur.y_hi.max(hi);
            cur.count = cur.count.saturating_add(cnt);
        } else {
            if cur.count > best.count {
                best = cur;
            }
            cur = BandSpan {
                y_lo: lo,
                y_hi: hi,
                count: cnt,
            };
        }
    }
    if active && cur.count > best.count {
        best = cur;
    }
    if best.count == 0 || best.y_hi <= best.y_lo {
        BandSpan::default()
    } else {
        best
    }
}

/// Scans ALL three subterranean ore strata (`18`, `19`, `17`) independently in a
/// single cached column pass, isolating each mineral's dominant contiguous seam
/// strictly below above-ground structures.
fn scan_column_bands(ground: Ground<'_>, wx: i32, wz: i32) -> (i32, [BandSpan; 3]) {
    let sim = ground.sim;
    let surf_y = ground.ceiling(wx, wz);
    let top = sim.world.column_ceiling(wx as u32, wz as u32).min(surf_y as u32 + 1);
    if top <= 2 {
        return (surf_y, [BandSpan::default(); 3]);
    }
    let y_step = (top.div_ceil(72)).max(2);
    let max_gap = (y_step as i32 * 2).max(6);
    let mut cursor = voxel::World::mat_cursor();
    let mut hits: [Vec<(i32, i32, u16)>; 3] = [Vec::new(), Vec::new(), Vec::new()];

    let mut y = 1u32;
    while y < top {
        let m = sim.world.material_cached(&mut cursor, wx as u32, y, wz as u32);
        let idx = match m {
            MAT_ORE_RICH => Some(0),
            MAT_ORE_ENERGY => Some(1),
            MAT_ORE_FERRITE => Some(2),
            _ => None,
        };
        if let Some(i) = idx {
            let yi = y as i32;
            let hi = (yi + y_step as i32).min(surf_y);
            if hi > yi {
                hits[i].push((yi, hi, y_step as u16));
            }
        }
        y += y_step;
    }
    let bands = [
        pick_dominant_contiguous_band(&hits[0], max_gap),
        pick_dominant_contiguous_band(&hits[1], max_gap),
        pick_dominant_contiguous_band(&hits[2], max_gap),
    ];
    (surf_y, bands)
}

#[allow(clippy::too_many_arguments)]
fn push_quad(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    colors: &mut Vec<[f32; 4]>,
    indices: &mut Vec<u32>,
    meta: &mut Vec<VertexKind>,
    v: [[f32; 3]; 4],
    n: [f32; 3],
    kind: VertexKind,
) {
    let base = positions.len() as u32;
    for p in v {
        positions.push(p);
        normals.push(n);
        colors.push([0.0, 0.0, 0.0, 0.0]);
        meta.push(kind);
    }
    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
}

struct Tomogram {
    mesh: Mesh,
    vertex_meta: Vec<VertexKind>,
    rim_edges: Vec<RimEdge>,
    hotspot: Option<HotspotSample>,
    secondary_hotspot: Option<HotspotSample>,
    grid: scope::Grid,
}

/// Builds the unified 3D X-Ray Tomography mesh for a Seismic Beacon:
/// 1. Smoked-glass surface X-ray aperture lens (`terrain_y + 0.35`, drawn FIRST),
/// 2. True 3D volumetric subterranean ore bodies ordered DEEP → MID → SHALLOW
///    (`18 Rich Deep Vein` → `19 Energy Seam` → `17 Ferrite`) sitting at their
///    actual underground `y_lo..y_hi` depths with outward-facing top & cliff faces,
/// 3. Exposed 3D top rim edges for crisp CAD/tomography holographic wireframes.
fn build_xray_tomography(
    ground: Ground<'_>,
    center_xz: [i32; 2],
    radius_cells: i32,
    clear_radius_f: f32,
    tier: u8,
) -> Tomogram {
    let size = ground.sim.size();
    let max_x = size[0] as i32 - 2;
    let max_z = size[2] as i32 - 2;
    let radius_f = radius_cells as f32;

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(6000);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(6000);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(6000);
    let mut indices: Vec<u32> = Vec::with_capacity(9000);
    let mut meta: Vec<VertexKind> = Vec::with_capacity(6000);
    let mut rim_edges: Vec<RimEdge> = Vec::with_capacity(512);

    // --- 1. Smoked-Glass Optical X-Ray Aperture Disc (drawn FIRST, clipped cleanly inside map bounds!) ---
    let ap_step = (radius_cells / APERTURE_HALF).max(16);
    let mut ap_dists = Vec::with_capacity(APERTURE_SIDE * APERTURE_SIDE);
    let mut ap_valid = Vec::with_capacity(APERTURE_SIDE * APERTURE_SIDE);
    for gz in -APERTURE_HALF..=APERTURE_HALF {
        for gx in -APERTURE_HALF..=APERTURE_HALF {
            let dx = gx * ap_step;
            let dz = gz * ap_step;
            let dist = ((dx * dx + dz * dz) as f32).sqrt();
            let raw_x = center_xz[0] + dx;
            let raw_z = center_xz[1] + dz;
            let inside = raw_x >= 12 && raw_z >= 12 && raw_x <= max_x - 10 && raw_z <= max_z - 10;
            let wx = raw_x.clamp(12, max_x - 10);
            let wz = raw_z.clamp(12, max_z - 10);
            let sy = ground.ceiling(wx, wz) as f32 + 0.35;
            positions.push([wx as f32, sy, wz as f32]);
            normals.push([0.0, 1.0, 0.0]);
            colors.push([0.0, 0.0, 0.0, 0.0]);
            meta.push(VertexKind::Aperture {
                dist,
                noise_hash: hash_2d(gx, gz, 11),
            });
            ap_dists.push(dist);
            ap_valid.push(inside);
        }
    }
    let ap_limit = radius_f + ap_step as f32 * 0.75;
    for rz in 0..(APERTURE_SIDE - 1) {
        for rx in 0..(APERTURE_SIDE - 1) {
            let i00 = rz * APERTURE_SIDE + rx;
            let i10 = i00 + 1;
            let i01 = i00 + APERTURE_SIDE;
            let i11 = i01 + 1;
            if ap_valid[i00]
                && ap_valid[i10]
                && ap_valid[i01]
                && ap_valid[i11]
                && ap_dists[i00] <= ap_limit
                && ap_dists[i10] <= ap_limit
                && ap_dists[i01] <= ap_limit
                && ap_dists[i11] <= ap_limit
            {
                indices.extend_from_slice(&[
                    i00 as u32, i01 as u32, i11 as u32,
                    i00 as u32, i11 as u32, i10 as u32,
                ]);
            }
        }
    }

    // --- 2. Scan 3D Subsurface Strata Grid (`18 Deep`, `19 Energy`, `17 Ferrite`) ---
    let (half, step) = if tier >= 2 {
        (T2_STRATA_HALF, T2_STRATA_STEP)
    } else {
        (T1_STRATA_HALF, T1_STRATA_STEP)
    };
    let side = (half * 2 + 1) as usize;
    let mut grid = scope::Grid::new(side, step);

    let mut best_primary: Option<(u64, HotspotSample)> = None;
    let mut best_by_mat: [Option<(u64, HotspotSample)>; 3] = [None, None, None];

    for gz in -half..=half {
        for gx in -half..=half {
            let dx = gx * step;
            let dz = gz * step;
            let dist = ((dx * dx + dz * dz) as f32).sqrt();
            let raw_x = center_xz[0] + dx;
            let raw_z = center_xz[1] + dz;
            let idx = (gz + half) as usize * side + (gx + half) as usize;
            if dist > radius_f - step as f32 * 0.35
                || raw_x < 16
                || raw_z < 16
                || raw_x > max_x - 14
                || raw_z > max_z - 14
                || ground.tall_structure(raw_x, raw_z)
            {
                continue;
            }
            let (surf_y, bands) = scan_column_bands(ground, raw_x, raw_z);
            grid.record(idx, dist, surf_y, bands);

            if dist <= clear_radius_f + 80.0 {
                for (li, &mat) in LAYER_MATS.iter().enumerate() {
                    let b = bands[li];
                    if b.count < COHERENT {
                        continue;
                    }
                    let tier_w: u64 = match mat {
                        MAT_ORE_RICH => 155,
                        MAT_ORE_ENERGY => 140,
                        _ => 100,
                    };
                    let score = u64::from(b.count) * tier_w;
                    let sample = HotspotSample {
                        xz: [raw_x, raw_z],
                        mat,
                        ore_vox: u32::from(b.count),
                        surface_y: surf_y,
                        ore_hi: b.y_hi,
                        ore_lo: b.y_lo,
                        depth_vox: (surf_y - b.y_hi).max(0),
                    };
                    if best_by_mat[li].is_none_or(|(s, _)| score > s) {
                        best_by_mat[li] = Some((score, sample));
                    }
                    if best_primary.is_none_or(|(s, _)| score > s) {
                        best_primary = Some((score, sample));
                    }
                }
            }
        }
    }

    let primary = best_primary.map(|(_, h)| h);
    let secondary = best_by_mat
        .into_iter()
        .flatten()
        .filter(|(_, h)| primary.is_none_or(|p| p.mat != h.mat))
        .max_by_key(|(s, _)| *s)
        .map(|(_, h)| h);

    // --- 3. Emit Edge-Lit Glassy 3D Subsurface Strata Slabs (DEEP 18 -> MID 19 -> SHALLOW 17) ---
    // Require `band.count >= 6` so only genuine coherent mineral seams render instead of trace noise.
    let half_cell = step as f32 * 0.49;
    for (li, &mat) in LAYER_MATS.iter().enumerate() {
        for rz in 0..side {
            for rx in 0..side {
                let idx = rz * side + rx;
                let Some(column) = grid.column(idx) else { continue };
                let dist = column.dist;
                let band = column.bands[li];
                if band.count < COHERENT {
                    continue;
                }
                let layers = grid.layers(column.surface, band);
                let gx = rx as i32 - half;
                let gz = rz as i32 - half;
                let wx = (center_xz[0] + gx * step) as f32;
                let wz = (center_xz[1] + gz * step) as f32;
                let x0 = wx - half_cell;
                let x1 = wx + half_cell;
                let z0 = wz - half_cell;
                let z1 = wz + half_cell;

                let noise_hash = stratum_noise(gx, gz, li);
                let atten = smoothstep(clear_radius_f, radius_f, dist);
                let wobble = (noise_hash - 0.5) * 10.0 * atten;
                let max_y = (column.surface as f32 - 1.5).max(6.0);
                let y_hi = (band.y_hi as f32 + wobble).min(max_y);
                let y_lo = (band.y_lo as f32 + wobble).min(y_hi - 4.0).max(2.0);
                let strength = (f32::from(band.count) / 18.0).clamp(0.24, 1.0);

                // Top face (+Y): glassy low-opacity X-ray cap so terrain, units & deeper seams read clearly.
                push_quad(
                    &mut positions,
                    &mut normals,
                    &mut colors,
                    &mut indices,
                    &mut meta,
                    [[x0, y_hi, z0], [x0, y_hi, z1], [x1, y_hi, z1], [x1, y_hi, z0]],
                    [0.0, 1.0, 0.0],
                    VertexKind::Stratum {
                        layers,
                        dist,
                        mat,
                        strength,
                        is_wall: false,
                        face_shade: 1.0,
                        noise_hash,
                    },
                );

                let neighbor_hi = |nx: isize, nz: isize| -> Option<f32> {
                    if nx < 0 || nz < 0 || nx >= side as isize || nz >= side as isize {
                        return None;
                    }
                    let ni = nz as usize * side + nx as usize;
                    let nb = grid.column(ni)?.bands[li];
                    (nb.count >= COHERENT).then_some(nb.y_hi as f32)
                };

                let wall_faces = [
                    (
                        0isize,
                        1isize,
                        [[x0, y_lo, z1], [x1, y_lo, z1], [x1, y_hi, z1], [x0, y_hi, z1]],
                        [0.0, 0.0, 1.0],
                        0.92_f32,
                        Vec3::new(x0, y_hi, z1),
                        Vec3::new(x1, y_hi, z1),
                    ),
                    (
                        0,
                        -1,
                        [[x1, y_lo, z0], [x0, y_lo, z0], [x0, y_hi, z0], [x1, y_hi, z0]],
                        [0.0, 0.0, -1.0],
                        0.72,
                        Vec3::new(x0, y_hi, z0),
                        Vec3::new(x1, y_hi, z0),
                    ),
                    (
                        1,
                        0,
                        [[x1, y_lo, z1], [x1, y_lo, z0], [x1, y_hi, z0], [x1, y_hi, z1]],
                        [1.0, 0.0, 0.0],
                        1.00,
                        Vec3::new(x1, y_hi, z0),
                        Vec3::new(x1, y_hi, z1),
                    ),
                    (
                        -1,
                        0,
                        [[x0, y_lo, z0], [x0, y_lo, z1], [x0, y_hi, z1], [x0, y_hi, z0]],
                        [-1.0, 0.0, 0.0],
                        0.78,
                        Vec3::new(x0, y_hi, z0),
                        Vec3::new(x0, y_hi, z1),
                    ),
                ];

                for (ox, oz, quad_v, nrm, shade, ea, eb) in wall_faces {
                    let nb_hi = neighbor_hi(rx as isize + ox, rz as isize + oz);
                    let exposed = nb_hi.is_none_or(|nh| y_hi > nh + 3.0);
                    if exposed {
                        let drop_lo = nb_hi.map_or(y_lo, |nh| nh.max(y_lo));
                        let mut qv = quad_v;
                        qv[0][1] = drop_lo;
                        qv[1][1] = drop_lo;
                        push_quad(
                            &mut positions,
                            &mut normals,
                            &mut colors,
                            &mut indices,
                            &mut meta,
                            qv,
                            nrm,
                            VertexKind::Stratum {
                                layers,
                                dist,
                                mat,
                                strength,
                                is_wall: true,
                                face_shade: shade,
                                noise_hash,
                            },
                        );
                        if rim_edges.len() < 900 {
                            rim_edges.push(RimEdge {
                                layers,
                                a: ea,
                                b: eb,
                                dist,
                                mat,
                                noise_hash,
                            });
                            // Also add crisp vertical 3D thickness edge on deep exposed seam flanks (`>= 8` vox).
                            if y_hi - drop_lo >= 8.0 && rim_edges.len() < 900 {
                                rim_edges.push(RimEdge {
                                    layers,
                                    a: ea,
                                    b: Vec3::new(ea.x, drop_lo, ea.z),
                                    dist,
                                    mat,
                                    noise_hash,
                                });
                            }
                        }
                    }
                }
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
    Tomogram { mesh, vertex_meta: meta, rim_edges, hotspot: primary, secondary_hotspot: secondary, grid }
}

#[allow(clippy::too_many_arguments)]
fn compute_vertex_rgba(
    kind: VertexKind,
    radius_f: f32,
    clear_radius_f: f32,
    wave_r: f32,
    reveal_r: f32,
    flicker_bucket: u32,
    static_mode: bool,
) -> [f32; 4] {
    match kind {
        VertexKind::Aperture { dist, noise_hash } => {
            let edge = 1.0 - smoothstep(radius_f - 48.0, radius_f, dist);
            if edge <= 0.001 {
                return [0.0, 0.0, 0.0, 0.0];
            }
            let revealed = if static_mode {
                1.0
            } else {
                1.0 - smoothstep(reveal_r - 20.0, reveal_r + 12.0, dist)
            };
            let atten = smoothstep(clear_radius_f, radius_f, dist);
            // Subtle cool dark optical glass window (`alpha <= 0.18`) keeping Crawlers & terrain sharp.
            let mut r = 0.008;
            let mut g = 0.024;
            let mut b = 0.038;
            let mut a = 0.18 * revealed * (1.0 - atten * 0.65);

            // Peripheral interference grain in `clear_radius .. radius`.
            if atten > 0.05 {
                let grain = hash_2d(
                    (noise_hash * 4096.0) as i32,
                    flicker_bucket as i32,
                    71,
                );
                if grain > 0.72 {
                    let st = (grain - 0.72) * 2.2 * atten * revealed;
                    r += 0.24 * st;
                    g += 0.58 * st;
                    b += 0.68 * st;
                    a = (a + 0.10 * st).min(0.32);
                }
            }

            // Crisp cyan-white leading seismic shockwave crest.
            if !static_mode && wave_r > 2.0 && wave_r <= radius_f + 36.0 {
                let wave_fade = 1.0 - smoothstep(radius_f - 36.0, radius_f + 32.0, wave_r);
                let d_behind = wave_r - dist;
                let crest = (1.0 - smoothstep(0.0, 12.0, d_behind.abs())) * wave_fade;
                let wake = if d_behind >= 0.0 && d_behind <= 44.0 {
                    let t = 1.0 - d_behind / 44.0;
                    t * t * wave_fade
                } else {
                    0.0
                };
                if crest > 0.01 || wake > 0.01 {
                    let w = (crest * 0.30 + wake * 0.09).clamp(0.0, 0.34);
                    r = r + (0.48 - r) * crest + 0.14 * wake;
                    g = g + (0.94 - g) * crest + 0.44 * wake;
                    b = b + (1.00 - b) * crest + 0.52 * wake;
                    a = a.max(w);
                }
            }
            [r, g, b, (a * edge).clamp(0.0, 0.34)]
        }
        VertexKind::Stratum {
            layers: _,
            dist,
            mat,
            strength,
            is_wall,
            face_shade,
            noise_hash,
        } => {
            let edge = 1.0 - smoothstep(radius_f - 32.0, radius_f, dist);
            if edge <= 0.001 {
                return [0.0, 0.0, 0.0, 0.0];
            }
            let revealed = if static_mode {
                1.0
            } else {
                1.0 - smoothstep(reveal_r - 18.0, reveal_r + 10.0, dist)
            };
            if revealed <= 0.001 {
                return [0.0, 0.0, 0.0, 0.0];
            }

            let atten = smoothstep(clear_radius_f, radius_f, dist);
            // Signal dropout & static fragmentation near the outer fringe (`r_clear .. r_max`).
            let dropout_vis = if atten > 0.02 {
                let jitter = if static_mode {
                    noise_hash
                } else {
                    hash_2d((noise_hash * 8192.0) as i32, flicker_bucket as i32, 131)
                };
                if dropped_signal(atten, jitter) {
                    0.06 * (1.0 - atten)
                } else {
                    1.0 - atten * 0.45
                }
            } else {
                1.0
            };

            let [sr, sg, sb] = stratum_rgb(mat);
            let static_mix = atten * 0.65;
            let mut r = (sr + (0.42 - sr) * static_mix) * face_shade;
            let mut g = (sg + (0.72 - sg) * static_mix) * face_shade;
            let mut b = (sb + (0.82 - sb) * static_mix) * face_shade;
            // Edge-lit holographic X-ray glass: crystal-clear low-alpha top caps (`0.09..0.18`),
            // luminous 3x brighter vertical cliff walls (`0.32..0.52`) so 3D depth & terrain both shine!
            let base_alpha = if is_wall {
                0.32 + 0.22 * strength
            } else {
                0.08 + 0.11 * strength
            };
            let mut a = base_alpha * revealed * dropout_vis;

            if !static_mode && wave_r > 2.0 && wave_r <= radius_f + 30.0 {
                let wave_fade = 1.0 - smoothstep(radius_f - 30.0, radius_f + 26.0, wave_r);
                let d_behind = wave_r - dist;
                let crest = (1.0 - smoothstep(0.0, 16.0, d_behind.abs())) * wave_fade;
                if crest > 0.01 {
                    r = (r + 0.30 * crest).min(1.0);
                    g = (g + 0.34 * crest).min(1.0);
                    b = (b + 0.36 * crest).min(1.0);
                    a += (if is_wall { 0.22 } else { 0.14 }) * crest * dropout_vis;
                }
            }

            [r, g, b, (a * edge).clamp(0.0, 0.62)]
        }
    }
}

fn despawn_beacon_entities(commands: &mut Commands, beacon: &GeoBeacon) {
    commands.entity(beacon.rig_root).despawn();
    commands.entity(beacon.field_entity).despawn();
}

/// Deploys a new 3D Seismic Geo-Beacon (`Сейсмомаяк Т1`) at `xz`.
#[allow(clippy::too_many_arguments)]
fn deploy_beacon(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    art: &BeaconArt,
    state: &mut GeoScanState,
    sim: &BlastRange,
    xz: [i32; 2],
    initial_tier: u8,
    initial_wave_r: Option<f32>,
) -> u16 {
    let size = sim.size();
    let cx = xz[0].clamp(48, size[0] as i32 - 48);
    let cz = xz[1].clamp(48, size[2] as i32 - 48);
    let cy = sim_core::blast::motion::floor(&sim.world, cx, cz);

    while state.beacons.len() >= MAX_BEACONS {
        let old = state.beacons.remove(0);
        despawn_beacon_entities(commands, &old);
        if state.selected_beacon == Some(old.id) {
            state.selected_beacon = None;
        }
    }

    let id = state.next_id;
    state.next_id = state.next_id.wrapping_add(1);

    let tier = initial_tier.clamp(1, 2);
    let radius_cells = if tier >= 2 { T2_RADIUS_CELLS } else { T1_RADIUS_CELLS };
    let clear_radius_f = if tier >= 2 { T2_CLEAR_RADIUS_F } else { T1_CLEAR_RADIUS_F };
    let survey = sim.survey_geology_disc([cx, cz], radius_cells, 3);
    let domain = Domain::new(sim, [cx, cz], radius_cells);
    let Tomogram { mesh, vertex_meta, rim_edges, hotspot, secondary_hotspot, grid } =
        build_xray_tomography(domain.ground(sim), [cx, cz], radius_cells, clear_radius_f, tier);
    let field_mesh = meshes.add(mesh);

    let ring_mat = materials.add(StandardMaterial {
        base_color: theme::CYAN,
        emissive: LinearRgba::new(0.42, 3.2, 3.8, 1.0),
        unlit: false,
        perceptual_roughness: 0.20,
        ..default()
    });

    // Spawn heroic 3D PBR Seismic Beacon rig (`5.4 m` spire) on RenderLayers::layer(0) (lit + shadowed!).
    let mut collar_entity = Entity::PLACEHOLDER;
    let mut t2_halo_entity = Entity::PLACEHOLDER;
    let start_y = if initial_wave_r.is_some() {
        cy as f32
    } else {
        cy as f32 + 34.0
    };
    let rig_root = commands
        .spawn((
            GeoBeaconRig,
            Transform::from_xyz(cx as f32, start_y, cz as f32),
            Visibility::Visible,
        ))
        .with_children(|root| {
            root.spawn((
                Mesh3d(art.foot_mesh.clone()),
                MeshMaterial3d(art.dark_steel.clone()),
                Transform::from_xyz(0.0, 1.7, 0.0),
            ));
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
            root.spawn((
                Mesh3d(art.mast_mesh.clone()),
                MeshMaterial3d(art.mid_steel.clone()),
                Transform::from_xyz(0.0, 16.5, 0.0),
            ));
            collar_entity = root
                .spawn((
                    GeoBeaconCollar,
                    Mesh3d(art.collar_mesh.clone()),
                    MeshMaterial3d(art.hazard_amber.clone()),
                    Transform::from_xyz(0.0, 18.8, 0.0),
                ))
                .id();
            root.spawn((
                Mesh3d(art.ring_mesh.clone()),
                MeshMaterial3d(ring_mat.clone()),
                Transform::from_xyz(0.0, 28.0, 0.0),
            ));
            t2_halo_entity = root
                .spawn((
                    GeoBeaconT2Halo,
                    Mesh3d(art.t2_halo_mesh.clone()),
                    MeshMaterial3d(ring_mat.clone()),
                    Transform::from_xyz(0.0, 38.0, 0.0),
                    if tier >= 2 {
                        Visibility::Visible
                    } else {
                        Visibility::Hidden
                    },
                ))
                .id();
            root.spawn((
                Mesh3d(art.cap_mesh.clone()),
                MeshMaterial3d(art.dark_steel.clone()),
                Transform::from_xyz(0.0, 32.8, 0.0),
            ));
            root.spawn((
                Mesh3d(art.whip_mesh.clone()),
                MeshMaterial3d(art.mid_steel.clone()),
                Transform::from_xyz(0.0, 43.0, 0.0),
            ));
            root.spawn((
                Mesh3d(art.strobe_mesh.clone()),
                MeshMaterial3d(ring_mat.clone()),
                Transform::from_xyz(0.0, 53.5, 0.0),
            ));
        })
        .id();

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
    let reveal_r = if initial_wave_r.is_some() {
        radius_cells as f32 + 24.0
    } else {
        0.0
    };
    let age_s = if initial_wave_r.is_some() { 2.4 } else { 0.0 };

    state.beacons.push(GeoBeacon {
        id,
        pos: [cx, cy, cz],
        tier,
        calibrating_s: 0.0,
        radius_cells,
        clear_radius_f,
        age_s,
        lifetime_s: if tier >= 2 {
            T1_LIFETIME_S + T2_BONUS_LIFETIME_S
        } else {
            T1_LIFETIME_S
        },
        wave_r,
        reveal_r,
        pulse_clock_s: age_s,
        survey,
        hotspot,
        secondary_hotspot,
        scope: scope::Probe::new(grid),
        vertex_meta,
        rim_edges,
        domain,
        next_scan_s: 0.0,
        last_pulse: None,
        field_mesh,
        field_entity,
        rig_root,
        collar_entity,
        t2_halo_entity,
        ring_mat,
    });
    state.selected_beacon = Some(id);
    state.cooldown_s = BEACON_COOLDOWN_S;
    id
}

/// Click-test in XZ against deployed allied Seismic Beacons (`r <= 28` cells).
pub fn pick_beacon_xz(state: &GeoScanState, xz: [i32; 2]) -> Option<u16> {
    state
        .beacons
        .iter()
        .filter_map(|b| {
            let dx = i64::from(b.pos[0] - xz[0]);
            let dz = i64::from(b.pos[2] - xz[1]);
            let d2 = dx * dx + dz * dz;
            (d2 <= 28 * 28).then_some((d2, b.id))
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

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_beacons_and_meshes(
    mut commands: Commands,
    mut geo: ResMut<GeoScanState>,
    mut mining: ResMut<mining_regions::ToolState>,
    scene: Res<Scene>,
    (lab, menu, pilot, motion, time): (
        Option<Res<laboratory::Laboratory>>,
        Option<Res<frontend::Menu>>,
        Option<Res<pilot::Pilot>>,
        Option<Res<ui_motion::Settings>>,
        Option<Res<Time>>,
    ),
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut art_slot: Local<Option<BeaconArt>>,
    mut rig_q: Query<&mut Transform, (With<GeoBeaconRig>, Without<GeoBeaconCollar>, Without<GeoBeaconT2Halo>)>,
    mut collar_q: Query<&mut Transform, (With<GeoBeaconCollar>, Without<GeoBeaconRig>, Without<GeoBeaconT2Halo>)>,
    mut halo_q: Query<(&mut Visibility, &mut Transform), (With<GeoBeaconT2Halo>, Without<GeoBeaconRig>, Without<GeoBeaconCollar>)>,
    mut vis_q: Query<&mut Visibility, (Or<(With<GeoBeaconRig>, With<GeoScanField>)>, Without<GeoBeaconT2Halo>)>,
) {
    let art = BeaconArt::get_or_init(&mut art_slot, &mut meshes, &mut materials);
    let in_battle = !lab.as_ref().is_some_and(|l| l.active())
        && !menu.as_ref().is_some_and(|m| m.shown())
        && !pilot.as_ref().is_some_and(|p| p.active())
        && scene.sim.battle_mode();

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
            1,
            None,
        );
    }

    // Optional deterministic showcase bootstrap (`--geo-beacon-demo` / `--geo-beacon-demo-t2`).
    if geo.demo_mode > 0 && !geo.demo_spawned && in_battle {
        geo.demo_spawned = true;
        let tgt = scene.sim.target();
        let anchor = scene
            .sim
            .mining_regions()
            .first()
            .map_or([tgt[0], tgt[2]], |r| [r.min[0] + 150, r.min[1] + 155]);
        let tier = if geo.demo_mode >= 2 { 2 } else { 1 };
        let demo_wave = if tier >= 2 { 520.0 } else { 370.0 };
        deploy_beacon(
            &mut commands,
            &mut meshes,
            &mut materials,
            art,
            &mut geo,
            &scene.sim,
            anchor,
            tier,
            Some(demo_wave),
        );
        mining.selected_region = None;
        mining.cancel_tool();
        let slice = geo.demo_slice;
        if let Some(b) = geo.beacons.last_mut() {
            b.scope.slice = slice;
        }
    }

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

    let demo_active = geo.demo_active();
    let dt = if scene.paused || demo_active {
        0.0
    } else {
        time.as_ref().map_or(0.0, |t| t.delta_secs().min(0.1))
    };
    let static_mode = motion.as_ref().is_some_and(|m| m.percent == 0);
    if geo.cooldown_s > 0.0 {
        geo.cooldown_s = (geo.cooldown_s - dt).max(0.0);
    }

    let mut expired = Vec::new();
    let inspecting = geo.selected_beacon.filter(|_| !geo.placing_beacon && !mining.active_tool);
    for b in &mut geo.beacons {
        b.age_s += dt;
        if b.age_s >= b.lifetime_s {
            expired.push(b.id);
            continue;
        }

        // Handle Tier 2 calibration completion: expand radius 64m -> 84m, rebuild 3D tomography, extend lifetime.
        let xz = [b.pos[0], b.pos[2]];
        let mut needs_rebuild = false;
        if b.calibrating_s > 0.0 {
            b.calibrating_s = (b.calibrating_s - dt).max(0.0);
            if b.calibrating_s <= 0.0 {
                b.tier = 2;
                b.radius_cells = T2_RADIUS_CELLS;
                b.clear_radius_f = T2_CLEAR_RADIUS_F;
                b.lifetime_s += T2_BONUS_LIFETIME_S;
                b.pulse_clock_s = 0.0;
                b.wave_r = 0.0;
                b.domain = Domain::new(&scene.sim, xz, b.radius_cells);
                needs_rebuild = true;
            }
        }

        // Coalesce local excavation ticks, but refresh immediately on pause
        // or calibration. Keep the last epoch until checked.
        let due = domain::scan_due(&mut b.next_scan_s, b.age_s, needs_rebuild || dt == 0.0);
        if needs_rebuild || (due && b.domain.refresh(&scene.sim, xz, b.radius_cells)) {
            b.last_pulse = None;
            b.survey = scene.sim.survey_geology_disc(xz, b.radius_cells, 3);
            let scan = build_xray_tomography(
                b.domain.ground(&scene.sim),
                xz,
                b.radius_cells,
                b.clear_radius_f,
                b.tier,
            );
            b.vertex_meta = scan.vertex_meta;
            b.rim_edges = scan.rim_edges;
            b.hotspot = scan.hotspot;
            b.secondary_hotspot = scan.secondary_hotspot;
            b.scope.replace_grid(scan.grid);
            b.pos[1] = sim_core::blast::motion::floor(&scene.sim.world, b.pos[0], b.pos[2]);
            if let Some(mut mesh) = meshes.get_mut(&b.field_mesh) {
                *mesh = scan.mesh;
            }
        }

        let rad_f = b.radius_f();
        if static_mode {
            b.reveal_r = rad_f + 24.0;
            b.wave_r = 0.0;
        } else if !demo_active {
            b.pulse_clock_s += dt;
            if b.age_s <= INITIAL_SWEEP_S {
                let t = (b.age_s / INITIAL_SWEEP_S).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t) * (1.0 - t);
                b.wave_r = eased * (rad_f + 32.0);
                b.reveal_r = b.reveal_r.max(b.wave_r);
            } else {
                b.reveal_r = rad_f + 32.0;
                let phase = b.pulse_clock_s % PULSE_INTERVAL_S;
                if phase <= PULSE_SWEEP_S {
                    let t = (phase / PULSE_SWEEP_S).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - t) * (1.0 - t);
                    b.wave_r = eased * (rad_f + 32.0);
                } else {
                    b.wave_r = 0.0;
                }
            }
        }

        if let Ok(mut tf) = rig_q.get_mut(b.rig_root) {
            let drop_t = (b.age_s / EMBED_DROP_S).clamp(0.0, 1.0);
            let drop_y = (1.0 - drop_t * drop_t) * 34.0;
            tf.translation = Vec3::new(b.pos[0] as f32, b.pos[1] as f32 + drop_y, b.pos[2] as f32);
        }

        let pulse_kick = if !static_mode && b.wave_r > 0.0 && b.wave_r < 140.0 {
            1.0 - b.wave_r / 140.0
        } else if b.is_calibrating() {
            0.6 + 0.4 * (b.age_s * 12.0).sin()
        } else {
            0.0
        };
        if let Ok(mut ctf) = collar_q.get_mut(b.collar_entity) {
            ctf.translation.y = 18.8 - pulse_kick * 5.2;
        }
        if let Ok((mut hvis, mut htf)) = halo_q.get_mut(b.t2_halo_entity) {
            let show_t2 = b.is_calibrated_t2() || b.is_calibrating();
            let want = if show_t2 {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
            if *hvis != want {
                *hvis = want;
            }
            if show_t2 {
                htf.rotation = Quat::from_rotation_y(b.age_s * 1.4)
                    * Quat::from_rotation_x(0.24 * (b.age_s * 2.0).sin());
            }
        }
        let glow = 1.0 + pulse_kick * 1.5;
        let emissive = if b.is_calibrating() {
            LinearRgba::new(2.6 * glow, 1.55 * glow, 0.32 * glow, 1.0)
        } else {
            LinearRgba::new(0.42 * glow, 3.2 * glow, 3.8 * glow, 1.0)
        };
        if materials.get(&b.ring_mat).is_some_and(|m| m.emissive != emissive) {
            if let Some(mut rmat) = materials.get_mut(&b.ring_mat) {
                rmat.emissive = emissive;
            }
        }

        // Quantized 6 Hz flicker bucket for authentic peripheral radar-static interference.
        let flicker_bucket = if static_mode || demo_active {
            3u32
        } else {
            (b.age_s * 6.0) as u32
        };
        let pulse = Pulse {
            slice: if inspecting == Some(b.id) { b.scope.slice } else { Slice::All },
            wave: b.wave_r, reveal: b.reveal_r, flicker: flicker_bucket, still: static_mode,
        };
        if b.last_pulse == Some(pulse) {
            continue;
        }
        if let Some(mut mesh) = meshes.get_mut(&b.field_mesh) {
            if let Some(VertexAttributeValues::Float32x4(cols)) =
                mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
            {
                b.last_pulse = Some(pulse);
                for (dst, &kind) in cols.iter_mut().zip(&b.vertex_meta) {
                    if matches!(kind, VertexKind::Stratum { layers, .. } if !pulse.slice.includes(layers)) {
                        *dst = [0.0; 4];
                        continue;
                    }
                    *dst = compute_vertex_rgba(
                        kind,
                        rad_f,
                        b.clear_radius_f,
                        b.wave_r,
                        b.reveal_r,
                        flicker_bucket,
                        static_mode,
                    );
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
    ground: Ground<'_>,
    cx: f32,
    cz: f32,
    radius: f32,
    segments: usize,
    y_bias: f32,
    color: Color,
) {
    let segs = segments.max(16);
    let mut prev: Option<Vec3> = None;
    for i in 0..=segs {
        let ang = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let x = cx + ang.cos() * radius;
        let z = cz + ang.sin() * radius;
        if !in_map_bounds(ground.sim, x, z) {
            prev = None;
            continue;
        }
        let y = ground.ceiling(x.round() as i32, z.round() as i32) as f32
            + 0.55
            + y_bias;
        let p = Vec3::new(x, y, z);
        if let Some(a) = prev {
            giz.line(a, p, color);
        }
        prev = Some(p);
    }
}

fn draw_dashed_terrain_circle(
    giz: &mut Gizmos,
    ground: Ground<'_>,
    cx: f32,
    cz: f32,
    radius: f32,
    segments: usize,
    y_bias: f32,
    color: Color,
) {
    let segs = segments.max(24);
    for i in (0..segs).step_by(2) {
        let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
        let x0 = cx + a0.cos() * radius;
        let z0 = cz + a0.sin() * radius;
        let x1 = cx + a1.cos() * radius;
        let z1 = cz + a1.sin() * radius;
        if !in_map_bounds(ground.sim, x0, z0) || !in_map_bounds(ground.sim, x1, z1) {
            continue;
        }
        let y0 = ground.ceiling(x0.round() as i32, z0.round() as i32) as f32
            + 0.55
            + y_bias;
        let y1 = ground.ceiling(x1.round() as i32, z1.round() as i32) as f32
            + 0.55
            + y_bias;
        giz.line(Vec3::new(x0, y0, z0), Vec3::new(x1, y1, z1), color);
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

fn draw_depth_caliper(giz: &mut Gizmos, hot: HotspotSample, primary: bool) {
    let col = stratum_color(hot.mat);
    let x = hot.xz[0] as f32;
    let z = hot.xz[1] as f32;
    let surf = Vec3::new(x, hot.surface_y as f32 + 0.65, z);
    let top = Vec3::new(x, hot.ore_hi as f32, z);
    let bot = Vec3::new(x, hot.ore_lo as f32, z);

    // Surface anchor diamond reticle + slender telemetry stem above surface.
    if primary {
        draw_diamond(giz, surf, 8.2, Color::WHITE.with_alpha(0.92));
        draw_diamond(giz, surf + Vec3::Y * 0.15, 4.6, col);
        giz.line(surf, surf + Vec3::Y * 14.0, col.with_alpha(0.85));
        giz.line(
            surf + Vec3::new(-3.6, 14.0, 0.0),
            surf + Vec3::new(3.6, 14.0, 0.0),
            Color::WHITE.with_alpha(0.88),
        );
        giz.line(
            surf + Vec3::new(0.0, 14.0, -3.6),
            surf + Vec3::new(0.0, 14.0, 3.6),
            Color::WHITE.with_alpha(0.88),
        );
    } else {
        draw_diamond(giz, surf, 5.4, col.with_alpha(0.88));
    }

    // Vertical X-ray depth caliper plunging straight down into the earth to `[ore_hi..ore_lo]`.
    giz.line(surf, top, Color::WHITE.with_alpha(0.55));
    giz.line(top, bot, col.with_alpha(0.95));
    let arm = if primary { 4.2 } else { 3.0 };
    for pt in [top, bot] {
        giz.line(pt + Vec3::new(-arm, 0.0, 0.0), pt + Vec3::new(arm, 0.0, 0.0), col);
        giz.line(pt + Vec3::new(0.0, 0.0, -arm), pt + Vec3::new(0.0, 0.0, arm), col);
    }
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
    let demo_active = geo.demo_active();

    for b in &geo.beacons {
        let ground = b.domain.ground(&scene.sim);
        let is_sel = geo.selected_beacon == Some(b.id);
        let inspecting = is_sel && !geo.placing_beacon;
        let slice = if inspecting { b.scope.slice } else { Slice::All };
        let cx = b.pos[0] as f32;
        let cz = b.pos[2] as f32;
        let rad_f = b.radius_f();
        let clear_f = b.clear_radius_f;
        let reveal_limit = if static_mode {
            rad_f
        } else {
            b.reveal_r.min(rad_f)
        };
        let flicker_bucket = if static_mode || demo_active {
            3u32
        } else {
            (b.age_s * 6.0) as u32
        };

        // 1. Crisp inner high-accuracy core ring (`clear_radius`) + broken/noisy outer fringe perimeter (`radius`).
        let core_c = theme::CYAN.with_alpha(if is_sel { 0.62 } else { 0.34 });
        draw_dashed_terrain_circle(&mut giz, ground, cx, cz, clear_f, 72, 0.25, core_c);
        let outer_c = theme::CYAN.with_alpha(if is_sel { 0.44 } else { 0.24 });
        for seg in 0..96usize {
            let h = hash_2d(seg as i32, flicker_bucket as i32, 521);
            if seg % 3 == 2 || h < 0.22 {
                continue;
            }
            let a0 = (seg as f32 / 96.0) * std::f32::consts::TAU;
            let a1 = ((seg + 1) as f32 / 96.0) * std::f32::consts::TAU;
            let x0 = cx + a0.cos() * rad_f;
            let z0 = cz + a0.sin() * rad_f;
            let x1 = cx + a1.cos() * rad_f;
            let z1 = cz + a1.sin() * rad_f;
            if !in_map_bounds(&scene.sim, x0, z0) || !in_map_bounds(&scene.sim, x1, z1) {
                continue;
            }
            let y0 = ground.ceiling(x0.round() as i32, z0.round() as i32) as f32 + 0.80;
            let y1 = ground.ceiling(x1.round() as i32, z1.round() as i32) as f32 + 0.80;
            let c = if h > 0.86 && is_sel {
                Color::WHITE.with_alpha(0.55)
            } else {
                outer_c
            };
            giz.line(Vec3::new(x0, y0, z0), Vec3::new(x1, y1, z1), c);
        }

        // 12 compass azimuth ticks + 4 bold cardinal brackets on outer ring (clipped to map).
        for k in 0..12 {
            let ang = k as f32 * (std::f32::consts::TAU / 12.0);
            let dir = Vec2::new(ang.cos(), ang.sin());
            let cardinal = k % 3 == 0;
            let len = if cardinal { 26.0 } else { 12.0 };
            let r0 = rad_f - len;
            let p0x = cx + dir.x * r0;
            let p0z = cz + dir.y * r0;
            let p1x = cx + dir.x * rad_f;
            let p1z = cz + dir.y * rad_f;
            if !in_map_bounds(&scene.sim, p0x, p0z) || !in_map_bounds(&scene.sim, p1x, p1z) {
                continue;
            }
            let tick_c = if cardinal && is_sel {
                Color::WHITE.with_alpha(0.82)
            } else {
                outer_c
            };
            giz.line(
                Vec3::new(p0x, ground.ceiling(p0x as i32, p0z as i32) as f32 + 0.85, p0z),
                Vec3::new(p1x, ground.ceiling(p1x as i32, p1z as i32) as f32 + 0.85, p1z),
                tick_c,
            );
        }

        // Ground optical collar & slender vertical telemetry beam on the 3D Seismic Beacon.
        let bc_y = terrain_y(&scene.sim, b.pos[0], b.pos[2]) + 0.25;
        let bc_base = Vec3::new(cx, bc_y, cz);
        draw_terrain_circle(
            &mut giz,
            ground,
            cx,
            cz,
            14.0,
            24,
            0.25,
            theme::AMBER.with_alpha(if is_sel { 0.88 } else { 0.55 }),
        );
        giz.line(
            bc_base + Vec3::Y * 54.0,
            bc_base + Vec3::Y * 78.0,
            theme::CYAN.with_alpha(if is_sel { 0.58 } else { 0.30 }),
        );

        // 2. Crisp 3D X-Ray Wireframe Contours tracing exposed top edges of underground ore bodies!
        for e in &b.rim_edges {
            if e.dist > reveal_limit || !slice.includes(e.layers) {
                continue;
            }
            let atten = smoothstep(clear_f, rad_f, e.dist);
            if atten > 0.05 {
                let drop = hash_2d((e.noise_hash * 8192.0) as i32, flicker_bucket as i32, 199);
                if drop < atten * 0.84 {
                    continue;
                }
            }
            let alpha = (0.72 * (1.0 - atten * 0.65)) * if is_sel { 1.0 } else { 0.70 };
            let col = stratum_color(e.mat).with_alpha(alpha);
            giz.line(e.a, e.b, col);
        }

        // 3. Peripheral Signal-Attenuation Static Glitches in the outer fringe (`clear_f .. rad_f`).
        if !static_mode && reveal_limit > clear_f + 20.0 {
            let band_w = (rad_f - clear_f).max(40.0);
            for k in 0..56 {
                let h0 = hash_2d(k, flicker_bucket as i32, 241);
                let h1 = hash_2d(k, flicker_bucket as i32, 317);
                let h2 = hash_2d(k, flicker_bucket as i32, 409);
                let r = clear_f + (0.08 + 0.88 * h0) * band_w;
                if r > reveal_limit {
                    continue;
                }
                let ang = h1 * std::f32::consts::TAU;
                let dir = Vec2::new(ang.cos(), ang.sin());
                let tang = Vec2::new(-dir.y, dir.x);
                let span = 12.0 + h2 * 26.0;
                let px = cx + dir.x * r;
                let pz = cz + dir.y * r;
                let ax = px - tang.x * span * 0.5;
                let az = pz - tang.y * span * 0.5;
                let bx = px + tang.x * span * 0.5;
                let bz = pz + tang.y * span * 0.5;
                if !in_map_bounds(&scene.sim, ax, az) || !in_map_bounds(&scene.sim, bx, bz) {
                    continue;
                }
                let py_a = ground.ceiling(ax as i32, az as i32) as f32 + 0.90;
                let py_b = ground.ceiling(bx as i32, bz as i32) as f32 + 0.90;
                let atten = ((r - clear_f) / band_w).clamp(0.0, 1.0);
                let static_c = if h2 > 0.78 {
                    Color::WHITE.with_alpha(0.38 * atten)
                } else {
                    theme::CYAN.with_alpha(0.42 * atten)
                };
                giz.line(Vec3::new(ax, py_a, az), Vec3::new(bx, py_b, bz), static_c);
                // Occasional tiny signal-loss cross ticks in the fringe.
                if k % 4 == 0 {
                    let mid = Vec3::new(px, terrain_y(&scene.sim, px as i32, pz as i32) + 0.4, pz);
                    giz.line(
                        mid - Vec3::new(dir.x * 4.5, 0.0, dir.y * 4.5),
                        mid + Vec3::new(dir.x * 4.5, 0.0, dir.y * 4.5),
                        theme::CYAN.with_alpha(0.32 * atten),
                    );
                }
            }
        }

        // 4. Sweeping Acoustic Wavefront (crisp white leading ring + harmonic cyan echo + polar sweep arcs).
        if !static_mode && b.wave_r > 8.0 && b.wave_r <= rad_f + 26.0 {
            let wave_fade = 1.0 - smoothstep(rad_f - 36.0, rad_f + 24.0, b.wave_r);
            let r_main = b.wave_r.min(rad_f);
            draw_terrain_circle(
                &mut giz,
                ground,
                cx,
                cz,
                r_main,
                84,
                0.45,
                Color::WHITE.with_alpha(0.90 * wave_fade),
            );
            if r_main > 18.0 {
                draw_terrain_circle(
                    &mut giz,
                    ground,
                    cx,
                    cz,
                    r_main - 14.0,
                    72,
                    0.35,
                    theme::CYAN.with_alpha(0.58 * wave_fade),
                );
            }
            if r_main > 42.0 {
                draw_dashed_terrain_circle(
                    &mut giz,
                    ground,
                    cx,
                    cz,
                    r_main - 36.0,
                    64,
                    0.28,
                    theme::CYAN.with_alpha(0.30 * wave_fade),
                );
            }
            for k in 0..24 {
                let ang = k as f32 * (std::f32::consts::TAU / 24.0);
                let dir = Vec2::new(ang.cos(), ang.sin());
                let r0 = (r_main - if k % 2 == 0 { 36.0 } else { 12.0 }).max(16.0);
                let r1 = (r_main + 4.0).min(rad_f);
                let p0x = cx + dir.x * r0;
                let p0z = cz + dir.y * r0;
                let p1x = cx + dir.x * r1;
                let p1z = cz + dir.y * r1;
                if !in_map_bounds(&scene.sim, p0x, p0z) || !in_map_bounds(&scene.sim, p1x, p1z) {
                    continue;
                }
                giz.line(
                    Vec3::new(p0x, ground.ceiling(p0x as i32, p0z as i32) as f32 + 0.95, p0z),
                    Vec3::new(p1x, ground.ceiling(p1x as i32, p1z as i32) as f32 + 0.95, p1z),
                    theme::CYAN.with_alpha((if k % 2 == 0 { 0.36 } else { 0.68 }) * wave_fade),
                );
            }
        }

        // 5. Sleek 3D Vertical Depth Calipers strictly on the #1 primary & optional #2 secondary seam peaks.
        if inspecting {
            scope::draw_cursor(&mut giz, b);
        }
        if let Some(hot) = b.hotspot.filter(|h| b.scope.contains(slice, *h)) {
            let hd = (((hot.xz[0] - b.pos[0]).pow(2) + (hot.xz[1] - b.pos[2]).pow(2)) as f32).sqrt();
            if hd <= reveal_limit {
                draw_depth_caliper(&mut giz, hot, true);
            }
        }
        if let Some(sec) = b.secondary_hotspot.filter(|h| b.scope.contains(slice, *h)) {
            let sd = (((sec.xz[0] - b.pos[0]).pow(2) + (sec.xz[1] - b.pos[2]).pow(2)) as f32).sqrt();
            if sd <= reveal_limit {
                draw_depth_caliper(&mut giz, sec, false);
            }
        }
    }

    // Placement targeting reticle (`R = 64 m` outer + `40 m` clear core preview) while `[H]` is armed.
    if geo.placing_beacon {
        if let Some([hx, hz]) = geo.hover_xz {
            let ready = geo.can_deploy();
            let ring_c = if ready {
                theme::CYAN.with_alpha(0.75)
            } else {
                theme::AMBER.with_alpha(0.70)
            };
            let preview = domain::Foundations::new(&scene.sim, [hx, hz], T1_RADIUS_CELLS);
            let ground = preview.ground(&scene.sim);
            let cx = hx as f32;
            let cz = hz as f32;
            draw_dashed_terrain_circle(
                &mut giz,
                ground,
                cx,
                cz,
                T1_RADIUS_CELLS as f32,
                84,
                0.30,
                ring_c,
            );
            draw_terrain_circle(
                &mut giz,
                ground,
                cx,
                cz,
                T1_CLEAR_RADIUS_F,
                64,
                0.26,
                ring_c.with_alpha(0.42),
            );
            let cy = terrain_y(&scene.sim, hx, hz) + 0.3;
            let center = Vec3::new(cx, cy, cz);
            draw_diamond(&mut giz, center, 8.0, Color::WHITE.with_alpha(0.92));
            giz.line(center, center + Vec3::Y * 44.0, ring_c);
            draw_diamond(&mut giz, center + Vec3::Y * 28.0, 5.2, Color::WHITE.with_alpha(0.85));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xray_vertex_rgba_respects_wavefront_clear_core_and_outer_attenuation() {
        let core_wall = VertexKind::Stratum {
            layers: 1,
            dist: 180.0,
            mat: MAT_ORE_RICH,
            strength: 0.85,
            is_wall: true,
            face_shade: 1.0,
            noise_hash: 0.42,
        };
        let core_top = VertexKind::Stratum {
            layers: 1,
            dist: 180.0,
            mat: MAT_ORE_RICH,
            strength: 0.85,
            is_wall: false,
            face_shade: 1.0,
            noise_hash: 0.42,
        };
        let ahead = compute_vertex_rgba(
            core_wall,
            T1_RADIUS_CELLS as f32,
            T1_CLEAR_RADIUS_F,
            80.0,
            80.0,
            3,
            false,
        );
        assert!(ahead[3] < 0.01, "unreached ore stays hidden ahead of wave: {ahead:?}");

        let revealed_wall = compute_vertex_rgba(
            core_wall,
            T1_RADIUS_CELLS as f32,
            T1_CLEAR_RADIUS_F,
            0.0,
            640.0,
            3,
            false,
        );
        let revealed_top = compute_vertex_rgba(
            core_top,
            T1_RADIUS_CELLS as f32,
            T1_CLEAR_RADIUS_F,
            0.0,
            640.0,
            3,
            false,
        );
        assert!(revealed_wall[3] > 0.40, "edge-lit vertical cliff walls read brightly: {revealed_wall:?}");
        assert!(
            revealed_top[3] > 0.12 && revealed_top[3] < 0.24,
            "glassy top cap stays transparent over terrain/units: {revealed_top:?}"
        );

        let fringe_wall = VertexKind::Stratum {
            layers: 1,
            dist: 605.0,
            mat: MAT_ORE_RICH,
            strength: 0.85,
            is_wall: true,
            face_shade: 1.0,
            noise_hash: 0.15,
        };
        let fringe = compute_vertex_rgba(
            fringe_wall,
            T1_RADIUS_CELLS as f32,
            T1_CLEAR_RADIUS_F,
            0.0,
            640.0,
            3,
            true,
        );
        assert!(fringe[3] < revealed_wall[3] * 0.5, "fringe must attenuate clearly: {fringe:?}");

        let static_core = compute_vertex_rgba(
            core_wall,
            T1_RADIUS_CELLS as f32,
            T1_CLEAR_RADIUS_F,
            0.0,
            0.0,
            0,
            true,
        );
        assert!(static_core[3] > 0.40, "ui-effects=0 shows full static tomography: {static_core:?}");
    }

    #[test]
    fn qualitative_tiers_hide_exact_numbers_on_t1_and_scale_smoothly() {
        assert_eq!(qualitative_band_ru(0, false), "нет");
        assert_eq!(qualitative_band_ru(10_000_000, false), "следы");
        assert_eq!(qualitative_band_ru(100_000_000, false), "линза");
        assert_eq!(qualitative_band_ru(400_000_000, false), "средне");
        assert_eq!(qualitative_band_ru(900_000_000, false), "обильно");
        assert_eq!(qualitative_band_ru(500_000_000, true), "основа");
    }

    #[test]
    fn dominant_contiguous_band_splits_stacked_beds_instead_of_spanning_barren_rock() {
        let hits = [
            (10, 12, 2),
            (12, 14, 2),
            (14, 16, 2),
            // 42-voxel barren rock gap
            (58, 60, 2),
            (60, 62, 2),
            (62, 64, 2),
            (64, 66, 2),
            (66, 68, 2),
            (68, 70, 2),
        ];
        let band = pick_dominant_contiguous_band(&hits, 6);
        assert_eq!(band.y_lo, 58);
        assert_eq!(band.y_hi, 70);
        assert_eq!(band.count, 12);
    }
}
