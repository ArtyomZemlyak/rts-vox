// Dual-Ring 2D GPU Shallow-Water Solver + Optical Wave/Wake/Foam Overlay Pass.
// Ring 0 (Near): 0.5 m/cell (5 dm/cell), 256x256 = 128x128 m (Kelvin V-wakes, splashes, shore lap).
// Ring 1 (Far):  2.0 m/cell (20 dm/cell), 256x256 = 512x512 m (artillery/nuclear basin waves).
// Self-contained WGSL: zero #import directives, zero shader defs, zero signed %,
// guarded normalizations, <= 6/16 sampled textures, <= 1/8 storage buffers.

struct WaterImpulse {
    pos_rad: vec4<f32>,  // xy = world XZ (dm), z = radius (dm), w = strength
    vel_meta: vec4<f32>, // xy = vel XZ (dm/s), z = kind (0=blast/splash, 1=kelvin wake, 2=hover wake+downdraft), w = length (dm)
};

struct WaterSimStepUniform {
    origin: vec4<i32>,   // xy = current ring origin cell, zw = previous ring origin cell
    grid: vec4<f32>,     // x = cell_m (0.5 or 2.0), y = cell_dm (5.0 or 20.0), z = dt_s, w = sim_time_s
    flags: vec4<f32>,    // x = reset (0/1), y = inject_blasts (0/1), z = impulse_count, w = ring_index (0/1)
};

@group(0) @binding(0) var<uniform> step_u: WaterSimStepUniform;
@group(0) @binding(1) var prev_state: texture_2d<f32>;
@group(0) @binding(2) var wet_depth: texture_2d<f32>;
@group(0) @binding(3) var<storage, read> impulses: array<WaterImpulse>;
@group(0) @binding(4) var next_state: texture_storage_2d<rgba16float, write>;

struct WaterSimOverlayUniform {
    world_from_clip: mat4x4<f32>,
    camera: vec4<f32>,      // xyz = camera world pos (dm), w = sim_time_s
    sun: vec4<f32>,         // xyz = sun dir, w = sun strength
    key_rgb: vec4<f32>,     // rgb = sun key linear RGB, w = cloud amp
    sky: vec4<f32>,         // rgb = sky fill linear RGB, w = haze density
    ring0: vec4<f32>,       // xy = ring0 origin cell (f32), z = cell_dm (5.0), w = cell_m (0.5)
    ring1: vec4<f32>,       // xy = ring1 origin cell (f32), z = cell_dm (20.0), w = cell_m (2.0)
    flags: vec4<f32>,       // x = enabled (0/1), y = foam_gain, z = glint_gain, w = caustic_gain
};

@group(0) @binding(10) var scene_tex: texture_2d<f32>;
@group(0) @binding(11) var bed_depth: texture_depth_2d;
@group(0) @binding(12) var surface_depth: texture_depth_2d;
@group(0) @binding(13) var ring0_tex: texture_2d<f32>;
@group(0) @binding(14) var ring1_tex: texture_2d<f32>;
@group(0) @binding(15) var<uniform> ov: WaterSimOverlayUniform;

const GRID_SIDE: i32 = 256;
const GRID_MASK: u32 = 255u;
const GRAVITY: f32 = 9.81;
const MAX_WATER_DEPTH_M: f32 = 3.2;

fn toro_coord(cell: vec2<i32>) -> vec2<i32> {
    return vec2<i32>(
        i32(bitcast<u32>(cell.x) & GRID_MASK),
        i32(bitcast<u32>(cell.y) & GRID_MASK),
    );
}

fn in_box(cell: vec2<i32>, origin: vec2<i32>) -> bool {
    return cell.x >= origin.x && cell.x < origin.x + GRID_SIDE
        && cell.y >= origin.y && cell.y < origin.y + GRID_SIDE;
}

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

fn hash2_water(q: vec2<i32>) -> f32 {
    var h = bitcast<u32>(q.x) * 374761393u + bitcast<u32>(q.y) * 668265263u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn bubble_noise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (vec2<f32>(3.0) - 2.0 * f);
    let a = hash2_water(i);
    let b = hash2_water(i + vec2<i32>(1, 0));
    let c = hash2_water(i + vec2<i32>(0, 1));
    let d = hash2_water(i + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn sample_ring_prev(
    nb: vec2<i32>,
    origin: vec2<i32>,
    prev_origin: vec2<i32>,
    reset_all: bool,
    center_state: vec4<f32>,
    reflect_x: f32,
    reflect_z: f32,
) -> vec4<f32> {
    if !in_box(nb, origin) {
        return vec4<f32>(0.0);
    }
    let tc = toro_coord(nb);
    let w = textureLoad(wet_depth, tc, 0).r;
    if w <= 0.002 {
        // Neumann reflective shoreline wall: mirror height and invert normal velocity.
        return vec4<f32>(
            center_state.x,
            center_state.y * reflect_x,
            center_state.z * reflect_z,
            center_state.w,
        );
    }
    if reset_all || !in_box(nb, prev_origin) {
        return vec4<f32>(0.0);
    }
    return textureLoad(prev_state, tc, 0);
}

@compute @workgroup_size(8, 8, 1)
fn step_ring(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= u32(GRID_SIDE) || id.y >= u32(GRID_SIDE) {
        return;
    }
    let local = vec2<i32>(i32(id.x), i32(id.y));
    let origin = step_u.origin.xy;
    let prev_origin = step_u.origin.zw;
    let cell = origin + local;
    let tc = toro_coord(cell);

    let wet_c = textureLoad(wet_depth, tc, 0).r;
    if wet_c <= 0.002 {
        textureStore(next_state, tc, vec4<f32>(0.0));
        return;
    }

    let reset_all = step_u.flags.x > 0.5;
    let valid_prev = !reset_all && in_box(cell, prev_origin);
    let s_c = select(vec4<f32>(0.0), textureLoad(prev_state, tc, 0), valid_prev);

    let dt_in = step_u.grid.z;
    if dt_in <= 1e-6 {
        textureStore(next_state, tc, s_c);
        return;
    }

    let dx = max(step_u.grid.x, 0.25);
    let cell_dm = max(step_u.grid.y, 1.0);
    let depth_m = clamp(wet_c * MAX_WATER_DEPTH_M, 0.12, MAX_WATER_DEPTH_M);
    let phase_c = sqrt(GRAVITY * depth_m);
    let courant = min(phase_c * dt_in / dx, 0.44);
    let dt = courant * dx / max(phase_c, 0.1);

    // Fetch 4 toroidal neighbors with reflective shoreline boundary handling.
    let nb_l = cell + vec2<i32>(-1, 0);
    let nb_r = cell + vec2<i32>(1, 0);
    let nb_d = cell + vec2<i32>(0, -1);
    let nb_u = cell + vec2<i32>(0, 1);

    let s_l = sample_ring_prev(nb_l, origin, prev_origin, reset_all, s_c, -1.0, 1.0);
    let s_r = sample_ring_prev(nb_r, origin, prev_origin, reset_all, s_c, -1.0, 1.0);
    let s_d = sample_ring_prev(nb_d, origin, prev_origin, reset_all, s_c, 1.0, -1.0);
    let s_u = sample_ring_prev(nb_u, origin, prev_origin, reset_all, s_c, 1.0, -1.0);

    var shore_contact = 0.0;
    if in_box(nb_l, origin) && textureLoad(wet_depth, toro_coord(nb_l), 0).r <= 0.002 {
        shore_contact += 1.0;
    }
    if in_box(nb_r, origin) && textureLoad(wet_depth, toro_coord(nb_r), 0).r <= 0.002 {
        shore_contact += 1.0;
    }
    if in_box(nb_d, origin) && textureLoad(wet_depth, toro_coord(nb_d), 0).r <= 0.002 {
        shore_contact += 1.0;
    }
    if in_box(nb_u, origin) && textureLoad(wet_depth, toro_coord(nb_u), 0).r <= 0.002 {
        shore_contact += 1.0;
    }

    // Lax-Wendroff / Rhie-Chow stabilized 2D shallow-water step:
    // lw = 0.55 * C^2 is provably von-Neumann stable (|lambda| < 1 for all
    // wavenumbers at C <= 0.44 even with zero drag) and damps checkerboard modes.
    let inv_2dx = 0.5 / dx;
    let lw = 0.55 * courant * courant;

    let dh_dx = (s_r.x - s_l.x) * inv_2dx;
    let dh_dz = (s_u.x - s_d.x) * inv_2dx;
    let dvx_dx = (s_r.y - s_l.y) * inv_2dx;
    let dvz_dz = (s_u.z - s_d.z) * inv_2dx;

    let lap_h = s_l.x + s_r.x + s_d.x + s_u.x - 4.0 * s_c.x;
    let lap_vx = s_l.y + s_r.y + s_d.y + s_u.y - 4.0 * s_c.y;
    let lap_vz = s_l.z + s_r.z + s_d.z + s_u.z - 4.0 * s_c.z;

    let edge = min(min(local.x, GRID_SIDE - 1 - local.x), min(local.y, GRID_SIDE - 1 - local.y));
    let sponge_t = max(0.0, 1.0 - f32(edge) / 18.0);
    let sponge = exp(-dt * 10.5 * sponge_t * sponge_t);
    let drag_v = exp(-dt * (0.30 + 0.16 / (0.15 + depth_m)));
    let drag_h = exp(-dt * 0.14);

    var vx_next = (s_c.y - GRAVITY * dh_dx * dt + lw * lap_vx) * drag_v * sponge;
    var vz_next = (s_c.z - GRAVITY * dh_dz * dt + lw * lap_vz) * drag_v * sponge;
    var h_next = (s_c.x - depth_m * (dvx_dx + dvz_dz) * dt + lw * lap_h) * drag_h * sponge;
    var foam_add = 0.0;

    // Concurrent blast splashes (substep 0 only) + continuous Kelvin V-wakes
    // and hover downdrafts (every substep, scaled by dt for FPS invariance).
    let count = min(u32(step_u.flags.z), 256u);
    if !reset_all && count > 0u {
        let inject_blasts = step_u.flags.y > 0.5;
        let world_xz = (vec2<f32>(f32(cell.x), f32(cell.y)) + vec2<f32>(0.5)) * cell_dm;
        for (var i = 0u; i < count; i = i + 1u) {
            let imp = impulses[i];
            let strength = imp.pos_rad.w;
            if strength <= 0.0001 {
                continue;
            }
            if imp.vel_meta.z < 0.5 && !inject_blasts {
                continue;
            }
            let delta_m = (world_xz - imp.pos_rad.xy) * 0.1;
            let r_m = max(imp.pos_rad.z * 0.1, dx * 1.15);
            let r_lim = r_m * 3.4;
            let d2 = dot(delta_m, delta_m);
            if d2 > r_lim * r_lim {
                continue;
            }
            if imp.vel_meta.z < 0.5 {
                // Blast / artillery / mortar splash impulse: depression crater + radial ring kick.
                let dist = sqrt(d2);
                let u_r = dist / r_m;
                let g_env = exp(-u_r * u_r * 2.1);
                h_next -= strength * 0.44 * (1.0 - 0.52 * u_r * u_r) * g_env;
                let rdir = safe_dir2(delta_m);
                let v_kick = strength * 1.95 * u_r * g_env;
                vx_next += rdir.x * v_kick;
                vz_next += rdir.y * v_kick;
                foam_add += clamp(strength * 0.92 * g_env, 0.0, 1.0);
            } else {
                // Moving-unit Kelvin V-wake emitter: bow/stern dipole + 19.47 deg divergent V-arms.
                let vel_m = imp.vel_meta.xy * 0.1;
                let speed = length(vel_m);
                let speed_w = clamp(speed * 0.34, 0.0, 1.0);
                if speed > 0.05 {
                    let fwd = safe_dir2(vel_m);
                    let right = vec2<f32>(-fwd.y, fwd.x);
                    let along = dot(delta_m, fwd);
                    let across = dot(delta_m, right);
                    let half_len = max(imp.vel_meta.w * 0.05, r_m * 0.75);
                    let sig2 = max(r_m * r_m * 0.55, dx * dx * 0.85);

                    let bow_d = delta_m - fwd * half_len;
                    let stern_d = delta_m + fwd * half_len;
                    let bow = exp(-dot(bow_d, bow_d) / sig2);
                    let stern = exp(-dot(stern_d, stern_d) / sig2);
                    let amp = strength * speed_w * dt * 8.0;

                    h_next += (bow * 0.68 - stern * 0.56) * amp;

                    // Kelvin wedge half-angle tan(19.47 deg) ~= 0.3535534.
                    let behind = max(-along, 0.0);
                    let in_wedge = smoothstep(0.0, -half_len * 0.45, along)
                        * exp(-behind / max(r_m * 4.5, 1.8));
                    let arm_off = abs(across) - behind * 0.3535534 - r_m * 0.32;
                    let arm = exp(-(arm_off * arm_off) / max(r_m * r_m * 0.45, dx * dx));
                    let phase = cos(behind * 2.5 / max(r_m, 0.6));
                    h_next += arm * in_wedge * amp * 0.45 * phase;
                    let sgn = select(-1.0, 1.0, across >= 0.0);
                    vx_next += right.x * sgn * arm * in_wedge * amp * 1.35;
                    vz_next += right.y * sgn * arm * in_wedge * amp * 1.35;

                    let wake_line = exp(-(across * across) / max(r_m * r_m * 0.58, dx * dx)) * in_wedge;
                    foam_add += clamp((stern * 0.65 + wake_line * 0.58) * strength * clamp(speed * 0.45, 0.0, 1.0) * dt * 6.5, 0.0, 0.88);
                }
                if imp.vel_meta.z >= 1.5 {
                    // Hovercraft cushion downdraft floor: keeps stationary/slow hovers alive over water.
                    let r_c = max(r_m * 0.85, dx * 1.1);
                    let u_c = sqrt(d2) / r_c;
                    let cushion = exp(-u_c * u_c * 1.9);
                    let pulse = 0.65 + 0.35 * sin(step_u.grid.w * 7.5 + imp.pos_rad.x * 0.13 + imp.pos_rad.y * 0.17);
                    let down_amp = strength * max(0.32, speed_w) * dt * 3.8 * pulse;
                    h_next -= (1.0 - 0.55 * u_c * u_c) * cushion * down_amp;
                    let rdir = safe_dir2(delta_m);
                    let v_out = u_c * cushion * down_amp * 2.2;
                    vx_next += rdir.x * v_out;
                    vz_next += rdir.y * v_out;
                    foam_add += clamp(cushion * strength * 0.42 * dt * 4.0, 0.0, 0.45);
                }
            }
        }
    }

    let slope_mag = length(vec2<f32>(dh_dx, dh_dz));
    let convergence = max(0.0, -(dvx_dx + dvz_dz));
    let shore_foam = select(0.0, clamp(abs(h_next) * 5.2, 0.0, 0.72), shore_contact > 0.5);
    let crest_foam = clamp((slope_mag - 0.14) * 2.1 + convergence * 0.24, 0.0, 0.68);
    let foam_next = clamp(
        s_c.w * exp(-dt * 0.45) + foam_add + (shore_foam * 4.0 + crest_foam * 3.0) * dt,
        0.0,
        1.0,
    );

    let out_val = vec4<f32>(
        clamp(h_next, -1.8, 1.8),
        clamp(vx_next, -6.0, 6.0),
        clamp(vz_next, -6.0, 6.0),
        foam_next,
    );
    textureStore(next_state, tc, out_val);
}

struct In {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

struct RingSample {
    state: vec4<f32>,
    slope: vec2<f32>,
    lap: f32,
    weight: f32,
};

fn fetch_ring_bilinear(tex: texture_2d<f32>, origin_f: vec2<f32>, cell_dm: f32, xz: vec2<f32>) -> vec4<f32> {
    let rel = xz / cell_dm - origin_f - vec2<f32>(0.5);
    let base_l = vec2<i32>(floor(rel));
    let f = clamp(rel - vec2<f32>(base_l), vec2<f32>(0.0), vec2<f32>(1.0));
    let o_i = vec2<i32>(round(origin_f));

    let c00 = o_i + clamp(base_l, vec2<i32>(0), vec2<i32>(GRID_SIDE - 1));
    let c10 = o_i + clamp(base_l + vec2<i32>(1, 0), vec2<i32>(0), vec2<i32>(GRID_SIDE - 1));
    let c01 = o_i + clamp(base_l + vec2<i32>(0, 1), vec2<i32>(0), vec2<i32>(GRID_SIDE - 1));
    let c11 = o_i + clamp(base_l + vec2<i32>(1, 1), vec2<i32>(0), vec2<i32>(GRID_SIDE - 1));

    let v00 = textureLoad(tex, toro_coord(c00), 0);
    let v10 = textureLoad(tex, toro_coord(c10), 0);
    let v01 = textureLoad(tex, toro_coord(c01), 0);
    let v11 = textureLoad(tex, toro_coord(c11), 0);
    return mix(mix(v00, v10, f.x), mix(v01, v11, f.x), f.y);
}

fn sample_ring_field(tex: texture_2d<f32>, ring_cfg: vec4<f32>, xz: vec2<f32>) -> RingSample {
    let origin_f = ring_cfg.xy;
    let cell_dm = ring_cfg.z;
    let cell_m = ring_cfg.w;
    let rel = xz / cell_dm - origin_f;
    if rel.x < 1.0 || rel.y < 1.0 || rel.x > f32(GRID_SIDE - 2) || rel.y > f32(GRID_SIDE - 2) {
        return RingSample(vec4<f32>(0.0), vec2<f32>(0.0), 0.0, 0.0);
    }
    let edge = min(
        min(rel.x, f32(GRID_SIDE) - rel.x),
        min(rel.y, f32(GRID_SIDE) - rel.y),
    );
    let weight = smoothstep(2.0, 22.0, edge);
    let c = fetch_ring_bilinear(tex, origin_f, cell_dm, xz);
    let l = fetch_ring_bilinear(tex, origin_f, cell_dm, xz - vec2<f32>(cell_dm, 0.0)).x;
    let r = fetch_ring_bilinear(tex, origin_f, cell_dm, xz + vec2<f32>(cell_dm, 0.0)).x;
    let d = fetch_ring_bilinear(tex, origin_f, cell_dm, xz - vec2<f32>(0.0, cell_dm)).x;
    let u = fetch_ring_bilinear(tex, origin_f, cell_dm, xz + vec2<f32>(0.0, cell_dm)).x;
    let slope = vec2<f32>((r - l) / (2.0 * cell_m), (u - d) / (2.0 * cell_m));
    let lap = (l + r + d + u - 4.0 * c.x) / max(cell_m * cell_m, 0.25);
    return RingSample(c, slope, lap, weight);
}

@fragment
fn overlay_water(input: In) -> @location(0) vec4<f32> {
    if ov.flags.x < 0.5 {
        discard;
    }

    let px = vec2<i32>(input.position.xy);
    let surf_d = textureLoad(surface_depth, px, 0);
    let bed_d = textureLoad(bed_depth, px, 0);
    // Relative reverse-Z tolerance preserves shallow 2 dm shores beyond 500 m
    // while discarding dry pixels (matching `water_pass.wgsl`) with zero writes.
    if surf_d <= bed_d * (1.0 + 1e-5) || surf_d <= 0.0 {
        discard;
    }

    let ndc = vec2<f32>(input.uv.x * 2.0 - 1.0, 1.0 - input.uv.y * 2.0);
    let wp_h = ov.world_from_clip * vec4<f32>(ndc, surf_d, 1.0);
    let pw = wp_h.xyz / max(abs(wp_h.w), 1e-6);

    var col_depth_dm = 32.0;
    if bed_d > 0.0 {
        let bed_h = ov.world_from_clip * vec4<f32>(ndc, bed_d, 1.0);
        let bed_pos = bed_h.xyz / max(abs(bed_h.w), 1e-6);
        col_depth_dm = max(pw.y - bed_pos.y, 0.0);
    }

    let r0 = sample_ring_field(ring0_tex, ov.ring0, pw.xz);
    let r1 = sample_ring_field(ring1_tex, ov.ring1, pw.xz);
    let blend = r0.weight;
    let w_total = max(r0.weight, r1.weight);
    if w_total <= 0.001 {
        discard;
    }

    let state = mix(r1.state, r0.state, blend);
    let slope = mix(r1.slope, r0.slope, blend) * w_total;
    let lap = mix(r1.lap, r0.lap, blend) * w_total;
    let foam_sim = clamp(state.w * w_total, 0.0, 1.0);
    let slope_len = length(slope);
    if foam_sim <= 0.004 && slope_len <= 0.004 && abs(lap) <= 0.01 {
        discard;
    }

    // Reconstruct per-pixel view ray from clip space (z=1.0 -> z=0.5) so both
    // perspective and orthographic RTS cameras compute exact parallel view_dir.
    let near_h = ov.world_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    let mid_h = ov.world_from_clip * vec4<f32>(ndc, 0.5, 1.0);
    let ro = near_h.xyz / max(abs(near_h.w), 1e-6);
    let far_p = mid_h.xyz / max(abs(mid_h.w), 1e-6);
    let cam_dist = length(pw - ro);
    let dist_fade = 1.0 - smoothstep(2600.0, 5600.0, cam_dist);
    if dist_fade <= 0.001 {
        discard;
    }

    let base_rgba = textureLoad(scene_tex, px, 0);
    let view_dir = safe_dir3(ro - far_p);
    let sun = safe_dir3(ov.sun.xyz);
    let n_wave = safe_dir3(vec3<f32>(-slope.x * 1.15, 1.0, -slope.y * 1.15));

    // 1. Physical GGX sun specular glint delta from shallow-water wave normal perturbation.
    var glint_rgb = vec3<f32>(0.0);
    let sun_vis = smoothstep(0.02, 0.16, sun.y) * step(0.01, ov.sun.w);
    if sun_vis > 0.0 && slope_len > 0.004 {
        let h_vec = safe_dir3(sun + view_dir);
        let nh = clamp(dot(n_wave, h_vec), 0.0, 1.0);
        let nh_flat = clamp(h_vec.y, 0.0, 1.0);
        let rough = clamp(0.08 + cam_dist * 0.00004, 0.08, 0.28);
        let a2 = max(rough * rough * rough * rough, 0.0004);
        let d_w = a2 / (3.14159265 * pow(1.0 + nh * nh * (a2 - 1.0), 2.0));
        let d_f = a2 / (3.14159265 * pow(1.0 + nh_flat * nh_flat * (a2 - 1.0), 2.0));
        let spec_delta = clamp((d_w - d_f) * 0.14, -0.12, 1.35);
        let nv = clamp(dot(n_wave, view_dir), 0.0, 1.0);
        let fresnel = 0.02 + 0.98 * pow(1.0 - nv, 5.0);
        glint_rgb = ov.key_rgb.rgb * (ov.sun.w * sun_vis * max(spec_delta, 0.0) * (0.35 + 0.65 * fresnel) * ov.flags.z);
    }

    // 2. Subtle wave-curvature caustic shimmer on shallow submerged beds (0.2..2.8 m).
    var caustic_rgb = vec3<f32>(0.0);
    let shallow_w = smoothstep(1.2, 4.5, col_depth_dm) * (1.0 - smoothstep(14.0, 30.0, col_depth_dm));
    if shallow_w > 0.002 && sun_vis > 0.0 {
        let focus = clamp(-lap * 0.35, 0.0, 1.0);
        caustic_rgb = ov.key_rgb.rgb * (focus * shallow_w * sun_vis * 0.26 * ov.flags.w);
    }

    // 3. Organic high-frequency broken white-cap / Kelvin wake / shore-lap foam.
    let time = ov.camera.w;
    let b1 = bubble_noise(pw.xz * 0.34 + vec2<f32>(time * 0.25, -time * 0.18));
    let b2 = bubble_noise(pw.xz * 0.82 - vec2<f32>(time * 0.31, time * 0.22));
    let lace = b1 * 0.62 + b2 * 0.38;
    let foam_cov = clamp(
        foam_sim * smoothstep(0.20, 0.72, lace + foam_sim * 0.42) * ov.flags.y,
        0.0,
        0.86,
    );
    let foam_lit = vec3<f32>(0.80, 0.83, 0.85)
        * (ov.sky.rgb * 0.92 + ov.key_rgb.rgb * (ov.sun.w * max(sun.y, 0.0) * 0.36));

    // Subtle crest/trough sky-reflection tint shift along wave slopes.
    let slope_tint = clamp(dot(n_wave.xz, sun.xz) * 0.12, -0.06, 0.09);
    var rgb = base_rgba.rgb * (1.0 + slope_tint * dist_fade) + (glint_rgb + caustic_rgb) * dist_fade;
    rgb = mix(rgb, foam_lit, foam_cov * dist_fade);
    return vec4<f32>(max(rgb, vec3<f32>(0.0)), base_rgba.a);
}
