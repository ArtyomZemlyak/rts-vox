//! Phase 19B: High-Density Batched 3D Meadow Grass, Wild Weeds & Verge Micro-Foliage System (`G2`).
//!
//! Strictly read-only observer of `Scene` / `sim.world` / `sim.water` / `GasInput`:
//! - Maintains a bounded `6×6` ring of at most `36` batched `16×16 m` (`160×160` voxel) `Mesh3d` tiles
//!   around the active camera focus (both `Orthographic` overview and `Perspective` views).
//! - Shares **1** `Handle<StandardMaterial>` (opaque blades or masked meadow sprays,
//!   `cull_mode: None`, `NotShadowCaster`) so grass automatically receives real Bevy
//!   `DirectionalLight` shadows, voxel terrain shadows, `Atmosphere` IBL, moving cloud shadows,
//!   and `AgX` tone mapping with zero custom `.wgsl` shaders.
//! - Uses vertex colors with grounded root AO (`0.42×`) + sunlit tip lift and upward-biased
//!   spherical-bent normals so blades blend seamlessly into the PBR terrain beneath them.
//! - Boosts wild weed & dry-stalk density and height (`1.25×`) within `1–2 m` of solid
//!   stone/concrete/road/wall/rock borders to break up sterile architectural edges.
//! - Incrementally diffs entering/exiting tiles, rebuilds dirty tiles immediately when
//!   cratered/excavated, builds all visible tiles on frame 0 when paused/capturing, and hides
//!   cleanly under `world_quality <= 0.5`, metric overlays, or the map's grass distance limit.

use super::*;
use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::mesh::Indices;
use bevy::render::render_resource::PrimitiveTopology;
use bevy::render::storage::ShaderBuffer;
use std::collections::{BTreeMap, BTreeSet};

#[path = "grass/card_mips.rs"]
mod card_mips;
pub(super) use card_mips::{atlas_mips, leaf_mips, twig_mips};
#[path = "grass/foliage_ext.rs"]
pub(super) mod foliage_ext;
pub(super) use foliage_ext::{
    classify_biome, make_foliage_material, BiomeKind, FoliageLayer,
    FoliageMaterial, FoliageShared,
};

/// Tile edge length in world voxels (`160` voxels = `16.0 m` at `100 mm/voxel`).
pub const TILE_SIZE: i32 = 160;
/// Active tile ring width/depth (`6×6` = `36` tiles covering `96×96 m`).
pub const RING_SIDE: i32 = 6;
/// Hard cap on simultaneously active grass tile entities.
pub const MAX_TILES: usize = (RING_SIDE * RING_SIDE) as usize;
/// Candidate tuft grid spacing inside each tile (`8` voxels = `0.8 m`).
const GRID_STEP: i32 = 8;
/// Maximum triangles emitted per tile (`36 * 4800 = 172,800 < 180,000` global budget).
pub const MAX_TRIS_PER_TILE: usize = 4_800;
/// Maximum tiles built per frame during live interactive camera panning.
const LIVE_BUILD_BUDGET: usize = 6;
/// Ground-level forward look lead (in world voxels = `32 m`) for perspective camera focus.
const PERSPECTIVE_GRASS_LEAD: f32 = 320.0;
const MEADOW_MASK: f32 = 0.42;
/// Border detection radii in voxels (`0.7 m` close edge, `1.6 m` outer verge).
const BORDER_CLOSE_RADIUS: i32 = 7;
const BORDER_OUTER_RADIUS: i32 = 16;

// Voxel material codes (`sim_core::blast` / `gas_draw.wgsl`).
const MAT_AIR: u16 = 0;
const MAT_EARTH: u16 = 1;
const MAT_CONCRETE: u16 = 2;
const MAT_STEEL: u16 = 3;
const MAT_FOLIAGE: u16 = 4;
const MAT_WOOD: u16 = 5;
const MAT_ROCK: u16 = 6;
const MAT_GRASS: u16 = 7;
const MAT_ROAD_SAND: u16 = 8;
const MAT_DAMAGED_CONCRETE: u16 = 12;

/// Marker component attached to each batched `16×16 m` grass tile entity.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrassTile {
    pub coord: [i32; 2],
}

/// CPU-side record for one live tile in the bounded `6×6` ring.
struct TileRecord {
    entity: Entity,
    mesh: Option<Handle<Mesh>>,
    triangles: usize,
    tufts: usize,
    edge: [i32; 2],
    dirty: bool,
}

/// Persistent ring state for batched 3D meadow grass & verge weeds.
#[derive(Resource, Default)]
pub struct GrassField {
    groundings: render::gas::sky_mask::Groundings,
    material: Option<Handle<FoliageMaterial>>,
    meadow: bool,
    tiles: BTreeMap<[i32; 2], TileRecord>,
    generation: Option<u64>,
    last_world_mutation_epoch: u64,
    last_terrain_revision: u64,
    last_removed: usize,
    last_tick: u32,
    visible: bool,
}

impl GrassField {
    /// Total live tile entities currently managed in the ring (`<= 36`).
    #[cfg(test)]
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// Total triangles currently represented across all active tiles.
    #[cfg(test)]
    pub fn total_triangles(&self) -> usize {
        self.tiles.values().map(|t| t.triangles).sum()
    }

    /// Mark any loaded tile intersecting the world-space XZ box (expanded by border radius) dirty.
    pub fn mark_dirty_bounds(&mut self, min_xz: [i32; 2], max_xz: [i32; 2]) {
        let pad = BORDER_OUTER_RADIUS + 2;
        let tx0 = (min_xz[0] - pad).div_euclid(TILE_SIZE);
        let tz0 = (min_xz[1] - pad).div_euclid(TILE_SIZE);
        let tx1 = (max_xz[0] + pad).div_euclid(TILE_SIZE);
        let tz1 = (max_xz[1] + pad).div_euclid(TILE_SIZE);
        for tz in tz0..=tz1 {
            for tx in tx0..=tx1 {
                if let Some(rec) = self.tiles.get_mut(&[tx, tz]) {
                    rec.dirty = true;
                }
            }
        }
    }

    /// Mark a single world-space `(x, z)` edit position dirty.
    pub fn mark_dirty_world_pos(&mut self, x: i32, z: i32) {
        self.mark_dirty_bounds([x, z], [x, z]);
    }
}

/// Built geometry buffers for a single `16×16 m` grass tile in tile-local XZ coordinates.
#[derive(Debug, Default)]
pub struct TileGeometry {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    /// Per-vertex `[above_ground_dm, plant_height_dm]` bound to `Mesh::ATTRIBUTE_UV_1`
    /// so `FoliageExt` clamps vertical compression and horizontal bend to actual plant height.
    pub uvs_b: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub tuft_count: usize,
    pub border_tuft_count: usize,
}

impl TileGeometry {
    #[inline]
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Convert to a Bevy `Mesh` ready for `Mesh3d`.
    pub fn into_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors)
        .with_inserted_indices(Indices::U32(self.indices));
        if !self.uvs.is_empty() {
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        }
        if !self.uvs_b.is_empty() {
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.uvs_b);
        }
        mesh
    }
}

/// Register the batched 3D grass resource, `FoliageExt` PBR material plugin,
/// and `PostUpdate` synchronization systems.
pub fn plugin(app: &mut App) {
    super::world_aa::configure_wave_b3(app);
    app.add_plugins(foliage_ext::FoliagePlugin)
        .init_resource::<GrassField>()
        .add_systems(
            PostUpdate,
            sync_grass
                .after(world_quality::publish)
                .before(bevy::transform::TransformSystems::Propagate)
                .before(bevy::camera::visibility::VisibilitySystems::CalculateBounds)
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                .before(bevy::camera::visibility::VisibilitySystems::CheckVisibility),
        );
}

#[inline]
fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

#[inline]
fn hash2i(x: i32, z: i32, salt: u32) -> u32 {
    let hx = (x as u32).wrapping_mul(0x9e37_79b9);
    let hz = (z as u32).wrapping_mul(0x85eb_ca6b);
    mix32(hx ^ hz.rotate_left(13) ^ salt)
}

#[inline]
fn hash_u01(h: u32) -> f32 {
    (h & 0x00ff_ffff) as f32 * (1.0 / 16_777_215.0)
}

/// Deterministic smooth value noise in `[0.0, 1.0]`.
fn value_noise_2d(x: f32, z: f32, salt: u32) -> f32 {
    let ix = x.floor() as i32;
    let iz = z.floor() as i32;
    let fx = x - ix as f32;
    let fz = z - iz as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uz = fz * fz * (3.0 - 2.0 * fz);
    let a = hash_u01(hash2i(ix, iz, salt));
    let b = hash_u01(hash2i(ix + 1, iz, salt));
    let c = hash_u01(hash2i(ix, iz + 1, salt));
    let d = hash_u01(hash2i(ix + 1, iz + 1, salt));
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uz
}

/// Shared by the 0.8 m tuft grid and the 1.6 m prop grid. No dependence on
/// tile origin, streaming order, or which neighbouring props are resident.
pub(super) struct Habitat {
    pub cover: f32,
    pub edge: f32,
    pub clump: f32,
    verge: f32,
}

impl Habitat {
    /// Shared 2.8 m beds for the permanent plants and the fine grass ring.
    /// The source is already sampled for both layers in world coordinates.
    pub(super) fn bed(&self) -> f32 {
        let t = ((self.verge - 0.28) / 0.44).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
}

pub(super) fn habitat(x: i32, z: i32) -> Habitat {
    let (x, z) = (x as f32, z as f32);
    // 38 m moisture basins, 9.5 m hummocks and 2.8 m verge clusters.
    let moisture = value_noise_2d(
        (0.8 * x + 0.6 * z) / 380.0,
        (0.8 * z - 0.6 * x) / 380.0,
        0xa531_8bc9,
    );
    let clump = value_noise_2d(x / 95.0, z / 95.0, 0x1357_9bdf);
    let verge = value_noise_2d(x / 28.0 + 7.3, z / 28.0 - 4.1, 0x2468_ace0);
    let meadow = ((moisture - 0.32) * 3.6).clamp(0.0, 1.0);
    let edge = 4.0 * meadow * (1.0 - meadow);
    let patch = ((clump * 0.70 + verge * 0.30 - 0.26) * 2.4).clamp(0.0, 1.0);
    Habitat {
        cover: meadow * patch,
        edge,
        clump,
        verge,
    }
}

/// True for hard non-grass architectural/road/rock materials that induce wild border weeds.
#[inline]
const fn is_border_material(mat: u16) -> bool {
    matches!(
        mat,
        MAT_CONCRETE | MAT_STEEL | MAT_ROCK | MAT_ROAD_SAND | MAT_DAMAGED_CONCRETE
    )
}

/// True for natural turf/loam substrates eligible to grow meadow grass.
#[inline]
const fn is_grass_substrate(mat: u16) -> bool {
    mat == MAT_GRASS || mat == MAT_EARTH
}

/// Result of sampling the authoritative ground surface at integer `(x, z)`.
#[derive(Clone, Copy, Debug)]
struct GroundSample {
    /// World Y of the first air voxel resting directly on top of the surface.
    y: i32,
    /// Material code of the top solid ground voxel at `(x, y - 1, z)`.
    mat: u16,
    /// True if tree canopy (`MAT_FOLIAGE` / `MAT_WOOD`) sits overhead.
    under_canopy: bool,
}

/// Sample authoritative surface `(y, mat, under_canopy)` at `(x, z)` directly from `sim.world`.
/// Returns `None` if out of bounds, empty column, or capped by overhanging non-canopy structures.
fn sample_ground(sim: &BlastRange, x: i32, z: i32) -> Option<GroundSample> {
    let size = sim.size();
    if x < 0 || z < 0 || x >= size[0] as i32 || z >= size[2] as i32 {
        return None;
    }
    let ux = x as u32;
    let uz = z as u32;
    let top = sim.world.column_ceiling(ux, uz) as i32;
    if top <= 1 || top >= size[1] as i32 {
        return None;
    }
    let top_mat = sim_core::blast::material(&sim.world, [x, top - 1, z]);
    if top_mat == MAT_AIR {
        return None;
    }
    if top_mat != MAT_FOLIAGE && top_mat != MAT_WOOD {
        return Some(GroundSample {
            y: top,
            mat: top_mat,
            under_canopy: false,
        });
    }

    // Under a pine/woodland canopy: locate the natural forest floor beneath the crown.
    // Fast path via pristine `soil_height`, falling back to a bounded downward scan.
    if let Some(sh) = sim.world.soil_height(ux, uz) {
        let base = (sh as i32).min(top - 1).clamp(1, size[1] as i32 - 1);
        for dy in [0, 1, -1, 2, -2] {
            let cy = base + dy;
            if cy <= 0 || cy >= top {
                continue;
            }
            let above = sim_core::blast::material(&sim.world, [x, cy, z]);
            if above != MAT_AIR {
                continue;
            }
            let below = sim_core::blast::material(&sim.world, [x, cy - 1, z]);
            if below != MAT_AIR && below != MAT_FOLIAGE && below != MAT_WOOD {
                return Some(GroundSample {
                    y: cy,
                    mat: below,
                    under_canopy: true,
                });
            }
        }
    }

    let min_y = (top - 72).max(1);
    let mut y = top - 1;
    while y >= min_y {
        let m = sim_core::blast::material(&sim.world, [x, y, z]);
        if m != MAT_AIR && m != MAT_FOLIAGE && m != MAT_WOOD {
            let above = sim_core::blast::material(&sim.world, [x, y + 1, z]);
            if above == MAT_AIR {
                return Some(GroundSample {
                    y: y + 1,
                    mat: m,
                    under_canopy: true,
                });
            }
            return None;
        }
        y -= 1;
    }
    None
}

/// Fast height-only lookup for slope checks around an already-sampled ground cell.
fn sample_ground_y(sim: &BlastRange, x: i32, z: i32) -> Option<i32> {
    sample_ground(sim, x, z).map(|s| s.y)
}

/// True if `(x, y, z)` is submerged in or immediately wetted by cellular water.
pub(super) fn is_water_submerged(sim: &BlastRange, x: i32, y: i32, z: i32) -> bool {
    if sim.water.is_empty() || x < 0 || y <= 0 || z < 0 {
        return false;
    }
    let ux = x as u32;
    let uy = y as u32;
    let uz = z as u32;
    sim.water.amount([ux, uy, uz]) > 0
        || sim.water.amount([ux, uy.saturating_sub(1), uz]) > 0
        || sim.water.amount([ux, uy + 1, uz]) > 0
}

/// Rock placements use the same soil column as range_landscape::ground.
pub(super) fn on_rail_corridor(sim: &BlastRange, x: i32, z: i32) -> bool {
    if sim.rails.is_none() && sim.published_rail.is_none() {
        return false;
    }
    on_rail_corridor_at_y(sim, x, super::range_landscape::ground(sim, x, z), z)
}

/// Exclude the ballast, deck and tunnel floor, keeping the valley below a
/// bridge and the trees above a tunnel. Both paths use the section index
/// and the same integer samples. The published array omits vacant slots.
pub(super) fn on_rail_corridor_at_y(sim: &BlastRange, x: i32, y: i32, z: i32) -> bool {
    use sim_core::blast::rail::SectionKind;
    if sim.rails.is_none() && sim.published_rail.is_none() {
        return false;
    }
    let point = Vec2::new(x as f32, z as f32);
    let pitch = sim.rail_tuning().lane_pitch_cells.max(16) as f32;
    let touches = |lanes: u8, kind: SectionKind, start: [i32; 3], end: [i32; 3]| {
        let half = f32::from(lanes.max(1)) * pitch * 0.5 + 10.0;
        let a = Vec2::new(start[0] as f32, start[2] as f32);
        let b = Vec2::new(end[0] as f32, end[2] as f32);
        let v = b - a;
        let t = ((point - a).dot(v) / v.length_squared().max(1.0)).clamp(0.0, 1.0);
        if point.distance_squared(a + t * v) >= half * half {
            return false;
        }
        if matches!(kind, SectionKind::Tunnel | SectionKind::Bridge) {
            let track_y = start[1] as f32 + t * (end[1] as f32 - start[1] as f32);
            return (y as f32 - track_y).abs() <= 14.0;
        }
        true
    };
    sim.rail_sections_near(x, z).any(|id| {
        if let Some(network) = sim.rails.as_ref() {
            let Some(Some(sec)) = network.sections.get(id) else { return false };
            let mut s = sec.s0;
            let mut prev = None;
            while let Some(sample) = network.sample_edge_center(sec.edge, s) {
                let p = sample.pos.map(fx::Fx::to_int_trunc);
                if prev.is_some_and(|a| touches(sec.lanes, sec.kind, a, p)) {
                    return true;
                }
                if s >= sec.s1 {
                    break;
                }
                prev = Some(p);
                s = s.add(fx::Fx::from_int(16)).min(sec.s1);
            }
            return false;
        }
        let Some(view) = sim.published_rail.as_ref() else { return false };
        let Ok(i) = view.sections.binary_search_by_key(&id, |sec| sec.id as usize) else {
            return false;
        };
        let sec = &view.sections[i];
        sec.samples.windows(2).any(|w| touches(sec.lanes, sec.kind, w[0].0, w[1].0))
    })
}

pub(super) fn on_layout_road(layout: Option<&RangeLayout>, x: i32, z: i32) -> bool {
    let Some(layout) = layout else {
        return false;
    };
    let point = Vec2::new(x as f32, z as f32);
    layout.roads.iter().any(|r| {
        let half_w = 0.5 * r.width as f32 + 2.0;
        let thresh_sq = half_w * half_w;
        r.points.windows(2).any(|s| {
            let a = Vec2::new(s[0][0] as f32, s[0][1] as f32);
            let b = Vec2::new(s[1][0] as f32, s[1][1] as f32);
            let v = b - a;
            let t = ((point - a).dot(v) / v.length_squared().max(1.0)).clamp(0.0, 1.0);
            point.distance_squared(a + t * v) < thresh_sq
        })
    })
}

/// True if `(x, z)` sits in the stock range's cleared firing lane (no layout).
#[inline]
fn in_stock_firing_lane(layout: Option<&RangeLayout>, x: i32, z: i32) -> bool {
    layout.is_none()
        && ((x < 268 && (318..=355).contains(&z))
            || ((252..=268).contains(&x) && (287..=387).contains(&z)))
}

/// True if `(x, z)` lies inside an active range firing apron (`clear_min..clear_max`),
/// where non-border open turf stays slightly shorter (trimmed range meadow).
#[inline]
fn in_cleared_range_apron(layout: Option<&RangeLayout>, x: i32, z: i32) -> bool {
    layout.is_some_and(|l| {
        x >= l.clear_min[0] && z >= l.clear_min[1] && x < l.clear_max[0] && z < l.clear_max[1]
    })
}

/// Probe nearby voxels within `1–2 m` (`7..16` voxels) for concrete/stone/road/wall/rock borders.
/// Returns border strength in `[0.0, 1.0]` (`1.0` = immediately adjacent, `0.65` = outer verge).
fn border_proximity(sim: &BlastRange, x: i32, y: i32, z: i32) -> f32 {
    const DIRS_8: [(i32, i32); 8] = [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (-1, 1),
        (1, -1),
        (-1, -1),
    ];

    // Check close perimeter (0.7 m) including vertical plinths/walls rising beside the grass.
    for &(dx, dz) in &DIRS_8 {
        let px = x + dx * BORDER_CLOSE_RADIUS;
        let pz = z + dz * BORDER_CLOSE_RADIUS;
        let wall_mat = sim_core::blast::material(&sim.world, [px, y + 1, pz]);
        if is_border_material(wall_mat) {
            return 1.0;
        }
        if is_grass_substrate(wall_mat) {
            return 0.55; // Rising turf within 0.7 m marks an embankment foot.
        }
        let flush_mat = sim_core::blast::material(&sim.world, [px, y - 1, pz]);
        if is_border_material(flush_mat) {
            return 1.0;
        }
    }

    // Check outer verge (1.6 m) along cardinal & diagonal directions.
    for &(dx, dz) in &DIRS_8 {
        let px = x + dx * BORDER_OUTER_RADIUS;
        let pz = z + dz * BORDER_OUTER_RADIUS;
        let wall_mat = sim_core::blast::material(&sim.world, [px, y + 1, pz]);
        if is_border_material(wall_mat) {
            return 0.65;
        }
        let flush_mat = sim_core::blast::material(&sim.world, [px, y - 1, pz]);
        if is_border_material(flush_mat) {
            return 0.65;
        }
    }

    0.0
}

/// A veneer of scree and soil may retain grass without changing the solid
/// below it. Read the authored site at its own pitch. Final checks still
/// require the original height, actual neighbouring cells and a dry root.
pub(super) fn shelf_vegetation(fields: &render::ground_survey::GroundSurvey, x: i32, z: i32) -> f32 {
    if fields.layers() < render::ground_survey::RETURN_LAYERS {
        return 0.;
    }
    let Some([turf, stone, wet, _]) = fields.cell(x, z, 2) else { return 0. };
    if turf < 34 || stone > 188 {
        return 0.;
    }
    let slope = super::range_scrub::plant_grade(fields, x, z).length_squared();
    let hold = ((0.29 - slope) * 5.5).clamp(0., 1.);
    let dew = f32::from(wet) / 255. + 0.6 * fields.channel(x, z, 4, 0);
    let humus = ((dew - 0.11) * 4.25).clamp(0., 1.);
    (f32::from(turf) / 255.).sqrt() * humus * hold
}

/// Evaluate whether `(x, z)` is a valid natural site for a grass tuft, returning its surface sample
/// and local slope normal tilt.
fn validate_site(
    sim: &BlastRange,
    x: i32,
    z: i32,
    bank: bool,
    survey: Option<&render::ground_survey::GroundSurvey>,
) -> Option<GroundSample> {
    let layout = sim.layout.as_ref();
    if in_stock_firing_lane(layout, x, z) || on_layout_road(layout, x, z) {
        return None;
    }
    let sample = sample_ground(sim, x, z)?;
    if on_rail_corridor_at_y(sim, x, sample.y, z) {
        return None;
    }
    // A flat sand pad can support patches where traffic has ceased. The
    // actual graded road was excluded above, and a crater must remain bare.
    let reclaimed = match sample.mat {
        MAT_ROAD_SAND => survey.is_some_and(|s| s.layers() >= 13 && s.channel(x, z, 2, 0) > 0.18),
        MAT_ROCK => survey.is_some_and(|s| shelf_vegetation(s, x, z) > 0.12)
            && layout.and_then(|m| m.heightfield.as_ref()).and_then(|f| f.height(x, z)) == Some(sample.y),
        _ => false,
    };
    if !is_grass_substrate(sample.mat) && !reclaimed && !(bank && matches!(sample.mat, MAT_ROAD_SAND | 10)) {
        return None;
    }

    // Excavated craters & blast pits sit below pristine `soil_height` — keep craters bare earth!
    if let Some(pristine) = sim.world.soil_height(x as u32, z as u32) {
        if sample.y < pristine as i32 {
            return None;
        }
    }

    // Reject submerged or shoreline-flooded cells.
    if is_water_submerged(sim, x, sample.y, z) {
        return None;
    }

    // Reject steep cliffs (`slope > 1` voxel step across immediate neighbors or steep crater walls).
    let y = sample.y;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let ny = sample_ground_y(sim, x + dx, z + dz)?;
        if (ny - y).abs() > 1 {
            return None;
        }
    }
    if let (Some(hx0), Some(hx1), Some(hz0), Some(hz1)) = (
        sample_ground_y(sim, x - 2, z),
        sample_ground_y(sim, x + 2, z),
        sample_ground_y(sim, x, z - 2),
        sample_ground_y(sim, x, z + 2),
    ) {
        if (hx1 - hx0).abs() > 3 || (hz1 - hz0).abs() > 3 {
            return None;
        }
    }

    Some(sample)
}

#[derive(Clone, Copy)]
struct TuftStyle {
    base_rgb: [f32; 3],
    height: f32,
    width: f32,
    spread: f32,
    droop: f32,
    blades: usize,
}

/// Choose photorealistic linear-space color & silhouette parameters for one tuft.
fn choose_tuft_style(
    sample: GroundSample,
    clump: f32,
    border: f32,
    trimmed_apron: bool,
    seed: u32,
) -> TuftStyle {
    let r_kind = hash_u01(mix32(seed ^ 0x1a2b_3c4d));
    let r_tone = hash_u01(mix32(seed ^ 0x5e6f_7081));
    let r_size = hash_u01(mix32(seed ^ 0x91a2_b3c4));

    // Botanical palette calibrated in linear RGB to `gas_draw.wgsl` (`m == 7u` & `FoliageCards`).
    let dry_chance = if sample.mat == MAT_EARTH {
        0.48
    } else if border > 0.5 {
        0.34
    } else {
        0.18
    };
    let fern_chance = if sample.under_canopy { 0.68 } else { 0.08 };

    let (base_rgb, is_fern, is_dry) = if r_kind < fern_chance {
        // Shaded pine-understory fern / clover tuft.
        let t = r_tone;
        (
            [
                0.046 + 0.018 * t,
                0.076 + 0.022 * t,
                0.030 + 0.010 * t,
            ],
            true,
            false,
        )
    } else if r_kind < fern_chance + dry_chance {
        // Warm sun-cured dry golden-tan wild grass stalk.
        let t = r_tone;
        (
            [
                0.175 + 0.052 * t,
                0.138 + 0.038 * t,
                0.058 + 0.020 * t,
            ],
            false,
            true,
        )
    } else if clump > 0.66 {
        // Lush deep olive meadow clump.
        let t = r_tone;
        (
            [
                0.062 + 0.024 * t,
                0.106 + 0.028 * t,
                0.038 + 0.014 * t,
            ],
            false,
            false,
        )
    } else {
        // Standard alpine olive-green meadow grass.
        let t = r_tone;
        (
            [
                0.082 + 0.030 * t,
                0.126 + 0.032 * t,
                0.044 + 0.014 * t,
            ],
            false,
            false,
        )
    };

    // Macro patch tone modulation keeps large meadows organically varied.
    let patch_mul = 0.88 + 0.24 * clump;
    let base_rgb = [
        (base_rgb[0] * patch_mul).clamp(0.02, 0.35),
        (base_rgb[1] * patch_mul).clamp(0.03, 0.35),
        (base_rgb[2] * patch_mul).clamp(0.01, 0.22),
    ];

    // Natural height variation: shorter sparse patches, lush meadow peaks, 1.25x border wild weeds!
    let patch_h = 0.68 + 0.56 * clump;
    let border_boost = if border > 0.0 {
        1.0 + 0.25 * border
    } else if trimmed_apron {
        0.72
    } else {
        1.0
    };
    let kind_h = if is_fern {
        0.82
    } else if is_dry {
        1.10
    } else {
        1.0
    };
    let height = ((2.25 + 1.45 * r_size) * patch_h * border_boost * kind_h).clamp(1.45, 5.6);

    let width = if is_fern {
        0.58 + 0.18 * r_tone
    } else if is_dry {
        0.38 + 0.14 * r_tone
    } else {
        0.44 + 0.16 * r_tone
    };

    let spread = if is_fern {
        1.65 + 0.65 * r_size
    } else {
        1.15 + 0.85 * r_size
    };

    let droop = if is_fern {
        0.58 + 0.22 * r_tone
    } else if is_dry {
        0.36 + 0.22 * r_tone
    } else {
        0.42 + 0.24 * r_tone
    };

    let blades = if border > 0.5 || clump > 0.68 {
        5
    } else if clump > 0.42 || is_fern {
        4
    } else {
        3
    };

    TuftStyle {
        base_rgb,
        height,
        width,
        spread,
        droop,
        blades,
    }
}

/// Germination at a smaller scale than the moisture/forest survey. Several
/// tufts occupy each bed, leaving irregular dry gaps between colonies.
fn seed_pocket(x: i32, z: i32, verge: f32, ecology: Vec2) -> f32 {
    let a = (x as f32 * 0.8 - z as f32 * 0.6) / 17.;
    let b = (x as f32 * 0.6 + z as f32 * 0.8) / 11.;
    let inner = value_noise_2d(a, b, 0x7d36_a834);
    let margin = value_noise_2d(a * 2.25, b * 1.83, 0x75af_ddc3);
    let mix = inner * 0.60 + margin * 0.23 + verge * 0.17;
    let t = ((mix - 0.46 + 0.08 * ecology.x + 0.025 * ecology.y) * 5.2).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Keep dry grassland connected through the gaps between larger herbs.
/// The far PBR layer and this geometry use the same fractional cover.
fn stand_density(turf: f32, wild: f32, wet: f32, pocket: f32, debris: f32, rooted: f32) -> f32 {
    let bed = (0.04 + 0.61 * turf + 0.21 * wet).max(0.67 * wild);
    let density = bed * (0.36 + 1.06 * pocket) * (1.0 - 0.87 * debris);
    (density * (0.025 + 0.975 * rooted)).clamp(0., 1.)
}

/// Preserve alpha-test silhouette coverage across mips 1..10 via Castaño (2010),
/// paired with smooth radial ring-edge alpha fade (`42..48 m`) in `FoliageExt` so the
/// bounded 96×96 m blade ring never shows a hard square pop-in border.
fn detail_sprays(rgba: &[u8]) -> Vec<u8> {
    atlas_mips(rgba, MEADOW_MASK)
}

#[derive(Clone, Copy)]
struct MeadowSite {
    clump: f32,
    trimmed: bool,
    seed: u32,
    ecology: Vec2,
}

/// Broad foliage needs a shelf on which to spread. The filtered dampness
/// outside a seep is still useful for tinting, but does not support sedge.
fn meadow_species(site: MeadowSite, grade: Vec2) -> u32 {
    let wet = site.ecology.x.clamp(0., 1.);
    let forest = site.ecology.y.clamp(0., 1.);
    let roll = |s| hash_u01(mix32(site.seed ^ s));
    let patch = roll(44);
    let refuge = wet.max(forest);
    let shelf = ((0.40 + 0.22 * refuge - grade.length_squared()) * 4.30).clamp(0., 1.);
    let undergrowth = ((forest - 0.11) / 0.89).clamp(0., 1.);
    let seep = ((wet - 0.17) / 0.83).clamp(0., 1.);
    if patch < undergrowth * 0.53 * shelf {
        4
    } else if patch < seep * 0.46 * shelf {
        7
    } else if roll(45) < (0.075 + site.clump * 0.08) * shelf {
        if roll(46) < 0.43 { 6 } else { 5 }
    } else if roll(47) < 0.34 {
        if wet > 0.42 || roll(48) < site.clump { 1 } else { 2 }
    } else if roll(49) < 0.48 { 0 } else { 3 }
}

// Stem centres in the bottom ten opaque rows of the four 256 px shoots,
// after packing and before the UV inset. The panicle leans so far
// right that centring the whole silhouette would split its three roots.
const SHOOT_STEM_U: [f32; 4] = [122.5 / 256., 64.5 / 256., 121. / 256., 110.5 / 256.];
const MEADOW_GUTTER: f32 = 0.011;

/// Three splayed fans from one root system. Single shoots use a second
/// segment per fan. Both stay within the existing per-tile triangle cap.
fn emit_meadow(out: &mut TileGeometry, at: Vec3, grade: Vec2, site: MeadowSite) {
    // Every meadow uses the same eight alpha masks and local ecology.
    // The optional horizon layers describe the sky, not the plant mesh.
    emit_meadow_shape::<true>(out, at, grade, site);
}

// Only regressions instantiate the old flat shape for the same seed.
fn emit_meadow_shape<const ARCHED: bool>(
    out: &mut TileGeometry, at: Vec3, grade: Vec2, site: MeadowSite,
) {
    let MeadowSite { clump, trimmed, seed, ecology } = site;
    let roll = |s| hash_u01(mix32(seed ^ s));
    let wet = ecology.x.clamp(0.,1.);
    let forest = ecology.y.clamp(0.,1.);
    let herb = meadow_species(site, grade);
    let spreading = herb >= 4;
    let high = (2.25 + 2.97 * clump) * (0.65 + 0.69 * roll(1)) * if trimmed { 0.77 } else { 1.0 };
    let width = (3.53 + 2.61 * clump + roll(2) * 1.46) * if trimmed { 0.83 } else { 1. };
    // Match the water and shelter response of the far thatch layer. A
    // dense dry colony remains straw coloured even at its tallest points.
    let hay = (0.88 - wet * 0.92 - forest * 0.38 + roll(3) * 0.24 - clump * 0.18)
        .clamp(0.0, 1.0);
    let pigment = if spreading {
        Vec3::new(0.42, 0.52, 0.41).lerp(Vec3::new(0.47, 0.43, 0.33), hay)
    } else {
        Vec3::new(0.29, 0.40, 0.14).lerp(Vec3::new(0.62, 0.46, 0.30), hay)
    };
    let color = pigment * (0.72 + 0.41 * roll(4));
    let heading = roll(5) * std::f32::consts::TAU;
    let tuft = ARCHED && !spreading;
    for j in 0..3 {
        // Three identical broad fans at 120 degrees leave an empty
        // triangle from the command camera. Let a dense crown and two
        // finer stems grow through one another at the soil surface.
        let card = if !tuft || j == 0 {
            herb
        } else {
            const STEMS: [[u32; 2]; 4] = [[1, 2], [2, 1], [1, 2], [2, 1]];
            STEMS[herb as usize][(j - 1) as usize]
        };
        let angle = heading + if tuft {
            [0., 1.48, 3.78][j as usize] + 0.98 * roll(10 + j)
        } else {
            2.0944 * (j as f32) + 0.63 * roll(10 + j)
        };
        let (s, c) = angle.sin_cos();
        let axis = Vec3::new(s, 0.0, c);
        let along = Vec3::new(-c, 0.0, s);
        let base = at - Vec3::Y * 0.51 + along * (0.05 + 0.37 * roll(20+j));
        // A loose low skirt overlaps its neighbours. The standing
        // centre carries the finer seed heads above the skirt.
        let skirt = tuft && j != 0;
        let extent = width * (0.54 + 0.68 * roll(25+j))
            * if skirt { 1.12 } else { 1. };
        // The narrow grass fans and older surveys use a crosswise bend.
        let width0 = if spreading { 0.64 } else { 0.42 };
        let reach = if spreading { 0.32 } else { 0.49 };
        let lean = along * high * (reach + 0.28*roll(35+j));
        let stature = if skirt { 0.72 + 0.16 * roll(76 + j) } else { 1. };
        let height = (high * (0.78 + 0.58 * roll(30 + j)) * stature).max(2.23);
        let columns = if spreading { 3u32 } else { 2u32 };
        let i = out.positions.len() as u32;
        let mirror = roll(51 + j)<0.5;
        // Reversing U when swapping axes keeps the original winding.
        // Pin the stem before mirroring. Keep flower spikes more upright
        // than the lateral fern fronds and the streamside sedges.
        let bow = ARCHED && spreading;
        let twist = if bow || tuft { roll(58 + j) - 0.5 } else { 0. };
        let run = (if j == 0 { 0.29 } else { 0.91 }) + 0.42 * roll(67 + j);
        let (stem, reach) = if bow {
            let shoot = (herb - 4) as usize;
            let tx = SHOOT_STEM_U[shoot];
            let x = (2. * tx - 1.) / (1. - 2. * MEADOW_GUTTER);
            let reach = [0.59, 0.19, 0.34, 0.40][shoot] + 0.35 * roll(62 + j);
            (if mirror { -x } else { x }, reach)
        } else {
            (0., 0.)
        };
        for column in 0..columns {
            let section = column as f32 / (columns-1) as f32;
            for end in [0.,1.] {
                let (u, t) = if bow { (1. - end, section) } else { (section, end) };
                let x = u * 2. - 1.;
                let edge = if spreading && !bow { x.abs() } else { 0. };
                let (mut pos, n) = if bow {
                    let bend = t * t;
                    let shoulder = t * (1. - t);
                    let height_t = height * (t + 0.54 * shoulder + 0.23 * twist * x * t);
                    let span = extent * (0.47 + 0.18 * t + 0.23 * shoulder);
                    let offset = along * (height * reach * (0.38 * t + 0.62 * bend)
                        + x * twist * span * t * 0.56)
                        + axis * (span * x - extent * 0.47 * stem + twist * height * bend * 0.33);
                    let normal = Vec3::Y + axis * (0.49 * x + twist * t * 0.34)
                        + along * (0.85 - 0.69 * t);
                    (base + offset + Vec3::Y * height_t, normal.normalize())
                } else if tuft {
                    // Anchor the midline at t = 0.51 / height. Keep the
                    // two tips at different pitch, height and azimuth.
                    let root = 0.51 / height;
                    let blade = axis * (0.27 * twist) + along * run;
                    let lift = height * t * (1. - 0.38 * twist * x);
                    let slope = along * (0.90 * twist * x * t);
                    let span = extent * (0.36 + 0.43 * t);
                    let p = at - Vec3::Y * 0.51 + Vec3::Y * lift
                        + (blade * (t - root) + slope) * height
                        + axis * (x * span);
                    let normal = Vec3::Y + axis * (0.52 * x + 0.34 * twist)
                        + along * (0.53 - 0.36 * t);
                    (p, normal.normalize())
                } else {
                    let span = width0 + (0.85-width0)*t;
                    let lift = t*height*(1.0-edge*(0.23+0.21*roll(56+j)));
                    let p = base + Vec3::Y*lift + lean*(t - edge*(0.29+0.61*t))
                        + axis*extent*span*x + Vec3::new(0.13,0.,0.07)*(height*t);
                    let normal = (Vec3::Y + axis * (0.45*x) + along*(0.36*t)).normalize();
                    (p, normal)
                };
                let soil = grade.dot((pos - at).xz());
                let follow = if tuft {
                    // A tall upslope corner must not force a short
                    // blade back below the ground on a steep shelf.
                    let cap = height * 0.30 * t;
                    soil - (soil * 0.35).clamp(-cap, cap)
                } else {
                    soil * if bow { 1. - 0.29 * t } else if t < 0.5 { 1. } else { 0.65 }
                };
                pos.y += follow;
                let above_ground = (pos.y - (at.y + follow)).max(0.0);
                out.positions.push(pos.to_array());
                out.normals.push(n.to_array());
                let light = (0.46 + 0.59*t)*(1.0 - 0.17*edge);
                out.colors.push((color*light).extend(1.0).to_array());
                let tx = if mirror {1.-u} else {u};
                let u_in = MEADOW_GUTTER + (1. - 2. * MEADOW_GUTTER) * tx;
                out.uvs.push([((card % 4) as f32 + u_in) * 0.25,
                    ((card / 4) as f32 + 0.006 + 0.988 * (1. - t)) * 0.5]);
                out.uvs_b.push([above_ground, height]);
            }
            if column>0 {
                let k=i+2*(column-1);
                out.indices.extend([k,k+2,k+3,k,k+3,k+1]);
            }
        }
    }
}

/// Emit one photorealistic multi-blade tuft (`3..=5` curved 2-segment tapered blades,
/// `9..=15` triangles) with root-to-tip AO/sunlit gradient and upward-biased spherical-bent normals.
fn emit_tuft(
    out: &mut TileGeometry,
    local_x: f32,
    ground_y: f32,
    local_z: f32,
    style: TuftStyle,
    seed: u32,
) {
    // Embed root slightly below integer voxel top so blades never float on smooth relief slopes.
    let y0 = ground_y - 0.16;
    let pivot = Vec3::new(local_x, y0 - 1.5, local_z);
    // Coherent prevailing meadow breeze direction matching `gas_draw.wgsl` terrain wind ripples.
    let wind_dir = Vec3::new(0.832, 0.0, 0.555);
    let base_angle = hash_u01(mix32(seed ^ 0x33aa_55cc)) * std::f32::consts::TAU;

    // Grounded root AO (`0.42x`), mid-blade body (`0.88x`), and warm sunlit tip (`1.18x`).
    let root_col = [
        style.base_rgb[0] * 0.42,
        style.base_rgb[1] * 0.42,
        style.base_rgb[2] * 0.42,
        1.0,
    ];
    let mid_col = [
        style.base_rgb[0] * 0.88,
        style.base_rgb[1] * 0.88,
        style.base_rgb[2] * 0.88,
        1.0,
    ];
    let tip_col = [
        (style.base_rgb[0] * 1.18).min(0.45),
        (style.base_rgb[1] * 1.16).min(0.45),
        (style.base_rgb[2] * 1.04).min(0.32),
        1.0,
    ];

    let bent_normal = |p: Vec3, up_bias: f32| -> [f32; 3] {
        let radial = (p - pivot).normalize_or(Vec3::Y);
        let n = (Vec3::Y * up_bias + radial * (1.0 - up_bias)).normalize_or(Vec3::Y);
        [n.x, n.y, n.z]
    };

    for b in 0..style.blades {
        if out.triangle_count() + 3 > MAX_TRIS_PER_TILE {
            return;
        }
        let bseed = mix32(seed.wrapping_add((b as u32).wrapping_mul(0x9e37_79b9)));
        let jitter_a = (hash_u01(bseed) - 0.5) * (std::f32::consts::TAU / style.blades as f32) * 0.65;
        let angle = base_angle + (b as f32) * (std::f32::consts::TAU / style.blades as f32) + jitter_a;
        let (sin_a, cos_a) = angle.sin_cos();
        let out_dir = Vec3::new(cos_a, 0.0, sin_a);
        // Blade width tangent perpendicular to outward bend direction.
        let side = Vec3::new(-sin_a, 0.0, cos_a);

        let r_off = (0.18 + 0.52 * hash_u01(mix32(bseed ^ 0x1111))) * style.spread;
        let h_var = 0.78 + 0.40 * hash_u01(mix32(bseed ^ 0x2222));
        let h = style.height * h_var;
        let w0 = style.width * (0.45 + 0.15 * hash_u01(mix32(bseed ^ 0x3333)));
        let w1 = w0 * 0.62;
        let lean = h * style.droop * (0.75 + 0.45 * hash_u01(mix32(bseed ^ 0x4444)));

        let bend_dir = (out_dir * 0.76 + wind_dir * 0.24).normalize_or(out_dir);
        let root_c = Vec3::new(local_x, y0, local_z) + out_dir * r_off;
        let mid_c = root_c + Vec3::Y * (h * 0.54) + bend_dir * (lean * 0.34);
        let tip_p = root_c + Vec3::Y * h + bend_dir * lean;

        let p0 = root_c - side * w0;
        let p1 = root_c + side * w0;
        let p2 = mid_c - side * w1;
        let p3 = mid_c + side * w1;

        let base_idx = out.positions.len() as u32;
        out.positions.extend_from_slice(&[
            [p0.x, p0.y, p0.z],
            [p1.x, p1.y, p1.z],
            [p2.x, p2.y, p2.z],
            [p3.x, p3.y, p3.z],
            [tip_p.x, tip_p.y, tip_p.z],
        ]);
        out.normals.extend_from_slice(&[
            bent_normal(p0, 0.90),
            bent_normal(p1, 0.90),
            bent_normal(p2, 0.78),
            bent_normal(p3, 0.78),
            bent_normal(tip_p, 0.68),
        ]);
        out.colors
            .extend_from_slice(&[root_col, root_col, mid_col, mid_col, tip_col]);
        // Root uv.y = 1.0 (locked at h = 0), mid = 0.46, tip = 0.0 (full wind/shockwave bend).
        out.uvs.extend_from_slice(&[
            [0.0, 1.0],
            [1.0, 1.0],
            [0.0, 0.46],
            [1.0, 0.46],
            [0.5, 0.0],
        ]);
        out.uvs_b.extend_from_slice(&[
            [(p0.y - ground_y).max(0.0), h],
            [(p1.y - ground_y).max(0.0), h],
            [(p2.y - ground_y).max(0.0), h],
            [(p3.y - ground_y).max(0.0), h],
            [(tip_p.y - ground_y).max(0.0), h],
        ]);
        // 2-segment tapered blade: lower quad (2 tris) + upper tip triangle (1 tri) = 3 tris.
        out.indices.extend_from_slice(&[
            base_idx,
            base_idx + 1,
            base_idx + 3,
            base_idx,
            base_idx + 3,
            base_idx + 2,
            base_idx + 2,
            base_idx + 3,
            base_idx + 4,
        ]);
    }
}

/// Deterministically build all grass & wild verge weed geometry for tile `(tx, tz)`.
/// Vertices are expressed in tile-local XZ (`[0..TILE_SIZE]`) with world Y for crisp f32 precision.
#[cfg(test)]
pub fn build_tile_geometry(sim: &BlastRange, tx: i32, tz: i32) -> TileGeometry {
    build_ring_tile(sim, tx, tz, [0; 2], None, &Default::default())
}

// Thin the outer 16 m by a continuous probability at anchored world sites.
// Crossing a tile line changes only the entering and trailing edges.
fn edge_cover(pos: [i32; 2], edge: [i32; 2]) -> f32 {
    let mut density = 1.;
    for (x, side) in pos.into_iter().zip(edge) {
        let t = match side {
            -1 => x as f32 / TILE_SIZE as f32,
            1 => 1. - x as f32 / TILE_SIZE as f32,
            _ => continue,
        };
        density *= t * t * (3. - 2. * t);
    }
    density
}

fn build_ring_tile(
    sim: &BlastRange, tx: i32, tz: i32, edge: [i32; 2],
    fields: Option<&render::ground_survey::GroundSurvey>,
    groundings: &render::gas::sky_mask::Groundings,
) -> TileGeometry {
    let mut out = TileGeometry::default();
    let size = sim.size();
    let origin_x = tx * TILE_SIZE;
    let origin_z = tz * TILE_SIZE;
    if origin_x >= size[0] as i32
        || origin_z >= size[2] as i32
        || origin_x + TILE_SIZE <= 0
        || origin_z + TILE_SIZE <= 0
    {
        return out;
    }

    let layout = sim.layout.as_ref();
    let meadow = fields.is_some();
    let lo = Vec2::new(origin_x as f32, origin_z as f32);
    let pressure = groundings.tile(lo, lo + Vec2::splat(TILE_SIZE as f32));
    let step = if meadow { 5 } else { GRID_STEP };
    let cells = TILE_SIZE / step;

    for gz in 0..cells {
        for gx in 0..cells {
            // Visit every meadow site in a deterministic permutation so a
            // dense tile that reaches its budget has no straight cutoff.
            let (gx,gz) = if meadow {
                let key = ((gz*cells+gx)*683) % (cells*cells);
                (key%cells,key/cells)
            } else {
                (gx,gz)
            };
            if out.triangle_count() + 15 > MAX_TRIS_PER_TILE {
                return out;
            }
            let cell_x = tx * cells + gx;
            let cell_z = tz * cells + gz;
            let seed = hash2i(cell_x, cell_z, 0x6c8e_9cf5);
            // Use the entire stratum. A one-voxel inset on both sides
            // left unplantable 20 cm stripes down every surveyed slope.
            let inset = i32::from(!meadow);
            let sites = (step - 2 * inset) as u32;
            let jx = inset + (seed % sites) as i32;
            let jz = inset + ((seed >> 6) % sites) as i32;
            let wx = origin_x + gx * step + jx;
            let wz = origin_z + gz * step + jz;

            // The narrow expansion joints between the slabs expose soil.
            // Keep the entire firing apron and access aisles clear.
            if fields.is_some_and(|f| {
                let [cx, z, pitch, len] = f.apron;
                pitch > 0. && (wx as f32 - cx).abs() < pitch * 1.55
                    && (z-4.0..z+len+4.0).contains(&(wz as f32))
            }) {
                continue;
            }
            let bank = fields.is_some_and(|f| f.channel(wx, wz, 3, 2) > 0.22);
            let Some(sample) = validate_site(sim, wx, wz, bank, fields) else {
                continue;
            };

            let site = habitat(wx, wz);
            let border = border_proximity(sim, wx, sample.y, wz);
            let spawn_roll = hash_u01(mix32(seed ^ 0x7777_3333));
            let shelter = if sample.under_canopy { 0.65 } else { 0.0 };
            let verge = border.max(shelter) * (0.38 + 0.62 * site.verge);
            let fertility = if sample.mat == MAT_GRASS { 1.0 } else { 0.46 };
            let cover = if meadow { 0.24 + 0.72 * site.cover } else { site.cover };
            // Low ground cover follows the same wet margins and shelter
            // as the shrubs. Leave intermittent muddy gaps at the water.
            let mut ecology = Vec2::ZERO;
            let wet_grass = if let Some(fields) = fields {
                let moisture = fields.filtered(wx, wz, 2, 2);
                let forest = fields.filtered(wx, wz, 4, 0);
                let scree = fields.filtered(wx, wz, 4, 1);
                ecology = Vec2::new(moisture,forest);
                let growth = (moisture * 0.92).max(forest * 0.71) * (1.0 - 0.79 * scree);
                let seed_bed = 0.17 + site.clump * 0.35 + site.verge * 0.61;
                if bank { growth * seed_bed } else { growth * seed_bed * 0.72 }
            } else { 0. };
            let mut density = (cover * fertility).max(verge).max(wet_grass);
            let mut pocket = 0.;
            let mut pressed = 0.;
            if let Some(fields) = fields {
                let debris = fields.filtered(wx, wz, 4, 1);
                let turf = fields.filtered(wx, wz, 2, 0);
                // Keep the drivable area clear. A wheel-worn verge has gaps
                // over several metres, with taller tufts in sheltered bays.
                let shoulder = fields.filtered(wx, wz, 1, 0) * 144. - 64.;
                let wear = 2. + (1. - site.verge) * 6. + (1. - site.clump) * 11.;
                let rooted = ((shoulder - wear) / 12. + 0.42).clamp(0., 1.);
                pocket = seed_pocket(wx, wz, site.verge, ecology);
                let compacted = fields.service_wear(wx, wz);
                // Short, isolated tufts in the open, overlapping grass
                // in the same beds that support the persistent bunches.
                let filling = (0.18 + 0.64 * pocket + 0.49 * wet_grass).min(1.)
                    * (0.56 + 0.65 * site.bed());
                density = (stand_density(turf, density, wet_grass, pocket, debris, rooted)
                    * filling).min(1.) * (1. - compacted).powi(2);
                // Retain low sheltered tufts in damp pockets. The ongoing
                // response to passing vehicles belongs to foliage stamps.
                pressed = pressure(Vec3::new(wx as f32 + 0.5, sample.y as f32, wz as f32 + 0.5));
                density *= (1. - pressed) * (1. - pressed * (0.74 - 0.49 * pocket));
            }
            if spawn_roll >= density * edge_cover([wx - origin_x, wz - origin_z], edge) {
                continue;
            }

            let clump = (0.68 * site.cover + 0.32 * site.clump).max(verge);
            let trimmed = in_cleared_range_apron(layout, wx, wz);
            let sub_x = (wx - origin_x) as f32 + 0.5 + (hash_u01(mix32(seed ^ 0x101)) - 0.5) * 0.6;
            let sub_z = (wz - origin_z) as f32 + 0.5 + (hash_u01(mix32(seed ^ 0x202)) - 0.5) * 0.6;

            if let Some(fields) = fields {
                let at = Vec3::new(sub_x, sample.y as f32, sub_z);
                let growth = 0.36 * clump.max(wet_grass)
                    + 0.25 * pocket
                    + 0.15 * fields.filtered(wx, wz, 2, 0)
                    + 0.24 * site.bed();
                let site = MeadowSite {
                    clump: growth * (1. - 0.68 * pressed),
                    trimmed: (trimmed && border < 0.5) || pressed > 0.25,
                    seed,
                    ecology,
                };
                emit_meadow(&mut out, at, super::range_scrub::plant_grade(fields,wx,wz), site);
                out.tuft_count += 1;
                out.border_tuft_count += usize::from(border > 0.0);
                continue;
            }
            let style = choose_tuft_style(sample, clump, border, trimmed, seed);
            let before = out.triangle_count();
            emit_tuft(&mut out, sub_x, sample.y as f32, sub_z, style, seed);
            if out.triangle_count() > before {
                out.tuft_count += 1;
                if border > 0.0 {
                    out.border_tuft_count += 1;
                }
            }

            // Spend companion blades only on sheltered verges and dense patch cores.
            let companion = (0.80 * verge).max((clump - 0.72).max(0.0) * 0.65);
            if companion > 0.0 && out.triangle_count() + 15 <= MAX_TRIS_PER_TILE {
                let seed2 = mix32(seed ^ 0xb5ad_4ec1);
                if hash_u01(seed2) < companion {
                    let dx = if (seed2 & 1) == 0 { 3 } else { -3 };
                    let dz = if (seed2 & 2) == 0 { 3 } else { -3 };
                    let wx2 = wx + dx;
                    let wz2 = wz + dz;
                    if wx2 >= origin_x
                        && wx2 < origin_x + TILE_SIZE
                        && wz2 >= origin_z
                        && wz2 < origin_z + TILE_SIZE
                    {
                        if let Some(sample2) = validate_site(sim, wx2, wz2, false, None) {
                            let border2 = border_proximity(sim, wx2, sample2.y, wz2).max(border * 0.85);
                            let style2 = choose_tuft_style(sample2, clump, border2, trimmed, seed2);
                            let sub_x2 = (wx2 - origin_x) as f32 + 0.5;
                            let sub_z2 = (wz2 - origin_z) as f32 + 0.5;
                            let before2 = out.triangle_count();
                            emit_tuft(&mut out, sub_x2, sample2.y as f32, sub_z2, style2, seed2);
                            if out.triangle_count() > before2 {
                                out.tuft_count += 1;
                                out.border_tuft_count += usize::from(border2 > 0.0);
                            }
                        }
                    }
                }
            }
        }
    }

    out
}

/// Compute clamped camera ground focus `(x, z)` for both `Orthographic` and `Perspective` cameras.
pub(self) fn camera_focus_xz(
    camera: Option<(&Transform, &Projection)>,
    sim: &BlastRange,
) -> [f32; 2] {
    let size = sim.size();
    let max_x = size[0].saturating_sub(1) as f32;
    let max_z = size[2].saturating_sub(1) as f32;
    let ground_y = sim.ground_level() as f32;

    let Some((tr, proj)) = camera else {
        let f = focus(sim);
        return [
            (f[0] as f32).clamp(0.0, max_x),
            (f[2] as f32).clamp(0.0, max_z),
        ];
    };

    let eye = tr.translation;
    let forward = *tr.forward();
    let target = match proj {
        Projection::Perspective(_) => {
            let horiz = Vec3::new(forward.x, 0.0, forward.z);
            let horiz_len = horiz.length();
            let lead = if horiz_len <= 1e-4 {
                0.0
            } else if forward.y < -0.01 {
                let ground_dist = ((ground_y - eye.y) / forward.y).max(0.0);
                // Pull the centre towards the visible foothills when
                // flying higher. A constant 32 m lead placed the whole
                // detailed ring behind the near edge of a tactical view.
                let altitude = (eye.y - ground_y - 135.).clamp(0., 1200.);
                let lead = PERSPECTIVE_GRASS_LEAD + 0.62 * altitude;
                (ground_dist * horiz_len).clamp(0.0, lead)
            } else {
                PERSPECTIVE_GRASS_LEAD
            };
            let forward_xz = if horiz_len > 1e-4 {
                horiz / horiz_len
            } else {
                Vec3::ZERO
            };
            eye + forward_xz * lead
        }
        _ => {
            let dist = ((ground_y - eye.y) / forward.y.min(-0.01)).clamp(0.0, 40_000.0);
            eye + forward * dist
        }
    };

    [
        target.x.clamp(0.0, max_x),
        target.z.clamp(0.0, max_z),
    ]
}

/// Compute `(start_tx, start_tz, span_x, span_z)` of the bounded `<= 6×6` tile ring around `focus_xz`.
/// Rounding the anchor tile keeps `focus_xz` within `±0.5` tile (`±8 m`) of the ring's geometric center.
fn desired_tile_ring_bounds(
    focus_xz: [f32; 2],
    world_size: [u32; 3],
) -> Option<(i32, i32, i32, i32)> {
    if world_size[0] == 0 || world_size[2] == 0 {
        return None;
    }
    let max_tx = ((world_size[0] as i32 - 1) / TILE_SIZE).max(0);
    let max_tz = ((world_size[2] as i32 - 1) / TILE_SIZE).max(0);

    let span_x = (max_tx + 1).min(RING_SIDE);
    let span_z = (max_tz + 1).min(RING_SIDE);
    let anchor_tx = (focus_xz[0] / TILE_SIZE as f32).round() as i32;
    let anchor_tz = (focus_xz[1] / TILE_SIZE as f32).round() as i32;
    let start_tx = (anchor_tx - span_x / 2).clamp(0, (max_tx + 1 - span_x).max(0));
    let start_tz = (anchor_tz - span_z / 2).clamp(0, (max_tz + 1 - span_z).max(0));
    Some((start_tx, start_tz, span_x, span_z))
}

/// Geometric world-space XZ center (dm) of `desired_tile_ring(focus_xz, world_size)`.
/// For a full `6×6` ring (`960 × 960 dm`), all four tile boundaries lie exactly `480 dm`
/// from this center so the `420..480 dm` fade disc stays strictly inscribed inside the live ring.
pub(self) fn tile_ring_center_xz(focus_xz: [f32; 2], world_size: [u32; 3]) -> [f32; 2] {
    let Some((start_tx, start_tz, span_x, span_z)) =
        desired_tile_ring_bounds(focus_xz, world_size)
    else {
        return focus_xz;
    };
    [
        (start_tx as f32 + span_x as f32 * 0.5) * TILE_SIZE as f32,
        (start_tz as f32 + span_z as f32 * 0.5) * TILE_SIZE as f32,
    ]
}

/// Compute the bounded `<= 36` tile coordinates (`6×6` ring) around `focus_xz`, clamped to map bounds.
pub fn desired_tile_ring(focus_xz: [f32; 2], world_size: [u32; 3]) -> Vec<[i32; 2]> {
    let Some((start_tx, start_tz, span_x, span_z)) =
        desired_tile_ring_bounds(focus_xz, world_size)
    else {
        return Vec::new();
    };

    let mut coords = Vec::with_capacity((span_x * span_z) as usize);
    for tz in start_tz..start_tz + span_z {
        for tx in start_tx..start_tx + span_x {
            coords.push([tx, tz]);
        }
    }
    coords
}

/// Shared PBR material for all grass tiles (`AlphaMode::Opaque`, unflipped upward normals, `cull_mode: None`).
fn grass_material() -> StandardMaterial {
    StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.80,
        reflectance: 0.22,
        double_sided: false,
        cull_mode: None,
        alpha_mode: AlphaMode::Opaque,
        ..default()
    }
}

fn despawn_all_tiles(commands: &mut Commands, field: &mut GrassField, meshes: &mut Assets<Mesh>) {
    for (_, rec) in std::mem::take(&mut field.tiles) {
        commands.entity(rec.entity).despawn();
        if let Some(mesh) = rec.mesh {
            meshes.remove(mesh.id());
        }
    }
}

fn set_tiles_visibility(
    visible: bool,
    field: &mut GrassField,
    tile_vis: &mut Query<&mut Visibility, With<GrassTile>>,
) {
    if field.visible == visible {
        return;
    }
    let target = if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for mut vis in tile_vis.iter_mut() {
        *vis = target;
    }
    field.visible = visible;
}

/// Synchronize the bounded `6×6` ring of batched 3D grass tiles with camera focus,
/// terrain destruction edits, generation resets, and quality/visibility gates.
#[allow(clippy::too_many_arguments)]
fn sync_grass(
    mut commands: Commands,
    scene: Res<Scene>,
    gas: Res<GasInput>,
    stream: Option<Res<streaming::Streaming>>,
    lab: Option<Res<laboratory::Laboratory>>,
    camera: Query<(&Transform, &Projection), (With<GasCamera>, Without<GrassTile>)>,
    mut tile_vis: Query<&mut Visibility, With<GrassTile>>,
    mut field: ResMut<GrassField>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<FoliageMaterial>>,
    mut foliage: Option<ResMut<FoliageShared>>,
    mut buffers: Option<ResMut<Assets<ShaderBuffer>>>,
    mut images: Option<ResMut<Assets<Image>>>,
) {
    // 1. Cleanly despawn everything on scene generation reset (map switch / restart).
    if field.generation != Some(scene.generation) {
        despawn_all_tiles(&mut commands, &mut field, &mut meshes);
        let meadow = gas.ground_survey.is_some();
        if field.meadow != meadow {
            field.material = None;
            field.meadow = meadow;
        }
        field.generation = Some(scene.generation);
        field.last_world_mutation_epoch = scene.sim.world.mutation_epoch();
        field.last_terrain_revision = gas.terrain_revision;
        field.last_removed = scene.sim.removed;
        field.last_tick = scene.sim.tick;
        field.visible = true;
    }

    // 2. Quality & visibility gates: hide cleanly when disabled, in metric mode, or zoomed out.
    let coverage = stream.as_deref().map_or(1., |s| {
        s.meadow_coverage
            .filter(|_| field.meadow)
            .unwrap_or(if s.props_suspended { 0. } else { 1. })
    });
    let stream_loading = stream.as_deref().is_some_and(|s| s.loading());
    let metric_active = lab.as_deref().is_some_and(|l| l.metric_mode() > 0)
        || gas.params.look.y > 0.5;
    let enabled = gas.terrain_valid
        && !stream_loading
        && coverage > 0.
        && !metric_active
        && gas.params.world_quality.x > 0.5;

    if !enabled {
        set_tiles_visibility(false, &mut field, &mut tile_vis);
        return;
    }
    let was_visible = field.visible;
    set_tiles_visibility(true, &mut field, &mut tile_vis);

    let supports = gas.sky_mask.groundings();
    let previous = std::mem::replace(&mut field.groundings, supports.clone());
    supports.changes(&previous, |lo, hi| field.mark_dirty_bounds(lo, hi));

    // 3. Detect terrain edits / cratering and mark affected tiles dirty.
    // Pure unit-occupancy updates (`moving::finish_occupancy`, m = 15) bump
    // `gas.terrain_revision` without mutating any `sim.world` voxel read by grass.
    let world_epoch = scene.sim.world.mutation_epoch();
    let world_mutated = world_epoch != field.last_world_mutation_epoch
        || scene.sim.removed != field.last_removed
        || !scene.sim.world.edits().is_empty();
    if !world_mutated {
        field.last_terrain_revision = gas.terrain_revision;
    } else {
        let mut marked_dirty = false;
        if !was_visible {
            for rec in field.tiles.values_mut() {
                rec.dirty = true;
            }
            marked_dirty = true;
        }
        if !scene.sim.world.edits().is_empty() {
            for edit in scene.sim.world.edits() {
                field.mark_dirty_world_pos(edit.x as i32, edit.z as i32);
            }
            marked_dirty = true;
        }
        if gas.terrain_revision != field.last_terrain_revision {
            let dirty_words: usize = gas.terrain_dirty.iter().map(|r| r.len()).sum();
            if !gas.terrain_dirty.is_empty() && dirty_words <= 16_384 && gas.window.dims[0] > 0 {
                let w = gas.window;
                for span in &gas.terrain_dirty {
                    for word_idx in span.clone() {
                        let p0 = w.position(word_idx * 8);
                        field.mark_dirty_bounds([p0[0], p0[2]], [p0[0] + 7, p0[2]]);
                    }
                }
            } else {
                for rec in field.tiles.values_mut() {
                    rec.dirty = true;
                }
            }
            marked_dirty = true;
        }
        if !marked_dirty {
            for rec in field.tiles.values_mut() {
                rec.dirty = true;
            }
        }
        field.last_world_mutation_epoch = world_epoch;
        field.last_terrain_revision = gas.terrain_revision;
        field.last_removed = scene.sim.removed;
    }
    field.last_tick = scene.sim.tick;

    // 4. Compute desired 6×6 ring around camera focus and evict out-of-ring tiles.
    let cam_ref = camera.iter().next();
    let focus_xz = camera_focus_xz(cam_ref, &scene.sim);
    let ring_center_xz = tile_ring_center_xz(focus_xz, scene.sim.size());
    if let Some(shared) = foliage.as_deref_mut() {
        shared.set_ring_center_xz(ring_center_xz);
    }
    let desired = desired_tile_ring(focus_xz, scene.sim.size());
    let desired_set: BTreeSet<[i32; 2]> = desired.iter().copied().collect();
    let meadow = field.meadow;
    let start = desired.first().copied().unwrap_or_default();
    let edge_of = |coord: [i32; 2]| -> [i32; 2] {
        std::array::from_fn(|axis| {
            if !meadow { return 0; }
            let at = coord[axis] - start[axis];
            i32::from(at == RING_SIDE - 1) - i32::from(at == 0)
        })
    };
    for (&coord, tile) in &mut field.tiles {
        tile.dirty |= tile.edge != edge_of(coord);
    }

    let to_remove: Vec<[i32; 2]> = field
        .tiles
        .keys()
        .copied()
        .filter(|coord| !desired_set.contains(coord))
        .collect();
    for coord in to_remove {
        if let Some(rec) = field.tiles.remove(&coord) {
            commands.entity(rec.entity).despawn();
            if let Some(mesh) = rec.mesh {
                meshes.remove(mesh.id());
            }
        }
    }

    // 5. Gather missing or dirty tiles, prioritized closest-first to camera focus.
    let mut pending: Vec<([i32; 2], f32)> = desired
        .into_iter()
        .filter(|coord| {
            field
                .tiles
                .get(coord)
                .is_none_or(|rec| rec.dirty)
        })
        .map(|coord| {
            let cx = (coord[0] * TILE_SIZE + TILE_SIZE / 2) as f32;
            let cz = (coord[1] * TILE_SIZE + TILE_SIZE / 2) as f32;
            let dx = cx - focus_xz[0];
            let dz = cz - focus_xz[1];
            (coord, dx * dx + dz * dz)
        })
        .collect();
    // A zoom along the same ray often leaves every tile clean. Refresh
    // both depth and colour even when there is no mesh work this frame.
    let alpha = MEADOW_MASK + (1. - MEADOW_MASK) * coverage;
    if let Some(handle) = field.material.as_ref().filter(|_| meadow) {
        if materials.get(handle).is_some_and(|m| m.base.base_color.alpha() != alpha) {
            if let Some(mut mat) = materials.get_mut(handle) {
                mat.base.base_color = mat.base.base_color.with_alpha(alpha);
            }
        }
    }
    if pending.is_empty() {
        return;
    }
    pending.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    // Build ALL visible tiles immediately on frame 0 when paused or capturing;
    // amortize during live interactive pan.
    let budget = if scene.paused || scene.out.is_some() {
        MAX_TILES
    } else {
        LIVE_BUILD_BUDGET
    };

    let shared_mat = field
        .material
        .get_or_insert_with(|| {
            let mut mat = grass_material();
            let mut layer = FoliageLayer::GrassBlades;
            if let (true, Some(imgs)) = (meadow, images.as_mut()) {
                let rgba: &[u8; 5_592_404] = include_bytes!(
                    "../../../../../data/asset-studio/world/range-meadow.rgba"
                );
                let mut atlas = render::tex::tile_image(render::look::Tile {
                    size: 1024, mips: 11, rgba: detail_sprays(rgba),
                }, true);
                if let bevy::image::ImageSampler::Descriptor(sampler) = &mut atlas.sampler {
                    // Resolve the small *height* of a spray in a grazing view.
                    sampler.anisotropy_clamp = 2;
                }
                mat.base_color_texture = Some(imgs.add(atlas));
                mat.double_sided = false;
                mat.perceptual_roughness = 0.96;
                mat.reflectance = 0.05;
                mat.alpha_mode = AlphaMode::Mask(MEADOW_MASK);
                mat.base_color = mat.base_color.with_alpha(alpha);
                layer = FoliageLayer::GrassMeadow;
            }
            make_foliage_material(
                layer,
                mat,
                scene.sim.layout.as_ref(),
                &gas,
                foliage.as_deref_mut(),
                &mut materials,
                buffers.as_deref_mut(),
            )
        })
        .clone();

    for (coord, _) in pending.into_iter().take(budget) {
        let edge = edge_of(coord);
        let geom = build_ring_tile(
            &scene.sim, coord[0], coord[1], edge, gas.ground_survey.as_deref(), supports,
        );
        let tris = geom.triangle_count();
        let tufts = geom.tuft_count;
        // Bevy cannot allocate a zero-byte mesh. Keep the ring entry so a
        // bare tile is cached and can become grassy again after an edit.
        let mesh_handle = (tris != 0).then(|| meshes.add(geom.into_mesh()));

        if let Some(existing) = field.tiles.get_mut(&coord) {
            let old_mesh = std::mem::replace(&mut existing.mesh, mesh_handle.clone());
            if let Some(mesh) = old_mesh {
                meshes.remove(mesh.id());
            }
            existing.triangles = tris;
            existing.tufts = tufts;
            existing.edge = edge;
            existing.dirty = false;
            let mut entity = commands.entity(existing.entity);
            if let Some(mesh) = mesh_handle {
                entity.insert((Mesh3d(mesh), Visibility::Inherited));
            } else {
                entity.remove::<Mesh3d>();
            }
        } else {
            let origin = Vec3::new((coord[0] * TILE_SIZE) as f32, 0.0, (coord[1] * TILE_SIZE) as f32);
            let mut tile = commands
                .spawn((
                    GrassTile { coord },
                    MeshMaterial3d(shared_mat.clone()),
                    Transform::from_translation(origin),
                    Visibility::Inherited,
                    NotShadowCaster,
                ));
            if let Some(mesh) = mesh_handle.clone() {
                tile.insert(Mesh3d(mesh));
            }
            let entity = tile.id();
            field.tiles.insert(
                coord,
                TileRecord {
                    edge,
                    entity,
                    mesh: mesh_handle,
                    triangles: tris,
                    tufts,
                    dirty: false,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modding::range::{RangeBlock, RangeLayout};
    use voxel::Edit;

    #[test]
    fn seed_pockets_are_continuous_across_tiles_with_wetter_margins() {
        let mut gaps = 0;
        let mut thick = 0;
        let mut edges = [0.; 2];
        for x in (2960..3690).step_by(5) {
            for z in (3390..4500).step_by(5) {
                let bed = |x, ecology| seed_pocket(x, z, habitat(x, z).verge, ecology);
                let dry = bed(x, Vec2::ZERO);
                assert!(bed(x, Vec2::X) >= dry);
                gaps += usize::from(dry < 0.1);
                thick += usize::from(dry > 0.9);
                edges[0] += (dry - bed(x + 2, Vec2::ZERO)).abs();
                edges[1] += (dry - bed(x + 25, Vec2::ZERO)).abs();
            }
        }
        assert!(gaps > 4000 && thick > 2000);
        assert!(edges[0] < edges[1] * 0.5);
    }

    #[test]
    fn perennial_beds_have_soft_edges_across_both_grids() {
        let mut counts = [0; 3];
        for z in (0..960).step_by(7) {
            for x in [159, 319, 479, 639, 799] {
                let a = habitat(x, z).bed();
                let b = habitat(x + 1, z).bed();
                // Two smoothstep derivatives, maximum 1.5 each.
                assert!((a - b).abs() < 2.26 / (28. * 0.44));
                counts[if a < 0.1 { 0 } else if a > 0.9 { 2 } else { 1 }] += 1;
            }
        }
        assert!(counts.into_iter().all(|n| n > 60));
    }

    #[test]
    fn connected_dry_coverage_thins_at_scree_and_worn_shoulders() {
        let d = |t, p, s, w| stand_density(t, 0.20, 0., p, s, w);
        assert!(d(0.9, 0., 0., 1.) > 0.20);
        assert!(d(0.9, 1., 0., 1.) > 0.80);
        assert!(d(0.9, 1., 1., 1.) < 0.15);
        assert!(d(0.9, 1., 0., 0.) < 0.03);
        assert!(d(0.1, 0.5, 0., 1.) < d(0.8, 0.5, 0., 1.));
    }

    #[test]
    fn meadow_sprays_stay_in_one_atlas_cell_and_follow_the_footing() {
        let root = Vec3::new(77.0, 320.0, 65.0);
        let grade = Vec2::new(0.35,-0.52);
        let mut kinds = [false; 8];
        for seed in 0..512 {
            let mut geo = TileGeometry::default();
            let ecology = [Vec2::ZERO, Vec2::X, Vec2::Y][seed as usize % 3];
            let site = MeadowSite { clump: 0.68, trimmed: false, seed, ecology };
            emit_meadow_shape::<false>(&mut geo, root, grade, site);
            assert!(matches!(geo.triangle_count(), 6 | 12));
            assert!(geo.indices.iter().all(|i| (*i as usize) < geo.positions.len()));
            let island = |[u,v]:[f32;2]| (4.*u) as usize + 4*(2.*v) as usize;
            let chosen = island(geo.uvs[0]);
            kinds[chosen] = true;
            for (p,uv) in geo.positions.iter().zip(&geo.uvs) {
                assert_eq!(island(*uv),chosen);
                let d = Vec3::from_array(*p) - root;
                if (uv[1] * 2.).fract() > 0.9 {
                    assert!(d.y < grade.dot(d.xz()));
                }
            }
        }
        assert!(kinds.into_iter().all(|seen| seen));
    }

    #[test]
    fn wet_rosettes_need_a_retaining_shelf_and_a_real_seep() {
        let mut sedge = 0;
        let mut fern = 0;
        let mut sage = 0;
        for seed in 0..1536 {
            let at = |wet, forest, slope| meadow_species(MeadowSite {
                seed, clump: 0.66, ecology: Vec2::new(wet, forest), trimmed: false,
            }, Vec2::X * slope);
            // Dry toe above the southern apron. Do not spread broad cards
            // edge-on across the fall line or drain the patches on the flat.
            assert!(at(0.11, 0.0, 0.70) < 4);
            let dry = at(0.11, 0.03, 0.12);
            assert!(!matches!(dry, 4 | 7));
            sage += usize::from(dry == 6);
            sedge += usize::from(at(0.78, 0.01, 0.12) == 7);
            fern += usize::from(at(0.31, 0.86, 0.22) == 4);
            assert!(at(1., 1., 0.87) < 4);
        }
        assert!(sage > 36 && sedge > 380 && fern > 480);
    }

    #[test]
    fn shelf_plants_follow_deposits_and_avoid_clean_rock() {
        let map = world_quality::built_in();
        let mut pockets = 0;
        let mut bare = 0;
        for z in (16..2544).step_by(16) {
            for x in (7600..9976).step_by(16) {
                let v = shelf_vegetation(map, x, z);
                assert!((0.0..=1.0).contains(&v));
                if v > 0.12 {
                    pockets += 1;
                    assert!(map.channel(x,z,2,1) < 0.75);
                    assert!(super::super::range_scrub::plant_grade(map, x, z).length_squared() < 0.29);
                }
                if map.channel(x,z,2,1) > 0.95 {
                    assert_eq!(v, 0.);
                    bare += 1;
                }
            }
        }
        assert!(pockets > 900 && bare > 2000, "{pockets} pockets, {bare} bare");
    }

    #[test]
    fn dry_meadow_uses_one_crown_and_two_finer_stems_per_ground_site() {
        // Sample a patch of the same stratified 0.5 m grid as build_ring_tile.
        // Terrain light and the presence of outer horizon planes have no role.
        let root = Vec3::new(80., 80., 80.);
        let mut tested = 0;
        for gz in 0..16 {
            for gx in 0..16 {
                let site = MeadowSite {
                    clump: 0.43, trimmed: false, ecology: Vec2::ZERO,
                    seed: hash2i(gx, gz, 0x6c8e_9cf5),
                };
                let species = meadow_species(site, Vec2::ZERO);
                if !matches!(species, 0 | 3) {
                    continue;
                }
                let mut geo = TileGeometry::default();
                emit_meadow(&mut geo, root, Vec2::ZERO, site);
                assert_eq!(geo.positions.len(), 12);
                assert_eq!(geo.triangle_count(), 6);
                assert_eq!(geo.uvs_b.len(), geo.positions.len());
                let mut used = [0; 4];
                for quad in geo.uvs.chunks_exact(4) {
                    let index = (4. * quad[0][0]) as usize;
                    used[index] += 1;
                    assert!(quad.iter().all(|&[u,v]| (4.*u) as usize == index && v < 0.5));
                }
                assert_eq!(used[species as usize], 1);
                assert_eq!([used[1], used[2]], [1, 1]);
                for tri in geo.indices.chunks_exact(3) {
                    let p = |i: usize| Vec3::from_array(geo.positions[tri[i] as usize]);
                    assert!((p(1)-p(0)).cross(p(2)-p(0)).length_squared() > 0.001);
                }
                tested += 1;
            }
        }
        assert!(tested > 90);
    }

    #[test]
    fn arched_meadow_preserves_root_contact_uv_island_and_triangle_cost() {
        let root = Vec3::new(77., 320., 65.);
        let mut shaped = [false; 4];
        for seed in 0..512 {
            let grade = [Vec2::ZERO, Vec2::new(0.34, -0.5), Vec2::new(-0.2, 0.7)][seed as usize % 3];
            let site = MeadowSite {
                clump: 0.68,
                trimmed: seed % 2 == 0,
                seed,
                ecology: [Vec2::ZERO, Vec2::Y, Vec2::X][seed as usize % 3],
            };
            let mut fan = TileGeometry::default();
            let mut old = TileGeometry::default();
            emit_meadow(&mut fan, root, grade, site);
            emit_meadow_shape::<false>(&mut old, root, grade, site);
            assert_eq!(fan.indices, old.indices);
            assert_eq!(fan.positions.len(), old.positions.len());
            if fan.triangle_count() == 6 {
                // Three crossing sprays still fit the old mesh budget.
                // Each must sample one card, with fine secondary stems
                // distinct from the main bunch.
                let species = meadow_species(site, grade);
                assert!(species < 4);
                for (i, uv) in fan.uvs.chunks_exact(4).enumerate() {
                    let card = (4. * uv[0][0]) as u32;
                    if i == 0 {
                        assert_eq!(card, species);
                    } else {
                        assert!(matches!(card, 1 | 2));
                    }
                    if i == 1 {
                        assert_ne!(card, species);
                    }
                    assert!(uv.iter().all(|[u,v]| (4. * u) as u32 == card && *v < 0.5));
                    let d = |k| Vec3::from_array(fan.positions[i * 4 + k]) - root;
                    let above = |p: Vec3| p.y - grade.dot(p.xz());
                    for k in [0, 2] {
                        assert!((above(d(k)) + 0.51).abs() < 0.0001);
                        assert_eq!(fan.uvs_b[i * 4 + k][0], 0.);
                        assert!(above(d(k + 1)) > 0.);
                    }
                    let foot = (d(0) + d(2)) * 0.5;
                    let tip = (d(1) + d(3)) * 0.5;
                    let emergence = foot.lerp(tip, 0.51 / fan.uvs_b[i * 4][1]);
                    assert!(emergence.xz().length() < 0.0001);
                }
                assert!(fan.normals.iter().all(|&n| Vec3::from_array(n).is_normalized()));
                continue;
            }
            assert_eq!(fan.triangle_count(), 12);
            let island = |[u,v]:[f32;2]| (4.*u) as usize + 4*(2.*v) as usize;
            let chosen = island(old.uvs[0]);
            shaped[chosen-4] = true;
            assert!(fan.uvs.iter().all(|uv| island(*uv) == chosen));
            assert!(fan.normals.iter().all(|&n| Vec3::from_array(n).is_normalized()));
            for (stalk, uv) in fan.positions.chunks_exact(6).zip(fan.uvs.chunks_exact(6)) {
                let offsets = |i: usize| Vec3::from_array(stalk[i]) - root;
                // The texture may be mirrored. Its stem must emerge from
                // the 0.05..0.42 dm root cluster for either orientation.
                let a = (uv[0][0] * 4.).fract();
                let b = (uv[1][0] * 4.).fract();
                let t = (SHOOT_STEM_U[chosen - 4] - a) / (b - a);
                let radius = offsets(0).lerp(offsets(1), t).xz().length();
                assert!((0.049..=0.421).contains(&radius), "detached stem {seed}");
                for i in [0, 1] {
                    let d = offsets(i);
                    assert!((d.y - grade.dot(d.xz()) + 0.51).abs() < 0.0001);
                }
                let centre = |row: usize| (offsets(row) + offsets(row + 1)) * 0.5;
                let chord = (centre(0) + centre(4)) * 0.5;
                let apex = centre(2) - chord;
                assert!(apex.y - grade.dot(apex.xz()) > 0.10, "lost arch {seed}");
            }
            for tri in fan.indices.chunks_exact(3) {
                let v = |i: usize| Vec3::from_array(fan.positions[tri[i] as usize]);
                let cross = (v(1)-v(0)).cross(v(2)-v(0));
                assert!(cross.length_squared() > 0.001);
            }
        }
        assert!(shaped.into_iter().all(|seen| seen));
    }

    #[test]
    fn projected_blades_fade_without_recoloring_the_source() {
        let src = include_bytes!("../../../../../data/asset-studio/world/range-meadow.rgba");
        let filtered = detail_sprays(src);
        let mut start = 0;
        let cov0 = foliage_ext::measure_mip_coverage(src, 1024, 0, 0.42);
        for i in 0..11 {
            let end = start + (1024 >> i) * (1024 >> i) * 4;
            if i == 0 {
                assert_eq!(src[start..end], filtered[start..end]);
            }
            for (p, q) in src[start..end]
                .chunks_exact(4)
                .zip(filtered[start..end].chunks_exact(4))
            {
                assert_eq!(&p[..3], &q[..3]);
            }
            if (1..=5).contains(&i) {
                let c_out = foliage_ext::measure_mip_coverage(&filtered, 1024, i, 0.42);
                assert!(
                    (c_out - cov0).abs() < 0.06,
                    "mip {i} coverage drift: cov0={cov0:.4} castano={c_out:.4}"
                );
            }
            start = end;
        }
        assert_eq!(start, src.len());
        // Paired with smooth 42..48 m radial ring-edge fade in FoliageExt.
        let env = foliage_ext::FoliageEnv::for_layer(
            FoliageLayer::GrassMeadow,
            BiomeKind::ProvingGround,
            0.0,
            [1000.0, 1000.0],
            [Vec4::ZERO; 8],
            [Vec4::ZERO; 2],
        );
        assert_eq!(env.ring_fade, Vec4::new(1000.0, 1000.0, 420.0, 480.0));
    }

    #[test]
    fn ring_fades_both_sides_and_corners_only() {
        assert_eq!(edge_cover([0, 0], [0, 0]), 1.0);
        assert_eq!(edge_cover([0, 30], [-1, 0]), 0.0);
        assert_eq!(edge_cover([80, 80], [-1, 1]), 0.25);
        assert_eq!(edge_cover([160, 90], [1, 0]), 0.0);
        assert_eq!(edge_cover([160, 0], [-1, 1]), 1.0);
    }

    fn test_layout(blocks: Vec<RangeBlock>) -> RangeLayout {
        let mut layout = RangeLayout::from_ron(include_str!("../../../../../data/fixture-turn.ron"))
            .expect("fixture-turn layout");
        layout.battle = false;
        layout.gun_point = true;
        layout.ground_level = 32;
        layout.procedural_relief = false;
        layout.authored_surface = false;
        layout.clear_min = [0, 0];
        layout.clear_max = [200, 200];
        layout.roads.clear();
        layout.blocks = blocks;
        layout.units.clear();
        layout.gun = [384, 32, 384];
        layout.target = [500, 32, 384];
        layout.zones.clear();
        layout.forest_regions = Some(Vec::new());
        layout
    }

    fn flush_all(sim: &mut BlastRange) {
        while sim.world.queued() > 0 {
            let _ = sim.world.flush();
        }
    }

    fn make_sim(blocks: Vec<RangeBlock>) -> BlastRange {
        BlastRange::with_layout(config(false, false), test_layout(blocks)).expect("grass test sim")
    }

    fn test_scene(sim: BlastRange) -> Scene {
        Scene {
            sim,
            generation: 0,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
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
            skip_delta: false,
            notice: String::new(),
        }
    }

    #[test]
    fn grass_habitat_has_open_clearings_and_correlated_dense_patches() {
        let mut bare = 0;
        let mut dense = 0;
        let mut near_delta = 0.0;
        let mut far_delta = 0.0;
        for z in 0..128 {
            for x in 0..128 {
                let (x, z) = (x * 32, z * 32);
                let h = habitat(x, z);
                assert!((0.0..=1.0).contains(&h.cover));
                bare += usize::from(h.cover == 0.0);
                dense += usize::from(h.cover > 0.75);
                near_delta += (h.cover - habitat(x + GRID_STEP, z).cover).abs();
                far_delta += (h.cover - habitat(x + 380, z).cover).abs();
            }
        }
        assert!(bare > 1600 && dense > 600, "bare={bare} dense={dense}");
        assert!(near_delta * 3.0 < far_delta);
    }

    #[test]
    fn grass_tile_geometry_valid_on_natural_meadow_and_empty_on_concrete_road_water_cliff() {
        // 1. Natural meadow grass tile (`mat == 7`): non-zero tufts, valid finite unit normals,
        //    valid indices, bounded triangle count, and 100% deterministic output.
        let meadow_sim = make_sim(vec![]);
        let g1 = build_tile_geometry(&meadow_sim, 0, 0);
        let g2 = build_tile_geometry(&meadow_sim, 0, 0);
        assert_eq!(g1.positions, g2.positions, "tile geometry must be 100% deterministic");
        assert_eq!(g1.normals, g2.normals);
        assert_eq!(g1.colors, g2.colors);
        assert_eq!(g1.indices, g2.indices);
        assert!(g1.tuft_count >= 150, "expected dense meadow tufts, got {}", g1.tuft_count);
        assert!(g1.triangle_count() > 0 && g1.triangle_count() <= MAX_TRIS_PER_TILE);
        assert_eq!(g1.positions.len(), g1.normals.len());
        assert_eq!(g1.positions.len(), g1.colors.len());
        assert_eq!(g1.indices.len() % 3, 0);
        for &idx in &g1.indices {
            assert!((idx as usize) < g1.positions.len(), "index out of bounds");
        }
        for n in &g1.normals {
            let v = Vec3::from_array(*n);
            assert!(v.is_finite(), "normal must be finite: {n:?}");
            assert!((v.length() - 1.0).abs() < 1e-4, "normal must be unit length: {n:?}");
            assert!(v.y >= 0.65, "spherical-bent normal must be upward-biased: {n:?}");
        }
        for c in &g1.colors {
            assert!(c.iter().all(|ch| ch.is_finite() && *ch >= 0.0 && *ch <= 1.0));
        }

        // 2. Concrete pad covering entire tile (0..160, 0..160) -> 0 tufts.
        let concrete_sim = make_sim(vec![RangeBlock {
            min: [0, 30, 0],
            max: [160, 32, 160],
            material: MAT_CONCRETE,
        }]);
        let g_concrete = build_tile_geometry(&concrete_sim, 0, 0);
        assert_eq!(g_concrete.tuft_count, 0, "concrete must spawn 0 grass tufts");

        // 3. Road/gravel covering entire tile (`mat == 8`) -> 0 tufts.
        let road_sim = make_sim(vec![RangeBlock {
            min: [0, 30, 0],
            max: [160, 32, 160],
            material: MAT_ROAD_SAND,
        }]);
        let g_road = build_tile_geometry(&road_sim, 0, 0);
        assert_eq!(g_road.tuft_count, 0, "road/gravel must spawn 0 grass tufts");

        // 4. Water-submerged meadow -> 0 tufts.
        let mut water_sim = make_sim(vec![]);
        for z in 0..160u32 {
            for x in 0..160u32 {
                let _ = water_sim.water.edit_volume([x, 32, z], true);
            }
        }
        let g_water = build_tile_geometry(&water_sim, 0, 0);
        assert_eq!(g_water.tuft_count, 0, "submerged water cells must spawn 0 grass tufts");

        // 5. Steep grassy cliff ridges (`dy = 3` per voxel step) across tile -> 0 tufts.
        let mut cliff_sim = make_sim(vec![]);
        for z in 0..160u32 {
            for x in 0..160u32 {
                if (x & 1) == 1 {
                    for y in 32..35u32 {
                        cliff_sim.world.queue_edit(Edit::put(x, y, z, MAT_GRASS));
                    }
                }
            }
        }
        flush_all(&mut cliff_sim);
        let g_cliff = build_tile_geometry(&cliff_sim, 0, 0);
        assert_eq!(g_cliff.tuft_count, 0, "steep cliffs (slope > 1) must spawn 0 grass tufts");
    }

    #[test]
    fn grass_border_weed_density_and_height_boost_next_to_concrete_edges() {
        // Open meadow vs meadow crossed by a narrow concrete kerb strip (x in 76..84).
        let open_sim = make_sim(vec![]);
        let border_sim = make_sim(vec![RangeBlock {
            min: [76, 30, 0],
            max: [84, 34, 160],
            material: MAT_CONCRETE,
        }]);

        let g_open = build_tile_geometry(&open_sim, 0, 0);
        let g_border = build_tile_geometry(&border_sim, 0, 0);

        assert_eq!(g_open.border_tuft_count, 0, "open meadow has no architectural borders");
        assert!(
            g_border.border_tuft_count >= 25,
            "expected substantial border weed tufts along concrete kerb, got {}",
            g_border.border_tuft_count
        );

        // Verify average peak height near the concrete border exceeds open meadow grass height.
        let max_y_in_band = |g: &TileGeometry, lo_x: f32, hi_x: f32| -> f32 {
            g.positions
                .iter()
                .filter(|p| p[0] >= lo_x && p[0] <= hi_x)
                .map(|p| p[1])
                .fold(0.0f32, f32::max)
        };
        let open_peak = max_y_in_band(&g_open, 60.0, 75.0);
        let border_peak = max_y_in_band(&g_border, 60.0, 75.0);
        assert!(
            border_peak > open_peak + 0.35,
            "border wild weeds should grow taller than open meadow ({border_peak:.2} vs {open_peak:.2})"
        );
    }

    #[test]
    fn grass_dirty_tile_clearing_removes_tufts_inside_crater() {
        let mut sim = make_sim(vec![]);
        let before = build_tile_geometry(&sim, 0, 0);
        assert!(before.tuft_count > 100);

        // Count vertices inside the interior of a 40×40 voxel crater zone [60..100, 60..100]
        // (inset by 5 voxels so tips of surviving rim tufts outside the crater do not overlap).
        let in_crater = |g: &TileGeometry| -> usize {
            g.positions
                .iter()
                .filter(|p| p[0] >= 65.0 && p[0] <= 95.0 && p[2] >= 65.0 && p[2] <= 95.0)
                .count()
        };
        assert!(in_crater(&before) > 0, "crater zone must initially have grass");

        // Dig a crater through the turf & subsoil (`y in 28..32`) and flush all edits.
        for z in 60..100u32 {
            for x in 60..100u32 {
                for y in 28..32u32 {
                    sim.world.queue_edit(Edit::dig(x, y, z));
                }
            }
        }
        flush_all(&mut sim);

        let after = build_tile_geometry(&sim, 0, 0);
        assert_eq!(
            in_crater(&after),
            0,
            "all grass inside cratered/excavated cells must be cleared on rebuild"
        );
        assert!(
            after.tuft_count < before.tuft_count,
            "total tuft count must drop after cratering"
        );

        // Also verify ECS `sync_grass` automatically detects edits and rebuilds the tile mesh.
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<Mesh>();
        app.init_asset::<StandardMaterial>();
        app.insert_resource(test_scene(make_sim(vec![])));
        let mut gas = GasInput::default();
        gas.terrain_valid = true;
        gas.params.world_quality.x = 1.0;
        app.insert_resource(gas);
        app.add_plugins(plugin);
        app.update();
        let tris_before = app.world().resource::<GrassField>().total_triangles();
        assert!(tris_before > 0);
        {
            let mut sc = app.world_mut().resource_mut::<Scene>();
            for z in 60..100u32 {
                for x in 60..100u32 {
                    for y in 30..32u32 {
                        sc.sim.world.queue_edit(Edit::dig(x, y, z));
                    }
                }
            }
            flush_all(&mut sc.sim);
        }
        app.update();
        let tris_after = app.world().resource::<GrassField>().total_triangles();
        assert_eq!(
            app.world().resource::<Assets<Mesh>>().len(),
            app.world().resource::<GrassField>().tile_count(),
            "rebuilding a dirty tile must release its previous mesh"
        );
        assert!(
            tris_after < tris_before,
            "ECS sync_grass must rebuild dirty tile and reduce triangles after crater ({tris_after} < {tris_before})"
        );
    }

    #[test]
    fn meadow_zoom_uses_one_material_across_both_prop_states_while_paused() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<Mesh>();
        app.init_asset::<Image>();
        app.init_asset::<StandardMaterial>();
        app.insert_resource(test_scene(make_sim(vec![])));
        let mut gas = GasInput::default();
        gas.ground_survey = Some(world_quality::built_in().clone());
        gas.terrain_valid = true;
        gas.params.world_quality.x = 1.;
        app.insert_resource(gas);
        app.init_resource::<streaming::Streaming>();
        app.add_plugins(plugin);
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(160., 220., 320.).looking_at(Vec3::new(160., 32., 160.), Vec3::Y),
            Projection::Orthographic(OrthographicProjection::default_3d()),
        ));
        let mut first = None;
        for (suspended, coverage, visible) in [
            (true, Some(0.25), true),
            (false, Some(0.25), true),
            (false, Some(0.75), true),
            (true, Some(0.25), true),
            (false, Some(0.), false),
            (true, Some(0.), false),
            (true, Some(0.25), true),
            (false, None, true),
            (true, None, false),
        ] {
            {
                let mut stream = app.world_mut().resource_mut::<streaming::Streaming>();
                stream.props_suspended = suspended;
                stream.meadow_coverage = coverage;
            }
            app.update();
            let field = app.world().resource::<GrassField>();
            assert!(field.tile_count() > 0);
            assert_eq!(field.visible, visible);
            let id = field.material.as_ref().unwrap().id();
            assert_eq!(*first.get_or_insert(id), id);
            let materials = app.world().resource::<Assets<FoliageMaterial>>();
            assert_eq!(materials.len(), 1);
            let base = &materials.get(id).unwrap().base;
            assert_eq!(base.alpha_mode, AlphaMode::Mask(MEADOW_MASK));
            if visible {
                let expected = MEADOW_MASK + (1. - MEADOW_MASK) * coverage.unwrap_or(1.);
                let actual = base.base_color.alpha();
                assert!((actual - expected).abs() < 1e-5,
                    "suspended={suspended} coverage={coverage:?} got {actual}, want {expected}");
            }
        }
    }

    #[test]
    fn grass_ecs_app_smoke_ring_cap_hide_gates_and_generation_reset() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<Mesh>();
        app.init_asset::<StandardMaterial>();
        app.insert_resource(test_scene(make_sim(vec![])));
        let mut gas = GasInput::default();
        gas.terrain_valid = true;
        gas.params.world_quality.x = 1.0;
        app.insert_resource(gas);
        app.insert_resource(streaming::Streaming::default());
        app.insert_resource(laboratory::Laboratory::new(false));
        app.add_plugins(plugin);

        // Spawn a GasCamera looking at the map center.
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(160.0, 220.0, 320.0).looking_at(Vec3::new(160.0, 32.0, 160.0), Vec3::Y),
            Projection::Orthographic(OrthographicProjection::default_3d()),
        ));

        // Frame 0 (paused): all visible tiles build immediately with zero B0001 panics.
        app.update();
        let initial_tiles = app.world().resource::<GrassField>().tile_count();
        assert!(initial_tiles > 0 && initial_tiles <= MAX_TILES);
        assert!(app.world().resource::<GrassField>().total_triangles() > 0);
        assert!(app.world().resource::<GrassField>().total_triangles() <= MAX_TILES * MAX_TRIS_PER_TILE);

        // Desired ring on a huge 10km map never exceeds 36 tiles.
        let big_ring = desired_tile_ring([5000.0, 5000.0], [10_000, 1024, 10_000]);
        assert_eq!(big_ring.len(), MAX_TILES);

        // Hide cleanly on `props_suspended`.
        app.world_mut().resource_mut::<streaming::Streaming>().props_suspended = true;
        app.update();
        {
            let mut q = app.world_mut().query_filtered::<&Visibility, With<GrassTile>>();
            assert!(q.iter(app.world()).all(|v| *v == Visibility::Hidden));
        }

        // Restore visibility when `props_suspended` clears.
        app.world_mut().resource_mut::<streaming::Streaming>().props_suspended = false;
        app.update();
        {
            let mut q = app.world_mut().query_filtered::<&Visibility, With<GrassTile>>();
            assert!(q.iter(app.world()).all(|v| *v == Visibility::Inherited));
        }

        // Hide cleanly when metric overlay (`look.y > 0.5`) is active.
        app.world_mut().resource_mut::<GasInput>().params.look.y = 1.0;
        app.update();
        {
            let mut q = app.world_mut().query_filtered::<&Visibility, With<GrassTile>>();
            assert!(q.iter(app.world()).all(|v| *v == Visibility::Hidden));
        }
        app.world_mut().resource_mut::<GasInput>().params.look.y = 0.0;
        app.update();

        // Generation reset cleanly despawns old entities and rebuilds fresh ones.
        let old_entities: BTreeSet<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<GrassTile>>()
            .iter(app.world())
            .collect();
        app.world_mut().resource_mut::<Scene>().generation += 1;
        app.update();
        let new_entities: BTreeSet<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<GrassTile>>()
            .iter(app.world())
            .collect();
        assert!(!new_entities.is_empty());
        assert_eq!(app.world().resource::<Assets<Mesh>>().len(), new_entities.len());
        assert_eq!(app.world().resource::<Assets<FoliageMaterial>>().len(), 1);
        let (_, fmat) = app
            .world()
            .resource::<Assets<FoliageMaterial>>()
            .iter()
            .next()
            .expect("shared grass FoliageMaterial");
        assert_eq!(fmat.extension.env.ring_fade.z, foliage_ext::GRASS_FADE_INNER_DM);
        assert_eq!(fmat.extension.env.ring_fade.w, foliage_ext::GRASS_FADE_OUTER_DM);
        assert!(
            old_entities.is_disjoint(&new_entities),
            "generation reset must despawn old tile entities and spawn fresh ones"
        );
    }

    #[test]
    fn grass_hidden_crater_rebuilds_all_tiles_on_reshow() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<Mesh>();
        app.init_asset::<StandardMaterial>();
        app.insert_resource(test_scene(make_sim(vec![])));
        let mut gas = GasInput::default();
        gas.terrain_valid = true;
        gas.params.world_quality.x = 1.0;
        app.insert_resource(gas);
        app.insert_resource(streaming::Streaming::default());
        app.add_plugins(plugin);

        app.update();
        let tris_before = app.world().resource::<GrassField>().total_triangles();
        assert!(tris_before > 0);

        // Hide grass via `props_suspended`, then dig a crater in tile [0, 0] and advance
        // `terrain_revision` with empty `edits()` and an unrelated `terrain_dirty` word in tile [2, 2].
        app.world_mut().resource_mut::<streaming::Streaming>().props_suspended = true;
        app.update();
        {
            let mut sc = app.world_mut().resource_mut::<Scene>();
            for z in 60..100u32 {
                for x in 60..100u32 {
                    for y in 30..32u32 {
                        sc.sim.world.queue_edit(Edit::dig(x, y, z));
                    }
                }
            }
            flush_all(&mut sc.sim);
            // Flush once more on an empty queue so `edits()` no longer lists the crater.
            let _ = sc.sim.world.flush();
            assert!(sc.sim.world.edits().is_empty());
        }
        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            gas.terrain_revision += 1;
            // Point `terrain_dirty` at an unrelated word in tile [2, 2] (simulating a later edit
            // elsewhere) so narrow dirtying would miss tile [0, 0] without the `!was_visible` fix.
            gas.window = render::gas::TerrainWindow {
                origin: [320, 0, 320],
                dims: [256, 64, 256],
            };
            gas.terrain_dirty = vec![0..1];
        }
        app.update();

        // Re-showing grass must mark live tiles dirty and clear crater tufts.
        app.world_mut().resource_mut::<streaming::Streaming>().props_suspended = false;
        app.update();
        let tris_after = app.world().resource::<GrassField>().total_triangles();
        assert!(
            tris_after < tris_before,
            "craters dug while hidden must rebuild grass on re-show ({tris_after} < {tris_before})"
        );
    }

    #[test]
    fn grass_radial_fade_is_centered_on_ring_and_inscribed_in_6x6_square() {
        let world_size = [10_000, 1024, 10_000];
        // Test interior tile edges (including +159 dm upper half), tile centers, and clamped corners.
        for focus in [
            [5000.0, 5000.0],
            [5119.0, 5119.0],
            [5121.0, 4959.0],
            [50.0, 50.0],
            [9950.0, 9950.0],
        ] {
            let ring = desired_tile_ring(focus, world_size);
            assert_eq!(ring.len(), MAX_TILES);
            let min_tx = ring.iter().map(|c| c[0]).min().unwrap();
            let max_tx = ring.iter().map(|c| c[0]).max().unwrap();
            let min_tz = ring.iter().map(|c| c[1]).min().unwrap();
            let max_tz = ring.iter().map(|c| c[1]).max().unwrap();
            let min_x = (min_tx * TILE_SIZE) as f32;
            let max_x = ((max_tx + 1) * TILE_SIZE) as f32;
            let min_z = (min_tz * TILE_SIZE) as f32;
            let max_z = ((max_tz + 1) * TILE_SIZE) as f32;
            let center = tile_ring_center_xz(focus, world_size);
            assert_eq!(center, [0.5 * (min_x + max_x), 0.5 * (min_z + max_z)]);
            // Every border of the 6×6 live square must lie at exactly 480 dm == GRASS_FADE_OUTER_DM
            // from the fade center so `foliage_ring_fade == 0.0` at every tile edge (zero pop-in).
            assert_eq!(center[0] - min_x, foliage_ext::GRASS_FADE_OUTER_DM);
            assert_eq!(max_x - center[0], foliage_ext::GRASS_FADE_OUTER_DM);
            assert_eq!(center[1] - min_z, foliage_ext::GRASS_FADE_OUTER_DM);
            assert_eq!(max_z - center[1], foliage_ext::GRASS_FADE_OUTER_DM);
        }

        // Verify ECS `sync_grass` + `sync_foliage_env` keep `ring_fade.xy` locked to the ring center,
        // NEVER overwritten by raw `camera_focus_xz` when camera focus sits off-center in a tile!
        let mut layout = test_layout(vec![]);
        layout.size = [1920, 128, 1920];
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<Mesh>();
        app.init_asset::<StandardMaterial>();
        app.insert_resource(test_scene(sim));
        let mut gas = GasInput::default();
        gas.terrain_valid = true;
        gas.params.world_quality.x = 1.0;
        app.insert_resource(gas);
        app.add_plugins(plugin);
        // Camera looking directly down at off-center tile coordinates `(879, 32, 959)`.
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(879.0, 200.0, 959.0).looking_at(Vec3::new(879.0, 32.0, 959.0), Vec3::NEG_Z),
            Projection::Orthographic(OrthographicProjection::default_3d()),
        ));
        app.update();
        let expected_center = tile_ring_center_xz([879.0, 959.0], [1920, 128, 1920]);
        assert_ne!(expected_center, [879.0, 959.0]);
        let (_, fmat) = app
            .world()
            .resource::<Assets<FoliageMaterial>>()
            .iter()
            .next()
            .expect("grass FoliageMaterial");
        assert_eq!(
            [fmat.extension.env.ring_fade.x, fmat.extension.env.ring_fade.y],
            expected_center,
            "sync_foliage_env must keep ring_fade.xy on desired_tile_ring center, not raw focus_xz"
        );
    }

    #[test]
    fn unit_occupancy_terrain_revision_without_world_mutation_keeps_grass_clean() {
        let sim = BlastRange::with_layout(config(false, false), test_layout(vec![])).unwrap();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<Mesh>();
        app.init_asset::<StandardMaterial>();
        app.insert_resource(test_scene(sim));
        let mut gas = GasInput::default();
        gas.terrain_valid = true;
        gas.params.world_quality.x = 1.0;
        gas.window = TerrainWindow {
            origin: [0, 0, 0],
            dims: [384, 128, 384],
        };
        app.insert_resource(gas);
        app.add_plugins(plugin);
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(192.0, 200.0, 192.0).looking_at(Vec3::new(192.0, 16.0, 192.0), Vec3::NEG_Z),
            Projection::Orthographic(OrthographicProjection::default_3d()),
        ));

        for _ in 0..8 {
            app.update();
        }
        let handles_before: Vec<Option<AssetId<Mesh>>> = app
            .world()
            .resource::<GrassField>()
            .tiles
            .values()
            .map(|r| r.mesh.as_ref().map(Handle::id))
            .collect();
        assert!(handles_before.iter().any(Option::is_some));

        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            gas.terrain_revision += 1;
            gas.terrain_dirty = vec![0..8];
        }
        app.update();
        let handles_after: Vec<Option<AssetId<Mesh>>> = app
            .world()
            .resource::<GrassField>()
            .tiles
            .values()
            .map(|r| r.mesh.as_ref().map(Handle::id))
            .collect();
        assert_eq!(
            handles_before, handles_after,
            "pure unit-occupancy terrain_revision updates must not rebuild grass meshes"
        );

        // Concurrent localized `world.edits()` + oversized `terrain_dirty > 16_384` (e.g. collapse or
        // window scroll) must still rebuild ALL grass tiles, not only the single `world.edits()` tile.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(Edit::dig(4, 15, 4));
            flush_all(&mut scene.sim);
            assert!(!scene.sim.world.edits().is_empty());
        }
        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            gas.terrain_revision += 1;
            gas.terrain_dirty = vec![0..20_000];
        }
        app.update();
        let rebuilt_count = app
            .world()
            .resource::<GrassField>()
            .tiles
            .values()
            .zip(&handles_before)
            .filter(|(rec, prev)| rec.dirty || rec.mesh.as_ref().map(Handle::id) != **prev)
            .count();
        assert_eq!(
            rebuilt_count,
            handles_before.len(),
            "oversized terrain_dirty fallback must mark/rebuild every active grass tile"
        );
    }
}
