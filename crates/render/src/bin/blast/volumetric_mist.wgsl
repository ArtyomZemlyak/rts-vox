// Cloud-Synced Volumetric Valley Mist & God-Rays:
// 1) Half-resolution temporal raymarch compute pass (16 steps, IGN jitter,
//    exponential valley height-mist, exact clouds.rs cloud-shadow sync,
//    dual-lobe Henyey-Greenstein forward scattering, temporal disocclusion clamp).
// 2) Full-resolution depth-aware 4-tap bilateral upsample & HDR composite pass.
// Self-contained WGSL: zero #import directives, zero shader defs, zero signed %,
// guarded normalizations, <= 4/16 sampled textures, 0/8 storage buffers.

struct VolumetricMistUniform {
    world_from_clip: mat4x4<f32>,
    prev_clip_from_world: mat4x4<f32>,
    camera: vec4<f32>,       // xyz = camera world pos (dm), w = sim_time_s
    sun: vec4<f32>,          // xyz = sun dir, w = sun strength
    key_rgb: vec4<f32>,      // rgb = direct sun linear RGB, w = cloud shadow amp
    sky: vec4<f32>,          // rgb = sky fill linear RGB, w = haze density
    cloud_pivot: vec4<f32>,  // xyz = cloud projector pivot (dm), w = cloud contrast [0..1]
    valley_cfg: vec4<f32>,   // x = valley datum y (dm), y = scale height (dm), z = wisp amp, w = is_ortho
    march_cfg: vec4<f32>,    // x = max_march_dist (dm), y = near_clear_dist (dm), z = full_w, w = full_h
    mist_cfg: vec4<f32>,     // x = base_density, y = max_opacity, z = enabled (0/1), w = readability_scale
    scatter_cfg: vec4<f32>,  // x = hg_g, y = god_ray_gain, z = ambient_gain, w = sun_vis_scale
    temporal_cfg: vec4<f32>, // x = history_valid (0/1), y = blend_alpha, z = jitter_frame, w = world quality / map profile
};

@group(0) @binding(0) var<uniform> u: VolumetricMistUniform;
@group(0) @binding(1) var view_depth: texture_depth_2d;
@group(0) @binding(2) var prev_mist: texture_2d<f32>;
@group(0) @binding(3) var prev_depth: texture_2d<f32>;
@group(0) @binding(4) var cloud_deck: texture_2d<f32>;
@group(0) @binding(5) var linear_clamp: sampler;
@group(0) @binding(6) var out_mist: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var out_depth: texture_storage_2d<r32float, write>;

@group(0) @binding(10) var scene_tex: texture_2d<f32>;
@group(0) @binding(11) var up_view_depth: texture_depth_2d;
@group(0) @binding(12) var mist_half: texture_2d<f32>;
@group(0) @binding(13) var depth_half: texture_2d<f32>;
@group(0) @binding(14) var<uniform> up_u: VolumetricMistUniform;

const PI: f32 = 3.14159265359;
const CLOUD_PERIOD_INV: f32 = 1.0 / 13600.0;

fn safe_dir3(v: vec3<f32>) -> vec3<f32> {
    let l2 = dot(v, v);
    if l2 > 1e-12 {
        return v * inverseSqrt(l2);
    }
    return vec3<f32>(0.0, 1.0, 0.0);
}

fn safe_dir2(v: vec2<f32>) -> vec2<f32> {
    let l2 = dot(v, v);
    if l2 > 1e-12 {
        return v * inverseSqrt(l2);
    }
    return vec2<f32>(1.0, 0.0);
}

fn hash2_mist(q: vec2<i32>) -> f32 {
    var h = bitcast<u32>(q.x) * 374761393u + bitcast<u32>(q.y) * 668265263u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn mist_noise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let w = f * f * (vec2<f32>(3.0) - 2.0 * f);
    let a = hash2_mist(i);
    let b = hash2_mist(i + vec2<i32>(1, 0));
    let c = hash2_mist(i + vec2<i32>(0, 1));
    let d = hash2_mist(i + vec2<i32>(1, 1));
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

// Interleaved gradient noise (blue-noise-like high-frequency spatial dithering)
// animated temporally with R2 low-discrepancy shift; zero modulo ops.
fn spatio_temporal_jitter(px: vec2<i32>, frame: f32) -> f32 {
    let p = vec2<f32>(px) + vec2<f32>(5.588238 * frame, 5.588238 * frame);
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Henyey-Greenstein phase function normalized so isotropic scattering = 1.0.
fn hg_phase_norm(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 0.002);
    return (1.0 - g2) / (denom * sqrt(denom));
}

// Exact mirror of `projected_sun` in `world_irradiance.wgsl` and `clouds.rs`
// so volumetric sun shafts stay 100% locked to projected ground cloud shadows.
fn cloud_transmission_at(pos: vec3<f32>, sun: vec3<f32>) -> f32 {
    if u.cloud_pivot.w <= 0.005 || sun.y <= 0.06 {
        return 1.0;
    }
    let az = safe_dir2(sun.xz);
    let right = vec2<f32>(az.y, -az.x);
    let pivot = u.cloud_pivot.xz + vec2<f32>(21.0, 12.0) * u.camera.w;
    let q = pos.xz - pivot - sun.xz * ((pos.y - u.cloud_pivot.y) / max(sun.y, 0.08));
    let uv = fract(vec2<f32>(0.5) - vec2<f32>(dot(q, right), dot(q, az)) * CLOUD_PERIOD_INV);
    let raw = textureSampleLevel(cloud_deck, linear_clamp, uv, 0.0).r;
    // Deepen sun-shaft contrast cleanly between open sky gaps and cloud banks.
    let shaped = smoothstep(0.32, 0.96, raw);
    return mix(1.0, 0.12 + 0.88 * shaped, u.cloud_pivot.w);
}

// The depth integral of exp(-max(h, 0)) with a constant continuation
// below the basin datum. h is dimensionless. Using endpoint densities
// directly would darken ridges too much at a grazing camera angle.
fn basin_column(h0: f32, h1: f32) -> f32 {
    let a = min(h0, h1);
    let b = max(h0, h1);
    let span = b - a;
    if span < 0.006 {
        return exp(-max(0.0, 0.5 * (a + b)));
    }
    let below = min(b, 0.0) - min(a, 0.0);
    let above = exp(-max(a, 0.0)) - exp(-max(b, 0.0));
    return clamp((below + above) / span, 0.0, 1.0);
}

@compute @workgroup_size(8, 8, 1)
fn raymarch_mist(@builtin(global_invocation_id) id: vec3<u32>) {
    let half_dims = vec2<i32>(textureDimensions(out_mist));
    let hp = vec2<i32>(i32(id.x), i32(id.y));
    if hp.x >= half_dims.x || hp.y >= half_dims.y {
        return;
    }

    let full_dims = vec2<i32>(textureDimensions(view_depth));
    let fp = clamp(hp * 2, vec2<i32>(0), full_dims - vec2<i32>(1));
    let d_cur = textureLoad(view_depth, fp, 0);

    if u.mist_cfg.z < 0.5 || u.mist_cfg.x <= 1e-7 {
        textureStore(out_mist, hp, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        textureStore(out_depth, hp, vec4<f32>(d_cur, 0.0, 0.0, 0.0));
        return;
    }

    let full_f = max(vec2<f32>(full_dims), vec2<f32>(1.0));
    let uv = (vec2<f32>(fp) + vec2<f32>(0.5)) / full_f;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near_h = u.world_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    let mid_h = u.world_from_clip * vec4<f32>(ndc, 0.5, 1.0);
    let ro = near_h.xyz / max(abs(near_h.w), 1e-6);
    let rd = safe_dir3(mid_h.xyz / max(abs(mid_h.w), 1e-6) - ro);

    let max_march = max(u.march_cfg.x, 100.0);
    let is_sky = d_cur <= 0.0;
    var t_surf = max_march;
    var surf_world = ro + rd * max_march;
    if !is_sky {
        let hit_h = u.world_from_clip * vec4<f32>(ndc, d_cur, 1.0);
        surf_world = hit_h.xyz / max(abs(hit_h.w), 1e-6);
        t_surf = length(surf_world - ro);
    }

    let t_start = max(u.march_cfg.y, 0.0);
    let t_end = min(t_surf, max_march);

    let basin = u.temporal_cfg.w > 1.5 && u.valley_cfg.w < 0.5;
    var inscatter = vec3<f32>(0.0);
    var transmittance = 1.0;

    if t_end > t_start + 2.0 {
        let steps = 16u;
        let ds = (t_end - t_start) / f32(steps);
        let jitter = spatio_temporal_jitter(hp, u.temporal_cfg.z);
        let sun = safe_dir3(u.sun.xyz);
        let cos_theta = dot(rd, sun);
        let hg_fwd = hg_phase_norm(cos_theta, clamp(u.scatter_cfg.x, 0.05, 0.88));
        let hg_broad = hg_phase_norm(cos_theta, 0.22);
        let phase = mix(hg_broad, hg_fwd, 0.64);

        let valley_y = u.valley_cfg.x;
        let inv_scale_h = 1.0 / max(u.valley_cfg.y, 12.0);
        let wisp_amp = u.valley_cfg.z;
        let base_sigma = u.mist_cfg.x * u.mist_cfg.w * select(1.0, 0.47, basin);
        let sun_color = u.key_rgb.rgb * (u.sun.w * u.scatter_cfg.w * u.scatter_cfg.y);
        let sky_color = u.sky.rgb * u.scatter_cfg.z;
        let drift = vec2<f32>(0.009, 0.005) * u.camera.w;

        for (var k = 0u; k < steps; k = k + 1u) {
            let t = t_start + (f32(k) + jitter) * ds;
            let pos = ro + rd * t;
            let alt = max(pos.y - valley_y, 0.0);
            let h_falloff = exp(-alt * inv_scale_h);

            // Soft organic valley mist wisps (drifting gently on sim time).
            let n1 = mist_noise(pos.xz * 0.0017 + drift);
            let n2 = mist_noise(pos.xz * 0.0041 - drift * 0.7);
            let wisp = 1.0 + wisp_amp * ((n1 * 0.65 + n2 * 0.35) - 0.5);
            let sigma_t = max(base_sigma * h_falloff * wisp, 0.0);
            if sigma_t <= 1e-7 {
                continue;
            }

            let cloud_vis = cloud_transmission_at(pos, sun);
            // Deep valley hollows below datum receive softer indirect fill vs sunlit shafts.
            let ridge_vis = smoothstep(-28.0, 26.0, pos.y - valley_y);
            let direct_light = sun_color * (cloud_vis * (0.35 + 0.65 * ridge_vis) * phase);

            let step_tau = sigma_t * ds;
            let step_tr = exp(-step_tau);
            inscatter += transmittance * (direct_light + sky_color) * (1.0 - step_tr);
            transmittance *= step_tr;
            if transmittance < 0.08 {
                break;
            }
        }
    }

    // The thin mineral layer is local to the Proving Ground. Integrate it
    // through the whole valley, independently of the 16 close fog samples.
    // The sky LUT still supplies the molecular atmosphere and sky colour.
    if basin && !is_sky && t_surf > 780.0 {
        let start = 780.0;
        let finish = min(t_surf, 28500.0);
        let y0 = (ro.y - u.valley_cfg.x) / 1790.0;
        let dy = rd.y / 1790.0;
        let column = basin_column(y0 + dy * start, y0 + dy * finish);
        let tilt = 1.0 - smoothstep(0.24, 0.81, abs(rd.y));
        let dusk = 1.0 - smoothstep(0.19, 0.41, u.sun.y);
        let depth = (finish - start) * column * mix(0.35, 1.0, tilt);
        let diffuse_tr = exp(-depth * mix(0.000024, 0.000032, dusk));
        let facing = max(dot(rd, safe_dir3(u.sun.xyz)), 0.0);
        let glint = facing * facing;
        let air = u.sky.rgb * vec3(0.76, 0.83, 0.93)
            + u.key_rgb.rgb * (0.024 + 0.11 * glint * glint) * u.scatter_cfg.w;
        inscatter += transmittance * (1.0 - diffuse_tr) * air;
        transmittance *= diffuse_tr;
    }

    // Enforce tactical readability opacity cap so silhouettes stay crisp.
    let min_trans = clamp(1.0 - u.mist_cfg.y, 0.25, 1.0);
    if transmittance < min_trans {
        let orig_op = max(1.0 - transmittance, 1e-5);
        let cap_op = 1.0 - min_trans;
        inscatter *= cap_op / orig_op;
        transmittance = min_trans;
    }

    var curr = vec4<f32>(max(inscatter, vec3<f32>(0.0)), clamp(transmittance, 0.0, 1.0));

    // Temporal reprojection with depth-disocclusion rejection & anti-ghost clamp.
    if u.temporal_cfg.x > 0.5 {
        let prev_clip = u.prev_clip_from_world * vec4<f32>(surf_world, 1.0);
        if prev_clip.w > 0.001 {
            let prev_ndc = prev_clip.xyz / prev_clip.w;
            let prev_uv = prev_ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
            if all(prev_uv >= vec2<f32>(0.002)) && all(prev_uv <= vec2<f32>(0.998)) {
                // Full-res depth is sampled at fp = 2 * hp (uv * full_f = 2 * hp + 0.5),
                // so half-res texel centers lie at (prev_uv * full_f * 0.5 + 0.25) / half_dims.
                let prev_half_pos = prev_uv * full_f * 0.5 + vec2<f32>(0.25);
                let prev_hp = clamp(
                    vec2<i32>(floor(prev_half_pos)),
                    vec2<i32>(0),
                    half_dims - vec2<i32>(1),
                );
                let prev_d = textureLoad(prev_depth, prev_hp, 0).r;
                let prev_sky = prev_d <= 0.0;
                if prev_sky == is_sky {
                    let ref_d = select(prev_ndc.z, 0.0, is_sky);
                    let d_err = abs(prev_d - ref_d) / max(max(prev_d, ref_d), 1e-6);
                    let disocc = select(1.0 - smoothstep(0.05, 0.20, d_err), 1.0, is_sky);
                    let motion_uv = length(prev_uv - uv);
                    let pan_trust = 1.0 - smoothstep(0.08, 0.22, motion_uv);
                    let trust = disocc * pan_trust;
                    if trust > 0.02 {
                        let prev_half_uv = clamp(
                            prev_half_pos / vec2<f32>(half_dims),
                            vec2<f32>(0.0),
                            vec2<f32>(1.0),
                        );
                        let hist = textureSampleLevel(prev_mist, linear_clamp, prev_half_uv, 0.0);
                        // Soft neighborhood clamp prevents trailing shafts on rapid pan.
                        let hist_clamped = clamp(
                            hist,
                            curr * vec4<f32>(0.55, 0.55, 0.55, 0.85) - vec4<f32>(0.01, 0.01, 0.01, 0.06),
                            curr * vec4<f32>(1.65, 1.65, 1.65, 1.15) + vec4<f32>(0.03, 0.03, 0.03, 0.06),
                        );
                        let alpha = mix(1.0, clamp(u.temporal_cfg.y, 0.08, 0.5), trust);
                        curr = mix(hist_clamped, curr, alpha);
                    }
                }
            }
        }
    }

    textureStore(out_mist, hp, curr);
    textureStore(out_depth, hp, vec4<f32>(d_cur, 0.0, 0.0, 0.0));
}

struct In {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@fragment
fn upsample_mist(input: In) -> @location(0) vec4<f32> {
    let px = vec2<i32>(input.position.xy);
    let base = textureLoad(scene_tex, px, 0);
    if up_u.mist_cfg.z < 0.5 {
        return base;
    }

    let half_dims = vec2<i32>(textureDimensions(mist_half));
    let max_hp = max(half_dims - vec2<i32>(1), vec2<i32>(0));
    let d_full = textureLoad(up_view_depth, px, 0);
    let full_sky = d_full <= 0.0;

    // Depth-aware 4-tap bilateral upsample across the surrounding half-res texels.
    let h_pos = vec2<f32>(px) * 0.5;
    let h0 = clamp(vec2<i32>(floor(h_pos)), vec2<i32>(0), max_hp);
    let h1 = min(h0 + vec2<i32>(1, 1), max_hp);
    let frac = clamp(h_pos - vec2<f32>(h0), vec2<f32>(0.0), vec2<f32>(1.0));

    let taps = array<vec2<i32>, 4>(
        h0,
        vec2<i32>(h1.x, h0.y),
        vec2<i32>(h0.x, h1.y),
        h1,
    );
    let bw = array<f32, 4>(
        (1.0 - frac.x) * (1.0 - frac.y),
        frac.x * (1.0 - frac.y),
        (1.0 - frac.x) * frac.y,
        frac.x * frac.y,
    );

    var mist_acc = vec4<f32>(0.0);
    var w_acc = 0.0;
    var best_tap = h0;
    var best_err = 1e9;
    var has_match = false;

    for (var i = 0u; i < 4u; i = i + 1u) {
        let tp = taps[i];
        let dh = textureLoad(depth_half, tp, 0).r;
        let tap_sky = dh <= 0.0;
        if tap_sky != full_sky {
            continue;
        }
        has_match = true;
        let err = select(abs(d_full - dh) / max(max(d_full, dh), 1e-6), 0.0, full_sky);
        if err < best_err {
            best_err = err;
            best_tap = tp;
        }
        let wd = exp(-err * 14.0);
        let w = bw[i] * wd;
        mist_acc += textureLoad(mist_half, tp, 0) * w;
        w_acc += w;
    }

    var mist = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if has_match {
        mist = select(
            textureLoad(mist_half, best_tap, 0),
            mist_acc / max(w_acc, 1e-6),
            w_acc > 1e-5,
        );
    }
    let out_rgb = max(base.rgb * clamp(mist.a, 0.0, 1.0) + max(mist.rgb, vec3<f32>(0.0)), vec3<f32>(0.0));
    return vec4<f32>(out_rgb, base.a);
}
