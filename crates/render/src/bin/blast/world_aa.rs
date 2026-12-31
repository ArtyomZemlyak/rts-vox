//! Reactive-masked RTS temporal anti-aliasing + Wave B3 atmosphere/water
//! plugin registration (`water_sim`, `volumetric_mist`, `range_probe` GPU
//! synthesis). History belongs to the render camera only; recentering the
//! voxel cache is never a camera cut.

#[path = "volumetric_mist.rs"]
pub(super) mod volumetric_mist;
#[path = "water_sim.rs"]
pub(super) mod water_sim;

use super::{GasCamera, GasInput, PolygonModels, Scene};
use bevy::{
    anti_alias::{
        contrast_adaptive_sharpening::ContrastAdaptiveSharpening,
        smaa::Smaa,
        taa::TemporalAntiAliasing,
    },
    core_pipeline::{
        prepass::{
            DepthPrepass, MotionVectorPrepass, PreviousViewData, ViewPrepassTextures,
        },
        Core3d, Core3dSystems, FullscreenShader,
    },
    diagnostic::FrameCount,
    prelude::*,
    render::{
        camera::{ExtractedCamera, MipBias, TemporalJitter},
        diagnostic::RecordDiagnostics,
        extract_component::{ExtractComponent, ExtractComponentPlugin},
        render_resource::{
            binding_types::{sampler, texture_2d, texture_depth_2d, uniform_buffer},
            BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries,
            BufferId, CachedRenderPipelineId, Canonical, ColorTargetState, ColorWrites,
            DynamicUniformBuffer, Extent3d, FilterMode, FragmentState, Operations, PipelineCache,
            RenderPassColorAttachment, RenderPassDescriptor, RenderPipeline,
            RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages,
            ShaderType, Specializer, SpecializerKey, Texture, TextureDescriptor, TextureDimension,
            TextureFormat, TextureSampleType, TextureUsages, TextureView, TextureViewDescriptor,
            TextureViewDimension, TextureViewId, Variants,
        },
        renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
        view::{ExtractedView, Msaa, ViewDepthTexture, ViewTarget},
        Render, RenderApp, RenderStartup, RenderSystems,
    },
    shader::Shader,
};
use render::world_light::Mood;
use std::collections::{BTreeMap, BTreeSet};

/// Shader binding slot counts for `REACTIVE_TAA_WGSL` (asserted in tests).
#[cfg(test)]
pub(super) const MASK_SAMPLED_TEXTURES: usize = 5;
#[cfg(test)]
pub(super) const MASK_STORAGE_BUFFERS: usize = 0;
#[cfg(test)]
pub(super) const RESOLVE_SAMPLED_TEXTURES: usize = 5;
#[cfg(test)]
pub(super) const RESOLVE_STORAGE_BUFFERS: usize = 0;

/// Tuned CAS sharpening for RTS thin geometry (tank barrels, antennas, foliage).
pub(super) const RTS_CAS_STRENGTH: f32 = 0.58;

const REACTIVE_TAA_WGSL: &str = r#"
// Reactive-Masked RTS Temporal Anti-Aliasing:
// 1) Fullscreen R8Unorm reactive mask + R32Float depth history pass capturing
//    live water surfaces, HDR VFX/tracers/explosions, fast-moving unit
//    silhouettes, thin depth edges (barrels/antennas/foliage), and depth
//    disocclusions.
// 2) Reactive-modulated YCoCg variance-clipped Catmull-Rom TAA resolve with
//    Karis reversible tonemapping and tight silhouette clamping.
// Self-contained WGSL: zero #import directives, zero shader defs, zero signed %,
// zero unguarded normalize(), <= 5/16 sampled textures, 0/8 storage buffers.

struct ReactiveTaaUniform {
    params: vec4<f32>,          // x = variance_gamma, y = edge_reactive, z = water_reactive, w = vfx_reactive
    blend: vec4<f32>,           // x = min_blend, y = max_blend, z = reactive_blend, w = motion_scale
    flags: vec4<f32>,           // x = reset (0/1), y = reactive_strength, z = tonemap_hdr (0/1), w = has_prev_depth (0/1)
    depth_proj: vec4<f32>,      // view_from_clip [col2.z, col3.z, col2.w, col3.w] for current frame
    prev_depth_proj: vec4<f32>, // view_from_clip [col2.z, col3.z, col2.w, col3.w] for previous frame
    extra: vec4<f32>,           // x = has_water (0/1), y = cam_dz (dm), z = 0, w = 0
};

@group(0) @binding(0) var mask_scene: texture_2d<f32>;
@group(0) @binding(1) var mask_surf_depth: texture_depth_2d;
@group(0) @binding(2) var mask_bed_depth: texture_depth_2d;
@group(0) @binding(3) var mask_motion: texture_2d<f32>;
@group(0) @binding(4) var mask_prev_depth: texture_2d<f32>;
@group(0) @binding(5) var<uniform> mask_u: ReactiveTaaUniform;

@group(0) @binding(10) var view_target: texture_2d<f32>;
@group(0) @binding(11) var history_tex: texture_2d<f32>;
@group(0) @binding(12) var motion_tex: texture_2d<f32>;
@group(0) @binding(13) var depth_tex: texture_depth_2d;
@group(0) @binding(14) var reactive_tex: texture_2d<f32>;
@group(0) @binding(15) var nearest_smp: sampler;
@group(0) @binding(16) var linear_smp: sampler;
@group(0) @binding(17) var<uniform> res_u: ReactiveTaaUniform;

struct In {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

struct MaskOut {
    @location(0) reactive: vec4<f32>,
    @location(1) depth_out: vec4<f32>,
};

struct ResolveOut {
    @location(0) view_target: vec4<f32>,
    @location(1) history: vec4<f32>,
};

fn luma_rgb(c: vec3<f32>) -> f32 {
    return dot(max(c, vec3<f32>(0.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn max3(x: vec3<f32>) -> f32 {
    return max(x.r, max(x.g, x.b));
}

fn tonemap_karis(c: vec3<f32>) -> vec3<f32> {
    let clamped = max(c, vec3<f32>(0.0));
    return clamped / (1.0 + max3(clamped));
}

fn inv_tonemap_karis(c: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(c, vec3<f32>(0.0), vec3<f32>(0.9995));
    return clamped / max(1.0 - max3(clamped), 0.0005);
}

fn rgb_to_ycocg(rgb: vec3<f32>) -> vec3<f32> {
    let y = 0.25 * rgb.r + 0.5 * rgb.g + 0.25 * rgb.b;
    let co = 0.5 * rgb.r - 0.5 * rgb.b;
    let cg = -0.25 * rgb.r + 0.5 * rgb.g - 0.25 * rgb.b;
    return vec3<f32>(y, co, cg);
}

fn ycocg_to_rgb(yc: vec3<f32>) -> vec3<f32> {
    let r = yc.x + yc.y - yc.z;
    let g = yc.x + yc.z;
    let b = yc.x - yc.y - yc.z;
    return clamp(vec3<f32>(r, g, b), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn clip_towards_aabb_center(
    history_color: vec3<f32>,
    aabb_min: vec3<f32>,
    aabb_max: vec3<f32>,
) -> vec3<f32> {
    let p_clip = 0.5 * (aabb_max + aabb_min);
    let e_clip = 0.5 * (aabb_max - aabb_min) + vec3<f32>(1e-6);
    let v_clip = history_color - p_clip;
    let a_unit = abs(v_clip / e_clip);
    let ma_unit = max3(a_unit);
    if ma_unit > 1.0 {
        return p_clip + v_clip / ma_unit;
    }
    return history_color;
}

fn linear_view_depth(d: f32, dp: vec4<f32>) -> f32 {
    if d <= 0.0 {
        return 1e6;
    }
    let denom = dp.z * d + dp.w;
    let num = -(dp.x * d + dp.y);
    return num / max(abs(denom), 1e-6);
}

@fragment
fn build_reactive_mask(input: In) -> MaskOut {
    let dims_i = vec2<i32>(textureDimensions(mask_scene));
    let max_px = max(dims_i - vec2<i32>(1), vec2<i32>(0));
    let dims_f = max(vec2<f32>(dims_i), vec2<f32>(1.0));
    let px = clamp(vec2<i32>(input.position.xy), vec2<i32>(0), max_px);

    let surf_d = textureLoad(mask_surf_depth, px, 0);
    let bed_d = textureLoad(mask_bed_depth, px, 0);
    let c_center = textureLoad(mask_scene, px, 0).rgb;
    let mv_c = textureLoad(mask_motion, px, 0).rg;

    // 1. Live water surface (gated on active water presence + relative reverse-Z
    //    tolerance so dry non-prepass meshes never trigger false positives and
    //    shallow shores stay protected beyond 500 m).
    let is_water = mask_u.extra.x > 0.5 && surf_d > bed_d * (1.0 + 1e-5) && surf_d > 0.0;
    let r_water = select(0.0, mask_u.params.z, is_water);

    // 2. HDR VFX / tracers / plasma bolts / explosions / fire sparks.
    let l_c = luma_rgb(c_center);
    let p_l = clamp(px + vec2<i32>(-1, 0), vec2<i32>(0), max_px);
    let p_r = clamp(px + vec2<i32>(1, 0), vec2<i32>(0), max_px);
    let p_u = clamp(px + vec2<i32>(0, -1), vec2<i32>(0), max_px);
    let p_d = clamp(px + vec2<i32>(0, 1), vec2<i32>(0), max_px);

    let l_avg = 0.25 * (
        luma_rgb(textureLoad(mask_scene, p_l, 0).rgb)
        + luma_rgb(textureLoad(mask_scene, p_r, 0).rgb)
        + luma_rgb(textureLoad(mask_scene, p_u, 0).rgb)
        + luma_rgb(textureLoad(mask_scene, p_d, 0).rgb)
    );
    let luma_spike = max(l_c - l_avg, 0.0);
    let r_vfx = clamp(
        smoothstep(1.05, 3.2, l_c) * 0.88 + smoothstep(0.45, 1.85, luma_spike) * 0.72,
        0.0,
        0.96,
    ) * mask_u.params.w;

    // 3. Silhouette velocity discontinuities (moving units / projectiles); keep
    //    normal coherent RTS camera pans calm and only ramp speed_px above 12..24 px.
    let mv_px = mv_c * dims_f;
    let speed_px = length(mv_px);
    let mv_grad = max(
        max(
            length((textureLoad(mask_motion, p_l, 0).rg - mv_c) * dims_f),
            length((textureLoad(mask_motion, p_r, 0).rg - mv_c) * dims_f),
        ),
        max(
            length((textureLoad(mask_motion, p_u, 0).rg - mv_c) * dims_f),
            length((textureLoad(mask_motion, p_d, 0).rg - mv_c) * dims_f),
        ),
    );
    let r_motion = clamp(
        smoothstep(12.0, 24.0, speed_px) * 0.36 + smoothstep(0.45, 2.2, mv_grad) * 0.72,
        0.0,
        0.88,
    );

    // 4. Thin foreground geometry edges in linear view-space depth (perspective & ortho).
    let surf_z = linear_view_depth(surf_d, mask_u.depth_proj);
    let z_diff = max(
        max(
            abs(linear_view_depth(textureLoad(mask_surf_depth, p_l, 0), mask_u.depth_proj) - surf_z),
            abs(linear_view_depth(textureLoad(mask_surf_depth, p_r, 0), mask_u.depth_proj) - surf_z),
        ),
        max(
            abs(linear_view_depth(textureLoad(mask_surf_depth, p_u, 0), mask_u.depth_proj) - surf_z),
            abs(linear_view_depth(textureLoad(mask_surf_depth, p_d, 0), mask_u.depth_proj) - surf_z),
        ),
    );
    let rel_d_edge = z_diff / max(surf_z, 10.0);
    let r_edge = smoothstep(0.04, 0.28, rel_d_edge) * mask_u.params.y;

    // 5. Temporal depth disocclusion in linear view-space depth against previous frame.
    var r_disocc = 0.0;
    if mask_u.flags.x < 0.5 && mask_u.flags.w > 0.5 {
        let prev_uv = input.uv - mv_c;
        if all(prev_uv >= vec2<f32>(0.0)) && all(prev_uv <= vec2<f32>(1.0)) {
            let prev_px = clamp(vec2<i32>(floor(prev_uv * dims_f)), vec2<i32>(0), max_px);
            let prev_d = textureLoad(mask_prev_depth, prev_px, 0).r;
            let prev_z = linear_view_depth(prev_d, mask_u.prev_depth_proj) + mask_u.extra.y;
            // A significantly closer previous depth means a moving foreground unit
            // just uncovered background terrain or sky here -> reject stale ghost history.
            if prev_z + max(6.0, surf_z * 0.005) < surf_z {
                r_disocc = 1.0;
            }
        } else {
            r_disocc = 1.0;
        }
    }

    let reactive = clamp(
        max(max(r_water, r_vfx), max(max(r_motion, r_edge), r_disocc)) * mask_u.flags.y,
        0.0,
        1.0,
    );
    return MaskOut(vec4<f32>(reactive, 0.0, 0.0, 1.0), vec4<f32>(surf_d, 0.0, 0.0, 1.0));
}

fn fetch_current_ycocg(uv: vec2<f32>) -> vec3<f32> {
    var c = textureSampleLevel(view_target, nearest_smp, uv, 0.0).rgb;
    if res_u.flags.z > 0.5 {
        c = tonemap_karis(c);
    }
    return rgb_to_ycocg(c);
}

fn sample_history_clamped(uv: vec2<f32>, tex_size: vec2<f32>, texel_size: vec2<f32>) -> vec3<f32> {
    let sample_pos = uv * tex_size;
    let center = floor(sample_pos - vec2<f32>(0.5)) + vec2<f32>(0.5);
    let f = sample_pos - center;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = vec2<f32>(1.0) + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let t0 = (center - vec2<f32>(1.0)) * texel_size;
    let t3 = (center + vec2<f32>(2.0)) * texel_size;
    let t12 = (center + w2 / max(w12, vec2<f32>(1e-5))) * texel_size;

    let c_top = textureSampleLevel(history_tex, linear_smp, vec2<f32>(t12.x, t0.y), 0.0).rgb;
    let c_left = textureSampleLevel(history_tex, linear_smp, vec2<f32>(t0.x, t12.y), 0.0).rgb;
    let c_mid = textureSampleLevel(history_tex, linear_smp, vec2<f32>(t12.x, t12.y), 0.0).rgb;
    let c_right = textureSampleLevel(history_tex, linear_smp, vec2<f32>(t3.x, t12.y), 0.0).rgb;
    let c_bot = textureSampleLevel(history_tex, linear_smp, vec2<f32>(t12.x, t3.y), 0.0).rgb;

    let wt_top = w12.x * w0.y;
    let wt_left = w0.x * w12.y;
    let wt_mid = w12.x * w12.y;
    let wt_right = w3.x * w12.y;
    let wt_bot = w12.x * w3.y;
    let wt_sum = max(wt_top + wt_left + wt_mid + wt_right + wt_bot, 1e-5);
    let catmull = (c_top * wt_top + c_left * wt_left + c_mid * wt_mid + c_right * wt_right + c_bot * wt_bot) / wt_sum;
    let lo = min(c_mid, min(min(c_top, c_bot), min(c_left, c_right)));
    let hi = max(c_mid, max(max(c_top, c_bot), max(c_left, c_right)));
    return clamp(catmull, lo, hi);
}

@fragment
fn resolve_reactive_taa(input: In) -> ResolveOut {
    let tex_size = max(vec2<f32>(textureDimensions(view_target)), vec2<f32>(1.0));
    let texel_size = vec2<f32>(1.0) / tex_size;

    let orig = textureSampleLevel(view_target, nearest_smp, input.uv, 0.0);
    var curr_tm = orig.rgb;
    if res_u.flags.z > 0.5 {
        curr_tm = tonemap_karis(curr_tm);
    }

    var resolved = curr_tm;
    var confidence = 1.0;

    if res_u.flags.x < 0.5 {
        // 5-tap closest-depth (reverse-Z max) motion vector dilation preserves thin barrels/edges.
        let off = texel_size * 1.5;
        let uv_tl = input.uv + vec2<f32>(-off.x, off.y);
        let uv_tr = input.uv + vec2<f32>(off.x, off.y);
        let uv_bl = input.uv + vec2<f32>(-off.x, -off.y);
        let uv_br = input.uv + vec2<f32>(off.x, -off.y);

        var closest_uv = input.uv;
        var closest_d = textureSampleLevel(depth_tex, nearest_smp, input.uv, 0);
        let d_tl = textureSampleLevel(depth_tex, nearest_smp, uv_tl, 0);
        let d_tr = textureSampleLevel(depth_tex, nearest_smp, uv_tr, 0);
        let d_bl = textureSampleLevel(depth_tex, nearest_smp, uv_bl, 0);
        let d_br = textureSampleLevel(depth_tex, nearest_smp, uv_br, 0);
        if d_tl > closest_d { closest_uv = uv_tl; closest_d = d_tl; }
        if d_tr > closest_d { closest_uv = uv_tr; closest_d = d_tr; }
        if d_bl > closest_d { closest_uv = uv_bl; closest_d = d_bl; }
        if d_br > closest_d { closest_uv = uv_br; }

        let mv = textureSampleLevel(motion_tex, nearest_smp, closest_uv, 0.0).rg;
        let history_uv = input.uv - mv;
        let reactive = max(
            textureSampleLevel(reactive_tex, nearest_smp, input.uv, 0.0).r,
            textureSampleLevel(reactive_tex, nearest_smp, closest_uv, 0.0).r * 0.85,
        );

        let in_bounds = all(history_uv >= vec2<f32>(0.001)) && all(history_uv <= vec2<f32>(0.999));
        if in_bounds {
            let hist_raw = sample_history_clamped(history_uv, tex_size, texel_size);

            // 3x3 YCoCg variance clipping blended with tight 5-tap cross-plus bounds.
            let s_tl = fetch_current_ycocg(input.uv + vec2<f32>(-texel_size.x, texel_size.y));
            let s_tm = fetch_current_ycocg(input.uv + vec2<f32>(0.0, texel_size.y));
            let s_tr = fetch_current_ycocg(input.uv + vec2<f32>(texel_size.x, texel_size.y));
            let s_ml = fetch_current_ycocg(input.uv + vec2<f32>(-texel_size.x, 0.0));
            let s_mm = rgb_to_ycocg(curr_tm);
            let s_mr = fetch_current_ycocg(input.uv + vec2<f32>(texel_size.x, 0.0));
            let s_bl = fetch_current_ycocg(input.uv + vec2<f32>(-texel_size.x, -texel_size.y));
            let s_bm = fetch_current_ycocg(input.uv + vec2<f32>(0.0, -texel_size.y));
            let s_br = fetch_current_ycocg(input.uv + vec2<f32>(texel_size.x, -texel_size.y));

            let m1 = s_tl + s_tm + s_tr + s_ml + s_mm + s_mr + s_bl + s_bm + s_br;
            let m2 = s_tl * s_tl + s_tm * s_tm + s_tr * s_tr
                + s_ml * s_ml + s_mm * s_mm + s_mr * s_mr
                + s_bl * s_bl + s_bm * s_bm + s_br * s_br;
            let mean = m1 * (1.0 / 9.0);
            let std_dev = sqrt(max(m2 * (1.0 / 9.0) - mean * mean, vec3<f32>(0.0)));

            let cross_min = min(s_mm, min(min(s_tm, s_bm), min(s_ml, s_mr)));
            let cross_max = max(s_mm, max(max(s_tm, s_bm), max(s_ml, s_mr)));
            let full_min = min(cross_min, min(min(s_tl, s_tr), min(s_bl, s_br)));
            let full_max = max(cross_max, max(max(s_tl, s_tr), max(s_bl, s_br)));
            let box_min = mix(full_min, cross_min, 0.5);
            let box_max = mix(full_max, cross_max, 0.5);

            // Tighten variance clipping aggressively on reactive pixels (water, VFX, moving edges).
            let gamma = mix(res_u.params.x, 0.62, reactive);
            let aabb_min = max(box_min, mean - std_dev * gamma);
            let aabb_max = min(box_max, mean + std_dev * gamma);

            var hist_yc = rgb_to_ycocg(hist_raw);
            hist_yc = clip_towards_aabb_center(hist_yc, aabb_min, aabb_max);
            let hist_rgb = ycocg_to_rgb(hist_yc);

            let prev_conf = textureSampleLevel(history_tex, nearest_smp, history_uv, 0.0).a;
            let px_speed = length(mv * tex_size);
            let motion_w = smoothstep(0.05, max(res_u.blend.w, 0.5), px_speed);
            confidence = select(1.0, min(prev_conf + 1.0, 16.0), px_speed < 0.05 && reactive < 0.15);

            let settled = clamp(1.0 / max(confidence, 1.0), res_u.blend.x, res_u.blend.y);
            let base_alpha = mix(settled, res_u.blend.y, motion_w);
            let alpha = clamp(mix(base_alpha, res_u.blend.z, reactive), res_u.blend.x, 1.0);
            resolved = mix(hist_rgb, curr_tm, alpha);
        }
    }

    var out_rgb = resolved;
    if res_u.flags.z > 0.5 {
        out_rgb = inv_tonemap_karis(resolved);
    }
    return ResolveOut(vec4<f32>(out_rgb, orig.a), vec4<f32>(resolved, confidence));
}
"#;

#[derive(Clone, Copy)]
struct Shot {
    generation: u64,
    mood: Mood,
    models: bool,
    tick: u32,
    eye: Vec3,
    direction: Quat,
    scale: f32,
    orthographic: bool,
    resolution: Option<UVec2>,
}

/// Treat discontinuous repositioning the same for temporal AA and for
/// directional LOD hysteresis. Quaternion signs do not change orientation.
pub(super) fn camera_cut(
    old_eye: Vec3,
    eye: Vec3,
    old_dir: Quat,
    dir: Quat,
    magnification: f32,
) -> bool {
    eye.distance_squared(old_eye) > 160.0 * 160.0
        || dir.dot(old_dir).abs() < 0.991
        || !(0.8..=1.25).contains(&magnification)
}

impl Shot {
    fn discontinuity(self, last: Self) -> bool {
        if !self.scale.is_finite()
            || !last.scale.is_finite()
            || self.scale <= 1e-6
            || last.scale <= 1e-6
        {
            return true;
        }
        let magnification = self.scale / last.scale;
        let ortho_zoom_jump = self.orthographic && !(0.85..=1.18).contains(&magnification);
        let tick_jump = self.tick < last.tick || self.tick.saturating_sub(last.tick) > 20;
        self.generation != last.generation
            || self.mood != last.mood
            || self.models != last.models
            || tick_jump
            || self.orthographic != last.orthographic
            || self.resolution != last.resolution
            || ortho_zoom_jump
            || camera_cut(
                last.eye,
                self.eye,
                last.direction,
                self.direction,
                magnification,
            )
    }
}

/// Extract linear view-space depth reconstruction constants from `clip_from_view`.
/// Works identically for infinite reverse-Z perspective and reverse-Z orthographic.
#[inline]
pub(super) fn depth_proj_params(clip_from_view: Mat4) -> Vec4 {
    let inv = clip_from_view.inverse();
    Vec4::new(inv.z_axis.z, inv.w_axis.z, inv.z_axis.w, inv.w_axis.w)
}

#[cfg(test)]
#[inline]
pub(super) fn linear_view_depth(d: f32, dp: Vec4) -> f32 {
    if d <= 0.0 {
        return 1e6;
    }
    let denom = dp.z * d + dp.w;
    let num = -(dp.x * d + dp.y);
    num / denom.abs().max(1e-6)
}

#[cfg(test)]
#[inline]
pub(super) fn depth_disoccluded(
    prev_d: f32,
    surf_d: f32,
    prev_dp: Vec4,
    curr_dp: Vec4,
    cam_dz: f32,
) -> bool {
    let surf_z = linear_view_depth(surf_d, curr_dp);
    let prev_z = linear_view_depth(prev_d, prev_dp) + cam_dz;
    prev_z + (surf_z * 0.005).max(6.0) < surf_z
}

/// CPU mirror of the reactive-mask weight combiner for unit invariant verification.
#[cfg(test)]
pub(super) fn reactive_weight(
    is_water: bool,
    hdr_luma: f32,
    luma_spike: f32,
    pixel_speed: f32,
    motion_grad: f32,
    rel_depth_edge: f32,
    disoccluded: bool,
    cfg: &RtsReactiveTaa,
) -> f32 {
    let smooth = |lo: f32, hi: f32, x: f32| {
        let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let r_water = if is_water { cfg.water_reactive } else { 0.0 };
    let r_vfx = (smooth(1.05, 3.2, hdr_luma) * 0.88 + smooth(0.45, 1.85, luma_spike) * 0.72)
        .clamp(0.0, 0.96)
        * cfg.vfx_reactive;
    let r_motion = (smooth(12.0, 24.0, pixel_speed) * 0.36
        + smooth(0.45, 2.2, motion_grad) * 0.72)
        .clamp(0.0, 0.88);
    let r_edge = smooth(0.04, 0.28, rel_depth_edge) * cfg.edge_reactive;
    let r_disocc = if disoccluded { 1.0 } else { 0.0 };
    (r_water
        .max(r_vfx)
        .max(r_motion)
        .max(r_edge)
        .max(r_disocc)
        * cfg.reactive_strength)
        .clamp(0.0, 1.0)
}

/// CPU mirror of the reactive-modulated TAA blend factor and variance gamma.
#[cfg(test)]
pub(super) fn reactive_blend_and_gamma(reactive: f32, cfg: &RtsReactiveTaa) -> (f32, f32) {
    let r = reactive.clamp(0.0, 1.0);
    let alpha = (cfg.min_blend + (cfg.reactive_blend - cfg.min_blend) * r).clamp(cfg.min_blend, 1.0);
    let gamma = cfg.variance_gamma + (0.62 - cfg.variance_gamma) * r;
    (alpha, gamma)
}

/// Extracted per-camera settings for Reactive-Masked RTS TAA.
/// Directly requires `(TemporalJitter, MipBias, DepthPrepass, MotionVectorPrepass)`
/// without attaching Bevy's stock `TemporalAntiAliasing` (zero double-TAA race and
/// zero unused 63 MiB stock TAA history texture allocation at 4K).
#[derive(Component, Clone, Copy, Debug, ExtractComponent)]
#[require(TemporalJitter, MipBias, DepthPrepass, MotionVectorPrepass)]
pub(super) struct RtsReactiveTaa {
    pub reset: bool,
    pub reactive_strength: f32,
    pub variance_gamma: f32,
    pub min_blend: f32,
    pub max_blend: f32,
    pub reactive_blend: f32,
    pub water_reactive: f32,
    pub vfx_reactive: f32,
    pub edge_reactive: f32,
}

impl Default for RtsReactiveTaa {
    fn default() -> Self {
        Self {
            reset: true,
            reactive_strength: 1.0,
            variance_gamma: 1.05,
            min_blend: 0.06,
            max_blend: 0.22,
            reactive_blend: 0.92,
            water_reactive: 0.74,
            vfx_reactive: 1.0,
            edge_reactive: 0.42,
        }
    }
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ReactiveTaaUniform {
    params: Vec4,
    blend: Vec4,
    flags: Vec4,
    depth_proj: Vec4,
    prev_depth_proj: Vec4,
    extra: Vec4,
}

#[derive(Resource)]
struct ReactiveTaaShader(Handle<Shader>);

struct ResolveSpecializer;

#[derive(PartialEq, Eq, Hash, Clone, Copy, SpecializerKey)]
struct ResolveKey {
    target_format: TextureFormat,
}

impl Specializer<RenderPipeline> for ResolveSpecializer {
    type Key = ResolveKey;

    fn specialize(
        &self,
        key: Self::Key,
        descriptor: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<Self::Key>, BevyError> {
        let target = ColorTargetState {
            format: key.target_format,
            blend: None,
            write_mask: ColorWrites::ALL,
        };
        let frag = descriptor.fragment_mut()?;
        frag.set_target(0, target.clone());
        frag.set_target(1, target);
        Ok(key)
    }
}

#[derive(Resource)]
struct ReactiveTaaPipeline {
    mask_layout: BindGroupLayoutDescriptor,
    mask_pipe: CachedRenderPipelineId,
    resolve_layout: BindGroupLayoutDescriptor,
    resolve_variants: Variants<RenderPipeline, ResolveSpecializer>,
    nearest_sampler: Sampler,
    linear_sampler: Sampler,
    uniforms: DynamicUniformBuffer<ReactiveTaaUniform>,
}

#[derive(Component)]
struct ViewReactiveTaa {
    size: Extent3d,
    format: TextureFormat,
    _reactive_tex: Texture,
    reactive_view: TextureView,
    _history_tex: [Texture; 2],
    history_views: [TextureView; 2],
    _depth_tex: [Texture; 2],
    depth_views: [TextureView; 2],
    read_idx: usize,
    has_history: bool,
    prev_depth_proj: Vec4,
    prev_eye: Vec3,
    uniform_offset: u32,
    resolve_pipe: CachedRenderPipelineId,
    cached_mask_bg: [Option<([TextureViewId; 5], BufferId, BindGroup)>; 2],
    cached_resolve_bg: [Option<([TextureViewId; 5], BufferId, BindGroup)>; 2],
}

impl ViewReactiveTaa {
    fn new(
        device: &RenderDevice,
        size: Extent3d,
        format: TextureFormat,
        resolve_pipe: CachedRenderPipelineId,
    ) -> Self {
        let size = Extent3d {
            width: size.width.max(1),
            height: size.height.max(1),
            depth_or_array_layers: 1,
        };
        let reactive_tex = device.create_texture(&TextureDescriptor {
            label: Some("rts_taa_reactive_r8"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R8Unorm,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let reactive_view = reactive_tex.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2),
            ..default()
        });
        let make_pair = |label: &'static str, fmt: TextureFormat| {
            let mk = || {
                let t = device.create_texture(&TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: fmt,
                    usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let v = t.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2),
                    ..default()
                });
                (t, v)
            };
            let (t0, v0) = mk();
            let (t1, v1) = mk();
            ([t0, t1], [v0, v1])
        };
        let (history_tex, history_views) = make_pair("rts_taa_history", format);
        let (depth_tex, depth_views) = make_pair("rts_taa_prev_depth", TextureFormat::R32Float);
        Self {
            size,
            format,
            _reactive_tex: reactive_tex,
            reactive_view,
            _history_tex: history_tex,
            history_views,
            _depth_tex: depth_tex,
            depth_views,
            read_idx: 0,
            has_history: false,
            prev_depth_proj: Vec4::ZERO,
            prev_eye: Vec3::ZERO,
            uniform_offset: 0,
            resolve_pipe,
            cached_mask_bg: [None, None],
            cached_resolve_bg: [None, None],
        }
    }

    fn resize_if_needed(&mut self, device: &RenderDevice, size: Extent3d, format: TextureFormat) {
        let wanted = Extent3d {
            width: size.width.max(1),
            height: size.height.max(1),
            depth_or_array_layers: 1,
        };
        if self.size != wanted || self.format != format {
            let pipe = self.resolve_pipe;
            *self = Self::new(device, wanted, format, pipe);
        }
    }
}

fn init_reactive_taa_pipeline(
    mut commands: Commands,
    device: Res<RenderDevice>,
    cache: Res<PipelineCache>,
    shader: Res<ReactiveTaaShader>,
    fullscreen: Res<FullscreenShader>,
) {
    let mask_layout = BindGroupLayoutDescriptor::new(
        "rts_taa_reactive_mask_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (0, texture_2d(TextureSampleType::Float { filterable: false })),
                (1, texture_depth_2d()),
                (2, texture_depth_2d()),
                (3, texture_2d(TextureSampleType::Float { filterable: false })),
                (4, texture_2d(TextureSampleType::Float { filterable: false })),
                (5, uniform_buffer::<ReactiveTaaUniform>(true)),
            ),
        ),
    );
    let mask_pipe = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("rts_taa_reactive_mask".into()),
        layout: vec![mask_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.0.clone(),
            entry_point: Some("build_reactive_mask".into()),
            targets: vec![
                Some(ColorTargetState {
                    format: TextureFormat::R8Unorm,
                    blend: None,
                    write_mask: ColorWrites::RED,
                }),
                Some(ColorTargetState {
                    format: TextureFormat::R32Float,
                    blend: None,
                    write_mask: ColorWrites::RED,
                }),
            ],
            ..default()
        }),
        ..default()
    });

    let resolve_layout = BindGroupLayoutDescriptor::new(
        "rts_taa_resolve_layout",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::FRAGMENT,
            (
                (10, texture_2d(TextureSampleType::Float { filterable: true })),
                (11, texture_2d(TextureSampleType::Float { filterable: true })),
                (12, texture_2d(TextureSampleType::Float { filterable: true })),
                (13, texture_depth_2d()),
                (14, texture_2d(TextureSampleType::Float { filterable: true })),
                (15, sampler(SamplerBindingType::NonFiltering)),
                (16, sampler(SamplerBindingType::Filtering)),
                (17, uniform_buffer::<ReactiveTaaUniform>(true)),
            ),
        ),
    );
    let resolve_desc = RenderPipelineDescriptor {
        label: Some("rts_taa_resolve".into()),
        layout: vec![resolve_layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader: shader.0.clone(),
            entry_point: Some("resolve_reactive_taa".into()),
            targets: vec![
                Some(ColorTargetState {
                    format: TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                }),
                Some(ColorTargetState {
                    format: TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                }),
            ],
            ..default()
        }),
        ..default()
    };

    let nearest_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("rts_taa_nearest"),
        mag_filter: FilterMode::Nearest,
        min_filter: FilterMode::Nearest,
        ..default()
    });
    let linear_sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("rts_taa_linear"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });

    commands.insert_resource(ReactiveTaaPipeline {
        mask_layout,
        mask_pipe,
        resolve_layout,
        resolve_variants: Variants::new(ResolveSpecializer, resolve_desc),
        nearest_sampler,
        linear_sampler,
        uniforms: DynamicUniformBuffer::default(),
    });
}

/// Halton (2, 3) - 0.5 subpixel jitter sequence matching Bevy's stock TAA phase
/// so `gas::temporal::stabilise_jitter` (in `RenderSystems::Queue`) scales ortho
/// offsets identically without attaching `TemporalAntiAliasing` or allocating
/// unused stock TAA history buffers.
const HALTON_2_3: [Vec2; 8] = [
    Vec2::new(0.0, 0.0),
    Vec2::new(0.0, -0.16666666),
    Vec2::new(-0.25, 0.16666669),
    Vec2::new(0.25, -0.3888889),
    Vec2::new(-0.375, -0.055555552),
    Vec2::new(0.125, 0.2777778),
    Vec2::new(-0.125, -0.2777778),
    Vec2::new(0.375, 0.055555582),
];

fn prepare_reactive_taa_jitter(
    frame_count: Res<FrameCount>,
    mut query: Query<&mut TemporalJitter, (With<GasCamera>, With<RtsReactiveTaa>)>,
) {
    let offset = HALTON_2_3[frame_count.0 as usize & 7];
    for mut jitter in &mut query {
        jitter.offset = offset;
    }
}

#[allow(clippy::type_complexity)]
fn prepare_reactive_taa(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    gas: Option<Res<GasInput>>,
    pipe: Option<ResMut<ReactiveTaaPipeline>>,
    mut views: Query<
        (
            Entity,
            &ExtractedCamera,
            &ExtractedView,
            &RtsReactiveTaa,
            Option<&PreviousViewData>,
            Option<&mut ViewReactiveTaa>,
        ),
        With<GasCamera>,
    >,
) -> Result<(), BevyError> {
    let Some(mut pipe) = pipe else {
        return Ok(());
    };
    let has_water = gas.as_deref().is_some_and(|g| {
        g.params.world_quality.w > 0.5
            && (g.params.look.y as u32) == 0
            && g.water_regions.values().any(|v| !v.is_empty())
    });
    let water_flag = if has_water { 1.0 } else { 0.0 };

    pipe.uniforms.clear();
    for (entity, camera, view, cfg, prev_view, existing) in &mut views {
        let dims = camera
            .physical_target_size
            .or(camera.physical_viewport_size)
            .unwrap_or_else(|| view.viewport.zw().max(UVec2::ONE));
        let size = Extent3d {
            width: dims.x.max(1),
            height: dims.y.max(1),
            depth_or_array_layers: 1,
        };
        let resolve_pipe = pipe.resolve_variants.specialize(
            &cache,
            ResolveKey {
                target_format: view.target_format,
            },
        )?;
        let curr_dp = depth_proj_params(view.clip_from_view);
        let curr_eye = view.world_from_view.translation();
        let curr_fwd = view.world_from_view.forward().as_vec3();
        let requested_reset = cfg.reset;

        if let Some(mut v) = existing {
            v.resize_if_needed(&device, size, view.target_format);
            v.resolve_pipe = resolve_pipe;
            if requested_reset {
                v.has_history = false;
            }
            let reset = requested_reset || !v.has_history;
            let prev_dp = if reset {
                curr_dp
            } else {
                prev_view.map_or(v.prev_depth_proj, |p| depth_proj_params(p.clip_from_view))
            };
            let prev_eye = prev_view
                .map(|p| p.view_from_world.inverse().w_axis.truncate())
                .filter(|e| e.is_finite())
                .unwrap_or(v.prev_eye);
            let cam_dz = if reset {
                0.0
            } else {
                (prev_eye - curr_eye).dot(curr_fwd)
            };
            let u = ReactiveTaaUniform {
                params: Vec4::new(
                    cfg.variance_gamma,
                    cfg.edge_reactive,
                    cfg.water_reactive,
                    cfg.vfx_reactive,
                ),
                blend: Vec4::new(cfg.min_blend, cfg.max_blend, cfg.reactive_blend, 3.0),
                flags: Vec4::new(
                    if reset { 1.0 } else { 0.0 },
                    cfg.reactive_strength,
                    if camera.hdr { 1.0 } else { 0.0 },
                    if v.has_history && !reset { 1.0 } else { 0.0 },
                ),
                depth_proj: curr_dp,
                prev_depth_proj: prev_dp,
                extra: Vec4::new(water_flag, cam_dz, 0.0, 0.0),
            };
            v.prev_depth_proj = curr_dp;
            v.prev_eye = curr_eye;
            v.uniform_offset = pipe.uniforms.push(&u);
        } else {
            let mut created = ViewReactiveTaa::new(&device, size, view.target_format, resolve_pipe);
            created.prev_depth_proj = curr_dp;
            created.prev_eye = curr_eye;
            let u = ReactiveTaaUniform {
                params: Vec4::new(
                    cfg.variance_gamma,
                    cfg.edge_reactive,
                    cfg.water_reactive,
                    cfg.vfx_reactive,
                ),
                blend: Vec4::new(cfg.min_blend, cfg.max_blend, cfg.reactive_blend, 3.0),
                flags: Vec4::new(
                    1.0,
                    cfg.reactive_strength,
                    if camera.hdr { 1.0 } else { 0.0 },
                    0.0,
                ),
                depth_proj: curr_dp,
                prev_depth_proj: curr_dp,
                extra: Vec4::new(water_flag, 0.0, 0.0, 0.0),
            };
            created.uniform_offset = pipe.uniforms.push(&u);
            commands.entity(entity).insert(created);
        }
    }
    pipe.uniforms.write_buffer(&device, &queue);
    Ok(())
}

fn draw_reactive_taa(
    view: ViewQuery<
        (
            &ExtractedCamera,
            &ViewTarget,
            &ViewDepthTexture,
            &ViewPrepassTextures,
            &Msaa,
            &mut ViewReactiveTaa,
        ),
        With<GasCamera>,
    >,
    pipe: Option<Res<ReactiveTaaPipeline>>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let Some(pipe) = pipe else {
        return;
    };
    let (camera, target, view_depth, prepass, msaa, mut rt) = view.into_inner();
    if *msaa != Msaa::Off {
        return;
    }
    let (
        Some(mask_pipe),
        Some(resolve_pipe),
        Some(bed_depth),
        Some(motion_view),
        Some(u_binding),
        Some(u_buf),
    ) = (
        cache.get_render_pipeline(pipe.mask_pipe),
        cache.get_render_pipeline(rt.resolve_pipe),
        prepass.depth_view(),
        prepass.motion_vectors_view(),
        pipe.uniforms.binding(),
        pipe.uniforms.buffer(),
    )
    else {
        return;
    };
    let u_buf_id = u_buf.id();

    let surf_depth_view = if view_depth
        .texture
        .usage()
        .contains(TextureUsages::TEXTURE_BINDING)
    {
        view_depth.view()
    } else {
        bed_depth
    };

    let read_i = rt.read_idx;
    let write_i = 1 - read_i;
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "rts-reactive-taa");

    // 1. Build R8Unorm reactive mask + current depth snapshot.
    let mask_tex_key = [
        target.main_texture_view().id(),
        surf_depth_view.id(),
        bed_depth.id(),
        motion_view.id(),
        rt.depth_views[read_i].id(),
    ];
    if rt.cached_mask_bg[read_i]
        .as_ref()
        .is_none_or(|(tk, bk, _)| *tk != mask_tex_key || *bk != u_buf_id)
    {
        let bg = ctx.render_device().create_bind_group(
            "rts_taa_reactive_mask_bg",
            &cache.get_bind_group_layout(&pipe.mask_layout),
            &BindGroupEntries::with_indices((
                (0, target.main_texture_view()),
                (1, surf_depth_view),
                (2, bed_depth),
                (3, motion_view),
                (4, &rt.depth_views[read_i]),
                (5, u_binding.clone()),
            )),
        );
        rt.cached_mask_bg[read_i] = Some((mask_tex_key, u_buf_id, bg));
    }
    let mask_bg = &rt.cached_mask_bg[read_i].as_ref().unwrap().2;
    {
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("rts_taa_reactive_mask_pass"),
                color_attachments: &[
                    Some(RenderPassColorAttachment {
                        view: &rt.reactive_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations::default(),
                    }),
                    Some(RenderPassColorAttachment {
                        view: &rt.depth_views[write_i],
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations::default(),
                    }),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(mask_pipe);
        pass.set_bind_group(0, mask_bg, &[rt.uniform_offset]);
        if let Some(vp) = camera.viewport.as_ref() {
            pass.set_viewport(
                vp.physical_position.x as f32,
                vp.physical_position.y as f32,
                vp.physical_size.x as f32,
                vp.physical_size.y as f32,
                vp.depth.start,
                vp.depth.end,
            );
        }
        pass.draw(0..3, 0..1);
    }

    // 2. Reactive-masked YCoCg variance-clipped Catmull-Rom TAA resolve.
    let post = target.post_process_write();
    let resolve_tex_key = [
        post.source.id(),
        rt.history_views[read_i].id(),
        motion_view.id(),
        surf_depth_view.id(),
        rt.reactive_view.id(),
    ];
    if rt.cached_resolve_bg[read_i]
        .as_ref()
        .is_none_or(|(tk, bk, _)| *tk != resolve_tex_key || *bk != u_buf_id)
    {
        let bg = ctx.render_device().create_bind_group(
            "rts_taa_resolve_bg",
            &cache.get_bind_group_layout(&pipe.resolve_layout),
            &BindGroupEntries::with_indices((
                (10, post.source),
                (11, &rt.history_views[read_i]),
                (12, motion_view),
                (13, surf_depth_view),
                (14, &rt.reactive_view),
                (15, &pipe.nearest_sampler),
                (16, &pipe.linear_sampler),
                (17, u_binding),
            )),
        );
        rt.cached_resolve_bg[read_i] = Some((resolve_tex_key, u_buf_id, bg));
    }
    let resolve_bg = &rt.cached_resolve_bg[read_i].as_ref().unwrap().2;
    {
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("rts_taa_resolve_pass"),
                color_attachments: &[
                    Some(RenderPassColorAttachment {
                        view: post.destination,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations::default(),
                    }),
                    Some(RenderPassColorAttachment {
                        view: &rt.history_views[write_i],
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations::default(),
                    }),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(resolve_pipe);
        pass.set_bind_group(0, resolve_bg, &[rt.uniform_offset]);
        if let Some(vp) = camera.viewport.as_ref() {
            pass.set_viewport(
                vp.physical_position.x as f32,
                vp.physical_position.y as f32,
                vp.physical_size.x as f32,
                vp.physical_size.y as f32,
                vp.depth.start,
                vp.depth.end,
            );
        }
        pass.draw(0..3, 0..1);
    }

    rt.read_idx = write_i;
    rt.has_history = true;
    span.end(ctx.command_encoder());
}

struct ReactiveTaaPlugin;

impl Plugin for ReactiveTaaPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(ExtractComponentPlugin::<RtsReactiveTaa>::default());

        if app.get_sub_app(RenderApp).is_none()
            || !app.world().contains_resource::<Assets<Shader>>()
        {
            return;
        }
        let shader = app
            .world_mut()
            .resource_mut::<Assets<Shader>>()
            .add(Shader::from_wgsl(
                REACTIVE_TAA_WGSL,
                "render/src/bin/blast/reactive_taa.wgsl",
            ));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render_app
            .insert_resource(ReactiveTaaShader(shader))
            .add_systems(RenderStartup, init_reactive_taa_pipeline)
            .add_systems(
                Render,
                (
                    prepare_reactive_taa_jitter.in_set(RenderSystems::PrepareViews),
                    prepare_reactive_taa.in_set(RenderSystems::PrepareBindGroups),
                ),
            )
            .add_systems(
                Core3d,
                draw_reactive_taa.in_set(Core3dSystems::EarlyPostProcess),
            );
    }
}

#[derive(Resource)]
struct WaveB3Configured;

#[derive(Resource)]
struct ReactiveTaaConfigured;

/// Ensure every `GasCamera`'s `Camera3d` exposes `TextureUsages::TEXTURE_BINDING`
/// on its main depth buffer so `WaterSimPlugin`, `VolumetricMistPlugin`, and
/// `ReactiveTaaPlugin` can sample it in both default SMAA and temporal AA modes.
fn ensure_depth_texture_binding(
    mut cameras: Query<
        &mut Camera3d,
        (With<GasCamera>, Or<(Added<GasCamera>, Changed<Camera3d>)>),
    >,
) {
    for mut cam3d in &mut cameras {
        let usages = TextureUsages::from(cam3d.depth_texture_usages);
        if !usages.contains(TextureUsages::TEXTURE_BINDING) {
            cam3d.depth_texture_usages = (usages | TextureUsages::TEXTURE_BINDING).into();
        }
    }
}

fn install(
    mut commands: Commands,
    cameras: Query<Entity, (With<GasCamera>, Without<RtsReactiveTaa>)>,
) {
    for entity in &cameras {
        commands
            .entity(entity)
            .remove::<(Smaa, TemporalAntiAliasing)>()
            .insert((
                RtsReactiveTaa::default(),
                ContrastAdaptiveSharpening {
                    sharpening_strength: RTS_CAS_STRENGTH,
                    denoise: true,
                    ..default()
                },
            ));
    }
}

fn reset_on_cut(
    scene: Res<Scene>,
    mood: Res<Mood>,
    models: Res<PolygonModels>,
    mut last: Local<BTreeMap<Entity, Shot>>,
    mut cameras: Query<(Entity, &Transform, &Camera, &mut RtsReactiveTaa), With<GasCamera>>,
) {
    let mut seen: BTreeSet<Entity> = BTreeSet::new();
    for (entity, pose, camera, mut rts_taa) in &mut cameras {
        seen.insert(entity);
        let clip = camera.clip_from_view();
        let shot = Shot {
            generation: scene.generation,
            mood: *mood,
            models: models.0,
            tick: scene.sim.tick,
            eye: pose.translation,
            direction: pose.rotation,
            scale: clip.y_axis.y.abs(),
            orthographic: clip.w_axis.w == 1.,
            resolution: camera.physical_viewport_size(),
        };
        let cut = last
            .insert(entity, shot)
            .is_none_or(|old| shot.discontinuity(old));
        rts_taa.reset = cut;
    }
    last.retain(|e, _| seen.contains(e));
}

/// Unconditional Wave B3 visual-system registration (runs in BOTH default SMAA
/// and temporal AA modes). Idempotent: safe to call from `grass::plugin` and
/// again from `world_aa::configure` without double-adding plugins or systems.
pub(super) fn configure_wave_b3(app: &mut App) {
    if app.world().contains_resource::<WaveB3Configured>() {
        return;
    }
    app.insert_resource(WaveB3Configured)
        .add_plugins((
            water_sim::WaterSimPlugin,
            volumetric_mist::VolumetricMistPlugin,
            super::range_probe::RangeProbeGpuPlugin,
        ))
        .add_systems(PostUpdate, ensure_depth_texture_binding);
}

/// Reactive-Masked RTS Temporal Anti-Aliasing (enabled by default; opt out via `--world-aa spatial` or `--no-taa`).
pub(super) fn configure(app: &mut App) {
    configure_wave_b3(app);
    if app.world().contains_resource::<ReactiveTaaConfigured>() {
        return;
    }
    app.insert_resource(ReactiveTaaConfigured)
        .add_plugins(ReactiveTaaPlugin)
        .add_systems(
            PostUpdate,
            (
                install.before(reset_on_cut),
                reset_on_cut.after(bevy::camera::CameraUpdateSystems),
            ),
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_cuts_reset_history_but_physical_window_steps_do_not() {
        let first = Shot {
            generation: 1,
            mood: Mood::Golden,
            models: true,
            tick: 20,
            eye: Vec3::new(4150., 570., 3350.),
            direction: Quat::IDENTITY,
            scale: 1.,
            orthographic: false,
            resolution: Some(UVec2::new(1920, 1080)),
        };
        let moved = Shot {
            eye: first.eye + Vec3::X * 8.,
            tick: 21,
            ..first
        };
        assert!(!moved.discontinuity(first));
        assert!(!Shot {
            direction: -first.direction,
            ..first
        }
        .discontinuity(first));
        for cut in [
            Shot {
                eye: first.eye + Vec3::Z * 230.,
                ..first
            },
            Shot {
                generation: 2,
                ..first
            },
            Shot { tick: 0, ..first },
            Shot { tick: 55, ..first },
            Shot {
                mood: Mood::Overcast,
                ..first
            },
            Shot {
                models: false,
                ..first
            },
            Shot { scale: 2., ..first },
            Shot {
                resolution: None,
                ..first
            },
            Shot {
                orthographic: true,
                ..first
            },
            Shot {
                direction: Quat::from_rotation_y(1.),
                ..first
            },
        ] {
            assert!(cut.discontinuity(first));
        }

        // Orthographic zoom jump (> 18%) resets history even when perspective tolerance would pass.
        let ortho = Shot {
            orthographic: true,
            scale: 0.01,
            ..first
        };
        assert!(!Shot {
            scale: 0.0105,
            ..ortho
        }
        .discontinuity(ortho));
        assert!(Shot {
            scale: 0.0122,
            ..ortho
        }
        .discontinuity(ortho));
    }

    #[test]
    fn reactive_weights_protect_water_vfx_fast_motion_and_thin_rts_silhouettes() {
        let cfg = RtsReactiveTaa::default();

        // Static opaque terrain stays calm -> low reactive weight, deep history accumulation.
        let calm = reactive_weight(false, 0.35, 0.02, 0.0, 0.0, 0.0, false, &cfg);
        assert_eq!(calm, 0.0);
        let (alpha_calm, gamma_calm) = reactive_blend_and_gamma(calm, &cfg);
        assert!((alpha_calm - cfg.min_blend).abs() < 1e-6);
        assert!((gamma_calm - cfg.variance_gamma).abs() < 1e-6);

        // Normal coherent 4 px/frame RTS camera edge-scroll pan must NOT shut off TAA globally.
        let pan = reactive_weight(false, 0.35, 0.02, 4.0, 0.0, 0.0, false, &cfg);
        assert_eq!(pan, 0.0);
        // Extreme 20 px/frame whip-pan ramps gently while staying bounded.
        let whip = reactive_weight(false, 0.35, 0.02, 20.0, 0.0, 0.0, false, &cfg);
        assert!(whip > 0.15 && whip < 0.40);

        // Live animated water raises reactive weight to prevent ripple/glint smearing.
        let water = reactive_weight(true, 0.40, 0.05, 0.0, 0.0, 0.0, false, &cfg);
        assert!(water >= 0.70);

        // Bright HDR tracer / explosion raises reactive weight near 1.0 -> zero ghost trails.
        let vfx = reactive_weight(false, 3.8, 2.1, 0.0, 0.0, 0.0, false, &cfg);
        assert!(vfx >= 0.90);
        let (alpha_vfx, gamma_vfx) = reactive_blend_and_gamma(vfx, &cfg);
        assert!(alpha_vfx > 0.80 && gamma_vfx < 0.70);

        // Moving unit silhouette & thin barrel depth edge elevate reactive protection.
        let moving_edge = reactive_weight(false, 0.4, 0.0, 2.5, 1.8, 0.20, false, &cfg);
        assert!(moving_edge > 0.55);

        // Disocclusion behind a moving hull immediately rejects stale history.
        let disocc = reactive_weight(false, 0.25, 0.0, 0.0, 0.0, 0.0, true, &cfg);
        assert_eq!(disocc, 1.0);
    }

    #[test]
    fn linear_view_depth_and_disocclusion_work_across_perspective_and_ortho_ranges() {
        let persp = Mat4::perspective_infinite_reverse_rh(0.7, 16.0 / 9.0, 0.1);
        let dp_p = depth_proj_params(persp);
        for z in [12.0f32, 125.0, 500.0, 2000.0, 5000.0] {
            let clip = persp * Vec4::new(0.0, 0.0, -z, 1.0);
            let d = clip.z / clip.w;
            let rec = linear_view_depth(d, dp_p);
            assert!((rec - z).abs() / z < 1e-4, "persp z={z}, rec={rec}");
        }
        // Moving tank 25 dm in front of terrain triggers disocclusion at 50 m and 200 m (near=0.1).
        let d_at = |m: Mat4, z: f32| {
            let c = m * Vec4::new(0.0, 0.0, -z, 1.0);
            c.z / c.w
        };
        assert!(depth_disoccluded(d_at(persp, 475.0), d_at(persp, 500.0), dp_p, dp_p, 0.0));
        assert!(depth_disoccluded(d_at(persp, 1975.0), d_at(persp, 2000.0), dp_p, dp_p, 0.0));
        assert!(!depth_disoccluded(d_at(persp, 500.0), d_at(persp, 500.0), dp_p, dp_p, 0.0));
        // Sky-to-sky stays calm; foreground uncovering sky immediately triggers disocclusion.
        assert!(!depth_disoccluded(0.0, 0.0, dp_p, dp_p, 0.0));
        assert!(depth_disoccluded(d_at(persp, 500.0), 0.0, dp_p, dp_p, 0.0));

        // Reverse-Z orthographic camera (near=0.1, far=20000).
        let ortho = Mat4::orthographic_rh(-600.0, 600.0, -337.5, 337.5, 20000.0, 0.1);
        let dp_o = depth_proj_params(ortho);
        for z in [50.0f32, 500.0, 2500.0, 12000.0] {
            let d = d_at(ortho, z);
            let rec = linear_view_depth(d, dp_o);
            assert!((rec - z).abs() < 0.05, "ortho z={z}, rec={rec}");
        }
        assert!(depth_disoccluded(d_at(ortho, 2475.0), d_at(ortho, 2500.0), dp_o, dp_o, 0.0));
        assert!(!depth_disoccluded(d_at(ortho, 2498.0), d_at(ortho, 2500.0), dp_o, dp_o, 0.0));
    }

    #[test]
    fn wave_b3_registration_is_idempotent_and_reactive_taa_supports_multi_camera_cuts() {
        let mut app = super::super::panel::hud::tests::app();
        app.insert_resource(Assets::<Shader>::default())
            .insert_resource(Mood::Golden)
            .insert_resource(PolygonModels(true));

        // Calling configure_wave_b3 twice (e.g. grass::plugin + world_aa::configure) must not panic.
        configure_wave_b3(&mut app);
        configure_wave_b3(&mut app);
        configure(&mut app);
        configure(&mut app);

        let cam1 = app
            .world_mut()
            .spawn((GasCamera, Camera3d::default(), Camera::default(), Transform::from_xyz(100.0, 200.0, 100.0), Smaa::default()))
            .id();
        let cam2 = app
            .world_mut()
            .spawn((GasCamera, Camera3d::default(), Camera::default(), Transform::from_xyz(500.0, 200.0, 500.0), Smaa::default()))
            .id();
        app.update();

        // Both cameras gain TEXTURE_BINDING on depth + RtsReactiveTaa + required jitter/prepass
        // components WITHOUT stock TemporalAntiAliasing (zero double-TAA race, zero 63 MiB waste).
        for cam in [cam1, cam2] {
            let cam3d = app.world().get::<Camera3d>(cam).unwrap();
            assert!(TextureUsages::from(cam3d.depth_texture_usages).contains(TextureUsages::TEXTURE_BINDING));
            assert!(app.world().get::<RtsReactiveTaa>(cam).is_some());
            assert!(app.world().get::<TemporalJitter>(cam).is_some());
            assert!(app.world().get::<MipBias>(cam).is_some());
            assert!(app.world().get::<DepthPrepass>(cam).is_some());
            assert!(app.world().get::<MotionVectorPrepass>(cam).is_some());
            assert!(app.world().get::<TemporalAntiAliasing>(cam).is_none());
            assert!(app.world().get::<Smaa>(cam).is_none());
        }

        // Steady frame: neither camera resets.
        app.update();
        assert!(!app.world().get::<RtsReactiveTaa>(cam1).unwrap().reset);
        assert!(!app.world().get::<RtsReactiveTaa>(cam2).unwrap().reset);

        // Teleport ONLY cam1 -> cam1 resets, cam2 stays steady (proves multi-camera Shot map!).
        app.world_mut().get_mut::<Transform>(cam1).unwrap().translation.x += 500.0;
        app.update();
        assert!(app.world().get::<RtsReactiveTaa>(cam1).unwrap().reset);
        assert!(!app.world().get::<RtsReactiveTaa>(cam2).unwrap().reset);
    }

    #[test]
    fn reactive_taa_wgsl_validates_in_naga_and_respects_slot_and_syntax_invariants() {
        use bevy::render::render_resource::{DownlevelFlags, WgpuFeatures};
        use bevy::shader::{ShaderCache, ValidateShader};
        for (line_no, line) in REACTIVE_TAA_WGSL.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            assert!(
                !code.trim_start().starts_with('#'),
                "reactive_taa.wgsl:{line_no} contains forbidden directive"
            );
            assert!(
                !code.contains('%'),
                "reactive_taa.wgsl:{line_no} contains forbidden modulo op: `{code}`"
            );
            assert!(
                !code.contains("normalize("),
                "reactive_taa.wgsl:{line_no} contains unguarded normalize(): `{code}`"
            );
        }
        assert!(MASK_SAMPLED_TEXTURES <= 16);
        assert!(MASK_STORAGE_BUFFERS <= 8);
        assert!(RESOLVE_SAMPLED_TEXTURES <= 16);
        assert!(RESOLVE_STORAGE_BUFFERS <= 8);

        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x74B3_0004),
        };
        let mut shader = Shader::from_wgsl(REACTIVE_TAA_WGSL.to_owned(), "reactive_taa.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|e| panic!("reactive_taa.wgsl failed Naga validation: {e:?}"));
    }

    #[test]
    fn wave_b3_core3d_passes_order_cleanly_without_cycles() {
        use bevy::core_pipeline::core_3d::{main_opaque_pass_3d, main_transparent_pass_3d};
        use bevy::core_pipeline::tonemapping::tonemapping;
        use bevy::post_process::bloom::bloom;
        use render::gas::GasSystems;
        use render::nuclear_volume::NuclearVolumetricSystems;

        #[derive(Resource, Default)]
        struct Log(Vec<&'static str>);

        fn water_pass(mut l: ResMut<Log>) {
            l.0.push("water");
        }
        fn water_sim_pass(mut l: ResMut<Log>) {
            l.0.push("water_sim");
        }
        fn render_sky_pass(mut l: ResMut<Log>) {
            l.0.push("render_sky");
        }

        let mut world = World::new();
        world.init_resource::<Log>();
        let mut schedule = Schedule::new(Core3d);
        schedule.configure_sets(
            (
                Core3dSystems::Prepass,
                Core3dSystems::MainPass,
                Core3dSystems::EarlyPostProcess,
                Core3dSystems::PostProcess,
            )
                .chain(),
        );
        schedule.add_systems((
            water_pass
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water)
                .after(main_opaque_pass_3d)
                .before(GasSystems::SkyBackground)
                .before(main_transparent_pass_3d),
            water_sim_pass
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::Water)
                .after(water_pass)
                .before(GasSystems::SkyBackground)
                .before(main_transparent_pass_3d),
            render_sky_pass
                .in_set(Core3dSystems::MainPass)
                .after(GasSystems::Water)
                .before(GasSystems::SkyBackground)
                .before(main_transparent_pass_3d),
            (|mut l: ResMut<Log>| l.0.push("sky_bg"))
                .in_set(Core3dSystems::MainPass)
                .in_set(GasSystems::SkyBackground)
                .after(GasSystems::Water)
                .before(main_transparent_pass_3d),
            (|mut l: ResMut<Log>| l.0.push("composite"))
                .in_set(GasSystems::Composite)
                .after(Core3dSystems::MainPass)
                .before(Core3dSystems::EarlyPostProcess)
                .before(bloom)
                .before(tonemapping),
            (|mut l: ResMut<Log>| l.0.push("volumetric_mist"))
                .after(GasSystems::SkyBackground)
                .after(GasSystems::Composite)
                .before(NuclearVolumetricSystems::Render)
                .before(Core3dSystems::EarlyPostProcess)
                .before(bloom)
                .before(tonemapping),
            (|mut l: ResMut<Log>| l.0.push("nuclear_volume"))
                .in_set(NuclearVolumetricSystems::Render)
                .after(GasSystems::Composite)
                .before(Core3dSystems::EarlyPostProcess)
                .before(bloom)
                .before(tonemapping),
            (|mut l: ResMut<Log>| l.0.push("reactive_taa"))
                .in_set(Core3dSystems::EarlyPostProcess),
            (|mut l: ResMut<Log>| l.0.push("tonemap"))
                .in_set(Core3dSystems::PostProcess),
        ));
        schedule.run(&mut world);
        assert_eq!(
            world.resource::<Log>().0,
            vec![
                "water",
                "water_sim",
                "render_sky",
                "sky_bg",
                "composite",
                "volumetric_mist",
                "nuclear_volume",
                "reactive_taa",
                "tonemap",
            ]
        );
    }
}
