// Shallow water solver with an optical normal, foam and curvature export.
// Ring 0 (Near): 0.5 m/cell (5 dm/cell), 256x256 = 128x128 m (Kelvin V-wakes, splashes, shore lap).
// Ring 1 (Far):  2.0 m/cell (20 dm/cell), 256x256 = 512x512 m (artillery/nuclear basin waves).
// Self-contained WGSL: zero #import directives, zero shader defs, zero signed %,
// guarded normalizations, 2/16 sampled textures, 2/8 storage buffers.

struct WaterImpulse {
    pos_rad: vec4<f32>,  // xy = world XZ (dm), z = radius (dm), w = strength
    vel_meta: vec4<f32>, // xy = vel XZ (dm/s), z = kind (0=blast/splash, 1=kelvin wake, 2=hover wake+downdraft), w = length (dm)
};

struct WaterSimStepUniform {
    origin: vec4<i32>,   // xy = current ring origin cell, zw = previous ring origin cell
    grid: vec4<f32>,     // x = cell_m (0.5 or 2.0), y = cell_dm (5.0 or 20.0), z = dt_s, w = sim_time_s
    flags: vec4<f32>,    // x = reset (0/1), y = inject_blasts (0/1), z = impulse_count, w = intermediate (-1), live (0/1), disabled (2/3)
};

@group(0) @binding(0) var<uniform> step_u: WaterSimStepUniform;
@group(0) @binding(1) var prev_state: texture_2d<f32>;
@group(0) @binding(2) var wet_depth: texture_2d<f32>;
@group(0) @binding(3) var<storage, read> impulse_data: array<vec4<u32>>;
// First 256 pairs are emissions. Next 512 pairs mark candidates for each
// local 16x16-tile in each ring, in original, deterministic emitter order.
const IMPULSE_MASKS:u32=512u;
@group(0) @binding(4) var next_state: texture_storage_2d<rgba16float, write>;

@group(0) @binding(5) var<storage,read_write> wave_field:array<u32>;

const WAKE_STRIDE:u32=65540u;

// Write once on the final substep. Coordinates stay local here, unlike the
// toroidal state texture. No fragment can interpolate across a wrapped edge.
// One cell stores the optical normal offset, bubble fraction and curvature.
fn emit_wake(local:vec2<i32>, optical:vec4<f32>) {
    if step_u.flags.w<0. {return;}
    let kind=u32(step_u.flags.w);
    let base=(kind&1u)*WAKE_STRIDE;
    if all(local==vec2<i32>(0)) {
        wave_field[base]=select(0x57414b45u,0u,kind>=2u);
        wave_field[base+1u]=bitcast<u32>(step_u.origin.x);
        wave_field[base+2u]=bitcast<u32>(step_u.origin.y);
        wave_field[base+3u]=bitcast<u32>(step_u.grid.y);
    }
    if kind<2u {
        let index=base+4u+u32(local.y)*256u+u32(local.x);
        wave_field[index]=pack4x8snorm(optical);
    }
}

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


fn safe_dir2(v: vec2<f32>) -> vec2<f32> {
    let l2 = dot(v, v);
    if l2 > 1e-12 {
        return v * inverseSqrt(l2);
    }
    return vec2<f32>(1.0, 0.0);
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
        emit_wake(local,vec4<f32>(0.0));
        return;
    }

    let reset_all = step_u.flags.x > 0.5;
    let valid_prev = !reset_all && in_box(cell, prev_origin);
    let s_c = select(vec4<f32>(0.0), textureLoad(prev_state, tc, 0), valid_prev);

    let dt_in = step_u.grid.z;
    // Even a zero-time camera shift must republish neighbouring slopes.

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
    if !reset_all && count > 0u && dt > 0.0 {
        let inject_blasts = step_u.flags.y > 0.5;
        let world_xz = (vec2<f32>(f32(cell.x), f32(cell.y)) + vec2<f32>(0.5)) * cell_dm;
        let tile = select(0u,256u,cell_dm>10.) + (id.y>>4u)*16u + (id.x>>4u);
        var word = 0u;
        var pending = 0u;
        loop {
            if pending==0u {
                if (word<<5u) >= count {break;}
                if count<=4u {pending=(1u<<count)-1u;}
                else {pending=impulse_data[IMPULSE_MASKS+tile*2u+(word>>2u)][word&3u];}
                word+=1u;
                if pending==0u {continue;}
            }
            let i = ((word-1u)<<5u) + firstTrailingBit(pending);
            pending = pending & (pending - 1u);
            if i>=count {break;}
            let imp = WaterImpulse(bitcast<vec4<f32>>(impulse_data[i*2u]),
                                   bitcast<vec4<f32>>(impulse_data[i*2u+1u]));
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
                    // A submerged bow diverts water around the hull. Force
                    // velocity by a bounded pressure gradient, never add a
                    // continuous sheet of height to a closed pond.
                    let speed_sq = speed * speed;
                    let regime = speed_sq / (speed_sq + GRAVITY * max(depth_m, dx));
                    let head = min(0.24, depth_m * 0.38) * strength * regime;
                    let helm = (bow_d * bow * 1.12 - stern_d * stern * 0.66)
                        * (2.0 * GRAVITY * head / sig2);
                    let behind = max(-along, 0.0);
                    let in_wedge = smoothstep(0.0, max(half_len * 0.45, dx), behind)
                        * exp(-behind / max(r_m * 4.5, 1.8));
                    let arm_off = abs(across) - behind * 0.3535534 - r_m * 0.32;
                    let arm = exp(-(arm_off * arm_off) / max(r_m * r_m * 0.28, dx * dx));
                    let phase = cos(behind * 2.5 / max(r_m, 0.6));
                    let sgn = select(-1.0, 1.0, across >= 0.0);
                    let wake_v = right * sgn * arm * in_wedge * phase * (head * 2.85);
                    let accel = helm + wake_v;
                    vx_next += accel.x * dt;
                    vz_next += accel.y * dt;

                    // Two narrow tread/leg trails, clear centre. Strength is a
                    // rate with a time constant independent of render frequency.
                    let jet = abs(across) - 0.57 * r_m;
                    let strip = exp(-(jet * jet) / max(0.052 * r_m * r_m, dx * dx * 0.58));
                    let churn = strip * in_wedge * exp(-behind / max(r_m * 1.75, 1.2));
                    let turbulent = strength * smoothstep(0.22, 0.94, regime);
                    foam_add += (churn * 2.3 + stern * 0.56 + arm * in_wedge * 0.23)
                        * turbulent * dt;
                }
                if imp.vel_meta.z >= 1.5 {
                    // Hovercraft cushion downdraft floor: keeps stationary/slow hovers alive over water.
                    let r_c = max(r_m * 0.85, dx * 1.1);
                    let u_c = sqrt(d2) / r_c;
                    let cushion = exp(-u_c * u_c * 1.9);
                    let pulse = 0.65 + 0.35 * sin(step_u.grid.w * 7.5 + imp.pos_rad.x * 0.13 + imp.pos_rad.y * 0.17);
                    let down_amp = strength * max(0.32, speed_w) * dt * 3.8 * pulse;
                    // A cushion redistributes water horizontally. Its static
                    // pressure cannot remove any volume from a sealed pond.
                    let rdir = safe_dir2(delta_m);
                    let v_out = u_c * cushion * down_amp * 1.45;
                    vx_next += rdir.x * v_out;
                    vz_next += rdir.y * v_out;
                    foam_add += cushion * strength * dt * (0.15 + 0.65 * speed_w);
                }
            }
        }
    }

    let slope_mag = length(vec2<f32>(dh_dx, dh_dz));
    let convergence = max(0.0, -(dvx_dx + dvz_dz));
    // Gentle reflected waves should colour the normal, not foam indefinitely.
    // Require actual compression, a steep front or a breaking shallow lip.
    let collapse = smoothstep(0.18, 1.25, convergence);
    let steep = smoothstep(0.105, 0.46, slope_mag);
    let lip = smoothstep(0.032, 0.20, abs(h_next)) * smoothstep(0.04, 0.30, slope_mag);
    let shore = select(0.0, lip * 0.84, shore_contact > 0.5);
    let breaking = 0.9 * steep * (0.38 + collapse) + 0.43 * collapse * collapse + shore;
    let previous = s_c.w * exp(-dt * 1.16);
    let foam_next = clamp(previous + (1.0 - previous) * (1.0 - exp(-foam_add - breaking * dt)),0.0,1.0);
    let normal_xz = -vec2<f32>(dh_dx,dh_dz);
    emit_wake(local,vec4<f32>(normal_xz * 2.0, foam_next, -lap_h / max(dx, 0.5)));

    let out_val = vec4<f32>(
        clamp(h_next, -1.8, 1.8),
        clamp(vx_next, -6.0, 6.0),
        clamp(vz_next, -6.0, 6.0),
        foam_next,
    );
    textureStore(next_state, tc, out_val);
}
