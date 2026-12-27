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
    /// True when `blast/combat_lights.rs` owns the 64-slot buffer for this frame
    /// (including F3/metric diagnostic clears), suppressing `pack_fallback_energy_lights`.
    pub managed: bool,
}

/// Resolution per axis of the compact terrain elevation grid extracted for clipmap focus anchoring.
pub const COARSE_HEIGHT_GRID: u32 = 32;

/// Compact `32 x 32` world-space terrain elevation summary extracted from `GasInput::terrain_column_top`
/// (`~2 KiB`), allowing `radiance_cache::prepare` to ray-march the camera ray onto actual visible
/// mountain/valley relief instead of intersecting valley floor `ground_level`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoarseTerrainHeights {
    pub origin_xz: [i32; 2],
    pub dims_xz: [u32; 2],
    pub grid: u32,
    pub max_height: u16,
    pub heights: Vec<u16>,
}

impl CoarseTerrainHeights {
    pub fn from_window(window: super::TerrainWindow, column_tops: &[u16]) -> Self {
        let dx = window.dims[0] as usize;
        let dz = window.dims[2] as usize;
        if dx == 0 || dz == 0 || column_tops.len() != dx.saturating_mul(dz) {
            return Self::default();
        }
        let g = COARSE_HEIGHT_GRID;
        let mut heights = Vec::with_capacity((g * g) as usize);
        let mut max_height = 0u16;
        let dx_i = dx as i32;
        let dz_i = dz as i32;
        for gz in 0..g {
            let wz = window.origin[2]
                + ((gz as i64 * dz as i64 + (dz as i64) / 2) / g as i64) as i32;
            let mz = wz.rem_euclid(dz_i) as usize;
            let row = dx * mz;
            for gx in 0..g {
                let wx = window.origin[0]
                    + ((gx as i64 * dx as i64 + (dx as i64) / 2) / g as i64) as i32;
                let mx = wx.rem_euclid(dx_i) as usize;
                let h = column_tops[row + mx];
                max_height = max_height.max(h);
                heights.push(h);
            }
        }
        Self {
            origin_xz: [window.origin[0], window.origin[2]],
            dims_xz: [window.dims[0], window.dims[2]],
            grid: g,
            max_height,
            heights,
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty() || self.grid == 0 || self.dims_xz[0] == 0 || self.dims_xz[1] == 0
    }

    pub fn sample(&self, x: f32, z: f32) -> Option<f32> {
        if self.is_empty() {
            return None;
        }
        let rx = (x - self.origin_xz[0] as f32) / self.dims_xz[0] as f32;
        let rz = (z - self.origin_xz[1] as f32) / self.dims_xz[1] as f32;
        if !(0.0..=1.0).contains(&rx) || !(0.0..=1.0).contains(&rz) {
            return None;
        }
        let g = self.grid as usize;
        let max_idx = (g - 1) as f32;
        let fx = (rx * self.grid as f32 - 0.5).clamp(0.0, max_idx);
        let fz = (rz * self.grid as f32 - 0.5).clamp(0.0, max_idx);
        let x0 = fx.floor() as usize;
        let z0 = fz.floor() as usize;
        let x1 = (x0 + 1).min(g - 1);
        let z1 = (z0 + 1).min(g - 1);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;
        let h00 = self.heights[x0 + g * z0] as f32;
        let h10 = self.heights[x1 + g * z0] as f32;
        let h01 = self.heights[x0 + g * z1] as f32;
        let h11 = self.heights[x1 + g * z1] as f32;
        let hx0 = h00 + (h10 - h00) * tx;
        let hx1 = h01 + (h11 - h01) * tx;
        Some(hx0 + (hx1 - hx0) * tz)
    }

    pub fn ray_hit(&self, ro: Vec3, rd: Vec3, max_t: f32, ground_y: f32) -> Option<Vec3> {
        if self.is_empty() || rd.y >= -0.05 || max_t <= 0.0 {
            return None;
        }
        let min_x = self.origin_xz[0] as f32;
        let max_x = min_x + self.dims_xz[0] as f32;
        let min_z = self.origin_xz[1] as f32;
        let max_z = min_z + self.dims_xz[1] as f32;
        let mut t_lo = 0.0f32;
        let mut t_hi = max_t;
        for (o, d, lo, hi) in [(ro.x, rd.x, min_x, max_x), (ro.z, rd.z, min_z, max_z)] {
            if d.abs() < 1e-6 {
                if o < lo || o > hi {
                    return None;
                }
            } else {
                let t0 = (lo - o) / d;
                let t1 = (hi - o) / d;
                t_lo = t_lo.max(t0.min(t1));
                t_hi = t_hi.min(t0.max(t1));
            }
        }
        if t_lo > t_hi {
            return None;
        }
        let top_y = (self.max_height as f32).max(ground_y) + 4.0;
        if ro.y > top_y {
            t_lo = t_lo.max((top_y - ro.y) / rd.y);
        }
        let bot_y = ground_y.min(0.0) - 4.0;
        if ro.y > bot_y {
            t_hi = t_hi.min((bot_y - ro.y) / rd.y);
        }
        if t_lo > t_hi {
            return None;
        }
        let steps = 64usize;
        let dt = (t_hi - t_lo) / steps as f32;
        let mut prev_t = t_lo;
        for i in 0..=steps {
            let t = if i == steps { t_hi } else { t_lo + dt * i as f32 };
            let p = ro + rd * t;
            let h = self.sample(p.x, p.z).unwrap_or(ground_y).max(ground_y);
            if p.y <= h {
                if i == 0 {
                    return Some(Vec3::new(p.x, h, p.z));
                }
                let mut a = prev_t;
                let mut b = t;
                for _ in 0..5 {
                    let mid = 0.5 * (a + b);
                    let mp = ro + rd * mid;
                    let mh = self.sample(mp.x, mp.z).unwrap_or(ground_y).max(ground_y);
                    if mp.y <= mh {
                        b = mid;
                    } else {
                        a = mid;
                    }
                }
                let hp = ro + rd * b;
                let hh = self.sample(hp.x, hp.z).unwrap_or(ground_y).max(ground_y);
                return Some(Vec3::new(hp.x, hh, hp.z));
            }
            prev_t = t;
        }
        None
    }
}

/// Uniform parameters shared between `radiance_cache_update.wgsl` and `voxel_gi.wgsl`.
/// Must match `struct RadianceCacheParams` in `voxel_gi_common.wgsl` field-for-field.
#[derive(Clone, Copy, Default, Debug, PartialEq, ShaderType)]
pub struct RadianceCacheParams {
    pub l0_origin_spacing: Vec4,
    pub l1_origin_spacing: Vec4,
    pub l0_prev_origin: IVec4,
    pub l1_prev_origin: IVec4,
    pub l1_slice_prev_origin: IVec4,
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
    let params_ubo = 11 * 16;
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

/// Derive a stable focus point anchored to actual visible terrain elevation for
/// orthographic RTS cameras (`435..30,000 dm` eye offset), elevated perspective RTS
/// cameras, and steep mountain maps (`Alpine Pass`, `Wind Ridge`, `PG v2`).
pub fn compute_focus_point(
    params: &GasParams,
    camera_pos: Vec3,
    camera_forward: Vec3,
    is_ortho: bool,
    heights: Option<&CoarseTerrainHeights>,
) -> Vec3 {
    let base_ground_y = if params.terrain_wrap.w > 0.0 {
        params.terrain_wrap.w - 1.0
    } else if params.terrain.y > 0.0 {
        params.terrain_origin.y + params.terrain.y * 0.25
    } else {
        16.0
    };
    let ground_y = if params.terrain.y > 0.0 {
        base_ground_y.max(params.terrain_origin.y)
    } else {
        base_ground_y
    };

    let valid_heights = heights.filter(|h| !h.is_empty());
    let max_t = if is_ortho {
        40_000.0
    } else if camera_pos.y - ground_y > 160.0 || camera_forward.y < -0.25 {
        40_000.0
    } else {
        400.0
    };

    // 1. Ray-march against the actual coarse TerrainWindow surface elevation first so
    //    both ortho and elevated RTS views land directly on steep mountain ridges rather
    //    than shooting through them to valley `ground_level`.
    if let Some(hit) = valid_heights.and_then(|h| h.ray_hit(camera_pos, camera_forward, max_t, ground_y)) {
        return hit;
    }

    // 2. Fallback ray-plane intersection (matching `blast.rs`'s `40_000 dm` ortho clamp)
    //    or pre-projected `params.camera` when looking outside the local height window.
    let mut focus = camera_pos;
    if camera_forward.y < -0.05 && camera_pos.y > ground_y {
        let t = ((ground_y - camera_pos.y) / camera_forward.y).clamp(0.0, max_t);
        focus = camera_pos + camera_forward * t;
    } else if is_ortho && params.camera.w > 0.5 && params.camera.truncate().is_finite() {
        focus = params.camera.truncate();
    } else if params.terrain.x > 0.0 && params.terrain.z > 0.0 && camera_pos.length_squared() < 1e-4
    {
        focus = Vec3::new(
            params.terrain_origin.x + params.terrain.x * 0.5,
            ground_y,
            params.terrain_origin.z + params.terrain.z * 0.5,
        );
    }

    // 3. Anchor fallback focus Y to the actual local terrain surface height under focus XZ.
    if let Some(surf_y) = valid_heights.and_then(|h| h.sample(focus.x, focus.z)) {
        focus.y = surf_y.max(ground_y);
    }

    if !focus.is_finite() {
        return Vec3::new(0.0, ground_y.max(0.0), 0.0);
    }
    focus
}

/// Compute `(prev_origin, full_reset)` for a specific round-robin L1 Z-slice (`0..8`)
/// so every slice receives exact `force_reset` on its first post-scroll / post-reset pass.
pub fn compute_l1_slice_prev_origin(next_l1: IVec3, slice_prev: Option<IVec3>) -> IVec4 {
    match slice_prev {
        None => next_l1.extend(1),
        Some(prev) => {
            let delta = (next_l1 - prev).abs();
            let reset = delta.y != 0
                || delta.x >= L1_DIMS[0] as i32
                || delta.z >= L1_DIMS[2] as i32;
            prev.extend(i32::from(reset))
        }
    }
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
        // Avoid duplicating a light already present nearby (`<= 25 dm` matches `shaded_by_gas_energy`
        // and covers `combat_lights.rs` vertical lifts of `+4.5..5.5 dm`).
        if buf.lights[..count]
            .iter()
            .any(|l| l.pos_radius.truncate().distance_squared(pos) <= 25.0 * 25.0)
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
/// prioritizing: (1) newly scrolled / reset bricks (persisted in `brick_needs_reset` until
/// actually dispatched), (2) terrain-edit dirty bricks, (3) bricks within combat-light radius,
/// (4) oldest / closest-to-focus bricks.
#[allow(clippy::too_many_arguments)]
pub fn select_active_l0_bricks(
    origin_cell: IVec3,
    prev_origin_cell: IVec3,
    full_reset: bool,
    focus: Vec3,
    combat_lights: &GpuCombatLightBuffer,
    dirty_world_aabbs: &[(Vec3, Vec3)],
    brick_ages: &mut [u16; L0_TOTAL_BRICKS],
    brick_needs_reset: &mut [bool; L0_TOTAL_BRICKS],
    out_bricks: &mut Vec<u32>,
) {
    select_active_l0_bricks_budgeted(
        origin_cell,
        prev_origin_cell,
        full_reset,
        focus,
        combat_lights,
        dirty_world_aabbs,
        L0_MAX_ACTIVE_BRICKS as usize,
        brick_ages,
        brick_needs_reset,
        out_bricks,
    );
}

/// Number of post-flash EMA frames a brick retains `BRICK_FLAG_COMBAT_BOOST` after a
/// `CombatLight` extinguishes so bright explosion bounce decays smoothly in ~4 frames
/// instead of waiting behind 16 frames of `max_clean_bricks = 64` steady-state rotation.
pub const L0_COMBAT_COOLDOWN_FRAMES: u8 = 4;

#[allow(clippy::too_many_arguments)]
pub fn select_active_l0_bricks_budgeted(
    origin_cell: IVec3,
    prev_origin_cell: IVec3,
    full_reset: bool,
    focus: Vec3,
    combat_lights: &GpuCombatLightBuffer,
    dirty_world_aabbs: &[(Vec3, Vec3)],
    max_clean_bricks: usize,
    brick_ages: &mut [u16; L0_TOTAL_BRICKS],
    brick_needs_reset: &mut [bool; L0_TOTAL_BRICKS],
    out_bricks: &mut Vec<u32>,
) {
    let mut dummy_cooldown = [0u8; L0_TOTAL_BRICKS];
    select_active_l0_bricks_with_cooldown(
        origin_cell,
        prev_origin_cell,
        full_reset,
        focus,
        combat_lights,
        dirty_world_aabbs,
        max_clean_bricks,
        brick_ages,
        brick_needs_reset,
        &mut dummy_cooldown,
        out_bricks,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn select_active_l0_bricks_with_cooldown(
    origin_cell: IVec3,
    prev_origin_cell: IVec3,
    full_reset: bool,
    focus: Vec3,
    combat_lights: &GpuCombatLightBuffer,
    dirty_world_aabbs: &[(Vec3, Vec3)],
    max_clean_bricks: usize,
    brick_ages: &mut [u16; L0_TOTAL_BRICKS],
    brick_needs_reset: &mut [bool; L0_TOTAL_BRICKS],
    brick_combat_cooldown: &mut [u8; L0_TOTAL_BRICKS],
    out_bricks: &mut Vec<u32>,
) {
    out_bricks.clear();
    let brick_world = L0_SPACING * L0_BRICK_SIZE as f32;
    let light_count = (combat_lights.meta.x as usize).min(MAX_COMBAT_LIGHTS);

    let mut scored: Vec<(u32, usize, u32, bool)> = Vec::with_capacity(L0_TOTAL_BRICKS);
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
                if newly_scrolled {
                    brick_needs_reset[slot] = true;
                    brick_ages[slot] = u16::MAX;
                    brick_combat_cooldown[slot] = 0;
                }
                let needs_reset = brick_needs_reset[slot];
                let age = if needs_reset {
                    u16::MAX
                } else {
                    brick_ages[slot] = brick_ages[slot].saturating_add(1);
                    brick_ages[slot]
                };

                let terrain_dirty = dirty_world_aabbs.iter().any(|&(dlo, dhi)| {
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
                if combat_near {
                    brick_combat_cooldown[slot] = L0_COMBAT_COOLDOWN_FRAMES;
                }
                let cooling_down = !combat_near && brick_combat_cooldown[slot] > 0;

                let dist_band = (bcenter.distance(focus) / brick_world)
                    .clamp(0.0, 31.0) as u32;
                let proximity_bonus = 31u32.saturating_sub(dist_band);

                let mut priority = (age.min(255) as u32) * 32 + proximity_bonus;
                let mut flags = 0u32;
                if needs_reset {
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
                    } else if cooling_down {
                        priority += 200_000;
                        flags |= BRICK_FLAG_COMBAT_BOOST;
                    }
                }

                let packed = (bx & 0xff)
                    | ((by & 0xff) << 8)
                    | ((bz & 0xff) << 16)
                    | ((flags & 0xff) << 24);
                scored.push((priority, slot, packed, cooling_down));
            }
        }
    }

    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    let max_total = L0_MAX_ACTIVE_BRICKS as usize;
    let mut clean_taken = 0usize;
    for &(_, slot, packed, cooling_down) in &scored {
        if out_bricks.len() >= max_total {
            break;
        }
        let flags = (packed >> 24) & 0xff;
        if flags == 0 {
            if clean_taken >= max_clean_bricks {
                continue;
            }
            clean_taken += 1;
        }
        brick_ages[slot] = 0;
        brick_needs_reset[slot] = false;
        if cooling_down {
            brick_combat_cooldown[slot] = brick_combat_cooldown[slot].saturating_sub(1);
        }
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
    committed_l0_origin: Option<IVec3>,
    committed_l1_origin: Option<IVec3>,
    pending_l0_origin: IVec3,
    pending_l1_origin: IVec3,
    pending_l1_reset: bool,
    l0_needs_invalidate: bool,
    l1_needs_invalidate: bool,
    active_brick_count: u32,
    brick_ages: [u16; L0_TOTAL_BRICKS],
    brick_needs_reset: [bool; L0_TOTAL_BRICKS],
    brick_combat_cooldown: [u8; L0_TOTAL_BRICKS],
    pending_brick_ages: [u16; L0_TOTAL_BRICKS],
    pending_brick_needs_reset: [bool; L0_TOTAL_BRICKS],
    pending_brick_combat_cooldown: [u8; L0_TOTAL_BRICKS],
    l1_slice_prev_origin: [Option<IVec3>; L1_SLICE_MOD as usize],
    l1_slice_cursor: u32,
    pending_l1_slice_phase: usize,
    scratch_bricks: Vec<u32>,
    last_scene_key: Option<SceneResetKey>,
    last_spike_counter: u32,
    frame_index: u32,
    warmup_frames: u32,
    pub active_combat_lights: u32,
    was_enabled: bool,
    pub enabled: bool,
    pub ready: bool,
    hold_irradiance: bool,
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
        committed_l0_origin: None,
        committed_l1_origin: None,
        pending_l0_origin: IVec3::ZERO,
        pending_l1_origin: IVec3::ZERO,
        pending_l1_reset: true,
        l0_needs_invalidate: true,
        l1_needs_invalidate: true,
        active_brick_count: 0,
        brick_ages: [u16::MAX; L0_TOTAL_BRICKS],
        brick_needs_reset: [true; L0_TOTAL_BRICKS],
        brick_combat_cooldown: [0; L0_TOTAL_BRICKS],
        pending_brick_ages: [u16::MAX; L0_TOTAL_BRICKS],
        pending_brick_needs_reset: [true; L0_TOTAL_BRICKS],
        pending_brick_combat_cooldown: [0; L0_TOTAL_BRICKS],
        l1_slice_prev_origin: [None; L1_SLICE_MOD as usize],
        l1_slice_cursor: 0,
        pending_l1_slice_phase: 0,
        scratch_bricks: Vec::with_capacity(L0_MAX_ACTIVE_BRICKS as usize),
        last_scene_key: None,
        last_spike_counter: 0,
        frame_index: 0,
        warmup_frames: 0,
        active_combat_lights: 0,
        was_enabled: false,
        enabled: false,
        ready: false,
        hold_irradiance: false,
        updated_this_frame: false,
    });
}

fn world_pos_from_storage(window: super::TerrainWindow, mx: usize, my: usize, mz: usize) -> Vec3 {
    let d = window.dims.map(|v| v as usize);
    let m = [mx, my, mz];
    let w = [0, 1, 2].map(|a| {
        let wrap = window.origin[a].rem_euclid(d[a] as i32) as usize;
        window.origin[a] + ((m[a] + d[a] - wrap) % d[a]) as i32
    });
    Vec3::new(w[0] as f32, w[1] as f32, w[2] as f32)
}

fn push_or_coalesce_dirty_aabb(out: &mut Vec<(Vec3, Vec3)>, lo: Vec3, hi: Vec3) {
    let pad = L0_SPACING * L0_BRICK_SIZE as f32;
    for (elo, ehi) in out.iter_mut() {
        if lo.x <= ehi.x + pad
            && hi.x >= elo.x - pad
            && lo.y <= ehi.y + pad
            && hi.y >= elo.y - pad
            && lo.z <= ehi.z + pad
            && hi.z >= elo.z - pad
        {
            *elo = elo.min(lo);
            *ehi = ehi.max(hi);
            return;
        }
    }
    if out.len() < 32 {
        out.push((lo, hi));
    }
}

/// Convert wrapped `TerrainWindow` dirty word spans into tight world-space AABBs without
/// allowing a span that crosses the toroidal X/Y/Z seam to expand into a full-window AABB.
pub fn terrain_patches_world_aabbs(
    window: super::TerrainWindow,
    patches: &[std::ops::Range<usize>],
) -> Vec<(Vec3, Vec3)> {
    let mut out = Vec::new();
    if patches.is_empty() || window.dims.contains(&0) {
        return out;
    }
    let dx = window.dims[0] as usize;
    let dy = window.dims[1] as usize;
    let dz = window.dims[2] as usize;
    let total_words = window.words();
    if total_words == 0 {
        return out;
    }
    let wrap_x = window.origin[0].rem_euclid(dx as i32) as usize;
    let stride = (patches.len() / 32).max(1);
    for span in patches.iter().step_by(stride) {
        let s0 = span.start;
        let s1 = span.end.min(total_words);
        if s0 >= s1 {
            continue;
        }
        let v0 = s0 * 8;
        let v1 = (s1 - 1) * 8;
        let mx0 = v0 % dx;
        let my0 = (v0 / dx) % dy;
        let mz0 = v0 / (dx * dy);
        let mx1 = v1 % dx;
        let my1 = (v1 / dx) % dy;
        let mz1 = v1 / (dx * dy);

        if mz0 == mz1 && my0 == my1 {
            let x0 = mx0;
            let x1 = (mx1 + 8).min(dx);
            if wrap_x > 0 && x0 < wrap_x && x1 > wrap_x {
                let p_left = world_pos_from_storage(window, x0, my0, mz0);
                push_or_coalesce_dirty_aabb(
                    &mut out,
                    p_left,
                    p_left + Vec3::new((wrap_x - x0) as f32, 1.0, 1.0),
                );
                let p_right = world_pos_from_storage(window, wrap_x, my0, mz0);
                push_or_coalesce_dirty_aabb(
                    &mut out,
                    p_right,
                    p_right + Vec3::new((x1 - wrap_x) as f32, 1.0, 1.0),
                );
            } else {
                let p0 = world_pos_from_storage(window, x0, my0, mz0);
                push_or_coalesce_dirty_aabb(
                    &mut out,
                    p0,
                    p0 + Vec3::new((x1.saturating_sub(x0).max(8)) as f32, 1.0, 1.0),
                );
            }
        } else {
            let p0 = world_pos_from_storage(window, mx0, my0, mz0);
            let p1 = world_pos_from_storage(window, mx1, my1, mz1);
            let wraps = (p1.x - p0.x).abs() > dx as f32 * 0.5
                || (p1.y - p0.y).abs() > dy as f32 * 0.5
                || (p1.z - p0.z).abs() > dz as f32 * 0.5;
            if wraps {
                push_or_coalesce_dirty_aabb(&mut out, p0, p0 + Vec3::new(8.0, 1.0, 1.0));
                push_or_coalesce_dirty_aabb(&mut out, p1, p1 + Vec3::new(8.0, 1.0, 1.0));
            } else {
                push_or_coalesce_dirty_aabb(
                    &mut out,
                    p0.min(p1),
                    p0.max(p1) + Vec3::new(8.0, 1.0, 1.0),
                );
            }
        }
    }
    out
}

const FULL_BUDGET_FRAMES: u32 = 16;

// Only a fixed optical reference may stop refreshing the cache. Count
// *committed* updates, not app frames: shaders can be compiling at startup.
// The buffers, exposure and PBR hook stay live for both halves of the pair.
fn hold_irradiance(reference: bool, commits: u32, invalidated: bool) -> bool {
    reference && commits >= FULL_BUDGET_FRAMES && !invalidated
}

/// Whether the selected view requests GI. Pipeline warm-up and a successful
/// dispatch are separate conditions in the render world.
pub fn requested(input: &GasInput) -> bool {
    input.terrain_valid
        && input.params.world_quality.x > 0.5
        && input.params.world_quality.z > 0.5
        && (input.params.look.y as u32) == 0
        && input.params.section.truncate().length_squared() < 0.5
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

    let enabled = requested(&input);
    let reenabled = enabled && !rc.was_enabled;
    rc.was_enabled = enabled;
    rc.enabled = enabled;
    if !enabled {
        rc.ready = false;
    }

    let scene_key = SceneResetKey::from_input(&input);
    let scene_changed = rc.last_scene_key != Some(scene_key);
    if scene_changed || reenabled {
        rc.last_scene_key = Some(scene_key);
        rc.committed_l0_origin = None;
        rc.committed_l1_origin = None;
        rc.l1_slice_prev_origin = [None; L1_SLICE_MOD as usize];
        rc.l0_needs_invalidate = true;
        rc.l1_needs_invalidate = true;
        rc.ready = false;
        rc.warmup_frames = 0;
        rc.brick_ages.fill(u16::MAX);
        rc.brick_needs_reset.fill(true);
        rc.brick_combat_cooldown.fill(0);
    }

    // Derive camera pose & projection type from the primary GasCamera view (if present).
    let mut cam_pos = input.params.camera.truncate();
    let mut cam_fwd = Vec3::NEG_Y;
    let mut is_ortho = false;
    let mut has_gas_view = false;
    for (_, view, _, _) in &views {
        cam_pos = view.world_from_view.translation();
        cam_fwd = (-view.world_from_view.back().as_vec3()).normalize_or_zero();
        is_ortho = view.clip_from_view.w_axis.w > 0.5;
        has_gas_view = true;
        break;
    }

    // Pack the unified 64-slot CombatLight SSBO (skipping fallback injection whenever
    // `blast/combat_lights.rs` owns the buffer, including F3 diagnostic clears).
    let mut combat_buf = GpuCombatLightBuffer::default();
    let count = input.combat_lights.lights.len().min(MAX_COMBAT_LIGHTS);
    combat_buf.lights[..count].copy_from_slice(&input.combat_lights.lights[..count]);
    let spike = u32::from(input.combat_lights.spike_counter != rc.last_spike_counter);
    rc.last_spike_counter = input.combat_lights.spike_counter;
    combat_buf.meta = UVec4::new(count as u32, spike, 0, rc.frame_index);
    let owned_by_combat_lights =
        input.combat_lights.managed || input.combat_lights.generation != 0;
    if !owned_by_combat_lights && (input.params.look.y as u32) == 0 {
        pack_fallback_energy_lights(&input.params, &mut combat_buf);
    }
    rc.active_combat_lights = combat_buf.meta.x;

    let mut enc = encase::StorageBuffer::new(Vec::new());
    if enc.write(&combat_buf).is_ok() {
        queue.write_buffer(&rc.combat_lights_buf, 0, &enc.into_inner());
    }

    let heights = (!input.coarse_heights.is_empty()).then_some(&input.coarse_heights);
    let focus = compute_focus_point(&input.params, cam_pos, cam_fwd, is_ortho, heights);
    let next_l0 = snap_l0_origin(focus, rc.committed_l0_origin);
    let next_l1 = snap_l1_origin(focus, rc.committed_l1_origin);

    let (l0_prev, l0_reset) = match rc.committed_l0_origin {
        None => (next_l0, true),
        Some(prev) => {
            let delta = (next_l0 - prev).abs();
            let reset = delta.y != 0
                || delta.x >= L0_DIMS[0] as i32
                || delta.z >= L0_DIMS[2] as i32;
            (prev, reset)
        }
    };
    let (l1_prev, l1_reset) = match rc.committed_l1_origin {
        None => (next_l1, true),
        Some(prev) => {
            let delta = (next_l1 - prev).abs();
            let reset = delta.y != 0
                || delta.x >= L1_DIMS[0] as i32
                || delta.z >= L1_DIMS[2] as i32;
            (prev, reset)
        }
    };

    // Pending state is prepared here and committed ONLY inside `encode_update` after
    // compute dispatches actually encode (prevents cold-start / skipped-frame drops).
    rc.pending_l0_origin = next_l0;
    rc.pending_l1_origin = next_l1;
    rc.pending_l1_reset = l1_reset;
    rc.l0_needs_invalidate = l0_reset || l0_prev != next_l0;
    rc.l1_needs_invalidate = l1_reset || l1_prev != next_l1;

    let dirty_aabbs = terrain_patches_world_aabbs(input.window, &input.patches);
    if l0_reset {
        rc.warmup_frames = 0;
    }
    rc.hold_irradiance = hold_irradiance(
        input.optical_reference,
        rc.warmup_frames,
        rc.l0_needs_invalidate || rc.l1_needs_invalidate || !dirty_aabbs.is_empty() || spike != 0,
    );
    let clean_budget = if rc.warmup_frames < FULL_BUDGET_FRAMES || l0_reset {
        L0_MAX_ACTIVE_BRICKS as usize
    } else {
        64
    };
    let mut next_brick_ages = rc.brick_ages;
    let mut next_brick_resets = rc.brick_needs_reset;
    let mut next_brick_cooldown = if l0_reset {
        [0u8; L0_TOTAL_BRICKS]
    } else {
        rc.brick_combat_cooldown
    };
    let mut scratch = std::mem::take(&mut rc.scratch_bricks);
    select_active_l0_bricks_with_cooldown(
        next_l0,
        l0_prev,
        l0_reset,
        focus,
        &combat_buf,
        &dirty_aabbs,
        clean_budget,
        &mut next_brick_ages,
        &mut next_brick_resets,
        &mut next_brick_cooldown,
        &mut scratch,
    );
    rc.pending_brick_ages = next_brick_ages;
    rc.pending_brick_needs_reset = next_brick_resets;
    rc.pending_brick_combat_cooldown = next_brick_cooldown;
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
    let slice_phase = (rc.l1_slice_cursor & (L1_SLICE_MOD - 1)) as usize;
    rc.pending_l1_slice_phase = slice_phase;
    let l1_slice_prev = compute_l1_slice_prev_origin(next_l1, rc.l1_slice_prev_origin[slice_phase]);

    let params = RadianceCacheParams {
        l0_origin_spacing: l0_world_origin.extend(L0_SPACING),
        l1_origin_spacing: l1_world_origin.extend(L1_SPACING),
        l0_prev_origin: l0_prev.extend(i32::from(l0_reset)),
        l1_prev_origin: l1_prev.extend(i32::from(l1_reset)),
        l1_slice_prev_origin: l1_slice_prev,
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

    // Attach the live L1 toroidal clipmap ONLY when enabled (`!Mood::Legacy`,
    // `world_quality.x > 0.5`, no section cut, no metric overlay). Clear & remove
    // when disabled (preserving any baked probes) so Legacy stays 100% untouched.
    for (view_entity, _, camera, existing_probes) in &mut views {
        if enabled {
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
        } else if let Some(mut probes) = existing_probes {
            probes.set_live_clipmap(None);
            if probes.is_empty() {
                commands
                    .entity(view_entity)
                    .remove::<RenderViewLightProbes<IrradianceVolume>>();
            }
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
    if !rc.enabled || rc.hold_irradiance || rc.updated_this_frame {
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

    // 1. Seed newly scrolled toroidal border slabs / full reset FIRST so both `curr`
    //    and `prev` carry clean seeds (zero cross-edge / previous-map stale multi-bounce).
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

    // 2. Snapshot clean `curr -> prev` so read-only trilinear multi-bounce & 1:1 EMA history
    //    never alias or sample stale scrolled slabs.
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
    // Commit origins, per-brick reset flags, and L1 slice tracking ONLY after dispatches encode.
    rc.committed_l0_origin = Some(rc.pending_l0_origin);
    rc.committed_l1_origin = Some(rc.pending_l1_origin);
    if rc.pending_l1_reset {
        rc.l1_slice_prev_origin = [None; L1_SLICE_MOD as usize];
    }
    rc.l1_slice_prev_origin[rc.pending_l1_slice_phase] = Some(rc.pending_l1_origin);
    rc.pending_l1_reset = false;
    rc.l1_slice_cursor = rc.l1_slice_cursor.wrapping_add(1);
    rc.brick_ages = rc.pending_brick_ages;
    rc.brick_needs_reset = rc.pending_brick_needs_reset;
    rc.brick_combat_cooldown = rc.pending_brick_combat_cooldown;
    rc.l0_needs_invalidate = false;
    rc.l1_needs_invalidate = false;
    rc.ready = true;
    rc.warmup_frames = rc.warmup_frames.saturating_add(1);
    rc.updated_this_frame = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gas::shadows;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn only_a_ready_exterior_with_lighting_requests_radiance_probes() {
        let mut input = GasInput::default();
        input.terrain_valid = true;
        input.params.world_quality.x = 1.;
        input.params.world_quality.z = 2.;
        input.params.look.y = 0.;
        input.params.section = Vec4::ZERO;
        assert!(requested(&input));
        input.terrain_valid = false;
        assert!(!requested(&input));
        input.terrain_valid = true;
        input.params.section.x = 1.;
        assert!(!requested(&input));
        input.params.section = Vec4::ZERO;
        input.params.look.y = 1.;
        assert!(!requested(&input));
        input.params.look.y = 0.;
        input.params.world_quality.z = 0.;
        assert!(!requested(&input));
    }

    #[test]
    fn optical_reference_waits_for_two_full_coarse_sweeps_and_respects_invalidations() {
        for commits in 0..2 * L1_SLICE_MOD {
            assert!(!hold_irradiance(true, commits, false));
        }
        assert!(hold_irradiance(true, 2 * L1_SLICE_MOD, false));
        assert!(!hold_irradiance(true, 90, true));
        assert!(!hold_irradiance(false, u32::MAX, false));
    }

    #[test]
    fn cascade_join_preserves_near_weight_when_far_coverage_vanishes() {
        let lighting = include_str!("../voxel_gi_common.wgsl");
        let feedback = include_str!("../radiance_cache_update.wgsl");
        assert!(lighting.contains("radiance_cascade_weight(l1_pos, rc.l1_origin_spacing"));
        assert!(lighting.contains("sample_radiance_cascade(l1_tex, smp, l1_pos"));
        assert!(lighting.contains("let far_share = (1.0 - w0) * w1;"));
        assert!(lighting.contains("let cov = w0 + far_share;"));
        assert!(lighting.contains("mix(s0, s1, far_share / cov)"));
        assert!(feedback.contains("mix(sky_at_hit, sky_at_hit * prev_gi.sky_vis + prev_gi.bounce, prev_gi.coverage)"));

        // Independently identify each source by a primary colour. At
        // partial coverage the caller still supplies the third term.
        let weights = |near: f32, far: f32| {
            let outer = (1. - near) * far;
            let coverage = near + outer;
            if coverage <= 0.001 {
                return Vec3::Z;
            }
            Vec3::Z.lerp(Vec3::X.lerp(Vec3::Y, outer / coverage), coverage)
        };
        for x in 0..=64 {
            for y in 0..=64 {
                let near = x as f32 / 64.;
                let far = y as f32 / 64.;
                let w = weights(near, far);
                let reference = Vec3::Z.lerp(Vec3::Y, far).lerp(Vec3::X, near);
                assert!(w.min_element() >= -1e-6);
                assert!((w.element_sum() - 1.).abs() < 1e-6);
                assert!(w.distance(reference) < 1e-6);
            }
        }
        // Both levels touch the bottom of the world. L0 is halfway
        // through its lateral fade at x = 1.75 * 16 = 28 dm.
        let fade = |y: f32, bias: f32| {
            let t = (((y + bias) / L1_SPACING - 0.5) / 1.5).clamp(0., 1.);
            t * t * (3. - 2. * t)
        };
        let bias = L1_SPACING * 0.22;
        assert!(fade(29.26, 4.5) < 0.001 && fade(29.27, 4.5) > 0.001);
        let a = weights(0.5, fade(29.26, bias));
        let b = weights(0.5, fade(29.27, bias));
        assert!(a.distance(b) < 0.00005);
        assert_eq!((a.x, b.x), (0.5, 0.5));
        assert!((fade(70.71, bias) - fade(70.71, 4.5) - 0.14919).abs() < 0.00001);
    }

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
        let mut resets = [false; L0_TOTAL_BRICKS];
        let mut selected = Vec::new();
        select_active_l0_bricks(
            curr,
            prev,
            false,
            curr.as_vec3() * L0_SPACING + Vec3::splat(512.0),
            &GpuCombatLightBuffer::default(),
            &[],
            &mut ages,
            &mut resets,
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
        assert!(resets.iter().all(|&r| !r), "all 64 scrolled bricks fit within 256 budget and clear reset");
    }

    #[test]
    fn ortho_and_mountain_camera_focus_covers_battlefield_and_ridges() {
        // 1. PG v2 orthographic camera offset `(575, 765, -1040)` (`dist = 1413 dm >> 280 dm`).
        let mut pg_params = GasParams::default();
        pg_params.terrain_wrap.w = 81.0; // ground_level = 80 dm
        let pg_aim = Vec3::new(1200.0, 80.0, 1200.0);
        let pg_eye = pg_aim + Vec3::new(575.0, 765.0, -1040.0);
        let pg_fwd = (pg_aim - pg_eye).normalize();
        pg_params.camera = (pg_aim + Vec3::Y * 12.0).extend(1.0);

        let pg_focus = compute_focus_point(&pg_params, pg_eye, pg_fwd, true, None);
        assert!(
            pg_focus.distance(pg_aim) < 1.0,
            "PG v2 ortho focus must land on battlefield {pg_aim:?}, got {pg_focus:?}"
        );
        let pg_l0 = snap_l0_origin(pg_focus, None);
        let pg_l0_y_lo = pg_l0.y as f32 * L0_SPACING;
        let pg_l0_y_hi = pg_l0_y_lo + L0_DIMS[1] as f32 * L0_SPACING;
        assert!(
            pg_l0_y_lo <= 80.0 && pg_l0_y_hi >= 160.0,
            "PG v2 L0 Y span [{pg_l0_y_lo}, {pg_l0_y_hi}] must cover ground_level = 80 dm"
        );
        let pg_l1 = snap_l1_origin(pg_focus, None);
        assert_eq!(pg_l1.y, 0, "PG v2 L1 must stay anchored at y = 0");

        // 2. Zoomed-out orthographic camera (`dist >= 1200 dm`, map-scale `20,000 dm`).
        let zoom_aim = Vec3::new(2400.0, 80.0, 2400.0);
        let zoom_eye = zoom_aim + Vec3::new(-6000.0, 14_000.0, 12_000.0);
        assert!(zoom_eye.distance(zoom_aim) >= 1200.0);
        let zoom_fwd = (zoom_aim - zoom_eye).normalize();
        let zoom_focus = compute_focus_point(&pg_params, zoom_eye, zoom_fwd, true, None);
        assert!(
            zoom_focus.distance(zoom_aim) < 1.5,
            "zoomed ortho focus must reach ground {zoom_aim:?}, got {zoom_focus:?}"
        );
        assert_eq!(
            snap_l1_origin(zoom_focus, None).y,
            0,
            "zoomed ortho L1 must not lift into empty sky"
        );

        // 3. Steep mountain focus (`Alpine Pass` / `Wind Ridge`): 600 dm ridge over 16 dm valley.
        let win = crate::gas::TerrainWindow {
            origin: [640, 0, 640],
            dims: [1280, 192, 1280],
        };
        let mut tops = vec![17u16; (win.dims[0] * win.dims[2]) as usize];
        // Build a steep ridge plateau at `y = 600 dm` spanning `x,z in [1000..1500]`.
        for wz in 1000..1500i32 {
            let mz = wz.rem_euclid(win.dims[2] as i32) as usize;
            for wx in 1000..1500i32 {
                let mx = wx.rem_euclid(win.dims[0] as i32) as usize;
                tops[mx + win.dims[0] as usize * mz] = 600;
            }
        }
        let heights = CoarseTerrainHeights::from_window(win, &tops);
        let mut alpine_params = GasParams::default();
        alpine_params.terrain_wrap.w = 17.0; // valley ground_level = 16 dm
        let ridge_aim = Vec3::new(1250.0, 600.0, 1250.0);
        let ridge_eye = ridge_aim + Vec3::new(400.0, 520.0, -420.0);
        let ridge_fwd = (ridge_aim - ridge_eye).normalize();

        let ridge_focus =
            compute_focus_point(&alpine_params, ridge_eye, ridge_fwd, true, Some(&heights));
        assert!(
            (ridge_focus.y - 600.0).abs() < 25.0 && (ridge_focus.xz() - ridge_aim.xz()).length() < 45.0,
            "mountain focus must anchor to 600 dm ridge (not shoot through to y=16 valley), got {ridge_focus:?}"
        );
        let ridge_l0 = snap_l0_origin(ridge_focus, None);
        let r_lo = ridge_l0.y as f32 * L0_SPACING;
        let r_hi = r_lo + L0_DIMS[1] as f32 * L0_SPACING;
        assert!(
            r_lo <= 600.0 && r_hi >= 600.0,
            "mountain L0 vertical band [{r_lo}, {r_hi}] must cover 600 dm ridge"
        );
        assert_eq!(
            snap_l1_origin(ridge_focus, None).y,
            0,
            "mountain L1 remains anchored at y = 0 covering 0..1280 dm"
        );
    }

    #[test]
    fn partial_budget_l0_and_per_slice_l1_preserve_exact_force_reset() {
        // After a full reset on 1024 L0 bricks with 256/frame budget, EVERY brick across
        // all 4 frames must receive `BRICK_FLAG_FORCE_RESET`, then frame 5 gets 0 resets.
        let origin = IVec3::new(40, 0, 40);
        let focus = origin.as_vec3() * L0_SPACING + Vec3::splat(512.0);
        let mut ages = [u16::MAX; L0_TOTAL_BRICKS];
        let mut resets = [true; L0_TOTAL_BRICKS];
        let mut selected = Vec::new();
        let mut total_reset = 0usize;
        let mut seen = [false; L0_TOTAL_BRICKS];

        for frame in 0..4usize {
            let full_reset = frame == 0;
            select_active_l0_bricks(
                origin,
                origin,
                full_reset,
                focus,
                &GpuCombatLightBuffer::default(),
                &[],
                &mut ages,
                &mut resets,
                &mut selected,
            );
            assert_eq!(selected.len(), L0_MAX_ACTIVE_BRICKS as usize);
            for &p in &selected {
                assert_ne!(
                    (p >> 24) & BRICK_FLAG_FORCE_RESET,
                    0,
                    "frame {frame} must still carry BRICK_FLAG_FORCE_RESET for remaining reset bricks"
                );
                let bx = (p & 0xff) as usize;
                let by = ((p >> 8) & 0xff) as usize;
                let bz = ((p >> 16) & 0xff) as usize;
                let idx = bx + L0_BRICKS[0] as usize * (by + L0_BRICKS[1] as usize * bz);
                assert!(!seen[idx], "brick {idx} reset twice");
                seen[idx] = true;
                total_reset += 1;
            }
        }
        assert_eq!(total_reset, L0_TOTAL_BRICKS);
        assert!(resets.iter().all(|&r| !r));

        // Frame 5: all bricks clean -> 0 force_reset bricks.
        select_active_l0_bricks(
            origin,
            origin,
            false,
            focus,
            &GpuCombatLightBuffer::default(),
            &[],
            &mut ages,
            &mut resets,
            &mut selected,
        );
        assert_eq!(
            selected
                .iter()
                .filter(|&&p| ((p >> 24) & BRICK_FLAG_FORCE_RESET) != 0)
                .count(),
            0
        );

        // Per-slice L1 tracking: every one of the 8 slices gets `w == 1` on its first pass
        // after reset, and retains exact per-slice `prev_origin` across multi-frame scrolling.
        let mut slice_prevs: [Option<IVec3>; L1_SLICE_MOD as usize] = [None; L1_SLICE_MOD as usize];
        let base = IVec3::new(10, 0, 20);
        for s in 0..8usize {
            let cur = base + IVec3::new(s as i32, 0, 0);
            let prev4 = compute_l1_slice_prev_origin(cur, slice_prevs[s]);
            assert_eq!(prev4.w, 1, "cold slice {s} must force_reset");
            slice_prevs[s] = Some(cur);
        }
        // Now scroll +2 cells after slice 0 last ran at `base`, while slice 1 last ran at `base + (1,0,0)`.
        let moved = base + IVec3::new(9, 0, 0);
        let s0_prev = compute_l1_slice_prev_origin(moved, slice_prevs[0]);
        assert_eq!(s0_prev.truncate(), base);
        assert_eq!(s0_prev.w, 0);
        let s1_prev = compute_l1_slice_prev_origin(moved, slice_prevs[1]);
        assert_eq!(s1_prev.truncate(), base + IVec3::new(1, 0, 0));
        assert_eq!(s1_prev.w, 0);
    }

    #[test]
    fn fallback_energy_lights_dedup_matches_combat_light_lifts_and_toroidal_dirty_aabbs() {
        // 1. Dedup threshold (`<= 25 dm`) deduplicates combat_lights.rs vertical lifts (+4.5..5.5 dm).
        let mut params = GasParams::default();
        params.energy_count.x = 3.0;
        params.energy_sources[0].energy = Vec4::new(300.0, 16.0, 300.0, 1.0);
        params.energy_sources[0].weapon = Vec4::new(1.0, 0.0, 0.0, 0.0); // Energy
        params.energy_sources[1].energy = Vec4::new(400.0, 16.0, 400.0, 1.0);
        params.energy_sources[1].weapon = Vec4::new(2.0, 0.0, 0.0, 0.0); // Annihilation
        params.energy_sources[2].energy = Vec4::new(600.0, 16.0, 600.0, 1.0);
        params.energy_sources[2].weapon = Vec4::new(1.0, 0.0, 0.0, 0.0); // Unmatched distant

        let mut buf = GpuCombatLightBuffer::default();
        buf.meta.x = 2;
        buf.lights[0] = GpuCombatLight {
            pos_radius: Vec4::new(300.0, 20.5, 300.0, 96.0), // +4.5 dm lift -> d^2 = 20.25
            color_flags: Vec4::new(100.0, 200.0, 300.0, COMBAT_LIGHT_FLAG_BOUNCE),
        };
        buf.lights[1] = GpuCombatLight {
            pos_radius: Vec4::new(400.0, 21.5, 400.0, 125.0), // +5.5 dm lift -> d^2 = 30.25
            color_flags: Vec4::new(200.0, 100.0, 300.0, COMBAT_LIGHT_FLAG_BOUNCE),
        };
        pack_fallback_energy_lights(&params, &mut buf);
        assert_eq!(
            buf.meta.x, 3,
            "lifted Energy (+4.5 dm) and Annihilation (+5.5 dm) must be deduped, keeping only the unmatched source"
        );
        assert!((buf.lights[2].pos_radius.x - 600.0).abs() < 1e-3);

        // 2. Toroidal seam-crossing dirty span in `TerrainWindow` must split into tight boxes,
        //    never expanding to a full-window AABB.
        let win = crate::gas::TerrainWindow {
            origin: [64, 0, 64],
            dims: [1280, 192, 1280],
        };
        // Row at my=16, mz=64; words 7..9 cover storage mx = 56..72, crossing wrap_x = 64!
        let row_base = (1280 * (16 + 192 * 64)) / 8;
        let aabbs = terrain_patches_world_aabbs(win, &[row_base + 7..row_base + 9]);
        assert_eq!(
            aabbs.len(),
            2,
            "toroidal X seam crossing must produce 2 edge boxes instead of 1 full-window AABB: {aabbs:?}"
        );
        for &(lo, hi) in &aabbs {
            assert!(
                (hi.x - lo.x) <= 16.0,
                "split toroidal dirty box must stay compact, got width {}",
                hi.x - lo.x
            );
        }
    }

    #[test]
    fn active_fire_lights_outputs_linear_rgb() {
        for (weapon_x, srgb) in [
            (0.0f32, Color::srgb(1.0, 0.46, 0.12)),
            (1.0f32, Color::srgb(0.24, 0.86, 1.0)),
            (2.0f32, Color::srgb(0.82, 0.36, 1.0)),
        ] {
            let mut gas = GasInput::default();
            let mut p = GasParams::default();
            p.source = Vec4::new(200.0, 20.0, 200.0, 24.0);
            p.origin = Vec4::new(150.0, 0.0, 150.0, 5.0);
            p.weapon.x = weapon_x;
            gas.atmosphere.emit(p);
            gas.advance(0);
            let lights = gas.active_fire_lights();
            assert_eq!(lights.len(), 1, "expected 1 active fire light for weapon_x={weapon_x}");
            let lin = srgb.to_linear();
            let expected = Vec3::new(lin.red, lin.green, lin.blue);
            assert!(
                (lights[0].1 - expected).length() < 1e-4,
                "active_fire_lights(weapon_x={weapon_x}) must output linear RGB {expected:?}, got {:?}",
                lights[0].1
            );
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
        assert_eq!(RadianceCacheParams::min_size().get(), 11 * 16);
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
#import bevy_pbr::irradiance_volume::{irradiance_volume_eval, irradiance_volume_light}
#import bevy_pbr::clustered_forward::ClusterableObjectIndexRanges
@fragment
fn fs_main(@location(0) wp: vec3<f32>, @location(1) n: vec3<f32>) -> @location(0) vec4<f32> {
    var ranges: ClusterableObjectIndexRanges;
    let q = irradiance_volume_eval(wp, n, &ranges);
    let legacy = irradiance_volume_light(wp, n, &ranges);
    let rgb = select(q.live_bounce, q.baked_irradiance, q.found_baked_diffuse) + legacy * 0.0;
    return vec4<f32>(rgb, q.sky_vis_scale);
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

    #[test]
    fn budgeted_l0_caps_clean_maintenance_while_preserving_full_256_dynamic_burst() {
        let origin = IVec3::new(40, 0, 40);
        let focus = origin.as_vec3() * L0_SPACING + Vec3::splat(512.0);
        let mut ages = [0u16; L0_TOTAL_BRICKS];
        let mut resets = [false; L0_TOTAL_BRICKS];
        let mut selected = Vec::new();

        // Steady-state clean frame: capped cleanly at 64 bricks/frame, rotating across all 1024 bricks in 16 frames.
        let mut visited = [false; L0_TOTAL_BRICKS];
        for _ in 0..16 {
            select_active_l0_bricks_budgeted(
                origin,
                origin,
                false,
                focus,
                &GpuCombatLightBuffer::default(),
                &[],
                64,
                &mut ages,
                &mut resets,
                &mut selected,
            );
            assert_eq!(selected.len(), 64);
            for &p in &selected {
                let bx = (p & 0xff) as usize;
                let by = ((p >> 8) & 0xff) as usize;
                let bz = ((p >> 16) & 0xff) as usize;
                visited[bx + L0_BRICKS[0] as usize * (by + L0_BRICKS[1] as usize * bz)] = true;
            }
        }
        assert!(visited.iter().all(|&v| v), "all 1024 L0 bricks must refresh across 16 steady-state frames");

        // Dynamic reset / combat burst still claims the full 256-brick ceiling immediately.
        resets[..220].fill(true);
        select_active_l0_bricks_budgeted(
            origin,
            origin,
            false,
            focus,
            &GpuCombatLightBuffer::default(),
            &[],
            64,
            &mut ages,
            &mut resets,
            &mut selected,
        );
        assert_eq!(selected.len(), L0_MAX_ACTIVE_BRICKS as usize);
        let reset_count = selected
            .iter()
            .filter(|&&p| ((p >> 24) & BRICK_FLAG_FORCE_RESET) != 0)
            .count();
        assert_eq!(reset_count, 220);

        // Extinguishing a CombatLight keeps affected bricks prioritized for `L0_COMBAT_COOLDOWN_FRAMES`
        // frames instead of dropping them to age=1 behind 15..16 frames of unlit background bricks.
        let mut ages = [15u16; L0_TOTAL_BRICKS];
        let mut resets = [false; L0_TOTAL_BRICKS];
        let mut cooldown = [0u8; L0_TOTAL_BRICKS];
        let mut flash_buf = GpuCombatLightBuffer::default();
        flash_buf.meta.x = 1;
        flash_buf.lights[0].pos_radius = Vec4::new(
            focus.x,
            origin.y as f32 * L0_SPACING + 32.0,
            focus.z,
            48.0,
        );
        select_active_l0_bricks_with_cooldown(
            origin,
            origin,
            false,
            focus,
            &flash_buf,
            &[],
            64,
            &mut ages,
            &mut resets,
            &mut cooldown,
            &mut selected,
        );
        let lit_coords: Vec<u32> = selected
            .iter()
            .filter(|&&p| ((p >> 24) & BRICK_FLAG_COMBAT_BOOST) != 0)
            .map(|&p| p & 0x00ff_ffff)
            .collect();
        assert!(!lit_coords.is_empty());

        // Next 4 frames after light turns off: every lit brick MUST still be selected immediately with COMBAT_BOOST.
        let empty_buf = GpuCombatLightBuffer::default();
        for f in 0..L0_COMBAT_COOLDOWN_FRAMES {
            select_active_l0_bricks_with_cooldown(
                origin,
                origin,
                false,
                focus,
                &empty_buf,
                &[],
                64,
                &mut ages,
                &mut resets,
                &mut cooldown,
                &mut selected,
            );
            for &coord in &lit_coords {
                assert!(
                    selected.iter().any(|&p| (p & 0x00ff_ffff) == coord
                        && ((p >> 24) & BRICK_FLAG_COMBAT_BOOST) != 0),
                    "extinguished CombatLight brick {coord:#x} must stay boosted on cooldown frame {f}"
                );
            }
        }
        // Frame 5 after extinguish: cooldown exhausted -> back to strict 64-brick steady-state budget.
        select_active_l0_bricks_with_cooldown(
            origin,
            origin,
            false,
            focus,
            &empty_buf,
            &[],
            64,
            &mut ages,
            &mut resets,
            &mut cooldown,
            &mut selected,
        );
        assert_eq!(selected.len(), 64);
    }
}
