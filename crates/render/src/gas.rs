//! Bounded GPU atmosphere regions. Nearby compatible sources share a field;
//! distant impacts retain independent fields and clocks. No field readback.

mod bounds;
mod bricks;
#[cfg(test)]
mod frag_layout_tests;
#[cfg(test)]
mod impact_optics_tests;
mod hinterland;
mod terrain_cast;
#[cfg(test)]
mod terrain_gpu_tests;
mod display;
pub mod distant;
pub mod distant_mip;
pub mod solar;
pub mod radiance_cache;
pub mod ground_detail;
pub mod impact;
pub mod water_rays;
pub mod path_lighting;
mod path_source;
#[cfg(test)]
mod path_lighting_tests;
pub mod water_waves;
pub mod wakes;
pub mod sky_mask;
pub mod canopy;
pub mod ground_history;
pub mod clouds;
pub(crate) mod hiz;
pub(crate) mod temporal;
mod regions;
pub(crate) mod shadows;
pub mod plant_cover;
pub mod terrain_pbr;
pub mod world_vfx;
pub use regions::{Atmosphere, SuspendedAtmosphere};
use regions::REGIONS;

use bevy::core_pipeline::core_3d::{main_opaque_pass_3d, main_transparent_pass_3d};
use bevy::core_pipeline::deferred::node::late_deferred_prepass;
use bevy::core_pipeline::prepass::{
    DepthPrepass, NormalPrepass, ViewPrepassTextures, NORMAL_PREPASS_FORMAT,
};
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::pbr::{
    generate::RenderEnvironmentMap, main_transmissive_pass_3d, resources::AtmosphereTextures,
    ExtractedAtmosphere, GpuLights, LightMeta, ShadowSamplers, ViewLightsUniformOffset,
    ViewShadowBindings,
};
use bevy::camera::CameraMainTextureUsages;
use bevy::render::camera::ExtractedCamera;
use bevy::render::texture::FallbackImage;
use bevy::post_process::bloom::bloom;
use bevy::prelude::*;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_resource::binding_types::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::view::{ExtractedView, ViewDepthTexture, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;
use crate::ground_survey::{GroundSurvey, LAYERS as SURVEY_LAYERS};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

pub const GAS_N: usize = 48;
pub const GAS_CELLS: usize = GAS_N * GAS_N * GAS_N;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum GasSystems {
    TerrainPrepass,
    ShadeTerrain,
    CastTerrain,
    Water,
    SkyBackground,
    Composite,
}
const GAS_SLICE_BYTES: u64 = (GAS_CELLS * 32) as u64;
const DISPLAY_MAX_SIDE: u32 = 64;
const DISPLAY_MAX_CELLS: usize = (DISPLAY_MAX_SIDE as usize).pow(3);
const DISPLAY_SLICE_BYTES: u64 = (DISPLAY_MAX_CELLS * 32) as u64;
const BOUNDS_STRIDE_U32S: usize = 64;
const BOUNDS_SLICE_BYTES: u64 = (BOUNDS_STRIDE_U32S * 4) as u64;

fn gas_slice_cell_offset(slot: usize) -> u32 {
    (slot * GAS_CELLS) as u32
}
fn gas_slice_byte_offset(slot: usize) -> u64 {
    (slot as u64) * GAS_SLICE_BYTES
}
fn gas_slice_binding<'a>(pools: &'a [Buffer; 2], slot: usize, buf: usize) -> BindingResource<'a> {
    BindingResource::Buffer(BufferBinding {
        buffer: &pools[buf],
        offset: gas_slice_byte_offset(slot),
        size: std::num::NonZeroU64::new(GAS_SLICE_BYTES),
    })
}
fn display_slice_cell_offset(slot: usize) -> u32 {
    (slot * DISPLAY_MAX_CELLS) as u32
}
fn display_slice_byte_offset(slot: usize) -> u64 {
    (slot as u64) * DISPLAY_SLICE_BYTES
}
fn bounds_slice_u32_offset(slot: usize) -> u32 {
    (slot * BOUNDS_STRIDE_U32S) as u32
}
fn bounds_slice_byte_offset(slot: usize) -> u64 {
    (slot as u64) * BOUNDS_SLICE_BYTES
}
fn bounds_slice_binding<'a>(pool: &'a Buffer, slot: usize) -> BindingResource<'a> {
    BindingResource::Buffer(BufferBinding {
        buffer: pool,
        offset: bounds_slice_byte_offset(slot),
        size: std::num::NonZeroU64::new(24),
    })
}

/// Convert an authoritative simulation tick to the 60 Hz presentation gas clock.
pub fn gas_clock(tick: u32) -> u32 {
    (u64::from(tick) * 60 / sim_core::TICKS_PER_SECOND as u64).min(u64::from(u32::MAX)) as u32
}
/// The largest window of terrain the buffer on the card holds (ADR-318).
/// The volume follows the hull rather than covering the map, so this is
/// the size of the window, not of the world.
pub const TERRAIN_WORDS: usize = 1280 * 192 * 1280 / 8;

pub const ENERGY_SOURCES: usize = 24;
/// Independent charging muzzles, flying bolts and recent impacts.
#[derive(Clone, Copy, Default, ShaderType)]
pub struct EnergySource {
    pub energy: Vec4,
    pub beam: Vec4,
    pub weapon: Vec4,
    pub control: Vec4,
}

#[derive(Clone, Copy, ShaderType)]
pub struct GasParams {
    pub world_from_clip: Mat4,
    pub camera: Vec4,
    pub origin: Vec4,
    pub source: Vec4,
    pub control: Vec4,
    pub chemistry: Vec4,
    /// Fuel, pressure, display edge, continuous surface-fire marker (ADR-801).
    pub charge: Vec4,
    pub terrain: Vec4,
    /// Where the window of terrain sits in the world, `xyz` (ADR-318).
    /// The volume follows the hull instead of covering the map, and its
    /// storage wraps: world voxel `q` lives at `q % dims`.
    pub terrain_origin: Vec4,
    pub clip_from_world: Mat4,
    pub sun: Vec4,
    pub sky: Vec4,
    pub energy: Vec4,
    pub beam: Vec4,
    pub weapon: Vec4,
    /// Picture knobs of the overlay (ADR-298): `x` scales the residual
    /// glow of heated ground after a shell.
    pub look: Vec4,
    /// Distant column count X/Z, horizontal stride, readiness.
    pub distant: Vec4,
    /// World extents xyz; word offset in the combined terrain buffer w.
    pub distant_bounds: Vec4,
    pub energy_count: Vec4,
    pub energy_sources: [EnergySource; ENERGY_SOURCES],
    /// Physical toroidal coordinate of the window origin, computed once on CPU.
    /// w holds horizon height + 1 (zero disables the plain, negative for Studio).
    pub terrain_wrap: Vec4,
    pub section: Vec4,
    /// Canopy transmission, sky occlusion, indirect gain and horizon material.
    pub gi_knobs: Vec4,
    pub key_rgb: Vec4, // linear RGB and cloud amplitude
    pub world_quality: Vec4, // smooth, simulation seconds, SURFACE_* tier, optical water
    /// xz centre, age and amplitude. Zero amplitude terminates the active prefix.
    pub ripples: [Vec4; 8],
    pub pressure: [Vec4; 8],
    pub pressure_age: [Vec4; 2],
    /// Terrain PBR pack state: `x` = `.vpak` loaded (`1.0`/`0.0`), `y` = contact shadow strength,
    /// `z` = macro tile inverse scale, `w` = base PBR tile inverse scale.
    pub terrain_pbr: Vec4,
    /// Sloan 7-`Vec4` L2 Spherical Harmonics sky-hemisphere irradiance (`sky_sh[6].w` enables SH).
    pub sky_sh: [Vec4; 7],
    /// Inverse world dimensions, then directional weights for the two baked suns.
    pub survey_grid: Vec4,
    /// Optional training pad placement in world units.
    pub survey_apron: Vec4,
    /// Optional grey card for terrain/mesh calibration (centre and half-size).
    pub light_meter: Vec4,
    /// Camera reprojection for the optional world motion prepass.
    pub stable_from_clip: Mat4,
    pub previous_from_clip: Mat4,
}
impl GasParams {
    /// Keep the original uniform layout. Both full material tiers sample
    /// the same atlas. Only the reference terrain owns fixed world anchors.
    pub const SURFACE_LEGACY: f32 = 0.;
    pub const SURFACE_STANDARD: f32 = 1.;
    pub const SURFACE_REFERENCE: f32 = 2.;
    pub const SURFACE_LANDSCAPE: f32 = 3.;

    pub fn reference_layout(&self) -> bool {
        self.world_quality.z == Self::SURFACE_REFERENCE
    }

    pub fn detailed_surface(&self) -> bool {
        self.world_quality.z >= Self::SURFACE_REFERENCE
    }
}

impl Default for GasParams {
    fn default() -> Self {
        let sc = crate::look::scene();
        Self {
            world_from_clip: Mat4::IDENTITY,
            camera: Vec4::ZERO,
            origin: Vec4::new(0.0, 0.0, 0.0, 5.0),
            source: Vec4::ZERO,
            control: Vec4::new(1.0 / 60.0, 0.0, 0.0, 0.0),
            chemistry: Vec4::ZERO,
            charge: Vec4::new(0.0, 0.0, 2.0, 0.0),
            terrain: Vec4::ZERO,
            terrain_origin: Vec4::ZERO,
            clip_from_world: Mat4::IDENTITY,
            sun: Vec4::new(-0.55, 0.6, -0.55, 1.5),
            sky: Vec4::new(0.28, 0.38, 0.50, 0.00048),
            energy: Vec4::ZERO,
            beam: Vec4::ZERO,
            weapon: Vec4::ZERO,
            look: Vec4::new(1.0, 0.0, 0.0, 0.0),
            distant: Vec4::ZERO,
            distant_bounds: Vec4::ZERO,
            energy_count: Vec4::ZERO,
            energy_sources: [EnergySource::default(); ENERGY_SOURCES],
            terrain_wrap: Vec4::ZERO,
            section: Vec4::ZERO,
            key_rgb: Vec4::new(1.0,0.89,0.74,0.0),
            world_quality: Vec4::ZERO,
            ripples: [Vec4::ZERO; 8],
            pressure: [Vec4::ZERO; 8],
            pressure_age: [Vec4::ZERO; 2],
            gi_knobs: Vec4::new(sc.canopy_transmittance, sc.voxel_sky_ao, sc.bounce_strength, 0.0),
            terrain_pbr: Vec4::new(0.0, 0.85, 1.0 / 320.0, 1.0 / 48.0),
            sky_sh: [Vec4::ZERO; 7],
            survey_grid: Vec4::ZERO,
            survey_apron: Vec4::ZERO,
            light_meter: Vec4::ZERO,
            stable_from_clip: Mat4::IDENTITY,
            previous_from_clip: Mat4::IDENTITY,
        }
    }
}

/// The window of terrain the picture keeps in memory (ADR-318).
///
/// The ray march reaches about a thousand voxels, so a window of that
/// order shows everything the shader can see; a volume over a whole
/// range of a kilometre would be 9.6 GB. Storage **wraps**: world voxel
/// `q` lives at `q % dims`, so moving the window rewrites only the slabs
/// that came into view and leaves the rest of the volume where it is.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct TerrainWindow {
    pub origin: [i32; 3],
    pub dims: [u32; 3],
}
impl TerrainWindow {
    /// A window of at most `want` voxels a side, centred on `focus` and
    /// held inside the world. Its corner moves in steps of `step`, so a
    /// hull creeping about does not rewrite the volume every metre.
    pub fn around(world: [u32; 3], focus: [i32; 3], want: [u32; 3], step: i32) -> Self {
        let dims = [0, 1, 2].map(|a| world[a].min(want[a]));
        let origin = [0, 1, 2].map(|a| {
            let free = (world[a] - dims[a]) as i32;
            let wanted = focus[a] - dims[a] as i32 / 2;
            (wanted.div_euclid(step.max(1)) * step.max(1)).clamp(0, free)
        });
        Self { origin, dims }
    }
    pub fn holds(&self, q: [i32; 3]) -> bool {
        (0..3).all(|a| q[a] >= self.origin[a] && q[a] < self.origin[a] + self.dims[a] as i32)
    }
    /// Where this voxel lives in the volume, if the window holds it.
    pub fn index(&self, q: [i32; 3]) -> Option<usize> {
        self.holds(q).then(|| {
            let m = [0, 1, 2].map(|a| q[a] as u32 % self.dims[a]);
            (m[0] + self.dims[0] * (m[1] + self.dims[1] * m[2])) as usize
        })
    }
    pub fn words(&self) -> usize {
        (self.dims[0] as usize * self.dims[1] as usize * self.dims[2] as usize) / 8
    }
    /// World position represented by a wrapped storage index.
    pub fn position(&self, index: usize) -> [i32; 3] {
        let d = self.dims.map(|v| v as usize);
        let m = [index % d[0], index / d[0] % d[1], index / d[0] / d[1]];
        [0, 1, 2].map(|a| {
            self.origin[a] + ((m[a] + d[a] - self.origin[a] as usize % d[a]) % d[a]) as i32
        })
    }
    /// The stretch of this axis the window holds.
    pub fn span(&self, a: usize) -> std::ops::Range<i32> {
        self.origin[a]..self.origin[a] + self.dims[a] as i32
    }
}

/// A transient copy of only the two exterior lighting planes. Preserve
/// the verified survey and reject a late upload from an earlier scene.
pub struct FringeLight {
    pub source: Arc<GroundSurvey>,
    pub bytes: Vec<u8>,
}

/// Presentation only. Do not fold this into GasInput::ready, which also
/// controls simulation advancement. Each optical publication has its own
/// receipt: a delayed render of a previous world cannot release a new one.
#[derive(Clone, Debug, Default)]
pub enum WaterPublication {
    #[default]
    Dry,
    Legacy,
    Building(usize),
    Optical(Arc<AtomicBool>),
}

impl WaterPublication {
    pub fn ready_for_capture(&self, look_y: f32) -> bool {
        match self {
            Self::Dry | Self::Legacy => true,
            Self::Building(_) => false,
            // Match draw_water: the diagnostic view intentionally omits optics.
            Self::Optical(receipt) => look_y as u32 != 0 || receipt.load(Ordering::Acquire),
        }
    }
}

#[derive(Resource, Clone)]
pub struct GasInput {
    pub params: GasParams,
    pub atmosphere: Atmosphere,
    pub terrain_words: Arc<Vec<u32>>,
    /// Visible rays only. Published alongside StandardMaterial instances.
    pub prop_mask: Arc<Vec<u32>>,
    pub canopy: canopy::CanopyGrid,
    pub ground_history: ground_history::Heights,
    pub ground_survey: Option<Arc<GroundSurvey>>,
    pub fringe_light: Option<Arc<FringeLight>>,
    pub sun_rows: Option<Arc<solar::SunRows>>,
    pub plant_cover: Option<Arc<plant_cover::PlantCover>>,
    pub prop_revision: u64,
    pub prop_dirty: bool,
    /// Edits outside the vertical slice have no corresponding packed word.
    /// Keep a separate invalidation for props that extend above/below it.
    pub prop_vertical_dirty: bool,
    /// Bounded sparse heat/burn table used only by laboratory diagnostics.
    pub metric_words: Arc<Vec<u32>>,
    pub metric_revision: u64,
    /// Persistent bounded ring buffer of world-space ground stamps + water shoreline map.
    pub ground_detail: ground_detail::GroundDetail,
    pub water_regions: Arc<crate::water_optics::Regions>,
    pub water_generation: Option<u64>,
    pub water_publication: WaterPublication,
    pub water_objects: water_rays::Scene,
    /// True while a visible ray-traced reflector mesh is still loading and
    /// assembly fell back to an empty list; holds paused capture receipts.
    pub water_objects_pending: bool,
    pub water_waves: water_waves::Snapshot,
    pub sky_mask: sky_mask::Field,
    /// Conservative occupied height per toroidal x/z slot. Main-world only;
    /// extraction uploads words and does not copy this CPU work cache.
    pub terrain_column_top: Vec<u16>,
    pub terrain_revision: u64,
    /// Bumped only on static terrain edits / window shifts / rebuilds (not dynamic
    /// unit occupancy), so temporal path-lighting does not hard-reset every tick a unit moves.
    pub static_terrain_revision: u64,
    /// Bumped when moving-unit voxel occupancy updates the shared GPU terrain buffer.
    pub occupancy_revision: u64,
    pub distant_uploads: distant::Uploads,
    pub distant_edits: std::collections::BTreeSet<[u32; 2]>,
    pub terrain_dirty: Vec<std::ops::Range<usize>>,
    /// Chronological `(revision, end_index_in_terrain_dirty)` watermarks for prefix retirement.
    terrain_revisions: Vec<(u64, usize)>,
    /// Mask invalidation consumes each dirty span once, independently of the
    /// GPU upload acknowledgement that controls `terrain_dirty` retention.
    mask_dirty_cursor: usize,
    /// Sorted/merged consumed prefix; new mask work remains an untouched tail.
    compacted_dirty_cursor: usize,
    /// Where the volume of terrain sits in the world (ADR-318).
    pub window: TerrainWindow,
    /// False after a scene/Laboratory transition invalidates the terrain stream
    /// until the replacement terrain has been published into `terrain_words` and
    /// queued for GPU upload, preventing gas replay from consuming deposits
    /// against the previous scene's occupancy mask.
    pub terrain_valid: bool,
    /// The detailed window is parked for a strategic view. Its old contents
    /// are still useful on zoom-in, but no longer own depth or shadow hits.
    pub distant_only: bool,
    /// The scene can wait for actual shader readiness before advancing capture.
    pub ready: Arc<AtomicBool>,
    pub timings: Arc<GasTimings>,
    uploaded: Arc<AtomicU64>,
    patches: Vec<std::ops::Range<usize>>,
    patch_words: Vec<u32>,
    pub(crate) trace: Option<crate::timeline::FrameTrace>,
    /// Identity of the actual extraction, distinct from the consuming render frame.
    data_frame: Option<usize>,
    /// Unified 64-slot dynamic combat lights ranked on CPU for `tile_lights` and radiance cache GI.
    pub combat_lights: radiance_cache::CombatLightInput,
    /// Fixed-camera optical A/B only. Hold irradiance and sample mist at a
    /// constant phase while the isolated effect advances. Independent of pause.
    pub optical_reference: bool,
    /// Compact `32 x 32` sampled terrain elevation grid extracted from `terrain_column_top`
    /// so `radiance_cache::prepare` anchors focus Y to actual visible mountain/ground relief.
    pub(crate) coarse_heights: radiance_cache::CoarseTerrainHeights,
}
/// Optional extraction and render preparation CPU counters for the native profiler.
/// These are not GPU timestamps and never enter the simulation.
#[derive(Default)]
pub struct GasTimings {
    pub enabled: AtomicBool,
    pub extract_ns: AtomicU64,
    pub extract_peak_ns: AtomicU64,
    pub prepare_ns: AtomicU64,
    pub allocation_ns: AtomicU64,
    pub prepare_peak_ns: AtomicU64,
    pub allocation_peak_ns: AtomicU64,
    pub active_regions: AtomicU64,
    pub compact_calls: AtomicU64,
    pub compact_total_ns: AtomicU64,
    pub compact_peak_ns: AtomicU64,
}
impl Default for GasInput {
    fn default() -> Self {
        Self {
            params: GasParams::default(),
            atmosphere: Atmosphere::default(),
            terrain_words: Arc::new(vec![]),
            metric_words: Arc::new(vec![0; (8192 + 16) * 4]),
            prop_mask: default(),
            canopy: default(),
            ground_history: default(),
            ground_survey: None,
            fringe_light: None,
            sun_rows: None,
            plant_cover: None,
            prop_revision: 0,
            prop_dirty: false,
            prop_vertical_dirty: false,
            metric_revision: 0,
            ground_detail: ground_detail::GroundDetail::default(),
            water_regions: default(),
            water_generation: None,
            water_publication: default(),
            water_objects: default(),
            water_objects_pending: false,
            water_waves: default(),
            sky_mask: default(),
            terrain_column_top: Vec::new(),
            terrain_revision: 0,
            static_terrain_revision: 0,
            occupancy_revision: 0,
            distant_uploads: default(),
            distant_edits: default(),
            terrain_dirty: vec![],
            terrain_revisions: vec![],
            mask_dirty_cursor: 0,
            compacted_dirty_cursor: 0,
            window: TerrainWindow::default(),
            terrain_valid: true,
            distant_only: false,
            ready: Arc::new(AtomicBool::new(false)),
            timings: Arc::new(GasTimings::default()),
            uploaded: Arc::new(AtomicU64::new(0)),
            patches: Vec::new(),
            patch_words: Vec::new(),
            trace: None,
            data_frame: None,
            combat_lights: default(),
            optical_reference: false,
            coarse_heights: default(),
        }
    }
}
impl ExtractResource for GasInput {
    type Source = Self;
    fn extract_resource(source: &Self) -> Self {
        let scope = source.trace.as_ref().map(|t| t.scope("gas_extract"));
        let started = source
            .timings
            .enabled
            .load(Ordering::Relaxed)
            .then(std::time::Instant::now);
        let uploaded = source.uploaded.load(Ordering::Acquire);
        let distant_ack = source.distant_uploads.acknowledged.load(Ordering::Acquire);
        let phase = scope.as_ref().map(|_| std::time::Instant::now());
        let dirty_start = source.effective_dirty_start(uploaded);
        let dirty_ranges = if uploaded >= source.terrain_revision {
            0
        } else if uploaded == 0 {
            1
        } else {
            (source.terrain_dirty.len() - dirty_start) as u64
        };
        let word_len = source.terrain_words.len();
        let mut spans = if uploaded >= source.terrain_revision {
            Vec::new()
        } else if uploaded == 0 {
            std::iter::once(0..word_len).collect()
        } else {
            source.terrain_dirty[dirty_start..]
                .iter()
                .filter_map(|r| {
                    let end = r.end.min(word_len);
                    (r.start < end).then_some(r.start..end)
                })
                .collect()
        };
        let used = merge_ranges(&mut spans);
        spans.truncate(used);
        let merged = spans;
        let range_ns = phase.map_or(0, |p| p.elapsed().as_nanos() as u64);
        let phase = phase.map(|_| std::time::Instant::now());
        let mut patch_words = Vec::with_capacity(merged.iter().map(|r| r.len()).sum());
        for r in &merged {
            patch_words.extend_from_slice(&source.terrain_words[r.clone()]);
        }
        let pack_ns = phase.map_or(0, |p| p.elapsed().as_nanos() as u64);
        let phase = phase.map(|_| std::time::Instant::now());
        let result = Self {
            params: source.params,
            // Hold off GPU gas replay while a newly restored scene's terrain is
            // still streaming so deposits are never injected or acknowledged
            // against the previous scene's (e.g. Laboratory's) occupancy mask.
            atmosphere: if source.terrain_valid {
                source.atmosphere.clone()
            } else {
                Atmosphere::default()
            },
            // Never share the full mutable terrain with the render world:
            // doing so makes Arc::make_mut copy 157 MB on each moving tick.
            terrain_words: Arc::new(Vec::new()),
            metric_words: source.metric_words.clone(),
            prop_mask: source.prop_mask.clone(),
            canopy: source.canopy.clone(),
            ground_history: if source.terrain_valid {
                source.ground_history.extracted()
            } else {
                default()
            },
            ground_survey: source.ground_survey.clone(),
            fringe_light: source.fringe_light.clone(),
            sun_rows: source.sun_rows.clone(),
            plant_cover: source.plant_cover.clone(),
            prop_revision: source.prop_revision,
            prop_dirty: false,
            prop_vertical_dirty: false,
            metric_revision: source.metric_revision,
            ground_detail: source.ground_detail.extract_snapshot(),
            water_regions: source.water_regions.clone(),
            water_generation: source.water_generation,
            water_publication: source.water_publication.clone(),
            water_objects: source.water_objects.clone(),
            water_objects_pending: source.water_objects_pending,
            water_waves: source.water_waves.clone(),
            sky_mask: source.sky_mask.clone(),
            terrain_column_top: Vec::new(),
            // One contiguous payload, even for 245760 disjoint rows of a
            // streamed x slab. A Vec allocation per row stalled extraction.
            patches: merged,
            patch_words,
            terrain_revision: source.terrain_revision,
            static_terrain_revision: source.static_terrain_revision,
            occupancy_revision: source.occupancy_revision,
            distant_uploads: source.distant_uploads.unacknowledged_since(distant_ack),
            distant_edits: default(),
            terrain_dirty: Vec::new(),
            terrain_revisions: Vec::new(),
            mask_dirty_cursor: 0,
            compacted_dirty_cursor: 0,
            window: source.window,
            terrain_valid: source.terrain_valid,
            distant_only: source.distant_only,
            ready: source.ready.clone(),
            timings: source.timings.clone(),
            uploaded: source.uploaded.clone(),
            trace: None,
            data_frame: source.trace.as_ref().map(|t| t.tag.row),
            combat_lights: source.combat_lights.clone(),
            optical_reference: source.optical_reference,
            coarse_heights: if source.terrain_valid {
                radiance_cache::CoarseTerrainHeights::from_window(
                    source.window,
                    &source.terrain_column_top,
                )
            } else {
                default()
            },
        };
        let clone_ns = phase.map_or(0, |p| p.elapsed().as_nanos() as u64);
        if let Some(started) = started {
            let ns = started.elapsed().as_nanos() as u64;
            source.timings.extract_ns.store(ns, Ordering::Relaxed);
            source
                .timings
                .extract_peak_ns
                .fetch_max(ns, Ordering::Relaxed);
        }
        if let Some(scope) = scope {
            scope.complete(crate::timeline::Workload {
                dirty_ranges,
                range_ns,
                pack_ns,
                clone_ns,
                ..result.profile_work()
            });
        }
        result
    }
}
impl GasInput {
    fn profile_work(&self) -> crate::timeline::Workload {
        crate::timeline::Workload {
            input_frame_row: self.data_frame,
            patches: self.patches.len() as u64,
            words: self.patch_words.len() as u64,
            distant_words: self
                .distant_uploads
                .patches
                .iter()
                .map(|(_, v)| v.len() as u64)
                .sum(),
            regions: self.atmosphere.regions.iter().flatten().count() as u64,
            deposits: self
                .atmosphere
                .regions
                .iter()
                .flatten()
                .map(|r| r.deposits.len() as u64)
                .sum(),
            ..default()
        }
    }
    #[inline]
    fn revisions_synced(&self) -> bool {
        self.terrain_revisions
            .last()
            .is_some_and(|&(rev, end)| rev == self.terrain_revision && end == self.terrain_dirty.len())
    }

    #[inline]
    fn effective_dirty_start(&self, uploaded: u64) -> usize {
        if uploaded >= self.terrain_revision {
            return self.terrain_dirty.len();
        }
        if uploaded == 0 || !self.revisions_synced() {
            return 0;
        }
        let cut = self
            .terrain_revisions
            .partition_point(|&(rev, _)| rev <= uploaded);
        if cut == 0 {
            0
        } else {
            self.terrain_revisions[cut - 1].1.min(self.terrain_dirty.len())
        }
    }

    fn parked_window(&self) -> bool {
        // Never skip the only copy of the ground, or an active prop mask.
        self.distant_only && self.terrain_valid && self.params.distant.w > 0.5
            && self.prop_mask.is_empty()
    }

    pub fn invalidate_terrain(&mut self) {
        self.terrain_valid = false;
        self.distant_only = false;
        self.ground_history = default();
    }

    pub fn publish_terrain(&mut self, spans: impl IntoIterator<Item = std::ops::Range<usize>>) {
        self.push_terrain_spans(spans);
        self.static_terrain_revision += 1;
    }

    /// Publish dynamic unit-occupancy stamps to the GPU terrain volume without
    /// invalidating static terrain revisions tracked by temporal path lighting.
    pub fn publish_occupancy(&mut self, spans: impl IntoIterator<Item = std::ops::Range<usize>>) {
        self.push_terrain_spans(spans);
        self.occupancy_revision += 1;
    }

    fn push_terrain_spans(&mut self, spans: impl IntoIterator<Item = std::ops::Range<usize>>) {
        if !self.terrain_revisions.is_empty() && !self.revisions_synced() {
            self.terrain_revisions.clear();
        }
        self.terrain_dirty.extend(spans);
        self.terrain_revision += 1;
        self.terrain_revisions
            .push((self.terrain_revision, self.terrain_dirty.len()));
    }

    pub fn replace_terrain_dirty(&mut self, span: std::ops::Range<usize>) {
        self.terrain_dirty.clear();
        self.terrain_dirty.push(span);
        self.mask_dirty_cursor = 0;
        self.compacted_dirty_cursor = 0;
        self.terrain_revision += 1;
        self.static_terrain_revision += 1;
        self.terrain_revisions.clear();
        self.terrain_revisions.push((self.terrain_revision, 1));
    }

    /// Preserve patches until the renderer acknowledges them, including frames
    /// that only pan a paused camera and never execute a simulation tick.
    pub fn begin_frame(&mut self) {
        self.mask_dirty_cursor = self.mask_dirty_cursor.min(self.terrain_dirty.len());
        self.compacted_dirty_cursor = self.compacted_dirty_cursor.min(self.mask_dirty_cursor);
        let uploaded = self.uploaded.load(Ordering::Acquire);
        if uploaded >= self.terrain_revision {
            if self.mask_dirty_cursor < self.terrain_dirty.len() {
                self.atmosphere
                    .notify_dirty_gpu(self.window, &self.terrain_dirty[self.mask_dirty_cursor..]);
            }
            self.terrain_dirty.clear();
            self.terrain_revisions.clear();
            self.mask_dirty_cursor = 0;
            self.compacted_dirty_cursor = 0;
            return;
        }
        if uploaded > 0 && self.revisions_synced() {
            let cut = self
                .terrain_revisions
                .partition_point(|&(rev, _)| rev <= uploaded);
            if cut > 0 {
                let ack_end = self.terrain_revisions[cut - 1]
                    .1
                    .min(self.terrain_dirty.len());
                if ack_end > 0 {
                    if self.mask_dirty_cursor < ack_end {
                        self.atmosphere.notify_dirty_gpu(
                            self.window,
                            &self.terrain_dirty[self.mask_dirty_cursor..ack_end],
                        );
                    }
                    self.terrain_dirty.drain(..ack_end);
                    self.mask_dirty_cursor = self.mask_dirty_cursor.saturating_sub(ack_end);
                    self.compacted_dirty_cursor =
                        self.compacted_dirty_cursor.saturating_sub(ack_end);
                    for (_, end) in &mut self.terrain_revisions[cut..] {
                        *end -= ack_end;
                    }
                }
                self.terrain_revisions.drain(..cut);
            }
        }
        const COMPACT_THRESHOLD: usize = 1_024;
        if self.mask_dirty_cursor >= COMPACT_THRESHOLD
            && self.mask_dirty_cursor > self.compacted_dirty_cursor
        {
            // A lagging upload must retain the union of edits without growing with
            // repeats, while preserving recent per-revision retirement boundaries
            // under steady 1-4 frame pipelined lag and never splitting publications.
            let start = self
                .timings
                .enabled
                .load(Ordering::Relaxed)
                .then(std::time::Instant::now);
            if self.revisions_synced() && !self.terrain_revisions.is_empty() {
                let pub_cut = self
                    .terrain_revisions
                    .partition_point(|&(_, end)| end <= self.mask_dirty_cursor);
                let older_cut = pub_cut.saturating_sub(4);
                let mut recent_idx = 0usize;
                if older_cut > 0 {
                    let older_rev = self.terrain_revisions[older_cut - 1].0;
                    let older_end = self.terrain_revisions[older_cut - 1].1;
                    let used = merge_ranges(&mut self.terrain_dirty[..older_end]);
                    let removed = older_end - used;
                    if removed > 0 || older_cut > 16 {
                        if removed > 0 {
                            self.terrain_dirty.drain(used..older_end);
                            self.mask_dirty_cursor -= removed;
                            for (_, end) in &mut self.terrain_revisions[older_cut..] {
                                *end -= removed;
                            }
                        }
                        self.terrain_revisions.drain(..older_cut);
                        self.terrain_revisions.insert(0, (older_rev, used));
                        recent_idx = 1;
                    } else {
                        recent_idx = older_cut;
                    }
                }
                let recent_end = self
                    .terrain_revisions
                    .partition_point(|&(_, end)| end <= self.mask_dirty_cursor);
                let mut i = recent_idx;
                while i < recent_end {
                    let slice_start = if i == 0 {
                        0
                    } else {
                        self.terrain_revisions[i - 1].1
                    };
                    let slice_end = self.terrain_revisions[i].1;
                    let slice_len = slice_end - slice_start;
                    if slice_len >= 512 {
                        let used = merge_ranges(&mut self.terrain_dirty[slice_start..slice_end]);
                        let removed = slice_len - used;
                        if removed > 0 {
                            self.terrain_dirty
                                .drain((slice_start + used)..slice_end);
                            self.mask_dirty_cursor -= removed;
                            for (_, end) in &mut self.terrain_revisions[i..] {
                                *end -= removed;
                            }
                        }
                    }
                    i += 1;
                }
                self.compacted_dirty_cursor = self.mask_dirty_cursor;
            } else {
                let consumed = self.mask_dirty_cursor;
                let used = merge_ranges(&mut self.terrain_dirty[..consumed]);
                self.terrain_dirty.drain(used..consumed);
                self.mask_dirty_cursor = used;
                self.compacted_dirty_cursor = used;
                self.terrain_revisions.clear();
            }
            if let Some(start) = start {
                let ns = start.elapsed().as_nanos() as u64;
                self.timings.compact_calls.fetch_add(1, Ordering::Relaxed);
                self.timings
                    .compact_total_ns
                    .fetch_add(ns, Ordering::Relaxed);
                self.timings
                    .compact_peak_ns
                    .fetch_max(ns, Ordering::Relaxed);
            }
        }
    }
    fn patches(&self) -> impl Iterator<Item = (usize, &[u32])> {
        self.patches.iter().scan(0, |cursor, span| {
            let end = *cursor + span.len();
            let words = &self.patch_words[*cursor..end];
            *cursor = end;
            Some((span.start, words))
        })
    }
    /// Presentation only; existing plumes keep their clocks, fields and scale
    /// relative to the weapon (small burning surfaces use half-size cubes).
    pub fn set_display_edge(&mut self, edge: f32) {
        self.atmosphere
            .resize_display(self.params.charge.z.max(0.01), edge);
        self.params.charge.z = edge;
    }
    /// Move a surface emitter toward the incident air, keeping the whole gas
    /// cell clear even when it joins a region with a different grid origin.
    pub fn surface_source(&self, point: Vec3, outward: Vec3) -> Vec3 {
        self.surface_source_for(point, outward, self.params.origin.w as i32)
    }
    pub fn surface_source_for(&self, point: Vec3, outward: Vec3, edge: i32) -> Vec3 {
        regions::surface_source(&self.terrain_words, self.window, point, outward, edge)
    }
    pub fn advance(&mut self, step: u32) {
        self.mask_dirty_cursor = self.mask_dirty_cursor.min(self.terrain_dirty.len());
        let new_dirty = &self.terrain_dirty[self.mask_dirty_cursor..];
        self.atmosphere
            .advance_gpu(step, &self.terrain_words, self.window, new_dirty);
        self.mask_dirty_cursor = self.terrain_dirty.len();
    }

    /// Snapshot live burning gas/fireball regions as `(world_pos, linear_rgb, radiance, radius)`
    /// for injection into the unified 64-slot `CombatLight` SSBO and multi-bounce radiance cache.
    pub fn active_fire_lights(&self) -> Vec<(Vec3, Vec3, f32, f32)> {
        let mut out = Vec::new();
        let clock = self.atmosphere.clock;
        for reg in self.atmosphere.regions.iter().flatten() {
            let opacity = reg.opacity(clock);
            if opacity <= 0.01 {
                continue;
            }
            let age = clock.saturating_sub(reg.last) as f32 / 60.0;
            let weapon_x = reg.params.weapon.x;
            if weapon_x < -0.5 {
                continue;
            }
            let decay = (-age * if weapon_x > 0.5 { 3.2 } else { 1.15 }).exp();
            if decay <= 0.01 {
                continue;
            }
            let r_norm = (reg.params.source.w / 32.0).clamp(0.15, 1.5);
            let s_gain = if reg.params.charge.w >= 0.5 {
                r_norm * r_norm
            } else {
                1.0
            };
            let srgb = if weapon_x > 1.5 {
                Color::srgb(0.82, 0.36, 1.0)
            } else if weapon_x > 0.5 {
                Color::srgb(0.24, 0.86, 1.0)
            } else {
                Color::srgb(1.0, 0.46, 0.12)
            };
            let lin = srgb.to_linear();
            let color = Vec3::new(lin.red, lin.green, lin.blue);
            let base_rad = if reg.params.weapon.z > 0.5 { 1800.0 } else { 950.0 };
            let radiance = base_rad * opacity * decay * s_gain;
            if radiance > 1.0 {
                let pos = reg.params.source.truncate() + Vec3::Y * (reg.params.origin.w * 0.85);
                let radius = (45.0 + reg.params.source.w * 2.2).clamp(42.0, 185.0);
                out.push((pos, color, radiance, radius));
            }
        }
        out
    }
}

/// Preserve exactly the covered words, including touching and nested spans.
fn merge_ranges(spans: &mut [std::ops::Range<usize>]) -> usize {
    spans.sort_unstable_by_key(|r| r.start);
    let mut used = 0;
    for i in 0..spans.len() {
        let r = spans[i].clone();
        if used > 0 && r.start <= spans[used - 1].end {
            spans[used - 1].end = spans[used - 1].end.max(r.end);
        } else {
            spans[used] = r;
            used += 1;
        }
    }
    used
}

pub(crate) fn gas_main_texture_usages() -> CameraMainTextureUsages {
    CameraMainTextureUsages::default().with(TextureUsages::COPY_DST)
}

fn ensure_gas_camera_main_texture_usages(
    mut cameras: Query<
        &mut CameraMainTextureUsages,
        (
            With<GasCamera>,
            Or<(Added<GasCamera>, Changed<CameraMainTextureUsages>)>,
        ),
    >,
) {
    for mut usages in &mut cameras {
        if !usages.0.contains(TextureUsages::COPY_DST) {
            usages.0 |= TextureUsages::COPY_DST;
        }
    }
}

#[derive(Component, Clone, Copy, ExtractComponent)]
#[require(
    DepthPrepass,
    NormalPrepass,
    CameraMainTextureUsages = gas_main_texture_usages()
)]
pub struct GasCamera;

pub struct GasPlugin;

#[cfg(test)]
mod window_tests {
    use super::*;
    #[test]
    fn optical_reference_is_off_by_default_and_explicitly_extracted() {
        let mut source = GasInput::default();
        assert!(!GasInput::extract_resource(&source).optical_reference);
        source.optical_reference = true;
        assert!(GasInput::extract_resource(&source).optical_reference);
        source.optical_reference = false;
        assert!(!GasInput::extract_resource(&source).optical_reference);
    }

    #[test]
    fn lagging_journal_preserves_every_edit_without_growing_with_repeats() {
        let mut source = GasInput {
            terrain_words: Arc::new(vec![0; 2048]),
            terrain_revision: 2,
            ..default()
        };
        source.uploaded.store(1, Ordering::Release);
        let mut covered = vec![false; 2048];
        for frame in 0..64 {
            source.begin_frame();
            assert!(source.terrain_dirty.len() <= 256 + 1024);
            for n in 0..512 {
                let at = ((frame * 17 + n * 37) % 256) * 8;
                let span = at..at + 1 + n % 3;
                for word in span.clone() {
                    covered[word] = true;
                    Arc::make_mut(&mut source.terrain_words)[word] = (frame + n + 1) as u32;
                }
                source.terrain_dirty.push(span);
            }
            source.terrain_revision += 1;
            source.advance(frame as u32);
            let extracted = GasInput::extract_resource(&source);
            let mut found = vec![false; 2048];
            for (at, words) in extracted.patches() {
                for (offset, word) in words.iter().enumerate() {
                    found[at + offset] = true;
                    assert_eq!(*word, source.terrain_words[at + offset]);
                }
            }
            assert_eq!(found, covered);
            assert_eq!(Arc::strong_count(&source.terrain_words), 1);
        }
        source
            .uploaded
            .store(source.terrain_revision, Ordering::Release);
        source.begin_frame();
        assert!(source.terrain_dirty.is_empty());
        assert_eq!(source.mask_dirty_cursor, 0);
        assert_eq!(source.compacted_dirty_cursor, 0);
    }
    #[test]
    fn compaction_preserves_unconsumed_tail_and_does_not_replay_masks() {
        let mut source = GasInput {
            terrain_words: Arc::new(vec![0; 128]),
            terrain_revision: 3,
            terrain_dirty: vec![2..6; 2048],
            mask_dirty_cursor: 2048,
            ..default()
        };
        source.uploaded.store(1, Ordering::Release);
        source.terrain_dirty.extend([40..44, 10..11]);
        source.begin_frame();
        assert_eq!(source.terrain_dirty, vec![2..6, 40..44, 10..11]);
        assert_eq!(source.mask_dirty_cursor, 1);
        assert_eq!(
            &source.terrain_dirty[source.mask_dirty_cursor..],
            &[40..44, 10..11]
        );
        source.advance(4);
        assert_eq!(source.mask_dirty_cursor, 3);
        source.advance(5);
        assert_eq!(source.mask_dirty_cursor, 3);
        assert_eq!(
            GasInput::extract_resource(&source).patches,
            vec![2..6, 10..11, 40..44]
        );
    }
    #[test]
    #[ignore = "manual delayed-upload benchmark, includes journal maintenance and extraction"]
    fn bench_lagging_journal_and_extraction() {
        for compact in [false, true] {
            for trial in 0..3 {
                let mut source = GasInput {
                    terrain_words: Arc::new(vec![7; 32768]),
                    terrain_revision: 2,
                    ..default()
                };
                source.uploaded.store(1, Ordering::Release);
                let start = std::time::Instant::now();
                for frame in 0..240 {
                    if compact {
                        source.begin_frame();
                    }
                    for n in 0..4096 {
                        let at = ((frame * 17 + n * 37) % 4096) * 8;
                        source.terrain_dirty.push(at..at + 1);
                    }
                    source.terrain_revision += 1;
                    source.advance(frame as u32);
                    std::hint::black_box(GasInput::extract_resource(&source));
                }
                println!(
                    "JOURNAL compact={compact} trial={trial} total_ms={:.3} retained={}",
                    start.elapsed().as_secs_f64() * 1000.0,
                    source.terrain_dirty.len()
                );
            }
        }
    }
    #[test]
    fn overview_only_while_an_uploaded_distant_field_owns_the_map() {
        let mut gas = GasInput { distant_only: true, ..default() };
        gas.params.distant.w = 0.0;
        assert!(!gas.parked_window());
        gas.params.distant.w = 1.0;
        assert!(GasInput::extract_resource(&gas).parked_window());
        assert_eq!(gas.params.terrain.w, 0.0);
        gas.prop_mask = Arc::new(vec![1]);
        assert!(!gas.parked_window());
        gas.prop_mask = default();
        gas.distant_only = false;
        assert!(!GasInput::extract_resource(&gas).parked_window());
        gas.distant_only = true;
        gas.invalidate_terrain();
        assert!(!gas.parked_window());
        gas.terrain_valid = true;
        assert!(!gas.parked_window());
    }

    #[test]
    fn paused_frames_retain_unacknowledged_terrain_edits() {
        let mut source = GasInput {
            terrain_revision: 4,
            terrain_dirty: std::iter::once(2..5).collect(),
            ..default()
        };
        source.uploaded.store(3, Ordering::Release);
        source.begin_frame();
        assert_eq!(source.terrain_dirty.len(), 1);
        assert_eq!(source.terrain_dirty[0], 2..5);
        source.uploaded.store(4, Ordering::Release);
        source.begin_frame();
        assert!(source.terrain_dirty.is_empty());
    }
    #[test]
    fn mask_cursor_consumes_only_new_spans_without_losing_gpu_patches() {
        let mut source = GasInput {
            terrain_words: Arc::new(vec![0; 64]),
            terrain_revision: 2,
            terrain_dirty: vec![2..5],
            ..default()
        };
        source.uploaded.store(1, Ordering::Release);
        source.advance(1);
        assert_eq!(source.mask_dirty_cursor, 1);
        source.begin_frame(); // Render has not acknowledged revision 2.
        assert_eq!(source.terrain_dirty.len(), 1);
        source.advance(2);
        assert_eq!(source.mask_dirty_cursor, 1);
        source.terrain_dirty.push(8..11);
        source.terrain_revision = 3;
        source.advance(3);
        assert_eq!(source.mask_dirty_cursor, 2);
        assert_eq!(
            GasInput::extract_resource(&source).patches,
            vec![2..5, 8..11]
        );
        source.uploaded.store(3, Ordering::Release);
        source.begin_frame();
        assert_eq!(source.mask_dirty_cursor, 0);
        source.terrain_dirty.push(20..21);
        source.terrain_revision = 4;
        source.advance(4);
        assert_eq!(source.mask_dirty_cursor, 1);
        assert_eq!(GasInput::extract_resource(&source).patches, vec![20..21]);
    }
    #[test]
    #[ignore = "manual CPU benchmark of one streamed x slab, includes resource drop"]
    fn bench_sparse_slab_extraction() {
        let window = TerrainWindow {
            origin: [8, 0, 0],
            dims: [1280, 192, 1280],
        };
        let source = GasInput {
            window,
            terrain_words: Arc::new(vec![0x77777777; window.words()]),
            terrain_revision: 2,
            terrain_dirty: (0..192 * 1280)
                .map(|row| row * 160..row * 160 + 1)
                .collect(),
            ..default()
        };
        source.uploaded.store(1, Ordering::Release);
        for trial in 0..5 {
            let start = std::time::Instant::now();
            let extracted = GasInput::extract_resource(&source);
            std::hint::black_box(&extracted);
            drop(extracted);
            println!(
                "SLAB trial={trial} ms={:.3}",
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    #[test]
    fn extraction_copies_only_unacknowledged_patches_without_sharing_the_world() {
        let mut source = GasInput {
            terrain_words: Arc::new(vec![7; 1000]),
            terrain_revision: 1,
            ..default()
        };
        let first = GasInput::extract_resource(&source);
        assert_eq!(Arc::strong_count(&source.terrain_words), 1);
        assert!(first.terrain_words.is_empty());
        assert_eq!(first.patches, std::iter::once(0..1000).collect::<Vec<_>>());
        assert_eq!(first.patch_words, vec![7; 1000]);
        first.uploaded.store(1, Ordering::Release);
        assert!(GasInput::extract_resource(&source).patches.is_empty());
        Arc::make_mut(&mut source.terrain_words)[13] = 9;
        source.terrain_revision = 3; // Two simulation ticks in one frame.
        source.terrain_dirty = vec![12..15, 10..14, 99..100];
        let next = GasInput::extract_resource(&source);
        assert_eq!(next.patches, vec![10..15, 99..100]);
        assert_eq!(next.patch_words, vec![7, 7, 7, 9, 7, 7]);
        assert_eq!(next.patches().nth(1), Some((99, &[7][..])));
        assert_eq!(first.patch_words[13], 7);
        assert_eq!(Arc::strong_count(&source.terrain_words), 1);
    }
    #[test]
    fn packed_patches_preserve_addresses_across_gaps_overlaps_and_unequal_rows() {
        let source = GasInput {
            terrain_words: Arc::new((0..1000).map(|i| i * 713).collect()),
            terrain_revision: 2,
            terrain_dirty: vec![991..1000, 700..703, 8..13, 13..40, 25..30, 6..8, 1..2],
            ..default()
        };
        source.uploaded.store(1, Ordering::Release);
        let extracted = GasInput::extract_resource(&source);
        assert_eq!(extracted.patches, vec![1..2, 6..40, 700..703, 991..1000]);
        assert_eq!(extracted.patch_words.len(), 47);
        for (at, words) in extracted.patches() {
            for (i, word) in words.iter().enumerate() {
                assert_eq!(*word, (at + i) as u32 * 713);
            }
        }
    }
    #[test]
    fn pooled_gas_slices_are_256_byte_aligned_and_disjoint() {
        assert_eq!(GAS_SLICE_BYTES % 256, 0);
        assert_eq!(DISPLAY_SLICE_BYTES % 256, 0);
        assert_eq!(BOUNDS_SLICE_BYTES % 256, 0);
        assert!(BOUNDS_SLICE_BYTES >= 24);
        for slot in 0..REGIONS {
            assert_eq!(gas_slice_byte_offset(slot) % 256, 0);
            assert_eq!(
                gas_slice_byte_offset(slot),
                u64::from(gas_slice_cell_offset(slot)) * 32
            );
            if slot + 1 < REGIONS {
                assert!(
                    gas_slice_byte_offset(slot) + GAS_SLICE_BYTES <= gas_slice_byte_offset(slot + 1)
                );
            }
            assert_eq!(display_slice_byte_offset(slot) % 256, 0);
            assert_eq!(
                display_slice_byte_offset(slot),
                u64::from(display_slice_cell_offset(slot)) * 32
            );
            assert_eq!(bounds_slice_byte_offset(slot) % 256, 0);
            assert_eq!(
                bounds_slice_byte_offset(slot),
                u64::from(bounds_slice_u32_offset(slot)) * 4
            );
        }
        assert!(
            REGIONS as u64 * GAS_SLICE_BYTES <= 128 * 1024 * 1024,
            "each gas parity pool fits within default 128 MiB storage binding limit"
        );
        assert!(
            REGIONS as u64 * DISPLAY_SLICE_BYTES <= 128 * 1024 * 1024,
            "display pool fits within default 128 MiB storage binding limit"
        );
    }
    #[test]
    fn wrapped_storage_recovers_world_positions_after_window_moves() {
        for origin in [[0, 0, 0], [64, 0, 128], [8768, 0, 8640]] {
            let w = TerrainWindow {
                origin,
                dims: [1280, 192, 1280],
            };
            for x in [0, 1, 639, 640, 1279] {
                for z in [0, 127, 640, 1279] {
                    for y in [0, 63, 191] {
                        let q = [origin[0] + x, y, origin[2] + z];
                        assert_eq!(w.position(w.index(q).unwrap()), q);
                    }
                }
            }
        }
    }

    #[test]
    fn watermark_journal_retires_acknowledged_revisions_when_render_lags_behind_main_world() {
        let mut source = GasInput {
            terrain_words: Arc::new(vec![0; 4096]),
            ..default()
        };
        source.replace_terrain_dirty(0..4096);
        source.advance(0);
        source.uploaded.store(1, Ordering::Release);
        source.begin_frame();
        assert!(source.terrain_dirty.is_empty());

        let mut gpu_terrain = vec![0u32; 4096];
        let mut expected_distant = vec![0u32; 512];
        let mut gpu_distant = vec![0u32; 512];
        // Simulate pipelined rendering where `uploaded` / `acknowledged` continuously
        // lags `terrain_revision` by 1-2 revisions without ever catching up to exact equality.
        for step in 1..=120u64 {
            source.begin_frame();
            source.distant_uploads.retire();
            let at = ((step as usize * 29) % 4080).min(4090);
            for w in at..at + 4 {
                Arc::make_mut(&mut source.terrain_words)[w] = step as u32;
            }
            source.publish_terrain(std::iter::once(at..at + 4));
            source.advance(step as u32);

            // Exercise both partially overlapping (offset + 2, len 6) and identical (offset, len 4)
            // distant range overwrites against a separate GPU mirror starting from zeros.
            let d_off = ((step as usize * 7) % 116) * 4;
            let partial = [
                step as u32 * 10,
                step as u32 * 10 + 1,
                step as u32 * 10 + 2,
                step as u32 * 10 + 3,
                step as u32 * 10 + 4,
                step as u32 * 10 + 5,
            ];
            expected_distant[d_off + 2..d_off + 8].copy_from_slice(&partial);
            source.distant_uploads.push(d_off + 2, &partial);
            let exact_first = [0xaaaa_0000 | step as u32; 4];
            let exact_replacement = [step as u32, step as u32 + 1, step as u32 + 2, step as u32 + 3];
            expected_distant[d_off..d_off + 4].copy_from_slice(&exact_first);
            source.distant_uploads.push(d_off, &exact_first);
            expected_distant[d_off..d_off + 4].copy_from_slice(&exact_replacement);
            source.distant_uploads.push(d_off, &exact_replacement);

            if step >= 2 {
                let extracted = GasInput::extract_resource(&source);
                assert!(
                    extracted.patch_words.len() <= 16,
                    "expected delta-only extraction under 1-2 frame lag, got {} words",
                    extracted.patch_words.len()
                );
                assert!(
                    extracted.distant_uploads.patches.len() <= 6,
                    "expected delta-only distant extraction, got {} patches",
                    extracted.distant_uploads.patches.len()
                );
                for (start, words) in extracted.patches() {
                    gpu_terrain[start..start + words.len()].copy_from_slice(words);
                }
                for (start, words) in &extracted.distant_uploads.patches {
                    gpu_distant[*start..*start + words.len()].copy_from_slice(words);
                }
                if step % 2 == 0 {
                    source
                        .uploaded
                        .store(source.terrain_revision, Ordering::Release);
                    source
                        .distant_uploads
                        .acknowledged
                        .store(source.distant_uploads.revision, Ordering::Release);
                }
            } else {
                let extracted = GasInput::extract_resource(&source);
                for (start, words) in extracted.patches() {
                    gpu_terrain[start..start + words.len()].copy_from_slice(words);
                }
                for (start, words) in &extracted.distant_uploads.patches {
                    gpu_distant[*start..*start + words.len()].copy_from_slice(words);
                }
            }
        }
        // Final catch-up frame applies any last unacknowledged delta and matches authoritative state.
        let final_ext = GasInput::extract_resource(&source);
        for (start, words) in final_ext.patches() {
            gpu_terrain[start..start + words.len()].copy_from_slice(words);
        }
        for (start, words) in &final_ext.distant_uploads.patches {
            gpu_distant[*start..*start + words.len()].copy_from_slice(words);
        }
        assert_eq!(&gpu_terrain, source.terrain_words.as_ref());
        assert_eq!(gpu_distant, expected_distant);

        // Empty publications under steady 1-revision lag must still prune acknowledged watermarks.
        source
            .uploaded
            .store(source.terrain_revision, Ordering::Release);
        source.begin_frame();
        for _ in 0..200 {
            let prev_rev = source.terrain_revision;
            source.publish_terrain(std::iter::empty());
            source.advance(0);
            if prev_rev > 0 {
                source.uploaded.store(prev_rev, Ordering::Release);
            }
            source.begin_frame();
        }
        assert!(
            source.terrain_revisions.len() <= 2,
            "empty publications accumulated {} watermarks",
            source.terrain_revisions.len()
        );

        // Full GPU acknowledgement before `advance()` must notify live gas masks immediately
        // and retire the acknowledged journal cleanly without leaking paused spans.
        source.window = TerrainWindow {
            origin: [0, 0, 0],
            dims: [64, 64, 64],
        };
        source.atmosphere.emit_at(
            GasParams {
                origin: Vec4::new(0.0, 0.0, 0.0, 1.0),
                source: Vec4::new(8.0, 8.0, 8.0, 1.0),
                control: Vec4::new(0.0, 0.0, 10.0, 0.0),
                ..default()
            },
            0,
        );
        source.advance(0);
        let mask_rev_before = source.atmosphere.regions[0].as_ref().unwrap().mask_revision;
        source.publish_terrain(std::iter::once(0..64));
        source
            .uploaded
            .store(source.terrain_revision, Ordering::Release);
        source.begin_frame();
        assert!(source.terrain_dirty.is_empty());
        assert!(source.terrain_revisions.is_empty());
        assert!(
            source.atmosphere.regions[0].as_ref().unwrap().mask_revision > mask_rev_before,
            "full GPU acknowledgement before advance() dropped gas mask invalidation"
        );

        // Emergency compaction (> 65,536 spans) under steady 2-revision lag must preserve recent
        // retirement points instead of promoting the whole prefix to the newest revision.
        for step in 0..72usize {
            let base = (step % 3) * 2048;
            source.publish_terrain((0..1024).map(|i| {
                let s = (base + i * 2) % 4094;
                s..s + 1
            }));
            source.advance(step as u32);
            if source.terrain_revision > 2 {
                source
                    .uploaded
                    .store(source.terrain_revision - 2, Ordering::Release);
            }
            source.begin_frame();
        }
        let post_compact = GasInput::extract_resource(&source);
        assert!(
            post_compact.patches.len() <= 2048,
            "compaction promoted acknowledged terrain into extraction: {} spans",
            post_compact.patches.len()
        );
    }

    #[test]
    fn invalidated_terrain_holds_restored_gas_replay_until_new_terrain_publishes() {
        let window = TerrainWindow {
            origin: [0, 0, 0],
            dims: [64, 64, 64],
        };
        let mut source = GasInput {
            terrain_words: Arc::new(vec![0x1111_1111; window.words()]),
            window,
            ..default()
        };
        let mut p = GasParams::default();
        p.source = Vec4::new(32.0, 20.0, 32.0, 12.0);
        p.origin = Vec4::new(0.0, 0.0, 0.0, 4.0);
        source.atmosphere.emit_at(p, 10);
        source.advance(10);
        assert_eq!(source.atmosphere.active_region_count(), 1);

        let saved = source.atmosphere.suspend();
        source.atmosphere.clear();
        source.invalidate_terrain();
        source
            .atmosphere
            .restore_suspended(saved, &[], TerrainWindow::default());

        // While the replacement terrain is still staging (`!terrain_valid`), extraction
        // must not expose restored regions to the GPU against the stale terrain buffer,
        // yet the main-world atmosphere retains all regions and deposits for re-suspend.
        let while_loading = GasInput::extract_resource(&source);
        assert_eq!(while_loading.atmosphere.active_region_count(), 0);
        assert_eq!(source.atmosphere.active_region_count(), 1);
        assert_eq!(
            source.atmosphere.regions[0].as_ref().unwrap().deposits.len(),
            1
        );

        // Once the replacement terrain finishes staging and publishes, extraction exposes
        // both the full terrain upload and the restored gas region with refreshed mask_revision.
        let new_words = vec![0u32; window.words()];
        let new_len = new_words.len();
        source.terrain_words = Arc::new(new_words);
        source.replace_terrain_dirty(0..new_len);
        source.terrain_valid = true;
        source.atmosphere.invalidate_masks(window);
        source.advance(10);

        let after_publish = GasInput::extract_resource(&source);
        assert_eq!(after_publish.atmosphere.active_region_count(), 1);
        assert_eq!(
            after_publish.atmosphere.regions[0]
                .as_ref()
                .unwrap()
                .deposits
                .len(),
            1
        );
        assert!(
            after_publish.atmosphere.regions[0]
                .as_ref()
                .unwrap()
                .mask_revision
                >= 2
        );
        assert_eq!(after_publish.patches, vec![0..new_len]);
    }

    #[test]
    fn coarse_32_bricks_match_exact_voxel_dda_for_unaligned_8_step_window_origins() {
        let dims = [64u32, 64, 64];
        for ox in [0i32, 8, 16, 24] {
            for oy in [0i32, 8, 16] {
                for oz in [0i32, 8, 16, 24] {
                    let w = TerrainWindow {
                        origin: [ox, oy, oz],
                        dims,
                    };
                    let mut terrain = vec![0u32; w.words()];
                    let mut put = |q: [i32; 3], mat: u32| {
                        let i = w.index(q).unwrap();
                        let shift = (i % 8) * 4;
                        terrain[i / 8] = (terrain[i / 8] & !(15 << shift)) | ((mat & 15) << shift);
                    };
                    // Ground floor + seam cliffs + mid-window tower + floating overhang & canopy.
                    for z in w.span(2) {
                        for x in w.span(0) {
                            put([x, oy, z], 1);
                            put([x, oy + 1, z], 7);
                        }
                    }
                    for y in oy..oy + 44 {
                        put([ox + 2, y, oz + 3], 3);
                        put([ox + 61, y, oz + 59], 2);
                    }
                    for y in oy..oy + 29 {
                        put([ox + 33, y, oz + 27], 6);
                    }
                    for z in oz + 12..oz + 26 {
                        for x in ox + 12..ox + 26 {
                            put([x, oy + 22, z], 4);
                            put([x, oy + 23, z], 4);
                        }
                    }
                    for z in oz + 36..oz + 46 {
                        for x in ox + 14..ox + 28 {
                            put([x, oy + 15, z], 2);
                        }
                    }
                    // Simulate exact `terrain_bricks.wgsl` `build` + `reduce`.
                    let fine = dims.map(|v| (v / 8) as usize);
                    let coarse = dims.map(|v| (v / 32) as usize);
                    let fine_len = fine[0] * fine[1] * fine[2];
                    let coarse_len = coarse[0] * coarse[1] * coarse[2];
                    let mut bricks = vec![0u32; fine_len + coarse_len];
                    for bz in 0..fine[2] {
                        for by in 0..fine[1] {
                            for bx in 0..fine[0] {
                                let mut c = 0u32;
                                let mut min_y = 8u32;
                                let mut oct_mask = 0u32;
                                for lane in 0..64usize {
                                    let ly = (lane & 7) as u32;
                                    let lz = (lane >> 3) as u32;
                                    let y = by * 8 + ly as usize;
                                    let z = bz * 8 + lz as usize;
                                    let row = terrain[bx + fine[0] * (y + dims[1] as usize * z)];
                                    if row != 0 {
                                        c = c.max(ly + 1);
                                        min_y = min_y.min(ly);
                                        let mut xbits = 0u32;
                                        if (row & 0x0000_ffff) != 0 {
                                            xbits |= 1;
                                        }
                                        if (row & 0xffff_0000) != 0 {
                                            xbits |= 2;
                                        }
                                        let oct_shift = 2 * ((ly >> 2) + 2 * (lz >> 2));
                                        oct_mask |= xbits << oct_shift;
                                    }
                                }
                                let my = if c > 0 { min_y } else { 0 };
                                bricks[bx + fine[0] * (by + fine[1] * bz)] =
                                    (my & 0xff) | ((c & 0xff) << 8) | ((oct_mask & 0xff) << 16);
                            }
                        }
                    }
                    for cz in 0..coarse[2] {
                        for cy in 0..coarse[1] {
                            for cx in 0..coarse[0] {
                                let mut c = 0u32;
                                let mut min_y = 32u32;
                                let mut oct_mask = 0u32;
                                for lane in 0..64usize {
                                    let lx = lane & 3;
                                    let ly = (lane >> 2) & 3;
                                    let lz = lane >> 4;
                                    let cw = bricks[(cx * 4 + lx)
                                        + fine[0] * ((cy * 4 + ly) + fine[1] * (cz * 4 + lz))];
                                    let h = (cw >> 8) & 0xff;
                                    if h > 0 {
                                        let cmin = cw & 0xff;
                                        c = c.max((ly * 8) as u32 + h);
                                        min_y = min_y.min((ly * 8) as u32 + cmin);
                                        let oct = (lx >> 1) + 2 * ((ly >> 1) + 2 * (lz >> 1));
                                        oct_mask |= 1u32 << oct;
                                    }
                                }
                                let my = if c > 0 { min_y } else { 0 };
                                bricks[fine_len + cx + coarse[0] * (cy + coarse[1] * cz)] =
                                    (my & 0xff) | ((c & 0xff) << 8) | ((oct_mask & 0xff) << 16);
                            }
                        }
                    }
                    let octant_bit_set = |word: u32, oct: [u32; 3]| -> bool {
                        let bit = oct[0] + 2 * (oct[1] + 2 * oct[2]);
                        ((word >> (16 + bit)) & 1) != 0
                    };
                    let wrap = [0, 1, 2].map(|a| w.origin[a] as u32 % dims[a]);
                    let wrap_voxel = |q: [u32; 3]| -> [u32; 3] {
                        [0, 1, 2].map(|a| {
                            let rel = q[a] - w.origin[a] as u32 + wrap[a];
                            if rel >= dims[a] { rel - dims[a] } else { rel }
                        })
                    };
                    let packed_mat = |q: [i32; 3]| -> (u32, u32) {
                        if !w.holds(q) {
                            return (0, 0);
                        }
                        let m = wrap_voxel(q.map(|v| v as u32));
                        let i = (m[0] + dims[0] * (m[1] + dims[1] * m[2])) as usize;
                        let word = terrain[i / 8];
                        (word, (word >> ((i % 8) * 4)) & 15)
                    };
                    let brick_step = |q: [i32; 3]| -> (bool, Vec3, Vec3) {
                        let qf = Vec3::new(q[0] as f32, q[1] as f32, q[2] as f32);
                        if !w.holds(q) {
                            return (false, qf, qf + Vec3::ONE);
                        }
                        let wrapped = wrap_voxel(q.map(|v| v as u32));
                        let b8_lo = [0, 1, 2].map(|a| q[a].div_euclid(8) * 8);
                        let b32 = wrapped.map(|v| (v >> 5) as usize);
                        let cw = bricks[fine_len + b32[0] + coarse[0] * (b32[1] + coarse[1] * b32[2])];
                        let c_ceil = ((cw >> 8) & 0xff) as i32;
                        let c32_lo = [0, 1, 2].map(|a| q[a].div_euclid(32) * 32);
                        if (w.origin[1] as u32 & 31) == 0 {
                            if c_ceil == 0 {
                                let l = Vec3::new(c32_lo[0] as f32, c32_lo[1] as f32, c32_lo[2] as f32);
                                return (true, l, l + Vec3::splat(32.0));
                            }
                            if q[1] >= c32_lo[1] + c_ceil {
                                return (
                                    true,
                                    Vec3::new(
                                        c32_lo[0] as f32,
                                        (c32_lo[1] + c_ceil) as f32,
                                        c32_lo[2] as f32,
                                    ),
                                    Vec3::new(
                                        (c32_lo[0] + 32) as f32,
                                        (c32_lo[1] + 32) as f32,
                                        (c32_lo[2] + 32) as f32,
                                    ),
                                );
                            }
                            let c_min = (cw & 0xff) as i32;
                            if q[1] < c32_lo[1] + c_min {
                                return (
                                    true,
                                    Vec3::new(c32_lo[0] as f32, c32_lo[1] as f32, c32_lo[2] as f32),
                                    Vec3::new(
                                        (c32_lo[0] + 32) as f32,
                                        (c32_lo[1] + c_min) as f32,
                                        (c32_lo[2] + 32) as f32,
                                    ),
                                );
                            }
                        }
                        if (w.origin[1] as u32 & 15) == 0 {
                            let oct16 = wrapped.map(|v| (v >> 4) & 1);
                            if !octant_bit_set(cw, oct16) {
                                let b16_lo = (qf / 16.0).floor() * 16.0;
                                return (true, b16_lo, b16_lo + Vec3::splat(16.0));
                            }
                        }
                        let b8 = wrapped.map(|v| (v >> 3) as usize);
                        let fw = bricks[b8[0] + fine[0] * (b8[1] + fine[1] * b8[2])];
                        let f_ceil = ((fw >> 8) & 0xff) as i32;
                        if f_ceil == 0 {
                            let l = Vec3::new(b8_lo[0] as f32, b8_lo[1] as f32, b8_lo[2] as f32);
                            return (true, l, l + Vec3::splat(8.0));
                        }
                        if q[1] >= b8_lo[1] + f_ceil {
                            return (
                                true,
                                Vec3::new(
                                    b8_lo[0] as f32,
                                    (b8_lo[1] + f_ceil) as f32,
                                    b8_lo[2] as f32,
                                ),
                                Vec3::new(
                                    (b8_lo[0] + 8) as f32,
                                    (b8_lo[1] + 8) as f32,
                                    (b8_lo[2] + 8) as f32,
                                ),
                            );
                        }
                        let f_min = (fw & 0xff) as i32;
                        if q[1] < b8_lo[1] + f_min {
                            return (
                                true,
                                Vec3::new(b8_lo[0] as f32, b8_lo[1] as f32, b8_lo[2] as f32),
                                Vec3::new(
                                    (b8_lo[0] + 8) as f32,
                                    (b8_lo[1] + f_min) as f32,
                                    (b8_lo[2] + 8) as f32,
                                ),
                            );
                        }
                        let oct4 = wrapped.map(|v| (v >> 2) & 1);
                        if !octant_bit_set(fw, oct4) {
                            let b4_lo = (qf / 4.0).floor() * 4.0;
                            return (true, b4_lo, b4_lo + Vec3::splat(4.0));
                        }
                        (false, qf, qf + Vec3::ONE)
                    };
                    let trace = |ro: Vec3, rd: Vec3, use_coarse: bool| -> (u32, Vec3) {
                        let lo_v = Vec3::new(ox as f32, oy as f32, oz as f32);
                        let hi_v = lo_v + Vec3::new(dims[0] as f32, dims[1] as f32, dims[2] as f32);
                        let inv = Vec3::new(
                            1.0 / if rd.x == 0.0 { 1e-30 } else { rd.x },
                            1.0 / if rd.y == 0.0 { 1e-30 } else { rd.y },
                            1.0 / if rd.z == 0.0 { 1e-30 } else { rd.z },
                        );
                        let aa = (lo_v - ro) * inv;
                        let bb = (hi_v - ro) * inv;
                        let a = aa.min(bb);
                        let b = aa.max(bb);
                        let mut t = a.x.max(a.y.max(a.z)).max(0.0);
                        let end = b.x.min(b.y.min(b.z)).min(200.0);
                        for _ in 0..1050 {
                            if t >= end {
                                break;
                            }
                            let pos = ro + rd * (t + 0.001);
                            let q = [
                                pos.x.floor() as i32,
                                pos.y.floor() as i32,
                                pos.z.floor() as i32,
                            ];
                            let qf = Vec3::new(q[0] as f32, q[1] as f32, q[2] as f32);
                            let (empty, mut low, mut high) = if use_coarse {
                                brick_step(q)
                            } else {
                                (false, qf, qf + Vec3::ONE)
                            };
                            if !empty {
                                let (word, m) = packed_mat(q);
                                if m > 0 {
                                    return (m, qf);
                                }
                                if use_coarse && word == 0 {
                                    low.x = (low.x / 8.0).floor() * 8.0;
                                    high.x = low.x + 8.0;
                                }
                            }
                            let face = Vec3::new(
                                if rd.x > 0.0 { high.x } else { low.x },
                                if rd.y > 0.0 { high.y } else { low.y },
                                if rd.z > 0.0 { high.z } else { low.z },
                            );
                            let dist = Vec3::new(
                                if rd.x == 0.0 { 1e30 } else { (face.x - pos.x) * inv.x },
                                if rd.y == 0.0 { 1e30 } else { (face.y - pos.y) * inv.y },
                                if rd.z == 0.0 { 1e30 } else { (face.z - pos.z) * inv.z },
                            );
                            let d = dist.x.min(dist.y.min(dist.z)).max(0.002);
                            t += d + 0.002;
                        }
                        (0, Vec3::ZERO)
                    };
                    for &(ro, rd) in &[
                        (
                            Vec3::new((ox + 58) as f32, (oy + 56) as f32, (oz + 58) as f32),
                            Vec3::new(-0.62, -0.58, -0.53).normalize(),
                        ),
                        (
                            Vec3::new((ox + 6) as f32, (oy + 52) as f32, (oz + 6) as f32),
                            Vec3::new(0.55, -0.64, 0.54).normalize(),
                        ),
                        (
                            Vec3::new((ox + 20) as f32, (oy + 40) as f32, (oz + 30) as f32),
                            Vec3::new(-0.92, -0.25, -0.30).normalize(),
                        ),
                        (
                            Vec3::new((ox + 10) as f32, (oy + 10) as f32, (oz + 10) as f32),
                            Vec3::new(0.45, 0.75, 0.48).normalize(),
                        ),
                        (
                            Vec3::new((ox + 18) as f32, (oy + 4) as f32, (oz + 18) as f32),
                            Vec3::new(0.15, 0.96, 0.22).normalize(),
                        ),
                        (
                            Vec3::new((ox + 5) as f32, (oy + 14) as f32, (oz + 40) as f32),
                            Vec3::new(0.98, 0.05, 0.04).normalize(),
                        ),
                    ] {
                        assert_eq!(
                            trace(ro, rd, true),
                            trace(ro, rd, false),
                            "origin={:?} ro={ro:?} rd={rd:?}",
                            w.origin
                        );
                    }
                }
            }
        }
    }
}
#[derive(Resource)]
struct Shaders {
    bounds: Handle<Shader>,
    bricks: Handle<Shader>,
    distant_mip: Handle<Shader>,
    display: Handle<Shader>,
    mask: Handle<Shader>,
    upload: Handle<Shader>,
    compute: Handle<Shader>,
    draw: Handle<Shader>,
    water: Handle<Shader>,
    water_ray_shader: Option<Handle<Shader>>,
    paths: Option<path_lighting::Programs>,
    terrain_cast: Handle<Shader>,
    terrain: Handle<Shader>,
    tile_lights: Handle<Shader>,
    voxel_gi: Handle<Shader>,
    plume_half: Handle<Shader>,
    surf_half: Handle<Shader>,
}
/// The same light layout and shadow bindings as the terrain receiver.
/// Reuse only the declarations. PCSS, terrain uniforms and fragment-only
/// helpers are not part of a volumetric compute pass.
pub fn with_view_shadow_bindings(body: &str) -> String {
    let (bindings, _) = include_str!("mesh_shadows.wgsl")
        .split_once("// End of shared view shadow bindings.")
        .expect("mesh shadow declaration boundary");
    shadows::source(&format!("{bindings}\n{body}"))
}

/// Shared by the terrain and valley passes during local material studies.
/// Normal and proof runs use the embedded source with no loose-file dependency.
pub fn world_shader_source(name: &str, embedded: &str) -> String {
    std::env::var_os("RTS_VOX_SHADER_DIR")
        .and_then(|dir| std::fs::read_to_string(std::path::Path::new(&dir).join(name)).ok())
        .unwrap_or_else(|| embedded.to_owned())
}

impl Plugin for GasPlugin {
    fn build(&self, app: &mut App) {
        let source = world_shader_source;
        let common = format!("{}\n{}", source("terrain_common.wgsl", include_str!("terrain_common.wgsl")),
            source("terrain_surface.wgsl", include_str!("terrain_surface.wgsl")));
        let mut assets = app.world_mut().resource_mut::<Assets<Shader>>();
        let bounds = assets.add(Shader::from_wgsl(
            include_str!("gas_bounds.wgsl"),
            "render/src/gas_bounds.wgsl",
        ));
        let mask = assets.add(Shader::from_wgsl(
            include_str!("gas_mask.wgsl"),
            "render/src/gas_mask.wgsl",
        ));
        let bricks = assets.add(Shader::from_wgsl(
            format!("{}\n{}", source("terrain_bricks.wgsl", include_str!("terrain_bricks.wgsl")),
                source("terrain_relief.wgsl", include_str!("terrain_relief.wgsl"))),
            "render/src/terrain_bricks.wgsl",
        ));
        let distant_mip = assets.add(Shader::from_wgsl(
            source("distant_mip.wgsl", include_str!("distant_mip.wgsl")),
            "render/src/distant_mip.wgsl",
        ));
        let upload = assets.add(Shader::from_wgsl(
            include_str!("terrain_upload.wgsl"),
            "render/src/terrain_upload.wgsl",
        ));
        let compute = assets.add(Shader::from_wgsl(
            source("gas.wgsl", include_str!("gas.wgsl")),
            "render/src/gas.wgsl",
        ));
        let sampling = source("gas_sampling.wgsl", include_str!("gas_sampling.wgsl"));
        let plume_sampling = source("gas_plume_sampling.wgsl", include_str!("gas_plume_sampling.wgsl"));
        let display = assets.add(Shader::from_wgsl(
            format!(
                "{common}\n{sampling}\n{}",
                source("gas_display.wgsl", include_str!("gas_display.wgsl"))
            ),
            "render/src/gas_display.wgsl",
        ));
        let gi_common = source("voxel_gi_common.wgsl", include_str!("voxel_gi_common.wgsl"));
        let shadow_src = shadows::source(&source(
            "mesh_shadows.wgsl",
            include_str!("mesh_shadows.wgsl"),
        ));
        let world_irradiance =
            source("world_irradiance.wgsl", include_str!("world_irradiance.wgsl"));
        let draw = assets.add(Shader::from_wgsl(
            format!(
                "{common}\n{sampling}\n{}\n{shadow_src}\n{gi_common}\n{plume_sampling}\n{world_irradiance}\n{}",
                source("energy.wgsl", include_str!("energy.wgsl")),
                source("gas_draw.wgsl", include_str!("gas_draw.wgsl")),
            ),
            "render/src/gas_draw.wgsl",
        ));
        let water_source = format!(
            "{common}\n{shadow_src}\n{gi_common}\n{world_irradiance}\n{}\n{}",
            source("water_pass.wgsl", include_str!("water_pass.wgsl")),
            source("water_optics.wgsl", include_str!("water_optics.wgsl")),
        );
        let paths = path_lighting::shaders(&mut assets, &common, &shadow_src, &gi_common, &world_irradiance);
        let water_ray_shader = if water_rays::requested() {
            let objects = source("water_objects.wgsl", include_str!("water_objects.wgsl"));
            water_rays::shader(&water_source, &objects).map(|src| {
                assets.add(Shader::from_wgsl(src, "render/src/water_objects.wgsl"))
            })
        } else {
            None
        };
        let water = assets.add(Shader::from_wgsl(water_source, "render/src/water_pass.wgsl"));
        let terrain_cast = assets.add(Shader::from_wgsl(
            format!("{common}\n{}\n{}",
                shadows::source(&source("mesh_shadows.wgsl", include_str!("mesh_shadows.wgsl"))),
                shadows::source(&source("terrain_cast.wgsl", include_str!("terrain_cast.wgsl")))),
            "render/src/terrain_cast.wgsl",
        ));
        let terrain = assets.add(Shader::from_wgsl(
            format!(
                "{}\n{}",
                common,
                source("terrain_prepass.wgsl", include_str!("terrain_prepass.wgsl"))
            ),
            "render/src/terrain_prepass.wgsl",
        ));
        let tile_lights = assets.add(Shader::from_wgsl(
            source("tile_lights.wgsl", include_str!("tile_lights.wgsl")),
            "render/src/tile_lights.wgsl",
        ));
        let voxel_gi = assets.add(Shader::from_wgsl(
            format!(
                "{common}\n{gi_common}\n{}",
                source("voxel_gi.wgsl", include_str!("voxel_gi.wgsl"))
            ),
            "render/src/voxel_gi.wgsl",
        ));
        let plume_half = assets.add(Shader::from_wgsl(
            format!(
                "{common}\n{sampling}\n{shadow_src}\n{plume_sampling}\n{world_irradiance}\n{}",
                source("gas_plume_half.wgsl", include_str!("gas_plume_half.wgsl"))
            ),
            "render/src/gas_plume_half.wgsl",
        ));
        let surf_half = assets.add(Shader::from_wgsl(
            format!(
                "{common}\n{sampling}\n{}",
                source("gas_surf_half.wgsl", include_str!("gas_surf_half.wgsl"))
            ),
            "render/src/gas_surf_half.wgsl",
        ));
        let hiz_build = assets.add(Shader::from_wgsl(
            source("hiz_build.wgsl", include_str!("hiz_build.wgsl")),
            "render/src/hiz_build.wgsl",
        ));
        let prelight_ao = assets.add(Shader::from_wgsl(
            source("prelight_ao.wgsl", include_str!("prelight_ao.wgsl")),
            "render/src/prelight_ao.wgsl",
        ));
        let radiance_cache_update = assets.add(Shader::from_wgsl(
            format!(
                "{common}\n{shadow_src}\n{gi_common}\n{world_irradiance}\n{}",
                source(
                    "radiance_cache_update.wgsl",
                    include_str!("radiance_cache_update.wgsl"),
                )
            ),
            "render/src/radiance_cache_update.wgsl",
        ));
        if !app.is_plugin_added::<bevy::post_process::auto_exposure::AutoExposurePlugin>()
            && app
                .world()
                .contains_resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>()
        {
            app.add_plugins(bevy::post_process::auto_exposure::AutoExposurePlugin);
        }
        app.init_resource::<GasInput>().add_plugins((
            ExtractResourcePlugin::<GasInput>::default(),
            ExtractComponentPlugin::<GasCamera>::default(),
        ));
        app.add_systems(
            PostUpdate,
            (
                ensure_gas_camera_main_texture_usages
                    .after(bevy::camera::CameraUpdateSystems),
                crate::presentation::sync_tactical_auto_exposure,
                (crate::presentation::sync_ssao, shadows::fit)
                    .after(bevy::transform::TransformSystems::Propagate)
                    .after(bevy::camera::CameraUpdateSystems)
                    .before(bevy::light::SimulationLightSystems::UpdateDirectionalLightCascades),
                shadows::tighten_ortho_cascade0
                    .after(bevy::light::SimulationLightSystems::UpdateDirectionalLightCascades)
                    .before(bevy::light::SimulationLightSystems::UpdateLightFrusta),
            ),
        );
        let Some(r) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        if paths.is_some() {
            r.insert_resource(bevy::pbr::EnableSurfaceLighting).add_systems(
                Render,
                path_lighting::prepare_surfaces
                    .in_set(RenderSystems::PrepareBindGroups)
                    .after(prepare)
                    .before(bevy::pbr::prepare_mesh_view_bind_groups),
            );
        }
        r.insert_resource(Shaders {
            bounds,
            bricks,
            distant_mip,
            display,
            mask,
            upload,
            compute,
            draw,
            water,
            water_ray_shader,
            paths,
            terrain_cast,
            terrain,
            tile_lights,
            voxel_gi,
            plume_half,
            surf_half,
        })
        .insert_resource(hiz::HizShaders {
            build: hiz_build,
            prelight_ao,
        })
        .insert_resource(radiance_cache::RadianceCacheShaders {
            update: radiance_cache_update,
        })
        .add_systems(RenderStartup, (init, hiz::init, radiance_cache::init))
        .add_systems(
            Render,
            radiance_cache::prepare
                .in_set(RenderSystems::PrepareAssets)
                .before(bevy::pbr::check_views_need_specialization),
        )
        .add_systems(
            Core3d,
            terrain_cast::project
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::CastTerrain)
                .after(GasSystems::ShadeTerrain)
                .before(main_opaque_pass_3d),
        )
        // After the camera generates its Halton phase, before Bevy, AO and
        // the voxel/fragment passes consume the same sample.
        .add_systems(Render, temporal::stabilise_jitter.in_set(RenderSystems::Queue))
        .add_systems(
            Render,
            (prepare, hiz::prepare).in_set(RenderSystems::PrepareBindGroups),
        )
        .add_systems(
            Core3d,
            terrain_prepass
                .in_set(Core3dSystems::Prepass)
                .in_set(GasSystems::TerrainPrepass)
                .after(late_deferred_prepass),
        )
        .add_systems(
            Core3d,
            hiz::build_hiz_and_prelight_ao
                .in_set(Core3dSystems::Prepass)
                .after(GasSystems::TerrainPrepass),
        )
        .add_systems(
            Core3d,
            shade_terrain
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::ShadeTerrain)
                .before(main_opaque_pass_3d),
        )
        .add_systems(
            Core3d,
            draw_water
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water)
                .after(main_opaque_pass_3d)
                .before(GasSystems::SkyBackground)
                .before(main_transmissive_pass_3d)
                .before(main_transparent_pass_3d),
        )
        .add_systems(
            Core3d,
            draw_sky_background
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::SkyBackground)
                .after(main_opaque_pass_3d)
                .after(GasSystems::Water)
                .before(main_transmissive_pass_3d)
                .before(main_transparent_pass_3d),
        )
        .add_systems(
            Core3d,
            draw_gas
                .in_set(GasSystems::Composite)
                .after(Core3dSystems::MainPass)
                .before(Core3dSystems::EarlyPostProcess)
                .before(bloom)
                .before(bevy::core_pipeline::tonemapping::tonemapping),
        );
    }

    fn cleanup(&self, app: &mut App) {
        let Some(r) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        r.edit_schedule(Core3d, order_water_and_sky_background_around_sky_passes);
    }
}

/// Bevy's `AtmospherePlugin::finish` schedules private `render_sky` with
/// `.after(main_opaque_pass_3d).before(main_transparent_pass_3d)`. Order
/// `GasSystems::Water` strictly BEFORE `render_sky` (so `ViewDepthTexture` carries
/// `water_d` and `render_sky` fogs the water surface rather than the submerged bed)
/// and `GasSystems::SkyBackground` strictly AFTER `render_sky` (so `range_sky` and
/// `pilot_ground` compose over the physical atmosphere before `Transparent3d`).
fn order_water_and_sky_background_around_sky_passes(schedule: &mut Schedule) {
    use bevy::ecs::schedule::{IntoSystemSet, NodeId};
    let sets = &schedule.graph().system_sets;
    let (Some(opaque_key), Some(transparent_key), Some(water_key)) = (
        sets.get_key(main_opaque_pass_3d.into_system_set().intern()),
        sets.get_key(main_transparent_pass_3d.into_system_set().intern()),
        sets.get_key(GasSystems::Water.intern()),
    ) else {
        return;
    };
    let sky_bg_key = sets.get_key(GasSystems::SkyBackground.intern());
    let contact_key = sets.get_key(crate::occlusion::Contact.intern());
    let transmissive_set = main_transmissive_pass_3d.into_system_set().intern();
    let transmissive_key = sets.get_key(transmissive_set);
    let hier = schedule.graph().hierarchy().graph();
    let dep = schedule.graph().dependency().graph();
    let sky_sets: Vec<_> = schedule
        .graph()
        .systems
        .iter()
        .filter_map(|(key, sys, _)| {
            let node = NodeId::System(key);
            if hier.contains_edge(NodeId::Set(water_key), node)
                || sky_bg_key.is_some_and(|sk| hier.contains_edge(NodeId::Set(sk), node))
                || contact_key.is_some_and(|ck| hier.contains_edge(NodeId::Set(ck), node))
                || transmissive_key.is_some_and(|tk| hier.contains_edge(NodeId::Set(tk), node))
                || !dep.contains_edge(NodeId::Set(opaque_key), node)
                || !dep.contains_edge(node, NodeId::Set(transparent_key))
            {
                return None;
            }
            sys.default_system_sets()
                .into_iter()
                .find(|set| set.system_type().is_some() && *set != transmissive_set)
        })
        .collect();
    for sky_set in sky_sets {
        schedule.configure_sets(GasSystems::Water.before(sky_set));
        if sky_bg_key.is_some() {
            schedule.configure_sets(GasSystems::SkyBackground.after(sky_set));
        }
    }
}

#[derive(ShaderType)]
struct GpuCell {
    flow: Vec4,
    matter: Vec4,
}
#[derive(Clone, Copy, Default, ShaderType)]
struct GpuRegionDraw {
    origin: Vec4,
    source: Vec4,
    weapon: Vec4,
    charge: Vec4,
    control: Vec4,
    /// `[gas_cell_offset, display_cell_offset, bounds_u32_offset, display_side]`
    offsets: UVec4,
}
#[derive(Clone, Copy, Default, ShaderType)]
struct GpuRegionsUniform {
    count: UVec4,
    regions: [GpuRegionDraw; REGIONS],
}
const MAX_TILE_LIGHTS: usize = 512 * 512;

// At UHD use one sky/bounce and solar-disk estimate per 3x3 group
// (1280x720 at 4K), still denser than the 960x540 field at Full HD.
// Never reduce the gas and plume buffers, which have their own reconstruction.
fn voxel_gi_dimensions(size: Extent3d) -> UVec2 {
    let pitch = if size.width.min(size.height) >= 1800
        && u64::from(size.width) * u64::from(size.height) >= 3 * 1920 * 1080
    { 3 } else { 2 };
    UVec2::new(size.width.div_ceil(pitch).max(1), size.height.div_ceil(pitch).max(1))
}

struct HalfResTargets {
    full_size: Extent3d,
    surface_id: TextureView,
    film_gain: TextureView,
    water_bed: TextureView,
    bare_bed: TextureView,
    prepassed: Option<(Entity, TextureViewId)>,
    shaded: Option<(Entity, TextureViewId)>,
    half_dims: UVec2,
    gi_dims: UVec2,
    gi: IncidentLayers,
    filtered: Option<TextureView>,
    _plume_half: Texture,
    plume_half_view: TextureView,
    _surf_half: Texture,
    surf_half_view: TextureView,
}

// The two single-layer views do not overlap. The water bed and GI
// producers use independent outputs. Consumers can fetch the matching
// pair with a single texture binding, without a GPU copy.
fn paired_views() -> [TextureViewDescriptor<'static>; 4] {
    let single = |base_array_layer| TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2),
        base_array_layer,
        array_layer_count: Some(1),
        ..default()
    };
    let array = |layers| TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        array_layer_count: Some(layers),
        ..default()
    };
    [single(0), single(1), array(2), array(1)]
}

// Sky transmission and indirect radiance stay RGBA16F at identical
// resolution. Use the same packing for the base and path-filtered fields.
struct IncidentLayers {
    _texture: Texture,
    sky: TextureView,
    bounce: TextureView,
    both: TextureView,
}

impl IncidentLayers {
    fn new(device: &RenderDevice, dims: UVec2, label: &'static str) -> Self {
        Self::allocate(device, dims, label, 2)
    }

    fn traced(device: &RenderDevice, dims: UVec2) -> (Self, TextureView) {
        let lit = Self::allocate(device, dims, "path sky, bounce and local specular", 3);
        let specular = lit._texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2),
            base_array_layer: 2,
            array_layer_count: Some(1),
            ..default()
        });
        (lit, specular)
    }

    fn allocate(device: &RenderDevice, dims: UVec2, label: &'static str, layers: u32) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: Extent3d {
                width: dims.x,
                height: dims.y,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let [a, b, mut pair, _] = paired_views();
        pair.array_layer_count = Some(layers);
        Self {
            sky: texture.create_view(&a),
            bounce: texture.create_view(&b),
            both: texture.create_view(&pair),
            _texture: texture,
        }
    }
}

impl HalfResTargets {
    fn lighting(&self) -> &TextureView {
        self.filtered.as_ref().unwrap_or(&self.gi.both)
    }
    fn new(device: &RenderDevice, half_dims: UVec2, full_size: Extent3d, gi_dims: UVec2) -> Self {
        let bed = device.create_texture(&TextureDescriptor {
            label: Some("terrain surface id and film reflection gain"),
            size: Extent3d { depth_or_array_layers: 2, ..full_size },
            mip_level_count: 1, sample_count: 1,
            dimension: TextureDimension::D2, format: TextureFormat::R8Uint,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let [surface_id, film_gain, water_bed, bare_bed] = paired_views().map(|view| bed.create_view(&view));
        let make_2d = |label: &'static str, format: TextureFormat, size: UVec2| {
            let tex = device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: size.x,
                    height: size.y,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = tex.create_view(&TextureViewDescriptor {
                label: Some(label),
                dimension: Some(TextureViewDimension::D2),
                ..default()
            });
            (tex, view)
        };
        let (surf_half, surf_half_view) =
            make_2d("gas surface shadow half-res", TextureFormat::Rgba32Uint, half_dims);
        let plume_half = device.create_texture(&TextureDescriptor {
            label: Some("gas plume half-res array"),
            size: Extent3d {
                width: half_dims.x,
                height: half_dims.y,
                depth_or_array_layers: REGIONS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let plume_half_view = plume_half.create_view(&TextureViewDescriptor {
            label: Some("gas plume half-res array view"),
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        });
        Self {
            full_size, surface_id, film_gain, water_bed, bare_bed,
            prepassed: None, shaded: None, half_dims, gi_dims,
            gi: IncidentLayers::new(device, gi_dims, "voxel GI sky and bounce"),
            filtered: None,
            _plume_half: plume_half,
            plume_half_view,
            _surf_half: surf_half,
            surf_half_view,
        }
    }
}

/// Per-view sunlight and diffuse IBL use the render world's actual
/// atmosphere. The SH rig remains available in viewers without a sky.
#[derive(Clone, Copy, Default, PartialEq, ShaderType)]
pub(crate) struct WorldSky {
    world_to_atmosphere: Mat4,
    probe_from_world: Mat4,
    // Atmosphere radii (zero = no transmittance LUT), exposure,
    // diffuse cubemap intensity multiplied by exposure.
    info: Vec4,
    // Cloud shadow projection pivot (x, ground_y, z, 0) matching `range_clouds::active_pivot`.
    cloud_pivot: Vec4,
}

impl WorldSky {
    pub(crate) fn sampler(device: &RenderDevice) -> Sampler {
        device.create_sampler(&SamplerDescriptor {
            label: Some("world sky clamp"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..default()
        })
    }

    pub(crate) fn from_view(
        exposure: f32,
        atmosphere: Option<&ExtractedAtmosphere>,
        environment: Option<&RenderEnvironmentMap>,
    ) -> Self {
        let mut sky = Self {
            world_to_atmosphere: Mat4::IDENTITY,
            probe_from_world: Mat4::IDENTITY,
            info: Vec4::Z * exposure,
            cloud_pivot: clouds::PIVOT.extend(0.0),
        };
        if let Some(atmosphere) = atmosphere {
            sky.world_to_atmosphere = atmosphere.world_to_atmosphere;
            sky.info.x = atmosphere.inner_radius;
            sky.info.y = atmosphere.outer_radius;
        }
        if let Some(environment) = environment {
            sky.probe_from_world = Mat4::from_quat(environment.rotation.inverse());
            sky.info.w = exposure * environment.intensity;
        }
        sky
    }

    pub(crate) fn with_cloud_pivot(mut self, p: &GasParams) -> Self {
        let pivot = if p.reference_layout() {
            clouds::PIVOT
        } else {
            let ground_y = if p.terrain_wrap.w > 0.0 {
                p.terrain_wrap.w - 1.0
            } else if p.terrain_wrap.w < 0.0 {
                p.terrain_origin.y + 16.0
            } else {
                clouds::PIVOT.y
            };
            if p.distant.w >= 0.5 && p.distant_bounds.x > 0.0 && p.distant_bounds.z > 0.0 {
                Vec3::new(p.distant_bounds.x * 0.5, ground_y, p.distant_bounds.z * 0.5)
            } else if p.terrain.x > 0.0 && p.terrain.z > 0.0 {
                Vec3::new(
                    p.terrain_origin.x + p.terrain.x * 0.5,
                    ground_y,
                    p.terrain_origin.z + p.terrain.z * 0.5,
                )
            } else {
                clouds::PIVOT
            }
        };
        self.cloud_pivot = pivot.extend(0.0);
        self
    }
}

#[derive(Resource)]
struct Pipeline {
    terrain_cast: terrain_cast::TerrainCast,
    mask_layout: BindGroupLayoutDescriptor,
    mask_build: CachedComputePipelineId,
    upload_layout: BindGroupLayoutDescriptor,
    upload: CachedComputePipelineId,
    compute_layout: BindGroupLayoutDescriptor,
    tile_lights_layout: BindGroupLayoutDescriptor,
    tile_lights_build: CachedComputePipelineId,
    gi_layout: BindGroupLayoutDescriptor,
    gi_build: CachedComputePipelineId,
    plume_half_layout: BindGroupLayoutDescriptor,
    plume_half_build: CachedComputePipelineId,
    surf_half_layout: BindGroupLayoutDescriptor,
    surf_half_build: CachedComputePipelineId,
    draw_layout: BindGroupLayoutDescriptor,
    water_layout: BindGroupLayoutDescriptor,
    sky_bg_layout: BindGroupLayoutDescriptor,
    colour_layout: BindGroupLayoutDescriptor,
    init: CachedComputePipelineId,
    step: CachedComputePipelineId,
    draws: Variants<RenderPipeline, GasSpecializer>,
    waters: Variants<RenderPipeline, GasSpecializer>,
    ray_water: Option<water_rays::Pass>,
    paths: Option<path_lighting::Pass>,
    sky_bgs: Variants<RenderPipeline, GasSpecializer>,
    colours: Variants<RenderPipeline, GasSpecializer>,
    sampler: Sampler,
    uniform: UniformBuffer<GasParams>,
    regions_uniform: UniformBuffer<GpuRegionsUniform>,
    gas_pools: [Buffer; 2],
    display_pool: Buffer,
    bounds_pool: Buffer,
    tile_lights: Buffer,
    tile_lights_cap: usize,
    tile_lights_built_for: Option<Entity>,
    tile_lights_has_active_data: bool,
    gas_regions_stepped: bool,
    half_targets: Option<HalfResTargets>,
    regions: [Option<GpuRegion>; REGIONS],
    terrain: Buffer,
    patch_spans_buf: Option<(Buffer, usize)>,
    patch_values_buf: Option<(Buffer, usize)>,
    cached_upload_group: Option<([BufferId; 3], BindGroup)>,
    cached_prepass_group: Option<(TextureViewId, [BufferId; 4], BindGroup)>,
    cached_tile_lights_group: Option<([TextureViewId; 2], [BufferId; 5], BindGroup)>,
    cached_gi_group: Option<([TextureViewId; 7], [BufferId; 4], BindGroup)>,
    cached_colour_group: Option<(
        [TextureViewId; 15],
        [SamplerId; 2],
        [BufferId; 8],
        BindGroup,
    )>,
    cached_water_group: Option<([TextureViewId; 16], SamplerId, [BufferId; 9], BindGroup)>,
    cached_sky_bg_group: Option<([TextureViewId; 10], [BufferId; 3], BindGroup)>,
    cached_surf_half_group: Option<([TextureViewId; 4], [BufferId; 6], BindGroup)>,
    cached_plume_half_group: Option<([TextureViewId; 6], [BufferId; 9], BindGroup)>,
    cached_composite_groups: [Option<([TextureViewId; 10], [BufferId; 11], BindGroup)>; 2],
    composite_cursor: usize,
    metric: Buffer,
    metric_bytes: usize,
    metric_revision: u64,
    prop_revision: u64,
    ground_detail_buf: Buffer,
    last_water_waves: water_waves::Snapshot,
    last_sky_mask: sky_mask::Field,
    ground_detail_revision: u64,
    ground_detail_stamps_rev: u64,
    ground_detail_water_rev: u64,
    terrain_revision: u64,
    distant_revision: u64,
    bricks: bricks::Bricks,
    distant_mip: distant_mip::DistantMip,
    display: display::DisplayPipeline,
    bounds: bounds::BoundsPipeline,
    ready_frames: u32,
    terrain_layout: BindGroupLayoutDescriptor,
    terrain_prepass: CachedRenderPipelineId,
    terrain_motion: Option<CachedRenderPipelineId>,
    exterior: hinterland::Exterior,
    water: crate::water_optics::WaterDepth,
    range_sky: TextureView,
    clouds: clouds::Deck,
    terrain_sky: UniformBuffer<WorldSky>,
    sky_filter: Sampler,
    range_ground: TextureView,
    plant_cover: plant_cover::Gpu,
    installed_survey: Option<Arc<GroundSurvey>>,
    installed_fringe: Option<Arc<FringeLight>>,
    installed_sun: Option<Arc<solar::SunRows>>,
    world_vfx: world_vfx::WorldVfxGpu,
}
impl Pipeline {
    fn ensure_half_targets(&mut self, device: &RenderDevice, full_size: Extent3d) -> &HalfResTargets {
        let wanted = UVec2::new(
            full_size.width.div_ceil(2).max(1),
            full_size.height.div_ceil(2).max(1),
        );
        if self
            .half_targets
            .as_ref()
            .is_none_or(|t| t.full_size != full_size)
        {
            let gi_dims = self.paths.as_ref().map_or_else(
                || voxel_gi_dimensions(full_size),
                |pt| pt.gi_dimensions(full_size),
            );
            self.half_targets = Some(HalfResTargets::new(device, wanted, full_size, gi_dims));
        }
        self.half_targets.as_ref().expect("half-res targets")
    }
}
struct GpuRegion {
    bounds: bounds::Bounds,
    id: u64,
    display: Option<display::Display>,
    state_dirty: bool,
    composite_synced: Option<(u32, u64)>,
    mask: Buffer,
    mask_revision: u64,
    mask_dirty: bool,
    mask_uniform: UniformBuffer<MaskParams>,
    mask_group: BindGroup,
    uniform: UniformBuffer<GasParams>,
    groups: [BindGroup; 2],
    deposits: Vec<GpuDeposit>,
    read: usize,
    simulated: u32,
    applied: u64,
}
#[derive(Clone, Copy, ShaderType)]
struct MaskParams {
    origin: IVec4,
    window: IVec4,
    dims: UVec4,
}
struct GpuDeposit {
    serial: u64,
    step: u32,
    _uniform: UniformBuffer<GasParams>,
    groups: [BindGroup; 2],
}
fn compute_groups(
    device: &RenderDevice,
    layout: &BindGroupLayout,
    uniform: &UniformBuffer<GasParams>,
    gas_pools: &[Buffer; 2],
    slot: usize,
    mask: &Buffer,
) -> [BindGroup; 2] {
    std::array::from_fn(|i| {
        device.create_bind_group(
            "gas state ping pong",
            layout,
            &BindGroupEntries::sequential((
                uniform.binding().unwrap(),
                gas_slice_binding(gas_pools, slot, i),
                gas_slice_binding(gas_pools, slot, 1 - i),
                mask.as_entire_binding(),
            )),
        )
    })
}
struct GasSpecializer;
#[derive(Clone, Copy, PartialEq, Eq, Hash, SpecializerKey)]
struct Key {
    format: TextureFormat,
}
impl Specializer<RenderPipeline> for GasSpecializer {
    type Key = Key;
    fn specialize(
        &self,
        key: Key,
        d: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<Key>, BevyError> {
        d.fragment_mut()?.set_target(
            0,
            ColorTargetState {
                format: key.format,
                blend: None,
                write_mask: ColorWrites::ALL,
            },
        );
        Ok(key)
    }
}
#[derive(Component)]
struct DrawId {
    gas: CachedRenderPipelineId,
    water: CachedRenderPipelineId,
    ray_water: Option<CachedRenderPipelineId>,
    sky_bg: CachedRenderPipelineId,
    terrain: CachedRenderPipelineId,
}

/// Upper 90 degrees of the Kloofendal sky. Immutable for the pipeline's
/// lifetime, like the water normals, so cached bind groups can share it.
pub static RANGE_SKY: &[u8; 4096 * 1024 * 2] =
    include_bytes!("../../../data/asset-studio/world/range-sky.bin");

fn range_sky_view(device: &RenderDevice, queue: &RenderQueue) -> TextureView {
    let pixels = RANGE_SKY;
    let desc = TextureDescriptor {
        label: Some("range sky log radiance / warmth"),
        size: Extent3d { width: 4096, height: 1024, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rg8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    };
    device.create_texture_with_data(queue, &desc, TextureDataOrder::MipMajor, pixels)
        .create_view(&TextureViewDescriptor::default())
}

fn range_ground_view(
    device: &RenderDevice, queue: &RenderQueue, survey: Option<&GroundSurvey>,
    light: Option<&FringeLight>,
) -> TextureView {
    // A one-cell placeholder keeps the binding layout identical when there
    // is no survey. No map-sized allocation or upload on those scenes.
    let [width, height] = survey.map_or([1, 1], GroundSurvey::grid);
    const EMPTY: [u8; SURVEY_LAYERS as usize * 4] = [0; SURVEY_LAYERS as usize * 4];
    let pixels = survey.map_or(EMPTY.as_slice(), GroundSurvey::pixels);
    let desc = TextureDescriptor {
        label: Some("world survey: soil, drainage, exposure and land use"),
        size: Extent3d { width, height,
            depth_or_array_layers: survey.map_or(SURVEY_LAYERS, GroundSurvey::layers) },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let texture = device.create_texture_with_data(queue, &desc, TextureDataOrder::MipMajor, pixels);
    if let Some(light) = light {
        queue.write_texture(
            TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: Origin3d { x: 0, y: 0, z: SURVEY_LAYERS },
                aspect: TextureAspect::All,
            },
            &light.bytes,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            Extent3d { width, height, depth_or_array_layers: 2 },
        );
    }
    texture.create_view(&TextureViewDescriptor::default())
}

fn frag_entry(binding: u32, entry: BindGroupLayoutEntryBuilder) -> BindGroupLayoutEntry {
    entry.build(binding, ShaderStages::FRAGMENT)
}

fn comp_entry(binding: u32, entry: BindGroupLayoutEntryBuilder) -> BindGroupLayoutEntry {
    entry.build(binding, ShaderStages::COMPUTE)
}

fn bg_entry<'a>(binding: u32, resource: impl IntoBinding<'a>) -> BindGroupEntry<'a> {
    BindGroupEntry {
        binding,
        resource: resource.into_binding(),
    }
}

fn composite_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "gas composite",
        &[
            frag_entry(0, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(1, sampler(SamplerBindingType::Filtering)),
            frag_entry(2, texture_depth_2d()),
            frag_entry(3, uniform_buffer::<GasParams>(false)),
            frag_entry(4, storage_buffer_read_only::<Vec<GpuCell>>(false)),
            frag_entry(5, storage_buffer_read_only::<Vec<u32>>(false)),
            frag_entry(6, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(7, storage_buffer_read_only::<Vec<u32>>(false)),
            frag_entry(8, storage_buffer_read_only::<Vec<GpuCell>>(false)),
            frag_entry(11, uniform_buffer::<GpuLights>(true)),
            frag_entry(12, storage_buffer_read_only::<Vec<u32>>(false)),
            frag_entry(14, uniform_buffer::<GpuRegionsUniform>(false)),
            frag_entry(15, texture_2d_array(TextureSampleType::Float { filterable: false })),
            frag_entry(
                17,
                texture_2d_array(TextureSampleType::Float { filterable: false }),
            ),
            frag_entry(18, storage_buffer_read_only::<Vec<UVec4>>(false)),
            frag_entry(19, texture_2d(TextureSampleType::Uint)),
            frag_entry(21, texture_2d(TextureSampleType::Uint)),
            frag_entry(23, texture_depth_2d()),
            // Phase 5 WFX1 3D curl-worley plume detail + linear-repeat sampler (13/16 textures).
            frag_entry(31, texture_3d(TextureSampleType::Float { filterable: true })),
            frag_entry(32, sampler(SamplerBindingType::Filtering)),
            frag_entry(35, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(36, texture_cube(TextureSampleType::Float { filterable: true })),
            frag_entry(37, sampler(SamplerBindingType::Filtering)),
            frag_entry(38, uniform_buffer::<WorldSky>(false)),
            frag_entry(40, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(41, storage_buffer_read_only::<Vec<u32>>(false)),
        ],
    )
}

fn sky_bg_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "sky and horizon background",
        &[
            frag_entry(0, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(2, texture_depth_2d()),
            frag_entry(3, uniform_buffer::<GasParams>(false)),
            frag_entry(6, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(11, uniform_buffer::<GpuLights>(true)),
            frag_entry(21, texture_2d(TextureSampleType::Uint)),
            frag_entry(23, texture_depth_2d()),
            frag_entry(32, sampler(SamplerBindingType::Filtering)),
            frag_entry(33, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(35, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(36, texture_cube(TextureSampleType::Float { filterable: true })),
            frag_entry(37, sampler(SamplerBindingType::Filtering)),
            frag_entry(38, uniform_buffer::<WorldSky>(false)),
            frag_entry(40, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(50, texture_cube(TextureSampleType::Float { filterable: true })),
        ],
    )
}

fn water_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "water optical pass",
        &[
            frag_entry(0, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(2, texture_depth_2d()),
            frag_entry(3, uniform_buffer::<GasParams>(false)),
            frag_entry(5, storage_buffer_read_only::<Vec<u32>>(false)),
            frag_entry(6, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(7, storage_buffer_read_only::<Vec<u32>>(false)),
            frag_entry(9, texture_2d_array(TextureSampleType::Depth)),
            frag_entry(10, sampler(SamplerBindingType::Comparison)),
            frag_entry(11, uniform_buffer::<GpuLights>(true)),
            frag_entry(12, uniform_buffer::<hiz::WaterSsrUniform>(true)),
            frag_entry(14, uniform_buffer::<GpuRegionsUniform>(false)),
            frag_entry(15, texture_2d_array(TextureSampleType::Float { filterable: false })),
            frag_entry(17, texture_2d(TextureSampleType::Float { filterable: false })),
            frag_entry(18, storage_buffer_read_only::<Vec<UVec4>>(false)),
            frag_entry(20, storage_buffer_read_only::<Vec<u32>>(false)),
            frag_entry(23, texture_depth_2d()),
            // Packed water_norm_foam (29) + half-res 4-mip prev_hdr_color (30) + Hi-Z (17):
            // exact 16/16 sampled textures, 4/8 storage buffers.
            frag_entry(29, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(30, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(32, sampler(SamplerBindingType::Filtering)),
            frag_entry(33, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(34, texture_2d_array(TextureSampleType::Float { filterable: true })),
            frag_entry(35, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(36, texture_cube(TextureSampleType::Float { filterable: true })),
            frag_entry(37, sampler(SamplerBindingType::Filtering)),
            frag_entry(38, uniform_buffer::<WorldSky>(false)),
            frag_entry(40, texture_2d(TextureSampleType::Float { filterable: true })),
            frag_entry(46, texture_2d_array(TextureSampleType::Uint)),
            frag_entry(50, texture_cube(TextureSampleType::Float { filterable: true })),
        ],
    )
}

fn plume_half_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "gas plume half-res",
        &[
            comp_entry(2, texture_depth_2d()),
            comp_entry(3, uniform_buffer::<GasParams>(false)),
            comp_entry(4, storage_buffer_read_only::<Vec<GpuCell>>(false)),
            comp_entry(5, storage_buffer_read_only::<Vec<u32>>(false)),
            comp_entry(7, storage_buffer_read_only::<Vec<u32>>(false)),
            comp_entry(8, storage_buffer_read_only::<Vec<GpuCell>>(false)),
            comp_entry(11, uniform_buffer::<GpuLights>(true)),
            comp_entry(12, storage_buffer_read_only::<Vec<u32>>(false)),
            comp_entry(14, uniform_buffer::<GpuRegionsUniform>(false)),
            comp_entry(
                17,
                texture_storage_2d_array(
                    TextureFormat::Rgba16Float,
                    StorageTextureAccess::WriteOnly,
                ),
            ),
            comp_entry(23, texture_depth_2d()),
            comp_entry(31, texture_3d(TextureSampleType::Float { filterable: true })),
            comp_entry(32, sampler(SamplerBindingType::Filtering)),
            comp_entry(35, texture_2d(TextureSampleType::Float { filterable: true })),
            comp_entry(36, texture_cube(TextureSampleType::Float { filterable: true })),
            comp_entry(37, sampler(SamplerBindingType::Filtering)),
            comp_entry(38, uniform_buffer::<WorldSky>(false)),
            comp_entry(40, texture_2d(TextureSampleType::Float { filterable: true })),
        ],
    )
}

fn terrain_colour_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "terrain colour",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (2, texture_depth_2d()),
                (3, uniform_buffer::<GasParams>(false)),
                (5, storage_buffer_read_only::<Vec<u32>>(false)),
                (6, texture_2d(TextureSampleType::Float { filterable: true })),
                (7, storage_buffer_read_only::<Vec<u32>>(false)),
                (9, texture_2d_array(TextureSampleType::Depth)),
                (10, sampler(SamplerBindingType::Comparison)),
                (11, uniform_buffer::<GpuLights>(true)),
                (13, storage_buffer_read_only::<Vec<u32>>(false)),
                (
                    15,
                    texture_2d_array(TextureSampleType::Float { filterable: false }),
                ),
                (18, storage_buffer_read_only::<Vec<UVec4>>(false)),
                (20, storage_buffer_read_only::<Vec<u32>>(false)),
                (21, texture_2d(TextureSampleType::Uint)),
                (23, texture_depth_2d()),
                // Scanned CC0 terrain PBR arrays + 16x anisotropic repeat sampler.
                // Terrain pass including survey, sky, understory and solar transmission (16/16).
                (
                    24,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (
                    25,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (
                    26,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (
                    27,
                    texture_2d_array(TextureSampleType::Float { filterable: true }),
                ),
                (28, sampler(SamplerBindingType::Filtering)),
                (34, texture_2d_array(TextureSampleType::Float { filterable: true })),
                (35, texture_2d(TextureSampleType::Float { filterable: true })),
                (36, texture_cube(TextureSampleType::Float { filterable: true })),
                (37, sampler(SamplerBindingType::Filtering)),
                (38, uniform_buffer::<WorldSky>(false)),
                (39, texture_2d(TextureSampleType::Float { filterable: true })),
                (40, texture_2d(TextureSampleType::Float { filterable: true })),
                (41, storage_buffer_read_only::<Vec<u32>>(false)),
                (50, texture_cube(TextureSampleType::Float { filterable: true })),
            ),
        ),
    )
}

fn terrain_prepass_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "terrain prepass",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (2, texture_depth_2d()),
                (3, uniform_buffer::<GasParams>(false)),
                (5, storage_buffer_read_only::<Vec<u32>>(false)),
                (7, storage_buffer_read_only::<Vec<u32>>(false)),
                (41, storage_buffer_read_only::<Vec<u32>>(false)),
            ),
        ),
    )
}

fn tile_lights_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "tile lights cull",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (0, texture_depth_2d()),
                (3, uniform_buffer::<GasParams>(false)),
                (4, storage_buffer::<Vec<UVec4>>(false)),
                (12, storage_buffer_read_only::<Vec<u32>>(false)),
                (
                    13,
                    storage_buffer_read_only::<radiance_cache::GpuCombatLightBuffer>(false),
                ),
                (14, uniform_buffer::<GpuRegionsUniform>(false)),
                (23, texture_depth_2d()),
            ),
        ),
    )
}

fn gi_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "voxel gi half-res",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (2, texture_depth_2d()),
                (3, uniform_buffer::<GasParams>(false)),
                (5, storage_buffer_read_only::<Vec<u32>>(false)),
                (6, texture_2d(TextureSampleType::Float { filterable: true })),
                (7, storage_buffer_read_only::<Vec<u32>>(false)),
                (
                    15,
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
                (
                    16,
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
                (21, texture_2d(TextureSampleType::Uint)),
                (42, texture_3d(TextureSampleType::Float { filterable: true })),
                (43, texture_3d(TextureSampleType::Float { filterable: true })),
                (44, sampler(SamplerBindingType::Filtering)),
                (
                    47,
                    uniform_buffer::<radiance_cache::RadianceCacheParams>(false),
                ),
            ),
        ),
    )
}

fn init(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    shaders: Res<Shaders>,
    adapter: Res<bevy::render::renderer::RenderAdapterInfo>,
    fullscreen: Res<FullscreenShader>,
    preview: Option<ResMut<terrain_pbr::MaterialPreview>>,
) {
    let mask_layout = BindGroupLayoutDescriptor::new(
        "gas occupancy build",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<MaskParams>(false),
                storage_buffer_read_only::<Vec<u32>>(false),
                storage_buffer::<Vec<u32>>(false),
            ),
        ),
    );
    let mask_build = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gas occupancy build".into()),
        layout: vec![mask_layout.clone()],
        shader: shaders.mask.clone(),
        entry_point: Some("build".into()),
        ..default()
    });
    let upload_layout = BindGroupLayoutDescriptor::new(
        "terrain sparse upload",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                storage_buffer_read_only::<Vec<u32>>(false),
                storage_buffer_read_only::<Vec<u32>>(false),
                storage_buffer::<Vec<u32>>(false),
            ),
        ),
    );
    let upload = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("terrain sparse upload".into()),
        layout: vec![upload_layout.clone()],
        shader: shaders.upload.clone(),
        entry_point: Some("apply".into()),
        ..default()
    });
    let compute_layout = BindGroupLayoutDescriptor::new(
        "gas compute",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<GasParams>(false),
                storage_buffer_read_only::<Vec<GpuCell>>(false),
                storage_buffer::<Vec<GpuCell>>(false),
                storage_buffer_read_only::<Vec<u32>>(false),
            ),
        ),
    );
    let init = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gas injection".into()),
        layout: vec![compute_layout.clone()],
        shader: shaders.compute.clone(),
        entry_point: Some("init".into()),
        ..default()
    });
    let step = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gas transport combustion".into()),
        layout: vec![compute_layout.clone()],
        shader: shaders.compute.clone(),
        entry_point: Some("step".into()),
        ..default()
    });
    let tile_lights_layout = tile_lights_layout();
    let tile_lights_build = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("tile lights cull".into()),
        layout: vec![tile_lights_layout.clone()],
        shader: shaders.tile_lights.clone(),
        entry_point: Some("build".into()),
        ..default()
    });
    let gi_layout = gi_layout();
    let gi_build = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("voxel gi half-res".into()),
        layout: vec![gi_layout.clone()],
        shader: shaders.voxel_gi.clone(),
        entry_point: Some("build".into()),
        ..default()
    });
    let plume_half_layout = plume_half_layout();
    let plume_half_build = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gas plume half-res".into()),
        layout: vec![plume_half_layout.clone()],
        shader: shaders.plume_half.clone(),
        entry_point: Some("build".into()),
        ..default()
    });
    let surf_half_layout = BindGroupLayoutDescriptor::new(
        "gas surface shadow half-res",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (2, texture_depth_2d()),
                (3, uniform_buffer::<GasParams>(false)),
                (4, storage_buffer_read_only::<Vec<GpuCell>>(false)),
                (5, storage_buffer_read_only::<Vec<u32>>(false)),
                (6, texture_2d(TextureSampleType::Float { filterable: true })),
                (7, storage_buffer_read_only::<Vec<u32>>(false)),
                (12, storage_buffer_read_only::<Vec<u32>>(false)),
                (14, uniform_buffer::<GpuRegionsUniform>(false)),
                (
                    19,
                    texture_storage_2d(TextureFormat::Rgba32Uint, StorageTextureAccess::WriteOnly),
                ),
                (21, texture_2d(TextureSampleType::Uint)),
            ),
        ),
    );
    let surf_half_build = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("gas surface shadow half-res".into()),
        layout: vec![surf_half_layout.clone()],
        shader: shaders.surf_half.clone(),
        entry_point: Some("build".into()),
        ..default()
    });
    let draw_layout = composite_layout();
    let desc = RenderPipelineDescriptor {
        label: Some("gas display voxels".into()),
        layout: vec![draw_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shaders.draw.clone(),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    };
    // Terrain is an opaque surface. It writes directly into the main colour
    // attachment, without sampling or switching the postprocess targets.
    let colour_layout = terrain_colour_layout();
    let mut colour_desc = desc.clone();
    colour_desc.label = Some("voxel world colour".into());
    colour_desc.layout = vec![colour_layout.clone()];
    let colour_fragment = colour_desc.fragment.as_mut().unwrap();
    colour_fragment.entry_point = Some("terrain_fragment".into());
    colour_fragment.targets.push(Some(ColorTargetState {
        format: TextureFormat::R8Uint,
        blend: None,
        write_mask: ColorWrites::RED,
    }));
    let water_layout = water_layout();
    let mut water_desc = desc.clone();
    water_desc.label = Some("water optical pass".into());
    water_desc.layout = vec![water_layout.clone()];
    water_desc.fragment.as_mut().unwrap().shader = shaders.water.clone();
    water_desc.fragment.as_mut().unwrap().entry_point = Some("water_fragment".into());
    water_desc.depth_stencil = Some(DepthStencilState {
        format: TextureFormat::Depth32Float,
        depth_write_enabled: Some(true),
        depth_compare: Some(CompareFunction::GreaterEqual),
        stencil: default(),
        bias: default(),
    });
    let sky_bg_layout = sky_bg_layout();
    let mut sky_bg_desc = desc.clone();
    sky_bg_desc.label = Some("sky and horizon background".into());
    sky_bg_desc.layout = vec![sky_bg_layout.clone()];
    sky_bg_desc.fragment.as_mut().unwrap().entry_point = Some("sky_background_fragment".into());
    // The shared shader has three fragment entry points.
    let mut desc = desc;
    desc.fragment.as_mut().unwrap().entry_point = Some("fragment".into());
    let terrain_layout = terrain_prepass_layout();
    let prepass_desc = RenderPipelineDescriptor {
        label: Some("voxel world depth and normals".into()),
        layout: vec![terrain_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shaders.terrain.clone(),
            entry_point: Some("fragment".into()),
            targets: vec![Some(ColorTargetState {
                format: NORMAL_PREPASS_FORMAT,
                blend: None,
                write_mask: ColorWrites::ALL,
            }), Some(ColorTargetState {
                format: TextureFormat::R8Uint,
                blend: None,
                write_mask: ColorWrites::RED,
            })],
            ..default()
        }),
        depth_stencil: Some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::GreaterEqual),
            stencil: default(),
            bias: default(),
        }),
        ..default()
    };
    let exterior = hinterland::Exterior::new(&cache, &prepass_desc, &shaders.terrain);
    let terrain_prepass = cache.queue_render_pipeline(prepass_desc);
    let terrain = device.create_buffer(&BufferDescriptor {
        label: Some("packed terrain materials"),
        size: ((TERRAIN_WORDS + distant::WORDS) * 4) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let metric = device.create_buffer(&BufferDescriptor {
        label: Some("laboratory metric cells"),
        size: ((8192 + 16) * 4 * 4) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let gas_pools = std::array::from_fn(|buf| {
        device.create_buffer(&BufferDescriptor {
            label: Some(if buf == 0 {
                "gas state pool 0"
            } else {
                "gas state pool 1"
            }),
            size: REGIONS as u64 * GAS_SLICE_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    });
    let display_pool = device.create_buffer(&BufferDescriptor {
        label: Some("gas display pool"),
        size: REGIONS as u64 * DISPLAY_SLICE_BYTES,
        usage: BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let bounds_pool = device.create_buffer(&BufferDescriptor {
        label: Some("gas bounds pool"),
        size: REGIONS as u64 * BOUNDS_SLICE_BYTES,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let tile_lights = device.create_buffer(&BufferDescriptor {
        label: Some("tile battle light masks"),
        size: (MAX_TILE_LIGHTS * 16) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let ground_detail_buf = device.create_buffer(&BufferDescriptor {
        label: Some("ground stamps and water shoreline"),
        size: wakes::TOTAL_BYTES,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | if wakes::profiling() {
            BufferUsages::COPY_SRC
        } else {
            BufferUsages::empty()
        },
        mapped_at_creation: false,
    });
    commands.insert_resource(wakes::WakeField(ground_detail_buf.clone()));
    // Upload once. Airborne material and the intact surface share the same texels.
    commands.insert_resource(terrain_pbr::TerrainPbrGpu::with_preview(
        &device, &queue, preview,
    ));
    let clouds = clouds::Deck::upload(&device, &queue);
    commands.insert_resource(clouds.clone());
    commands.insert_resource(Pipeline {
        terrain_cast: terrain_cast::TerrainCast::new(&cache, shaders.terrain_cast.clone()),
        clouds,
        mask_layout,
        mask_build,
        upload_layout,
        upload,
        compute_layout,
        tile_lights_layout,
        tile_lights_build,
        gi_layout,
        gi_build,
        plume_half_layout,
        plume_half_build,
        surf_half_layout,
        surf_half_build,
        draw_layout,
        water_layout,
        sky_bg_layout,
        colour_layout,
        init,
        step,
        draws: Variants::new(GasSpecializer, desc),
        paths: path_lighting::Pass::new(&device, &adapter, &cache, shaders.paths.as_ref()),
        ray_water: water_rays::Pass::new(&device, &adapter, &water_desc, shaders.water_ray_shader.as_ref()),
        waters: Variants::new(GasSpecializer, water_desc),
        sky_bgs: Variants::new(GasSpecializer, sky_bg_desc),
        colours: Variants::new(GasSpecializer, colour_desc),
        sampler: device.create_sampler(&SamplerDescriptor {
            label: Some("gas scene linear clamp"),
            address_mode_u: AddressMode::ClampToEdge,
            address_mode_v: AddressMode::ClampToEdge,
            address_mode_w: AddressMode::ClampToEdge,
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..default()
        }),
        uniform: UniformBuffer::from(GasParams::default()),
        regions_uniform: UniformBuffer::from(GpuRegionsUniform::default()),
        gas_pools,
        display_pool,
        bounds_pool,
        tile_lights,
        tile_lights_cap: MAX_TILE_LIGHTS,
        tile_lights_built_for: None,
        tile_lights_has_active_data: false,
        gas_regions_stepped: false,
        half_targets: None,
        regions: std::array::from_fn(|_| None),
        bricks: bricks::Bricks::new(
            &device,
            &cache,
            shaders.bricks.clone(),
            shaders.distant_mip.clone(),
        ),
        distant_mip: distant_mip::DistantMip::new(
            &device,
            &cache,
            shaders.distant_mip.clone(),
        ),
        display: display::DisplayPipeline::new(&cache, shaders.display.clone()),
        bounds: bounds::BoundsPipeline::new(&cache, shaders.bounds.clone()),
        terrain,
        patch_spans_buf: None,
        patch_values_buf: None,
        cached_upload_group: None,
        cached_prepass_group: None,
        cached_tile_lights_group: None,
        cached_gi_group: None,
        cached_colour_group: None,
        cached_water_group: None,
        cached_sky_bg_group: None,
        cached_surf_half_group: None,
        cached_plume_half_group: None,
        cached_composite_groups: [None, None],
        composite_cursor: 0,
        metric,
        metric_bytes: (8192 + 16) * 4 * 4,
        metric_revision: u64::MAX,
        prop_revision: u64::MAX,
        ground_detail_buf,
        last_water_waves: default(),
        last_sky_mask: default(),
        ground_detail_revision: 0,
        ground_detail_stamps_rev: 0,
        ground_detail_water_rev: 0,
        terrain_revision: 0,
        distant_revision: 0,
        ready_frames: 0,
        terrain_layout,
        terrain_prepass,
        terrain_motion: None,
        exterior,
        water: crate::water_optics::WaterDepth::new(&device,&cache,shaders.terrain.clone()),
        range_sky: range_sky_view(&device, &queue),
        terrain_sky: UniformBuffer::from(WorldSky::default()),
        sky_filter: WorldSky::sampler(&device),
        range_ground: range_ground_view(&device, &queue, None, None),
        plant_cover: plant_cover::Gpu::new(&device, &queue, None),
        installed_survey: None,
        installed_fringe: None,
        installed_sun: None,
        world_vfx: world_vfx::WorldVfxGpu::load(&device, &queue),
    });
}

fn le_bytes(words: &[u32]) -> std::borrow::Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        std::borrow::Cow::Borrowed(bytemuck::cast_slice(words))
    }
    #[cfg(target_endian = "big")]
    {
        std::borrow::Cow::Owned(words.iter().flat_map(|v| v.to_le_bytes()).collect())
    }
}

fn prepare(
    mut commands: Commands,
    mut pipeline: ResMut<Pipeline>,
    pbr: Res<terrain_pbr::TerrainPbrGpu>,
    input: Res<GasInput>,
    gpu: (Res<RenderDevice>, Res<RenderQueue>),
    cache: Res<PipelineCache>,
    views: Query<(
        Entity, &ExtractedView, Option<&bevy::render::camera::TemporalJitter>,
        Option<&bevy::core_pipeline::prepass::PreviousViewData>,
    ), With<GasCamera>>,
    trace: Option<Res<crate::timeline::RenderTrace>>,
) -> Result<(), BevyError> {
    let (device, queue) = gpu;
    // A skipped or warming view must never reuse the previous frame's mask.
    if let Some(targets) = &mut pipeline.half_targets {
        targets.prepassed = None;
        targets.shaded = None;
        targets.filtered = None;
    }
    if let Some(paths) = &mut pipeline.paths {
        paths.begin_frame();
    }
    pipeline.water.prepare(&device,&queue,&input.water_regions);
    if let Some(rt) = &mut pipeline.ray_water {
        rt.prepare(&device, &queue, &cache, &input);
    }
    // The local contact pages follow the shoreline atlas in the same buffer.
    // Header zero retires old data. No copy for identical paused frames.
    if input.water_waves.changed(&pipeline.last_water_waves) {
        queue.write_buffer(
            &pipeline.ground_detail_buf,
            (ground_detail::TOTAL_WORDS * 4) as u64,
            le_bytes(input.water_waves.words()).as_ref(),
        );
        pipeline.last_water_waves.clone_from(&input.water_waves);
    }
    if input.sky_mask.changed(&pipeline.last_sky_mask) {
        queue.write_buffer(
            &pipeline.ground_detail_buf,
            (sky_mask::BASE * 4) as u64,
            le_bytes(input.sky_mask.words()).as_ref(),
        );
        pipeline.last_sky_mask.clone_from(&input.sky_mask);
    }
    pipeline.plant_cover.prepare(&device,&queue,input.plant_cover.as_ref());
    let same_survey = match (&pipeline.installed_survey, &input.ground_survey) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    };
    let light = input.fringe_light.as_ref().filter(|l| {
        input.ground_survey.as_ref().is_some_and(|s| {
            Arc::ptr_eq(&l.source, s)
                && s.layers() >= crate::ground_survey::HORIZON_LAYERS
                && l.bytes.len() == s.pixels().len() / s.layers() as usize * 2
        })
    });
    let same_light = match (pipeline.installed_fringe.as_ref(), light) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a,b),
        _ => false,
    };
    if !same_survey || !same_light {
        pipeline.range_ground = range_ground_view(&device, &queue,
            input.ground_survey.as_deref(), light.map(Arc::as_ref));
        pipeline.installed_survey.clone_from(&input.ground_survey);
        pipeline.installed_fringe = light.cloned();
        pipeline.installed_sun = None;
    }
    {
        let pipeline = &mut *pipeline;
        solar::upload(
            input.ground_survey.as_ref(),
            &mut pipeline.installed_sun,
            input.sun_rows.as_ref(),
            |width, row, bytes| {
                queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: pipeline.range_ground.texture(),
                        mip_level: 0,
                        origin: Origin3d { x: 0, y: row, z: 3 },
                        aspect: TextureAspect::All,
                    },
                    bytes,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: Some(1),
                    },
                    Extent3d { width, height: 1, depth_or_array_layers: 1 },
                );
            },
        );
    }
    if pipeline.metric_revision != input.metric_revision {
        let bytes = input.metric_words.len() * 4;
        if bytes != pipeline.metric_bytes {
            pipeline.metric = device.create_buffer(&BufferDescriptor {
                label: Some("laboratory metric cells"),
                size: bytes as u64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            pipeline.metric_bytes = bytes;
        }
        queue.write_buffer(&pipeline.metric, 0, le_bytes(&input.metric_words).as_ref());
        pipeline.metric_revision = input.metric_revision;
    }
    if pipeline.ground_detail_revision != input.ground_detail.revision
        && input.ground_detail.words.len() == ground_detail::TOTAL_WORDS
    {
        let words = &input.ground_detail.words;
        if pipeline.ground_detail_revision == 0 {
            queue.write_buffer(&pipeline.ground_detail_buf, 0, le_bytes(words).as_ref());
        } else {
            let stamps_changed =
                pipeline.ground_detail_stamps_rev != input.ground_detail.stamps_revision;
            let water_changed =
                pipeline.ground_detail_water_rev != input.ground_detail.water_gpu_revision;
            if stamps_changed {
                let refs_end = ground_detail::REFS_BASE
                    + (input.ground_detail.active_refs as usize).min(ground_detail::REFS_WORDS);
                queue.write_buffer(
                    &pipeline.ground_detail_buf,
                    0,
                    le_bytes(&words[..ground_detail::GRID_BASE + input.ground_detail.active_grid]).as_ref(),
                );
                if refs_end > ground_detail::REFS_BASE {
                    queue.write_buffer(
                        &pipeline.ground_detail_buf,
                        (ground_detail::REFS_BASE * 4) as u64,
                        le_bytes(&words[ground_detail::REFS_BASE..refs_end]).as_ref(),
                    );
                }
                let stamps_words =
                    ((input.ground_detail.active_stamps as usize) * 8).min(ground_detail::STAMPS_WORDS);
                if stamps_words > 0 {
                    let s0 = ground_detail::STAMPS_BASE;
                    queue.write_buffer(
                        &pipeline.ground_detail_buf,
                        (s0 * 4) as u64,
                        le_bytes(&words[s0..s0 + stamps_words]).as_ref(),
                    );
                }
            } else if water_changed {
                queue.write_buffer(
                    &pipeline.ground_detail_buf,
                    0,
                    le_bytes(&words[..ground_detail::HEADER_WORDS]).as_ref(),
                );
            }
            if water_changed {
                let w0 = ground_detail::WATER_BASE;
                let w1 = ground_detail::water_end(words[1]);
                queue.write_buffer(
                    &pipeline.ground_detail_buf,
                    (w0 * 4) as u64,
                    le_bytes(&words[w0..w1]).as_ref(),
                );
            }
        }
        pipeline.ground_detail_revision = input.ground_detail.revision;
        pipeline.ground_detail_stamps_rev = input.ground_detail.stamps_revision;
        pipeline.ground_detail_water_rev = input.ground_detail.water_gpu_revision;
        input
            .ground_detail
            .uploaded
            .store(input.ground_detail.revision, Ordering::Release);
    }
    let trace = trace.as_ref().and_then(|t| t.0.as_ref());
    let scope = trace.map(|t| t.scope("gas_prepare"));
    let mut work = trace.map(|_| input.profile_work());
    let views_scope = trace.map(|t| t.scope("gas_views_uniform"));
    let started = input
        .timings
        .enabled
        .load(Ordering::Relaxed)
        .then(std::time::Instant::now);
    let mut allocated_ns = 0;
    let mut params = input.params;
    params.terrain_pbr.x = if pbr.loaded { 1.0 } else { 0.0 };
    if params.terrain_pbr.z <= 0.0 {
        params.terrain_pbr.z = 1.0 / 320.0;
    }
    if params.terrain_pbr.w <= 0.0 {
        params.terrain_pbr.w = 1.0 / 48.0;
    }
    // terrain.w is checked as a positive prop bit by the decoration path.
    // Write the negative mode only on the extracted copy for this view.
    if input.parked_window() {
        params.terrain.w = -1.0;
    } else if !input.prop_mask.is_empty() && params.world_quality.x > 0.5 {
        params.terrain.w = 1.0;
        if input.prop_revision != pipeline.prop_revision {
            queue.write_buffer(&pipeline.bricks.buffer, (crate::world_props::damage::BASE * 4) as u64,
                le_bytes(&input.prop_mask).as_ref());
            pipeline.prop_revision = input.prop_revision;
        }
    }
    params.terrain_wrap = Vec4::new(
        (input.window.origin[0] as u32 % input.window.dims[0].max(1)) as f32,
        (input.window.origin[1] as u32 % input.window.dims[1].max(1)) as f32,
        (input.window.origin[2] as u32 % input.window.dims[2].max(1)) as f32,
        input.params.terrain_wrap.w,
    );
    for (entity, view, jitter, previous) in &views {
        let sampled = temporal::sampled_projection(view, jitter);
        params.world_from_clip = view.world_from_view.to_matrix() * sampled.inverse();
        params.clip_from_world = params.world_from_clip.inverse();
        if jitter.is_some() || previous.is_some() {
            let view_from_world = Mat4::from(view.world_from_view.affine().inverse());
            (params.stable_from_clip, params.previous_from_clip) =
                temporal::reprojection(view.clip_from_view, sampled, view_from_world, previous);
        }
        params.camera = view.world_from_view.translation().extend(1.0);
        pipeline.exterior.prepare(&params, input.ground_survey.as_deref());
        let key = Key {
            format: view.target_format,
        };
        let gas = pipeline.draws.specialize(&cache, key)?;
        let water = pipeline.waters.specialize(&cache, key)?;
        let ray_water = pipeline.ray_water.as_mut().map(|rt| rt.specialize(&cache, key)).transpose()?;
        let sky_bg = pipeline.sky_bgs.specialize(&cache, key)?;
        let terrain = pipeline.colours.specialize(&cache, key)?;
        commands.entity(entity).insert(DrawId {
            gas,
            water,
            ray_water,
            sky_bg,
            terrain,
        });
    }
    pipeline.tile_lights_built_for = None;
    pipeline.gas_regions_stepped = false;
    if pipeline.regions_uniform.buffer().is_none() {
        pipeline.regions_uniform.write_buffer(&device, &queue);
    }
    params.control.z = 0.0;
    params.control.w = -1.0; // base pass, without raymarching a plume
    pipeline.uniform.set(params);
    pipeline.uniform.write_buffer(&device, &queue);
    if let Some(scope) = views_scope {
        scope.complete(work.unwrap());
    }
    let upload_scope = trace.map(|t| t.scope("gas_terrain_upload"));
    if pipeline.terrain_revision != input.terrain_revision {
        assert!(input.window.words() <= TERRAIN_WORDS);
        let count = input.patch_words.len();
        // Bound per-workgroup serial writes when a few ranges are much longer
        // than the usual short rows of a streamed window.
        const WORDS_PER_UPLOAD_SPAN: usize = 512;
        let descriptors = input
            .patches
            .iter()
            .map(|r| r.len().div_ceil(WORDS_PER_UPLOAD_SPAN))
            .sum::<usize>();
        if let Some(compute) = cache.get_compute_pipeline(pipeline.upload).filter(|_| {
            input.patches.len() > 128
                && count > 0
                && count * 4 <= device.limits().max_storage_buffer_binding_size as usize
                && (1 + descriptors * 3) * 4
                    <= device.limits().max_storage_buffer_binding_size as usize
        }) {
            let mut spans = Vec::with_capacity(1 + descriptors * 3);
            spans.push(descriptors as u32);
            let mut offset = 0u32;
            for (start, words) in input.patches() {
                for chunk in (0..words.len()).step_by(WORDS_PER_UPLOAD_SPAN) {
                    spans.extend_from_slice(&[
                        (start + chunk) as u32,
                        offset + chunk as u32,
                        (words.len() - chunk).min(WORDS_PER_UPLOAD_SPAN) as u32,
                    ]);
                }
                offset += words.len() as u32;
            }
            debug_assert_eq!(offset as usize, count);
            debug_assert_eq!((spans.len() - 1) / 3, descriptors);
            let descriptor_bytes = le_bytes(&spans);
            let value_bytes = le_bytes(&input.patch_words);
            if pipeline
                .patch_spans_buf
                .as_ref()
                .is_none_or(|(_, cap)| *cap < spans.len())
            {
                let next_cap = spans.len().next_power_of_two().max(4096);
                let buf = device.create_buffer(&BufferDescriptor {
                    label: Some("terrain patch spans"),
                    size: (next_cap * 4) as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                pipeline.patch_spans_buf = Some((buf, next_cap));
            }
            if pipeline
                .patch_values_buf
                .as_ref()
                .is_none_or(|(_, cap)| *cap < input.patch_words.len())
            {
                let next_cap = input.patch_words.len().next_power_of_two().max(4096);
                let buf = device.create_buffer(&BufferDescriptor {
                    label: Some("terrain patch values"),
                    size: (next_cap * 4) as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                pipeline.patch_values_buf = Some((buf, next_cap));
            }
            let spans_buf = &pipeline.patch_spans_buf.as_ref().expect("spans buf").0;
            let values_buf = &pipeline.patch_values_buf.as_ref().expect("values buf").0;
            queue.write_buffer(spans_buf, 0, descriptor_bytes.as_ref());
            queue.write_buffer(values_buf, 0, value_bytes.as_ref());
            if let Some(work) = &mut work {
                work.terrain_writes += 2;
                work.terrain_bytes += (descriptor_bytes.len() + value_bytes.len()) as u64;
            }
            let upload_ids = [spans_buf.id(), values_buf.id(), pipeline.terrain.id()];
            if pipeline
                .cached_upload_group
                .as_ref()
                .is_none_or(|(ids, _)| *ids != upload_ids)
            {
                let bg = device.create_bind_group(
                    "terrain sparse upload",
                    &cache.get_bind_group_layout(&pipeline.upload_layout),
                    &BindGroupEntries::sequential((
                        spans_buf.as_entire_binding(),
                        values_buf.as_entire_binding(),
                        pipeline.terrain.as_entire_binding(),
                    )),
                );
                pipeline.cached_upload_group = Some((upload_ids, bg));
            }
            let (_, group) = pipeline
                .cached_upload_group
                .as_ref()
                .expect("cached terrain upload group");
            let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
                label: Some("terrain sparse upload"),
            });
            {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some("terrain sparse upload"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(compute);
                pass.set_bind_group(0, group, &[]);
                let groups = (descriptors as u32).div_ceil(4);
                pass.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
            }
            // Submit before the frame's passes, making the new terrain visible
            // to depth, shadows and gas in this same frame.
            queue.submit([encoder.finish()]);
            if let Some(work) = &mut work {
                work.terrain_submits += 1;
            }
        } else {
            for (start, words) in input.patches() {
                let bytes = le_bytes(words);
                queue.write_buffer(&pipeline.terrain, start as u64 * 4, bytes.as_ref());
                if let Some(work) = &mut work {
                    work.terrain_writes += 1;
                    work.terrain_bytes += bytes.len() as u64;
                }
            }
        }
        pipeline.terrain_revision = input.terrain_revision;
        input
            .uploaded
            .store(input.terrain_revision, Ordering::Release);
    }
    let mut distant_uploaded = false;
    if pipeline.distant_revision != input.distant_uploads.revision {
        distant_uploaded = true;
        for (offset, words) in &input.distant_uploads.patches {
            assert!(*offset + words.len() <= distant::WORDS);
            queue.write_buffer(
                &pipeline.terrain,
                ((TERRAIN_WORDS + offset) * 4) as u64,
                le_bytes(words).as_ref(),
            );
        }
        if let Some(work) = &mut work {
            work.terrain_writes += input.distant_uploads.patches.len() as u64;
            work.terrain_bytes += work.distant_words * 4;
        }
        pipeline.distant_revision = input.distant_uploads.revision;
        input
            .distant_uploads
            .acknowledged
            .store(input.distant_uploads.revision, Ordering::Release);
    }
    if let Some(scope) = upload_scope {
        scope.complete(work.unwrap());
    }
    let bricks_scope = trace.map(|t| t.scope("gas_bricks"));
    let terrain_buffer = pipeline.terrain.clone();
    pipeline.bricks.sync_canopy(&input.canopy, &queue);
    pipeline.bricks.prepare(
        input.window,
        &input.ground_history,
        &input.patches,
        distant_uploaded,
        &input.distant_uploads.patches,
        params.distant,
        params.distant_bounds,
        &terrain_buffer,
        &device,
        &queue,
        &cache,
    );
    pipeline.distant_mip.prepare(
        distant_uploaded,
        &input.distant_uploads.patches,
        params.distant,
        params.distant_bounds,
        &terrain_buffer,
        &device,
        &queue,
        &cache,
    );
    if let Some(scope) = bricks_scope {
        scope.complete(crate::timeline::Workload {
            terrain_writes: 0,
            terrain_bytes: 0,
            terrain_submits: 0,
            ..work.unwrap()
        });
    }
    let regions_scope = trace.map(|t| t.scope("gas_regions"));
    if let Some(work) = &mut work {
        work.deposits = 0;
    }
    let layout = cache.get_bind_group_layout(&pipeline.compute_layout);
    let mask_layout = cache.get_bind_group_layout(&pipeline.mask_layout);
    let Pipeline {
        regions,
        display,
        bounds,
        gas_pools,
        display_pool,
        bounds_pool,
        ..
    } = &mut *pipeline;
    for (slot_index, (slot, source)) in regions
        .iter_mut()
        .zip(&input.atmosphere.regions)
        .enumerate()
    {
        let Some(source) = source else {
            *slot = None;
            continue;
        };
        let mut p = source.params;
        p.world_from_clip = params.world_from_clip;
        p.clip_from_world = params.clip_from_world;
        p.camera = params.camera;
        p.sun = params.sun;
        p.sky = params.sky;
        p.terrain = params.terrain;
        p.terrain_origin = params.terrain_origin;
        p.terrain_wrap = params.terrain_wrap;
        p.section = params.section;
        p.distant = params.distant;
        p.distant_bounds = params.distant_bounds;
        p.weapon.y = params.weapon.y;
        p.weapon.w = params.weapon.w;
        p.look = params.look;
        p.control.y = input.atmosphere.clock.saturating_sub(source.last) as f32;
        p.control.z = source.opacity(input.atmosphere.clock);
        p.control.w = 1.0; // overlay: the terrain and beam have already been drawn
        if slot.as_ref().is_none_or(|r| r.id != source.id) {
            if let Some(work) = &mut work {
                work.new_regions += 1;
            }
            let allocation = started.map(|_| std::time::Instant::now());
            let mask = device.create_buffer(&BufferDescriptor {
                label: Some("gas solid geometry"),
                size: (GAS_CELLS * 4) as u64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut mask_uniform = UniformBuffer::from(MaskParams {
                origin: p.origin.as_ivec4(),
                window: p.terrain_origin.as_ivec4(),
                dims: p.terrain.as_uvec4(),
            });
            mask_uniform.write_buffer(&device, &queue);
            let mask_group = device.create_bind_group(
                "gas occupancy build",
                &mask_layout,
                &BindGroupEntries::sequential((
                    mask_uniform.binding().unwrap(),
                    terrain_buffer.as_entire_binding(),
                    mask.as_entire_binding(),
                )),
            );
            let mut uniform = UniformBuffer::from(p);
            uniform.write_buffer(&device, &queue);
            let groups = compute_groups(&device, &layout, &uniform, gas_pools, slot_index, &mask);
            *slot = Some(GpuRegion {
                bounds: bounds::Bounds::new(
                    slot_index,
                    gas_pools,
                    bounds_pool,
                    bounds,
                    &device,
                    &cache,
                ),
                id: source.id,
                display: None,
                state_dirty: true,
                composite_synced: None,
                mask,
                mask_revision: 0,
                mask_dirty: false,
                mask_uniform,
                mask_group,
                uniform,
                groups,
                deposits: vec![],
                read: 0,
                simulated: 0,
                applied: 0,
            });
            if let Some(allocation) = allocation {
                allocated_ns += allocation.elapsed().as_nanos() as u64;
            }
        }
        let r = slot.as_mut().unwrap();
        r.uniform.set(p);
        r.uniform.write_buffer(&device, &queue);
        display::Display::prepare(
            &mut r.display,
            slot_index,
            &p,
            &r.uniform,
            gas_pools,
            display_pool,
            bounds_pool,
            display,
            &device,
            &cache,
        );
        if r.mask_revision != source.mask_revision {
            if source.mask.is_empty() {
                r.mask_uniform.set(MaskParams {
                    origin: p.origin.as_ivec4(),
                    window: p.terrain_origin.as_ivec4(),
                    dims: p.terrain.as_uvec4(),
                });
                r.mask_uniform.write_buffer(&device, &queue);
                r.mask_dirty = true;
            } else {
                let bytes: Vec<u8> = source.mask.iter().flat_map(|v| v.to_le_bytes()).collect();
                queue.write_buffer(&r.mask, 0, &bytes);
            }
            r.mask_revision = source.mask_revision;
        }
        r.deposits.clear();
        for deposit in source.deposits.iter().filter(|d| d.serial > r.applied) {
            let mut p = deposit.params;
            p.control.z = 1.0;
            p.control.w = if deposit.serial == source.id {
                0.0
            } else {
                1.0
            };
            let mut uniform = UniformBuffer::from(p);
            uniform.write_buffer(&device, &queue);
            let groups = compute_groups(&device, &layout, &uniform, gas_pools, slot_index, &r.mask);
            if let Some(work) = &mut work {
                work.deposits += 1;
            }
            r.deposits.push(GpuDeposit {
                serial: deposit.serial,
                step: deposit.step,
                _uniform: uniform,
                groups,
            });
        }
    }
    if let Some(scope) = regions_scope {
        scope.complete(crate::timeline::Workload {
            terrain_writes: 0,
            terrain_bytes: 0,
            terrain_submits: 0,
            ..work.unwrap()
        });
    }
    if let Some(started) = started {
        let elapsed = started.elapsed().as_nanos() as u64;
        input
            .timings
            .prepare_peak_ns
            .fetch_max(elapsed, Ordering::Relaxed);
        input
            .timings
            .allocation_peak_ns
            .fetch_max(allocated_ns, Ordering::Relaxed);
        input.timings.prepare_ns.store(elapsed, Ordering::Relaxed);
        input
            .timings
            .allocation_ns
            .store(allocated_ns, Ordering::Relaxed);
        input.timings.active_regions.store(
            input.atmosphere.regions.iter().flatten().count() as u64,
            Ordering::Relaxed,
        );
    }
    if let Some(scope) = scope {
        scope.complete(work.unwrap());
    }
    Ok(())
}

fn terrain_prepass(
    view: ViewQuery<(Entity, &ViewDepthTexture, &ViewPrepassTextures), With<GasCamera>>,
    mut pipeline: ResMut<Pipeline>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (entity, depth, prepass) = view.into_inner();
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "terrain-bricks");
    let bricks_ready = pipeline.bricks.encode(&cache, ctx.command_encoder());
    let mip_ready = pipeline.distant_mip.encode(&cache, ctx.command_encoder());
    let ready = bricks_ready && mip_ready;
    span.end(ctx.command_encoder());
    if !ready {
        return;
    }
    let (Some(mut draw), Some(normals), Some(copy)) = (
        cache.get_render_pipeline(pipeline.terrain_prepass),
        prepass.normal.as_ref(),
        prepass.depth.as_ref(),
    ) else {
        return;
    };
    let mut velocity = None;
    if let Some(target) = prepass.motion_vectors.as_ref() {
        let base = pipeline.terrain_prepass;
        let id = *pipeline.terrain_motion.get_or_insert_with(|| temporal::motion_pipeline(&cache, base));
        if let Some(with_motion) = cache.get_render_pipeline(id) {
            draw = with_motion;
            velocity = Some(RenderPassColorAttachment {
                view: &target.texture.default_view,
                depth_slice: None, resolve_target: None,
                ops: Operations { load: LoadOp::Load, store: StoreOp::Store },
            });
        }
    }
    // Snapshot mesh-only depth into prepass.depth before terrain-prepass so the
    // terrain raymarcher caps rays at mesh_t + 0.02 behind buildings/tanks/trees.
    ctx.command_encoder().copy_texture_to_texture(
        depth.texture.as_image_copy(),
        copy.texture.texture.as_image_copy(),
        prepass.size,
    );
    let uniform_id = pipeline.uniform.buffer().expect("gas uniform buffer").id();
    let mesh_depth_view = &copy.texture.default_view;
    let mesh_depth_id = mesh_depth_view.id();
    let prepass_ids = [
        uniform_id,
        pipeline.terrain.id(),
        pipeline.bricks.buffer.id(),
        pipeline.distant_mip.buffer.id(),
    ];
    if pipeline
        .cached_prepass_group
        .as_ref()
        .is_none_or(|(tk, bk, _)| *tk != mesh_depth_id || *bk != prepass_ids)
    {
        let bg = ctx.render_device().create_bind_group(
            "voxel prepass",
            &cache.get_bind_group_layout(&pipeline.terrain_layout),
            &BindGroupEntries::with_indices((
                (2, mesh_depth_view),
                (3, pipeline.uniform.binding().unwrap()),
                (5, pipeline.terrain.as_entire_binding()),
                (7, pipeline.bricks.buffer.as_entire_binding()),
                (41, pipeline.distant_mip.buffer.as_entire_binding()),
            )),
        );
        pipeline.cached_prepass_group = Some((mesh_depth_id, prepass_ids, bg));
    }
    pipeline.ensure_half_targets(ctx.render_device(), prepass.size);
    let pipeline = &mut *pipeline;
    let exterior = pipeline.exterior.bind(
        &cache, ctx.render_device(), &pipeline.uniform,
        &pipeline.range_ground, &pipeline.world_vfx.sampler, velocity.is_some(),
    ).and_then(|id| cache.get_render_pipeline(id));
    let span = diagnostics.time_span(ctx.command_encoder(), "terrain-prepass");
    {
        let targets = pipeline.half_targets.as_ref().expect("half-res targets");
        let (_, _, group) = pipeline
            .cached_prepass_group
            .as_ref()
            .expect("cached prepass group");
        let count = if velocity.is_some() { 3 } else { 2 };
        let colours = [
                Some(RenderPassColorAttachment {
                    view: &normals.texture.default_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    },
                }), Some(RenderPassColorAttachment {
                    view: &targets.surface_id,
                    depth_slice: None, resolve_target: None,
                    ops: Operations { load: LoadOp::Clear(Default::default()), store: StoreOp::Store },
                }),
                velocity,
        ];
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("voxel depth and normals"),
                color_attachments: &colours[..count],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: depth.view(),
                    depth_ops: Some(Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(draw);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
        // Share depth and normals with the atmosphere and the real trees.
        // The hull is entirely outside play, with a separate surface flag.
        if let Some(draw) = exterior {
            pass.set_pipeline(draw);
            pass.set_bind_group(0, pipeline.exterior.group(), &[]);
            for (columns, rings) in &pipeline.exterior.draws {
                pass.draw(columns.clone(), rings.clone());
            }
        }
    }
    span.end(ctx.command_encoder());
    ctx.command_encoder().copy_texture_to_texture(
        depth.texture.as_image_copy(),
        copy.texture.texture.as_image_copy(),
        prepass.size,
    );
    let pipeline=&mut *pipeline;
    let targets = pipeline.half_targets.as_mut().expect("targets allocated above");
    targets.prepassed = Some((entity, mesh_depth_id));
    targets.shaded = None;
    pipeline.water.draw(&mut ctx, &cache, &pipeline.uniform, &pipeline.terrain, prepass.size);
}

fn encode_tile_lights(
    ctx: &mut RenderContext,
    pipeline: &mut Pipeline,
    rc: &radiance_cache::RadianceCache,
    cache: &PipelineCache,
    entity: Entity,
    depth: &TextureView,
    size: Extent3d,
) -> bool {
    let has_any_lights = pipeline.uniform.get().energy_count.x > 0.0
        || pipeline.uniform.get().pressure[0].w != 0.0
        || pipeline.regions_uniform.get().count.x > 0
        || rc.active_combat_lights > 0;
    if !has_any_lights && !pipeline.tile_lights_has_active_data {
        return true;
    }
    if pipeline.tile_lights_built_for == Some(entity) {
        return true;
    }
    let Some(tile_pipe) = cache.get_compute_pipeline(pipeline.tile_lights_build) else {
        return false;
    };
    let (Some(u_buf), Some(r_buf)) = (
        pipeline.uniform.buffer(),
        pipeline.regions_uniform.buffer(),
    ) else {
        return false;
    };
    let tiles_x = size.width.div_ceil(16);
    let tiles_y = size.height.div_ceil(16);
    // Double-table layout: [0..tile_count) preserves 24 energy_sources + pressure + gas masks
    // for untouched gas_draw/water_pass; [tile_count..2*tile_count) holds 64-bit CombatLight masks.
    let needed = (tiles_x as usize) * (tiles_y as usize) * 2;
    if needed > pipeline.tile_lights_cap {
        let next_cap = needed.next_power_of_two().max(MAX_TILE_LIGHTS);
        pipeline.tile_lights = ctx.render_device().create_buffer(&BufferDescriptor {
            label: Some("tile battle light masks"),
            size: (next_cap * 16) as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        pipeline.tile_lights_cap = next_cap;
    }
    let tex_key = [depth.id(), pipeline.water.view.id()];
    let buf_key = [
        u_buf.id(),
        pipeline.tile_lights.id(),
        pipeline.bounds_pool.id(),
        rc.combat_lights_buf.id(),
        r_buf.id(),
    ];
    if pipeline
        .cached_tile_lights_group
        .as_ref()
        .is_none_or(|(tk, bk, _)| *tk != tex_key || *bk != buf_key)
    {
        let bg = ctx.render_device().create_bind_group(
            "tile lights cull",
            &cache.get_bind_group_layout(&pipeline.tile_lights_layout),
            &BindGroupEntries::with_indices((
                (0, depth),
                (3, pipeline.uniform.binding().unwrap()),
                (4, pipeline.tile_lights.as_entire_binding()),
                (12, pipeline.bounds_pool.as_entire_binding()),
                (13, rc.combat_lights_buf.as_entire_binding()),
                (14, pipeline.regions_uniform.binding().unwrap()),
                (23, &pipeline.water.view),
            )),
        );
        pipeline.cached_tile_lights_group = Some((tex_key, buf_key, bg));
    }
    let (_, _, group) = pipeline
        .cached_tile_lights_group
        .as_ref()
        .expect("cached tile lights group");
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "tile-lights");
    {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("tile battle lights cull"),
                timestamp_writes: None,
            });
        pass.set_pipeline(tile_pipe);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(tiles_x, tiles_y, 1);
    }
    span.end(ctx.command_encoder());
    pipeline.tile_lights_has_active_data = has_any_lights;
    pipeline.tile_lights_built_for = Some(entity);
    true
}

fn step_gas_regions(
    ctx: &mut RenderContext,
    pipeline: &mut Pipeline,
    input: &GasInput,
    queue: &RenderQueue,
    cache: &PipelineCache,
) -> bool {
    if pipeline.gas_regions_stepped {
        return true;
    }
    let (
        Some(init),
        Some(step),
        Some(display_build),
        Some(bounds_build),
        Some(mask_build),
    ) = (
        cache.get_compute_pipeline(pipeline.init),
        cache.get_compute_pipeline(pipeline.step),
        cache.get_compute_pipeline(pipeline.display.build),
        cache.get_compute_pipeline(pipeline.bounds.build),
        cache.get_compute_pipeline(pipeline.mask_build),
    ) else {
        return false;
    };
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let mask_span = diagnostics.time_span(ctx.command_encoder(), "gas-mask");
    {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("gas occupancy"),
                timestamp_writes: None,
            });
        pass.set_pipeline(mask_build);
        for region in pipeline.regions.iter_mut().flatten() {
            if region.mask_dirty {
                pass.set_bind_group(0, &region.mask_group, &[]);
                pass.dispatch_workgroups(12, 12, 12);
                region.mask_dirty = false;
            }
        }
    }
    mask_span.end(ctx.command_encoder());
    let simulation_span = diagnostics.time_span(ctx.command_encoder(), "gas-simulation");
    let gas_pools = pipeline.gas_pools.clone();
    for (slot_index, (slot, source)) in pipeline
        .regions
        .iter_mut()
        .zip(&input.atmosphere.regions)
        .enumerate()
    {
        let (Some(r), Some(source)) = (slot, source) else {
            continue;
        };
        if r.state_dirty {
            let offset = gas_slice_byte_offset(slot_index);
            ctx.command_encoder()
                .clear_buffer(&gas_pools[0], offset, Some(GAS_SLICE_BYTES));
            ctx.command_encoder()
                .clear_buffer(&gas_pools[1], offset, Some(GAS_SLICE_BYTES));
            r.state_dirty = false;
            r.composite_synced = None;
        }
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("gas physics"),
                timestamp_writes: None,
            });
        let wanted = input.atmosphere.clock.saturating_sub(source.born);
        let budget = source.substep_budget(r.simulated);
        let end = wanted.min(r.simulated.saturating_add(budget));
        loop {
            for d in &r.deposits {
                if d.serial > r.applied && d.step <= r.simulated {
                    pass.set_pipeline(init);
                    pass.set_bind_group(0, &d.groups[r.read], &[]);
                    pass.dispatch_workgroups(12, 12, 12);
                    r.read = 1 - r.read;
                    r.applied = d.serial;
                }
            }
            if r.simulated >= end {
                break;
            }
            pass.set_pipeline(step);
            pass.set_bind_group(0, &r.groups[r.read], &[]);
            pass.dispatch_workgroups(12, 12, 12);
            r.read = 1 - r.read;
            r.simulated += 1;
        }
        drop(pass);
        let sync_key = (r.simulated, r.applied);
        if r.read == 1 && r.composite_synced != Some(sync_key) {
            let offset = gas_slice_byte_offset(slot_index);
            ctx.command_encoder().copy_buffer_to_buffer(
                &gas_pools[1],
                offset,
                &gas_pools[0],
                offset,
                GAS_SLICE_BYTES,
            );
            r.composite_synced = Some(sync_key);
        } else if r.read == 0 {
            r.composite_synced = Some(sync_key);
        }
        source.applied.store(r.applied, Ordering::Relaxed);
    }
    simulation_span.end(ctx.command_encoder());
    let bounds_span = diagnostics.time_span(ctx.command_encoder(), "gas-bounds");
    for r in pipeline.regions.iter_mut().flatten() {
        r.bounds.encode(
            r.simulated,
            r.applied,
            r.read,
            bounds_build,
            ctx.command_encoder(),
        );
    }
    bounds_span.end(ctx.command_encoder());
    let display_span = diagnostics.time_span(ctx.command_encoder(), "gas-display-samples");
    for r in pipeline.regions.iter_mut().flatten() {
        if let Some(display) = &mut r.display {
            display.encode(
                r.uniform.get(),
                r.simulated,
                r.applied,
                r.read,
                display_build,
                ctx.command_encoder(),
            );
        }
    }
    display_span.end(ctx.command_encoder());
    // Sort active regions far-to-near on the stack without per-frame heap allocation.
    let camera = pipeline.uniform.get().camera.truncate();
    let mut order = [(0usize, 0.0f32); REGIONS];
    let mut order_len = 0usize;
    for (i, r) in input.atmosphere.regions.iter().enumerate() {
        if let Some(r) = r.as_ref().filter(|_| pipeline.regions[i].is_some()) {
            let centre = r.params.origin.truncate()
                + Vec3::splat(GAS_N as f32 * r.params.origin.w * 0.5);
            order[order_len] = (i, centre.distance_squared(camera));
            order_len += 1;
        }
    }
    order[..order_len].sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut draw_regions = GpuRegionsUniform::default();
    draw_regions.count.x = order_len.min(REGIONS) as u32;
    for (out_idx, &(slot, _)) in order[..order_len.min(REGIONS)].iter().enumerate() {
        let r = pipeline.regions[slot].as_ref().unwrap();
        let p = r.uniform.get();
        draw_regions.regions[out_idx] = GpuRegionDraw {
            origin: p.origin,
            source: p.source,
            weapon: p.weapon,
            charge: p.charge,
            control: p.control,
            offsets: UVec4::new(
                gas_slice_cell_offset(slot),
                display_slice_cell_offset(slot),
                bounds_slice_u32_offset(slot),
                r.display.as_ref().map_or(0, display::Display::side),
            ),
        };
    }
    pipeline.regions_uniform.set(draw_regions);
    pipeline
        .regions_uniform
        .write_buffer(ctx.render_device(), queue);
    pipeline.gas_regions_stepped = true;
    true
}

#[allow(clippy::too_many_arguments)]
fn draw_gas(
    fallback: Res<FallbackImage>,
    view: ViewQuery<
        (
            Entity,
            &ExtractedCamera,
            Option<&ExtractedAtmosphere>,
            Option<&AtmosphereTextures>,
            Option<&RenderEnvironmentMap>,
            &ViewTarget,
            &ViewPrepassTextures,
            &DrawId,
            &ViewLightsUniformOffset,
            Option<&mut hiz::ViewPrelightAo>,
        ),
        With<GasCamera>,
    >,
    mut pipeline: ResMut<Pipeline>,
    rc: Res<radiance_cache::RadianceCache>,
    hiz: Res<hiz::HizPipeline>,
    input: Res<GasInput>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    lights: Res<LightMeta>,
    mut ctx: RenderContext,
) {
    let (entity, camera, atmosphere, luts, environment, target, prepass, id, offset, mut view_hiz) =
        view.into_inner();
    if !pipeline.bricks.is_ready() || !pipeline.distant_mip.is_ready() {
        return;
    }
    let (
        Some(_draw),
        Some(plume_half_build),
        Some(surf_half_build),
        Some(depth),
        Some(normals),
    ) = (
        cache.get_render_pipeline(id.gas),
        cache.get_compute_pipeline(pipeline.plume_half_build),
        cache.get_compute_pipeline(pipeline.surf_half_build),
        prepass.depth_view(),
        prepass.normal_view(),
    )
    else {
        return;
    };
    if !input.ready.load(Ordering::Relaxed) {
        pipeline.ready_frames = if cache.waiting_pipelines().next().is_none() {
            pipeline.ready_frames + 1
        } else {
            0
        };
        if pipeline.ready_frames >= 12 {
            input.ready.store(true, Ordering::Relaxed);
        }
    }
    if !step_gas_regions(&mut ctx, &mut pipeline, &input, &queue, &cache) {
        return;
    }
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    pipeline.ensure_half_targets(ctx.render_device(), prepass.size);
    if !encode_tile_lights(&mut ctx, &mut pipeline, &rc, &cache, entity, depth, prepass.size) {
        return;
    }
    let Some(lights_buf) = lights.view_gpu_lights.buffer() else {
        return;
    };
    let sky = WorldSky::from_view(camera.exposure, atmosphere.filter(|_| luts.is_some()), environment)
        .with_cloud_pivot(pipeline.uniform.get());
    if pipeline.terrain_sky.buffer().is_none() || pipeline.terrain_sky.get() != &sky {
        pipeline.terrain_sky.set(sky);
        pipeline.terrain_sky.write_buffer(ctx.render_device(), &queue);
    }
    let Some(sky_buf) = pipeline.terrain_sky.buffer().cloned() else {
        return;
    };
    let transmission = luts.map_or(&fallback.d2.texture_view, |v| &v.transmittance_lut.default_view);
    let irradiance = environment.map_or(&fallback.cube.texture_view, |v| &v.diffuse_map.texture_view);
    let region_count = pipeline.regions_uniform.get().count.x;
    if region_count > 0
        && pipeline.uniform.get().section.truncate().length_squared() <= 0.5
    {
        let u_id = pipeline.uniform.buffer().expect("gas uniform").id();
        let r_id = pipeline.regions_uniform.buffer().expect("regions uniform").id();
        let half_dims = pipeline.half_targets.as_ref().expect("half-res targets").half_dims;
        {
            let half_targets = pipeline.half_targets.as_ref().expect("half-res targets");
            let surf_tex = [
                half_targets.surface_id.id(),
                depth.id(),
                normals.id(),
                half_targets.surf_half_view.id(),
            ];
            let surf_buf = [
                u_id,
                pipeline.gas_pools[0].id(),
                pipeline.terrain.id(),
                pipeline.bricks.buffer.id(),
                pipeline.bounds_pool.id(),
                r_id,
            ];
            if pipeline
                .cached_surf_half_group
                .as_ref()
                .is_none_or(|(tk, bk, _)| *tk != surf_tex || *bk != surf_buf)
            {
                let bg = ctx.render_device().create_bind_group(
                    "gas surface shadow half-res",
                    &cache.get_bind_group_layout(&pipeline.surf_half_layout),
                    &BindGroupEntries::with_indices((
                        (21, &half_targets.surface_id),
                        (2, depth),
                        (3, pipeline.uniform.binding().unwrap()),
                        (4, pipeline.gas_pools[0].as_entire_binding()),
                        (5, pipeline.terrain.as_entire_binding()),
                        (6, normals),
                        (7, pipeline.bricks.buffer.as_entire_binding()),
                        (12, pipeline.bounds_pool.as_entire_binding()),
                        (14, pipeline.regions_uniform.binding().unwrap()),
                        (19, &half_targets.surf_half_view),
                    )),
                );
                pipeline.cached_surf_half_group = Some((surf_tex, surf_buf, bg));
            }
        }
        let (_, _, surf_group) = pipeline
            .cached_surf_half_group
            .as_ref()
            .expect("cached surf half group");
        let surf_span = diagnostics.time_span(ctx.command_encoder(), "gas-surf-half");
        {
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("gas surface shadow half-res"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(surf_half_build);
            pass.set_bind_group(0, surf_group, &[]);
            pass.dispatch_workgroups(half_dims.x.div_ceil(8), half_dims.y.div_ceil(8), 1);
        }
        surf_span.end(ctx.command_encoder());
        {
            let half_targets = pipeline.half_targets.as_ref().expect("half-res targets");
            let plume_tex = [
                depth.id(),
                half_targets.plume_half_view.id(),
                pipeline.water.view.id(),
                transmission.id(),
                irradiance.id(),
                pipeline.clouds.0.id(),
            ];
            let plume_buf = [
                u_id,
                pipeline.gas_pools[0].id(),
                pipeline.terrain.id(),
                pipeline.bricks.buffer.id(),
                pipeline.display_pool.id(),
                lights_buf.id(),
                pipeline.bounds_pool.id(),
                r_id,
                sky_buf.id(),
            ];
            if pipeline
                .cached_plume_half_group
                .as_ref()
                .is_none_or(|(tk, bk, _)| *tk != plume_tex || *bk != plume_buf)
            {
                let bg = ctx.render_device().create_bind_group(
                    "gas plume half-res",
                    &cache.get_bind_group_layout(&pipeline.plume_half_layout),
                    &[
                        bg_entry(2, depth),
                        bg_entry(3, pipeline.uniform.binding().unwrap()),
                        bg_entry(4, pipeline.gas_pools[0].as_entire_binding()),
                        bg_entry(5, pipeline.terrain.as_entire_binding()),
                        bg_entry(7, pipeline.bricks.buffer.as_entire_binding()),
                        bg_entry(8, pipeline.display_pool.as_entire_binding()),
                        bg_entry(11, lights.view_gpu_lights.binding().unwrap()),
                        bg_entry(12, pipeline.bounds_pool.as_entire_binding()),
                        bg_entry(14, pipeline.regions_uniform.binding().unwrap()),
                        bg_entry(17, &half_targets.plume_half_view),
                        bg_entry(23, &pipeline.water.view),
                        bg_entry(31, &pipeline.world_vfx.curl_worley_3d_view),
                        bg_entry(32, &pipeline.world_vfx.sampler),
                        bg_entry(35, transmission),
                        bg_entry(36, irradiance),
                        bg_entry(37, &pipeline.sky_filter),
                        bg_entry(38, pipeline.terrain_sky.binding().unwrap()),
                        bg_entry(40, &pipeline.clouds.0),
                    ],
                );
                pipeline.cached_plume_half_group = Some((plume_tex, plume_buf, bg));
            }
        }
        let (_, _, plume_group) = pipeline
            .cached_plume_half_group
            .as_ref()
            .expect("cached plume half group");
        let plume_span = diagnostics.time_span(ctx.command_encoder(), "gas-plume-half");
        {
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("gas plume half-res"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(plume_half_build);
            pass.set_bind_group(0, plume_group, &[offset.offset]);
            pass.dispatch_workgroups(
                half_dims.x.div_ceil(8),
                half_dims.y.div_ceil(8),
                region_count,
            );
        }
        plume_span.end(ctx.command_encoder());
    }
    // Projectile/refraction effects and all plumes follow the completed opaque,
    // sky, water, and transparent passes in a single postprocess write.
    composite(
        &mut ctx,
        &mut pipeline,
        &hiz,
        view_hiz.as_deref_mut(),
        &cache,
        target,
        prepass,
        id,
        offset,
        &lights,
        transmission,
        irradiance,
    );
}

/// Write opaque terrain before PBR and sky, with the normal attachment clear
/// semantics. A post_process_write between opaque and transparent passes races
/// the atmosphere's in-place pass, causing black sky and intermittent unit haze.
#[allow(clippy::too_many_arguments)]
fn shade_terrain(
    fallback: Res<FallbackImage>,
    pbr: Res<terrain_pbr::TerrainPbrGpu>,
    view: ViewQuery<
        (
            Entity,
            &ExtractedCamera,
            Option<&ExtractedAtmosphere>,
            Option<&AtmosphereTextures>,
            Option<&RenderEnvironmentMap>,
            &ViewTarget,
            &ViewPrepassTextures,
            &DrawId,
            &ViewShadowBindings,
            &ViewLightsUniformOffset,
        ),
        With<GasCamera>,
    >,
    mut pipeline: ResMut<Pipeline>,
    mut rc: ResMut<radiance_cache::RadianceCache>,
    input: Res<GasInput>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    lights: Res<LightMeta>,
    samplers: Res<ShadowSamplers>,
    mut ctx: RenderContext,
) {
    let (entity, camera, atmosphere, luts, environment, target, prepass, id, shadows, offset) =
        view.into_inner();
    if !pipeline.bricks.is_ready() || !pipeline.distant_mip.is_ready() {
        return;
    }
    let (Some(draw), Some(gi_build), Some(depth), Some(normals)) = (
        cache.get_render_pipeline(id.terrain),
        cache.get_compute_pipeline(pipeline.gi_build),
        prepass.depth_view(),
        prepass.normal_view(),
    ) else {
        return;
    };
    pipeline.ensure_half_targets(ctx.render_device(), prepass.size);
    let _ = step_gas_regions(&mut ctx, &mut pipeline, &input, &queue, &cache);
    if !encode_tile_lights(&mut ctx, &mut pipeline, &rc, &cache, entity, depth, prepass.size) {
        return;
    }
    radiance_cache::encode_update(
        &mut ctx,
        &mut rc,
        &mut pipeline,
        &cache,
        &queue,
        &fallback,
        &lights,
        offset,
        camera,
        atmosphere,
        luts,
        environment,
    );
    let u_id = pipeline.uniform.buffer().expect("gas uniform").id();
    let rc_buf_id = rc
        .params_uniform
        .buffer()
        .expect("radiance cache params uniform")
        .id();
    let gi_dims = pipeline.half_targets.as_ref().expect("half-res targets").gi_dims;
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    if pipeline.uniform.get().look.y as u32 == 0 {
        {
            let half_targets = pipeline.half_targets.as_ref().expect("half-res targets");
            let gi_tex = [
                half_targets.surface_id.id(),
                depth.id(),
                normals.id(),
                half_targets.gi.sky.id(),
                half_targets.gi.bounce.id(),
                rc.l0_curr_view.id(),
                rc.l1_curr_view.id(),
            ];
            let gi_buf = [
                u_id,
                pipeline.terrain.id(),
                pipeline.bricks.buffer.id(),
                rc_buf_id,
            ];
            if pipeline
                .cached_gi_group
                .as_ref()
                .is_none_or(|(tk, bk, _)| *tk != gi_tex || *bk != gi_buf)
            {
                let bg = ctx.render_device().create_bind_group(
                    "voxel gi half-res",
                    &cache.get_bind_group_layout(&pipeline.gi_layout),
                    &BindGroupEntries::with_indices((
                        (21, &half_targets.surface_id),
                        (2, depth),
                        (3, pipeline.uniform.binding().unwrap()),
                        (5, pipeline.terrain.as_entire_binding()),
                        (6, normals),
                        (7, pipeline.bricks.buffer.as_entire_binding()),
                        (15, &half_targets.gi.sky),
                        (16, &half_targets.gi.bounce),
                        (42, &rc.l0_curr_view),
                        (43, &rc.l1_curr_view),
                        (44, &rc.toroidal_sampler),
                        (47, rc.params_uniform.binding().unwrap()),
                    )),
                );
                pipeline.cached_gi_group = Some((gi_tex, gi_buf, bg));
            }
        }
        let (_, _, gi_group) = pipeline
            .cached_gi_group
            .as_ref()
            .expect("cached gi group");
        let gi_span = diagnostics.time_span(ctx.command_encoder(), "voxel-gi");
        {
            let mut pass = ctx
                .command_encoder()
                .begin_compute_pass(&ComputePassDescriptor {
                    label: Some("voxel gi half-res"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(gi_build);
            pass.set_bind_group(0, gi_group, &[]);
            pass.dispatch_workgroups(gi_dims.x.div_ceil(8), gi_dims.y.div_ceil(8), 1);
        }
        gi_span.end(ctx.command_encoder());
    }
    let Some(lights_buf) = lights.view_gpu_lights.buffer() else {
        return;
    };
    {
        let sky = WorldSky::from_view(camera.exposure, atmosphere.filter(|_| luts.is_some()), environment)
        .with_cloud_pivot(pipeline.uniform.get());
        if pipeline.terrain_sky.buffer().is_none() || pipeline.terrain_sky.get() != &sky {
            pipeline.terrain_sky.set(sky);
            pipeline.terrain_sky.write_buffer(ctx.render_device(), &queue);
        }
        let transmission = luts.map_or(&fallback.d2.texture_view, |v| &v.transmittance_lut.default_view);
        let irradiance = environment.map_or(&fallback.cube.texture_view, |v| &v.diffuse_map.texture_view);
        let radiance = environment.map_or(&fallback.cube.texture_view, |v| &v.specular_map.texture_view);
        path_lighting::encode(
            &mut ctx, &mut pipeline, &rc, &input, &cache, &queue, &lights, offset, entity,
            depth, normals, transmission, irradiance, radiance, &pbr,
        );
        let half_targets = pipeline.half_targets.as_ref().expect("half-res targets");
        let col_tex = [
            pbr.albedo_h_view.id(),
            pbr.normal_view.id(),
            pbr.rough_ao_view.id(),
            pbr.macro_tread_view.id(),
            transmission.id(),
            irradiance.id(),
            pipeline.range_ground.id(),
            pipeline.plant_cover.view.id(),
            pipeline.water.view.id(),
            half_targets.surface_id.id(),
            depth.id(),
            normals.id(),
            shadows.directional_light_depth_texture_view.id(),
            half_targets.lighting().id(),
            radiance.id(),
        ];
        let col_smp = [samplers.directional_light_comparison_sampler.id(), pbr.sampler.id()];
        let col_buf = [
            pipeline.terrain_sky.buffer().expect("uploaded sky").id(),
            u_id,
            pipeline.terrain.id(),
            pipeline.bricks.buffer.id(),
            lights_buf.id(),
            pipeline.metric.id(),
            pipeline.tile_lights.id(),
            pipeline.distant_mip.buffer.id(),
        ];
        if pipeline
            .cached_colour_group
            .as_ref()
            .is_none_or(|(tk, sk, bk, _)| *tk != col_tex || *sk != col_smp || *bk != col_buf)
        {
            let bg = ctx.render_device().create_bind_group(
                "terrain colour",
                &cache.get_bind_group_layout(&pipeline.colour_layout),
                &[
                    bg_entry(23, &pipeline.water.view),
                    bg_entry(21, &half_targets.surface_id),
                    bg_entry(2, depth),
                    bg_entry(3, pipeline.uniform.binding().unwrap()),
                    bg_entry(5, pipeline.terrain.as_entire_binding()),
                    bg_entry(6, normals),
                    bg_entry(7, pipeline.bricks.buffer.as_entire_binding()),
                    bg_entry(9, &shadows.directional_light_depth_texture_view),
                    bg_entry(10, &samplers.directional_light_comparison_sampler),
                    bg_entry(11, lights.view_gpu_lights.binding().unwrap()),
                    bg_entry(13, pipeline.metric.as_entire_binding()),
                    bg_entry(15, half_targets.lighting()),
                    bg_entry(18, pipeline.tile_lights.as_entire_binding()),
                    bg_entry(20, pipeline.ground_detail_buf.as_entire_binding()),
                    bg_entry(24, &pbr.albedo_h_view),
                    bg_entry(25, &pbr.normal_view),
                    bg_entry(26, &pbr.rough_ao_view),
                    bg_entry(27, &pbr.macro_tread_view),
                    bg_entry(28, &pbr.sampler),
                    bg_entry(34, &pipeline.range_ground),
                    bg_entry(35, transmission),
                    bg_entry(36, irradiance),
                    bg_entry(37, &pipeline.sky_filter),
                    bg_entry(38, pipeline.terrain_sky.binding().unwrap()),
                    bg_entry(39, &pipeline.plant_cover.view),
                    bg_entry(40, &pipeline.clouds.0),
                    bg_entry(50, radiance),
                    bg_entry(41, pipeline.distant_mip.buffer.as_entire_binding()),
                ],
            );
            pipeline.cached_colour_group = Some((col_tex, col_smp, col_buf, bg));
        }
    }
    let (_, _, _, group) = pipeline
        .cached_colour_group
        .as_ref()
        .expect("cached terrain colour group");
    let span = diagnostics.time_span(ctx.command_encoder(), "terrain-colour");
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("voxel terrain colour"),
            color_attachments: &[
                Some(target.get_color_attachment()),
                Some(RenderPassColorAttachment {
                    view: &pipeline.half_targets.as_ref().unwrap().film_gain,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations { load: LoadOp::Clear(Default::default()), store: StoreOp::Store },
                }),
            ],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(draw);
    pass.set_bind_group(0, group, &[offset.offset]);
    pass.draw(0..3, 0..1);
    drop(pass);
    span.end(ctx.command_encoder());
    pipeline.half_targets.as_mut().unwrap().shaded = Some((entity, depth.id()));
}
/// Resolve simulated optical water after `main_opaque_pass_3d` and `Contact`
/// and strictly before `render_sky` and `main_transparent_pass_3d`. Snapshotting
/// `main_texture` into `ViewTarget::main_texture_other` (reusing Bevy's ping-pong
/// HDR buffer without calling `post_process_write`, saving ~63.3 MiB VRAM at 4K)
/// and writing wet fragments + `@builtin(frag_depth)` `water_d` into
/// `ViewDepthTexture` (`discard` on dry pixels) keeps dry pixels intact,
/// lets `render_sky` fog the water surface rather than the submerged bed, and
/// lets air-space shields/particles depth-test and draw cleanly over water.
#[allow(clippy::too_many_arguments)]
fn draw_water(
    fallback: Res<FallbackImage>,
    view: ViewQuery<
        (
            Entity,
            &ExtractedCamera,
            Option<&ExtractedAtmosphere>,
            Option<&AtmosphereTextures>,
            Option<&RenderEnvironmentMap>,
            &ViewTarget,
            &ViewDepthTexture,
            &ViewPrepassTextures,
            &DrawId,
            &ViewShadowBindings,
            &ViewLightsUniformOffset,
            Option<&hiz::ViewPrelightAo>,
        ),
        With<GasCamera>,
    >,
    mut pipeline: ResMut<Pipeline>,
    rc: Res<radiance_cache::RadianceCache>,
    mut hiz: ResMut<hiz::HizPipeline>,
    input: Res<GasInput>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    lights: Res<LightMeta>,
    samplers: Res<ShadowSamplers>,
    mut ctx: RenderContext,
) {
    if !pipeline.water.encoded
        || pipeline.uniform.get().world_quality.w <= 0.5
        || (pipeline.uniform.get().look.y as u32) != 0
        || !input.water_regions.values().any(|v| !v.is_empty())
    {
        return;
    }
    let (
        entity,
        camera,
        atmosphere,
        luts,
        environment,
        target,
        view_depth,
        prepass,
        id,
        shadows,
        offset,
        view_hiz,
    ) = view.into_inner();
    if !pipeline.bricks.is_ready() || !pipeline.distant_mip.is_ready() {
        return;
    }
    let (Some(draw), Some(depth), Some(normals)) = (
        cache.get_render_pipeline(id.water),
        prepass.depth_view(),
        prepass.normal_view(),
    ) else {
        return;
    };
    let targets = pipeline.ensure_half_targets(ctx.render_device(), prepass.size);
    if targets.prepassed != Some((entity, depth.id())) {
        return;
    }
    if !encode_tile_lights(&mut ctx, &mut pipeline, &rc, &cache, entity, depth, prepass.size) {
        return;
    }
    let (Some(u_buf), Some(lights_buf)) = (
        pipeline.uniform.buffer().cloned(),
        lights.view_gpu_lights.buffer(),
    ) else {
        return;
    };
    let sky = WorldSky::from_view(
        camera.exposure,
        atmosphere.filter(|_| luts.is_some()),
        environment,
    )
    .with_cloud_pivot(pipeline.uniform.get());
    if pipeline.terrain_sky.buffer().is_none() || pipeline.terrain_sky.get() != &sky {
        pipeline.terrain_sky.set(sky);
        pipeline.terrain_sky.write_buffer(ctx.render_device(), &queue);
    }
    let Some(sky_buf) = pipeline.terrain_sky.buffer().cloned() else {
        return;
    };
    hiz::ensure_water_norm_foam(&mut ctx, &cache, &mut hiz, &pipeline);
    let (Some(ssr_buf), Some(ssr_binding)) = (
        hiz.water_ssr_uniforms.buffer().cloned(),
        hiz.water_ssr_uniforms.binding(),
    ) else {
        return;
    };
    let ssr_offset = view_hiz.map_or(0, |vh| vh.ssr_uniform_offset);
    if !target
        .main_texture_other()
        .usage()
        .contains(TextureUsages::COPY_DST)
        || !target
            .main_texture()
            .usage()
            .contains(TextureUsages::COPY_SRC)
    {
        return;
    }
    let copy_size = target.main_texture().size();
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "water-optics");
    ctx.command_encoder().copy_texture_to_texture(
        target.main_texture().as_image_copy(),
        target.main_texture_other().as_image_copy(),
        copy_size,
    );
    let scene_copy_view = target.main_texture_other_view();
    let hiz_view = view_hiz
        .filter(|vh| vh.hiz_valid)
        .map_or(&fallback.d2.texture_view, |vh| &vh.hiz_view);
    let prev_hdr_view = view_hiz
        .filter(|vh| vh.prev_hdr_valid)
        .map_or(&fallback.d2.texture_view, |vh| &vh.prev_hdr_view);
    let transmission = luts.map_or(&fallback.d2.texture_view, |v| &v.transmittance_lut.default_view);
    let irradiance = environment.map_or(&fallback.cube.texture_view, |v| &v.diffuse_map.texture_view);
    let radiance = environment.map_or(&fallback.cube.texture_view, |v| &v.specular_map.texture_view);
    {
        let half_targets = pipeline.half_targets.as_ref().expect("half-res targets");
        // The colour pipeline can still be compiling while the water
        // pipeline is ready. In that case the bed material is current,
        // but the film layer may belong to a different camera.
        let bed = if half_targets.shaded == Some((entity, depth.id())) {
            &half_targets.water_bed
        } else {
            &half_targets.bare_bed
        };
        let water_tex = [
            scene_copy_view.id(),
            depth.id(),
            normals.id(),
            shadows.directional_light_depth_texture_view.id(),
            half_targets.lighting().id(),
            radiance.id(),
            hiz_view.id(),
            bed.id(),
            pipeline.water.view.id(),
            hiz.water_norm_foam_view.id(),
            prev_hdr_view.id(),
            pipeline.range_sky.id(),
            pipeline.range_ground.id(),
            transmission.id(),
            irradiance.id(),
            pipeline.clouds.0.id(),
        ];
        let water_smp = samplers.directional_light_comparison_sampler.id();
        let water_buf = [
            sky_buf.id(),
            u_buf.id(),
            pipeline.terrain.id(),
            pipeline.bricks.buffer.id(),
            lights_buf.id(),
            ssr_buf.id(),
            pipeline.regions_uniform.buffer().expect("regions uniform").id(),
            pipeline.tile_lights.id(),
            pipeline.ground_detail_buf.id(),
        ];
        if pipeline
            .cached_water_group
            .as_ref()
            .is_none_or(|(tk, sk, bk, _)| *tk != water_tex || *sk != water_smp || *bk != water_buf)
        {
            let bg = ctx.render_device().create_bind_group(
                "water optical pass",
                &cache.get_bind_group_layout(&pipeline.water_layout),
                &[
                    bg_entry(0, scene_copy_view),
                    bg_entry(2, depth),
                    bg_entry(3, pipeline.uniform.binding().unwrap()),
                    bg_entry(5, pipeline.terrain.as_entire_binding()),
                    bg_entry(6, normals),
                    bg_entry(7, pipeline.bricks.buffer.as_entire_binding()),
                    bg_entry(9, &shadows.directional_light_depth_texture_view),
                    bg_entry(10, &samplers.directional_light_comparison_sampler),
                    bg_entry(11, lights.view_gpu_lights.binding().unwrap()),
                    bg_entry(12, ssr_binding),
                    bg_entry(14, pipeline.regions_uniform.binding().unwrap()),
                    bg_entry(15, half_targets.lighting()),
                    bg_entry(17, hiz_view),
                    bg_entry(18, pipeline.tile_lights.as_entire_binding()),
                    bg_entry(20, pipeline.ground_detail_buf.as_entire_binding()),
                    bg_entry(23, &pipeline.water.view),
                    bg_entry(29, &hiz.water_norm_foam_view),
                    bg_entry(30, prev_hdr_view),
                    bg_entry(32, &pipeline.world_vfx.sampler),
                    bg_entry(33, &pipeline.range_sky),
                    bg_entry(34, &pipeline.range_ground),
                    bg_entry(35, transmission),
                    bg_entry(36, irradiance),
                    bg_entry(37, &pipeline.sky_filter),
                    bg_entry(38, pipeline.terrain_sky.binding().unwrap()),
                    bg_entry(40, &pipeline.clouds.0),
                    bg_entry(50, radiance),
                    bg_entry(46, bed),
                ],
            );
            pipeline.cached_water_group = Some((water_tex, water_smp, water_buf, bg));
        }
    }
    let (_, _, _, group) = pipeline
        .cached_water_group
        .as_ref()
        .expect("cached water group");
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("water optical pass"),
            color_attachments: &[Some(target.get_color_attachment())],
            depth_stencil_attachment: Some(view_depth.get_attachment(StoreOp::Store)),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    // A cold ray pipeline or an empty scene always resolves through
    // the stock water shader, even on a ray-query capable adapter.
    if let Some((rays, objects)) = id.ray_water
        .and_then(|v| cache.get_render_pipeline(v))
        .and_then(|p| pipeline.ray_water.as_ref()?.binding().map(|group| (p, group)))
    {
        pass.set_pipeline(rays);
        pass.set_bind_group(1, objects, &[]);
    } else {
        pass.set_pipeline(draw);
    }
    pass.set_bind_group(0, group, &[offset.offset, ssr_offset]);
    pass.draw(0..3, 0..1);
    drop(pass);
    span.end(ctx.command_encoder());
    // Depth and colour were both encoded for this extracted publication.
    // Later screenshots are ordered by the same queue. No CPU/GPU fence.
    if let WaterPublication::Optical(receipt) = &input.water_publication {
        // A temporary fallback keeps interactive frames moving, but
        // must not release the first still while the requested variant builds
        // or while visible reflector meshes are still loading.
        if !water_rays::pipeline_pending(&cache, id.ray_water)
            && !(id.ray_water.is_some() && input.water_objects_pending)
        {
            receipt.store(true, Ordering::Release);
        }
    }
}

/// Orthographic rays are parallel. Their intersection with the horizontal
/// datum is affine, so four corners bound the whole footprint at any roll.
/// The surveyed exterior spans [-2, 3] times the playable width per axis.
/// Skip the full-screen scene copy when no ray could leave that rectangle.
fn needs_survey_horizon(u: &GasParams) -> bool {
    if u.world_quality.z <= 1.5
        || u.section.truncate().length_squared() > 0.5
        || u.look.y != 0.0
        || u.survey_grid.x <= 0.0
        || u.survey_grid.y <= 0.0
        || u.terrain_wrap.w <= 0.0
    {
        return false;
    }
    let from_clip = u.world_from_clip;
    let back = from_clip.z_axis.truncate();
    if back.y <= 0.0 {
        return false;
    }
    let datum = u.terrain_wrap.w - 1.0;
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            let origin = from_clip.project_point3(Vec3::new(x, y, 1.0));
            let hit = origin + back * ((datum - origin.y) / back.y);
            let east = hit.x * u.survey_grid.x;
            let north = hit.z * u.survey_grid.y;
            // Expand by a small guard for jitter and arithmetic at the edge.
            if !(-1.999..=2.999).contains(&east) || !(-1.999..=2.999).contains(&north) {
                return true;
            }
        }
    }
    false
}

/// Compose `range_sky` and the `pilot_ground` horizon plain after `render_sky`
/// and strictly before `main_transmissive_pass_3d` / `main_transparent_pass_3d`
/// so `Transparent3d` meshes, shields and particles against the sky or horizon
/// are never overwritten by `GasSystems::Composite`. Skip diagnostic modes
/// and orthographic views fully contained within the terrain survey.
#[allow(clippy::too_many_arguments)]
fn draw_sky_background(
    fallback: Res<FallbackImage>,
    view: ViewQuery<
        (
            &ExtractedCamera,
            Option<&ExtractedAtmosphere>,
            Option<&AtmosphereTextures>,
            Option<&RenderEnvironmentMap>,
            &ViewTarget,
            &ViewPrepassTextures,
            &DrawId,
            &ViewLightsUniformOffset,
        ),
        With<GasCamera>,
    >,
    mut pipeline: ResMut<Pipeline>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    lights: Res<LightMeta>,
    mut ctx: RenderContext,
) {
    let u = pipeline.uniform.get();
    if (u.look.y as u32) != 0 {
        return;
    }
    let proj_w = Vec3::new(
        u.clip_from_world.x_axis.w,
        u.clip_from_world.y_axis.w,
        u.clip_from_world.z_axis.w,
    );
    let ortho = proj_w.length_squared() < 0.25;
    if ortho && !needs_survey_horizon(u) {
        return;
    }
    let has_range_sky = u.world_quality.z > 1.5 && u.key_rgb.x > u.key_rgb.z;
    let has_pilot_ground = u.terrain_wrap.w > 0.0
        && u.camera.y > u.terrain_wrap.w - 1.0
        && u.section.truncate().length_squared() <= 0.5;
    if !ortho && !has_range_sky && !has_pilot_ground {
        return;
    }
    let (camera, atmosphere, luts, environment, target, prepass, id, offset) = view.into_inner();
    if !pipeline.bricks.is_ready() || !pipeline.distant_mip.is_ready() {
        return;
    }
    let (Some(draw), Some(depth), Some(normals)) = (
        cache.get_render_pipeline(id.sky_bg),
        prepass.depth_view(),
        prepass.normal_view(),
    ) else {
        return;
    };
    pipeline.ensure_half_targets(ctx.render_device(), prepass.size);
    let (Some(u_buf), Some(lights_buf)) = (
        pipeline.uniform.buffer().cloned(),
        lights.view_gpu_lights.buffer(),
    ) else {
        return;
    };
    let sky = WorldSky::from_view(
        camera.exposure,
        atmosphere.filter(|_| luts.is_some()),
        environment,
    )
    .with_cloud_pivot(pipeline.uniform.get());
    if pipeline.terrain_sky.buffer().is_none() || pipeline.terrain_sky.get() != &sky {
        pipeline.terrain_sky.set(sky);
        pipeline.terrain_sky.write_buffer(ctx.render_device(), &queue);
    }
    let Some(sky_buf) = pipeline.terrain_sky.buffer().cloned() else {
        return;
    };
    if !target
        .main_texture_other()
        .usage()
        .contains(TextureUsages::COPY_DST)
        || !target
            .main_texture()
            .usage()
            .contains(TextureUsages::COPY_SRC)
    {
        return;
    }
    let copy_size = target.main_texture().size();
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "sky-background");
    ctx.command_encoder().copy_texture_to_texture(
        target.main_texture().as_image_copy(),
        target.main_texture_other().as_image_copy(),
        copy_size,
    );
    let scene_copy_view = target.main_texture_other_view();
    let transmission = luts.map_or(&fallback.d2.texture_view, |v| &v.transmittance_lut.default_view);
    let irradiance = environment.map_or(&fallback.cube.texture_view, |v| &v.diffuse_map.texture_view);
    let radiance = environment.map_or(&fallback.cube.texture_view, |v| &v.specular_map.texture_view);
    {
        let half_targets = pipeline.half_targets.as_ref().expect("half-res targets");
        let sky_tex = [
            scene_copy_view.id(),
            depth.id(),
            normals.id(),
            half_targets.surface_id.id(),
            pipeline.water.view.id(),
            pipeline.range_sky.id(),
            transmission.id(),
            irradiance.id(),
            radiance.id(),
            pipeline.clouds.0.id(),
        ];
        let sky_bufs = [u_buf.id(), lights_buf.id(), sky_buf.id()];
        if pipeline
            .cached_sky_bg_group
            .as_ref()
            .is_none_or(|(tk, bk, _)| *tk != sky_tex || *bk != sky_bufs)
        {
            let bg = ctx.render_device().create_bind_group(
                "sky and horizon background",
                &cache.get_bind_group_layout(&pipeline.sky_bg_layout),
                &[
                    bg_entry(0, scene_copy_view),
                    bg_entry(2, depth),
                    bg_entry(3, pipeline.uniform.binding().unwrap()),
                    bg_entry(6, normals),
                    bg_entry(11, lights.view_gpu_lights.binding().unwrap()),
                    bg_entry(21, &half_targets.surface_id),
                    bg_entry(23, &pipeline.water.view),
                    bg_entry(32, &pipeline.world_vfx.sampler),
                    bg_entry(33, &pipeline.range_sky),
                    bg_entry(35, transmission),
                    bg_entry(36, irradiance),
                    bg_entry(37, &pipeline.sky_filter),
                    bg_entry(38, pipeline.terrain_sky.binding().unwrap()),
                    bg_entry(40, &pipeline.clouds.0),
                    bg_entry(50, radiance),
                ],
            );
            pipeline.cached_sky_bg_group = Some((sky_tex, sky_bufs, bg));
        }
    }
    let (_, _, group) = pipeline
        .cached_sky_bg_group
        .as_ref()
        .expect("cached sky background group");
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("sky and horizon background"),
            color_attachments: &[Some(target.get_color_attachment())],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(draw);
    pass.set_bind_group(0, group, &[offset.offset]);
    pass.draw(0..3, 0..1);
    drop(pass);
    span.end(ctx.command_encoder());
}

#[allow(clippy::too_many_arguments)]
fn composite(
    ctx: &mut RenderContext,
    pipeline: &mut Pipeline,
    hiz: &hiz::HizPipeline,
    view_hiz: Option<&mut hiz::ViewPrelightAo>,
    cache: &PipelineCache,
    target: &ViewTarget,
    prepass: &ViewPrepassTextures,
    id: &DrawId,
    offset: &ViewLightsUniformOffset,
    lights: &LightMeta,
    transmission: &TextureView,
    irradiance: &TextureView,
) {
    let (Some(draw), Some(depth), Some(normals)) = (
        cache.get_render_pipeline(id.gas),
        prepass.depth_view(),
        prepass.normal_view(),
    ) else {
        return;
    };
    let (Some(u_buf), Some(r_buf), Some(lights_buf), Some(sky_buf)) = (
        pipeline.uniform.buffer(),
        pipeline.regions_uniform.buffer(),
        lights.view_gpu_lights.buffer(),
        pipeline.terrain_sky.buffer(),
    ) else {
        return;
    };
    if pipeline.half_targets.is_none() {
        return;
    }
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "gas-composite");
    let post = target.post_process_write();
    let slot_idx = {
        let half_targets = pipeline.half_targets.as_ref().expect("half-res targets");
        let comp_tex = [
            transmission.id(),
            irradiance.id(),
            pipeline.water.view.id(),
            half_targets.surface_id.id(),
            post.source.id(),
            depth.id(),
            normals.id(),
            half_targets.lighting().id(),
            half_targets.plume_half_view.id(),
            half_targets.surf_half_view.id(),
        ];
        let comp_buf = [
            sky_buf.id(),
            u_buf.id(),
            pipeline.gas_pools[0].id(),
            pipeline.terrain.id(),
            pipeline.bricks.buffer.id(),
            pipeline.display_pool.id(),
            lights_buf.id(),
            pipeline.bounds_pool.id(),
            r_buf.id(),
            pipeline.tile_lights.id(),
            pipeline.distant_mip.buffer.id(),
        ];
        if let Some(found) = pipeline
            .cached_composite_groups
            .iter()
            .position(|s| {
                s.as_ref()
                    .is_some_and(|(tk, bk, _)| *tk == comp_tex && *bk == comp_buf)
            })
        {
            found
        } else {
            let idx = pipeline.composite_cursor & 1;
            pipeline.composite_cursor = pipeline.composite_cursor.wrapping_add(1);
            let bg = ctx.render_device().create_bind_group(
                "gas draw",
                &cache.get_bind_group_layout(&pipeline.draw_layout),
                &[
                    bg_entry(23, &pipeline.water.view),
                    bg_entry(21, &half_targets.surface_id),
                    bg_entry(0, post.source),
                    bg_entry(1, &pipeline.sampler),
                    bg_entry(2, depth),
                    bg_entry(3, pipeline.uniform.binding().unwrap()),
                    bg_entry(4, pipeline.gas_pools[0].as_entire_binding()),
                    bg_entry(5, pipeline.terrain.as_entire_binding()),
                    bg_entry(6, normals),
                    bg_entry(7, pipeline.bricks.buffer.as_entire_binding()),
                    bg_entry(8, pipeline.display_pool.as_entire_binding()),
                    bg_entry(11, lights.view_gpu_lights.binding().unwrap()),
                    bg_entry(12, pipeline.bounds_pool.as_entire_binding()),
                    bg_entry(14, pipeline.regions_uniform.binding().unwrap()),
                    bg_entry(15, half_targets.lighting()),
                    bg_entry(17, &half_targets.plume_half_view),
                    bg_entry(18, pipeline.tile_lights.as_entire_binding()),
                    bg_entry(19, &half_targets.surf_half_view),
                    bg_entry(31, &pipeline.world_vfx.curl_worley_3d_view),
                    bg_entry(32, &pipeline.world_vfx.sampler),
                    bg_entry(35, transmission),
                    bg_entry(36, irradiance),
                    bg_entry(37, &pipeline.sky_filter),
                    bg_entry(38, pipeline.terrain_sky.binding().unwrap()),
                    bg_entry(40, &pipeline.clouds.0),
                    bg_entry(41, pipeline.distant_mip.buffer.as_entire_binding()),
                ],
            );
            pipeline.cached_composite_groups[idx] = Some((comp_tex, comp_buf, bg));
            idx
        }
    };
    let (_, _, group) = pipeline.cached_composite_groups[slot_idx]
        .as_ref()
        .expect("cached composite group");
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("voxel gas composite"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations::default(),
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(draw);
    pass.set_bind_group(0, group, &[offset.offset]);
    pass.draw(0..3, 0..1);
    drop(pass);
    span.end(ctx.command_encoder());
    if let Some(view_hiz) = view_hiz {
        let unjittered_clip_from_world = view_hiz.curr_unjittered_clip_from_world;
        hiz::update_prev_hdr(
            ctx,
            cache,
            hiz,
            view_hiz,
            post.destination,
            unjittered_clip_from_world,
        );
    }
}

#[cfg(test)]
mod lighting_tests {
    use super::*;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn only_a_view_extending_past_the_survey_needs_the_overhead_sky() {
        let mut u = GasParams::default();
        u.terrain_wrap.w = 272.0;
        u.survey_grid = Vec4::new(0.0001, 0.0001, 0.0, 0.0);
        u.world_quality.z = 2.0;
        u.section = Vec4::ZERO;
        u.look.y = 0.0;
        let setup = |eye: Vec3, aim: Vec3, height: f32, near: f32| {
            let half = height * 0.5;
            let w = half * (16.0 / 9.0);
            let view = Mat4::look_at_rh(eye, aim, Vec3::Y);
            let clip = Mat4::orthographic_rh(-w, w, -half, half, 48000.0, near);
            (clip * view).inverse()
        };
        for near in [1.0, -18000.0] {
            // Whole playable square and the 31.7 degree reverse view.
            u.world_from_clip = setup(
                Vec3::new(6528.2, 5928.6, -5471.2),
                Vec3::new(5057.4, -354.3, 4606.7), 9850.0, near,
            );
            assert!(!needs_survey_horizon(&u));
            u.world_from_clip = setup(
                Vec3::new(4475.5, 2461.9, 12217.2),
                Vec3::new(4982.3, 296.8, 8744.3), 3030.0, near,
            );
            assert!(!needs_survey_horizon(&u));
            // Above the divide only the upper corners leave the 5 km patch.
            u.world_from_clip = setup(
                Vec3::new(6847.4, 10525.2, 5605.4),
                Vec3::new(4983.6, 2563.9, 18375.7), 12630.0, near,
            );
            assert!(needs_survey_horizon(&u));
        }
        u.look.y = 1.0;
        assert!(!needs_survey_horizon(&u));
        u.look.y = 0.0;
        u.section.x = 1.0;
        assert!(!needs_survey_horizon(&u));
        u.section.x = 0.0;
        u.world_quality.z = 1.0;
        assert!(!needs_survey_horizon(&u));
        u.world_quality.z = 2.0;
        u.survey_grid = Vec4::ZERO;
        assert!(!needs_survey_horizon(&u));
    }

    #[test]
    fn gi_pitch_is_recoverable_from_the_allocated_size_at_odd_edges() {
        for (width, height, pitch) in [
            (1, 1, 2), (1, 15, 2), (1920, 1080, 2), (2561, 1441, 2),
            (3840, 2160, 3), (3841, 2161, 3), (3440, 1440, 2), (2160, 3840, 3),
        ] {
            let full = Extent3d { width, height, depth_or_array_layers: 1 };
            let dims = voxel_gi_dimensions(full);
            let derived = if width > 2*dims.x || height > 2*dims.y { 3 } else { 2 };
            assert_eq!(derived, pitch);
            for (n, groups) in [(width, dims.x), (height, dims.y)] {
                assert!((groups - 1) * pitch < n && groups * pitch >= n);
            }
        }
    }

    #[test]
    fn gi_visibility_is_registered_to_the_same_pixel_as_bounce_on_land_and_under_water() {
        let build = include_str!("voxel_gi.wgsl");
        let common = include_str!("voxel_gi_common.wgsl");
        assert!(build.contains("hp * gi_pitch(full_dims, half_dims)"));
        for surface in [include_str!("gas_draw.wgsl"), include_str!("water_pass.wgsl")] {
            assert!(surface.contains("return resolve_voxel_gi(px,full_dims,pos,normal,sun,m,footprint,"));
            assert!(!surface.contains("sun_phase"));
        }
        // The soft disk is integrated at the producer. Keep exact bilinear
        // centres, including at a clamped, incomplete final row or column.
        assert!(common.contains("sun_acc+=s_sun*bw;"));
        assert!(common.contains("sun_acc+=s_sun*w;"));
        assert!(common.contains("u32(round(s_bounce.w))!=m"));
        assert!(common.contains("select(sun_fb,vec2(sun_acc,sun_w_sum)"));
        for pitch in [2,3] {
            for length in 1..=31 {
                let last = (length-1)/pitch*pitch;
                for px in 0..length {
                    let a = px/pitch*pitch;
                    let b = (a+pitch).min(last);
                    let t = (px-a) as f32 / pitch as f32;
                    let sample = a as f32 * (1.-t) + b as f32 * t;
                    assert!((sample-px.min(last) as f32).abs() < 1.0e-5);
                }
            }
        }
    }

    #[test]
    fn gi_layout_and_preset_match_every_uniform_header() {
        let sc = crate::look::scene();
        assert_eq!(
            GasParams::default().gi_knobs,
            Vec4::new(
                sc.canopy_transmittance,
                sc.voxel_sky_ao,
                sc.bounce_strength,
                0.0
            )
        );
        assert_eq!(
            GasParams::min_size().get(),
            256 + (22 + 4 * 24 + 8 + 8 + 2 + 1 + 7 + 3) * 16
        );
        for src in [
            include_str!("terrain_common.wgsl"),
            include_str!("gas.wgsl"),
            include_str!("tile_lights.wgsl"),
        ] {
            assert!(src.contains("section:vec4<f32>,\n    gi_knobs:vec4<f32>,"));
            assert!(src.contains("terrain_pbr:vec4<f32>, sky_sh:array<vec4<f32>,7>,"));
            assert!(src.contains("survey_grid:vec4<f32>, survey_apron:vec4<f32>,\n    light_meter:vec4<f32>,"));
            assert!(src.contains("stable_from_clip:mat4x4<f32>, previous_from_clip:mat4x4<f32>,"));
        }
        let gi = include_str!("voxel_gi_common.wgsl");
        for knob in ["p.gi_knobs.x", "p.gi_knobs.y", "p.gi_knobs.z"] {
            assert!(gi.contains(knob));
        }
    }

    #[test]
    fn composite_layout_exposes_gi_to_fragment_stage() {
        let layout = composite_layout();
        assert_eq!(layout.entries.iter().map(|e| e.binding).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 11, 12, 14, 15, 17, 18, 19, 21, 23, 31, 32, 35, 36, 37, 38, 40, 41]);
        let stores = layout.entries.iter().filter(|e| matches!(e.ty, BindingType::Buffer {
            ty: bevy::render::render_resource::BufferBindingType::Storage { read_only: true }, ..
        })).map(|e| e.binding).collect::<Vec<_>>();
        assert_eq!(stores, [4, 5, 7, 8, 12, 18, 41]);
        let comp_textures = layout
            .entries
            .iter()
            .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
            .count();
        assert_eq!(comp_textures, 12, "composite_layout must stay <= 16 sampled textures after SkyBackground split");
        assert!(comp_textures <= 16);

        let sb_layout = sky_bg_layout();
        assert_eq!(
            sb_layout.entries.iter().map(|e| e.binding).collect::<Vec<_>>(),
            [0, 2, 3, 6, 11, 21, 23, 32, 33, 35, 36, 37, 38, 40, 50]
        );
        let sb_textures = sb_layout
            .entries
            .iter()
            .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
            .count();
        assert_eq!(sb_textures, 10, "sky_bg_layout must stay <= 16 sampled textures");
        assert!(sb_textures <= 16);

        let w_layout = water_layout();
        assert_eq!(
            w_layout.entries.iter().map(|e| e.binding).collect::<Vec<_>>(),
            [0, 2, 3, 5, 6, 7, 9, 10, 11, 12, 14, 15, 17, 18, 20, 23, 29, 30, 32, 33, 34, 35, 36, 37, 38, 40, 46, 50]
        );
        let w_stores = w_layout.entries.iter().filter(|e| matches!(e.ty, BindingType::Buffer {
            ty: bevy::render::render_resource::BufferBindingType::Storage { read_only: true }, ..
        })).map(|e| e.binding).collect::<Vec<_>>();
        assert_eq!(w_stores, [5, 7, 18, 20], "water pass reads terrain/bricks/tile_lights/shoreline wave buffer");
        let water_textures = w_layout
            .entries
            .iter()
            .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
            .count();
        assert_eq!(water_textures, 16, "water_layout must stay <= 16 sampled textures");
        assert!(water_textures <= 16);
        assert!(
            matches!(
                w_layout.entries.iter().find(|e| e.binding == 12).unwrap().ty,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    ..
                }
            ),
            "water_ssr_uniform binding 12 must use a dynamic uniform buffer for multi-view safety"
        );
        let shadow_patch = include_str!("../../../patches/bevy_pbr/src/render/shadow_sampling.wgsl");
        assert!(
            shadow_patch.contains("let sun_angular_tan = ortho_info.y * max(light_size, 0.0);"),
            "sample_shadow_map_pcss ortho path must scale sun_angular_tan by light_size"
        );

        let plume_layout = plume_half_layout();
        assert_eq!(
            plume_layout.entries.iter().map(|e| e.binding).collect::<Vec<_>>(),
            [2, 3, 4, 5, 7, 8, 11, 12, 14, 17, 23, 31, 32, 35, 36, 37, 38, 40]
        );
        let plume_textures = plume_layout
            .entries
            .iter()
            .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
            .count();
        assert_eq!(plume_textures, 6, "plume_half_layout uses 6/16 sampled textures with WorldSky");
        assert!(plume_textures <= 16, "plume_half_layout must stay <= 16 sampled textures");
        assert!(matches!(
            plume_layout.entries.iter().find(|e| e.binding == 11).unwrap().ty,
            BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: true,
                ..
            }
        ));
        let terrain_layout = terrain_colour_layout();
        for group in [&layout, &w_layout, &terrain_layout] {
            let input = group.entries.iter().find(|e| e.binding == 15).unwrap();
            assert_eq!(input.visibility, ShaderStages::FRAGMENT);
            assert!(matches!(input.ty, BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: false },
                view_dimension: TextureViewDimension::D2Array, multisampled: false,
            }));
        }
        for group in [&w_layout, &terrain_layout, &sb_layout] {
            let sky = group.entries.iter().find(|e| e.binding == 50).unwrap();
            assert_eq!(sky.visibility, ShaderStages::FRAGMENT);
            assert!(matches!(sky.ty, BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::Cube, multisampled: false,
            }));
        }
        assert_eq!(
            terrain_layout.entries.iter().map(|e| e.binding).collect::<Vec<_>>(),
            [2, 3, 5, 6, 7, 9, 10, 11, 13, 15, 18, 20, 21, 23, 24, 25, 26, 27, 28, 34, 35, 36, 37, 38, 39, 40, 41, 50]
        );
        let terrain_textures = terrain_layout
            .entries
            .iter()
            .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
            .count();
        assert_eq!(
            terrain_textures, 16,
            "terrain_colour_layout must stay <= 16 sampled textures"
        );
        // Verify fragment entry point never references terrain_pbr/understory bindings 24..28/39
        // or water-pass-only bindings 29/30/34, while unifying horizon lighting via WorldSky (`scene_sky`).
        let draw = include_str!("gas_draw.wgsl");
        let (terrain_part, composite) = draw.split_once("@fragment fn fragment(").unwrap();
        let (composite_only, sky_bg_body) = composite
            .split_once("@fragment fn sky_background_fragment(")
            .expect("sky_background_fragment entry point");
        let (composite_fn_body, _) = composite_only
            .split_once("\nfn range_sky(")
            .expect("range_sky helper");
        let (_, terrain_body) = terrain_part.split_once("@fragment fn terrain_fragment(").unwrap();
        assert!(composite_fn_body.contains("surface_sun(scene_sky"));
        assert!(composite_fn_body.contains("surface_irradiance(scene_sky"));
        assert!(composite_fn_body.contains("let water_d=water_front(px);"));
        assert!(composite_fn_body.contains("let d=max(water_d,bed_depth);"));
        assert!(
            !composite_fn_body.contains("range_sky(") && !composite_fn_body.contains("range_sky_tex"),
            "Composite must not overwrite Transparent3d pixels with range_sky"
        );
        assert!(
            !composite_fn_body.contains("tangent_col"),
            "Composite must not overwrite Transparent3d pixels with pilot_ground"
        );
        assert!(
            composite_fn_body.contains("horizon_dist=min((ro.y-ground_y)/max(-rd.y,1e-6),14000.0);"),
            "Composite must still clip volumetric effects at the horizon plane"
        );
        // A finite depth below the survey beyond its outer ring can be
        // visible through the alpine saddle. A depth-only rejection leaves
        // a straight stripe there. Lighting and sky must agree at the edge.
        assert!(sky_bg_body.contains("past_survey("));
        assert!(composite_fn_body.contains("past_survey("));
        assert!(sky_bg_body.contains("wet_pixel || (d>0. && surface_material(px)!=0u)"));
        assert!(sky_bg_body.contains("range_sky(rd,sun,bg.rgb)"));
        assert!(sky_bg_body.contains("surface_sun(scene_sky"));
        assert!(sky_bg_body.contains("surface_irradiance(scene_sky"));
        assert!(sky_bg_body.contains("if !use_range_sky && !use_pilot_ground {discard;}"));
        for forbidden in [
            "terrain_albedo_h",
            "terrain_normal",
            "terrain_rough_ao",
            "terrain_macro_tread",
            "terrain_pbr_sampler",
            "evaluate_terrain_pbr(",
            "root_cover",
            "water_normal_tex",
            "water_foam_tex",
            "range_ground_tex",
            "liquid_light(",
            "bed_mesh",
        ] {
            assert!(
                !composite.contains(forbidden),
                "fragment entry point must never reference {forbidden}"
            );
        }
        for forbidden in [
            "water_normal_tex",
            "water_foam_tex",
            "range_sky_tex",
            "curl_worley_3d",
            "vfx_sampler",
        ] {
            assert!(
                !terrain_body.contains(forbidden),
                "terrain_fragment entry point must never reference {forbidden}"
            );
        }
        let water_pass = include_str!("water_pass.wgsl");
        let water_optics = include_str!("water_optics.wgsl");
        assert!(water_pass.contains("struct WaterOut"));
        assert!(water_pass.contains("@builtin(frag_depth) depth:f32"));
        assert!(water_pass.contains("return WaterOut(vec4(out_rgb,1.0),water_d);"));
        assert!(water_pass.contains("@fragment fn water_fragment("));
        assert!(water_pass.contains("if !wet_pixel {discard;}"));
        let emitter = include_str!("water_optics.wgsl");
        assert!(emitter.contains("lit+=wet_flashes("));
        let half = include_str!("gas_surf_half.wgsl");
        let sample = include_str!("gas_sampling.wgsl");
        let draw = include_str!("gas_draw.wgsl");
        let tiles = include_str!("tile_lights.wgsl");
        let span = &sample[sample.find("fn smoke_span(").unwrap()..];
        assert!(tiles.contains(span.split_once("\n}").unwrap().0));
        for source in [half, draw] {
            assert!(source.contains("return smoke_transmission("));
        }
        assert!(draw.contains("let front=effect_ro+rd*absorber.y;"));
        let uniform = &water_pass[water_pass.find("struct GasRegionDraw {").unwrap()..];
        assert!(draw.contains(uniform.split_once("@group(0) @binding(15)").unwrap().0));
        assert!(water_pass.contains("liquid_light("));
        assert!(water_pass.contains("fn shade_bed_mesh("));
        assert!(water_optics.contains("if any(tap!=px)"));
        assert!(water_optics.contains("shade_bed_mesh(tap,tap_d,tap_raw,size,rd,sun)"));
        for forbidden in [
            "terrain_albedo_h",
            "plume_half_tex",
            "surf_half_tex",
            "curl_worley_3d",
        ] {
            assert!(
                !water_pass.contains(forbidden),
                "water_pass.wgsl must never reference {forbidden}"
            );
        }
    }

    #[test]
    fn wet_ground_uses_separate_read_write_layers_and_keeps_fallback_on_dry_pixels() {
        let [id, gain, both, bare] = paired_views();
        assert_eq!(bare.dimension, Some(TextureViewDimension::D2Array));
        assert_eq!((bare.base_array_layer, bare.array_layer_count), (0, Some(1)));
        assert_eq!(id.base_array_layer, 0);
        assert_eq!(gain.base_array_layer, 1);
        for view in [id, gain] {
            assert_eq!(view.dimension, Some(TextureViewDimension::D2));
            assert_eq!(view.array_layer_count, Some(1));
        }
        assert_eq!(both.dimension, Some(TextureViewDimension::D2Array));
        assert_eq!((both.base_array_layer, both.array_layer_count), (0, Some(2)));
        let layout = water_layout();
        assert!(layout.entries.iter().any(|e| e.binding == 46 && matches!(e.ty,
            BindingType::Texture { sample_type: TextureSampleType::Uint,
                                   view_dimension: TextureViewDimension::D2Array, .. })));
        let terrain = include_str!("gas_draw.wgsl");
        let water = include_str!("water_pass.wgsl");
        let optics = include_str!("water_optics.wgsl");
        assert!(terrain.contains("TerrainOut(vec4(lit,1.0),0u)"));
        assert!(terrain.contains("film_gain*air.transmittance"));
        assert!(water.contains("textureLoad(bed_layers,px,1,0)"));
        assert!(water.contains("textureLoad(bed_layers,px,0,0).x&15u"));
        assert!(water.contains("if water_d<=bed_depth {"));
        assert!(water.contains("WaterOut(vec4(result,1.),bed_depth)"));
        assert!(water.contains("if textureNumLayers(bed_layers)>1u"));
        assert!(terrain.contains("shadow_vis*(1.-film_share)"));
        assert!(terrain.contains("film_gain*air.transmittance/luminance"));
        assert!(optics.contains("base+(reflected-fallback)*visible"));
        assert!(optics.contains("if gain<.00012 {return base;}"));
        // Test the nonlinear 8-bit encoding over the full reflectance range.
        for value in 0..=10_000 {
            let f = value as f32 * 0.0001;
            let stored = (f.sqrt() * 255.).round() as u8;
            let gain = (f32::from(stored) / 255.).powi(2);
            assert!((gain - f).abs() <= 1. / 255.);
            if f == 0. { assert_eq!(gain, 0.); }
            if f < 0.025 { assert!((gain - f).abs() < 0.00064); }
            // The marker is relative to the HDR surface. Multiplying the
            // surface by scalar contact occlusion must attenuate the
            // replacement identically, even for a black SSR blocker.
            for transmittance in [0.2, 0.64, 1.] {
                let dry = 0.11_f32;
                let incident = 0.41_f32;
                let base = dry + incident * f;
                let share = incident * f / base;
                let packed = (share.sqrt() * 255.).round() as u8;
                let shaded = base * transmittance;
                let visible = (f32::from(packed) / 255.).powi(2) * shaded / incident;
                for hit in [0., 0.74] {
                    let actual = shaded + (hit - incident) * visible;
                    let expected = (dry + hit * f) * transmittance;
                    assert!((actual - expected).abs() <= shaded / 255. + 1e-6);
                    assert!(actual >= 0.);
                }
            }
            let expected = 0.11 + 0.74 * gain;
            let base = 0.11 + 0.41 * gain;
            assert!((base + (0.74 - 0.41) * gain - expected).abs() < 0.000001);
        }
    }

    #[test]
    fn ground_detail_wgsl_offsets_and_syntax_invariants_match_host() {
        let draw_src = include_str!("gas_draw.wgsl");
        assert!(draw_src.contains(&format!("const STAMP_DIR_BASE:u32={}u;", ground_detail::STAMP_DIR_BASE)));
        assert!(draw_src.contains(&format!("const WATER_DATA_BASE:u32={}u;", ground_detail::WATER_DATA_BASE)));
        assert!(draw_src.contains(&format!("const STAMP_GRID_BASE:u32={}u;", ground_detail::GRID_BASE)));
        assert!(draw_src.contains(&format!("const STAMP_REFS_BASE:u32={}u;", ground_detail::REFS_BASE)));
        assert!(draw_src.contains(&format!("const STAMPS_BASE:u32={}u;", ground_detail::STAMPS_BASE)));
        assert!(draw_src.contains(&format!("const WATER_BASE:u32={}u;", ground_detail::WATER_BASE)));
        assert!(!draw_src.contains("324.5") && !draw_src.contains("347.5"));
        for (name, src) in [
            ("gas_sampling.wgsl", include_str!("gas_sampling.wgsl")),
            ("gas_plume_sampling.wgsl", include_str!("gas_plume_sampling.wgsl")),
            ("gas_plume_half.wgsl", include_str!("gas_plume_half.wgsl")),
            ("gas_draw.wgsl", draw_src),
            ("world_irradiance.wgsl", include_str!("world_irradiance.wgsl")),
            ("water_pass.wgsl", include_str!("water_pass.wgsl")),
            ("water_optics.wgsl", include_str!("water_optics.wgsl")),
            ("fragment_shade.wgsl", include_str!("fragment_shade.wgsl")),
        ] {
            for (line_no, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                assert!(!code.trim_start().starts_with('#'), "{name}:{line_no} directive");
                for (idx, _) in code.match_indices('%') {
                    let prev = code[..idx].trim_end();
                    assert!(
                        prev.ends_with('u') || prev.ends_with(')'),
                        "{name}:{line_no} suspicious modulo in `{code}`"
                    );
                }
            }
        }
    }

    #[test]
    fn standard_air_reduces_extinction_with_a_view_lut_but_keeps_the_valley() {
        let absent = WorldSky::from_view(1., None, None);
        assert_eq!((absent.info.x, absent.info.y), (0., 0.));
        let layer = |source: &'static str| {
            let air = source.split_once("let rd_far=").unwrap().1;
            air.split_once("return AerialHaze(mist_rad*total_fog").unwrap().0
                .split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let draw = layer(include_str!("gas_draw.wgsl"));
        assert_eq!(draw, layer(include_str!("water_pass.wgsl")));
        assert!(draw.contains("scene_sky.info.y>scene_sky.info.x"));
        assert!(draw.contains("select(.00019,mix(.000105,.000157,rain),view_air)"));
        assert!(draw.contains("select(.00022,mix(.000042,.000069,rain),view_air)"));
    }

    #[test]
    fn aerial_haze_horizon_and_biomes_respect_diagnostic_and_depth_paths() {
        let draw = include_str!("gas_draw.wgsl");
        let (terrain, composite) = draw.split_once("@fragment fn fragment(").unwrap();
        // Exterior returns before the playable material path. Each branch
        // must apply aerial perspective exactly once, including in plan view.
        let shade = terrain.split_once("@fragment fn terrain_fragment(").unwrap().1;
        let (outer, playable) = shade.split_once("return TerrainOut(vec4(outside,1.),0u);").unwrap();
        assert_eq!(outer.matches("physical_aerial_haze(").count(), 1);
        assert!(outer.contains("if (sid_raw&32u)!=0u"));
        assert!(outer.contains("p.sky,vertical_scale,plan)"));
        // The playable layer applies the same haze exactly once. It also
        // exposes the transmittance for the part replaced by water.
        assert!(!playable.contains("physical_aerial_haze("));
        assert_eq!(playable.matches("aerial_haze_factors(").count(), 1);
        assert_eq!(playable.matches("lit*air.transmittance+air.inscatter").count(), 1);
        assert_eq!(playable.matches("film_gain*air.transmittance").count(), 1);
        assert!(playable.contains("p.sky,vertical_scale,is_ortho)"));
        assert!(terrain.contains("metric_mode==0u && normal.y>0.5"));
        // Biome edges may borrow natural soil but never hide a revealed
        // deposit, or paint one where the simulation reports ordinary soil.
        assert!(terrain.contains("if !natural_ground(m) || ore_material(m) || fade<=0.01 {return m;}"));
        assert!(terrain.contains("select(m,neighbour,natural_ground(neighbour) && !ore_material(neighbour))"));
        assert!(terrain.contains("sample_voxel_gi(px,full_dims,pos,normal,sun,m,gi_footprint)"));
        assert!(terrain.contains("evaluate_terrain_pbr(shade_m,"));
        let mesh = composite.find("physical_aerial_haze(bg.rgb,world_pos").unwrap();
        for guard in ["if u32(p.look.y)!=0u", "if section_face", "bg.rgb*ambient", "battle_energy_light("] {
            assert!(composite.find(guard).unwrap() < mesh);
        }
        assert!(composite.contains("!is_ortho && rd.y<0.0 && p.terrain_wrap.w>0.0 && ro.y>ground_y"));
        assert!(composite.contains("pilot_ground && m==0u && outside && world_pos.y<ground_y"));
        assert!(composite[mesh..].contains("pilot_ground && (d<=0.0 || beyond_map)"));
        assert!(composite[mesh..].contains("anni_absorb_masked("));
        assert!(terrain.contains("select(2.65,4.35,porous)"));
        let shore = terrain.split_once("fn sample_water_wetness(").unwrap().1
            .split_once("struct GroundStampSample").unwrap().0;
        assert!(shore.contains("any(pos.xz>=vec2(16384.0))"));
        assert!(shore.contains("detail_page(WATER_BASE,page)"));
        assert!(shore.contains("if s00==0u {return 0.0;}"));
    }

    #[test]
    fn plume_parity_matches_bilinear_and_depth_reuse_is_region_local() {
        let taps = [0.125_f32, 0.875, 0.50, 0.25];
        let mut loads = 0;
        for y in 0..2 {
            for x in 0..2 {
                let mut sum = 0.0;
                for j in 0..=y {
                    for i in 0..=x {
                        sum += taps[i+2*j];
                        loads += 1;
                    }
                }
                let mix = |a: f32, b: f32, odd: usize| a + (b-a)*0.5*odd as f32;
                assert_eq!(sum / ((x+1)*(y+1)) as f32,
                    mix(mix(taps[0],taps[1],x), mix(taps[2],taps[3],x), y));
            }
        }
        assert_eq!(loads, 9);
        let draw = include_str!("gas_draw.wgsl");
        assert!(draw.contains("box_far<=min_neighbor_dist && beyond"));
        assert!(draw.contains("if allow_half && (smooth_depth"));
        let sampling = include_str!("gas_sampling.wgsl");
        assert!(sampling.find("if is_steam").unwrap() < sampling.find("if fire_phase>0.0").unwrap());
        assert!(sampling.contains("hg_lobe(cos_sun,0.62)"));
        let plume_half = include_str!("gas_plume_half.wgsl");
        for shader in [draw, plume_half] {
            assert!(shader.contains("sample_display_smooth("));
            assert!(shader.contains("plume_silver_lining("));
            assert!(shader.contains("plume_silver_lining_sun("));
            assert!(shader.contains("shade_organic_plume_sample_lit("));
            assert!(shader.contains("surface_irradiance(scene_sky"));
            assert!(shader.contains("surface_sun(scene_sky"));
        }
        assert!(plume_half.contains("projected_sun(scene_sky"));
    }

    #[test]
    fn plume_surface_lanes_preserve_shadow_and_visibility_bits() {
        let weights = [0.0_f32, 0.125, 0.5, 0.25];
        let packed = [0x8000_ffff_u32, 0x7fff_8001, 0xc246_4002, 0x0000_c003];
        for shift in [0, 16] {
            let mut reference = [0.0; 3];
            let mut lanes = [0.0; 3];
            for (tap, weight) in packed.into_iter().zip(weights) {
                let slot = (tap >> shift) & 0xffff;
                reference[0] += weight * (slot & 0x3fff) as f32;
                if slot & 0x4000 != 0 {
                    reference[1] += weight;
                    if slot & 0x8000 != 0 {
                        reference[2] += weight;
                    }
                }
                let bits = tap >> shift;
                let valid = weight * ((bits >> 14) & 1) as f32;
                lanes[0] += weight * (bits & 0x3fff) as f32;
                lanes[1] += valid;
                lanes[2] += valid * ((bits >> 15) & 1) as f32;
            }
            assert_eq!(lanes, reference);
        }
        let draw = include_str!("gas_draw.wgsl");
        assert!(draw.contains("surf_w=quality;"));
        assert_eq!(draw.matches("dot(valid,vec4<f32>((slots>>vec4(15u))&vec4(1u)))").count(), 2);
    }

    #[test]
    fn plume_empty_space_bound_covers_trilinear_support_even_at_clamped_edge() {
        for ratio in [0.75_f32, 1.0, 1.28, 1.5, 2.0, 3.2] {
            let count = (48.0 / ratio).round() as i32;
            for k in 0..4800 {
                let q = k as f32 * 0.01;
                let nearest = ((q / ratio).floor() as i32).min(count-1);
                let lo = (nearest as f32 * ratio - 0.5).floor() as i32;
                let hi = if nearest == count-1 { 47 } else {
                    (((nearest+1) as f32 * ratio - 0.5).floor() as i32 + 1).min(47)
                };
                let base = (q - 0.5).floor() as i32;
                assert!(lo <= base && hi >= (base+1).min(47));
            }
        }
        let display = include_str!("gas_display.wgsl");
        assert!(display.contains("peak=max(peak,visibility_potential("));
        assert!(display.contains("sample.matter.w=peak"));
    }

    #[test]
    fn tile_lights_skimming_support_and_wall_visibility() {
        // Compare a conservative tile interval against brute force receivers.
        for n in [0u32, 1, 23, 24] {
            for x in [-40.0f32, -12.0, 0.0, 18.0, 29.9, 30.0, 100.0] {
                for wall in [None, Some(3.0f32)] {
                    let evaluate = |masked: bool| {
                        let mut total = 0.0;
                        for lane in 0..n {
                            let centre = lane as f32 * 4.0;
                            let near = centre.clamp(x - 2.0, x + 2.0);
                            if masked && (near - centre).abs() >= 30.0 {
                                continue;
                            }
                            let dist = (centre - x).abs();
                            if dist >= 30.0 || wall.is_some_and(|w| (w - x) * (w - centre) < 0.0) {
                                continue;
                            }
                            total += 1.0 / (60.0 + dist * dist);
                        }
                        total
                    };
                    assert_eq!(evaluate(true), evaluate(false));
                    if n == 1 && x == 18.0 {
                        assert_eq!(evaluate(true) == 0.0, wall.is_some());
                    }
                }
            }
        }
        let sampling = include_str!("gas_sampling.wgsl");
        assert!(sampling.contains("!plume_light_visible(world_pos,centre)"));
        assert!(sampling.contains("if m!=0u && m!=15u {return false;}"));
        assert!(include_str!("tile_lights.wgsl").contains("pressure_mask(gid.xy,dims)"));
        assert!(include_str!("gas_draw.wgsl").contains("trace_shadow_voxel(origin,safe_direction(ray)"));
        assert!(include_str!("tile_lights.wgsl").contains("e.weapon.x <= 2.5"));
    }

    #[test]
    fn pressure_tiles_cover_all_visible_receivers_in_both_projections() {
        // An edge tile may be partial. For any visible receiver the normalized
        // device coordinate is within [-1,1], even if the centre is behind us.
        for size in [1080.0_f32, 1920.0, 2160.0, 3840.0] {
            for px in (0..size as u32).step_by(7) {
                let ndc = (px as f32 + 0.5) * 2.0 / size - 1.0;
                let tile = ((px / 16 * 16) as f32 + 8.0) * 2.0 / size - 1.0;
                for dw in [-1.0_f32, 0.0, 1.0] {
                    for w in [0.01_f32, 1.0, 22.0, 1400.0] {
                        for dx in [-0.8_f32, 0.0, 0.8] {
                            let radius = dx.hypot(dw);
                            let delta = (ndc * w + dx - tile * (w + dw)).abs();
                            assert!(delta <= (1.0 + dw.abs()) * radius
                                + 17.0 * (w + dw).abs() / size + 1e-5);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn naga_validates_composed_lighting_passes() {
        let common = concat!(include_str!("terrain_common.wgsl"), "\n", include_str!("terrain_surface.wgsl"));
        // Both exact DDA and the fitted surface must use the same CPU mask ABI.
        let base = crate::world_props::damage::BASE;
        assert_eq!(common.matches(&format!("bricks[{base}u+")).count(), 2);
        assert_eq!(common.matches("visible_material(q,").count(), 2);
        let sampling = include_str!("gas_sampling.wgsl");
        let shadow = shadows::source(include_str!("mesh_shadows.wgsl"));
        let gi = include_str!("voxel_gi_common.wgsl");
        let plume_sampling = include_str!("gas_plume_sampling.wgsl");
        let draw = format!(
            "{common}\n{sampling}\n{}\n{shadow}\n{gi}\n{plume_sampling}\n{}",
            include_str!("energy.wgsl"),
            concat!(include_str!("world_irradiance.wgsl"), "\n", include_str!("gas_draw.wgsl")),
        );
        let water_pass = format!(
            "{common}\n{shadow}\n{gi}\n{}\n{}\n{}",
            include_str!("world_irradiance.wgsl"),
            include_str!("water_pass.wgsl"),
            include_str!("water_optics.wgsl"),
        );
        frag_layout_tests::check(&draw, &[
            ("fragment", composite_layout()),
            ("terrain_fragment", terrain_colour_layout()),
            ("sky_background_fragment", sky_bg_layout()),
        ]);
        frag_layout_tests::check(&water_pass, &[("water_fragment", water_layout())]);
        assert_eq!(draw.matches("fn voxel_sky_and_bounce(").count(), 1);
        assert_eq!(water_pass.matches("fn voxel_sky_and_bounce(").count(), 1);
        assert_eq!(draw.matches("armor_flash_response(").count(), 4);
        assert_eq!(water_pass.matches("armor_flash_response(").count(), 3);
        assert!(draw.contains("let mesh_light_mask=tile_masks.y;"));
        assert!(draw.contains("fn evaluate_terrain_pbr("));
        assert!(draw.contains("fn evaluate_terrain_pom("));
        assert!(draw.contains("fn physical_aerial_haze("));
        assert!(draw.contains("fn sample_ground_stamps("));
        assert!(draw.contains("fn sample_water_wetness("));
        // Both surveyed and fallback terrain use the physical tread contact.
        // Soot and albedo-only stamps must not become water displacement.
        assert!(draw.contains("out.contact=max(out.contact,"));
        assert!(draw.contains("surface_film(max(standing,drizzled),track_contact)"));
        assert!(draw.contains("surface_film(max(shore_puddle,rain_puddle),stamps.contact)"));
        assert_eq!(draw.matches("0.0204,").count(), 2);
        assert!(draw.contains("fn thermal_haze_bg("));
        assert!(draw.contains("if plume_hot>0.04"));
        assert!(draw.contains("smoothstep(0.04,0.45,plume_hot)"));
        assert!(water_pass.contains("@fragment fn water_fragment("));
        assert!(water_pass.contains("fn liquid_light("));
        let frag_shade = crate::fragment_gpu::shade_shader_source();
        let plume_half = format!(
            "{common}\n{sampling}\n{shadow}\n{plume_sampling}\n{}\n{}",
            include_str!("world_irradiance.wgsl"),
            include_str!("gas_plume_half.wgsl"),
        );
        for pass in [&draw, &water_pass, &frag_shade] {
            for name in ["surface_sun", "surface_irradiance", "diffuse_scatter"] {
                assert_eq!(pass.matches(&format!("fn {name}(")).count(), 1);
                assert!(pass.matches(&format!("{name}(")).count() >= 2);
            }
        }
        for name in ["surface_sun", "surface_irradiance"] {
            assert_eq!(plume_half.matches(&format!("fn {name}(")).count(), 1);
            assert!(plume_half.matches(&format!("{name}(")).count() >= 2);
        }
        assert!(!frag_shade.contains("energy_sources"));
        assert!(!frag_shade.contains("physical_aerial_haze("));
        // Type-check the patched cloud functions in isolation. Keep Bevy's
        // private atmosphere imports and pipeline defines out of this pass.
        let sky = include_str!("../../../patches/bevy_pbr/src/atmosphere/render_sky.wgsl");
        let clouds = &sky[sky.find("fn cloud_hash(").unwrap()..sky.find("@fragment").unwrap()];
        let sky_inputs = r#"
            struct Camera { clip_from_view: mat4x4<f32> }
            struct Air { inner_radius: f32, outer_radius: f32, ground_albedo: vec3<f32> }
            struct Sun { direction_to_light: vec3<f32>, color: vec4<f32> }
            struct Lights { n_directional_lights: u32, directional_lights: array<Sun, 1> }
            var<private> view: Camera;
            var<private> atmosphere: Air;
            var<private> lights: Lights;
            fn sample_sky_view_lut(r:f32, d:vec3<f32>)->vec3<f32> {return d;}
            fn sample_transmittance_lut(r:f32, mu:f32)->vec3<f32> {return vec3(mu);}
        "#;
        let mut cache = ShaderCache::<(), ()>::new((), WgpuFeatures::empty(), DownlevelFlags::all(), |_, _, _| Ok(()));
        for (i, (name, src)) in [
            ("sky_clouds.wgsl", format!("{sky_inputs}\n{clouds}")),
            ("distant_mip.wgsl", include_str!("distant_mip.wgsl").to_owned()),
            ("terrain_bricks.wgsl", concat!(include_str!("terrain_bricks.wgsl"),"\n",include_str!("terrain_relief.wgsl")).to_owned()),
            ("terrain_prepass.wgsl", format!("{common}\n{}",include_str!("terrain_prepass.wgsl"))),
            ("terrain_cast.wgsl", format!("{common}\n{shadow}\n{}", shadows::source(include_str!("terrain_cast.wgsl")))),
            ("gas_draw.wgsl", draw),
            ("water_pass.wgsl", water_pass),
            ("gas_plume_half.wgsl", plume_half),
            ("gas_display.wgsl", format!("{common}\n{sampling}\n{}", include_str!("gas_display.wgsl"))),
            ("fragment_shade.wgsl", frag_shade),
            ("voxel_gi.wgsl", format!("{common}\n{gi}\n{}", include_str!("voxel_gi.wgsl"))),
            ("gas_surf_half.wgsl", format!("{common}\n{sampling}\n{}", include_str!("gas_surf_half.wgsl"))),
            ("tile_lights.wgsl", include_str!("tile_lights.wgsl").to_owned()),
            ("splat.wgsl", include_str!("splat.wgsl").to_owned()),
            ("gas.wgsl", include_str!("gas.wgsl").to_owned()),
            ("occlusion.wgsl", include_str!("occlusion.wgsl").to_owned()),
            ("hiz_build.wgsl", include_str!("hiz_build.wgsl").to_owned()),
            ("prelight_ao.wgsl", include_str!("prelight_ao.wgsl").to_owned()),
            (
                "radiance_cache_update.wgsl",
                format!(
                    "{common}\n{shadow}\n{gi}\n{}\n{}",
                    include_str!("world_irradiance.wgsl"),
                    include_str!("radiance_cache_update.wgsl"),
                ),
            ),
        ].into_iter().enumerate() {
            assert!(!src.lines().any(|line| line.trim_start().starts_with('#')) && !src.contains('$'), "{name}");
            let id = AssetId::<Shader>::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(0x7390_0000 + i as u128),
            };
            let mut shader = Shader::from_wgsl(src, name);
            shader.validate_shader = ValidateShader::Enabled;
            cache.set_shader(id, shader);
            cache.get(i, id, &[]).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }

    #[test]
    fn phase14_lighting_aa_and_distant_dda_invariants() {
        let terrain = include_str!("terrain_common.wgsl");
        assert!(terrain.contains("fn distant_tile_step("));
        assert!(terrain.contains("q.x+=step_xz.x;"));
        assert!(terrain.contains("q.y+=step_xz.y;"));
        assert!(!terrain.contains("t=column_end+0.005;"));

        let draw = include_str!("gas_draw.wgsl");
        assert!(!draw.contains("ddx*0.78"));
        assert!(!draw.contains("smoothstep(0.58,0.30"));
        assert!(!draw.contains("let fill_sky="));
        assert!(!draw.contains("bg.rgb*ambient+bounce+fill"));
        assert!(!draw.contains("mix(bg.rgb,lit,exp(-distance*0.00022))"));
        assert!(draw.contains("fn horizon_sky_radiance("));
        assert!(draw.contains("smoothstep(0.0,0.018,-rd.y)"));
        assert!(draw.contains("let stride=3.5;"));
        let terrain = draw.split_once("@fragment fn terrain_fragment(").unwrap().1;
        let kernel = terrain.find("geometric_kernel(normal,sid_raw)").unwrap();
        assert!(kernel < terrain.find("discard;").unwrap());
        assert!(draw.contains("f32(sid&47u)"));
        assert!(draw.contains("select(0.,dot(dx.xyz,dx.xyz),dx.w==0.)"));
        assert!(draw.contains("select(0.,dot(dy.xyz,dy.xyz),dy.w==0.)"));
        assert!(draw.contains("sqrt(sqrt(clamp(base*base+normal_variance"));
        assert!(terrain.contains("normal_variance,terrain_reflection);"));
        assert!(draw.contains("terrain_pbr_specular(shade_m,pbr,v,sun,visibility,ambient,footprint,sky_occ,specular_sun(solar,shared_light)"));
        assert!(draw.contains("specular_sun(solar_h,p.world_quality.z>0.5 && scene_sky.info.x>0.)"));
        assert!(include_str!("fragment_shade.wgsl").contains("spec_brdf * specular_sun(sun_colour, shared_light)"));
        assert!(include_str!("world_irradiance.wgsl").contains("irradiance_over_pi*select(1.,3.14159265,shared_sky)"));
        assert!(draw.contains("min(footprint,ray_pitch),recover"));
        assert!(draw.contains("smoothstep(1.6,2.2,receiver_pitch)"));
        assert!(draw.contains("diffuse_scatter(shade_n,v,sun,pbr.roughness)"));
        assert!(draw.contains("let solar=surface_sun(scene_sky,pos,sun)"));
        assert!(draw.contains("surface_irradiance(scene_sky,sky_n,eval_sky_sh(sky_n))"));
        assert!(draw.contains("exchanged=use_survey>0.0 && textureNumLayers(range_ground_tex)>=11u"));
        assert!(draw.contains("let survey_floor=use_survey*(1.-path_weight);"));
        assert!(draw.contains("gi_bounce_raw=mix(gi_bounce_raw,max(gi_bounce_raw,coupled),survey_floor)"));
        assert!(draw.contains("sky_shift*use_survey"));
        assert!(draw.contains("bounce_sun*solar*cloud_vis+bounce_sky*sky_energy"));

        let water = include_str!("water_optics.wgsl");
        assert_eq!(water.matches("textureSampleGrad(").count(), 4);
        assert_eq!(water.matches("textureSampleLevel(").count(), 2);
        assert!(water.contains("textureSampleLevel(range_ground_tex,vfx_sampler,uv,6,0.)"));
        assert!(water.contains("textureSampleLevel(prev_hdr_color,sky_filter,prev_uv,cone_mip)"));
        assert!(water.contains("for(var step=0u;step<28u;step++)"));
        assert!(water.contains("let max_dist=1500.0;"));
        assert!(water.contains("textureLoad(hiz_depth,cell,mip)"));
        assert!(water.contains("textureNumLayers(range_ground_tex)<7u"));
        assert!(water.contains("water_relief(pw,refl,dims,irrad)"));
        // Separate occlusion for finite blast lights and the directional sun.
        assert_eq!(water.matches("trace_shadow_voxel(").count(), 2);
        assert!(water.contains("w>0. && (dist<=.6 || trace_shadow_voxel(pos+n*.25,l,dist-.55,true))"));
        assert!(water.contains("direct>0. && !trace_shadow_voxel(pw+base_n*.22,sun,240.,true)"));
        assert!(water.contains("cloud_vis=incident*mix(1.,direct,select(wake_weight,1.,calm))"));
        assert!(water.contains("col_depth+irregular"));
        assert!(water.contains("let incoming=specular_sun(solar,p.world_quality.z>0.5 && scene_sky.info.x>0.);"));
        assert!(water.contains("glitter=incoming*(direct*incident*nl_w*spec_w)"));
        assert!(water.contains("lake_facets(pw.xz,wx_dx,wx_dy,time)"));
        assert!(water.contains("rms*rms*(1.-keep*keep)"));
        assert!(water.contains("wind.cov*(glint_gain*glint_gain)"));
        assert!(water.contains("capillary_density(glint_n,h_w,nh_w,cov)"));
        assert!(water.contains("let det=max(v.x*v.y-v.z*v.z,3.84e-9)"));
        assert!(water.contains("lobe.y"));
        assert!(!water.contains("pw.x<4000."));
        assert!(!water.contains("pow(align,380.0)"));

        // Mirror the exact integer Amanatides-Woo DDA on the Alpine/Quarries grazing rays
        // (|rd.x| < 0.054 around X = 4928.0 where 1 ULP = 0.000488) to verify zero 2048-step stalls.
        let edge = 4.0_f32;
        let cols = [2500_i32, 2500_i32];
        let bounds = [10000.0_f32, 10000.0_f32];
        for (ro, rd) in [
            ([4944.0_f32, 3050.0_f32], [-0.008_f32, 0.99_f32]),
            ([5156.0_f32, 6800.0_f32], [-0.015_f32, 0.98_f32]),
            ([4928.0005_f32, 4100.0_f32], [-0.005_f32, -0.99_f32]),
        ] {
            let inv = [1.0 / rd[0], 1.0 / rd[1]];
            let step = [if rd[0] > 0.0 { 1 } else { -1 }, if rd[1] > 0.0 { 1 } else { -1 }];
            let mut q = [(ro[0] / edge).floor() as i32, (ro[1] / edge).floor() as i32];
            let mut t = 0.0_f32;
            let mut steps = 0;
            while steps < 2048 && q[0] >= 0 && q[1] >= 0 && q[0] < cols[0] && q[1] < cols[1] {
                let lo = [q[0] as f32 * edge, q[1] as f32 * edge];
                let hi = [(lo[0] + edge).min(bounds[0]), (lo[1] + edge).min(bounds[1])];
                let far_x = ((if rd[0] > 0.0 { hi[0] } else { lo[0] }) - ro[0]) * inv[0];
                let far_z = ((if rd[1] > 0.0 { hi[1] } else { lo[1] }) - ro[1]) * inv[1];
                let prev_q = q;
                if far_x < far_z {
                    q[0] += step[0];
                    t = t.max(far_x);
                } else if far_z < far_x {
                    q[1] += step[1];
                    t = t.max(far_z);
                } else {
                    q[0] += step[0];
                    q[1] += step[1];
                    t = t.max(far_x.min(far_z));
                }
                assert_ne!(q, prev_q, "DDA stalled at step {steps} on q={prev_q:?}");
                steps += 1;
                if t > 3000.0 {
                    break;
                }
            }
            assert!(steps < 1000, "Grazing ray should traverse 3000 units cleanly without stalling (took {steps} steps)");
        }
    }

    #[test]
    fn phase19_shadow_crush_bilateral_occlusion_and_concrete_gi_invariants() {
        let occ = include_str!("occlusion.wgsl");
        let occ_code: String = occ
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(occ_code.contains("fn bilateral_weight("));
        assert!(occ_code.contains("let shadow_protect ="));
        assert!(occ_code.contains("let hdr_protect ="));
        assert!(!occ_code.contains("dpdx"));
        assert!(!occ_code.contains("dpdy"));
        assert!(!occ_code.contains('%'));
        assert!(!occ_code.contains("#import"));

        let draw = include_str!("gas_draw.wgsl");
        assert!(draw.contains("mix(0.56,1.0,sky)"));
        assert!(draw.contains("mix(1.0,0.48,mask*smoothstep(0.05,0.32,facing))"));
        assert!(draw.contains("gi.bounce*(1.15*mask)"));

        let gi = include_str!("voxel_gi_common.wgsl");
        assert!(gi.contains("if hm == 2u"));
        assert!(gi.contains("if hm == 7u"));
        assert!(gi.contains("fn is_bounce_ground("));
        assert!(gi.contains("42.0"));
    }

    #[test]
    fn phase20a_sky_clouds_valley_mist_and_horizon_invariants() {
        let sky = include_str!("../../../patches/bevy_pbr/src/atmosphere/render_sky.wgsl");
        let sky_code: String = sky
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(sky_code.contains("fn shade_sky_clouds("));
        assert!(sky_code.contains("fn cloud_shell_dist("));
        assert!(sky_code.contains("fn cloud_fbm4("));
        assert!(sky_code.contains("fn cloud_fbm3("));
        assert!(sky_code.contains("fn cloud_hg("));
        assert!(sky_code.contains("2200.0"));
        assert!(sky_code.contains("7500.0"));
        assert!(sky_code.contains("view.clip_from_view[3].w == 1.0"));
        assert!(sky_code.contains("smoothstep(0.015, 0.11, ray_dir_ws.y)"));
        assert!(!sky_code.contains('%'), "render_sky.wgsl must contain zero modulo ops");
        assert!(!sky_code.contains("dpdx"), "render_sky.wgsl must not use dpdx");
        assert!(!sky_code.contains("dpdy"), "render_sky.wgsl must not use dpdy");
        assert!(!sky_code.contains("fwidth"), "render_sky.wgsl must not add fwidth");
        // Keep Bevy's bind group layout 100% untouched: only the two #ifdef variants of @binding(13).
        assert_eq!(sky_code.matches("@binding(").count(), 2);
        assert_eq!(sky_code.matches("@binding(13)").count(), 2);

        let draw = include_str!("gas_draw.wgsl");
        assert!(draw.contains("if is_ortho || p.world_quality.z<=0.5 || dist<=1400.0"));
        assert!(draw.contains("let ridge_fade=exp(-h1*0.72);"));
        assert!(draw.contains("let mist_tau=max(dist-1400.0,0.0)"));
        assert!(draw.contains("let dusk_t=1.0-smoothstep(0.16,0.36,sun_dir.y);"));
        assert!(draw.contains("let uv=pos.xz+p.sun.xz*((2200.0-pos.y)/max(0.16,p.sun.y))"));
    }

    #[test]
    fn distant_tile_and_column_guards_cover_the_supported_spline_height() {
        // The middle coefficient stays at zero relative to the column.
        // All other weights are nonnegative, so the worst rise has every
        // neighbour at the positive bound, even for an oblique ray.
        let weights = |t: f64| [0.5 * (1.0 - t).powi(2), 0.5 + t - t*t, 0.5 * t*t];
        for (limit, guard) in [(4.5, 3.5), (8.0, 6.0)] {
            let mut peak = 0.0_f64;
            for x in 0..=64 {
                let wx = weights(x as f64 / 64.);
                for z in 0..=64 {
                    let wz = weights(z as f64 / 64.);
                    let mut y = 0.;
                    for (i, a) in wx.iter().enumerate() {
                        for (j, b) in wz.iter().enumerate() {
                            if (i,j) != (1,1) {
                                y += a*b*limit;
                            }
                        }
                    }
                    assert!(y <= guard);
                    peak = peak.max(y);
                }
            }
            assert_eq!(peak, 0.75 * limit);
        }
        let common = include_str!("terrain_common.wgsl");
        assert!(common.contains("edge*select(3.5,6.0,p.world_quality.z>1.5)"));
        assert!(common.contains("abs(dh)>select(4.5,8.0,p.world_quality.z>1.5)"));
    }

    #[test]
    fn phase21a_bilateral_smooth_slopes_distant_cap_and_geological_blend_invariants() {
        let relief = include_str!("terrain_relief.wgsl");
        let surface = include_str!("terrain_surface.wgsl");
        let common = include_str!("terrain_common.wgsl");
        let draw = include_str!("gas_draw.wgsl");

        // 1. Shader source invariants & zero signed modulo / directive / NaN traps.
        assert!(!relief.contains("hi2-lo2"), "blunt hi2-lo2 taper must be replaced");
        assert!(relief.contains("abs(dp+dm)"));
        assert!(relief.contains("abs(dp)<=20"));
        assert!(relief.contains("let steep_taper=1.0-smoothstep(5.5,9.5,curv);"));
        assert!(relief.contains("clamp(sum/max(mass,1.0),-2.9,2.9)"));

        assert!(surface.contains("abs(dy_xm)>18"));
        assert!(surface.contains("abs(dy)>18"));
        assert!(surface.contains("let fit_high=max(card_high,0.75*card_high+5.5)"));
        assert!(surface.contains("if dy>3 && !solid && min_ray_y>fit_high"));
        // The fit can reach the last two rows. A 3D stencil must never
        // wrap through that ceiling into the bottom of the scrolling cache.
        assert!(surface.contains("let complete=qf.y<hi.y-2.0;"));
        assert!(surface.contains("(complete || p.distant.w>0.5)"));
        assert!(surface.contains("if complete && use_volume && (!shadow || t<=3.5) {bits=stencil(q);}"));

        assert!(common.contains("var low=0.0;var high=0.0;"));
        assert!(common.contains("let w=distant_surface("));
        assert!(common.contains("min(y,top)-max(base,bottom)<edge"));
        assert!(common.contains("abs(dh)>select(4.5,8.0,p.world_quality.z>1.5)"));
        assert!(common.contains("edge*select(3.5,6.0,p.world_quality.z>1.5)"));
        assert!(common.contains("let sheer_x=abs(h[1][0]-h[1][2])>3.5 && c_x>3.8;"));
        assert!(common.contains("y_hi+distant_headroom(edge)"));
        assert!(common.contains("select(0.0,distant_headroom(edge),p.world_quality.x>0.5)"));
        // Shadow rays must use the elevation-aware bounded smooth near-field handoff
        // (14 voxels for grazing Dusk rays, 7.5 voxels for Golden/Overcast ridges)
        // and preserve fast brick-accelerated trace_local_voxel for the remainder.
        let sun_fn = common.split_once("fn trace_ground_sun(").unwrap().1;
        let sun_body = sun_fn.split_once("fn safe_direction(").unwrap().0;
        assert!(sun_body.contains("let near_len=mix(14.0,7.5,smoothstep(0.18,0.55,rd.y));"));
        assert!(sun_body.contains("if rd.y>=0.0 && limit>near_len"));
        assert!(sun_body.contains("trace_local(ro,rd,near_len,true,false)"));
        assert!(sun_body.contains("trace_local_voxel(ro+rd*near_len,rd,limit-near_len,true,false)"));
        assert!(sun_body.contains("trace_local(ro,rd,limit,true,false)"));
        assert!(sun_body.contains("distant_can_precede(ro,rd,close)"));
        assert!(sun_body.contains("trace_distant(ro,rd,close.t)"));

        assert!(draw.contains("(is_natural && face_n.y>=0.88) || (!is_natural && abs(face_n.y)>=0.78)"));
        assert!(draw.contains("(is_natural && face_n.y<=0.42) || !is_natural"));
        assert!(draw.contains(
            "smoothstep(0.44,0.86,face_n.y+((macro_s.g-0.5)*0.14-alt_scree-ledge)*edge_env)"
        ));
        assert!(draw.contains("let ledge=bed*(.089+.066*(cliff.height-.5));"));
        assert!(draw.contains("let bed=select(0.,1.-smoothstep(.0,.22,stamps.blast_fracture),p.survey_grid.x>0. && p.world_quality.z>1.5);"));
        assert!(draw.contains("let alt_scree=smoothstep(130.0,320.0,pos.y)*0.08;"));

        for (name, src) in [
            ("terrain_relief.wgsl", relief),
            ("terrain_surface.wgsl", surface),
            ("terrain_common.wgsl", common),
            ("terrain_cast.wgsl", include_str!("terrain_cast.wgsl")),
            ("gas_draw.wgsl", draw),
        ] {
            for (line_no, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                assert!(!code.trim_start().starts_with('#'), "{name}:{line_no} directive");
                for (idx, _) in code.match_indices('%') {
                    let prev = code[..idx].trim_end();
                    assert!(
                        prev.ends_with('u') || prev.ends_with(')') || prev.ends_with("id") || prev.ends_with("y") || prev.ends_with("i") || prev.ends_with("j") || prev.ends_with("origin.xz"),
                        "{name}:{line_no} suspicious modulo in `{code}`"
                    );
                }
            }
        }

        // 2. Numerical mirror of bilateral relief filter across slopes, ridges, cliffs, craters.
        let smoothstep = |e0: f32, e1: f32, x: f32| -> f32 {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let eval_relief = |grid: &[[i32; 32]; 32], scar: &[[bool; 32]; 32], x: usize, z: usize| -> (f32, f32, bool) {
            let h = grid[z][x];
            if h == 0 {
                return (0.0, 0.0, false);
            }
            let centre_scar = scar[z][x];
            let mut min_zero = 5u32;
            let mut curv1 = 0i32;
            let mut curv2 = 0i32;
            let mut scar_edge = false;
            let mut sum = 0.0f32;
            let mut mass = 25.0f32;
            let mut valid = true;
            for dz in 0..=4i32 {
                let dx_start = if dz == 0 { 1 } else { -4 };
                for dx in dx_start..=4i32 {
                    let cheb = dx.abs().max(dz) as u32;
                    let nhp = grid[(z as i32 + dz) as usize][(x as i32 + dx) as usize];
                    let nhm = grid[(z as i32 - dz) as usize][(x as i32 - dx) as usize];
                    let sp = scar[(z as i32 + dz) as usize][(x as i32 + dx) as usize];
                    let sm = scar[(z as i32 - dz) as usize][(x as i32 - dx) as usize];
                    let dp = nhp - h;
                    let dm = nhm - h;
                    let ok_p = nhp != 0 && dp.abs() <= 20;
                    let ok_m = nhm != 0 && dm.abs() <= 20;
                    if !ok_p || !ok_m {
                        min_zero = min_zero.min(cheb);
                        if cheb <= 1 {
                            valid = false;
                        }
                    }
                    let w = ((5 - dx.abs()) * (5 - dz)) as f32;
                    if ok_p && ok_m {
                        let sec = (dp + dm).abs();
                        if cheb == 1 {
                            curv1 = curv1.max(sec);
                            if sp != sm || sp != centre_scar {
                                scar_edge = true;
                            }
                        } else if cheb == 2 {
                            curv2 = curv2.max(sec);
                            if sp != sm {
                                scar_edge = true;
                            }
                        }
                        let step_jump = sec.min(dp.abs().max(dm.abs()));
                        let pair_w = if cheb <= 2 { 1.0 } else { 1.0 - smoothstep(6.0, 9.0, step_jump as f32) };
                        let pw = w * pair_w;
                        sum += pw * (dp + dm) as f32;
                        mass += 2.0 * pw;
                    } else if ok_p {
                        sum += w * dp as f32;
                        mass += w;
                    } else if ok_m {
                        sum += w * dm as f32;
                        mass += w;
                    }
                }
            }
            let zero_taper: f32 = match min_zero {
                0..=2 => 0.0,
                3 => 0.25,
                4 => 0.65,
                _ => 1.0,
            };
            let mut curv = (curv1 as f32 * 1.25).max(curv2 as f32);
            if scar_edge {
                curv += (curv - 4.5).max(0.0) * 0.5;
            }
            let steep_taper = 1.0 - smoothstep(5.5, 9.5, curv);
            let delta = (sum / mass.max(1.0)).clamp(-2.9, 2.9) * zero_taper.min(steep_taper);
            assert!(delta.is_finite() && (-2.9..=2.9).contains(&delta));
            let enc = (delta * 128.0 + 512.0).round();
            assert!((0.0..=1023.0).contains(&enc), "10-bit relief encoding overflow: {enc}");
            (delta, steep_taper, valid)
        };

        // Smooth 68-deg diagonal slope must stay 100% smoothed (steep_taper == 1.0).
        let mut slope_grid = [[0i32; 32]; 32];
        let no_scar = [[false; 32]; 32];
        let s68 = 68.0_f32.to_radians().tan() / std::f32::consts::SQRT_2;
        for z in 0..32 {
            for x in 0..32 {
                slope_grid[z][x] = 40 + (s68 * (x + z) as f32).floor() as i32;
            }
        }
        for z in 8..24 {
            for x in 8..24 {
                let (_, taper, valid) = eval_relief(&slope_grid, &no_scar, x, z);
                assert!(valid && (taper - 1.0).abs() < 1e-6, "68-deg slope lost smoothing at ({x},{z}): taper={taper}");
            }
        }

        // True 90-deg 12-voxel vertical cliff must taper cleanly to 0.0 with zero bleed.
        let mut cliff_grid = [[20i32; 32]; 32];
        for row in &mut cliff_grid {
            for cell in &mut row[16..] {
                *cell = 32;
            }
        }
        for x in 14..=17 {
            let (delta, taper, _) = eval_relief(&cliff_grid, &no_scar, x, 16);
            assert_eq!(taper, 0.0, "vertical cliff edge x={x} should have taper=0");
            assert_eq!(delta, 0.0, "vertical cliff edge x={x} should have delta=0");
        }
        assert!(eval_relief(&cliff_grid, &no_scar, 13, 16).0.abs() < 1e-5, "cliff must not bleed onto flat ground");

        // 3. Numerical mirror of distant_cap bilateral continuity.
        let distant_accepts = |h: [[f32; 3]; 3]| -> bool {
            let mut low = 16.0_f32;
            let mut high = -16.0_f32;
            for row in h {
                for dh in row {
                    if dh.abs() > 4.5 {
                        return false;
                    }
                    low = low.min(dh);
                    high = high.max(dh);
                }
            }
            let c_x = (h[1][0] + h[1][2]).abs();
            let c_z = (h[0][1] + h[2][1]).abs();
            let c_d1 = (h[0][0] + h[2][2]).abs();
            let c_d2 = (h[0][2] + h[2][0]).abs();
            let max_curv = c_x.max(c_z).max(c_d1.max(c_d2));
            !(low.abs().max(high.abs()) > 2.0 && max_curv > 3.2)
        };
        // Continuous 68-deg distant mountain slope (dh = +-2.5 axial, +-4.2 diagonal) must be accepted.
        let steep_mountain = [
            [-4.2, -2.5, -0.8],
            [-2.5, 0.0, 2.5],
            [0.8, 2.5, 4.2],
        ];
        assert!(distant_accepts(steep_mountain), "continuous steep distant slope must be smooth");
        // Sheer 4-cell quarry cliff must be rejected symmetrically on both sides.
        let quarry_top = [[0.0, 0.0, -4.0], [0.0, 0.0, -4.0], [0.0, 0.0, -4.0]];
        let quarry_bot = [[4.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 0.0, 0.0]];
        assert!(!distant_accepts(quarry_top) && !distant_accepts(quarry_bot));

        // 4. Numerical mirror of geological slope blend C1 boundary continuity & zero NaN.
        let height_blend_t = |ha: f32, hb: f32, wb: f32, depth: f32| -> f32 {
            let wb = wb.clamp(0.0, 1.0);
            let wa = 1.0 - wb;
            let a = ha + wa;
            let b = hb + wb;
            let ma = a.max(b) - depth;
            let ba = (a - ma).max(0.0);
            let bb = (b - ma).max(0.0);
            bb / (ba + bb).max(1e-4)
        };
        for macro_g in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            for pos_y in [60.0_f32, 160.0, 260.0, 400.0] {
                let alt_scree = smoothstep(130.0, 320.0, pos_y) * 0.08;
                for bed in [0.0_f32, 0.5, 1.0] {
                    let eval_blend = |ny: f32, ch: f32, th: f32| -> (f32, f32) {
                        let band_t = ((ny - 0.42) / 0.46).clamp(0.0, 1.0);
                        let edge_env = 4.0 * band_t * (1.0 - band_t);
                        let ledge = bed * (0.089 + 0.066 * (ch - 0.5));
                        let top_w = smoothstep(
                            0.44,
                            0.86,
                            ny + ((macro_g - 0.5) * 0.14 - alt_scree - ledge) * edge_env,
                        );
                        let t = height_blend_t(
                            0.5 + (ch - 0.5) * edge_env,
                            0.5 + (th - 0.5) * edge_env,
                            top_w,
                            0.22,
                        );
                        (top_w, t)
                    };
                    for (ch, th) in [(0.0, 1.0), (1.0, 0.0), (0.3, 0.7)] {
                        let (w_lo, t_lo) = eval_blend(0.42, ch, th);
                        let (w_hi, t_hi) = eval_blend(0.88, ch, th);
                        assert_eq!(w_lo, 0.0);
                        assert_eq!(t_lo, 0.0);
                        assert_eq!(w_hi, 1.0);
                        assert_eq!(t_hi, 1.0);
                        let mut previous = 0.0;
                        for k in 0..=92 {
                            let (w, mix) = eval_blend(0.42 + 0.005 * k as f32, ch, th);
                            assert!(w >= previous && w <= 1.0);
                            assert!(mix.is_finite() && (0.0..=1.0).contains(&mix));
                            previous = w;
                        }
                    }
                    let (w_mid_low, _) = eval_blend(0.65, 0.5, 0.5);
                    assert!(w_mid_low.is_finite() && (0.0..=1.0).contains(&w_mid_low));
                }
            }
        }

        // 5. Elevation-aware smooth shadow handoff distance: Dusk gets >= 13.5 voxels
        //    (>= 2.5 voxels vertical rise), while Golden/Overcast keep >= 7.5 voxels
        //    so steep alpine ridges never cast horizontal raw-voxel self-shadow ledges.
        let shadow_near_len = |rd_y: f32| -> f32 {
            let t = smoothstep(0.18, 0.55, rd_y);
            14.0 + (7.5 - 14.0) * t
        };
        let dusk_y = 0.19_f32.sin();
        let golden_y = 0.42_f32.sin();
        let overcast_y = 0.63_f32.sin();
        let dusk_near = shadow_near_len(dusk_y);
        assert!(dusk_near >= 13.5 && dusk_near <= 14.0, "dusk near_len={dusk_near}");
        assert!(dusk_near * dusk_y >= 2.5, "dusk vertical rise={}", dusk_near * dusk_y);
        let golden_near = shadow_near_len(golden_y);
        assert!(golden_near >= 9.0 && golden_near <= 12.0, "golden near_len={golden_near}");
        assert!((shadow_near_len(overcast_y) - 7.5).abs() < 1e-6);
    }

    #[test]
    fn phase22b_cinematic_pyroclastic_plume_bilateral_and_scorched_rim_invariants() {
        let sampling = include_str!("gas_sampling.wgsl");
        let half = include_str!("gas_plume_half.wgsl");
        let draw = include_str!("gas_draw.wgsl");

        // 1. Per-region deterministic 3D curl-worley phase offset & 4K adaptive stepping invariants.
        assert!(sampling.contains("fn plume_region_noise_offset("));
        assert!(sampling.contains("let cavity=mix(0.58,1.08,worley);"));
        for src in [half, draw] {
            assert!(src.contains("plume_region_noise_offset(reg.source.xyz)"));
            assert!(src.contains("smoothstep(180.0, 900.0, seg_start)") || src.contains("smoothstep(180.0,900.0,seg_start)"));
            assert!(src.contains("transmit < 0.020") || src.contains("transmit<0.020"));
            assert!(src.contains("step_i < 160") || src.contains("step_i<160"));
            assert!(src.contains("refine_until"));
            assert!(src.contains("last_empty_stride"));
        }

        // 2. 5-tap cross bilateral denoise & scorched crater rim cooling slag invariants.
        for src in [half, draw] {
            assert!(src.contains("plume_camera_skip(clip_base,rd)"));
        }
        assert!(draw.contains("length(p.world_from_clip[2].xyz)/clamp(plume_depth_tol,2.4,16.)"));
        assert!(draw.contains("fn plume_depth_weight("));
        assert!(draw.contains("fn sample_plume_bilateral("));
        assert!(draw.contains("exp(-abs(z_i-z_c)*depth_scale)"));
        assert!(draw.contains("exp(-abs(s_xm.w-c.w)*6.5)"));
        assert!(draw.contains("if c.w>0.999 && dot(c.rgb,c.rgb)<=1e-8"));
        assert!(draw.contains("fn slag_crevice_mask("));
        assert!(draw.contains("fn slag_cooling_glow("));

        // 3. Numerical mirror of per-region noise offset: distinct simultaneous explosions get distinct offsets in [0,1]^3.
        let wgsl_hash = |q: [i32; 3]| -> f32 {
            let mut h = (q[0] as u32).wrapping_mul(73_856_093)
                ^ (q[1] as u32).wrapping_mul(19_349_663)
                ^ (q[2] as u32).wrapping_mul(83_492_791);
            h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
            (h & 65_535) as f32 / 65_535.0
        };
        let region_offset = |src: [f32; 3]| -> [f32; 3] {
            let q = [
                (src[0] * 2.0).floor() as i32,
                (src[1] * 2.0).floor() as i32,
                (src[2] * 2.0).floor() as i32,
            ];
            [
                wgsl_hash([q[0] + 11, q[1] + 23, q[2] + 37]),
                wgsl_hash([q[0] + 53, q[1] + 71, q[2] + 89]),
                wgsl_hash([q[0] + 107, q[1] + 131, q[2] + 157]),
            ]
        };
        let off_a = region_offset([120.0, 24.0, 180.0]);
        let off_b = region_offset([160.0, 24.0, 180.0]);
        let off_c = region_offset([120.0, 24.0, 220.0]);
        for off in [off_a, off_b, off_c] {
            assert!(off.iter().all(|v| (0.0..=1.0).contains(v)));
        }
        assert_ne!(off_a, off_b);
        assert_ne!(off_a, off_c);
        assert_ne!(off_b, off_c);

        // 4. Numerical mirror of adaptive empty-space acceleration + half-interval boundary refinement:
        //    must accelerate through long empty gaps, never miss thin 1-unit wisps, and never loop/stall.
        let march = |seg_start: f32, seg_end: f32, wisp_lo: f32, wisp_hi: f32| -> (usize, usize) {
            let step_base = 1.0_f32;
            let mut t = seg_start;
            let mut empty_run = 0u32;
            let mut last_empty_stride = 0.0_f32;
            let mut refine_until = seg_start;
            let mut steps = 0usize;
            let mut hits = 0usize;
            while steps < 160 {
                let rem = seg_end - t;
                if rem <= 1e-3 {
                    break;
                }
                steps += 1;
                let dt = step_base.min(rem);
                let sample_t = t + 0.5 * dt;
                let non_empty = sample_t >= wisp_lo && sample_t <= wisp_hi;
                if !non_empty {
                    if t < refine_until {
                        t += dt;
                        last_empty_stride = 0.0;
                        empty_run = 0;
                    } else {
                        let empty_mul = (1.5 + 0.375 * empty_run as f32).min(3.0);
                        let stride = (step_base * empty_mul).min(rem);
                        t += stride;
                        last_empty_stride = stride;
                        empty_run = (empty_run + 1).min(8);
                    }
                    continue;
                }
                if last_empty_stride > step_base * 1.01 {
                    let back = (0.5 * last_empty_stride).min(t - seg_start);
                    refine_until = t;
                    last_empty_stride = 0.0;
                    empty_run = 0;
                    if back > 1e-3 {
                        t -= back;
                        continue;
                    }
                }
                empty_run = 0;
                last_empty_stride = 0.0;
                hits += 1;
                t += dt;
            }
            (steps, hits)
        };
        // Empty 60-unit ray completes in <= 24 steps (vs 60 fixed steps -> >= 2.5x fewer iterations).
        let (empty_steps, empty_hits) = march(0.0, 60.0, 99.0, 100.0);
        assert_eq!(empty_hits, 0);
        assert!(empty_steps <= 24, "adaptive empty skip took too many steps: {empty_steps}");
        // Every dense boundary wisp positioned anywhere along [10..50] is hit cleanly without stalling.
        for start in 10..48 {
            let w0 = start as f32 + 0.1;
            let w1 = w0 + 3.2;
            let (steps, hits) = march(0.0, 60.0, w0, w1);
            assert!(hits >= 3, "boundary wisp [{w0}..{w1}] under-sampled: hits={hits}");
            assert!(steps < 45, "adaptive march stalled on [{w0}..{w1}]: steps={steps}");
        }

        // 5. Numerical mirror of bilateral depth-edge protection:
        //    foreground tank silhouette rejects background smoke bleed, smooth surface averages cleanly.
        let depth_w = |z_c: f32, z_i: f32, is_ortho: bool| -> f32 {
            if (z_c <= 0.0) != (z_i <= 0.0) {
                return 0.0;
            }
            if z_c <= 0.0 {
                return 1.0;
            }
            let scale = if is_ortho { 2400.0 / 2.4 } else { 28.0 / z_c.max(1e-5) };
            (-(z_i - z_c).abs() * scale).exp()
        };
        // Sky vs solid silhouette: strictly 0.0 (zero halo bleed).
        assert_eq!(depth_w(0.01, 0.0, false), 0.0);
        assert_eq!(depth_w(0.0, 0.01, false), 0.0);
        assert_eq!(depth_w(0.0, 0.0, false), 1.0);
        // Tank at dist=100 (z=0.01) vs ground behind at dist=150 (z=0.00667): strongly rejected (< 0.001).
        assert!(depth_w(0.01, 0.00667, false) < 0.001);
        // Smooth ground neighbor at dist=100 vs dist=101: strongly accepted (> 0.70).
        assert!(depth_w(0.01, 0.0099, false) > 0.70);
        // 0.24 m in world space at the same tactical zoom even if a
        // high ridge enters behind the eye and the near plane moves.
        let w = depth_w(0.8, 0.799, true);
        for span in [2400.0_f32, 15400., 43200.] {
            let delta = 2.4 / span;
            assert!(((-delta * (span / 2.4)).exp() - w).abs() < 1e-4);
        }
    }

    #[test]
    fn apron_joints_track_world_scale_pixel_coverage_and_intact_concrete() {
        let draw = include_str!("gas_draw.wgsl");
        assert!(draw.contains("let grid=xz/60.0;"));
        assert!(draw.contains("code==2u && face_n.y>=0.78 && stamps.blast_fracture==0.0 && stamps.scorch_matte==0.0"));
        assert!(draw.contains("let joints=clamp(overlap/footprint"));
        // Mirror the one-axis interval intersection. Integrating a complete
        // repeat should recover one 28 mm joint regardless of subpixel phase.
        let coverage = |x: f64, width: f64| {
            let d = 30.0 - (x.rem_euclid(60.0) - 30.0).abs();
            let overlap = (d + width * 0.5).min(0.14) - (d - width * 0.5).max(-0.14);
            (overlap / width).clamp(0.0, 1.0)
        };
        for width in [0.0625, 0.25, 1.0, 4.0, 12.0] {
            for phase in [0.0, 0.17, 0.5, 0.95] {
                let area: f64 = (0..(60.0 / width) as usize)
                    .map(|i| width * coverage((i as f64 + phase) * width, width))
                    .sum();
                assert!((area - 0.28).abs() < 1e-8);
            }
        }
        for i in -5..=5 {
            assert_eq!(coverage(f64::from(i * 12), 0.1), if i % 5 == 0 { 1.0 } else { 0.0 });
        }
    }

    #[test]
    fn phase23a_ridge_soft_penumbra_verge_and_earlyz_invariants() {
        let relief = include_str!("terrain_relief.wgsl");
        let common = include_str!("terrain_common.wgsl");
        let surface = include_str!("terrain_surface.wgsl");
        let prepass = include_str!("terrain_prepass.wgsl");
        let voxel_gi = include_str!("voxel_gi.wgsl");
        let mesh_sh = include_str!("mesh_shadows.wgsl");
        let draw = include_str!("gas_draw.wgsl");
        let occ = include_str!("occlusion.wgsl");

        // 1. Ridge anti-striping invariants (terrain_relief, terrain_common, gas_draw).
        assert!(relief.contains("if sign(dp)==sign(dm)"));
        assert!(relief.contains("f32(curv2_sym)*select(0.60,1.0,scar_edge)"));
        assert!(common.contains("let sheer_x=abs(h[1][0]-h[1][2])>3.5 && c_x>3.8;"));
        assert!(common.contains("let near_len=mix(14.0,7.5,smoothstep(0.18,0.55,rd.y));"));
        assert!(draw.contains("let amplitude=select(54.0,12.0,layer==13u);"));
        assert!(draw.contains("warp=(mass.x-0.5)*amplitude;"));
        assert!(draw.contains("mass.yz*(amplitude/144.0)"));
        assert!(draw.contains("let row=select(1.0,-1.0,layer==13u);"));
        assert!(draw.contains("let dbed_dx=row*(derivs.dpos_dx.y+dot(derivs.dpos_dx.xz,dip));"));
        assert!(draw.contains("let dbed_dy=row*(derivs.dpos_dy.y+dot(derivs.dpos_dy.xz,dip));"));

        // Numerical mirror: convex natural ridge crest keeps steep_taper == 1.0 while
        // blast scar rim and 90-deg cliff stay crisp.
        let smoothstep = |e0: f32, e1: f32, x: f32| -> f32 {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let ridge_taper = |curv1: i32, curv2: i32, curv2_sym: i32, scar_edge: bool| -> f32 {
            let curv2_eff = (curv2 as f32).max(curv2_sym as f32 * if scar_edge { 1.0 } else { 0.60 });
            let mut curv = (curv1 as f32 * 1.25).max(curv2_eff);
            if scar_edge {
                curv += (curv - 4.5).max(0.0) * 0.5;
            }
            1.0 - smoothstep(5.5, 9.5, curv)
        };
        // Symmetric 60-deg ridge crest (dp=-2,dm=-2 at cheb=1; dp=-4,dm=-4 at cheb=2):
        assert_eq!(ridge_taper(4, 0, 8, false), 1.0);
        // Same curvature on a blast scar rim stays strongly damped:
        assert!(ridge_taper(4, 0, 8, true) < 0.05);
        // 90-deg 12-voxel vertical cliff (asymmetric dp=0,dm=-12):
        assert_eq!(ridge_taper(12, 12, 0, false), 0.0);

        // Numerical mirror: distant_cap accepts convex alpine ridge crest & sloping ridge spine,
        // while still rejecting asymmetric sheer quarry cliffs.
        let distant_accepts = |h: [[f32; 3]; 3]| -> bool {
            for row in h {
                for dh in row {
                    if dh.abs() > 4.5 {
                        return false;
                    }
                }
            }
            let pairs = [
                (h[1][0], h[1][2]),
                (h[0][1], h[2][1]),
                (h[0][0], h[2][2]),
                (h[0][2], h[2][0]),
            ];
            let shelf = pairs[..2].iter().any(|&(a, b)| {
                (a + b).abs() >= 1.5 && a.abs().min(b.abs()) < 0.125
            });
            !shelf && !pairs.iter().any(|&(a, b)| (a - b).abs() > 3.5 && (a + b).abs() > 3.8)
        };
        let alpine_crest = [[-2.5, -2.2, -2.5], [-2.2, 0.0, -2.2], [-2.5, -2.2, -2.5]];
        let sloping_spine = [[-3.7, -1.9, -3.7], [-1.8, 0.0, -1.8], [0.1, 1.9, 0.1]];
        let quarry_top = [[0.0, 0.0, -4.0], [0.0, 0.0, -4.0], [0.0, 0.0, -4.0]];
        let quarry_bot = [[4.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 0.0, 0.0]];
        assert!(distant_accepts(alpine_crest));
        assert!(distant_accepts(sloping_spine));
        assert!(!distant_accepts([[0.0, 0.0, -1.5]; 3]));
        assert!(!distant_accepts([[1.5, 0.0, 0.0]; 3]));
        assert!(!distant_accepts(quarry_top) && !distant_accepts(quarry_bot));

        // 2. Half-res contact-hardening soft sun penumbra + soft mesh CSM + omni grounding AO.
        assert!(voxel_gi.contains("sky_w = 1.0 + soft_sun_vis;"));
        assert!(voxel_gi.contains("* 0.011;"));
        assert!(voxel_gi.contains("trace_ground_sun(origin, safe_direction(sun + disk_off), 240.0)"));
        assert!(voxel_gi.contains("trace_ground_sun(origin, safe_direction(sun - disk_off), 240.0)"));
        assert!(!voxel_gi.contains("world_quality.y"), "IGN in voxel_gi must stay spatially frozen");
        // Only unresolved mesh pixels with the smooth survey path can
        // take short probes. Both terrain and exact mode retain full rays.
        assert!(draw.contains("trace_ground_sun_hier(pos+normal*surface_offset,sun,240.0)"));
        assert!(draw.contains("trace_ground_sun_hier(mesh_pos+world_normal*0.25,sun,240.0)"));
        assert!(draw.contains("if p.survey_grid.x>0.0 && p.world_quality.x>0.5 {\n                    sun_vis=mesh_edge_sun("));
        assert!(draw.contains("if visible_material(q,m)==0u {continue;}"));
        let gi = include_str!("voxel_gi_common.wgsl");
        assert!(gi.contains("struct VoxelGiSun"));
        assert!(gi.contains("let s_sun=clamp(s_sky.w-1.0,0.0,1.0);"));
        assert!(draw.contains("mesh_sun_visibility_soft(pos,normal,vec2<f32>(px),crevice_occ)"));
        assert!(mesh_sh.contains("fn mesh_sun_visibility_soft("));
        assert!(mesh_sh.contains("clamp(1.0-crevice_occ,0.0,1.0)"));
        assert!(mesh_sh.contains("clamp(mix(1.0,raw_spread,0.80+0.20*ign),1.0,3.25)"));
        assert!(mesh_sh.contains("PCSS_DISK"));
        assert!(mesh_sh.contains("fn pcss_sun_angular_tan("));
        assert!(mesh_sh.contains("let cascade_depth_range=1.0/max(length(z_row),1e-6);"));
        // Omni contact AO runs without geom_facing > -0.05 gate and occlusion raises crevice floor to 0.58.
        let (terrain_part, _) = draw.split_once("@fragment fn fragment(").unwrap();
        assert!(!terrain_part.contains("p.terrain_pbr.y>0.01 && geom_facing>-0.05"));
        assert!(occ.contains("let crevice_t = 1.0 - smoothstep(0.45, 0.65, ao);"));
        assert!(occ.contains("let shadow_floor = mix(0.32, 0.58, crevice_t);"));

        // 3. Horizontal concrete planar PBR + height-aware RAW_HEIGHT verge blending + P2-3 slag fix.
        assert!(draw.contains("fn planar_neighbor_material("));
        assert!(draw.contains("bricks[1059200u+v.x+dims.x*v.z]"));
        assert!(draw.contains("if abs(top_y-by)<=4"));
        assert!(draw.contains("let pbr_eligible=terrain_splat_eligible(code) && (code!=2u || face_n.y>=0.78);"));
        assert!(draw.contains("let verge=4.0*blend_t*(1.0-blend_t);"));
        assert!(draw.contains("vec3(0.75)"));
        assert!(draw.contains("pow(crack,2.2)"));
        assert!(draw.contains("let crack=pbr.crevice;"));
        assert!(!draw.contains("slag_crevice_mask(pos,0.35)"));
        assert!(draw.contains("crevice=slag_crevice_mask(pos,height_val);"));
        assert!(draw.contains("let deposit=bank_deposit(pos.xz);"));
        assert!(draw.contains("neighbours==vec4(7u)"));
        assert!(draw.contains("smoothstep(0.50,1.0,coverage)"));
        assert!(draw.contains("let breakup=smoothstep(0.16,0.82,ring_n0*0.62+ring_n1*0.38);"));
        // Verify P2-3: slag diffuse albedo strictly <= 0.75 for all slag codes and crevice values.
        for code in [13u32, 14, 16] {
            for i in 0..=20 {
                let crevice = i as f32 / 20.0;
                let crack = crevice.powf(2.2);
                let glow_max = if code == 16 { 1.42_f32 } else if code == 13 { 1.38 } else { 1.15 };
                let vit = (glow_max * 0.34).min(0.75);
                let alb = (0.16 + (vit - 0.16) * (crack * 0.45)).clamp(0.02, 0.75);
                assert!(alb <= 0.75, "P2-3 slag diffuse albedo exceeded 0.75: {alb}");
            }
        }

        // 4. 4K GPU headroom recovery: Early-Z mesh_depth cap, hot-loop trim, clip hoist, far normal skip.
        let prepass_layout = terrain_prepass_layout();
        assert_eq!(
            prepass_layout.entries.iter().map(|e| e.binding).collect::<Vec<_>>(),
            [2, 3, 5, 7, 41]
        );
        assert!(matches!(
            prepass_layout.entries[0].ty,
            BindingType::Texture {
                sample_type: TextureSampleType::Depth,
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            }
        ));
        assert!(prepass.contains("@group(0) @binding(2) var mesh_depth: texture_depth_2d;"));
        assert!(prepass.contains("limit=min(limit,mesh_t+0.02);"));
        assert!(surface.contains("for(var i=0u;i<4u;i++)"));
        assert!(surface.contains("b=clamp(a+(b-a)*(fa/denom),a,b);"));
        assert!(surface.contains("let fit_high=max(card_high,0.75*card_high+5.5)"));
        assert!(surface.contains("if dy>3 && !solid && min_ray_y>fit_high"));
        assert!(draw.contains("if strength<=0.01 || px_fp>2.2"));
        assert!(draw.contains("let p0_clip=p.clip_from_world*vec4(p0,1.0);"));
        assert!(draw.contains("let sun_clip=p.clip_from_world*vec4(probe_dir,0.0);"));
        assert!(draw.contains("if px_fp<=0.85"));

        // Verify 4-step bisection + 1-step clamped secant accuracy on quadratic chords (< 1e-3 error).
        for &(c2, c1, c0) in &[(0.8_f32, -1.9, 0.6), (-0.6, -1.2, 0.75), (1.4, -2.8, 0.42)] {
            let f = |t: f32| c2 * t * t + c1 * t + c0;
            let (mut a, mut b) = (0.0_f32, 0.5_f32);
            let (mut fa, mut fb) = (f(a), f(b));
            assert!(fa > 0.0 && fb <= 0.0);
            for _ in 0..4 {
                let m = 0.5 * (a + b);
                let fm = f(m);
                if fm > 0.0 { a = m; fa = fm; } else { b = m; fb = fm; }
            }
            let t_est = (a + (b - a) * (fa / (fa - fb))).clamp(a, b);
            assert!(f(t_est).abs() < 1e-3, "4-bisect+secant residual too large: {}", f(t_est));
        }

        // 5. Naga validation of every modified WGSL pass with ValidateShader::Enabled.
        naga_validates_composed_lighting_passes();
    }

    #[test]
    fn water_optical_pass_schedules_between_opaque_sky_and_transparent_passes() {
        use bevy::ecs::schedule::{IntoSystemSet, NodeId, Schedule};

        fn mock_atmo_luts() {}
        fn mock_atmo_env() {}
        fn mock_render_sky() {}
        fn mock_contact() {}

        let mut schedule = Schedule::new(Core3d);
        schedule.configure_sets(
            (
                Core3dSystems::Prepass,
                Core3dSystems::MainPass,
                Core3dSystems::EarlyPostProcess,
            )
                .chain(),
        );
        // Mirror Core3dPlugin::build + OcclusionPlugin::build + GasPlugin::build + AtmospherePlugin::finish verbatim.
        schedule.configure_sets(crate::occlusion::contact_order());
        schedule.add_systems(
            (
                main_opaque_pass_3d,
                main_transmissive_pass_3d,
                main_transparent_pass_3d,
            )
                .chain()
                .in_set(Core3dSystems::MainPass),
        );
        schedule.add_systems(mock_contact.in_set(crate::occlusion::Contact));
        schedule.add_systems(
            shade_terrain
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::ShadeTerrain)
                .before(main_opaque_pass_3d),
        );
        schedule.add_systems(
            terrain_cast::project
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::CastTerrain)
                .after(GasSystems::ShadeTerrain)
                .before(main_opaque_pass_3d),
        );
        schedule.add_systems(
            draw_water
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water)
                .after(main_opaque_pass_3d)
                .before(GasSystems::SkyBackground)
                .before(main_transmissive_pass_3d)
                .before(main_transparent_pass_3d),
        );
        schedule.add_systems(
            draw_sky_background
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::SkyBackground)
                .after(main_opaque_pass_3d)
                .after(GasSystems::Water)
                .before(main_transmissive_pass_3d)
                .before(main_transparent_pass_3d),
        );
        // AtmospherePlugin::finish adds `render_sky` without `in_set(Core3dSystems::MainPass)`:
        schedule.add_systems((
            (mock_atmo_luts, mock_atmo_env)
                .chain()
                .after(Core3dSystems::Prepass)
                .before(Core3dSystems::MainPass),
            mock_render_sky
                .after(main_opaque_pass_3d)
                .before(main_transparent_pass_3d),
        ));
        schedule.add_systems(
            draw_gas
                .in_set(GasSystems::Composite)
                .after(Core3dSystems::MainPass)
                .before(Core3dSystems::EarlyPostProcess),
        );

        crate::occlusion::order_contact_before_sky_passes(&mut schedule);
        order_water_and_sky_background_around_sky_passes(&mut schedule);

        let contact_set_key = schedule
            .graph()
            .system_sets
            .get_key(crate::occlusion::Contact.intern())
            .expect("Contact set");
        let sky_set_key = schedule
            .graph()
            .system_sets
            .get_key(mock_render_sky.into_system_set().intern())
            .expect("mock_render_sky type set");
        let water_set_key = schedule
            .graph()
            .system_sets
            .get_key(GasSystems::Water.intern())
            .expect("GasSystems::Water set");
        let sky_bg_set_key = schedule
            .graph()
            .system_sets
            .get_key(GasSystems::SkyBackground.intern())
            .expect("GasSystems::SkyBackground set");
        let dep = schedule.graph().dependency().graph();
        assert!(
            dep.contains_edge(NodeId::Set(contact_set_key), NodeId::Set(water_set_key)),
            "Contact AO must run strictly before GasSystems::Water"
        );
        assert!(
            dep.contains_edge(NodeId::Set(water_set_key), NodeId::Set(sky_set_key)),
            "GasSystems::Water must be ordered strictly before render_sky so render_sky fogs water_d"
        );
        assert!(
            dep.contains_edge(NodeId::Set(sky_set_key), NodeId::Set(sky_bg_set_key)),
            "GasSystems::SkyBackground must be ordered strictly after render_sky"
        );

        let mut world = World::new();
        schedule
            .initialize(&mut world)
            .expect("Core3d schedule with Contact, WaterOpticalPass and SkyBackground must build without cycles");

        // Verify the compiled SystemSchedule topological execution order of the real systems.
        let known = [
            (mock_atmo_luts.into_system_set().intern(), "atmo_luts"),
            (mock_atmo_env.into_system_set().intern(), "atmo_env"),
            (shade_terrain.into_system_set().intern(), "shade_terrain"),
            (terrain_cast::project.into_system_set().intern(), "cast_terrain"),
            (main_opaque_pass_3d.into_system_set().intern(), "main_opaque_pass_3d"),
            (mock_contact.into_system_set().intern(), "contact"),
            (draw_water.into_system_set().intern(), "water_optical_pass"),
            (mock_render_sky.into_system_set().intern(), "render_sky"),
            (draw_sky_background.into_system_set().intern(), "sky_background"),
            (main_transmissive_pass_3d.into_system_set().intern(), "main_transmissive_pass_3d"),
            (main_transparent_pass_3d.into_system_set().intern(), "main_transparent_pass_3d"),
            (draw_gas.into_system_set().intern(), "gas_composite"),
        ];
        let compiled_order: Vec<&'static str> = schedule
            .systems()
            .expect("initialized schedule")
            .filter_map(|(_, sys)| {
                let sets = sys.default_system_sets();
                known
                    .iter()
                    .find_map(|(set, label)| sets.contains(set).then_some(*label))
            })
            .collect();
        assert_eq!(
            compiled_order,
            vec![
                "atmo_luts",
                "atmo_env",
                "shade_terrain",
                "cast_terrain",
                "main_opaque_pass_3d",
                "contact",
                "water_optical_pass",
                "render_sky",
                "sky_background",
                "main_transmissive_pass_3d",
                "main_transparent_pass_3d",
                "gas_composite",
            ]
        );
    }

    #[test]
    fn gas_camera_requires_copy_dst_on_main_texture_for_view_target_ping_pong() {
        let mut world = World::new();
        let e1 = world.spawn(GasCamera).id();
        let u1 = world.get::<CameraMainTextureUsages>(e1).expect("usages on GasCamera");
        assert!(
            u1.0.contains(TextureUsages::COPY_DST),
            "GasCamera #[require] must include TextureUsages::COPY_DST"
        );

        let e2 = world.spawn((Camera3d::default(), GasCamera)).id();
        let mut sched = Schedule::default();
        sched.add_systems(ensure_gas_camera_main_texture_usages);
        sched.run(&mut world);
        let u2 = world
            .get::<CameraMainTextureUsages>(e2)
            .expect("usages on Camera3d + GasCamera");
        assert!(
            u2.0.contains(TextureUsages::COPY_DST)
                && u2.0.contains(TextureUsages::COPY_SRC)
                && u2.0.contains(TextureUsages::TEXTURE_BINDING)
                && u2.0.contains(TextureUsages::RENDER_ATTACHMENT),
            "Camera3d + GasCamera must retain full ViewTarget ping-pong usages: {:?}",
            u2.0
        );
    }

    #[test]
    fn hiz_and_prelight_ao_schedule_after_terrain_prepass_and_before_main_pass() {
        use bevy::ecs::schedule::{IntoSystemSet, Schedule};

        let mut schedule = Schedule::new(Core3d);
        schedule.configure_sets(
            (
                Core3dSystems::Prepass,
                Core3dSystems::MainPass,
                Core3dSystems::EarlyPostProcess,
            )
                .chain(),
        );
        schedule.add_systems(late_deferred_prepass.in_set(Core3dSystems::Prepass));
        schedule.add_systems(
            terrain_prepass
                .in_set(Core3dSystems::Prepass)
                .in_set(GasSystems::TerrainPrepass)
                .after(late_deferred_prepass),
        );
        schedule.add_systems(
            hiz::build_hiz_and_prelight_ao
                .in_set(Core3dSystems::Prepass)
                .after(GasSystems::TerrainPrepass),
        );
        schedule.add_systems(
            shade_terrain
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::ShadeTerrain)
                .before(main_opaque_pass_3d),
        );
        schedule.add_systems(main_opaque_pass_3d.in_set(Core3dSystems::MainPass));

        let mut world = World::new();
        schedule
            .initialize(&mut world)
            .expect("Core3d schedule with Hi-Z + PrelightAo must initialize cleanly");

        let known = [
            (late_deferred_prepass.into_system_set().intern(), "late_deferred_prepass"),
            (terrain_prepass.into_system_set().intern(), "terrain_prepass"),
            (
                hiz::build_hiz_and_prelight_ao.into_system_set().intern(),
                "build_hiz_and_prelight_ao",
            ),
            (shade_terrain.into_system_set().intern(), "shade_terrain"),
            (main_opaque_pass_3d.into_system_set().intern(), "main_opaque_pass_3d"),
        ];
        let compiled_order: Vec<&'static str> = schedule
            .systems()
            .expect("initialized schedule")
            .filter_map(|(_, sys)| {
                let sets = sys.default_system_sets();
                known
                    .iter()
                    .find_map(|(set, label)| sets.contains(set).then_some(*label))
            })
            .collect();
        assert_eq!(
            compiled_order,
            vec![
                "late_deferred_prepass",
                "terrain_prepass",
                "build_hiz_and_prelight_ao",
                "shade_terrain",
                "main_opaque_pass_3d",
            ]
        );
    }

    #[test]
    fn terrain_closeup_pom_and_height_self_shadow_invariants() {
        let draw = include_str!("gas_draw.wgsl");
        let pom_section = draw
            .split_once("struct TerrainPom")
            .expect("TerrainPom struct")
            .1
            .split_once("fn evaluate_terrain_pbr(")
            .expect("evaluate_terrain_pbr")
            .0;

        // 1. Strict gate, distance fadeout, uniform-flow gradient sampling, and loop bounds.
        assert!(pom_section.contains("px_fp<0.25 && face_n.y>0.72 && p.world_quality.x>0.5 && p.terrain_pbr.x>0.5"));
        assert!(pom_section.contains("if p.survey_grid.x>0.0 && p.world_quality.z>1.5 && natural_ground(code)"));
        assert!(pom_section.contains("var layer=voxel_to_terrain_layer(code,macro_g,canopy_w,water_near);"));
        assert!(pom_section.contains("smoothstep(0.78,0.96,dom_w)"));
        assert!(pom_section.contains("let h_hit=clamp(") && pom_section.contains("1.0-hit_u,") && pom_section.contains("pom_pos.xz,ddx_xz,ddy_xz,"));
        assert!(pom_section.contains("1.0-smoothstep(0.10,0.25,px_fp)"));
        assert!(pom_section.contains("for(var k=1u;k<=4u;k++)"));
        assert!(pom_section.contains("for(var s=0u;s<3u;s++)"));
        assert!(!pom_section.contains("textureSample("), "POM must use textureSampleGrad exclusively");
        assert!(pom_section.contains("textureSampleGrad("));
        assert!(draw.contains("visibility*=contact_vis*cloud_vis*pbr.micro_shadow;"));

        let smoothstep = |e0: f32, e1: f32, x: f32| -> f32 {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };

        // 2. Exact numerical mirror of `evaluate_terrain_pom` (decimetre world units: 1.0 = 10 cm).
        let eval_pom = |pos_xz: [f32; 2],
                        face_ny: f32,
                        v: [f32; 3],
                        sun: [f32; 3],
                        px_fp: f32,
                        pom_depth: f32,
                        h_fn: &dyn Fn([f32; 2]) -> f32|
         -> ([f32; 2], f32, f32) {
            if !(px_fp < 0.25 && face_ny > 0.72) {
                return (pos_xz, 1.0, 1.0);
            }
            let dist_fade = 1.0 - smoothstep(0.10, 0.25, px_fp);
            let slope_fade = smoothstep(0.72, 0.86, face_ny);
            let pom_w = dist_fade * slope_fade;
            if pom_w <= 0.001 {
                return (pos_xz, 1.0, 1.0);
            }
            let face_n = [0.0_f32, face_ny, (1.0 - face_ny * face_ny).max(0.0).sqrt()];
            let nv_raw = face_n[0] * v[0] + face_n[1] * v[1] + face_n[2] * v[2];
            let nv = nv_raw.max(0.30);
            let mut disp_3d = [
                -(v[0] - face_n[0] * nv_raw) * (pom_depth / nv),
                -(v[1] - face_n[1] * nv_raw) * (pom_depth / nv),
                -(v[2] - face_n[2] * nv_raw) * (pom_depth / nv),
            ];
            let max_reach = pom_depth * 2.2;
            let disp_len = (disp_3d[0] * disp_3d[0] + disp_3d[1] * disp_3d[1] + disp_3d[2] * disp_3d[2]).sqrt();
            if disp_len > max_reach {
                let s = max_reach / disp_len;
                disp_3d = [disp_3d[0] * s, disp_3d[1] * s, disp_3d[2] * s];
            }

            let mut prev_u = 0.0_f32;
            let mut prev_d = 1.0 - h_fn(pos_xz).clamp(0.0, 1.0);
            let mut hit_u = 0.0_f32;
            if prev_d > 0.001 {
                let mut cur_u = 0.0_f32;
                let mut cur_d = prev_d;
                for k in 1..=4u32 {
                    cur_u = k as f32 * 0.25;
                    cur_d = 1.0 - h_fn([
                        pos_xz[0] + disp_3d[0] * cur_u,
                        pos_xz[1] + disp_3d[2] * cur_u,
                    ])
                    .clamp(0.0, 1.0);
                    if cur_u >= cur_d {
                        break;
                    }
                    prev_u = cur_u;
                    prev_d = cur_d;
                }
                let before = (prev_d - prev_u).max(0.0);
                let after = (cur_u - cur_d).max(0.0);
                let sec_w = before / (before + after).max(1e-5);
                hit_u = (prev_u + (cur_u - prev_u) * sec_w).clamp(0.0, 1.0);
            }
            let pom_xz = [
                pos_xz[0] + disp_3d[0] * (hit_u * pom_w),
                pos_xz[1] + disp_3d[2] * (hit_u * pom_w),
            ];
            let h_hit = (1.0 - hit_u).max(h_fn(pom_xz).clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let cavity_ao = 1.0 - 0.14 * hit_u * pom_w;

            let mut self_shadow = 1.0_f32;
            let sun_nl = face_n[0] * sun[0] + face_n[1] * sun[1] + face_n[2] * sun[2];
            let sun_tangent = [sun[0] - face_n[0] * sun_nl, sun[2] - face_n[2] * sun_nl];
            let sun_horiz = (sun_tangent[0] * sun_tangent[0] + sun_tangent[1] * sun_tangent[1]).sqrt();
            let rem_h = 1.0 - h_hit;
            if sun_nl > 0.04 && sun_horiz > 1e-4 && rem_h > 0.025 {
                let sun_dir_xz = [sun_tangent[0] / sun_horiz, sun_tangent[1] / sun_horiz];
                let tan_sun = sun_nl / sun_horiz;
                let exit_len = ((rem_h * pom_depth) / tan_sun.max(0.14)).min(pom_depth * 3.2);
                let fracs = [0.18_f32, 0.42, 0.74];
                let mut occ = 0.0_f32;
                for &fk in &fracs {
                    let step_len = exit_len * fk;
                    let ray_h = h_hit + (step_len * tan_sun) / pom_depth;
                    let sample_h = h_fn([
                        pom_xz[0] + sun_dir_xz[0] * step_len,
                        pom_xz[1] + sun_dir_xz[1] * step_len,
                    ])
                    .clamp(0.0, 1.0);
                    occ = occ.max((sample_h - ray_h) * (1.15 - 0.40 * fk));
                }
                let raw_sh = 1.0 - (occ * 4.6).clamp(0.0, 0.78);
                self_shadow = 1.0 + (raw_sh - 1.0) * (pom_w * smoothstep(0.04, 0.16, sun_nl));
            }
            assert!(pom_xz[0].is_finite() && pom_xz[1].is_finite());
            assert!(self_shadow.is_finite() && (0.22..=1.0).contains(&self_shadow));
            assert!(cavity_ao.is_finite() && (0.85..=1.0).contains(&cavity_ao));
            (pom_xz, self_shadow, cavity_ao)
        };

        // 7 cm cobble profile in decimetres (period = 2*pi / 9.0 = 0.70 dm = 7.0 cm).
        let cobbles = |xz: [f32; 2]| -> f32 {
            0.5 + 0.45 * (xz[0] * 9.0).cos() * (xz[1] * 9.0).cos()
        };
        let v_oblique = {
            let l = (0.72_f32 * 0.72 + 0.69 * 0.69).sqrt();
            [0.72 / l, 0.69 / l, 0.0]
        };
        let sun_low = {
            let l = (0.90_f32 * 0.90 + 0.32 * 0.32).sqrt();
            [0.90 / l, 0.32 / l, 0.0]
        };

        // RTS altitude (px_fp >= 0.25) and steep faces (face_n.y <= 0.72) must be 100% gated off.
        for &(fp, ny) in &[(0.25, 1.0), (0.80, 1.0), (0.04, 0.72), (0.04, 0.35)] {
            let (xz, sh, ao) = eval_pom([1.2, 0.4], ny, v_oblique, sun_low, fp, 0.24, &cobbles);
            assert_eq!(xz, [1.2, 0.4]);
            assert_eq!(sh, 1.0);
            assert_eq!(ao, 1.0);
        }

        // Flat surface must produce zero self-shadow across all sun angles.
        let (_, flat_sh, _) = eval_pom([2.0, 3.0], 1.0, v_oblique, sun_low, 0.04, 0.24, &|_| 0.75);
        assert_eq!(flat_sh, 1.0);

        // Close-up cobble trough (pom_xz lands near the trough bottom x ~ -0.34, sun points +X
        // toward the crest at x = 0.0) must parallax-shift toward -X and cast crisp micro-shadow,
        // while the sunward crest shoulder stays completely unshadowed (1.0).
        let sunward_crest_x = 0.04_f32;
        let trough_x = -0.14_f32;
        let (pom_trough, trough_sh, trough_ao) =
            eval_pom([trough_x, 0.0], 1.0, v_oblique, sun_low, 0.04, 0.24, &cobbles);
        let (_, crest_sh, _) =
            eval_pom([sunward_crest_x, 0.0], 1.0, v_oblique, sun_low, 0.04, 0.24, &cobbles);
        assert!(pom_trough[0] < trough_x, "oblique +X camera must parallax-shift recessed trough toward -X");
        assert!(trough_sh < 0.70 && trough_sh >= 0.22, "leeward cobble trough must cast micro-shadow: {trough_sh}");
        assert!(trough_ao < 0.96 && trough_ao >= 0.86);
        assert_eq!(crest_sh, 1.0, "sunward cobble crest must not self-shadow");

        // Recessed 28 mm architectural concrete joint (just inside the leeward groove floor at x = 60.06 dm)
        // self-shadows against the +X concrete slab lip under oblique sun.
        let concrete_joint = |xz: [f32; 2]| -> f32 {
            let local_x = ((xz[0] / 60.0).rem_euclid(1.0) - 0.5) * 60.0;
            let border = 30.0 - local_x.abs();
            let groove = 1.0 - smoothstep(0.08, 0.24, border);
            (0.72 - 0.55 * groove).max(0.0)
        };
        let (_, joint_sh, _) =
            eval_pom([60.06, 15.0], 1.0, [0.0, 1.0, 0.0], sun_low, 0.03, 0.16, &concrete_joint);
        assert!(joint_sh < 0.70 && joint_sh >= 0.22, "recessed 28 mm concrete joint must self-shadow: {joint_sh}");

        // P1-7 fade-zone regression (`0 < pom_w < 1` at px_fp = 0.20 -> pom_w ~ 0.259):
        // when `pos_xz` sits on a sunlit crest shoulder (`h(pos_xz) = 0.85`) and `disp_3d`
        // marches into a deeper trough (`hit_u = 0.80 -> 1 - hit_u = 0.20`), the partially
        // faded `pom_xz` still sits high on the crest (`h(pom_xz) >= 0.82`). Anchoring
        // `h_hit = max(1 - hit_u, h(pom_xz))` prevents the shadow ray from starting underground
        // and falsely self-shadowing sunlit slopes in the 10-25 m fade zone.
        let fade_ridge = |xz: [f32; 2]| -> f32 {
            // High plateau on x >= -0.10, deep trough on x < -0.10; sun shines toward +X across the plateau.
            0.15 + 0.75 * smoothstep(-0.22, -0.04, xz[0])
        };
        let (_, fade_crest_sh, _) =
            eval_pom([0.02, 0.0], 1.0, v_oblique, sun_low, 0.20, 0.24, &fade_ridge);
        assert_eq!(
            fade_crest_sh, 1.0,
            "sunlit crest shoulder in 0 < pom_w < 1 fade zone must never start shadow ray underground"
        );
    }

    #[test]
    fn carbon_review_p1_p2_cloud_pivot_sandstone_gate_and_cascade_fallback_invariants() {
        // 1. P1-15: `WorldSky::with_cloud_pivot` must ignore stale `distant_bounds` when
        //    `distant.w < 0.5` and keep `--pack` (`terrain_wrap.w < 0.0`) at `terrain_origin.y + 16.0`
        //    (matching `range_clouds.rs` rather than drifting to `clouds::PIVOT.y == 272.0`).
        let mut stale = GasParams::default();
        stale.world_quality.z = 1.0;
        stale.distant = Vec4::ZERO;
        stale.distant_bounds = Vec4::new(10_000.0, 420.0, 10_000.0, 0.0);
        stale.terrain_origin = Vec4::new(128.0, 0.0, 256.0, 128.0);
        stale.terrain = Vec4::new(512.0, 128.0, 512.0, 0.0);
        stale.terrain_wrap.w = -1.0; // `--pack` studio ground
        let pack_sky = WorldSky::default().with_cloud_pivot(&stale);
        assert_eq!(
            pack_sky.cloud_pivot,
            Vec4::new(128.0 + 256.0, 16.0, 256.0 + 256.0, 0.0),
            "inactive distant.w=0 must ignore stale distant_bounds and --pack must anchor cloud_pivot.y at 16.0"
        );

        let mut active_distant = stale;
        active_distant.distant.w = 1.0;
        active_distant.terrain_wrap.w = 65.0; // ground_y = 64.0
        let distant_sky = WorldSky::default().with_cloud_pivot(&active_distant);
        assert_eq!(
            distant_sky.cloud_pivot,
            Vec4::new(5000.0, 64.0, 5000.0, 0.0),
            "active distant.w=1 must center cloud_pivot on distant_bounds * 0.5 at ground_y"
        );

        let mut pg_v2 = active_distant;
        pg_v2.world_quality.z = 2.0;
        assert_eq!(
            WorldSky::default().with_cloud_pivot(&pg_v2).cloud_pivot,
            clouds::PIVOT.extend(0.0)
        );

        // 2. P1-13 prerequisite: `range_ground` steppe sandstone override is strictly gated on
        //    `p.world_quality.z > 1.5`, and `raw_wet_shade` stays enabled when `p.world_quality.z <= 1.5`
        //    even when `p.survey_grid.x > 0.0` (so non-PG surveyed maps keep their native biomes + wet shoreline).
        let draw = include_str!("gas_draw.wgsl");
        assert!(
            draw.contains("if p.survey_grid.x>0.0 && p.world_quality.z>1.5 && is_natural && stamps.blast_fracture<0.92 && immersion<1.0 {"),
            "range_ground must be gated on p.world_quality.z > 1.5"
        );
        assert!(
            draw.contains("let raw_wet_shade=p.survey_grid.x<=0.0 || p.world_quality.z<=1.5 || submerged || !is_natural || stamps.blast_fracture>=0.92;"),
            "non-PG surveyed maps must retain raw_wet_shade shoreline darkening"
        );

        // 3. P1-5 & P2-2: `terrain_cast_active` in both `gas_draw.wgsl` and `water_pass.wgsl`
        //    must check `p.distant.w > 0.5` AND `mesh_in_sun_cascade(...)` so voxel terrain
        //    shadow fallback is never suppressed when distant terrain is inactive or when an
        //    elevated ridge mesh lies outside the active directional shadow cascade frustum.
        let water_pass = include_str!("water_pass.wgsl");
        for (name, src, call) in [
            ("gas_draw.wgsl", draw, "mesh_in_sun_cascade(mesh_pos,world_normal,sun)"),
            ("water_pass.wgsl", water_pass, "mesh_in_sun_cascade(tp_pos,tp_normal,sun)"),
        ] {
            assert!(src.contains("fn mesh_in_sun_cascade("), "{name} missing mesh_in_sun_cascade");
            assert!(
                src.contains("p.world_quality.z>0.5 && p.survey_grid.x>0.0 && p.distant.w>0.5 && sun.y>=0.08")
                    && src.contains(call),
                "{name} terrain_cast_active must require p.distant.w > 0.5 && {call}"
            );
        }
    }

    #[test]
    fn hierarchical_6_level_distant_mip_skipper_matches_exact_l0_dda_and_cuts_column_reads() {
        // Build a 256x256 distant-column world (1024 x 1024 dm at 4 dm stride, height 512 dm wide format)
        // featuring flat plains, steep sheer quarry cliffs, deep concave craters (including zero-height
        // holes), multi-span bridges/overhangs/floating canopies, and a local TerrainWindow cutout.
        let cols = [256u32, 256u32];
        let cols_i = IVec2::new(cols[0] as i32, cols[1] as i32);
        let edge = 4.0f32;
        let bounds = Vec3::new(cols[0] as f32 * edge, 512.0, cols[1] as f32 * edge);
        let stride = distant::MAX_COLUMN_WORDS;
        let local_lo = Vec3::new(160.0, 0.0, 160.0);
        let local_dims = Vec3::new(128.0, 192.0, 128.0);
        let local_contains = |pos: Vec3| -> bool {
            pos.cmpge(local_lo).all() && pos.cmplt(local_lo + local_dims).all()
        };

        let mut terrain = vec![0u32; (cols[0] * cols[1]) as usize * stride];
        for qz in 0..cols[1] {
            for qx in 0..cols[0] {
                let mut col = vec![0u16; 512];
                // Base flat plain (y = 80 dm) + sheer quarry cliff plateau on qx >= 180 (y = 260 dm)
                // + tall spine ridge around qz in 200..212 (y = 360 dm).
                let mut top = if qx >= 180 { 260i32 } else { 80i32 };
                if (200..212).contains(&qz) {
                    let ridge_h = 360 - ((qz as i32 - 206).abs() * 14);
                    top = top.max(ridge_h);
                }
                // Deep concave crater around (110, 120), radius 9 columns (36 dm = 3.6 m), with a
                // zero-height hole right at the center (110, 120).
                let dx_c = qx as i32 - 110;
                let dz_c = qz as i32 - 120;
                let r2_c = dx_c * dx_c + dz_c * dz_c;
                if r2_c == 0 {
                    top = 0;
                } else if r2_c < 81 {
                    let bowl = (52.0 * (1.0 - r2_c as f32 / 81.0)).round() as i32;
                    top = (top - bowl).max(8);
                }

                if top > 0 {
                    col[..top as usize].fill(1);
                    col[top as usize - 1] = if qx >= 180 { 6 } else { 7 };
                }

                // Multi-span bridge / overhang over (136..152, 90..112) at y = 148..160
                if (136..152).contains(&qx) && (90..112).contains(&qz) {
                    col[148..160].fill(2);
                }
                // Unsupported floating overhang over void at (84..88, 150..154)
                if (84..88).contains(&qx) && (150..154).contains(&qz) {
                    col.fill(0);
                    col[130..142].fill(3);
                }

                let enc = distant::encode_presentation(&col);
                let dst = ((qx + cols[0] * qz) as usize) * stride;
                terrain[dst..dst + stride].copy_from_slice(&enc);
            }
        }

        let (mip_layout, mip) = distant_mip::build_cpu(&terrain, cols, true, 0);

        let distant_word = |q: [u32; 2], span: u32, reads: &mut usize| -> [u32; 2] {
            if span == 0 {
                *reads += 1;
            }
            let i = ((q[0] + cols[0] * q[1]) as usize) * stride + (span as usize) * 2;
            [terrain[i], terrain[i + 1]]
        };
        let span_material = |word: [u32; 2], y: f32| -> u32 {
            if y >= ((word[1] >> 8) & 0xffff) as f32 {
                (word[1] >> 4) & 15
            } else {
                word[1] & 15
            }
        };

        // Exact mirror of `trace_distant_hier` (when `use_hier == true`) vs brute-force L0 `far_words`
        // Amanatides-Woo DDA (when `use_hier == false`), returning `(hit_t, normal, material, l0_col_reads, steps)`.
        let trace = |ro: Vec3, rd: Vec3, limit: f32, use_hier: bool, mip_margin: f32| -> (f32, Vec3, u32, usize, usize) {
            let miss_n = Vec3::Y;
            let inv = Vec3::new(
                if rd.x != 0.0 { 1.0 / rd.x } else { 1e30 },
                if rd.y != 0.0 { 1.0 / rd.y } else { 1e30 },
                if rd.z != 0.0 { 1.0 / rd.z } else { 1e30 },
            );
            let a = (-ro * inv).min((bounds - ro) * inv);
            let b = (-ro * inv).max((bounds - ro) * inv);
            let mut t = 0.0f32.max(a.x.max(a.y.max(a.z)));
            let end = limit.min(b.x.min(b.y.min(b.z)));
            if t >= end {
                return (limit, miss_n, 0, 0, 0);
            }
            let step_xz = IVec2::new(
                if rd.x == 0.0 { 0 } else if rd.x > 0.0 { 1 } else { -1 },
                if rd.z == 0.0 { 0 } else if rd.z > 0.0 { 1 } else { -1 },
            );
            let init_pos = ro + rd * (t + 0.004f32.min(0.5 * (end - t)));
            let mut q = IVec2::new(
                (init_pos.x / edge).floor() as i32,
                (init_pos.z / edge).floor() as i32,
            )
            .clamp(IVec2::ZERO, cols_i - IVec2::ONE);

            let mut mip_level = 3usize;
            let mut col_reads = 0usize;
            let mut steps = 0usize;

            for _ in 0..2048 {
                let col_rem = end - t;
                if col_rem <= 1e-4 || q.x < 0 || q.y < 0 || q.x >= cols_i.x || q.y >= cols_i.y {
                    break;
                }
                steps += 1;
                let col_lo = q.as_vec2() * edge;
                let col_hi = (col_lo + Vec2::splat(edge)).min(bounds.xz());
                let dt_probe = 0.004f32.min(0.5 * col_rem);
                let probe_xz = (ro.xz() + rd.xz() * (t + dt_probe)).clamp(
                    col_lo + Vec2::splat(0.001),
                    (col_lo + Vec2::splat(0.001)).max(col_hi - Vec2::splat(0.001)),
                );
                let probe_pos = Vec3::new(probe_xz.x, ro.y + rd.y * (t + dt_probe), probe_xz.y);
                if local_contains(probe_pos) {
                    let face = Vec3::new(
                        if rd.x > 0.0 { local_lo.x + local_dims.x } else { local_lo.x },
                        if rd.y > 0.0 { local_lo.y + local_dims.y } else { local_lo.y },
                        if rd.z > 0.0 { local_lo.z + local_dims.z } else { local_lo.z },
                    );
                    let exits = Vec3::new(
                        if rd.x == 0.0 { 1e30 } else { (face.x - ro.x) * inv.x },
                        if rd.y == 0.0 { 1e30 } else { (face.y - ro.y) * inv.y },
                        if rd.z == 0.0 { 1e30 } else { (face.z - ro.z) * inv.z },
                    );
                    if exits.x <= exits.y && exits.x <= exits.z {
                        t = t.max(exits.x);
                        let nx = if rd.x > 0.0 {
                            ((face.x + 0.001) / edge).floor() as i32
                        } else {
                            ((face.x - 0.001) / edge).floor() as i32
                        };
                        q.x = if rd.x > 0.0 { (q.x + 1).max(nx) } else { (q.x - 1).min(nx) };
                        let cz = ((ro.z + rd.z * t) / edge).floor() as i32;
                        if step_xz.y > 0 { q.y = q.y.max(cz); } else if step_xz.y < 0 { q.y = q.y.min(cz); }
                    } else if exits.z <= exits.y {
                        t = t.max(exits.z);
                        let nz = if rd.z > 0.0 {
                            ((face.z + 0.001) / edge).floor() as i32
                        } else {
                            ((face.z - 0.001) / edge).floor() as i32
                        };
                        q.y = if rd.z > 0.0 { (q.y + 1).max(nz) } else { (q.y - 1).min(nz) };
                        let cx = ((ro.x + rd.x * t) / edge).floor() as i32;
                        if step_xz.x > 0 { q.x = q.x.max(cx); } else if step_xz.x < 0 { q.x = q.x.min(cx); }
                    } else {
                        t = t.max(exits.y) + 0.005f32.max(0.002 / rd.y.abs().max(1e-4));
                        let cx = ((ro.x + rd.x * t) / edge).floor() as i32;
                        let cz = ((ro.z + rd.z * t) / edge).floor() as i32;
                        if step_xz.x > 0 { q.x = q.x.max(cx); } else if step_xz.x < 0 { q.x = q.x.min(cx); }
                        if step_xz.y > 0 { q.y = q.y.max(cz); } else if step_xz.y < 0 { q.y = q.y.min(cz); }
                    }
                    mip_level = mip_level.max(3);
                    continue;
                }

                if use_hier {
                    let mut skipped = false;
                    for _ in 0..6 {
                        let shift = (mip_level + 1) as u32;
                        let tx = (q.x as u32) >> shift;
                        let tz = (q.y as u32) >> shift;
                        let mw = mip[mip_layout.word_index(mip_level, tx, tz)];

                        let tile_cols = 1i32 << shift;
                        let qt = IVec2::new(tx as i32, tz as i32);
                        let q_lo = qt * tile_cols;
                        let q_hi = (q_lo + IVec2::splat(tile_cols)).min(cols_i);
                        let tile_lo = q_lo.as_vec2() * edge;
                        let tile_hi = (q_hi.as_vec2() * edge).min(bounds.xz());
                        let exit_x = if rd.x > 0.0 { tile_hi.x } else { tile_lo.x };
                        let exit_z = if rd.z > 0.0 { tile_hi.y } else { tile_lo.y };
                        let far_x = if rd.x != 0.0 { (exit_x - ro.x) * inv.x } else { 1e30 };
                        let far_z = if rd.z != 0.0 { (exit_z - ro.z) * inv.z } else { 1e30 };
                        let tile_exit = far_x.min(far_z);
                        let seg_exit = tile_exit.clamp(t, end);

                        let max_y_raw = mw >> 16;
                        let ray_y_enter = ro.y + rd.y * t;
                        let ray_y_exit = ro.y + rd.y * seg_exit;
                        if max_y_raw == 0 || ray_y_enter.min(ray_y_exit) > max_y_raw as f32 + mip_margin {
                            let next_t = t.max(tile_exit);
                            let mut nq = q;
                            let q_max = q_hi - IVec2::ONE;
                            if far_x < far_z {
                                nq.x = if rd.x > 0.0 { q_hi.x } else { q_lo.x - 1 };
                                let mut cz = (((ro.z + rd.z * next_t) / edge).floor() as i32)
                                    .clamp(q_lo.y, q_max.y);
                                if step_xz.y > 0 && cz > q.y && (cz as f32 * edge - ro.z) * inv.z > next_t {
                                    cz -= 1;
                                } else if step_xz.y < 0 && cz < q.y && ((cz + 1) as f32 * edge - ro.z) * inv.z > next_t {
                                    cz += 1;
                                }
                                if step_xz.y > 0 {
                                    nq.y = q.y.max(cz);
                                } else if step_xz.y < 0 {
                                    nq.y = q.y.min(cz);
                                }
                            } else if far_z < far_x {
                                nq.y = if rd.z > 0.0 { q_hi.y } else { q_lo.y - 1 };
                                let mut cx = (((ro.x + rd.x * next_t) / edge).floor() as i32)
                                    .clamp(q_lo.x, q_max.x);
                                if step_xz.x > 0 && cx > q.x && (cx as f32 * edge - ro.x) * inv.x > next_t {
                                    cx -= 1;
                                } else if step_xz.x < 0 && cx < q.x && ((cx + 1) as f32 * edge - ro.x) * inv.x > next_t {
                                    cx += 1;
                                }
                                if step_xz.x > 0 {
                                    nq.x = q.x.max(cx);
                                } else if step_xz.x < 0 {
                                    nq.x = q.x.min(cx);
                                }
                            } else {
                                nq.x = if rd.x > 0.0 { q_hi.x } else { q_lo.x - 1 };
                                nq.y = if rd.z > 0.0 { q_hi.y } else { q_lo.y - 1 };
                            }
                            t = next_t;
                            q = nq;
                            mip_level = (mip_level + 1).min(5);
                            skipped = true;
                            break;
                        }
                        if mip_level == 0 {
                            break;
                        }
                        mip_level -= 1;
                    }
                    if skipped {
                        continue;
                    }
                }

                let lo = q.as_vec2() * edge;
                let hi = (lo + Vec2::splat(edge)).min(bounds.xz());
                let enter_x = if rd.x != 0.0 {
                    ((if rd.x > 0.0 { lo.x } else { hi.x }) - ro.x) * inv.x
                } else {
                    -1e30
                };
                let enter_z = if rd.z != 0.0 {
                    ((if rd.z > 0.0 { lo.y } else { hi.y }) - ro.z) * inv.z
                } else {
                    -1e30
                };
                let far_x = if rd.x != 0.0 {
                    ((if rd.x > 0.0 { hi.x } else { lo.x }) - ro.x) * inv.x
                } else {
                    1e30
                };
                let far_z = if rd.z != 0.0 {
                    ((if rd.z > 0.0 { hi.y } else { lo.y }) - ro.z) * inv.z
                } else {
                    1e30
                };
                let column_end = far_x.min(far_z);
                let mut best_t = limit;
                let mut best_n = miss_n;
                let mut best_m = 0u32;

                for k in 0..4u32 {
                    let word = distant_word([q.x as u32, q.y as u32], k, &mut col_reads);
                    if word[0] == 0 {
                        break;
                    }
                    let y_lo = (word[0] & 0xffff) as f32;
                    let y_hi = (word[0] >> 16) as f32;
                    let ys0 = (y_lo - ro.y) * inv.y;
                    let ys1 = (y_hi - ro.y) * inv.y;
                    let ys_min = ys0.min(ys1);
                    let ys_max = ys0.max(ys1);
                    let begin = enter_x.max(enter_z.max(ys_min));
                    let finish = column_end.min(ys_max);
                    let hit = t.max(begin);
                    let seg_end = end.min(best_t).min(finish);
                    if hit >= seg_end {
                        continue;
                    }
                    let span_rem = seg_end - hit;
                    let hit_upper = if seg_end > 0.0 {
                        f32::from_bits(seg_end.to_bits() - 1)
                    } else {
                        seg_end
                    };
                    let sample_hit = (hit + 0.005f32.min(0.5 * span_rem)).min(hit_upper);
                    let mut point = ro + rd * sample_hit;
                    if local_contains(point) {
                        continue;
                    }
                    if y_hi > 0.0 {
                        let top_inside = f32::from_bits(y_hi.to_bits() - 1);
                        point.y = point.y.clamp(y_lo, top_inside);
                    }
                    let normal = if enter_x >= enter_z && enter_x >= ys_min {
                        Vec3::new(-rd.x.signum(), 0.0, 0.0)
                    } else if enter_z >= ys_min {
                        Vec3::new(0.0, 0.0, -rd.z.signum())
                    } else {
                        Vec3::new(0.0, -rd.y.signum(), 0.0)
                    };
                    best_t = hit;
                    best_n = normal;
                    best_m = span_material(word, point.y);
                }
                if best_m > 0 {
                    return (best_t, best_n, best_m, col_reads, steps);
                }
                if far_x < far_z {
                    q.x += step_xz.x;
                    t = t.max(far_x);
                } else if far_z < far_x {
                    q.y += step_xz.y;
                    t = t.max(far_z);
                } else {
                    q += step_xz;
                    t = t.max(column_end);
                }
            }
            (limit, miss_n, 0, col_reads, steps)
        };

        let mut rays: Vec<(Vec3, Vec3, f32)> = Vec::new();
        // 1. Perspective 4K-style RTS & pilot camera viewport sweep across flat plains, craters,
        //    overhangs, sheer cliffs, ridge crests, and sky horizon rays.
        let cam_pos = Vec3::new(80.0, 320.0, 90.0);
        let cam_fwd = (Vec3::new(640.0, 140.0, 620.0) - cam_pos).normalize();
        let cam_right = cam_fwd.cross(Vec3::Y).normalize();
        let cam_up = cam_right.cross(cam_fwd).normalize();
        for py in 0..32 {
            for px in 0..48 {
                let u = (px as f32 + 0.5) / 48.0 * 2.0 - 1.0;
                let v = (py as f32 + 0.5) / 32.0 * 2.0 - 1.0;
                let rd = (cam_fwd + cam_right * (u * 0.72) + cam_up * (v * 0.45)).normalize();
                rays.push((cam_pos, rd, 2000.0));
            }
        }
        // 2. Targeted rays under and onto the multi-span bridge overhang (136..152, 90..112),
        //    floating void overhang (84..88, 150..154), deep crater & zero-height hole (110, 120),
        //    axis-grazing rays (|rd.x| < 0.01, rd.x == 0, rd.z == 0), and upward rays under overhangs!
        rays.extend_from_slice(&[
            // Straight under bridge at y = 115 (between ground y=80 and bridge y=148..160) -> hits cliff behind!
            (Vec3::new(480.0, 115.0, 400.0), Vec3::new(1.0, 0.0, 0.02).normalize(), 900.0),
            // Hitting bridge deck from above & side
            (Vec3::new(480.0, 195.0, 400.0), Vec3::new(0.85, -0.35, 0.05).normalize(), 900.0),
            // Looking UP from beneath the bridge overhang!
            (Vec3::new(560.0, 92.0, 404.0), Vec3::new(0.35, 0.88, 0.12).normalize(), 400.0),
            // Passing underneath the unsupported floating void overhang at y = 60, and hitting it at y = 136
            (Vec3::new(300.0, 60.0, 608.0), Vec3::new(1.0, -0.05, 0.0).normalize(), 600.0),
            (Vec3::new(300.0, 136.0, 608.0), Vec3::new(1.0, 0.0, 0.0).normalize(), 600.0),
            // Straight down into zero-height hole at (110*4+2 = 442, 120*4+2 = 482)
            (Vec3::new(442.0, 300.0, 482.0), Vec3::NEG_Y, 500.0),
            // Diagonal grazing into deep crater bowl
            (Vec3::new(360.0, 130.0, 420.0), Vec3::new(0.75, -0.45, 0.48).normalize(), 500.0),
            // Axis-aligned & 1-ULP grazing rays
            (Vec3::new(512.0005, 290.0, 50.0), Vec3::new(-0.004, -0.18, 0.98).normalize(), 1200.0),
            (Vec3::new(500.0, 290.0, 50.0), Vec3::new(0.0, -0.22, 0.975).normalize(), 1200.0),
            (Vec3::new(50.0, 290.0, 500.0), Vec3::new(0.975, -0.22, 0.0).normalize(), 1200.0),
        ]);
        // 3. Long-range 240 dm sun shadow rays from distant slopes & craters.
        let sun_dir = Vec3::new(0.76, 0.34, 0.55).normalize();
        for gz in (16..240).step_by(16) {
            for gx in (16..240).step_by(16) {
                let (_, cmax) = distant_mip::column_bounds(&terrain, cols, true, 0, gx, gz);
                let origin = Vec3::new((gx as f32 + 0.5) * edge, cmax as f32 + 0.5, (gz as f32 + 0.5) * edge);
                if !local_contains(origin) {
                    rays.push((origin, sun_dir, 240.0));
                }
            }
        }

        for &(label, mip_margin) in &[
            ("raw_l0", 0.01f32),
            ("pg2_spline_headroom", 6.0 * edge + 0.01),
        ] {
            let mut total_l0_reads = 0usize;
            let mut total_hier_reads = 0usize;
            let mut total_l0_steps = 0usize;
            let mut total_hier_steps = 0usize;
            let mut hit_count = 0usize;
            let mut miss_count = 0usize;

            for (idx, &(ro, rd, limit)) in rays.iter().enumerate() {
                let (t_ref, n_ref, m_ref, reads_ref, steps_ref) = trace(ro, rd, limit, false, mip_margin);
                let (t_got, n_got, m_got, reads_got, steps_got) = trace(ro, rd, limit, true, mip_margin);

                assert_eq!(
                    m_got, m_ref,
                    "{label} ray #{idx} material mismatch (0 missed / 0 false hits violated): ro={ro:?} rd={rd:?} got={m_got} (t={t_got}) vs ref={m_ref} (t={t_ref})"
                );
                if m_ref > 0 {
                    hit_count += 1;
                    assert!(
                        (t_got - t_ref).abs() <= 1e-4,
                        "{label} ray #{idx} hit t mismatch: got={t_got} vs ref={t_ref} (ro={ro:?} rd={rd:?})"
                    );
                    assert_eq!(
                        n_got, n_ref,
                        "{label} ray #{idx} normal mismatch: got={n_got:?} vs ref={n_ref:?} (ro={ro:?} rd={rd:?})"
                    );
                } else {
                    miss_count += 1;
                }
                total_l0_reads += reads_ref;
                total_hier_reads += reads_got;
                total_l0_steps += steps_ref;
                total_hier_steps += steps_got;
            }

            assert!(hit_count > 400 && miss_count > 100, "fixture must cover both hits ({hit_count}) and sky/sun misses ({miss_count})");
            let read_reduction = 1.0 - (total_hier_reads as f64 / total_l0_reads as f64);
            let step_reduction = 1.0 - (total_hier_steps as f64 / total_l0_steps as f64);
            println!(
                "DISTANT_MIP6[{label}] rays={} hits={hit_count} misses={miss_count} l0_reads={total_l0_reads}->{} ({:.1}% reduction) steps={total_l0_steps}->{} ({:.1}% reduction)",
                rays.len(),
                total_hier_reads,
                read_reduction * 100.0,
                total_hier_steps,
                step_reduction * 100.0,
            );
            assert!(
                read_reduction >= 0.40,
                "{label}: expected >= 40% reduction in L0 far_words column reads, got {:.1}% ({total_hier_reads} vs {total_l0_reads})",
                read_reduction * 100.0
            );
            assert!(
                step_reduction >= 0.40,
                "{label}: expected >= 40% reduction in distant raymarch steps, got {:.1}% ({total_hier_steps} vs {total_l0_steps})",
                step_reduction * 100.0
            );
        }
    }

    #[test]
    fn ensure_gas_camera_main_texture_usages_adds_copy_dst_on_camera_default_and_overwrite() {
        let mut app = App::new();
        app.add_systems(
            PostUpdate,
            ensure_gas_camera_main_texture_usages.after(bevy::camera::CameraUpdateSystems),
        );
        // Spawning `(Camera::default(), GasCamera)` collides on required `CameraMainTextureUsages`.
        let cam = app.world_mut().spawn((Camera::default(), GasCamera)).id();
        app.update();
        assert!(
            app.world()
                .get::<CameraMainTextureUsages>(cam)
                .unwrap()
                .0
                .contains(TextureUsages::COPY_DST),
            "GasCamera must acquire TextureUsages::COPY_DST after PostUpdate"
        );
        // Overwriting CameraMainTextureUsages without COPY_DST is also healed.
        app.world_mut()
            .entity_mut(cam)
            .insert(CameraMainTextureUsages::default());
        app.update();
        assert!(
            app.world()
                .get::<CameraMainTextureUsages>(cam)
                .unwrap()
                .0
                .contains(TextureUsages::COPY_DST),
            "Overwritten CameraMainTextureUsages must regain COPY_DST"
        );
    }
}
