// Pre-Lighting XeGTAO + Octahedral Bent Normal + 8-Step Sun-Aligned Contact Shadow.
// Runs in Core3dSystems::Prepass immediately after hiz_build, strictly BEFORE MainPass.
// Output (Rgba16Float): xy = oct-encoded world bent normal [-1, 1], z = XeGTAO visibility [0, 1],
// w = 8-step sun-aligned screen-space contact shadow [0, 1].
// Self-contained WGSL: zero #import, zero #ifdef, zero signed remainder.

struct PrelightAoUniform {
    view_from_clip: mat4x4<f32>,
    clip_from_view: mat4x4<f32>,
    view_from_world: mat4x4<f32>,
    world_from_view: mat4x4<f32>,
    sun_dir_world: vec4<f32>,
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> cfg: PrelightAoUniform;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
@group(0) @binding(3) var out_ao: texture_storage_2d<rgba16float, write>;

const PI: f32 = 3.14159265;
const HALF_PI: f32 = 1.57079637;

var<workgroup> tile_ao: array<vec4<f32>, 64>;
var<workgroup> tile_zn: array<vec4<f32>, 64>;

fn safe_normalize(v: vec3<f32>) -> vec3<f32> {
    let l2 = dot(v, v);
    if l2 > 1e-12 {
        return v * inverseSqrt(l2);
    }
    return vec3<f32>(0.0, 1.0, 0.0);
}

fn ign(px: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(0.06711056 * px.x + 0.00583715 * px.y));
}

fn oct_encode(n_in: vec3<f32>) -> vec2<f32> {
    let n = safe_normalize(n_in);
    let inv_l1 = 1.0 / max(abs(n.x) + abs(n.y) + abs(n.z), 1e-6);
    var p = n.xy * inv_l1;
    if n.z < 0.0 {
        let sx = select(-1.0, 1.0, p.x >= 0.0);
        let sy = select(-1.0, 1.0, p.y >= 0.0);
        p = vec2<f32>((1.0 - abs(p.y)) * sx, (1.0 - abs(p.x)) * sy);
    }
    return clamp(p, vec2<f32>(-1.0), vec2<f32>(1.0));
}

fn oct_decode(e: vec2<f32>) -> vec3<f32> {
    var v = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    if v.z < 0.0 {
        let sx = select(-1.0, 1.0, v.x >= 0.0);
        let sy = select(-1.0, 1.0, v.y >= 0.0);
        let nx = (1.0 - abs(v.y)) * sx;
        let ny = (1.0 - abs(v.x)) * sy;
        v.x = nx;
        v.y = ny;
    }
    return safe_normalize(v);
}

fn view_pos_from_depth(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let ndc = vec3<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d);
    let p = cfg.view_from_clip * vec4<f32>(ndc, 1.0);
    return p.xyz / p.w;
}

fn depth_texel(uv: vec2<f32>, full_dims: vec2<i32>) -> vec2<i32> {
    let hi = max(full_dims - vec2<i32>(1), vec2<i32>(0));
    return clamp(vec2<i32>(floor(uv * vec2<f32>(full_dims))), vec2<i32>(0), hi);
}

fn sample_depth_full(uv: vec2<f32>, full_dims: vec2<i32>) -> f32 {
    return textureLoad(depth_tex, depth_texel(uv, full_dims), 0);
}

// Use the ray through the texel that supplied Z. The nominal slice
// direction can differ by almost 45 degrees on the first ring.
fn horizon_delta(uv: vec2<f32>, full_dims: vec2<i32>, view_pos: vec3<f32>) -> vec3<f32> {
    let texel = depth_texel(uv, full_dims);
    let z = textureLoad(depth_tex, texel, 0);
    if z <= 0.0 {
        return vec3<f32>(0.0);
    }
    let center = (vec2<f32>(texel) + vec2<f32>(0.5)) / vec2<f32>(full_dims);
    return view_pos_from_depth(center, z) - view_pos;
}

// Reject a coplanar tap before comparing against the nominal slice
// horizon. Allow a small angular tolerance for packed prepass normals.
fn horizon_cos(delta: vec3<f32>, nv: vec3<f32>, view_dir: vec3<f32>,
               falloff_mul: f32, falloff_add: f32, quant: f32) -> f32 {
    let dlen = length(delta);
    // After Rgb10a2 unpack the worst tangent error is sqrt(3)/1023.
    // Fade near the tangent, where even a sub-degree deviation of the
    // shading normal could turn a rounded texel into an opaque horizon.
    let height = dot(nv, delta) - quant;
    if dlen <= 0.05 || height <= 0.002 * dlen {
        return -1.0;
    }
    let falloff = clamp(dlen * falloff_mul + falloff_add, 0.0, 1.0);
    let h_cos = clamp(dot(delta / dlen, view_dir), -1.0, 1.0);
    let gate = smoothstep(0.002 * dlen, 0.0175 * dlen, height);
    return mix(-1.0, h_cos, falloff * gate);
}

fn integrate_arc(h: f32, n: f32) -> f32 {
    return (-cos(2.0 * h - n) + cos(n) + 2.0 * h * sin(n)) * 0.25;
}

fn trace_sun_contact_shadow(
    view_pos: vec3<f32>,
    n_view: vec3<f32>,
    sun_world: vec3<f32>,
    n_world: vec3<f32>,
    uv: vec2<f32>,
    d0: f32,
    is_ortho: bool,
    zoom_t: f32,
    jitter: f32,
    full_dims: vec2<i32>,
    dimsf: vec2<f32>,
) -> f32 {
    if cfg.sun_dir_world.w <= 0.0 || dot(n_world, sun_world) <= 0.03 {
        return 1.0;
    }
    let sun_v = safe_normalize((cfg.view_from_world * vec4<f32>(sun_world, 0.0)).xyz);
    // World-space contact shadow reach in decimetres: 0.45 m close-up -> 1.10 m at RTS altitude.
    let contact_len = max(cfg.params.z, 1.0) * mix(0.65, 1.55, zoom_t);
    let bias_w = mix(0.14, 0.35, zoom_t);
    let thickness = mix(1.35, 3.40, zoom_t);

    let p_start = view_pos + n_view * bias_w;
    let p_end = p_start + sun_v * contact_len;
    let c0 = cfg.clip_from_view * vec4<f32>(p_start, 1.0);
    let c1 = cfg.clip_from_view * vec4<f32>(p_end, 1.0);
    if c0.w <= 1e-5 || c1.w <= 1e-5 {
        return 1.0;
    }
    let ndc0 = c0.xyz / c0.w;
    let ndc1 = c1.xyz / c1.w;
    let uv0 = vec2<f32>(ndc0.x * 0.5 + 0.5, 0.5 - ndc0.y * 0.5);
    let uv1 = vec2<f32>(ndc1.x * 0.5 + 0.5, 0.5 - ndc1.y * 0.5);
    let screen_span = length((uv1 - uv0) * dimsf);
    let span_fade = smoothstep(1.1, 3.2, screen_span);
    if span_fade <= 0.001 {
        return 1.0;
    }

    var shadow_occ = 0.0;
    for (var i = 0u; i < 8u; i = i + 1u) {
        let t = (f32(i) + 0.30 + 0.65 * jitter) * (1.0 / 8.0);
        let suv = mix(uv0, uv1, t);
        if any(suv < vec2<f32>(0.0)) || any(suv > vec2<f32>(1.0)) {
            break;
        }
        let ray_d = mix(ndc0.z, ndc1.z, t);
        if ray_d <= 0.0 || ray_d >= 1.0 {
            break;
        }
        let sample_z = sample_depth_full(suv, full_dims);
        if sample_z <= 0.0 {
            continue;
        }
        if sample_z > ray_d {
            let scene_vz = view_pos_from_depth(suv, sample_z).z;
            let ray_vz = select(
                view_pos_from_depth(suv, ray_d).z,
                mix(p_start.z, p_end.z, t),
                is_ortho,
            );
            let dz = scene_vz - ray_vz;
            if dz > bias_w * 0.65 && dz < thickness {
                let edge_fade = 1.0 - smoothstep(0.65, 1.0, t);
                let thick_fade = 1.0 - smoothstep(thickness * 0.45, thickness, dz);
                shadow_occ = max(shadow_occ, edge_fade * thick_fade);
            }
        }
    }
    return clamp(1.0 - shadow_occ * span_fade * 0.85, 0.0, 1.0);
}

@compute @workgroup_size(8, 8, 1)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(local_invocation_index) lidx: u32,
) {
    let full_dims = vec2<i32>(textureDimensions(out_ao));
    let in_bounds = i32(gid.x) < full_dims.x && i32(gid.y) < full_dims.y;
    let hi = max(full_dims - vec2<i32>(1), vec2<i32>(0));
    let p = clamp(vec2<i32>(gid.xy), vec2<i32>(0), hi);

    // Uniform short-circuit to neutral when Occlusion is disabled (`strength <= 0`)
    // or in `Mood::Legacy` (`modern < 0.5`). Placed before `workgroupBarrier()`.
    if cfg.params.y <= 0.0 || cfg.params.w < 0.5 {
        if in_bounds {
            textureStore(out_ao, p, vec4<f32>(0.0, 0.0, 1.0, 1.0));
        }
        return;
    }

    var raw_out = vec4<f32>(0.0, 0.0, 1.0, 1.0);
    var zn_meta = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    var eye_slope = vec2<f32>(0.0);
    let ortho = cfg.clip_from_view[3][3] > 0.5;
    let span_z = select(0.0, abs(cfg.view_from_clip[2][2]), ortho);

    if in_bounds {
        let d0 = textureLoad(depth_tex, p, 0);
        if d0 > 0.0 {
            let dimsf = max(vec2<f32>(full_dims), vec2<f32>(1.0));
            let pos_px = vec2<f32>(p) + vec2<f32>(0.5, 0.5);
            let uv = pos_px / dimsf;
            let view_pos = view_pos_from_depth(uv, d0);
            let nw = safe_normalize(textureLoad(normal_tex, p, 0).xyz * 2.0 - vec3<f32>(1.0));
            let nv = safe_normalize((cfg.view_from_world * vec4<f32>(nw, 0.0)).xyz);

            let is_ortho = ortho;
            if !is_ortho {
                eye_slope = view_pos.xy / min(view_pos.z, -1e-6);
            }
            let quant = max(span_z, abs(view_pos.z)) * 1.192093e-7 * abs(nv.z);
            let view_dir = select(safe_normalize(-view_pos), vec3<f32>(0.0, 0.0, 1.0), is_ortho);

            // Branch cleanly on ortho vs perspective so radius scales smoothly from
            // 0.65 m (6.5 dm) close-up pilot to 1.40 m (14.0 dm) at 500 m RTS ortho.
            var zoom_t = 0.0;
            var px_per_unit = 1.0;
            if is_ortho {
                let ortho_span_y = 2.0 / max(abs(cfg.clip_from_view[1][1]), 1e-6);
                zoom_t = smoothstep(140.0, 1800.0, ortho_span_y);
                px_per_unit = 0.5 * abs(cfg.clip_from_view[1][1]) * dimsf.y;
            } else {
                let dist = max(-view_pos.z, 0.5);
                zoom_t = smoothstep(120.0, 1500.0, dist);
                px_per_unit = 0.5 * abs(cfg.clip_from_view[1][1]) * dimsf.y / dist;
            }

            let radius_scale = select(1.0, clamp(cfg.params.x * (1.0 / 6.5), 0.5, 2.0), cfg.params.x > 0.0);
            let radius_w = mix(6.5, 14.0, zoom_t) * radius_scale;
            let raw_screen_r = radius_w * px_per_unit;
            let coverage = smoothstep(0.85, 2.65, raw_screen_r);
            let screen_r = clamp(raw_screen_r, 1.25, 48.0);

            let noise = ign(pos_px);
            let step_jitter = fract(noise * 7.31 + 0.17);
            let inv_radius = 1.0 / max(radius_w, 0.01);
            let falloff_start = radius_w * 0.55;
            let falloff_mul = -1.0 / max(radius_w * 1.45 - falloff_start, 0.01);
            let falloff_add = (radius_w * 1.45) / max(radius_w * 1.45 - falloff_start, 0.01);

            var vis_acc = 0.0;
            var vis_w = 0.0;
            var bent_v_acc = vec3<f32>(0.0);

            if coverage > 0.001 {
                for (var slice = 0u; slice < 2u; slice = slice + 1u) {
                    let phi = (noise + f32(slice) * 0.5) * PI;
                    let omega = vec2<f32>(cos(phi), sin(phi));
                    let slice_raw = vec3<f32>(omega.x, -omega.y, 0.0);
                    let slice_dir = safe_normalize(slice_raw - view_dir * dot(slice_raw, view_dir));
                    let slice_n = safe_normalize(cross(slice_dir, view_dir));
                    let proj_n = nv - slice_n * dot(nv, slice_n);
                    let proj_len = length(proj_n);
                    if proj_len < 1e-4 {
                        continue;
                    }
                    let proj_u = proj_n / proj_len;
                    // Clamp cos_n to [0, 1] and n_angle to [-HALF_PI, HALF_PI] so
                    // grazing/backfacing normals never violate WGSL clamp(x, low <= high).
                    let cos_n = clamp(dot(proj_u, view_dir), 0.0, 1.0);
                    let sin_n_sign = select(-1.0, 1.0, dot(proj_u, slice_dir) >= 0.0);
                    let n_angle = clamp(sin_n_sign * acos(cos_n), -HALF_PI, HALF_PI);

                    var max_cos_pos = -1.0;
                    var max_cos_neg = -1.0;
                    for (var step = 0u; step < 4u; step = step + 1u) {
                        let s_frac = (f32(step) + 0.22 + 0.68 * step_jitter) * 0.25;
                        let s_px = max(1.0, s_frac * s_frac * screen_r);
                        let duv = (omega * s_px) / dimsf;

                        // +slice_dir side (full-res depth avoids reverse-Z MAX Hi-Z halo bias)
                        let uv_p = uv + duv;
                        if all(uv_p >= vec2<f32>(0.0)) && all(uv_p <= vec2<f32>(1.0)) {
                            let delta = horizon_delta(uv_p, full_dims, view_pos);
                            max_cos_pos = max(max_cos_pos, horizon_cos(delta, nv, view_dir, falloff_mul, falloff_add, quant));
                        }

                        // -slice_dir side
                        let uv_m = uv - duv;
                        if all(uv_m >= vec2<f32>(0.0)) && all(uv_m <= vec2<f32>(1.0)) {
                            let delta = horizon_delta(uv_m, full_dims, view_pos);
                            max_cos_neg = max(max_cos_neg, horizon_cos(delta, nv, view_dir, falloff_mul, falloff_add, quant));
                        }
                    }

                    let h1_raw = acos(clamp(max_cos_pos, -1.0, 1.0));
                    let h2_raw = -acos(clamp(max_cos_neg, -1.0, 1.0));
                    let h1 = clamp(h1_raw, max(0.0, n_angle - HALF_PI), n_angle + HALF_PI);
                    let h2 = clamp(h2_raw, n_angle - HALF_PI, min(0.0, n_angle + HALF_PI));

                    let max_arc = max(cos(n_angle) + n_angle * sin(n_angle), 1.0);
                    let arc = integrate_arc(h1, n_angle) + integrate_arc(h2, n_angle);
                    let slice_vis = clamp(arc / max_arc, 0.0, 1.0);

                    vis_acc += slice_vis * proj_len;
                    vis_w += proj_len;

                    let bent_angle = 0.5 * (h1 + h2);
                    let bent_slice = view_dir * cos(bent_angle) + slice_dir * sin(bent_angle);
                    bent_v_acc += bent_slice * (proj_len * (0.25 + 0.75 * slice_vis));
                }
            }

            let raw_vis = select(1.0, clamp(vis_acc / max(vis_w, 1e-4), 0.0, 1.0), vis_w > 1e-4);
            let ao_vis = mix(1.0, raw_vis, coverage);

            let bent_v = select(nv, safe_normalize(bent_v_acc + nv * 0.25), dot(bent_v_acc, bent_v_acc) > 1e-6);
            let bent_world = safe_normalize((cfg.world_from_view * vec4<f32>(bent_v, 0.0)).xyz);
            let oct_bent = oct_encode(mix(nw, bent_world, coverage));

            let contact_sun = trace_sun_contact_shadow(
                view_pos,
                nv,
                safe_normalize(cfg.sun_dir_world.xyz),
                nw,
                uv,
                d0,
                is_ortho,
                zoom_t,
                noise,
                full_dims,
                dimsf,
            );

            raw_out = vec4<f32>(oct_bent.x, oct_bent.y, ao_vis, contact_sun);
            zn_meta = vec4<f32>(view_pos.z, nv.x, nv.y, nv.z);
        }
    }

    tile_ao[lidx] = raw_out;
    tile_zn[lidx] = zn_meta;
    workgroupBarrier();

    if !in_bounds {
        return;
    }

    // Fast in-workgroup 5-tap depth+normal bilateral filter (0 extra VRAM, 0 extra pass).
    if dot(zn_meta.yzw, zn_meta.yzw) < 0.25 {
        textureStore(out_ao, p, vec4<f32>(0.0, 0.0, 1.0, 1.0));
        return;
    }
    let lx = i32(lid.x);
    let ly = i32(lid.y);
    // World footprint of a texel in the view plane. In an orthographic
    // view an eye translation must not soften or darken a ledge.
    let scale_xy = vec2<f32>(2.0, -2.0) / vec2<f32>(full_dims)
        / vec2<f32>(cfg.clip_from_view[0][0], cfg.clip_from_view[1][1]);
    let pitch = abs(scale_xy.y) * select(abs(zn_meta.x), 1.0, ortho);
    let depth_tol = clamp(0.5 * pitch, 0.03, 0.35);
    let z_error = max(span_z, abs(zn_meta.x)) * 1.192093e-7;

    var ao_sum = raw_out.z * 1.5;
    var sh_sum = raw_out.w * 1.5;
    var bent_sum = oct_decode(raw_out.xy) * 1.5;
    var w_sum = 1.5;

    let offsets = array<vec2<i32>, 4>(
        vec2<i32>(-1, 0),
        vec2<i32>( 1, 0),
        vec2<i32>( 0, -1),
        vec2<i32>( 0,  1),
    );
    for (var k = 0u; k < 4u; k = k + 1u) {
        let nx = lx + offsets[k].x;
        let ny = ly + offsets[k].y;
        if nx >= 0 && nx < 8 && ny >= 0 && ny < 8 {
            let nidx = u32(ny * 8 + nx);
            let n_zn = tile_zn[nidx];
            if dot(n_zn.yzw, n_zn.yzw) > 0.25 {
                // Use the separation of the two tangent planes, not Z.
                // A very steep face can span several dm per pixel. The
                // second term accounts for perspective ray divergence.
                let dz = n_zn.x - zn_meta.x;
                let step_xy = scale_xy * vec2<f32>(offsets[k]);
                let xy = step_xy * select(-n_zn.x, 1.0, ortho) + eye_slope * dz;
                let delta = vec3<f32>(xy, dz);
                let gap = max(abs(dot(zn_meta.yzw, delta)), abs(dot(n_zn.yzw, delta)));
                let eps = 0.002 * length(delta) + z_error;
                let w_d = 1.0 - smoothstep(eps, eps + depth_tol, gap);
                let w_n = smoothstep(0.75, 0.96, max(0.0, dot(zn_meta.yzw, n_zn.yzw)));
                let w = w_d * w_n;
                if w > 1e-4 {
                    let n_ao = tile_ao[nidx];
                    ao_sum += n_ao.z * w;
                    sh_sum += n_ao.w * w;
                    bent_sum += oct_decode(n_ao.xy) * w;
                    w_sum += w;
                }
            }
        }
    }
    let inv_w = 1.0 / max(w_sum, 1e-4);
    let final_oct = oct_encode(bent_sum);
    let final_ao = clamp(ao_sum * inv_w, 0.0, 1.0);
    let final_sh = clamp(sh_sum * inv_w, 0.0, 1.0);
    textureStore(out_ao, p, vec4<f32>(final_oct.x, final_oct.y, final_ao, final_sh));
}
