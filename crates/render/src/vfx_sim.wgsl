// GPU compute combat VFX particle simulator, 3D curl-noise advection,
// ground bounce/slide, frustum culling, and draw-indirect compaction (32,768 pool).
// Self-contained WGSL: no imports, no shader defs, zero signed remainder, clamped indices.

struct GpuParticle {
    // xyz = world position, w = age in seconds
    pos_age: vec4<f32>,
    // xyz = world velocity (units/s), w = lifetime in seconds (<= 0.0 = inactive)
    vel_life: vec4<f32>,
    // x = start_radius, y = end_radius, z = floor_y (<= -500.0 disables floor), w = drag
    size_phys: vec4<f32>,
    // x = r16 | (g16 << 16) in [0..16], y = b16 | (a16 << 16) in [0..16, 0..2],
    // z = arch(0..8) | blend(8..16) | stretch(16..24) | bounce(24..32), w = seed
    color_meta: vec4<u32>,
};

struct IndirectArgs {
    vertex_count: u32,
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
};

struct VfxSimUniform {
    clip_from_world: mat4x4<f32>,
    frustum_planes: array<vec4<f32>, 6>,
    section: vec4<f32>,
    // x = dt, y = sim_time, z = proj_px_scale, w = gravity
    time_params: vec4<f32>,
    // x = spawn_count, y = ring_head, z = capacity (32768), w = clear_all (0 or 1)
    counts: vec4<u32>,
};

@group(0) @binding(0) var<uniform> sim: VfxSimUniform;
@group(0) @binding(1) var<storage, read> spawn_queue: array<GpuParticle>;
@group(0) @binding(2) var<storage, read_write> particles: array<GpuParticle>;
@group(0) @binding(3) var<storage, read_write> indirect_args: array<IndirectArgs>;
@group(0) @binding(4) var<storage, read_write> visible_indices: array<u32>;

const RING_MASK: u32 = 32767u;

const ARCH_DENSE_SMOKE: u32 = 0u;
const ARCH_FIREBALL: u32 = 1u;
const ARCH_HOT_SPARK: u32 = 2u;
const ARCH_GROUND_DUST: u32 = 3u;
const ARCH_DEBRIS_TRAIL: u32 = 4u;
const ARCH_STEAM_VAPOR: u32 = 5u;
const ARCH_COLD_VAPOR: u32 = 6u;

fn hash31(q: vec3<i32>, salt: u32) -> f32 {
    var h = (bitcast<u32>(q.x) * 73856093u)
        ^ (bitcast<u32>(q.y) * 19349663u)
        ^ (bitcast<u32>(q.z) * 83492791u)
        ^ (salt * 2654435761u);
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn value_noise_3d(p: vec3<f32>, salt: u32) -> f32 {
    let i = vec3<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0) - 2.0 * f);
    let n000 = hash31(i + vec3<i32>(0, 0, 0), salt);
    let n100 = hash31(i + vec3<i32>(1, 0, 0), salt);
    let n010 = hash31(i + vec3<i32>(0, 1, 0), salt);
    let n110 = hash31(i + vec3<i32>(1, 1, 0), salt);
    let n001 = hash31(i + vec3<i32>(0, 0, 1), salt);
    let n101 = hash31(i + vec3<i32>(1, 0, 1), salt);
    let n011 = hash31(i + vec3<i32>(0, 1, 1), salt);
    let n111 = hash31(i + vec3<i32>(1, 1, 1), salt);
    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    let nxy0 = mix(nx00, nx10, u.y);
    let nxy1 = mix(nx01, nx11, u.y);
    return mix(nxy0, nxy1, u.z);
}

// Divergence-free 3D curl noise via central differences of a 3-component vector potential.
fn curl_noise_3d(p: vec3<f32>) -> vec3<f32> {
    let e = 0.25;
    let dpy_z = value_noise_3d(p + vec3<f32>(0.0, e, 0.0), 3u)
        - value_noise_3d(p - vec3<f32>(0.0, e, 0.0), 3u);
    let dpz_y = value_noise_3d(p + vec3<f32>(0.0, 0.0, e), 2u)
        - value_noise_3d(p - vec3<f32>(0.0, 0.0, e), 2u);

    let dpz_x = value_noise_3d(p + vec3<f32>(0.0, 0.0, e), 1u)
        - value_noise_3d(p - vec3<f32>(0.0, 0.0, e), 1u);
    let dpx_z = value_noise_3d(p + vec3<f32>(e, 0.0, 0.0), 3u)
        - value_noise_3d(p - vec3<f32>(e, 0.0, 0.0), 3u);

    let dpx_y = value_noise_3d(p + vec3<f32>(e, 0.0, 0.0), 2u)
        - value_noise_3d(p - vec3<f32>(e, 0.0, 0.0), 2u);
    let dpy_x = value_noise_3d(p + vec3<f32>(0.0, e, 0.0), 1u)
        - value_noise_3d(p - vec3<f32>(0.0, e, 0.0), 1u);

    let inv_2e = 0.5 / e;
    return vec3<f32>(
        (dpy_z - dpz_y) * inv_2e,
        (dpz_x - dpx_z) * inv_2e,
        (dpx_y - dpy_x) * inv_2e,
    );
}

@compute @workgroup_size(64)
fn clear_particles(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(num_workgroups) num_wg: vec3<u32>,
    @builtin(local_invocation_index) local_idx: u32,
) {
    let idx = (wg_id.x + wg_id.y * num_wg.x) * 64u + local_idx;
    let cap = min(sim.counts.z, arrayLength(&particles));
    if idx < cap {
        particles[idx].vel_life.w = 0.0;
    }
}

@compute @workgroup_size(64)
fn spawn_particles(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(num_workgroups) num_wg: vec3<u32>,
    @builtin(local_invocation_index) local_idx: u32,
) {
    let i = (wg_id.x + wg_id.y * num_wg.x) * 64u + local_idx;
    if i >= sim.counts.x || i >= arrayLength(&spawn_queue) {
        return;
    }
    let pool_len = arrayLength(&particles);
    if pool_len == 0u {
        return;
    }
    let dst = (sim.counts.y + i) & RING_MASK;
    if dst < pool_len {
        particles[dst] = spawn_queue[i];
    }
}

@compute @workgroup_size(64)
fn step_and_cull(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(num_workgroups) num_wg: vec3<u32>,
    @builtin(local_invocation_index) local_idx: u32,
) {
    let idx = (wg_id.x + wg_id.y * num_wg.x) * 64u + local_idx;
    let cap = min(sim.counts.z, arrayLength(&particles));
    if idx >= cap {
        return;
    }

    var p = particles[idx];
    let life = p.vel_life.w;
    if life <= 0.0 {
        return;
    }

    let dt = clamp(sim.time_params.x, 0.0, 0.1);
    var age = p.pos_age.w + dt;
    if age >= life {
        particles[idx].vel_life.w = 0.0;
        return;
    }

    let t = clamp(age / max(life, 1e-4), 0.0, 1.0);
    let packed_meta = p.color_meta.z;
    let arch = packed_meta & 255u;
    let blend_bucket = min((packed_meta >> 8u) & 255u, 1u);
    let stretch_max = 1.0 + f32((packed_meta >> 16u) & 255u) * (11.0 / 255.0);
    let bounce = f32((packed_meta >> 24u) & 255u) * (1.0 / 255.0);

    var pos = p.pos_age.xyz;
    var vel = p.vel_life.xyz;
    let radius = mix(p.size_phys.x, p.size_phys.y, t);

    if dt > 0.0 {
        let gravity = max(sim.time_params.w, 1.0);
        var accel = vec3<f32>(0.0);
        var curl_gain = 0.0;
        var curl_freq = 0.085;

        if arch == ARCH_DENSE_SMOKE {
            // Buoyant smoke rises faster when hot and slows as it cools into ambient air.
            accel.y = mix(7.2, 2.1, t);
            curl_gain = 5.4;
            curl_freq = 0.075;
        } else if arch == ARCH_FIREBALL {
            // Intense thermal updraft early, curling outward as the crown rolls over.
            accel.y = mix(14.5, 3.2, t);
            curl_gain = 8.2;
            curl_freq = 0.095;
        } else if arch == ARCH_HOT_SPARK {
            accel.y = -gravity;
            curl_gain = 1.6;
            curl_freq = 0.14;
        } else if arch == ARCH_GROUND_DUST {
            accel.y = mix(1.8, -3.2, t);
            curl_gain = 3.8;
            curl_freq = 0.10;
        } else if arch == ARCH_DEBRIS_TRAIL {
            accel.y = mix(3.4, 1.4, t);
            curl_gain = 4.6;
            curl_freq = 0.11;
        } else if arch == ARCH_STEAM_VAPOR {
            accel.y = mix(5.5, 2.4, t);
            curl_gain = 3.2;
            curl_freq = 0.10;
        } else {
            // Cold annihilation vapor drifts slowly with gentle upward eddies.
            accel.y = 1.6;
            curl_gain = 2.8;
            curl_freq = 0.09;
        }

        if curl_gain > 0.0 {
            let wind_phase = vec3<f32>(sim.time_params.y * 0.22, -sim.time_params.y * 0.35, sim.time_params.y * 0.14);
            let curl = curl_noise_3d(pos * curl_freq + wind_phase);
            accel = accel + curl * curl_gain;
        }

        vel = vel + accel * dt;

        // Unconditionally stable quadratic air drag.
        let drag = max(p.size_phys.w, 0.0);
        let speed = sqrt(dot(vel, vel));
        let damp = 1.0 / (1.0 + drag * dt * (1.0 + 0.035 * speed));
        vel = vel * damp;

        pos = pos + vel * dt;

        // Ground height bounce (sparks) or slide/spread (dust & smoke).
        let floor_y = p.size_phys.z;
        if floor_y > -500.0 {
            let contact_y = floor_y + select(radius * 0.22, 0.14, arch == ARCH_HOT_SPARK);
            if pos.y < contact_y {
                pos.y = contact_y;
                if vel.y < 0.0 {
                    if bounce > 0.02 {
                        vel.y = -vel.y * bounce;
                        vel.x = vel.x * 0.72;
                        vel.z = vel.z * 0.72;
                    } else {
                        // Ground-impinging dust/smoke spreads radially along the floor.
                        let spill = min(-vel.y * 0.35, 6.0);
                        let seed_ang = f32(p.color_meta.w & 4095u) * (6.2831853 / 4096.0);
                        vel.x = vel.x * 0.88 + cos(seed_ang) * spill;
                        vel.z = vel.z * 0.88 + sin(seed_ang) * spill;
                        vel.y = 0.0;
                    }
                }
            }
        }

        p.pos_age = vec4<f32>(pos, age);
        p.vel_life = vec4<f32>(vel, life);
        particles[idx] = p;
    }

    // Section-cut clipping in Laboratory mode.
    if dot(sim.section.xyz, sim.section.xyz) > 0.5 {
        if dot(pos, sim.section.xyz) + sim.section.w < -radius {
            return;
        }
    }

    // Conservative bounding radius including velocity elongation for sparks/tracers.
    let speed = sqrt(dot(vel, vel));
    let cull_r = max(radius, 0.15) * clamp(1.0 + speed * 0.04, 1.0, stretch_max);

    // 6-plane frustum sphere test (reverse-Z planes extracted on CPU).
    for (var fi = 0u; fi < 6u; fi = fi + 1u) {
        let pl = sim.frustum_planes[fi];
        if dot(pl.xyz, pos) + pl.w < -cull_r {
            return;
        }
    }

    // Subpixel reject to save fragment fillrate at strategic zoom.
    let clip = sim.clip_from_world * vec4<f32>(pos, 1.0);
    let px_diam = (2.0 * cull_r * sim.time_params.z) / max(abs(clip.w), 1e-4);
    if px_diam < 0.35 {
        return;
    }

    if blend_bucket >= arrayLength(&indirect_args) {
        return;
    }
    let out_slot = atomicAdd(&indirect_args[blend_bucket].instance_count, 1u);
    if out_slot < cap {
        let dst = blend_bucket * cap + out_slot;
        if dst < arrayLength(&visible_indices) {
            visible_indices[dst] = idx;
        }
    }
}

@compute @workgroup_size(4)
fn clamp_indirect(@builtin(local_invocation_index) idx: u32) {
    if idx < 2u && idx < arrayLength(&indirect_args) {
        atomicMin(&indirect_args[idx].instance_count, sim.counts.z);
    }
}
