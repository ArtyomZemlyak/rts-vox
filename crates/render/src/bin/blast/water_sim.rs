//! Dual-ring 2D GPU shallow-water solver (`256x256` `Rgba16Float` ping-pong
//! `[height, vel_x, vel_z, foam]`) with toroidal recentering, wet-mask shore
//! reflection, up to 128 blast impulses + 128 moving-unit Kelvin V-wake emitters,
//! and a lightweight optical Wave/Wake/Foam overlay scheduled inside
//! `GasSystems::Water` strictly after `draw_water` and before `render_sky`.

use super::super::{fire, water, water_probe, GasCamera, GasInput, PolygonModels, Scene};
use bevy::{
    core_pipeline::{
        core_3d::{main_opaque_pass_3d, main_transparent_pass_3d},
        prepass::ViewPrepassTextures,
        Core3d, Core3dSystems, FullscreenShader,
    },
    pbr::main_transmissive_pass_3d,
    prelude::*,
    render::{
        camera::TemporalJitter,
        diagnostic::RecordDiagnostics,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_resource::{
            binding_types::{
                storage_buffer_read_only, texture_2d, texture_depth_2d, texture_storage_2d,
                uniform_buffer,
            },
            BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
            Buffer, BufferDescriptor, BufferId, BufferUsages, CachedComputePipelineId,
            CachedRenderPipelineId, Canonical, ColorTargetState, ColorWrites,
            ComputePassDescriptor, ComputePipelineDescriptor, DynamicUniformBuffer, Extent3d,
            FragmentState, Origin3d, PipelineCache, RenderPassDescriptor, RenderPipeline,
            RenderPipelineDescriptor, ShaderStages, ShaderType, Specializer, SpecializerKey,
            StorageTextureAccess, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
            TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
            TextureUsages, TextureView, TextureViewDescriptor, TextureViewDimension, TextureViewId,
            Variants,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::{ExtractedView, ViewDepthTexture, ViewTarget},
        Render, RenderApp, RenderStartup, RenderSystems,
    },
    shader::Shader,
};
use render::{gas::GasSystems, world_light::Mood};
use sim_core::blast::water::{Water, MESH_SIDE};
use std::{collections::VecDeque, sync::Arc};

pub(super) const GRID_SIDE: usize = 256;
pub(super) const GRID_AREA: usize = GRID_SIDE * GRID_SIDE;
pub(super) const RING0_CELL_M: f32 = 0.5;
pub(super) const RING0_CELL_DM: f32 = 5.0;
pub(super) const RING1_CELL_M: f32 = 2.0;
pub(super) const RING1_CELL_DM: f32 = 20.0;
pub(super) const MAX_BLAST_IMPULSES: usize = 128;
pub(super) const MAX_WAKE_EMITTERS: usize = 128;
pub(super) const MAX_TOTAL_IMPULSES: usize = MAX_BLAST_IMPULSES + MAX_WAKE_EMITTERS;
pub(super) const MAX_WATER_DEPTH_M: f32 = 3.2;
pub(super) const GRAVITY: f32 = 9.81;

/// Shader binding slot counts for `water_sim.wgsl` (asserted in unit tests).
#[cfg(test)]
pub(super) const STEP_SAMPLED_TEXTURES: usize = 2;
#[cfg(test)]
pub(super) const STEP_STORAGE_BUFFERS: usize = 1;
#[cfg(test)]
pub(super) const OVERLAY_SAMPLED_TEXTURES: usize = 5;
#[cfg(test)]
pub(super) const OVERLAY_STORAGE_BUFFERS: usize = 0;

#[derive(Clone, Copy, Default, Debug, PartialEq, ShaderType)]
pub(super) struct WaterImpulse {
    pub pos_rad: Vec4,
    pub vel_meta: Vec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct WaterSimStepUniform {
    origin: IVec4,
    grid: Vec4,
    flags: Vec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct WaterSimOverlayUniform {
    world_from_clip: Mat4,
    camera: Vec4,
    sun: Vec4,
    key_rgb: Vec4,
    sky: Vec4,
    ring0: Vec4,
    ring1: Vec4,
    flags: Vec4,
}

#[inline]
pub(super) fn toroidal_index(cell: i32) -> usize {
    (cell as u32 & (GRID_SIDE as u32 - 1)) as usize
}

#[inline]
pub(super) fn snap_ring_origin(focus_xz_dm: Vec2, cell_dm: f32) -> [i32; 2] {
    let half = (GRID_SIDE / 2) as i32;
    [
        (focus_xz_dm.x / cell_dm).floor() as i32 - half,
        (focus_xz_dm.y / cell_dm).floor() as i32 - half,
    ]
}

/// Compute CFL-safe substeps (`<= 0.44` Courant) and per-substep `dt` in seconds.
/// Returns `(0, 0.0)` on pause so waves freeze 100% deterministically.
pub(super) fn cfl_substeps(frame_dt_s: f32, cell_m: f32, max_depth_m: f32) -> (u32, f32) {
    if !frame_dt_s.is_finite() || frame_dt_s <= 1e-6 {
        return (0, 0.0);
    }
    let dt_total = frame_dt_s.min(0.08);
    let c_max = (GRAVITY * max_depth_m.max(0.12)).sqrt();
    let dt_cfl = (0.42 * cell_m.max(0.25)) / c_max.max(0.1);
    let steps = (dt_total / dt_cfl).ceil().clamp(1.0, 4.0) as u32;
    let dt_step = (dt_total / steps as f32).min(dt_cfl);
    (steps, dt_step)
}

#[inline]
pub(super) fn pack_blast_impulse(world_xz: Vec2, radius_dm: f32, strength: f32) -> WaterImpulse {
    WaterImpulse {
        pos_rad: Vec4::new(
            world_xz.x,
            world_xz.y,
            radius_dm.clamp(4.0, 260.0),
            strength.clamp(0.0, 2.5),
        ),
        vel_meta: Vec4::new(0.0, 0.0, 0.0, 0.0),
    }
}

#[inline]
pub(super) fn pack_kelvin_wake(
    world_xz: Vec2,
    vel_xz_dm_s: Vec2,
    hull_width_dm: f32,
    hull_length_dm: f32,
    draft_strength: f32,
) -> WaterImpulse {
    WaterImpulse {
        pos_rad: Vec4::new(
            world_xz.x,
            world_xz.y,
            hull_width_dm.clamp(4.0, 80.0),
            draft_strength.clamp(0.0, 1.5),
        ),
        vel_meta: Vec4::new(
            vel_xz_dm_s.x.clamp(-250.0, 250.0),
            vel_xz_dm_s.y.clamp(-250.0, 250.0),
            1.0,
            hull_length_dm.clamp(6.0, 140.0),
        ),
    }
}

#[inline]
pub(super) fn pack_hover_wake(
    world_xz: Vec2,
    vel_xz_dm_s: Vec2,
    hull_width_dm: f32,
    hull_length_dm: f32,
    draft_strength: f32,
) -> WaterImpulse {
    let mut imp = pack_kelvin_wake(
        world_xz,
        vel_xz_dm_s,
        hull_width_dm,
        hull_length_dm,
        draft_strength,
    );
    imp.vel_meta.z = 2.0;
    imp
}

/// Plan per-ring compute dispatches for the current frame.
/// Always dispatches a zero-dt `(1, 0.0)` clear pass on reset, toroidal origin
/// shift (even when paused), or wet-mask change so newly wrapped cells never
/// show stale waves from the opposite edge of the toroidal buffer.
pub(super) fn plan_ring_steps(
    pending_reset: bool,
    sim_dt: f32,
    cell_m: f32,
    origin: [i32; 2],
    last_stepped_origin: Option<[i32; 2]>,
    wet_rev: u64,
    last_stepped_wet_rev: u64,
) -> (u32, f32, [i32; 2], bool) {
    let clear_all = pending_reset || last_stepped_origin.is_none();
    let prev_origin = last_stepped_origin.unwrap_or(origin);
    if clear_all {
        return (1, 0.0, prev_origin, true);
    }
    let (steps, dt_step) = cfl_substeps(sim_dt, cell_m, MAX_WATER_DEPTH_M);
    if steps == 0 && (prev_origin != origin || wet_rev != last_stepped_wet_rev) {
        return (1, 0.0, prev_origin, false);
    }
    (steps, dt_step, prev_origin, false)
}

/// Populate a `256x256` toroidal `R8Unorm` water-depth mask directly from
/// authoritative `Water` chunks intersecting `[origin, origin + 256)`.
/// `0` = dry shoreline/terrain, `1..=255` = cell-averaged wet depth (`0..MAX_WATER_DEPTH_M`).
pub(super) fn fill_toroidal_wet_mask(
    water: &Water,
    origin: [i32; 2],
    cell_dm: i32,
    out: &mut [u8],
) {
    debug_assert_eq!(out.len(), GRID_AREA);
    out.fill(0);
    if water.is_empty() || cell_dm <= 0 {
        return;
    }
    let min_x = origin[0].saturating_mul(cell_dm);
    let min_z = origin[1].saturating_mul(cell_dm);
    let max_x = origin[0].saturating_add(GRID_SIDE as i32).saturating_mul(cell_dm);
    let max_z = origin[1].saturating_add(GRID_SIDE as i32).saturating_mul(cell_dm);
    let cap = water.tuning.units_per_voxel.max(1) as f32;
    let chunk_dm = MESH_SIDE as i32;

    // Accumulate unclamped column water depth (dm) across all chunks per toroidal cell,
    // then divide by cell area `(cell_dm * cell_dm)` before clamping to `MAX_WATER_DEPTH_M`.
    let mut depth_dm = vec![0.0f32; GRID_AREA];
    for (chunk, _) in water.chunks() {
        let cx0 = chunk[0] as i32 * chunk_dm;
        let cz0 = chunk[2] as i32 * chunk_dm;
        if cx0 + chunk_dm <= min_x || cx0 >= max_x || cz0 + chunk_dm <= min_z || cz0 >= max_z {
            continue;
        }
        let Some((lo, hi, cells)) = water.chunk_cells(chunk) else {
            continue;
        };
        for lz in lo[2]..=hi[2] {
            let wz = cz0 + i32::from(lz);
            if wz < min_z || wz >= max_z {
                continue;
            }
            let cell_z = wz.div_euclid(cell_dm);
            let tz = toroidal_index(cell_z);
            for lx in lo[0]..=hi[0] {
                let wx = cx0 + i32::from(lx);
                if wx < min_x || wx >= max_x {
                    continue;
                }
                let mut col_sum = 0.0f32;
                for ly in lo[1]..=hi[1] {
                    let amt = cells[(usize::from(lx) << 6)
                        | (usize::from(lz) << 3)
                        | usize::from(ly)];
                    if amt > 0 {
                        col_sum += (amt as f32 / cap).min(1.0);
                    }
                }
                if col_sum > 0.0 {
                    let cell_x = wx.div_euclid(cell_dm);
                    let tx = toroidal_index(cell_x);
                    let idx = tz * GRID_SIDE + tx;
                    depth_dm[idx] += col_sum;
                }
            }
        }
    }
    let inv_cell_area = 1.0 / (cell_dm as f32 * cell_dm as f32);
    let max_depth_dm = MAX_WATER_DEPTH_M * 10.0;
    let scale = 255.0 / max_depth_dm;
    for (dst, &sum_dm) in out.iter_mut().zip(depth_dm.iter()) {
        if sum_dm > 0.0 {
            let avg_dm = (sum_dm * inv_cell_area).min(max_depth_dm);
            *dst = (avg_dm * scale).round().clamp(1.0, 255.0) as u8;
        }
    }
}

#[derive(Clone)]
pub(super) struct RingSnapshot {
    pub origin: [i32; 2],
    pub prev_origin: [i32; 2],
    pub wet_rev: u64,
    pub has_wet: bool,
    pub wet_mask: Arc<Vec<u8>>,
}

impl Default for RingSnapshot {
    fn default() -> Self {
        Self {
            origin: [0, 0],
            prev_origin: [0, 0],
            wet_rev: 0,
            has_wet: false,
            wet_mask: Arc::new(vec![0; GRID_AREA]),
        }
    }
}

/// Extracted MainWorld -> RenderWorld state for the dual-ring GPU shallow-water solver.
#[derive(Resource, Clone, ExtractResource)]
pub(super) struct WaterSimInput {
    pub active: bool,
    pub reset: bool,
    pub ring_live: [bool; 2],
    pub frame_seq: u64,
    pub sim_time: f32,
    pub sim_dt: f32,
    pub ring0: RingSnapshot,
    pub ring1: RingSnapshot,
    pub impulses: Arc<Vec<WaterImpulse>>,
    pub sun: Vec4,
    pub key_rgb: Vec4,
    pub sky: Vec4,
    pub foam_gain: f32,
    pub glint_gain: f32,
    pub caustic_gain: f32,
}

impl Default for WaterSimInput {
    fn default() -> Self {
        Self {
            active: false,
            reset: true,
            ring_live: [false, false],
            frame_seq: 0,
            sim_time: 0.0,
            sim_dt: 0.0,
            ring0: RingSnapshot::default(),
            ring1: RingSnapshot::default(),
            impulses: Arc::new(Vec::new()),
            sun: Vec4::new(-0.55, 0.6, -0.55, 1.5),
            key_rgb: Vec4::new(1.0, 0.89, 0.74, 0.0),
            sky: Vec4::new(0.28, 0.38, 0.50, 0.00048),
            foam_gain: 0.85,
            glint_gain: 0.78,
            caustic_gain: 0.65,
        }
    }
}

/// Active wave persistence window (seconds) after the last intersecting splash or
/// wake impulse before a ring returns to zero-cost dormant standby.
const WAVE_DECAY_WINDOW_S: f32 = 45.0;

#[inline]
pub(super) fn impulse_intersects_ring(
    imp: &WaterImpulse,
    origin: [i32; 2],
    cell_dm: f32,
) -> bool {
    if imp.pos_rad.w <= 0.0001 {
        return false;
    }
    let min_xz = Vec2::new(origin[0] as f32, origin[1] as f32) * cell_dm;
    let max_xz = min_xz + Vec2::splat(GRID_SIDE as f32 * cell_dm);
    let r_dm = imp.pos_rad.z.max(cell_dm * 1.15);
    let reach_dm = r_dm * 3.4 + imp.vel_meta.w.max(0.0) * 2.5;
    let p = imp.pos_rad.xy();
    p.x + reach_dm >= min_xz.x
        && p.x - reach_dm <= max_xz.x
        && p.y + reach_dm >= min_xz.y
        && p.y - reach_dm <= max_xz.y
}

#[derive(Default)]
struct CollectorState {
    generation: u64,
    last_sim_time: Option<f32>,
    ring0_origin: Option<[i32; 2]>,
    ring1_origin: Option<[i32; 2]>,
    ring0_water_rev: u64,
    ring1_water_rev: u64,
    wet_rev_counter: u64,
    ring_active_until: [Option<f32>; 2],
    seen_events: VecDeque<(u32, u32)>,
}

fn focus_on_plane(pose: &Transform, plane_y: f32) -> Vec2 {
    let eye = pose.translation;
    let fwd = pose.forward().as_vec3();
    if fwd.y < -0.05 {
        let t = ((plane_y - eye.y) / fwd.y).clamp(0.0, 6000.0);
        let hit = eye + fwd * t;
        Vec2::new(hit.x, hit.z)
    } else {
        Vec2::new(eye.x, eye.z)
    }
}

fn unit_in_or_over_water(w: &Water, pos: Vec3, is_hover: bool) -> bool {
    let (up, down) = if is_hover { (2, 12) } else { (2, 4) };
    water::has_water_in_column(w, pos, up, down)
}

/// Collect blast splashes, moving-unit Kelvin V-wakes, camera focus rings, and
/// toroidal wet masks from authoritative read-only simulation state.
#[allow(clippy::too_many_arguments)]
fn collect_water_sim_input(
    scene: Option<Res<Scene>>,
    gas: Option<Res<GasInput>>,
    mood: Option<Res<Mood>>,
    models: Option<Res<PolygonModels>>,
    effects: Option<Res<fire::Effects>>,
    water_study: Option<Res<water_probe::Probe>>,
    cameras: Query<&Transform, With<GasCamera>>,
    mut state: Local<CollectorState>,
    mut out: ResMut<WaterSimInput>,
) {
    let (Some(scene), Some(gas), Some(mood)) = (scene, gas, mood) else {
        out.active = false;
        out.sim_dt = 0.0;
        return;
    };
    let optical = *mood != Mood::Legacy
        && models.is_none_or(|m| m.0)
        && gas.params.world_quality.w > 0.5
        && !scene.sim.water.is_empty()
        && (gas.params.look.y as u32) == 0;

    if !optical {
        state.last_sim_time = None;
        state.ring0_origin = None;
        state.ring1_origin = None;
        state.ring_active_until = [None, None];
        state.seen_events.clear();
        out.active = false;
        out.reset = true;
        out.ring_live = [false, false];
        out.sim_dt = 0.0;
        return;
    }

    let reset = state.generation != scene.generation || state.last_sim_time.is_none();
    let sim_time = water::water_sim_time(&scene);
    let sim_dt = if reset || scene.paused {
        0.0
    } else {
        let prev = state.last_sim_time.unwrap_or(sim_time);
        if sim_time < prev {
            // Replay seek backward resets wave history cleanly.
            0.0
        } else {
            (sim_time - prev).clamp(0.0, 0.08)
        }
    };
    let rewind = state.last_sim_time.is_some_and(|prev| sim_time < prev);
    let full_reset = reset || rewind;
    if full_reset {
        state.generation = scene.generation;
        state.ring0_origin = None;
        state.ring1_origin = None;
        state.ring_active_until = [None, None];
        state.seen_events.clear();
    }
    state.last_sim_time = Some(sim_time);

    let plane_y = if gas.params.terrain_wrap.w > 0.5 {
        gas.params.terrain_wrap.w - 1.0
    } else {
        scene.sim.ground_level() as f32
    };
    let focus = cameras
        .iter()
        .next()
        .map_or(Vec2::ZERO, |pose| focus_on_plane(pose, plane_y));

    let wanted0 = snap_ring_origin(focus, RING0_CELL_DM);
    let wanted1 = snap_ring_origin(focus, RING1_CELL_DM);
    let water_rev = scene.sim.water.revision();

    // Hysteresis of 2 cells prevents wet-mask upload thrash on subtle camera sway.
    let update_ring = |cur: &mut Option<[i32; 2]>,
                       wanted: [i32; 2],
                       saved_rev: &mut u64,
                       cell_dm: i32,
                       snap: &mut RingSnapshot,
                       wet_counter: &mut u64| {
        let prev = cur.unwrap_or(wanted);
        let moved = (wanted[0] - prev[0]).abs() >= 2 || (wanted[1] - prev[1]).abs() >= 2;
        let next = if cur.is_none() || moved { wanted } else { prev };
        let origin_changed = cur.is_none() || next != prev;
        *cur = Some(next);
        snap.prev_origin = prev;
        snap.origin = next;
        if origin_changed || *saved_rev != water_rev {
            let mut mask = vec![0u8; GRID_AREA];
            fill_toroidal_wet_mask(&scene.sim.water, next, cell_dm, &mut mask);
            let has_wet = mask.iter().any(|&v| v > 0);
            *wet_counter = wet_counter.wrapping_add(1).max(1);
            snap.wet_rev = *wet_counter;
            snap.has_wet = has_wet;
            snap.wet_mask = Arc::new(mask);
            *saved_rev = water_rev;
        }
    };

    let st = &mut *state;
    update_ring(
        &mut st.ring0_origin,
        wanted0,
        &mut st.ring0_water_rev,
        RING0_CELL_DM as i32,
        &mut out.ring0,
        &mut st.wet_rev_counter,
    );
    update_ring(
        &mut st.ring1_origin,
        wanted1,
        &mut st.ring1_water_rev,
        RING1_CELL_DM as i32,
        &mut out.ring1,
        &mut st.wet_rev_counter,
    );

    let any_ring_wet = out.ring0.has_wet || out.ring1.has_wet;
    let r1_min = Vec2::new(out.ring1.origin[0] as f32, out.ring1.origin[1] as f32) * RING1_CELL_DM;
    let r1_max = r1_min + Vec2::splat(GRID_SIDE as f32 * RING1_CELL_DM);

    use render::gas::ground_detail::{classify_chassis, ChassisClass};
    let mut hover_positions: Vec<Vec2> = Vec::new();
    let mut wake_impulses: Vec<WaterImpulse> = Vec::new();
    if any_ring_wet {
        let wake_pad = 360.0f32;
        for u in scene
            .sim
            .units
            .iter()
            .chain((!scene.sim.battle_mode()).then_some(&scene.sim.gun))
        {
            if wake_impulses.len() >= MAX_WAKE_EMITTERS {
                break;
            }
            if !u.status.alive {
                continue;
            }
            let is_hover = classify_chassis(u) == ChassisClass::Hover;
            let speed_dm_s = u.motion.drive.vel.to_f64_lossy() as f32;
            if !is_hover && speed_dm_s.abs() < 0.35 {
                continue;
            }
            let pos = Vec3::new(
                u.motion.pos[0].to_f64_lossy() as f32,
                u.motion.pos[1].to_f64_lossy() as f32,
                u.motion.pos[2].to_f64_lossy() as f32,
            );
            if pos.x < r1_min.x - wake_pad
                || pos.x > r1_max.x + wake_pad
                || pos.z < r1_min.y - wake_pad
                || pos.z > r1_max.y + wake_pad
            {
                continue;
            }
            if !unit_in_or_over_water(&scene.sim.water, pos, is_hover) {
                continue;
            }
            let xz = Vec2::new(pos.x, pos.z);
            if is_hover {
                hover_positions.push(xz);
            }
            let heading = Vec2::new(
                u.pose.x.x.to_f64_lossy() as f32,
                u.pose.x.z.to_f64_lossy() as f32,
            )
            .normalize_or_zero();
            let vel_xz = heading * speed_dm_s;
            let scale_dm = u.body.mm as f32 / voxel::unit::WORLD_MM as f32;
            let width_dm = (u.body.vol.nz as f32 * scale_dm).clamp(6.0, 64.0);
            let length_dm = (u.body.vol.nx as f32 * scale_dm).clamp(8.0, 96.0);
            if is_hover {
                wake_impulses.push(pack_hover_wake(xz, vel_xz, width_dm, length_dm, 0.45));
            } else {
                wake_impulses.push(pack_kelvin_wake(xz, vel_xz, width_dm, length_dm, 0.82));
            }
        }
    }

    let mut impulses = Vec::with_capacity(64);
    // 1. Collect up to 128 blast/splash impulses from recent timeline events.
    if !scene.paused && any_ring_wet {
        let blast_pad = 900.0f32;
        if let Some(effects) = effects.as_deref() {
            for ev in effects.timeline.events.iter().rev() {
                if impulses.len() >= MAX_BLAST_IMPULSES {
                    break;
                }
                let age = (sim_time - ev.born).max(0.0);
                if age > 0.35 {
                    continue;
                }
                if ev.at.x < r1_min.x - blast_pad
                    || ev.at.x > r1_max.x + blast_pad
                    || ev.at.z < r1_min.y - blast_pad
                    || ev.at.z > r1_max.y + blast_pad
                {
                    continue;
                }
                let is_water_hit = matches!(ev.kind, fire::timeline::Kind::Splash)
                    || (matches!(ev.kind, fire::timeline::Kind::Blast)
                        && unit_in_or_over_water(&scene.sim.water, ev.at, true));
                if !is_water_hit {
                    continue;
                }
                let key = (ev.seed, ev.tick);
                if state.seen_events.contains(&key) {
                    continue;
                }
                if state.seen_events.len() >= 512 {
                    state.seen_events.pop_front();
                }
                state.seen_events.push_back(key);
                let is_blast = matches!(ev.kind, fire::timeline::Kind::Blast);
                let rad_dm = if is_blast {
                    (ev.radius * 1.45).clamp(14.0, 240.0)
                } else {
                    (ev.radius * 24.0).clamp(7.0, 90.0)
                };
                let strength = if is_blast {
                    (0.55 + ev.radius * 0.015).clamp(0.55, 2.2)
                } else {
                    (0.45 + ev.radius * 0.65).clamp(0.35, 1.5)
                };
                impulses.push(pack_blast_impulse(Vec2::new(ev.at.x, ev.at.z), rad_dm, strength));
            }
        }
        // Capture synthetic `--water-contact` probe ripples unconditionally when the
        // study resource is active (never blocked by battle splashes and never
        // re-ingesting periodic hover ripples in live play as blast craters).
        if water_study.is_some() {
            for (slot, r) in gas.params.ripples.iter().enumerate() {
                if r.w <= 0.0 || impulses.len() >= MAX_BLAST_IMPULSES {
                    break;
                }
                if r.z < 0.09 {
                    let r_xz = Vec2::new(r.x, r.y);
                    let near_hover = hover_positions
                        .iter()
                        .any(|&hp| hp.distance_squared(r_xz) < 12.0 * 12.0);
                    if near_hover {
                        continue;
                    }
                    let key = (0x5249_5000u32 ^ slot as u32, r.x.to_bits() ^ r.y.to_bits());
                    if !state.seen_events.contains(&key) {
                        if state.seen_events.len() >= 512 {
                            state.seen_events.pop_front();
                        }
                        state.seen_events.push_back(key);
                        impulses.push(pack_blast_impulse(
                            r_xz,
                            (r.w * 28.0).clamp(8.0, 96.0),
                            (0.45 + r.w * 0.65).clamp(0.35, 1.5),
                        ));
                    }
                }
            }
        }
    }

    // 2. Append up to 128 moving-unit Kelvin V-wake & hover downdraft emitters.
    impulses.extend(wake_impulses);

    let ring_meta = [
        (out.ring0.has_wet, out.ring0.origin, RING0_CELL_DM),
        (out.ring1.has_wet, out.ring1.origin, RING1_CELL_DM),
    ];
    let mut ring_live = [false; 2];
    for (ri, &(has_wet, origin, cell_dm)) in ring_meta.iter().enumerate() {
        if !has_wet {
            state.ring_active_until[ri] = None;
            continue;
        }
        if impulses
            .iter()
            .any(|imp| impulse_intersects_ring(imp, origin, cell_dm))
        {
            let target = sim_time + WAVE_DECAY_WINDOW_S;
            state.ring_active_until[ri] =
                Some(state.ring_active_until[ri].map_or(target, |cur| cur.max(target)));
        }
        if let Some(until) = state.ring_active_until[ri] {
            if sim_time <= until {
                ring_live[ri] = true;
            } else {
                state.ring_active_until[ri] = None;
            }
        }
    }

    out.active = true;
    out.reset = full_reset;
    out.ring_live = ring_live;
    out.frame_seq = out.frame_seq.wrapping_add(1);
    out.sim_time = sim_time;
    out.sim_dt = sim_dt;
    out.impulses = Arc::new(impulses);
    out.sun = gas.params.sun;
    out.key_rgb = gas.params.key_rgb;
    out.sky = gas.params.sky;
    out.foam_gain = match *mood {
        Mood::Overcast => 0.72,
        Mood::Dusk => 0.80,
        _ => 0.88,
    };
    out.glint_gain = match *mood {
        Mood::Overcast => 0.25,
        Mood::Dusk => 0.85,
        _ => 0.78,
    };
    out.caustic_gain = match *mood {
        Mood::Overcast => 0.15,
        Mood::Dusk => 0.50,
        _ => 0.65,
    };
}

#[derive(Resource)]
struct WaterSimShader(Handle<Shader>);

struct RingGpu {
    _state_tex: [Texture; 2],
    state_views: [TextureView; 2],
    wet_tex: Texture,
    wet_view: TextureView,
    read_idx: usize,
    uploaded_wet_rev: u64,
    last_stepped_origin: Option<[i32; 2]>,
    last_stepped_wet_rev: u64,
    cleared_zero: bool,
    step_groups: [Option<(BufferId, BindGroup)>; 2],
}

impl RingGpu {
    fn new(device: &RenderDevice, label: &'static str) -> Self {
        let size = Extent3d {
            width: GRID_SIDE as u32,
            height: GRID_SIDE as u32,
            depth_or_array_layers: 1,
        };
        let make_state = |suffix: &str| {
            let tex = device.create_texture(&TextureDescriptor {
                label: Some(suffix),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba16Float,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            let view = tex.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                ..default()
            });
            (tex, view)
        };
        let (t0, v0) = make_state(label);
        let (t1, v1) = make_state(label);
        let wet_tex = device.create_texture(&TextureDescriptor {
            label: Some("water_sim_wet_mask"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let wet_view = wet_tex.create_view(&TextureViewDescriptor::default());
        Self {
            _state_tex: [t0, t1],
            state_views: [v0, v1],
            wet_tex,
            wet_view,
            read_idx: 0,
            uploaded_wet_rev: 0,
            last_stepped_origin: None,
            last_stepped_wet_rev: 0,
            cleared_zero: false,
            step_groups: [None, None],
        }
    }

    fn current_view(&self) -> &TextureView {
        &self.state_views[self.read_idx]
    }
}

struct OverlaySpecializer;

#[derive(PartialEq, Eq, Hash, Clone, Copy, SpecializerKey)]
struct OverlayKey {
    target_format: TextureFormat,
}

impl Specializer<RenderPipeline> for OverlaySpecializer {
    type Key = OverlayKey;

    fn specialize(
        &self,
        key: Self::Key,
        descriptor: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<Self::Key>, BevyError> {
        descriptor.fragment_mut()?.set_target(
            0,
            ColorTargetState {
                format: key.target_format,
                blend: None,
                write_mask: ColorWrites::ALL,
            },
        );
        Ok(key)
    }
}

#[derive(Component)]
struct WaterOverlayPipelineId(CachedRenderPipelineId);

#[derive(Component)]
struct WaterOverlayOffset(u32);

#[derive(Resource)]
struct WaterSimGpu {
    rings: [RingGpu; 2],
    impulse_buf: Buffer,
    step_layout: BindGroupLayoutDescriptor,
    step_pipeline: CachedComputePipelineId,
    overlay_layout: BindGroupLayoutDescriptor,
    overlay_variants: Variants<RenderPipeline, OverlaySpecializer>,
    step_uniforms: DynamicUniformBuffer<WaterSimStepUniform>,
    overlay_uniforms: DynamicUniformBuffer<WaterSimOverlayUniform>,
    step_offsets: [Vec<u32>; 2],
    step_is_zero_clear: [bool; 2],
    last_stepped_seq: u64,
    pending_reset: bool,
}

type OverlayBindGroupEntry = ([TextureViewId; 5], BufferId, BindGroup);

#[derive(Component, Default)]
struct ViewWaterOverlayCache {
    slots: [Option<OverlayBindGroupEntry>; 4],
}

#[inline]
const fn water_overlay_cache_slot(r0_cur: usize, r1_cur: usize) -> usize {
    (r0_cur & 1) | ((r1_cur & 1) << 1)
}

fn init_water_sim_gpu(
    mut commands: Commands,
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
    shader: Res<WaterSimShader>,
    fullscreen: Res<FullscreenShader>,
) {
    let step_layout = BindGroupLayoutDescriptor::new(
        "water_sim_step_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::COMPUTE,
            (
                (0, uniform_buffer::<WaterSimStepUniform>(true)),
                (1, texture_2d(TextureSampleType::Float { filterable: false })),
                (2, texture_2d(TextureSampleType::Float { filterable: false })),
                (3, storage_buffer_read_only::<Vec<WaterImpulse>>(false)),
                (
                    4,
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        ),
    );
    let step_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("water_sim_step_ring".into()),
        layout: vec![step_layout.clone()],
        shader: shader.0.clone(),
        entry_point: Some("step_ring".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let overlay_layout = BindGroupLayoutDescriptor::new(
        "water_sim_overlay_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (10, texture_2d(TextureSampleType::Float { filterable: false })),
                (11, texture_depth_2d()),
                (12, texture_depth_2d()),
                (13, texture_2d(TextureSampleType::Float { filterable: false })),
                (14, texture_2d(TextureSampleType::Float { filterable: false })),
                (15, uniform_buffer::<WaterSimOverlayUniform>(true)),
            ),
        ),
    );
    let overlay_desc = RenderPipelineDescriptor {
        label: Some("water_sim_overlay_pipeline".into()),
        layout: vec![overlay_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.0.clone(),
            entry_point: Some("overlay_water".into()),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    };

    let impulse_bytes = (MAX_TOTAL_IMPULSES * std::mem::size_of::<WaterImpulse>()) as u64;
    let impulse_buf = device.create_buffer(&BufferDescriptor {
        label: Some("water_sim_impulses"),
        size: impulse_bytes,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    commands.insert_resource(WaterSimGpu {
        rings: [
            RingGpu::new(&device, "water_sim_ring0_near"),
            RingGpu::new(&device, "water_sim_ring1_far"),
        ],
        impulse_buf,
        step_layout,
        step_pipeline,
        overlay_layout,
        overlay_variants: Variants::new(OverlaySpecializer, overlay_desc),
        step_uniforms: DynamicUniformBuffer::default(),
        overlay_uniforms: DynamicUniformBuffer::default(),
        step_offsets: [Vec::new(), Vec::new()],
        step_is_zero_clear: [false; 2],
        last_stepped_seq: 0,
        pending_reset: true,
    });
}

#[allow(clippy::too_many_arguments)]
fn prepare_water_sim(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    input: Option<Res<WaterSimInput>>,
    gpu: Option<ResMut<WaterSimGpu>>,
    views: Query<
        (
            Entity,
            &ExtractedView,
            Option<&TemporalJitter>,
            Has<ViewWaterOverlayCache>,
        ),
        With<GasCamera>,
    >,
) -> Result<(), BevyError> {
    let (Some(input), Some(mut gpu)) = (input, gpu) else {
        return Ok(());
    };
    if input.reset {
        gpu.pending_reset = true;
        gpu.rings[0].cleared_zero = false;
        gpu.rings[1].cleared_zero = false;
    }
    if !input.active {
        gpu.step_offsets[0].clear();
        gpu.step_offsets[1].clear();
        gpu.step_is_zero_clear = [false; 2];
        return Ok(());
    }

    // Upload wet masks only when changed (deferring all-zero dry uploads while dormant).
    let snaps = [&input.ring0, &input.ring1];
    for (ri, snap) in snaps.iter().enumerate() {
        let needs_wet_upload = input.ring_live[ri]
            || snap.has_wet
            || gpu.rings[ri].uploaded_wet_rev == 0;
        if needs_wet_upload
            && gpu.rings[ri].uploaded_wet_rev != snap.wet_rev
            && snap.wet_mask.len() == GRID_AREA
        {
            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &gpu.rings[ri].wet_tex,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                    aspect: TextureAspect::All,
                },
                &snap.wet_mask,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(GRID_SIDE as u32),
                    rows_per_image: Some(GRID_SIDE as u32),
                },
                Extent3d {
                    width: GRID_SIDE as u32,
                    height: GRID_SIDE as u32,
                    depth_or_array_layers: 1,
                },
            );
            gpu.rings[ri].uploaded_wet_rev = snap.wet_rev;
        }
    }

    // Upload concurrent blast + Kelvin wake impulses.
    let any_live = input.ring_live[0] || input.ring_live[1];
    let impulse_count = if any_live {
        input.impulses.len().min(MAX_TOTAL_IMPULSES)
    } else {
        0
    };
    if impulse_count > 0 {
        let mut raw = Vec::with_capacity(impulse_count * 8);
        for imp in &input.impulses[..impulse_count] {
            raw.extend_from_slice(&imp.pos_rad.to_array());
            raw.extend_from_slice(&imp.vel_meta.to_array());
        }
        queue.write_buffer(&gpu.impulse_buf, 0, bytemuck::cast_slice(&raw));
    }

    // Build step dynamic uniforms for Ring 0 (0.5 m) and Ring 1 (2.0 m).
    // Dormant rings whose ping-pong state is already zeroed skip all compute steps while
    // keeping `last_stepped_origin` synced (zero state is translation-invariant), so the
    // very first active impulse injects immediately on substep 0 without `clear_all`.
    gpu.step_uniforms.clear();
    gpu.step_offsets[0].clear();
    gpu.step_offsets[1].clear();
    gpu.step_is_zero_clear = [false; 2];
    let ring_specs = [
        (RING0_CELL_M, RING0_CELL_DM, &input.ring0, 0.0f32),
        (RING1_CELL_M, RING1_CELL_DM, &input.ring1, 1.0f32),
    ];
    for (ri, &(cell_m, cell_dm, snap, ring_idx)) in ring_specs.iter().enumerate() {
        if !input.ring_live[ri] {
            if gpu.rings[ri].cleared_zero && !gpu.pending_reset {
                gpu.rings[ri].last_stepped_origin = Some(snap.origin);
                gpu.rings[ri].last_stepped_wet_rev = snap.wet_rev;
                continue;
            }
            let u = WaterSimStepUniform {
                origin: IVec4::new(snap.origin[0], snap.origin[1], snap.origin[0], snap.origin[1]),
                grid: Vec4::new(cell_m, cell_dm, 0.0, input.sim_time),
                flags: Vec4::new(1.0, 0.0, 0.0, ring_idx),
            };
            let off = gpu.step_uniforms.push(&u);
            gpu.step_offsets[ri].push(off);
            gpu.step_is_zero_clear[ri] = true;
            continue;
        }

        let (steps, dt_step, prev_stepped, clear_all) = plan_ring_steps(
            gpu.pending_reset,
            input.sim_dt,
            cell_m,
            snap.origin,
            gpu.rings[ri].last_stepped_origin,
            snap.wet_rev,
            gpu.rings[ri].last_stepped_wet_rev,
        );
        for sub in 0..steps {
            let prev_org = if sub == 0 {
                prev_stepped
            } else {
                snap.origin
            };
            let u = WaterSimStepUniform {
                origin: IVec4::new(snap.origin[0], snap.origin[1], prev_org[0], prev_org[1]),
                grid: Vec4::new(cell_m, cell_dm, dt_step, input.sim_time),
                flags: Vec4::new(
                    if clear_all && sub == 0 { 1.0 } else { 0.0 },
                    if sub == 0 && !clear_all { 1.0 } else { 0.0 },
                    if clear_all { 0.0 } else { impulse_count as f32 },
                    ring_idx,
                ),
            };
            let off = gpu.step_uniforms.push(&u);
            gpu.step_offsets[ri].push(off);
        }
    }
    if !gpu.step_offsets[0].is_empty() || !gpu.step_offsets[1].is_empty() {
        gpu.step_uniforms.write_buffer(&device, &queue);
    }

    if !any_live {
        return Ok(());
    }

    // Prepare per-view overlay uniforms and specialized render pipeline only when live waves exist.
    gpu.overlay_uniforms.clear();
    for (entity, view, jitter, has_cache) in &views {
        let mut proj = view.clip_from_view;
        if let Some(j) = jitter {
            let size = view.viewport.zw().max(UVec2::ONE).as_vec2();
            j.jitter_projection(&mut proj, size);
        }
        let world_from_clip = view.world_from_view.to_matrix() * proj.inverse();
        let cam_pos = view.world_from_view.translation();
        let u = WaterSimOverlayUniform {
            world_from_clip,
            camera: cam_pos.extend(input.sim_time),
            sun: input.sun,
            key_rgb: input.key_rgb,
            sky: input.sky,
            ring0: Vec4::new(
                input.ring0.origin[0] as f32,
                input.ring0.origin[1] as f32,
                RING0_CELL_DM,
                RING0_CELL_M,
            ),
            ring1: Vec4::new(
                input.ring1.origin[0] as f32,
                input.ring1.origin[1] as f32,
                RING1_CELL_DM,
                RING1_CELL_M,
            ),
            flags: Vec4::new(1.0, input.foam_gain, input.glint_gain, input.caustic_gain),
        };
        let off = gpu.overlay_uniforms.push(&u);
        let pipe_id = gpu.overlay_variants.specialize(
            &cache,
            OverlayKey {
                target_format: view.target_format,
            },
        )?;
        let mut ent = commands.entity(entity);
        ent.insert((WaterOverlayOffset(off), WaterOverlayPipelineId(pipe_id)));
        if !has_cache {
            ent.insert(ViewWaterOverlayCache::default());
        }
    }
    gpu.overlay_uniforms.write_buffer(&device, &queue);
    Ok(())
}

/// Core3d system ordered inside `GasSystems::Water` strictly after `draw_water`
/// (and therefore automatically before `render_sky` and `GasSystems::SkyBackground`):
/// advances the dual-ring 2D shallow-water PDE once per simulation frame, then
/// composites dynamic wave glint, caustics, Kelvin V-wakes, and foam in-place onto
/// live water pixels without flipping `ViewTarget::post_process_write()`.
fn draw_water_sim(
    view: ViewQuery<
        (
            &ViewTarget,
            &ViewDepthTexture,
            &ViewPrepassTextures,
            Option<&WaterOverlayOffset>,
            Option<&WaterOverlayPipelineId>,
            Option<&mut ViewWaterOverlayCache>,
        ),
        With<GasCamera>,
    >,
    input: Option<Res<WaterSimInput>>,
    gpu: Option<ResMut<WaterSimGpu>>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (Some(input), Some(mut gpu)) = (input, gpu) else {
        return;
    };
    if !input.active {
        return;
    }
    let any_live = input.ring_live[0] || input.ring_live[1];
    let has_pending_steps =
        gpu.last_stepped_seq != input.frame_seq && (!gpu.step_offsets[0].is_empty() || !gpu.step_offsets[1].is_empty());
    if !any_live && !has_pending_steps {
        gpu.last_stepped_seq = input.frame_seq;
        return;
    }

    let (target, view_depth, prepass, ov_offset, ov_pipe_id, ov_cache) = view.into_inner();
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();

    // 1. Step both shallow-water rings once per extracted frame sequence.
    // Only mark `last_stepped_seq`, `pending_reset`, and `last_stepped_origin`
    // after the compute pipeline is actually ready and dispatched.
    if gpu.last_stepped_seq != input.frame_seq {
        if let Some(step_pipe) = cache.get_compute_pipeline(gpu.step_pipeline) {
            let step_layout = cache.get_bind_group_layout(&gpu.step_layout);
            let device = ctx.render_device().clone();
            let snap_origins = [input.ring0.origin, input.ring1.origin];
            let snap_wet_revs = [input.ring0.wet_rev, input.ring1.wet_rev];
            let WaterSimGpu {
                rings,
                impulse_buf,
                step_uniforms,
                step_offsets,
                step_is_zero_clear,
                last_stepped_seq,
                pending_reset,
                ..
            } = &mut *gpu;
            let has_work = !step_offsets[0].is_empty() || !step_offsets[1].is_empty();
            if !has_work {
                *last_stepped_seq = input.frame_seq;
            } else if let (Some(step_buf), Some(step_binding)) =
                (step_uniforms.buffer(), step_uniforms.binding())
            {
                let step_buf_id = step_buf.id();
                let step_span = diagnostics.time_span(ctx.command_encoder(), "water-sim-step");
                let wg = (GRID_SIDE as u32).div_ceil(8);

                for ri in 0..2 {
                    for &u_off in &step_offsets[ri] {
                        let read_i = rings[ri].read_idx;
                        let write_i = 1 - read_i;
                        if rings[ri].step_groups[read_i]
                            .as_ref()
                            .is_none_or(|(id, _)| *id != step_buf_id)
                        {
                            let bg = device.create_bind_group(
                                "water_sim_step_bg",
                                &step_layout,
                                &BindGroupEntries::with_indices((
                                    (0, step_binding.clone()),
                                    (1, &rings[ri].state_views[read_i]),
                                    (2, &rings[ri].wet_view),
                                    (3, impulse_buf.as_entire_binding()),
                                    (4, &rings[ri].state_views[write_i]),
                                )),
                            );
                            rings[ri].step_groups[read_i] = Some((step_buf_id, bg));
                        }
                        let (_, bg) = rings[ri].step_groups[read_i]
                            .as_ref()
                            .expect("cached water_sim step bg");
                        {
                            let mut pass = ctx.command_encoder().begin_compute_pass(
                                &ComputePassDescriptor {
                                    label: Some("water_sim_step_ring"),
                                    timestamp_writes: None,
                                },
                            );
                            pass.set_pipeline(step_pipe);
                            pass.set_bind_group(0, bg, &[u_off]);
                            pass.dispatch_workgroups(wg, wg, 1);
                        }
                        rings[ri].read_idx = write_i;
                    }
                    if !step_offsets[ri].is_empty() {
                        rings[ri].last_stepped_origin = Some(snap_origins[ri]);
                        rings[ri].last_stepped_wet_rev = snap_wet_revs[ri];
                        rings[ri].cleared_zero = step_is_zero_clear[ri];
                    }
                }
                step_span.end(ctx.command_encoder());
                *pending_reset = false;
                *last_stepped_seq = input.frame_seq;
            }
        }
    }

    // When neither ring carries active wave energy, `overlay_water` is mathematically
    // guaranteed to `discard;` on 100% of pixels (`state == 0`, `slope == 0`, `lap == 0`),
    // so skip the 66.35 MiB 4K `copy_texture_to_texture` and fullscreen overlay pass!
    if !any_live {
        return;
    }

    let (Some(ov_offset), Some(ov_pipe_id)) = (ov_offset, ov_pipe_id) else {
        return;
    };
    let Some(bed_depth) = prepass.depth_view() else {
        return;
    };
    if !view_depth
        .texture
        .usage()
        .contains(TextureUsages::TEXTURE_BINDING)
    {
        return;
    }
    let Some(overlay_pipe) = cache.get_render_pipeline(ov_pipe_id.0) else {
        return;
    };

    // 2. Optical Wave/Wake/Foam overlay in-place on `main_texture` (matches
    // `gas::draw_water` copy-to-other + `get_unsampled_color_attachment()`, zero
    // `post_process_write()` flip inside `MainPass`, `discard;` on dry pixels).
    let (Some(ov_buf), Some(ov_binding)) = (
        gpu.overlay_uniforms.buffer(),
        gpu.overlay_uniforms.binding(),
    ) else {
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
    ctx.command_encoder().copy_texture_to_texture(
        target.main_texture().as_image_copy(),
        target.main_texture_other().as_image_copy(),
        copy_size,
    );
    let scene_copy_view = target.main_texture_other_view();
    let surf_view = view_depth.view();
    let r0_view = gpu.rings[0].current_view();
    let r1_view = gpu.rings[1].current_view();
    let tex_key = [
        scene_copy_view.id(),
        bed_depth.id(),
        surf_view.id(),
        r0_view.id(),
        r1_view.id(),
    ];
    let ov_buf_id = ov_buf.id();
    let slot_idx = water_overlay_cache_slot(gpu.rings[0].read_idx, gpu.rings[1].read_idx);
    let mut ov_cache = ov_cache;
    let mut temp_bg: Option<BindGroup> = None;
    let ov_bg: &BindGroup = if let Some(ref mut view_cache) = ov_cache {
        if view_cache.slots[slot_idx]
            .as_ref()
            .is_none_or(|(tk, bid, _)| *tk != tex_key || *bid != ov_buf_id)
        {
            let ov_layout = cache.get_bind_group_layout(&gpu.overlay_layout);
            let bg = ctx.render_device().create_bind_group(
                "water_sim_overlay_bg",
                &ov_layout,
                &BindGroupEntries::with_indices((
                    (10, scene_copy_view),
                    (11, bed_depth),
                    (12, surf_view),
                    (13, r0_view),
                    (14, r1_view),
                    (15, ov_binding),
                )),
            );
            view_cache.slots[slot_idx] = Some((tex_key, ov_buf_id, bg));
        }
        &view_cache.slots[slot_idx]
            .as_ref()
            .expect("cached view water_sim_overlay_bg")
            .2
    } else {
        let ov_layout = cache.get_bind_group_layout(&gpu.overlay_layout);
        temp_bg.insert(ctx.render_device().create_bind_group(
            "water_sim_overlay_bg",
            &ov_layout,
            &BindGroupEntries::with_indices((
                (10, scene_copy_view),
                (11, bed_depth),
                (12, surf_view),
                (13, r0_view),
                (14, r1_view),
                (15, ov_binding),
            )),
        ))
    };

    let ov_span = diagnostics.time_span(ctx.command_encoder(), "water-sim-overlay");
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("water_sim_overlay_pass"),
            color_attachments: &[Some(target.get_unsampled_color_attachment())],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    pass.set_pipeline(overlay_pipe);
    pass.set_bind_group(0, ov_bg, &[ov_offset.0]);
    pass.draw(0..3, 0..1);
    drop(pass);
    drop(temp_bg);
    ov_span.end(ctx.command_encoder());
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
struct WaterSimOverlaySet;

/// Order `WaterSimOverlaySet` (`draw_water_sim`) strictly after `gas::draw_water`
/// (and any other system registered inside `GasSystems::Water`), so
/// `gas::GasPlugin::cleanup` ordering `GasSystems::Water` before `render_sky`
/// automatically keeps both water passes strictly before atmosphere aerial haze
/// and sky rendering. Uses a dedicated `SystemSet` because Bevy forbids
/// `configure_sets` directly on a `SystemTypeSet`.
fn order_water_sim_after_gas_water(schedule: &mut Schedule) {
    use bevy::ecs::schedule::NodeId;
    let sets = &schedule.graph().system_sets;
    let (Some(water_key), Some(overlay_key)) = (
        sets.get_key(GasSystems::Water.intern()),
        sets.get_key(WaterSimOverlaySet.intern()),
    ) else {
        return;
    };
    let hier = schedule.graph().hierarchy().graph();
    let prior_water_sets: Vec<_> = schedule
        .graph()
        .systems
        .iter()
        .filter_map(|(key, sys, _)| {
            let node = NodeId::System(key);
            if !hier.contains_edge(NodeId::Set(water_key), node)
                || hier.contains_edge(NodeId::Set(overlay_key), node)
            {
                return None;
            }
            sys.default_system_sets()
                .into_iter()
                .find(|set| set.system_type().is_some())
        })
        .collect();
    for prior in prior_water_sets {
        schedule.configure_sets(WaterSimOverlaySet.after(prior));
    }
}

pub(super) struct WaterSimPlugin;

impl Plugin for WaterSimPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WaterSimInput>()
            .add_plugins(ExtractResourcePlugin::<WaterSimInput>::default())
            .add_systems(
                PostUpdate,
                collect_water_sim_input.after(super::super::world_quality::publish),
            );

        if app.get_sub_app(RenderApp).is_none()
            || !app.world().contains_resource::<Assets<Shader>>()
        {
            return;
        }
        let shader = app
            .world_mut()
            .resource_mut::<Assets<Shader>>()
            .add(Shader::from_wgsl(
                include_str!("water_sim.wgsl"),
                "render/src/bin/blast/water_sim.wgsl",
            ));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(WaterSimShader(shader))
            .add_systems(RenderStartup, init_water_sim_gpu)
            .add_systems(
                Render,
                prepare_water_sim.in_set(RenderSystems::PrepareBindGroups),
            )
            .add_systems(
                Core3d,
                draw_water_sim
                    .in_set(Core3dSystems::MainPass)
                    .in_set(GasSystems::Water)
                    .in_set(WaterSimOverlaySet)
                    .after(main_opaque_pass_3d)
                    .before(GasSystems::SkyBackground)
                    .before(main_transmissive_pass_3d)
                    .before(main_transparent_pass_3d),
            );
    }

    fn finish(&self, app: &mut App) {
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app.edit_schedule(Core3d, order_water_sim_after_gas_water);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CPU mirror of the Lax-Wendroff shallow-water PDE in `water_sim.wgsl`
    /// on a compact `N x N` grid for deterministic CFL, shore-reflection, and
    /// outer-sponge stability tests.
    fn cpu_step_swe(
        n: usize,
        dx: f32,
        dt_in: f32,
        wet: &[f32],
        prev: &[Vec4],
        next: &mut [Vec4],
    ) {
        let sample = |x: i32, z: i32, center: Vec4, rx: f32, rz: f32| -> Vec4 {
            if x < 0 || z < 0 || x >= n as i32 || z >= n as i32 {
                return Vec4::ZERO;
            }
            let idx = z as usize * n + x as usize;
            if wet[idx] <= 0.002 {
                Vec4::new(center.x, center.y * rx, center.z * rz, center.w)
            } else {
                prev[idx]
            }
        };
        let inv_2dx = 0.5 / dx;
        for z in 0..n {
            for x in 0..n {
                let idx = z * n + x;
                let w = wet[idx];
                if w <= 0.002 {
                    next[idx] = Vec4::ZERO;
                    continue;
                }
                let s_c = prev[idx];
                let depth_m = (w * MAX_WATER_DEPTH_M).clamp(0.12, MAX_WATER_DEPTH_M);
                let phase_c = (GRAVITY * depth_m).sqrt();
                let courant = (phase_c * dt_in / dx).min(0.44);
                let dt = courant * dx / phase_c.max(0.1);
                let lw = 0.55 * courant * courant;

                let xi = x as i32;
                let zi = z as i32;
                let s_l = sample(xi - 1, zi, s_c, -1.0, 1.0);
                let s_r = sample(xi + 1, zi, s_c, -1.0, 1.0);
                let s_d = sample(xi, zi - 1, s_c, 1.0, -1.0);
                let s_u = sample(xi, zi + 1, s_c, 1.0, -1.0);

                let dh_dx = (s_r.x - s_l.x) * inv_2dx;
                let dh_dz = (s_u.x - s_d.x) * inv_2dx;
                let dvx_dx = (s_r.y - s_l.y) * inv_2dx;
                let dvz_dz = (s_u.z - s_d.z) * inv_2dx;

                let lap_h = s_l.x + s_r.x + s_d.x + s_u.x - 4.0 * s_c.x;
                let lap_vx = s_l.y + s_r.y + s_d.y + s_u.y - 4.0 * s_c.y;
                let lap_vz = s_l.z + s_r.z + s_d.z + s_u.z - 4.0 * s_c.z;

                let edge = x.min(n - 1 - x).min(z).min(n - 1 - z) as f32;
                let sponge_t = (1.0 - edge / 8.0).max(0.0);
                let sponge = (-dt * 10.5 * sponge_t * sponge_t).exp();
                let drag_v = (-dt * (0.30 + 0.16 / (0.15 + depth_m))).exp();
                let drag_h = (-dt * 0.14).exp();

                let vx = ((s_c.y - GRAVITY * dh_dx * dt + lw * lap_vx) * drag_v * sponge)
                    .clamp(-6.0, 6.0);
                let vz = ((s_c.z - GRAVITY * dh_dz * dt + lw * lap_vz) * drag_v * sponge)
                    .clamp(-6.0, 6.0);
                let h = ((s_c.x - depth_m * (dvx_dx + dvz_dz) * dt + lw * lap_h) * drag_h * sponge)
                    .clamp(-1.8, 1.8);
                next[idx] = Vec4::new(h, vx, vz, s_c.w * (-dt * 0.45).exp());
            }
        }
    }

    #[test]
    fn cfl_substeps_stays_within_courant_bound_and_freezes_on_pause() {
        assert_eq!(cfl_substeps(0.0, RING0_CELL_M, MAX_WATER_DEPTH_M), (0, 0.0));
        assert_eq!(cfl_substeps(-0.05, RING0_CELL_M, MAX_WATER_DEPTH_M), (0, 0.0));
        assert_eq!(cfl_substeps(f32::NAN, RING0_CELL_M, MAX_WATER_DEPTH_M), (0, 0.0));

        let c_max = (GRAVITY * MAX_WATER_DEPTH_M).sqrt();
        for cell_m in [RING0_CELL_M, RING1_CELL_M] {
            for dt in [1.0 / 120.0, 1.0 / 60.0, 1.0 / 30.0, 0.05, 0.25] {
                let (steps, dt_step) = cfl_substeps(dt, cell_m, MAX_WATER_DEPTH_M);
                assert!((1..=4).contains(&steps));
                let courant = c_max * dt_step / cell_m;
                assert!(
                    courant <= 0.4201,
                    "CFL violation for cell={cell_m}, dt={dt}: courant={courant}"
                );
            }
        }
    }

    #[test]
    fn toroidal_scroll_preserves_interior_cells_and_wraps_negatives_without_mod() {
        assert_eq!(toroidal_index(0), 0);
        assert_eq!(toroidal_index(-1), 255);
        assert_eq!(toroidal_index(-256), 0);
        assert_eq!(toroidal_index(-257), 255);
        assert_eq!(toroidal_index(256), 0);
        assert_eq!(toroidal_index(515), 3);

        // Shifting origin by (+7, -5) keeps every shared world cell at identical toroidal slot.
        let o0 = snap_ring_origin(Vec2::new(1000.0, 1000.0), RING0_CELL_DM);
        let o1 = [o0[0] + 7, o0[1] - 5];
        for wz in (o0[1].max(o1[1]))..(o0[1] + GRID_SIDE as i32).min(o1[1] + GRID_SIDE as i32) {
            for wx in (o0[0].max(o1[0]))..(o0[0] + GRID_SIDE as i32).min(o1[0] + GRID_SIDE as i32) {
                assert_eq!(toroidal_index(wx), (wx as u32 & 255) as usize);
                assert_eq!(toroidal_index(wz), (wz as u32 & 255) as usize);
            }
        }
    }

    #[test]
    fn shallow_water_cpu_mirror_is_stable_reflects_at_shore_and_absorbs_at_border() {
        let n = 48usize;
        let mut wet = vec![0.5f32; n * n];
        // Build a dry berm down column x = 24 separating left and right basins.
        for z in 0..n {
            wet[z * n + 24] = 0.0;
        }
        let mut a = vec![Vec4::ZERO; n * n];
        let mut b = vec![Vec4::ZERO; n * n];
        // Inject a localized blast crater in the left basin at (18, 24).
        for z in 0..n {
            for x in 0..24 {
                let dx = (x as f32 - 18.0) * RING0_CELL_M;
                let dz = (z as f32 - 24.0) * RING0_CELL_M;
                let r2 = dx * dx + dz * dz;
                a[z * n + x].x = -0.65 * (-r2 / 2.2).exp();
            }
        }
        let (_, dt_step) = cfl_substeps(1.0 / 60.0, RING0_CELL_M, MAX_WATER_DEPTH_M);
        let mut peak_at_shore = 0.0f32;
        let mut max_abs_h = 0.0f32;
        for step in 0..240 {
            cpu_step_swe(n, RING0_CELL_M, dt_step, &wet, &a, &mut b);
            std::mem::swap(&mut a, &mut b);
            for z in 0..n {
                for x in 0..n {
                    let s = a[z * n + x];
                    assert!(s.is_finite(), "non-finite SWE state at step {step} ({x},{z})");
                    max_abs_h = max_abs_h.max(s.x.abs());
                    if x > 24 {
                        assert_eq!(
                            s.x, 0.0,
                            "wave leaked across dry shoreline berm at step {step} ({x},{z})"
                        );
                    }
                }
            }
            peak_at_shore = peak_at_shore.max(a[24 * n + 23].x.abs());
        }
        assert!(max_abs_h < 1.2, "SWE diverged: max |h| = {max_abs_h}");
        assert!(
            peak_at_shore > 0.03,
            "wave failed to reach and reflect at shoreline: {peak_at_shore}"
        );
        let late_peak = a.iter().map(|v| v.x.abs()).fold(0.0f32, f32::max);
        assert!(
            late_peak < 0.20,
            "outer sponge + drag failed to dissipate late wave energy: {late_peak}"
        );
    }

    #[test]
    fn kelvin_wake_and_blast_impulse_packing_respects_128_plus_128_caps() {
        let blast = pack_blast_impulse(Vec2::new(420.0, 510.0), 32.0, 1.4);
        assert_eq!(blast.vel_meta.z, 0.0);
        assert_eq!(blast.pos_rad, Vec4::new(420.0, 510.0, 32.0, 1.4));

        let wake = pack_kelvin_wake(Vec2::new(420.0, 510.0), Vec2::new(18.0, -6.0), 16.0, 28.0, 0.8);
        assert_eq!(wake.vel_meta.z, 1.0);
        assert_eq!(wake.vel_meta.x, 18.0);
        assert_eq!(wake.vel_meta.y, -6.0);
        assert_eq!(wake.vel_meta.w, 28.0);
        let hover = pack_hover_wake(Vec2::new(420.0, 510.0), Vec2::ZERO, 16.0, 24.0, 0.45);
        assert_eq!(hover.vel_meta.z, 2.0);
        assert_eq!(MAX_BLAST_IMPULSES, 128);
        assert_eq!(MAX_WAKE_EMITTERS, 128);
        assert_eq!(MAX_TOTAL_IMPULSES, 256);

        // Wet mask packs wet chunks toroidally and leaves dry cells zero.
        let mut w = Water::new();
        for y in 4..8 {
            assert!(w.edit_volume([20, y, 25], true));
        }
        let origin = snap_ring_origin(Vec2::new(20.0, 25.0), RING0_CELL_DM);
        let mut mask = vec![0u8; GRID_AREA];
        fill_toroidal_wet_mask(&w, origin, RING0_CELL_DM as i32, &mut mask);
        let tx = toroidal_index(20i32.div_euclid(RING0_CELL_DM as i32));
        let tz = toroidal_index(25i32.div_euclid(RING0_CELL_DM as i32));
        assert!(mask[tz * GRID_SIDE + tx] > 0);
        assert_eq!(mask[toroidal_index(100) * GRID_SIDE + toroidal_index(100)], 0);
    }

    #[test]
    fn wet_mask_averages_column_depths_so_shallow_puddle_does_not_saturate_to_max_depth() {
        // Build a ~13 cm (1.32 dm mean: 1.0 dm base across all columns + 2nd dm on 32% of columns)
        // puddle spanning an entire 20x20 dm Ring 1 cell (400 columns, 16 Ring 0 cells).
        // Before the P0-4 averaging fix, summing 25 columns saturated Ring 0 to 255 (3.2 m)
        // and summing 400 columns saturated Ring 1 to 255 (3.2 m)!
        let mut w = Water::new();
        for z in 20..40 {
            for x in 20..40 {
                assert!(w.edit_volume([x, 4, z], true));
                let lx = (x - 20) % 5;
                let lz = (z - 20) % 5;
                if lx * 5 + lz < 8 {
                    assert!(w.edit_volume([x, 5, z], true));
                }
            }
        }
        // Expected average depth = (25 + 8) / 25 = 1.32 dm = 13.2 cm -> round(1.32 / 32.0 * 255) = 11.
        let origin0 = snap_ring_origin(Vec2::new(30.0, 30.0), RING0_CELL_DM);
        let mut mask0 = vec![0u8; GRID_AREA];
        fill_toroidal_wet_mask(&w, origin0, RING0_CELL_DM as i32, &mut mask0);
        let q0 = mask0
            [toroidal_index(25i32.div_euclid(5)) * GRID_SIDE + toroidal_index(25i32.div_euclid(5))];
        assert!(
            (9..=13).contains(&q0),
            "Ring 0 13 cm puddle must quantize near ~11 (0.132 m), NOT saturate to 255 (3.2 m): got {q0}"
        );

        // Ring 1 (cell_dm = 20): expected quantized value = 11 (NOT 255!).
        let origin1 = snap_ring_origin(Vec2::new(30.0, 30.0), RING1_CELL_DM);
        let mut mask1 = vec![0u8; GRID_AREA];
        fill_toroidal_wet_mask(&w, origin1, RING1_CELL_DM as i32, &mut mask1);
        let q1 = mask1[toroidal_index(20i32.div_euclid(20)) * GRID_SIDE
            + toroidal_index(20i32.div_euclid(20))];
        assert!(
            (9..=13).contains(&q1),
            "Ring 1 13 cm puddle must quantize near ~11 (0.132 m), NOT saturate to 255 (3.2 m): got {q1}"
        );

        // Deep 1.6 m (16 dm) cell quantizes near half-scale (~128).
        let mut deep = Water::new();
        for z in 0..5 {
            for x in 0..5 {
                for y in 2..18 {
                    assert!(deep.edit_volume([x, y, z], true));
                }
            }
        }
        let origin_d = snap_ring_origin(Vec2::new(2.0, 2.0), RING0_CELL_DM);
        let mut mask_d = vec![0u8; GRID_AREA];
        fill_toroidal_wet_mask(&deep, origin_d, RING0_CELL_DM as i32, &mut mask_d);
        let qd = mask_d[toroidal_index(0) * GRID_SIDE + toroidal_index(0)];
        assert!(
            (126..=130).contains(&qd),
            "1.6 m basin should quantize near 128, got {qd}"
        );
    }

    #[test]
    fn shallow_water_pde_is_von_neumann_stable_at_courant_042_in_open_basin() {
        // Worst-case Courant = 0.42, full depth wet = 1.0, excited with the previously
        // unstable diagonal Fourier mode (theta_x = 0.8, theta_z = 0.8) in a large
        // interior basin far from the border sponge.
        let n = 64usize;
        let wet = vec![1.0f32; n * n];
        let mut a = vec![Vec4::ZERO; n * n];
        let mut b = vec![Vec4::ZERO; n * n];
        for z in 12..(n - 12) {
            for x in 12..(n - 12) {
                let env = (((x as f32 - 32.0).powi(2) + (z as f32 - 32.0).powi(2)) / -128.0).exp();
                let wave = (0.8 * x as f32 + 0.8 * z as f32).cos();
                a[z * n + x].x = 0.45 * env * wave;
            }
        }
        let c_max = (GRAVITY * MAX_WATER_DEPTH_M).sqrt();
        let dt_cfl_042 = 0.42 * RING0_CELL_M / c_max;
        let energy = |grid: &[Vec4]| -> f32 {
            grid.iter()
                .map(|s| GRAVITY * s.x * s.x + MAX_WATER_DEPTH_M * (s.y * s.y + s.z * s.z))
                .sum()
        };
        let initial_energy = energy(&a);
        assert!(initial_energy > 1.0);
        let mut max_abs_h = 0.0f32;
        for step in 0..250 {
            cpu_step_swe(n, RING0_CELL_M, dt_cfl_042, &wet, &a, &mut b);
            std::mem::swap(&mut a, &mut b);
            let step_peak = a.iter().map(|s| s.x.abs()).fold(0.0f32, f32::max);
            assert!(
                step_peak.is_finite() && step_peak < 0.75,
                "SWE von-Neumann instability at step {step}: peak |h| = {step_peak}"
            );
            max_abs_h = max_abs_h.max(step_peak);
        }
        let final_energy = energy(&a);
        assert!(
            final_energy < initial_energy * 0.25,
            "SWE energy failed to decay at Courant 0.42: initial={initial_energy:.3}, final={final_energy:.3}, peak={max_abs_h:.3}"
        );
    }

    #[test]
    fn plan_ring_steps_clears_toroidal_wrap_on_paused_pan_and_latches_reset() {
        // Initial unstepped ring forces a full clear pass even when paused.
        let (steps, dt, prev, clear_all) =
            plan_ring_steps(false, 0.0, RING0_CELL_M, [10, 20], None, 1, 0);
        assert_eq!((steps, dt, prev, clear_all), (1, 0.0, [10, 20], true));

        // Paused with identical origin & wet_rev does zero work.
        let (steps, dt, prev, clear_all) =
            plan_ring_steps(false, 0.0, RING0_CELL_M, [10, 20], Some([10, 20]), 1, 1);
        assert_eq!((steps, dt, prev, clear_all), (0, 0.0, [10, 20], false));

        // Paused camera pan shifts origin -> must dispatch a zero-dt (1, 0.0) wrap clear
        // referencing the true last-stepped origin so exposed edge cells zero out cleanly.
        let (steps, dt, prev, clear_all) =
            plan_ring_steps(false, 0.0, RING0_CELL_M, [14, 18], Some([10, 20]), 2, 1);
        assert_eq!((steps, dt, prev, clear_all), (1, 0.0, [10, 20], false));

        // Pending reset latches full clear even when sim_dt > 0.
        let (steps, dt, _, clear_all) =
            plan_ring_steps(true, 1.0 / 60.0, RING0_CELL_M, [14, 18], Some([14, 18]), 2, 2);
        assert_eq!((steps, dt, clear_all), (1, 0.0, true));
    }

    #[test]
    fn water_sim_orders_inside_gas_water_after_draw_water_and_before_render_sky() {
        #[derive(Resource, Default)]
        struct Log(Vec<&'static str>);

        fn fake_draw_water(mut l: ResMut<Log>) {
            l.0.push("draw_water");
        }
        fn fake_water_sim(mut l: ResMut<Log>) {
            l.0.push("draw_water_sim");
        }
        fn fake_render_sky(mut l: ResMut<Log>) {
            l.0.push("render_sky");
        }
        fn fake_sky_bg(mut l: ResMut<Log>) {
            l.0.push("sky_bg");
        }

        // 1. Run `order_water_sim_after_gas_water` on a schedule executing real order.
        let mut world = World::new();
        world.init_resource::<Log>();
        let mut schedule = Schedule::new(Core3d);
        schedule.add_systems((
            fake_draw_water
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water)
                .before(GasSystems::SkyBackground),
            fake_water_sim
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water)
                .in_set(WaterSimOverlaySet)
                .before(GasSystems::SkyBackground),
            fake_render_sky
                .in_set(Core3dSystems::MainPass)
                .after(GasSystems::Water)
                .before(GasSystems::SkyBackground),
            fake_sky_bg
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::SkyBackground)
                .after(GasSystems::Water),
        ));
        order_water_sim_after_gas_water(&mut schedule);
        schedule.run(&mut world);
        assert_eq!(
            world.resource::<Log>().0,
            vec!["draw_water", "draw_water_sim", "render_sky", "sky_bg"]
        );

        // 2. Also verify the real `draw_water_sim` system initializes cleanly in Core3d.
        let mut real_sched = Schedule::new(Core3d);
        real_sched.add_systems((
            fake_draw_water
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water),
            draw_water_sim
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water)
                .in_set(WaterSimOverlaySet),
            fake_render_sky
                .in_set(Core3dSystems::MainPass)
                .after(GasSystems::Water),
        ));
        order_water_sim_after_gas_water(&mut real_sched);
        use bevy::ecs::schedule::{IntoSystemSet, NodeId};
        let sets = &real_sched.graph().system_sets;
        let overlay_key = sets
            .get_key(WaterSimOverlaySet.intern())
            .expect("WaterSimOverlaySet");
        let water_set_key = sets
            .get_key(fake_draw_water.into_system_set().intern())
            .expect("fake_draw_water set");
        let gas_water_key = sets
            .get_key(GasSystems::Water.intern())
            .expect("GasSystems::Water");
        let dep = real_sched.graph().dependency().graph();
        let hier = real_sched.graph().hierarchy().graph();
        assert!(
            dep.contains_edge(NodeId::Set(water_set_key), NodeId::Set(overlay_key)),
            "WaterSimOverlaySet must be ordered strictly after prior GasSystems::Water systems"
        );
        let sim_sys_node = real_sched
            .graph()
            .systems
            .iter()
            .find_map(|(k, _, _)| {
                let node = NodeId::System(k);
                hier.contains_edge(NodeId::Set(overlay_key), node)
                    .then_some(node)
            })
            .expect("draw_water_sim node");
        assert!(
            hier.contains_edge(NodeId::Set(gas_water_key), sim_sys_node),
            "draw_water_sim must reside inside GasSystems::Water so gas.rs orders it before render_sky"
        );
        let mut real_world = World::new();
        real_world.init_resource::<Log>();
        real_sched
            .initialize(&mut real_world)
            .expect("valid Core3d graph");
    }

    #[test]
    fn water_sim_wgsl_validates_in_naga_and_respects_slot_and_syntax_invariants() {
        use bevy::render::render_resource::{DownlevelFlags, WgpuFeatures};
        use bevy::shader::{ShaderCache, ValidateShader};
        let src = include_str!("water_sim.wgsl");
        for (line_no, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            assert!(
                !code.trim_start().starts_with('#'),
                "water_sim.wgsl:{line_no} contains forbidden directive"
            );
            assert!(
                !code.contains('%'),
                "water_sim.wgsl:{line_no} contains forbidden modulo op: `{code}`"
            );
            assert!(
                !code.contains("normalize("),
                "water_sim.wgsl:{line_no} contains unguarded normalize(): `{code}`"
            );
        }
        assert!(STEP_SAMPLED_TEXTURES <= 16);
        assert!(STEP_STORAGE_BUFFERS <= 8);
        assert!(OVERLAY_SAMPLED_TEXTURES <= 16);
        assert!(OVERLAY_STORAGE_BUFFERS <= 8);

        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x74B3_0002),
        };
        let mut shader = Shader::from_wgsl(src.to_owned(), "water_sim.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|e| panic!("water_sim.wgsl failed Naga validation: {e:?}"));
    }

    #[test]
    fn impulse_ring_intersection_culls_zero_amp_or_distant_impulses_and_matches_reach() {
        let origin = [250, 500];
        let cell_dm = 4.0; // min_xz = (1000, 2000), max_xz = (1000 + 2048, 2000 + 2048)

        let zero_imp = WaterImpulse {
            pos_rad: Vec4::new(1050.0, 2050.0, 24.0, 0.0),
            vel_meta: Vec4::new(1.0, 0.0, 1.0, 4.0),
        };
        assert!(
            !impulse_intersects_ring(&zero_imp, origin, cell_dm),
            "zero-amplitude impulse (pos_rad.w == 0) must never wake a ring"
        );

        let hit_imp = WaterImpulse {
            pos_rad: Vec4::new(1050.0, 2050.0, 24.0, 1.0),
            vel_meta: Vec4::new(1.0, 0.0, 1.0, 4.0),
        };
        assert!(impulse_intersects_ring(&hit_imp, origin, cell_dm));

        let far_imp = WaterImpulse {
            pos_rad: Vec4::new(1000.0 + (GRID_SIDE as f32 * cell_dm) + 200.0, 2050.0, 24.0, 1.0),
            vel_meta: Vec4::new(0.0, 0.0, 1.0, 0.0),
        };
        assert!(
            !impulse_intersects_ring(&far_imp, origin, cell_dm),
            "distant impulse outside ring + reach must not wake dormant ring"
        );

        let slots = [
            water_overlay_cache_slot(0, 0),
            water_overlay_cache_slot(1, 0),
            water_overlay_cache_slot(0, 1),
            water_overlay_cache_slot(1, 1),
        ];
        assert_eq!(
            slots,
            [0, 1, 2, 3],
            "all 4 dual-ring ping-pong states must map to disjoint per-view cache slots"
        );
    }
}
