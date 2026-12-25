//! 2-Cascade Brick-Sparse Multi-Bounce Voxel Radiance Cache ("Lumen for Voxels")
//! and unified 64-slot `CombatLight` SSBO.
//!
//! Architecture & Budgets:
//! - **L0 near cascade**: `64 x 16 x 64` probes at `1.6 m` (`16 dm`) spacing
//!   (`102.4 m x 25.6 m x 102.4 m`), `4 x 4 x 4` unique probes per brick (zero
//!   duplicate border rays), brick-sparse active update budget `<= 256` bricks/frame
//!   (`<= 16,384` probes x `8` rays = `131,072` rays/frame).
//! - **L1 far cascade**: `64 x 20 x 64` probes at `6.4 m` (`64 dm`) spacing
//!   (`409.6 m x 128.0 m x 409.6 m` — full `128 m` vertical height so `Alpine Pass`,
//!   `Wind Ridge`, and `PG v2` never clip), round-robin `1/8` Z-slice update
//!   (`10,240` probes x `8` rays = `81,920` rays/frame).
//! - **Total ray budget**: `212,992` rays/frame (`<= 233k` target, `<= 250k` hard ceiling).
//! - **Storage format**: 6-axis Valve Ambient Cube stacked vertically `(Rx, 6*Ry, Rz)`
//!   in `Rgba16Float` (`rgb` = multi-bounce irradiance, `a` = sky visibility),
//!   toroidal `Repeat` in X/Z and clamped Y per face band.
//! - **Total VRAM**: L0 curr+prev (`6.00 MiB`) + L1 curr+prev (`7.50 MiB`) +
//!   64-light SSBO & brick queue (`~3.3 KiB`) = **`13.50 MiB` (`<= 18 MiB`)**.
//! - **Bevy PBR hook**: attaches live L1 `TextureView` + toroidal `Sampler` via
//!   `RenderViewLightProbes<IrradianceVolume>` (`@group(1) @binding(3..4)`, 0 new SSBOs).

use super::{GasCamera, GasInput, GasParams, Pipeline, WorldSky};
use bevy::light::IrradianceVolume;
use bevy::pbr::irradiance_volume::LiveClipmapIrradianceVolume;
use bevy::pbr::{
    generate::RenderEnvironmentMap, resources::AtmosphereTextures, ExtractedAtmosphere, GpuLights,
    LightMeta, RenderViewLightProbes, ViewLightsUniformOffset,
};
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::render_resource::binding_types::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue};
use bevy::render::texture::FallbackImage;
use bevy::render::view::ExtractedView;
use bevy::shader::Shader;
use std::sync::Arc;

pub const L0_DIMS: [u32; 3] = [64, 16, 64];
pub const L0_BRICK_SIZE: u32 = 4;
pub const L0_BRICKS: [u32; 3] = [
    L0_DIMS[0] / L0_BRICK_SIZE,
    L0_DIMS[1] / L0_BRICK_SIZE,
    L0_DIMS[2] / L0_BRICK_SIZE,
];
pub const L0_TOTAL_BRICKS: usize = (L0_BRICKS[0] * L0_BRICKS[1] * L0_BRICKS[2]) as usize;
/// `1.6 m` (`16 dm`) probe spacing; 1 L0 brick (`4` probes) = `6.4 m` = exact 1 L1 cell.
pub const L0_SPACING: f32 = 16.0;
pub const L0_MAX_ACTIVE_BRICKS: u32 = 256;

pub const L1_DIMS: [u32; 3] = [64, 20, 64];
/// `6.4 m` (`64 dm`) probe spacing x `20` layers = `128.0 m` (`1280 dm`) vertical coverage.
pub const L1_SPACING: f32 = 64.0;
pub const L1_SLICE_MOD: u32 = 8;

pub const RAYS_PER_PROBE: u32 = 8;
pub const AMBIENT_CUBE_FACES: u32 = 6;
pub const MAX_COMBAT_LIGHTS: usize = 64;

pub const VRAM_BUDGET_BYTES: usize = 18 * 1024 * 1024;
pub const RAY_BUDGET_PER_FRAME: u32 = 233_000;

/// Bit 0: light participates in radiance-cache multi-bounce GI.
pub const COMBAT_LIGHT_FLAG_BOUNCE: f32 = 1.0;
/// Bit 1: light is also represented in `GasParams.energy_sources`.
pub const COMBAT_LIGHT_FLAG_GAS_DUPLICATE: f32 = 2.0;

/// Active brick flag: force EMA `alpha = 1.0` reset on newly scrolled / invalidated brick.
pub const BRICK_FLAG_FORCE_RESET: u32 = 1;
/// Active brick flag: boost EMA responsiveness near dynamic combat flashes or terrain edits.
pub const BRICK_FLAG_COMBAT_BOOST: u32 = 2;

/// Packed 32-byte dynamic combat light (`2 x vec4<f32>`), shared by `tile_lights.wgsl`
/// and `radiance_cache_update.wgsl`.
#[derive(Clone, Copy, Default, Debug, PartialEq, ShaderType)]
pub struct GpuCombatLight {
    /// `xyz` = world position (decimetres), `w` = effective support radius (decimetres, `<= 0` inactive).
    pub pos_radius: Vec4,
    /// `rgb` = linear radiance calibrated for `flux = rgb / (60 + d^2)`, `w` = flags.
    pub color_flags: Vec4,
}

/// Unified 64-slot GPU combat light SSBO (`16 + 64 * 32 = 2,064` bytes).
#[derive(Clone, Copy, Debug, PartialEq, ShaderType)]
pub struct GpuCombatLightBuffer {
    /// `x` = active count (`<= 64`), `y` = spike flag (`1` when bright flash spiked),
    /// `z` = packed peak luminance milli-units, `w` = monotonic counter.
    pub meta: UVec4,
    pub lights: [GpuCombatLight; MAX_COMBAT_LIGHTS],
}

impl Default for GpuCombatLightBuffer {
    fn default() -> Self {
        Self {
            meta: UVec4::ZERO,
            lights: [GpuCombatLight::default(); MAX_COMBAT_LIGHTS],
        }
    }
}

/// CPU-side combat light candidate prior to perceived-irradiance ranking & GPU packing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CombatLightCandidate {
    pub pos: Vec3,
    pub color: Vec3,
    pub radiance: f32,
    pub radius: f32,
    pub born: f32,
    pub flags: f32,
}

/// Main-world snapshot extracted inside `GasInput` each frame (small bounded `<= 64` entries).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CombatLightInput {
    pub lights: Vec<GpuCombatLight>,
    pub generation: u64,
    pub spike_counter: u32,
}

/// Uniform parameters shared between `radiance_cache_update.wgsl` and `voxel_gi.wgsl`.
/// Must match `struct RadianceCacheParams` in `voxel_gi_common.wgsl` field-for-field.
#[derive(Clone, Copy, Default, Debug, PartialEq, ShaderType)]
pub struct RadianceCacheParams {
    pub l0_origin_spacing: Vec4,
    pub l1_origin_spacing: Vec4,
    pub l0_prev_origin: IVec4,
    pub l1_prev_origin: IVec4,
    pub l0_origin_cell: IVec4,
    pub l1_origin_cell: IVec4,
    pub l0_dims_inv: Vec4,
    pub l1_dims_inv: Vec4,
    pub frame_flags: UVec4,
    pub hysteresis: Vec4,
}

/// Total GPU VRAM footprint (textures + buffers) of the 2-cascade radiance cache in bytes.
pub const fn total_vram_bytes() -> usize {
    let bytes_per_texel = 8usize; // Rgba16Float
    let l0_texels = (L0_DIMS[0] * (L0_DIMS[1] * AMBIENT_CUBE_FACES) * L0_DIMS[2]) as usize;
    let l1_texels = (L1_DIMS[0] * (L1_DIMS[1] * AMBIENT_CUBE_FACES) * L1_DIMS[2]) as usize;
    let l0_pair = l0_texels * bytes_per_texel * 2;
    let l1_pair = l1_texels * bytes_per_texel * 2;
    let combat_ssbo = 16 + MAX_COMBAT_LIGHTS * 32;
    let active_bricks_ssbo = (L0_MAX_ACTIVE_BRICKS as usize) * 4;
    let params_ubo = 10 * 16;
    l0_pair + l1_pair + combat_ssbo + active_bricks_ssbo + params_ubo
}

/// Maximum total trace rays dispatched per frame across L0 + L1 cascades.
pub const fn max_rays_per_frame() -> u32 {
    let l0_probes = L0_MAX_ACTIVE_BRICKS * L0_BRICK_SIZE * L0_BRICK_SIZE * L0_BRICK_SIZE;
    let l1_probes = (L1_DIMS[0] * L1_DIMS[1] * L1_DIMS[2]) / L1_SLICE_MOD;
    (l0_probes + l1_probes) * RAYS_PER_PROBE
}

/// Vertical coverage of the L1 far cascade in metres (`10 dm = 1 m`).
pub fn l1_vertical_coverage_meters() -> f32 {
    (L1_DIMS[1] as f32 * L1_SPACING) * 0.1
}

/// Branchless, signed-modulo-free toroidal index for power-of-two cascade axes (`size = 64`).
#[inline]
pub const fn toroidal_coord(world_cell: i32, size: u32) -> u32 {
    debug_assert!(size.is_power_of_two());
    (world_cell as u32) & (size - 1)
}

/// Returns true if `world_cell` was not inside `[prev_origin, prev_origin + dims)` or if reset.
#[inline]
pub fn is_cell_newly_scrolled(
    world_cell: IVec3,
    prev_origin: IVec3,
    dims: [u32; 3],
    full_reset: bool,
) -> bool {
    if full_reset {
        return true;
    }
    let hi = prev_origin + IVec3::new(dims[0] as i32, dims[1] as i32, dims[2] as i32);
    world_cell.x < prev_origin.x
        || world_cell.y < prev_origin.y
        || world_cell.z < prev_origin.z
        || world_cell.x >= hi.x
        || world_cell.y >= hi.y
        || world_cell.z >= hi.z
}

/// Derive a stable focus point near the visible battlefield ground plane for both
/// perspective (pilot/RTS) and orthographic views.
pub fn compute_focus_point(params: &GasParams, camera_pos: Vec3, camera_forward: Vec3) -> Vec3 {
    let ground_y = if params.terrain_wrap.w > 0.0 {
        params.terrain_wrap.w - 1.0
    } else if params.terrain.y > 0.0 {
        params.terrain_origin.y + params.terrain.y * 0.25
    } else {
        16.0
    };
    let mut focus = camera_pos;
    if camera_forward.y < -0.08 && camera_pos.y > ground_y {
        let t = ((ground_y - camera_pos.y) / camera_forward.y).clamp(0.0, 280.0);
        focus = camera_pos + camera_forward * t;
    } else if params.terrain.x > 0.0 && params.terrain.z > 0.0 && camera_pos.length_squared() < 1e-4
    {
        focus = Vec3::new(
            params.terrain_origin.x + params.terrain.x * 0.5,
            ground_y,
            params.terrain_origin.z + params.terrain.z * 0.5,
        );
    }
    if !focus.is_finite() {
        return Vec3::new(0.0, ground_y.max(0.0), 0.0);
    }
    focus
}

/// Snap the L0 near-cascade origin (in L0 probe cells) to whole `4`-probe brick boundaries
/// in XZ and coarse `4`-probe hysteresis steps in Y so terrain hills never thrash Y layers.
pub fn snap_l0_origin(focus: Vec3, prev_origin_cell: Option<IVec3>) -> IVec3 {
    let brick_cells = L0_BRICK_SIZE as i32;
    let half_x = (L0_DIMS[0] / 2) as i32;
    let half_y = (L0_DIMS[1] / 2) as i32;
    let half_z = (L0_DIMS[2] / 2) as i32;
    let wanted_x = (focus.x / L0_SPACING).floor() as i32 - half_x;
    let wanted_z = (focus.z / L0_SPACING).floor() as i32 - half_z;
    let ox = wanted_x.div_euclid(brick_cells) * brick_cells;
    let oz = wanted_z.div_euclid(brick_cells) * brick_cells;

    let wanted_y = ((focus.y / L0_SPACING).floor() as i32 - half_y).max(0);
    let oy = if let Some(prev) = prev_origin_cell {
        let center_y = prev.y + half_y;
        let focus_cell_y = (focus.y / L0_SPACING).floor() as i32;
        if (focus_cell_y - center_y).abs() <= brick_cells {
            prev.y
        } else {
            (wanted_y.div_euclid(brick_cells) * brick_cells).max(0)
        }
    } else {
        (wanted_y.div_euclid(brick_cells) * brick_cells).max(0)
    };
    IVec3::new(ox, oy, oz)
}

/// Snap the L1 far-cascade origin (in L1 probe cells). Vertical origin stays anchored at `0`
/// for all terrain up to `102.4 m` (`1024 dm`) because `20 x 6.4 m = 128 m` covers the entire
/// vertical relief of `Alpine Pass`, `Wind Ridge`, `Quarries`, and `PG v2` without clipping.
pub fn snap_l1_origin(focus: Vec3, prev_origin_cell: Option<IVec3>) -> IVec3 {
    let half_x = (L1_DIMS[0] / 2) as i32;
    let half_y = (L1_DIMS[1] / 2) as i32;
    let half_z = (L1_DIMS[2] / 2) as i32;
    let ox = (focus.x / L1_SPACING).floor() as i32 - half_x;
    let oz = (focus.z / L1_SPACING).floor() as i32 - half_z;
    let oy = if focus.y <= 1024.0 {
        0
    } else {
        let wanted_y = ((focus.y / L1_SPACING).floor() as i32 - half_y).max(0);
        if let Some(prev) = prev_origin_cell {
            if (wanted_y - prev.y).abs() <= 2 {
                prev.y
            } else {
                wanted_y
            }
        } else {
            wanted_y
        }
    };
    IVec3::new(ox, oy, oz)
}

/// Rank dynamic combat lights by perceived irradiance / camera distance (with deterministic
/// tie-breaking) and pack up to `MAX_COMBAT_LIGHTS` (`64`) entries into the GPU SSBO struct.
pub fn rank_and_pack_combat_lights(
    candidates: &[CombatLightCandidate],
    camera_pos: Option<Vec3>,
    spike_counter: u32,
    frame: u32,
) -> GpuCombatLightBuffer {
    let mut ranked: Vec<(f32, &CombatLightCandidate)> = candidates
        .iter()
        .filter(|c| {
            c.pos.is_finite()
                && c.color.is_finite()
                && c.radiance.is_finite()
                && c.radius.is_finite()
                && c.radiance > 0.001
                && c.radius > 0.5
        })
        .map(|c| {
            let peak = c.color.max_element().max(0.0) * c.radiance;
            let dist_sq = camera_pos.map_or(0.0, |cam| cam.distance_squared(c.pos));
            // Perceived screen/field irradiance: brighter + wider + closer to camera win first.
            let support = c.radius.clamp(8.0, 420.0);
            let score = peak * (0.25 + support * 0.02) / (256.0 + dist_sq * 0.08);
            (score, c)
        })
        .collect();

    ranked.sort_by(|(sa, a), (sb, b)| {
        sb.total_cmp(sa)
            .then_with(|| b.radiance.total_cmp(&a.radiance))
            .then_with(|| b.born.total_cmp(&a.born))
            .then_with(|| a.pos.x.to_bits().cmp(&b.pos.x.to_bits()))
            .then_with(|| a.pos.y.to_bits().cmp(&b.pos.y.to_bits()))
            .then_with(|| a.pos.z.to_bits().cmp(&b.pos.z.to_bits()))
    });
    ranked.truncate(MAX_COMBAT_LIGHTS);

    let mut out = GpuCombatLightBuffer::default();
    let mut max_peak = 0.0f32;
    for (idx, (_, c)) in ranked.iter().enumerate() {
        let rgb = (c.color.max(Vec3::ZERO) * c.radiance).min(Vec3::splat(65000.0));
        max_peak = max_peak.max(rgb.max_element());
        out.lights[idx] = GpuCombatLight {
            pos_radius: c.pos.extend(c.radius),
            color_flags: rgb.extend(c.flags),
        };
    }
    out.meta = UVec4::new(
        ranked.len() as u32,
        spike_counter,
        (max_peak * 1000.0).clamp(0.0, u32::MAX as f32) as u32,
        frame,
    );
    out
}

/// Fallback injection from `GasParams.energy_sources` when a standalone viewer or test
/// populates `energy_sources` directly without `blast/combat_lights.rs`.
pub fn pack_fallback_energy_lights(params: &GasParams, buf: &mut GpuCombatLightBuffer) {
    let mut count = (buf.meta.x as usize).min(MAX_COMBAT_LIGHTS);
    if count >= MAX_COMBAT_LIGHTS {
        return;
    }
    let src_count = (params.energy_count.x.max(0.0) as usize).min(super::ENERGY_SOURCES);
    for src in &params.energy_sources[..src_count] {
        if count >= MAX_COMBAT_LIGHTS {
            break;
        }
        if src.energy.w <= 0.0 && src.beam.w <= 0.0 {
            continue;
        }
        let pos = if src.energy.w > 0.0 {
            src.energy.truncate()
        } else {
            src.beam.truncate()
        };
        let mut strength = if src.energy.w > 0.0 {
            1.0
        } else {
            src.beam.w * src.beam.w
        };
        if src.weapon.x > 2.5 {
            strength = src.energy.w;
        }
        if strength <= 0.001 {
            continue;
        }
        let tint = if src.weapon.x > 2.5 {
            if src.control.w > 0.5 {
                src.control.truncate() * 1.8
            } else {
                Vec3::new(1.8, 0.95, 0.32)
            }
        } else if src.weapon.x > 1.5 {
            Vec3::new(1.1, 0.45, 2.0)
        } else {
            Vec3::new(0.65, 1.0, 1.9)
        };
        let radius = if src.weapon.x > 4.5 {
            src.weapon.z.max(16.0)
        } else if src.weapon.x > 3.5 {
            30.0
        } else if src.weapon.x > 2.5 {
            280.0
        } else {
            95.0
        };
        // Avoid duplicating a light already present at the same spot.
        if buf.lights[..count]
            .iter()
            .any(|l| l.pos_radius.truncate().distance_squared(pos) < 16.0)
        {
            continue;
        }
        buf.lights[count] = GpuCombatLight {
            pos_radius: pos.extend(radius),
            color_flags: (tint * (strength * 125.0)).extend(
                COMBAT_LIGHT_FLAG_BOUNCE + COMBAT_LIGHT_FLAG_GAS_DUPLICATE,
            ),
        };
        count += 1;
    }
    buf.meta.x = count as u32;
}

/// Select up to `L0_MAX_ACTIVE_BRICKS` (`256`) L0 `4x4x4` bricks to trace this frame,
/// prioritizing: (1) newly scrolled / reset bricks, (2) terrain-edit dirty bricks,
/// (3) bricks within combat-light radius, (4) oldest / closest-to-focus bricks.
#[allow(clippy::too_many_arguments)]
pub fn select_active_l0_bricks(
    origin_cell: IVec3,
    prev_origin_cell: IVec3,
    full_reset: bool,
    focus: Vec3,
    combat_lights: &GpuCombatLightBuffer,
    dirty_world_aabb: Option<(Vec3, Vec3)>,
    brick_ages: &mut [u16; L0_TOTAL_BRICKS],
    out_bricks: &mut Vec<u32>,
) {
    out_bricks.clear();
    let brick_world = L0_SPACING * L0_BRICK_SIZE as f32;
    let light_count = (combat_lights.meta.x as usize).min(MAX_COMBAT_LIGHTS);

    let mut scored: Vec<(u32, usize, u32)> = Vec::with_capacity(L0_TOTAL_BRICKS);
    for bz in 0..L0_BRICKS[2] {
        for by in 0..L0_BRICKS[1] {
            for bx in 0..L0_BRICKS[0] {
                let local_min = IVec3::new(
                    (bx * L0_BRICK_SIZE) as i32,
                    (by * L0_BRICK_SIZE) as i32,
                    (bz * L0_BRICK_SIZE) as i32,
                );
                let world_min_cell = origin_cell + local_min;
                let world_max_cell = world_min_cell + IVec3::splat(L0_BRICK_SIZE as i32 - 1);
                let newly_scrolled = full_reset
                    || is_cell_newly_scrolled(world_min_cell, prev_origin_cell, L0_DIMS, false)
                    || is_cell_newly_scrolled(world_max_cell, prev_origin_cell, L0_DIMS, false);

                let bmin = world_min_cell.as_vec3() * L0_SPACING;
                let bmax = bmin + Vec3::splat(brick_world);
                let bcenter = (bmin + bmax) * 0.5;

                let tx = (world_min_cell.x.div_euclid(L0_BRICK_SIZE as i32) as u32) & (L0_BRICKS[0] - 1);
                let tz = (world_min_cell.z.div_euclid(L0_BRICK_SIZE as i32) as u32) & (L0_BRICKS[2] - 1);
                let slot = (tx + L0_BRICKS[0] * (by + L0_BRICKS[1] * tz)) as usize;
                let age = if newly_scrolled {
                    u16::MAX
                } else {
                    brick_ages[slot] = brick_ages[slot].saturating_add(1);
                    brick_ages[slot]
                };

                let terrain_dirty = dirty_world_aabb.is_some_and(|(dlo, dhi)| {
                    bmax.x >= dlo.x - 16.0
                        && bmin.x <= dhi.x + 16.0
                        && bmax.y >= dlo.y - 16.0
                        && bmin.y <= dhi.y + 16.0
                        && bmax.z >= dlo.z - 16.0
                        && bmin.z <= dhi.z + 16.0
                });

                let mut combat_near = false;
                for l in &combat_lights.lights[..light_count] {
                    let r = l.pos_radius.w;
                    if r <= 0.5 {
                        continue;
                    }
                    let closest = l.pos_radius.truncate().clamp(bmin, bmax);
                    if closest.distance_squared(l.pos_radius.truncate()) < r * r {
                        combat_near = true;
                        break;
                    }
                }

                let dist_band = (bcenter.distance(focus) / brick_world)
                    .clamp(0.0, 31.0) as u32;
                let proximity_bonus = 31u32.saturating_sub(dist_band);

                let mut priority = (age.min(255) as u32) * 32 + proximity_bonus;
                let mut flags = 0u32;
                if newly_scrolled {
                    priority += 1_000_000;
                    flags |= BRICK_FLAG_FORCE_RESET;
                } else {
                    if terrain_dirty {
                        priority += 500_000;
                        flags |= BRICK_FLAG_COMBAT_BOOST;
                    }
                    if combat_near {
                        priority += 250_000;
                        flags |= BRICK_FLAG_COMBAT_BOOST;
                    }
                }

                let packed = (bx & 0xff)
                    | ((by & 0xff) << 8)
                    | ((bz & 0xff) << 16)
                    | ((flags & 0xff) << 24);
                scored.push((priority, slot, packed));
            }
        }
    }

    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    let take_n = scored.len().min(L0_MAX_ACTIVE_BRICKS as usize);
    for &(_, slot, packed) in &scored[..take_n] {
        brick_ages[slot] = 0;
        out_bricks.push(packed);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SceneResetKey {
    generation: u64,
    terrain_valid: bool,
    terrain_dims_bits: [u32; 3],
    distant_bounds_bits: [u32; 3],
    mood_tier: u8,
    survey_ptr: usize,
}

impl SceneResetKey {
    fn from_input(input: &GasInput) -> Self {
        Self {
            generation: input.combat_lights.generation,
            terrain_valid: input.terrain_valid,
            terrain_dims_bits: [
                input.params.terrain.x.to_bits(),
                input.params.terrain.y.to_bits(),
                input.params.terrain.z.to_bits(),
            ],
            distant_bounds_bits: [
                input.params.distant_bounds.x.to_bits(),
                input.params.distant_bounds.y.to_bits(),
                input.params.distant_bounds.z.to_bits(),
            ],
            mood_tier: input.params.world_quality.z.round().clamp(0.0, 255.0) as u8,
            survey_ptr: input
                .ground_survey
                .as_ref()
                .map_or(0, |s| Arc::as_ptr(s) as usize),
        }
    }
}

#[derive(Resource)]
pub(crate) struct RadianceCacheShaders {
    pub update: Handle<Shader>,
}

/// Bind group layout for `radiance_cache_update.wgsl`.
/// Strictly `5/16` sampled textures, `2/4` storage textures, `5/8` storage buffers.
pub(crate) fn update_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "radiance cache update",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (3, uniform_buffer::<GasParams>(false)),
                (5, storage_buffer_read_only::<Vec<u32>>(false)),
                (7, storage_buffer_read_only::<Vec<u32>>(false)),
                (11, uniform_buffer::<GpuLights>(true)),
                (13, storage_buffer_read_only::<GpuCombatLightBuffer>(false)),
                (14, storage_buffer_read_only::<Vec<u32>>(false)),
                (35, texture_2d(TextureSampleType::Float { filterable: true })),
                (36, texture_cube(TextureSampleType::Float { filterable: true })),
                (37, sampler(SamplerBindingType::Filtering)),
                (38, uniform_buffer::<WorldSky>(false)),
                (40, texture_2d(TextureSampleType::Float { filterable: true })),
                (41, storage_buffer_read_only::<Vec<u32>>(false)),
                (42, texture_3d(TextureSampleType::Float { filterable: true })),
                (43, texture_3d(TextureSampleType::Float { filterable: true })),
                (44, sampler(SamplerBindingType::Filtering)),
                (
                    45,
                    texture_storage_3d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
                (
                    46,
                    texture_storage_3d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
                (47, uniform_buffer::<RadianceCacheParams>(false)),
            ),
        ),
    )
}

fn create_cascade_texture(
    device: &RenderDevice,
    label: &'static str,
    dims: [u32; 3],
    storage_write: bool,
) -> (Texture, TextureView) {
    let mut usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC;
    if storage_write {
        usage |= TextureUsages::STORAGE_BINDING;
    }
    let tex = device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: dims[0],
            height: dims[1] * AMBIENT_CUBE_FACES,
            depth_or_array_layers: dims[2],
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rgba16Float,
        usage,
        view_formats: &[],
    });
    let view = tex.create_view(&TextureViewDescriptor {
        label: Some(label),
        dimension: Some(TextureViewDimension::D3),
        ..default()
    });
    (tex, view)
}

#[derive(Resource)]
pub(crate) struct RadianceCache {
    layout: BindGroupLayoutDescriptor,
    invalidate_l0_pipe: CachedComputePipelineId,
    invalidate_l1_pipe: CachedComputePipelineId,
    update_l0_pipe: CachedComputePipelineId,
    update_l1_pipe: CachedComputePipelineId,
    l0_curr_tex: Texture,
    pub l0_curr_view: TextureView,
    l0_prev_tex: Texture,
    l0_prev_view: TextureView,
    l1_curr_tex: Texture,
    pub l1_curr_view: TextureView,
    l1_prev_tex: Texture,
    l1_prev_view: TextureView,
    pub toroidal_sampler: Sampler,
    pub params_uniform: UniformBuffer<RadianceCacheParams>,
    pub combat_lights_buf: Buffer,
    active_bricks_buf: Buffer,
    cached_update_group: Option<([TextureViewId; 7], [BufferId; 9], BindGroup)>,
    l0_origin_cell: Option<IVec3>,
    l1_origin_cell: Option<IVec3>,
    l0_needs_invalidate: bool,
    l1_needs_invalidate: bool,
    active_brick_count: u32,
    brick_ages: [u16; L0_TOTAL_BRICKS],
    scratch_bricks: Vec<u32>,
    last_scene_key: Option<SceneResetKey>,
    last_spike_counter: u32,
    frame_index: u32,
    pub active_combat_lights: u32,
    pub enabled: bool,
    pub ready: bool,
    updated_this_frame: bool,
}

pub(crate) fn init(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    shaders: Res<RadianceCacheShaders>,
) {
    let layout = update_layout();
    let make_pipe = |label: &'static str, entry: &'static str| {
        cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some(label.into()),
            layout: vec![layout.clone()],
            shader: shaders.update.clone(),
            entry_point: Some(entry.into()),
            ..default()
        })
    };
    let invalidate_l0_pipe = make_pipe("radiance cache invalidate l0", "invalidate_l0");
    let invalidate_l1_pipe = make_pipe("radiance cache invalidate l1", "invalidate_l1");
    let update_l0_pipe = make_pipe("radiance cache update l0", "update_l0");
    let update_l1_pipe = make_pipe("radiance cache update l1", "update_l1");

    let (l0_curr_tex, l0_curr_view) =
        create_cascade_texture(&device, "radiance cache L0 curr", L0_DIMS, true);
    let (l0_prev_tex, l0_prev_view) =
        create_cascade_texture(&device, "radiance cache L0 prev", L0_DIMS, false);
    let (l1_curr_tex, l1_curr_view) =
        create_cascade_texture(&device, "radiance cache L1 curr", L1_DIMS, true);
    let (l1_prev_tex, l1_prev_view) =
        create_cascade_texture(&device, "radiance cache L1 prev", L1_DIMS, false);

    // Toroidal Repeat in U (X) and W (Z), ClampToEdge in V (6 stacked Ambient Cube Y bands).
    let toroidal_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("radiance cache toroidal linear"),
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::ClampToEdge,
        address_mode_w: AddressMode::Repeat,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        mipmap_filter: MipmapFilterMode::Nearest,
        ..default()
    });

    let mut params_uniform = UniformBuffer::from(RadianceCacheParams::default());
    params_uniform.write_buffer(&device, &queue);

    let mut combat_buf_enc = encase::StorageBuffer::new(Vec::new());
    combat_buf_enc
        .write(&GpuCombatLightBuffer::default())
        .expect("encode default combat light buffer");
    let combat_bytes = combat_buf_enc.into_inner();
    let combat_lights_buf = device.create_buffer(&BufferDescriptor {
        label: Some("combat lights 64-slot ssbo"),
        size: combat_bytes.len().max(2064) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&combat_lights_buf, 0, &combat_bytes);

    let active_bricks_buf = device.create_buffer(&BufferDescriptor {
        label: Some("radiance cache active L0 bricks"),
        size: (L0_MAX_ACTIVE_BRICKS as u64) * 4,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    commands.insert_resource(RadianceCache {
        layout,
        invalidate_l0_pipe,
        invalidate_l1_pipe,
        update_l0_pipe,
        update_l1_pipe,
        l0_curr_tex,
        l0_curr_view,
        l0_prev_tex,
        l0_prev_view,
        l1_curr_tex,
        l1_curr_view,
        l1_prev_tex,
        l1_prev_view,
        toroidal_sampler,
        params_uniform,
        combat_lights_buf,
        active_bricks_buf,
        cached_update_group: None,
        l0_origin_cell: None,
        l1_origin_cell: None,
        l0_needs_invalidate: true,
        l1_needs_invalidate: true,
        active_brick_count: 0,
        brick_ages: [u16::MAX; L0_TOTAL_BRICKS],
        scratch_bricks: Vec::with_capacity(L0_MAX_ACTIVE_BRICKS as usize),
        last_scene_key: None,
        last_spike_counter: 0,
        frame_index: 0,
        active_combat_lights: 0,
        enabled: false,
        ready: false,
        updated_this_frame: false,
    });
}

fn terrain_patches_world_aabb(input: &GasInput) -> Option<(Vec3, Vec3)> {
    if input.patches.is_empty() || input.window.dims.contains(&0) {
        return None;
    }
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;
    // Sample start & end of up to 32 dirty spans for O(1) brick-dirty wake-up.
    let stride = (input.patches.len() / 32).max(1);
    for span in input.patches.iter().step_by(stride) {
        for word_idx in [span.start, span.end.saturating_sub(1)] {
            let vox = word_idx * 8;
            if vox < input.window.words() * 8 {
                let p = input.window.position(vox);
                let pf = Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
                lo = lo.min(pf);
                hi = hi.max(pf + Vec3::new(8.0, 1.0, 1.0));
                any = true;
            }
        }
    }
    any.then_some((lo, hi))
}

/// Runs in `RenderSystems::PrepareAssets` strictly before `check_views_need_specialization`,
/// `upload_light_probes`, and `prepare_view_bind_groups`:
/// updates clipmap origins, packs the 64-slot `CombatLight` SSBO, selects `<= 256` active L0
/// bricks, and attaches the live L1 toroidal clipmap to Bevy PBR's `IrradianceVolume` hook.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    mut commands: Commands,
    mut rc: ResMut<RadianceCache>,
    input: Res<GasInput>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut views: Query<
        (
            Entity,
            &ExtractedView,
            &ExtractedCamera,
            Option<&mut RenderViewLightProbes<IrradianceVolume>>,
        ),
        With<GasCamera>,
    >,
) {
    rc.updated_this_frame = false;

    let enabled = input.terrain_valid
        && input.params.world_quality.x > 0.5
        && input.params.world_quality.z > 0.5
        && (input.params.look.y as u32) == 0;
    rc.enabled = enabled;

    let scene_key = SceneResetKey::from_input(&input);
    let scene_changed = rc.last_scene_key != Some(scene_key);
    if scene_changed {
        rc.last_scene_key = Some(scene_key);
        rc.l0_origin_cell = None;
        rc.l1_origin_cell = None;
        rc.ready = false;
        rc.brick_ages.fill(u16::MAX);
    }

    // Derive camera pose from the primary GasCamera view (if present).
    let mut cam_pos = input.params.camera.truncate();
    let mut cam_fwd = Vec3::NEG_Y;
    let mut has_gas_view = false;
    for (_, view, _, _) in &views {
        cam_pos = view.world_from_view.translation();
        cam_fwd = (-view.world_from_view.back().as_vec3()).normalize_or_zero();
        has_gas_view = true;
        break;
    }

    // Pack the unified 64-slot CombatLight SSBO (explicit combat lights + fallback energy_sources).
    let mut combat_buf = GpuCombatLightBuffer::default();
    let count = input.combat_lights.lights.len().min(MAX_COMBAT_LIGHTS);
    combat_buf.lights[..count].copy_from_slice(&input.combat_lights.lights[..count]);
    let spike = u32::from(input.combat_lights.spike_counter != rc.last_spike_counter);
    rc.last_spike_counter = input.combat_lights.spike_counter;
    combat_buf.meta = UVec4::new(count as u32, spike, 0, rc.frame_index);
    if (input.params.look.y as u32) == 0 {
        pack_fallback_energy_lights(&input.params, &mut combat_buf);
    }
    rc.active_combat_lights = combat_buf.meta.x;

    let mut enc = encase::StorageBuffer::new(Vec::new());
    if enc.write(&combat_buf).is_ok() {
        queue.write_buffer(&rc.combat_lights_buf, 0, &enc.into_inner());
    }

    let focus = compute_focus_point(&input.params, cam_pos, cam_fwd);
    let next_l0 = snap_l0_origin(focus, rc.l0_origin_cell);
    let next_l1 = snap_l1_origin(focus, rc.l1_origin_cell);

    let (l0_prev, l0_reset) = match rc.l0_origin_cell {
        None => (next_l0, true),
        Some(prev) => {
            let delta = (next_l0 - prev).abs();
            let reset = delta.y != 0
                || delta.x >= L0_DIMS[0] as i32
                || delta.z >= L0_DIMS[2] as i32;
            (prev, reset)
        }
    };
    let (l1_prev, l1_reset) = match rc.l1_origin_cell {
        None => (next_l1, true),
        Some(prev) => {
            let delta = (next_l1 - prev).abs();
            let reset = delta.y != 0
                || delta.x >= L1_DIMS[0] as i32
                || delta.z >= L1_DIMS[2] as i32;
            (prev, reset)
        }
    };

    rc.l0_needs_invalidate = l0_reset || l0_prev != next_l0;
    rc.l1_needs_invalidate = l1_reset || l1_prev != next_l1;
    rc.l0_origin_cell = Some(next_l0);
    rc.l1_origin_cell = Some(next_l1);

    let dirty_aabb = terrain_patches_world_aabb(&input);
    let mut brick_ages = rc.brick_ages;
    let mut scratch = std::mem::take(&mut rc.scratch_bricks);
    select_active_l0_bricks(
        next_l0,
        l0_prev,
        l0_reset,
        focus,
        &combat_buf,
        dirty_aabb,
        &mut brick_ages,
        &mut scratch,
    );
    rc.brick_ages = brick_ages;
    rc.active_brick_count = scratch.len().min(L0_MAX_ACTIVE_BRICKS as usize) as u32;
    if !scratch.is_empty() {
        queue.write_buffer(&rc.active_bricks_buf, 0, super::le_bytes(&scratch).as_ref());
    }
    rc.scratch_bricks = scratch;

    let l0_world_origin = next_l0.as_vec3() * L0_SPACING;
    let l1_world_origin = next_l1.as_vec3() * L1_SPACING;
    let l1_extent = Vec3::new(
        L1_DIMS[0] as f32 * L1_SPACING,
        L1_DIMS[1] as f32 * L1_SPACING,
        L1_DIMS[2] as f32 * L1_SPACING,
    );
    let pbr_hook_active = enabled && rc.ready && has_gas_view;
    let slice_phase = rc.frame_index & (L1_SLICE_MOD - 1);

    let params = RadianceCacheParams {
        l0_origin_spacing: l0_world_origin.extend(L0_SPACING),
        l1_origin_spacing: l1_world_origin.extend(L1_SPACING),
        l0_prev_origin: l0_prev.extend(i32::from(l0_reset)),
        l1_prev_origin: l1_prev.extend(i32::from(l1_reset)),
        l0_origin_cell: next_l0.extend(rc.active_brick_count as i32),
        l1_origin_cell: next_l1.extend(slice_phase as i32),
        l0_dims_inv: Vec4::new(
            L0_DIMS[0] as f32,
            L0_DIMS[1] as f32,
            L0_DIMS[2] as f32,
            1.0 / (L0_DIMS[0] as f32 * L0_SPACING),
        ),
        l1_dims_inv: Vec4::new(
            L1_DIMS[0] as f32,
            L1_DIMS[1] as f32,
            L1_DIMS[2] as f32,
            1.0 / (L1_DIMS[0] as f32 * L1_SPACING),
        ),
        frame_flags: UVec4::new(
            u32::from(enabled && rc.ready),
            rc.frame_index,
            input.combat_lights.spike_counter,
            u32::from(pbr_hook_active),
        ),
        hysteresis: Vec4::new(0.12, 0.10, 0.42, 0.82),
    };
    rc.params_uniform.set(params);
    rc.params_uniform.write_buffer(&device, &queue);

    // Attach the live L1 toroidal clipmap to every GasCamera view for Bevy PBR
    // (`StandardMaterial`, `ArmorMaterial`, `FoliageExt`) through `@group(1) @binding(3..4)`.
    for (view_entity, _, camera, existing_probes) in &mut views {
        let exp = camera.exposure.max(1e-6);
        let live = LiveClipmapIrradianceVolume {
            texture_view: rc.l1_curr_view.clone(),
            sampler: rc.toroidal_sampler.clone(),
            origin: l1_world_origin,
            extent: l1_extent,
            // Convert exposed radiance cache units back to Bevy PBR's pre-exposure units,
            // balanced cleanly (`0.55`) with near-field L0 composite contribution.
            intensity: if pbr_hook_active { 0.55 / exp } else { 0.0 },
        };
        if let Some(mut probes) = existing_probes {
            probes.set_live_clipmap(Some(live));
        } else {
            commands
                .entity(view_entity)
                .insert(RenderViewLightProbes::<IrradianceVolume>::with_live_clipmap(live));
        }
    }

    rc.frame_index = rc.frame_index.wrapping_add(1);
}

/// Encode the per-frame 2-cascade radiance cache update (`copy curr->prev`, optional scroll
/// invalidation, brick-sparse L0 update `<= 256` bricks, round-robin `1/8` L1 slice update).
/// Runs inside `shade_terrain` strictly before `voxel_gi` and `main_opaque_pass_3d`.
#[allow(clippy::too_many_arguments)]
pub(super) fn encode_update(
    ctx: &mut RenderContext,
    rc: &mut RadianceCache,
    pipeline: &mut Pipeline,
    cache: &PipelineCache,
    queue: &RenderQueue,
    fallback: &FallbackImage,
    lights: &LightMeta,
    offset: &ViewLightsUniformOffset,
    camera: &ExtractedCamera,
    atmosphere: Option<&ExtractedAtmosphere>,
    luts: Option<&AtmosphereTextures>,
    environment: Option<&RenderEnvironmentMap>,
) {
    if !rc.enabled || rc.updated_this_frame {
        return;
    }
    let (Some(inv_l0), Some(inv_l1), Some(upd_l0), Some(upd_l1)) = (
        cache.get_compute_pipeline(rc.invalidate_l0_pipe),
        cache.get_compute_pipeline(rc.invalidate_l1_pipe),
        cache.get_compute_pipeline(rc.update_l0_pipe),
        cache.get_compute_pipeline(rc.update_l1_pipe),
    ) else {
        return;
    };
    let (Some(u_buf), Some(lights_buf), Some(rc_buf)) = (
        pipeline.uniform.buffer().cloned(),
        lights.view_gpu_lights.buffer(),
        rc.params_uniform.buffer().cloned(),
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
        pipeline
            .terrain_sky
            .write_buffer(ctx.render_device(), queue);
    }
    let Some(sky_buf) = pipeline.terrain_sky.buffer().cloned() else {
        return;
    };

    let transmission =
        luts.map_or(&fallback.d2.texture_view, |v| &v.transmittance_lut.default_view);
    let irradiance =
        environment.map_or(&fallback.cube.texture_view, |v| &v.diffuse_map.texture_view);

    let tex_key = [
        transmission.id(),
        irradiance.id(),
        pipeline.clouds.0.id(),
        rc.l0_prev_view.id(),
        rc.l1_prev_view.id(),
        rc.l0_curr_view.id(),
        rc.l1_curr_view.id(),
    ];
    let buf_key = [
        u_buf.id(),
        pipeline.terrain.id(),
        pipeline.bricks.buffer.id(),
        lights_buf.id(),
        rc.combat_lights_buf.id(),
        rc.active_bricks_buf.id(),
        sky_buf.id(),
        pipeline.distant_mip.buffer.id(),
        rc_buf.id(),
    ];

    if rc
        .cached_update_group
        .as_ref()
        .is_none_or(|(tk, bk, _)| *tk != tex_key || *bk != buf_key)
    {
        let bg = ctx.render_device().create_bind_group(
            "radiance cache update",
            &cache.get_bind_group_layout(&rc.layout),
            &[
                super::bg_entry(3, pipeline.uniform.binding().unwrap()),
                super::bg_entry(5, pipeline.terrain.as_entire_binding()),
                super::bg_entry(7, pipeline.bricks.buffer.as_entire_binding()),
                super::bg_entry(11, lights.view_gpu_lights.binding().unwrap()),
                super::bg_entry(13, rc.combat_lights_buf.as_entire_binding()),
                super::bg_entry(14, rc.active_bricks_buf.as_entire_binding()),
                super::bg_entry(35, transmission),
                super::bg_entry(36, irradiance),
                super::bg_entry(37, &pipeline.sky_filter),
                super::bg_entry(38, pipeline.terrain_sky.binding().unwrap()),
                super::bg_entry(40, &pipeline.clouds.0),
                super::bg_entry(41, pipeline.distant_mip.buffer.as_entire_binding()),
                super::bg_entry(42, &rc.l0_prev_view),
                super::bg_entry(43, &rc.l1_prev_view),
                super::bg_entry(44, &rc.toroidal_sampler),
                super::bg_entry(45, &rc.l0_curr_view),
                super::bg_entry(46, &rc.l1_curr_view),
                super::bg_entry(47, rc.params_uniform.binding().unwrap()),
            ],
        );
        rc.cached_update_group = Some((tex_key, buf_key, bg));
    }
    let (_, _, group) = rc
        .cached_update_group
        .as_ref()
        .expect("cached radiance cache update bind group");

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "radiance-cache");

    // 1. Snapshot curr -> prev so read-only trilinear multi-bounce & 1:1 EMA history never hazard.
    ctx.command_encoder().copy_texture_to_texture(
        rc.l0_curr_tex.as_image_copy(),
        rc.l0_prev_tex.as_image_copy(),
        Extent3d {
            width: L0_DIMS[0],
            height: L0_DIMS[1] * AMBIENT_CUBE_FACES,
            depth_or_array_layers: L0_DIMS[2],
        },
    );
    ctx.command_encoder().copy_texture_to_texture(
        rc.l1_curr_tex.as_image_copy(),
        rc.l1_prev_tex.as_image_copy(),
        Extent3d {
            width: L1_DIMS[0],
            height: L1_DIMS[1] * AMBIENT_CUBE_FACES,
            depth_or_array_layers: L1_DIMS[2],
        },
    );

    // 2. Seed newly scrolled toroidal border slabs / full reset cleanly before ray updates.
    if rc.l0_needs_invalidate || rc.l1_needs_invalidate {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("radiance cache scroll invalidation"),
                timestamp_writes: None,
            });
        pass.set_bind_group(0, group, &[offset.offset]);
        if rc.l0_needs_invalidate {
            pass.set_pipeline(inv_l0);
            pass.dispatch_workgroups(
                L0_DIMS[0].div_ceil(4),
                L0_DIMS[1].div_ceil(4),
                L0_DIMS[2].div_ceil(4),
            );
        }
        if rc.l1_needs_invalidate {
            pass.set_pipeline(inv_l1);
            pass.dispatch_workgroups(
                L1_DIMS[0].div_ceil(4),
                L1_DIMS[1].div_ceil(4),
                L1_DIMS[2].div_ceil(4),
            );
        }
    }

    // 3. Brick-sparse L0 update (<= 256 bricks x 64 probes x 8 rays) + 1/8 L1 slice update.
    {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("radiance cache multi-bounce update"),
                timestamp_writes: None,
            });
        pass.set_bind_group(0, group, &[offset.offset]);
        if rc.active_brick_count > 0 {
            pass.set_pipeline(upd_l0);
            pass.dispatch_workgroups(rc.active_brick_count.min(L0_MAX_ACTIVE_BRICKS), 1, 1);
        }
        pass.set_pipeline(upd_l1);
        pass.dispatch_workgroups(
            L1_DIMS[0].div_ceil(8),
            L1_DIMS[1].div_ceil(4),
            (L1_DIMS[2] / L1_SLICE_MOD).div_ceil(2),
        );
    }

    span.end(ctx.command_encoder());
    rc.l0_needs_invalidate = false;
    rc.l1_needs_invalidate = false;
    rc.ready = true;
    rc.updated_this_frame = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gas::shadows;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn vram_ray_budget_and_128m_l1_vertical_coverage() {
        let vram = total_vram_bytes();
        assert!(
            vram <= VRAM_BUDGET_BYTES,
            "Radiance cache VRAM {vram} bytes ({:.2} MiB) exceeded 18 MiB budget",
            vram as f64 / (1024.0 * 1024.0)
        );
        // Double-buffered L0 (6.00 MiB) + L1 (7.50 MiB) + tiny SSBOs/UBO ~= 13.50 MiB.
        assert!(vram >= 13 * 1024 * 1024 && vram <= 14 * 1024 * 1024);

        let rays = max_rays_per_frame();
        assert_eq!(rays, 212_992);
        assert!(
            rays <= RAY_BUDGET_PER_FRAME && rays <= 250_000,
            "Radiance cache rays/frame ({rays}) exceeded budget"
        );

        // Full 128 m vertical height (6.4 m x 20 layers = 128.0 m = 1280 dm).
        assert!((l1_vertical_coverage_meters() - 128.0).abs() < 1e-4);
        assert_eq!(L1_DIMS[1], 20);
        assert_eq!(L1_SPACING, 64.0);
        assert_eq!(L0_BRICK_SIZE, 4);
        assert_eq!(L0_MAX_ACTIVE_BRICKS, 256);
    }

    #[test]
    fn clipmap_snapping_hysteresis_and_alpine_vertical_no_clip() {
        // L0 snaps XZ to 4-probe bricks (`64 dm`) and keeps Y hysteresis (`+-4` probes = `+-64 dm`).
        let o0 = snap_l0_origin(Vec3::new(500.0, 140.0, 700.0), None);
        assert_eq!(o0.x.rem_euclid(L0_BRICK_SIZE as i32), 0);
        assert_eq!(o0.y.rem_euclid(L0_BRICK_SIZE as i32), 0);
        assert_eq!(o0.z.rem_euclid(L0_BRICK_SIZE as i32), 0);

        // Small vertical hill movement (+32 dm = +2 probes) keeps Y origin frozen (zero thrash).
        let o1 = snap_l0_origin(Vec3::new(510.0, 172.0, 710.0), Some(o0));
        assert_eq!(o1.y, o0.y, "small vertical hill should not shift L0 Y origin");

        // Large vertical climb (+160 dm = +10 probes) moves Y origin cleanly to brick multiple.
        let o2 = snap_l0_origin(Vec3::new(510.0, 320.0, 710.0), Some(o0));
        assert!(o2.y > o0.y);
        assert_eq!(o2.y.rem_euclid(L0_BRICK_SIZE as i32), 0);

        // L1 stays anchored at y = 0 across Alpine Pass / Wind Ridge / PG v2 heights (0..1024 dm),
        // covering full 0..1280 dm (128 m) without clipping or vertical invalidation!
        for y in [0.0f32, 64.0, 280.0, 420.0, 760.0, 1024.0] {
            let l1 = snap_l1_origin(Vec3::new(2400.0, y, 3100.0), None);
            assert_eq!(l1.y, 0, "L1 origin.y must remain 0 at height {y} dm");
            let y_hi = l1.y as f32 * L1_SPACING + L1_DIMS[1] as f32 * L1_SPACING;
            assert!(y_hi >= 1280.0 && y <= y_hi, "L1 must cover 0..128 m cleanly");
        }
    }

    #[test]
    fn toroidal_wrapping_and_scroll_invalidation_exactness() {
        // Negative and positive coordinates wrap identically to Euclidean mod 64 without signed %.
        for c in -200..=200i32 {
            assert_eq!(toroidal_coord(c, 64), c.rem_euclid(64) as u32);
        }

        // Scrolling +4 cells along X invalidates ONLY the 4 newly entered X slabs and keeps the 60 surviving slabs.
        let prev = IVec3::new(100, 0, 200);
        let curr = IVec3::new(104, 0, 200);
        let mut kept = 0usize;
        let mut invalidated = 0usize;
        for lz in 0..L0_DIMS[2] as i32 {
            for ly in 0..L0_DIMS[1] as i32 {
                for lx in 0..L0_DIMS[0] as i32 {
                    let wc = curr + IVec3::new(lx, ly, lz);
                    if is_cell_newly_scrolled(wc, prev, L0_DIMS, false) {
                        invalidated += 1;
                        assert!(lx >= 60, "only new +X slabs [60..64) should invalidate");
                    } else {
                        kept += 1;
                        assert!(lx < 60);
                    }
                }
            }
        }
        assert_eq!(invalidated, (4 * L0_DIMS[1] * L0_DIMS[2]) as usize);
        assert_eq!(kept, (60 * L0_DIMS[1] * L0_DIMS[2]) as usize);

        // Brick-sparse active selector prioritizes all newly scrolled bricks and stays <= 256!
        let mut ages = [0u16; L0_TOTAL_BRICKS];
        let mut selected = Vec::new();
        select_active_l0_bricks(
            curr,
            prev,
            false,
            curr.as_vec3() * L0_SPACING + Vec3::splat(512.0),
            &GpuCombatLightBuffer::default(),
            None,
            &mut ages,
            &mut selected,
        );
        assert_eq!(selected.len(), L0_MAX_ACTIVE_BRICKS as usize);
        let reset_bricks = selected
            .iter()
            .filter(|&&p| ((p >> 24) & BRICK_FLAG_FORCE_RESET) != 0)
            .count();
        // 1 newly scrolled X brick slab = 1 * 4 * 16 = 64 bricks, all prioritized at front!
        assert_eq!(reset_bricks, (L0_BRICKS[1] * L0_BRICKS[2]) as usize);
        for &p in &selected[..reset_bricks] {
            assert_eq!(p & 0xff, L0_BRICKS[0] - 1, "scrolled brick must be on +X edge");
            assert_ne!((p >> 24) & BRICK_FLAG_FORCE_RESET, 0);
        }
    }

    #[test]
    fn combat_light_64_slot_ranking_packing_and_determinism() {
        let cam = Vec3::new(500.0, 120.0, 500.0);
        let mut candidates = Vec::new();
        // Push 96 competing dynamic combat lights: far dim lights + near bright blasts.
        for i in 0..80usize {
            candidates.push(CombatLightCandidate {
                pos: Vec3::new(1800.0 + i as f32 * 10.0, 20.0, 1800.0),
                color: Vec3::new(1.0, 0.56, 0.16),
                radiance: 80.0 + i as f32,
                radius: 45.0,
                born: 1.0 + i as f32 * 0.01,
                flags: COMBAT_LIGHT_FLAG_BOUNCE,
            });
        }
        for i in 0..16usize {
            candidates.push(CombatLightCandidate {
                pos: Vec3::new(480.0 + i as f32 * 4.0, 24.0, 510.0),
                color: Vec3::new(0.24, 0.86, 1.0),
                radiance: 900.0 + i as f32 * 25.0,
                radius: 120.0,
                born: 2.0,
                flags: COMBAT_LIGHT_FLAG_BOUNCE,
            });
        }

        let packed_a = rank_and_pack_combat_lights(&candidates, Some(cam), 3, 42);
        let packed_b = rank_and_pack_combat_lights(&candidates, Some(cam), 3, 42);
        assert_eq!(packed_a, packed_b, "ranking must be strictly deterministic");
        assert_eq!(packed_a.meta.x, MAX_COMBAT_LIGHTS as u32);
        assert_eq!(packed_a.meta.y, 3);
        assert_eq!(packed_a.meta.w, 42);
        // All 16 near bright plasma blasts must claim top slots 0..16 ahead of far dim lights!
        for slot in 0..16 {
            let p = packed_a.lights[slot].pos_radius;
            assert!(
                p.x >= 479.0 && p.x <= 550.0 && p.w == 120.0,
                "slot {slot} should be a near bright light, got {p:?}"
            );
        }
        // Check `GpuCombatLightBuffer` GPU ABI size = 16 + 64 * 32 = 2,064 bytes.
        assert_eq!(GpuCombatLight::min_size().get(), 32);
        assert_eq!(GpuCombatLightBuffer::min_size().get(), 16 + 64 * 32);
        assert_eq!(RadianceCacheParams::min_size().get(), 10 * 16);
    }

    #[test]
    fn bind_group_slot_budgets_and_naga_validation() {
        let count_slots = |layout: &BindGroupLayoutDescriptor| {
            let sampled = layout
                .entries
                .iter()
                .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
                .count();
            let storage_tex = layout
                .entries
                .iter()
                .filter(|e| matches!(e.ty, BindingType::StorageTexture { .. }))
                .count();
            let ssbo = layout
                .entries
                .iter()
                .filter(|e| {
                    matches!(
                        e.ty,
                        BindingType::Buffer {
                            ty: BufferBindingType::Storage { .. },
                            ..
                        }
                    )
                })
                .count();
            (sampled, storage_tex, ssbo)
        };

        let (rc_sampled, rc_storage_tex, rc_ssbo) = count_slots(&update_layout());
        assert_eq!(rc_sampled, 5, "radiance_cache_update sampled textures = 5/16");
        assert!(rc_sampled <= 16);
        assert_eq!(rc_storage_tex, 2, "radiance_cache_update storage textures = 2/4");
        assert_eq!(rc_ssbo, 5, "radiance_cache_update storage buffers = 5/8");
        assert!(rc_ssbo <= 8);

        let (gi_sampled, gi_storage_tex, gi_ssbo) = count_slots(&crate::gas::gi_layout());
        assert_eq!(gi_sampled, 5, "voxel_gi sampled textures = 5/16");
        assert!(gi_sampled <= 16);
        assert_eq!(gi_storage_tex, 2, "voxel_gi storage textures = 2/4");
        assert_eq!(gi_ssbo, 2, "voxel_gi storage buffers = 2/8");
        assert!(gi_ssbo <= 8);

        let (tl_sampled, tl_storage_tex, tl_ssbo) = count_slots(&crate::gas::tile_lights_layout());
        assert_eq!(tl_sampled, 2, "tile_lights sampled textures = 2/16");
        assert!(tl_sampled <= 16);
        assert_eq!(tl_storage_tex, 0);
        assert_eq!(tl_ssbo, 3, "tile_lights storage buffers = 3/8");
        assert!(tl_ssbo <= 8);

        // Verify WGSL hygiene across all new/modified shaders: zero directives, zero signed %, zero bare normalize(.
        let rc_src = include_str!("../radiance_cache_update.wgsl");
        let gi_src = include_str!("../voxel_gi.wgsl");
        let gi_common = include_str!("../voxel_gi_common.wgsl");
        let tl_src = include_str!("../tile_lights.wgsl");
        let wi_src = include_str!("../world_irradiance.wgsl");
        let iv_patch = include_str!("../../../../patches/bevy_pbr/src/light_probe/irradiance_volume.wgsl");

        for (name, src) in [
            ("radiance_cache_update.wgsl", rc_src),
            ("voxel_gi.wgsl", gi_src),
            ("voxel_gi_common.wgsl", gi_common),
            ("tile_lights.wgsl", tl_src),
            ("world_irradiance.wgsl", wi_src),
        ] {
            for (line_no, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                assert!(
                    !code.trim_start().starts_with('#'),
                    "{name}:{line_no} forbidden preprocessor directive"
                );
                assert!(
                    !code.contains('%'),
                    "{name}:{line_no} forbidden modulo operator in `{code}`"
                );
                assert!(
                    !code.contains("normalize("),
                    "{name}:{line_no} forbidden bare normalize() in `{code}`"
                );
            }
        }
        // Check Bevy PBR irradiance_volume.wgsl patch: zero % and zero bare normalize(, zero new SSBOs!
        assert!(!iv_patch.contains('%'), "irradiance_volume.wgsl must not use %");
        assert!(!iv_patch.contains("normalize("), "irradiance_volume.wgsl must not use normalize(");
        assert!(!iv_patch.contains("var<storage"), "irradiance_volume.wgsl must add 0 SSBOs");
        assert!(iv_patch.contains("LIGHT_PROBE_FLAG_TOROIDAL_CLIPMAP"));

        // Full Naga WGSL validation with ValidateShader::Enabled.
        let common = concat!(
            include_str!("../terrain_common.wgsl"),
            "\n",
            include_str!("../terrain_surface.wgsl")
        );
        let shadow = shadows::source(include_str!("../mesh_shadows.wgsl"));
        let composed_rc = format!("{common}\n{shadow}\n{gi_common}\n{wi_src}\n{rc_src}");
        let composed_gi = format!("{common}\n{gi_common}\n{gi_src}");

        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::TEXTURE_BINDING_ARRAY
                | WgpuFeatures::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING,
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        for (i, (name, src)) in [
            ("radiance_cache_update.wgsl", composed_rc),
            ("voxel_gi.wgsl", composed_gi),
            ("tile_lights.wgsl", tl_src.to_owned()),
        ]
        .into_iter()
        .enumerate()
        {
            let id = AssetId::<Shader>::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(0x7390_b100 + i as u128),
            };
            let mut shader = Shader::from_wgsl(src, name);
            shader.validate_shader = ValidateShader::Enabled;
            cache.set_shader(id, shader);
            cache
                .get(i, id, &[])
                .unwrap_or_else(|e| panic!("{name} failed Naga validation: {e:?}"));
        }

        // Validate patched `bevy_pbr::irradiance_volume` across ALL `IRRADIANCE_VOLUME` shader-def
        // permutations (`MULTIPLE_LIGHT_PROBES_IN_ARRAY` + `ENVIRONMENT_MAP`, single-probe + `ENVIRONMENT_MAP`,
        // and no-`ENVIRONMENT_MAP`) using Bevy's real `LightProbe`/`LightProbes` ABI!
        let stub_types = r#"
#define_import_path bevy_pbr::mesh_view_types
const LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE: u32 = 2u;
struct LightProbe {
    light_from_world_transposed: mat3x4<f32>,
    falloff: vec3<f32>,
    bounding_sphere_radius: f32,
    parallax_correction_bounds: vec3<f32>,
    intensity: f32,
    world_position: vec3<f32>,
    cubemap_index: i32,
    flags: u32,
};
struct LightProbes {
    reflection_probes: array<LightProbe, 8u>,
    irradiance_volumes: array<LightProbe, 8u>,
    reflection_probe_count: i32,
    irradiance_volume_count: i32,
    view_cubemap_index: i32,
    smallest_specular_mip_level_for_view: u32,
    view_rotation: vec4<f32>,
    intensity_for_view: f32,
    view_environment_map_affects_lightmapped_mesh_diffuse: u32,
};
"#;
        let stub_bindings = r#"
#define_import_path bevy_pbr::mesh_view_bindings
#import bevy_pbr::mesh_view_types::LightProbes
@group(0) @binding(10) var<uniform> light_probes: LightProbes;
#ifdef ENVIRONMENT_MAP
#ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
@group(1) @binding(0) var diffuse_environment_maps: binding_array<texture_cube<f32>, 8u>;
#else
@group(1) @binding(0) var diffuse_environment_map: texture_cube<f32>;
#endif
@group(1) @binding(2) var environment_map_sampler: sampler;
#endif
#ifdef IRRADIANCE_VOLUME
#ifdef IRRADIANCE_VOLUMES_ARE_USABLE
#ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
@group(1) @binding(3) var irradiance_volumes: binding_array<texture_3d<f32>, 8u>;
#else
@group(1) @binding(3) var irradiance_volume: texture_3d<f32>;
#endif
@group(1) @binding(4) var irradiance_volume_sampler: sampler;
#endif
#endif
"#;
        let stub_clustered = r#"
#define_import_path bevy_pbr::clustered_forward
struct ClusterableObjectIndexRanges {
    first_point_light_index_offset: u32,
    first_spot_light_index_offset: u32,
    first_reflection_probe_index_offset: u32,
    first_irradiance_volume_index_offset: u32,
    first_decal_offset: u32,
    last_clusterable_object_index_offset: u32,
};
"#;
        let stub_probe = r#"
#define_import_path bevy_pbr::light_probe
#import bevy_pbr::clustered_forward::ClusterableObjectIndexRanges
struct LightProbeQueryResult {
    texture_index: i32,
    intensity: f32,
    light_from_world: mat4x4<f32>,
    parallax_correction_bounds: vec3<f32>,
    weight: f32,
    flags: u32,
};
struct LightProbeIterator { dummy: u32 };
fn transpose_affine_matrix(matrix: mat3x4<f32>) -> mat4x4<f32> {
    return transpose(mat4x4<f32>(matrix[0], matrix[1], matrix[2], vec4<f32>(0.0, 0.0, 0.0, 1.0)));
}
fn light_probe_iterator_new(
    world_position: vec3<f32>,
    is_irradiance_volume: bool,
    ranges: ptr<function, ClusterableObjectIndexRanges>,
) -> LightProbeIterator {
    return LightProbeIterator(0u);
}
fn light_probe_iterator_next(iterator: ptr<function, LightProbeIterator>) -> LightProbeQueryResult {
    var r: LightProbeQueryResult;
    r.texture_index = -1;
    r.weight = 0.0;
    return r;
}
"#;
        let iv_caller = r#"
#import bevy_pbr::irradiance_volume::irradiance_volume_light
#import bevy_pbr::clustered_forward::ClusterableObjectIndexRanges
@fragment
fn fs_main(@location(0) wp: vec3<f32>, @location(1) n: vec3<f32>) -> @location(0) vec4<f32> {
    var ranges: ClusterableObjectIndexRanges;
    let rgb = irradiance_volume_light(wp, n, &ranges);
    return vec4<f32>(rgb, 1.0);
}
"#;
        for (idx, (name, src)) in [
            ("mesh_view_types.wgsl", stub_types),
            ("mesh_view_bindings.wgsl", stub_bindings),
            ("clustered_forward.wgsl", stub_clustered),
            ("light_probe.wgsl", stub_probe),
            ("irradiance_volume.wgsl", iv_patch),
        ]
        .into_iter()
        .enumerate()
        {
            let id = AssetId::<Shader>::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(0x7390_b200 + idx as u128),
            };
            let mut sh = Shader::from_wgsl(src, name);
            sh.validate_shader = ValidateShader::Enabled;
            cache.set_shader(id, sh);
        }
        let caller_id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x7390_b2ff),
        };
        let mut caller_sh = Shader::from_wgsl(iv_caller, "irradiance_volume_caller.wgsl");
        caller_sh.validate_shader = ValidateShader::Enabled;
        cache.set_shader(caller_id, caller_sh);

        for (perm, defs) in [
            vec![
                bevy::shader::ShaderDefVal::from("IRRADIANCE_VOLUME"),
                bevy::shader::ShaderDefVal::from("IRRADIANCE_VOLUMES_ARE_USABLE"),
                bevy::shader::ShaderDefVal::from("ENVIRONMENT_MAP"),
                bevy::shader::ShaderDefVal::from("MULTIPLE_LIGHT_PROBES_IN_ARRAY"),
            ],
            vec![
                bevy::shader::ShaderDefVal::from("IRRADIANCE_VOLUME"),
                bevy::shader::ShaderDefVal::from("IRRADIANCE_VOLUMES_ARE_USABLE"),
                bevy::shader::ShaderDefVal::from("ENVIRONMENT_MAP"),
            ],
            vec![
                bevy::shader::ShaderDefVal::from("IRRADIANCE_VOLUME"),
                bevy::shader::ShaderDefVal::from("IRRADIANCE_VOLUMES_ARE_USABLE"),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            cache
                .get(100 + perm, caller_id, &defs)
                .unwrap_or_else(|e| panic!("irradiance_volume.wgsl perm {perm} failed Naga: {e:?}"));
        }
    }
}
