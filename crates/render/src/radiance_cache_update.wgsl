// 2-Cascade Brick-Sparse Multi-Bounce Voxel Radiance Cache compute updater.
// Prepended by host with: terrain_common.wgsl + terrain_surface.wgsl +
// mesh_shadows.wgsl + voxel_gi_common.wgsl + world_irradiance.wgsl.
// Self-contained WGSL: zero directives, zero signed modulo, zero bare normalize().

struct GpuCombatLight {
    pos_radius: vec4<f32>,
    color_flags: vec4<f32>,
};

struct CombatLightBuffer {
    header: vec4<u32>,
    lights: array<GpuCombatLight, 64>,
};

@group(0) @binding(13) var<storage, read> combat_lights: CombatLightBuffer;
@group(0) @binding(14) var<storage, read> active_bricks: array<u32>;
@group(0) @binding(38) var<uniform> scene_sky: WorldSky;
@group(0) @binding(41) var<storage, read> distant_mip: array<u32>;
@group(0) @binding(42) var radiance_l0_prev: texture_3d<f32>;
@group(0) @binding(43) var radiance_l1_prev: texture_3d<f32>;
@group(0) @binding(44) var radiance_sampler: sampler;
@group(0) @binding(45) var radiance_l0_out: texture_storage_3d<rgba16float, write>;
@group(0) @binding(46) var radiance_l1_out: texture_storage_3d<rgba16float, write>;
@group(0) @binding(47) var<uniform> rc: RadianceCacheParams;

struct RcDistantMip6Layout {
    valid: bool,
    d0: vec2<u32>,
    d1: vec2<u32>,
    d2: vec2<u32>,
    d3: vec2<u32>,
    d4: vec2<u32>,
    d5: vec2<u32>,
    o1: u32,
    o2: u32,
    o3: u32,
    o4: u32,
    o5: u32,
};

fn rc_distant_mip6_layout(cols: vec2<u32>) -> RcDistantMip6Layout {
    let d0 = (cols + vec2(1u)) >> vec2(1u);
    let d1 = (d0 + vec2(1u)) >> vec2(1u);
    let d2 = (d1 + vec2(1u)) >> vec2(1u);
    let d3 = (d2 + vec2(1u)) >> vec2(1u);
    let d4 = (d3 + vec2(1u)) >> vec2(1u);
    let d5 = (d4 + vec2(1u)) >> vec2(1u);
    let o1 = d0.x * d0.y;
    let o2 = o1 + d1.x * d1.y;
    let o3 = o2 + d2.x * d2.y;
    let o4 = o3 + d3.x * d3.y;
    let o5 = o4 + d4.x * d4.y;
    let total = o5 + d5.x * d5.y;
    let valid = cols.x > 0u && cols.y > 0u && arrayLength(&distant_mip) >= total;
    return RcDistantMip6Layout(valid, d0, d1, d2, d3, d4, d5, o1, o2, o3, o4, o5);
}

fn rc_distant_mip6_word(lay: RcDistantMip6Layout, level: u32, q: vec2<u32>) -> u32 {
    let shift = level + 1u;
    let qt = q >> vec2(shift);
    if level == 0u { return distant_mip[qt.x + lay.d0.x * qt.y]; }
    if level == 1u { return distant_mip[lay.o1 + qt.x + lay.d1.x * qt.y]; }
    if level == 2u { return distant_mip[lay.o2 + qt.x + lay.d2.x * qt.y]; }
    if level == 3u { return distant_mip[lay.o3 + qt.x + lay.d3.x * qt.y]; }
    if level == 4u { return distant_mip[lay.o4 + qt.x + lay.d4.x * qt.y]; }
    return distant_mip[lay.o5 + qt.x + lay.d5.x * qt.y];
}

fn rc_distant_mip6_try_skip(
    ro: vec3<f32>,
    rd: vec3<f32>,
    inv: vec3<f32>,
    t: f32,
    end: f32,
    q: vec2<i32>,
    step_xz: vec2<i32>,
    edge: f32,
    level: u32,
    cols_i: vec2<i32>,
    mip_word: u32,
) -> DistantSkip {
    let shift = level + 1u;
    let tile_cols = i32(1u << shift);
    let qt = vec2<i32>(vec2<u32>(q) >> vec2(shift));
    let q_lo = qt * tile_cols;
    let q_hi = min(q_lo + vec2(tile_cols), cols_i);
    let tile_lo = vec2<f32>(q_lo) * edge;
    let tile_hi = min(vec2<f32>(q_hi) * edge, p.distant_bounds.xz);
    let exit_x = select(tile_lo.x, tile_hi.x, rd.x > 0.0);
    let exit_z = select(tile_lo.y, tile_hi.y, rd.z > 0.0);
    let far_x = select(1e30, (exit_x - ro.x) * inv.x, rd.x != 0.0);
    let far_z = select(1e30, (exit_z - ro.z) * inv.z, rd.z != 0.0);
    let tile_exit = min(far_x, far_z);
    let seg_exit = clamp(tile_exit, t, end);

    let max_y_raw = mip_word >> 16u;
    let ray_y_enter = ro.y + rd.y * t;
    let ray_y_exit = ro.y + rd.y * seg_exit;
    let skip = max_y_raw == 0u || min(ray_y_enter, ray_y_exit) > f32(max_y_raw) + 0.02;
    if !skip {
        return DistantSkip(0u, t, q);
    }

    let next_t = max(t, tile_exit);
    var nq = q;
    let q_max = q_hi - vec2(1);
    if far_x < far_z {
        nq.x = select(q_lo.x - 1, q_hi.x, rd.x > 0.0);
        let cz = clamp(i32(floor((ro.z + rd.z * next_t) / edge)), q_lo.y, q_max.y);
        nq.y = select(select(min(q.y, cz), max(q.y, cz), step_xz.y > 0), q.y, step_xz.y == 0);
    } else if far_z < far_x {
        nq.y = select(q_lo.y - 1, q_hi.y, rd.z > 0.0);
        let cx = clamp(i32(floor((ro.x + rd.x * next_t) / edge)), q_lo.x, q_max.x);
        nq.x = select(select(min(q.x, cx), max(q.x, cx), step_xz.x > 0), q.x, step_xz.x == 0);
    } else {
        nq.x = select(q_lo.x - 1, q_hi.x, rd.x > 0.0);
        nq.y = select(q_lo.y - 1, q_hi.y, rd.z > 0.0);
    }
    return DistantSkip(1u, next_t, nq);
}

struct RcRayHit {
    t: f32,
    normal: vec3<f32>,
    material: u32,
    canopy_trans: f32,
    exhausted: u32,
};

fn rc_trace_local(ro: vec3<f32>, rd: vec3<f32>, limit: f32, max_steps: i32) -> RcRayHit {
    if overview_only() {
        return RcRayHit(limit, vec3(0., 1., 0.), 0u, 1., 0u);
    }
    var canopy_trans = 1.0;
    let inv = 1.0 / select(vec3(1e-30), rd, rd != vec3(0.0));
    let aa = (p.terrain_origin.xyz - ro) * inv;
    let bb = (p.terrain_origin.xyz + p.terrain.xyz - ro) * inv;
    let a = min(aa, bb);
    let b = max(aa, bb);
    var end = min(limit, min(b.x, min(b.y, b.z)));
    var entry_y = a.y;
    let top = p.terrain_origin.w;
    if rd.y > 0.0 {
        end = min(end, (top - ro.y) * inv.y);
    } else if ro.y + rd.y * max(0.0, max(a.x, max(a.y, a.z))) > top {
        entry_y = max(entry_y, (top - ro.y) * inv.y);
    }
    let raw_entry = max(a.x, max(entry_y, a.z));
    var t = max(0.0, raw_entry);
    var normal = vec3(0.0, 1.0, 0.0);
    if raw_entry > 0.0 {
        if a.x >= entry_y && a.x >= a.z && rd.x != 0.0 {
            normal = vec3(-sign(rd.x), 0.0, 0.0);
        } else if entry_y >= a.z && rd.y != 0.0 {
            normal = vec3(0.0, -sign(rd.y), 0.0);
        } else if rd.z != 0.0 {
            normal = vec3(0.0, 0.0, -sign(rd.z));
        }
    }
    if end - t <= 1e-3 {
        return RcRayHit(limit, normal, 0u, canopy_trans, 0u);
    }
    var finished = false;
    for (var j = 0; j < max_steps; j++) {
        let rem = end - t;
        if rem <= 1e-3 {
            finished = true;
            break;
        }
        let pos = ro + rd * (t + min(0.01, 0.5 * rem));
        let q = vec3<i32>(floor(pos));
        let skip = brick_step(q);
        var low = skip.low;
        var high = skip.high;
        if !skip.empty {
            let packed = packed_material(q);
            let m = visible_material(q, packed.y);
            if m == 4u {
                canopy_trans = max(canopy_trans * 0.72, 0.22);
            } else if m > 0u && m != 15u {
                if j == 0 && raw_entry <= 0.0 {
                    normal = -rd;
                }
                return RcRayHit(t, normal, m, canopy_trans, 0u);
            }
            if packed.x == 0u && (u32(p.terrain.x) & 7u) == 0u {
                low.x = floor(low.x / 8.0) * 8.0;
                high.x = low.x + 8.0;
            }
        }
        let face = select(low, high, rd > vec3(0.0));
        let dist = select((face - pos) * inv, vec3(1e30), rd == vec3(0.0));
        let d = max(0.02, min(dist.x, min(dist.y, dist.z)));
        normal = vec3(0.0);
        if dist.x <= dist.y && dist.x <= dist.z {
            normal.x = -sign(rd.x);
        } else if dist.y <= dist.z {
            normal.y = -sign(rd.y);
        } else {
            normal.z = -sign(rd.z);
        }
        t += d + 0.01;
    }
    let exhausted = select(1u, 0u, finished || (end - t <= 1e-3));
    return RcRayHit(limit, normal, 0u, canopy_trans, exhausted);
}

fn rc_trace_distant_hier(ro: vec3<f32>, rd: vec3<f32>, limit: f32, max_steps: i32) -> RcRayHit {
    let miss = RcRayHit(limit, vec3(0.0, 1.0, 0.0), 0u, 1.0, 0u);
    if p.distant.w < 0.5 { return miss; }
    let cols = vec2<u32>(p.distant.xy);
    let cols_i = vec2<i32>(cols);
    if any(cols_i <= vec2(0)) { return miss; }
    let mip6 = rc_distant_mip6_layout(cols);
    if !mip6.valid { return miss; }
    let inv = 1.0 / select(vec3(1e-30), rd, rd != vec3(0.0));
    let a = min(-ro * inv, (p.distant_bounds.xyz - ro) * inv);
    let b = max(-ro * inv, (p.distant_bounds.xyz - ro) * inv);
    var t = max(0.0, max(a.x, max(a.y, a.z)));
    let end = min(limit, min(b.x, min(b.y, b.z)));
    if t >= end { return miss; }
    let edge = max(p.distant.z, 1.0);
    let step_xz = vec2<i32>(
        select(select(-1, 1, rd.x > 0.0), 0, rd.x == 0.0),
        select(select(-1, 1, rd.z > 0.0), 0, rd.z == 0.0),
    );
    let init_pos = ro + rd * (t + min(0.02, 0.5 * (end - t)));
    var q = clamp(vec2<i32>(floor(init_pos.xz / edge)), vec2(0), cols_i - vec2(1));
    var mip_level = 2u;
    var canopy_trans = 1.0;
    var finished = false;
    for (var j = 0; j < max_steps; j++) {
        let col_rem = end - t;
        if col_rem <= 1e-3 || any(q < vec2(0)) || any(q >= cols_i) {
            finished = true;
            break;
        }
        let col_lo = vec2<f32>(q) * edge;
        let col_hi = min(col_lo + vec2(edge), p.distant_bounds.xz);
        let probe_xz = clamp(
            ro.xz + rd.xz * (t + min(0.02, 0.5 * col_rem)),
            col_lo + vec2(0.005),
            max(col_lo + vec2(0.005), col_hi - vec2(0.005)),
        );
        let probe_pos = vec3(probe_xz.x, ro.y + rd.y * (t + min(0.02, 0.5 * col_rem)), probe_xz.y);
        if local_contains(probe_pos) {
            let face = select(p.terrain_origin.xyz, p.terrain_origin.xyz + p.terrain.xyz, rd > vec3(0.0));
            let exits = select((face - ro) * inv, vec3(1e30), rd == vec3(0.0));
            if exits.x <= exits.y && exits.x <= exits.z {
                t = max(t, exits.x);
                let nx = select(i32(floor((face.x - 0.01) / edge)), i32(floor((face.x + 0.01) / edge)), rd.x > 0.0);
                q.x = select(min(q.x - 1, nx), max(q.x + 1, nx), rd.x > 0.0);
                let cz = i32(floor((ro.z + rd.z * t) / edge));
                q.y = select(select(min(q.y, cz), max(q.y, cz), step_xz.y > 0), q.y, step_xz.y == 0);
            } else if exits.z <= exits.y {
                t = max(t, exits.z);
                let nz = select(i32(floor((face.z - 0.01) / edge)), i32(floor((face.z + 0.01) / edge)), rd.z > 0.0);
                q.y = select(min(q.y - 1, nz), max(q.y + 1, nz), rd.z > 0.0);
                let cx = i32(floor((ro.x + rd.x * t) / edge));
                q.x = select(select(min(q.x, cx), max(q.x, cx), step_xz.x > 0), q.x, step_xz.x == 0);
            } else {
                t = max(t, exits.y) + max(0.02, 0.01 / max(abs(rd.y), 1e-4));
                let cx = i32(floor((ro.x + rd.x * t) / edge));
                let cz = i32(floor((ro.z + rd.z * t) / edge));
                q.x = select(select(min(q.x, cx), max(q.x, cx), step_xz.x > 0), q.x, step_xz.x == 0);
                q.y = select(select(min(q.y, cz), max(q.y, cz), step_xz.y > 0), q.y, step_xz.y == 0);
            }
            mip_level = max(mip_level, 3u);
            continue;
        }
        var skipped = false;
        for (var d = 0u; d < 6u; d++) {
            let mw = rc_distant_mip6_word(mip6, mip_level, vec2<u32>(q));
            let sk = rc_distant_mip6_try_skip(ro, rd, inv, t, end, q, step_xz, edge, mip_level, cols_i, mw);
            if sk.kind == 1u {
                t = sk.t;
                q = sk.q;
                mip_level = min(mip_level + 1u, 5u);
                skipped = true;
                break;
            }
            if mip_level == 0u { break; }
            mip_level -= 1u;
        }
        if skipped { continue; }
        let enter_x = select(-1e30, (select(col_hi.x, col_lo.x, rd.x > 0.0) - ro.x) * inv.x, rd.x != 0.0);
        let enter_z = select(-1e30, (select(col_hi.y, col_lo.y, rd.z > 0.0) - ro.z) * inv.z, rd.z != 0.0);
        let far_x = select(1e30, (select(col_lo.x, col_hi.x, rd.x > 0.0) - ro.x) * inv.x, rd.x != 0.0);
        let far_z = select(1e30, (select(col_lo.y, col_hi.y, rd.z > 0.0) - ro.z) * inv.z, rd.z != 0.0);
        let column_end = min(far_x, far_z);
        var best_t = limit;
        var best_n = vec3(0.0, 1.0, 0.0);
        var best_m = 0u;
        for (var k = 0u; k < 4u; k++) {
            let word = distant_word(vec2<u32>(q), k);
            if word.x == 0u { break; }
            let y_lo = f32(word.x & 65535u);
            let y_hi = f32(word.x >> 16u);
            let cap = (word.y >> 4u) & 15u;
            if canopy_cell(vec2<u32>(col_lo + edge * 0.5), cap) { continue; }
            let ys = (vec2(y_lo, y_hi) - vec2(ro.y)) * inv.y;
            let begin = max(enter_x, max(enter_z, min(ys.x, ys.y)));
            let finish = min(column_end, max(ys.x, ys.y));
            let hit = max(t, begin);
            let seg_end = min(min(end, best_t), finish);
            if hit >= seg_end { continue; }
            let point = ro + rd * (hit + min(0.02, 0.5 * (seg_end - hit)));
            if local_contains(point) { continue; }
            let mat = span_material(word, clamp(point.y, y_lo, max(y_lo, y_hi - 0.01)));
            if mat == 4u {
                canopy_trans = max(canopy_trans * 0.72, 0.22);
                continue;
            }
            let ny = select(-sign(rd.y), 1.0, rd.y == 0.0);
            var n = vec3(0.0, ny, 0.0);
            if enter_x >= enter_z && enter_x >= min(ys.x, ys.y) && rd.x != 0.0 {
                n = vec3(-sign(rd.x), 0.0, 0.0);
            } else if enter_z >= min(ys.x, ys.y) && rd.z != 0.0 {
                n = vec3(0.0, 0.0, -sign(rd.z));
            }
            best_t = hit;
            best_n = n;
            best_m = mat;
        }
        if best_m > 0u {
            return RcRayHit(best_t, best_n, best_m, canopy_trans, 0u);
        }
        if far_x < far_z {
            q.x += step_xz.x;
            t = max(t, far_x);
        } else if far_z < far_x {
            q.y += step_xz.y;
            t = max(t, far_z);
        } else {
            q += step_xz;
            t = max(t, column_end);
        }
    }
    let exhausted = select(1u, 0u, finished || (end - t <= 1e-3) || any(q < vec2(0)) || any(q >= cols_i));
    return RcRayHit(limit, vec3(0.0, 1.0, 0.0), 0u, canopy_trans, exhausted);
}

fn rc_trace_world(ro: vec3<f32>, rd: vec3<f32>, limit: f32, local_steps: i32, dist_steps: i32) -> RcRayHit {
    let close = rc_trace_local(ro, rd, limit, local_steps);
    let close_hit = TerrainHit(close.t, close.normal, close.material);
    if !distant_can_precede(ro, rd, close_hit) {
        return close;
    }
    let far = rc_trace_distant_hier(ro, rd, close.t, dist_steps);
    if far.material > 0u {
        return RcRayHit(far.t, far.normal, far.material, min(close.canopy_trans, far.canopy_trans), 0u);
    }
    return RcRayHit(
        close.t,
        close.normal,
        close.material,
        min(close.canopy_trans, far.canopy_trans),
        max(close.exhausted, far.exhausted),
    );
}

fn rc_trace_sun_visible(ro: vec3<f32>, sun: vec3<f32>, limit: f32) -> f32 {
    let hit = rc_trace_world(ro, sun, limit, 48, 32);
    if hit.material > 0u || hit.exhausted != 0u {
        return 0.0;
    }
    return min(hit.canopy_trans, ridge_sun(ro, sun, limit));
}

fn rc_eval_sky_sh(n: vec3<f32>) -> vec3<f32> {
    if p.sky_sh[6].w > 0.5 {
        let v = vec4(n, 1.0);
        let q = vec4(n.x * n.y, n.y * n.z, n.z * n.z, n.z * n.x);
        let c1 = n.x * n.x - n.y * n.y;
        let r = dot(p.sky_sh[0], v) + dot(p.sky_sh[3], q) + p.sky_sh[6].x * c1;
        let g = dot(p.sky_sh[1], v) + dot(p.sky_sh[4], q) + p.sky_sh[6].y * c1;
        let b = dot(p.sky_sh[2], v) + dot(p.sky_sh[5], q) + p.sky_sh[6].z * c1;
        return max(vec3(r, g, b), vec3(0.0));
    }
    let hemi = 0.5 + 0.5 * n.y;
    let sky_c = select(vec3(0.26, 0.34, 0.44), p.sky.rgb, p.world_quality.z > 0.5);
    let gnd_c = vec3(0.14, 0.11, 0.075);
    return mix(gnd_c, sky_c, hemi);
}

fn rc_material_albedo(m: u32) -> vec3<f32> {
    if m == 2u { return vec3(0.36, 0.35, 0.31); }
    if m == 3u { return vec3(0.18, 0.20, 0.22); }
    if m == 4u { return vec3(0.11, 0.21, 0.075); }
    if m == 5u { return vec3(0.15, 0.10, 0.06); }
    if m == 6u { return vec3(0.32, 0.29, 0.25); }
    if m == 7u { return vec3(0.17, 0.26, 0.11); }
    if m == 8u { return vec3(0.40, 0.30, 0.16); }
    if m == 9u || m == 10u { return vec3(0.14, 0.14, 0.15); }
    if m == 11u { return vec3(0.14, 0.24, 0.20); }
    if m == 12u { return vec3(0.28, 0.26, 0.22); }
    if m == 13u { return vec3(0.16, 0.12, 0.10); }
    if m == 14u { return vec3(0.32, 0.15, 0.06); }
    return vec3(0.26, 0.18, 0.10);
}

fn rc_material_emissive(m: u32) -> vec3<f32> {
    if m == 13u { return vec3(1.65, 0.40, 0.06); }
    return vec3(0.0);
}

fn rc_eval_combat_lights(hit_pos: vec3<f32>, hit_normal: vec3<f32>) -> vec3<f32> {
    let count = min(combat_lights.header.x, 64u);
    var irrad = vec3(0.0);
    for (var i = 0u; i < count; i++) {
        let l = combat_lights.lights[i];
        let radius = l.pos_radius.w;
        if radius <= 0.5 { continue; }
        let delta = l.pos_radius.xyz - hit_pos;
        let dsq = dot(delta, delta);
        let rsq = radius * radius;
        if dsq >= rsq { continue; }
        let dist = sqrt(max(dsq, 1e-4));
        let dir = delta / dist;
        let nl = 0.15 + 0.85 * saturate(dot(hit_normal, dir));
        let win = 1.0 - smoothstep(radius * 0.65, radius, dist);
        let flux = l.color_flags.rgb * (win / (60.0 + dsq));
        irrad += flux * nl;
    }
    return min(irrad, vec3(18.0));
}

fn rc_probe_hash(q: vec3<i32>, frame: u32) -> vec2<f32> {
    var h0 = (u32(q.x) * 73856093u) ^ (u32(q.y) * 19349663u) ^ (u32(q.z) * 83492791u) ^ (frame * 2654435761u);
    h0 = (h0 ^ (h0 >> 13u)) * 1274126177u;
    var h1 = h0 ^ (frame * 2246822519u + 3266489917u);
    h1 = (h1 ^ (h1 >> 15u)) * 668265263u;
    return vec2<f32>(f32(h0 & 65535u), f32(h1 & 65535u)) * (1.0 / 65536.0);
}

fn rc_fibonacci_dir(idx: u32, jitter: vec2<f32>) -> vec3<f32> {
    // 8 stratified Fibonacci sphere directions rotated cleanly per probe + frame.
    let u = (f32(idx) + jitter.x) * 0.125;
    let y = clamp(1.0 - 2.0 * u, -0.995, 0.995);
    let r = sqrt(max(1.0 - y * y, 0.0));
    let phi = 6.2831853 * fract(f32(idx) * 0.6180339887 + jitter.y);
    return vec3(r * cos(phi), y, r * sin(phi));
}

fn rc_is_solid_voxel(pos: vec3<f32>) -> bool {
    let q = vec3<i32>(floor(pos));
    let m = raw_material(q);
    return m > 0u && m != 4u && m != 15u;
}

fn rc_find_air_origin(center: vec3<f32>, spacing: f32) -> vec4<f32> {
    if !rc_is_solid_voxel(center) {
        return vec4(center, 1.0);
    }
    // Search upward past the half-cell boundary (`0.50 * spacing`) up to `0.85 * spacing`
    // so the subsurface probe sheet directly below flat `ground_level = 16 / 80` and
    // sloping hillsides resolves cleanly onto the first air voxel above the surface
    // instead of storing pitch-black `(0,0,0,0)` that darkens flat ground by ~22%.
    var up_fracs = array<f32, 5>(0.25, 0.45, 0.55, 0.70, 0.85);
    var lo_off = 0.0;
    for (var i = 0u; i < 5u; i++) {
        let hi_off = spacing * up_fracs[i];
        let cand = vec3(center.x, center.y + hi_off, center.z);
        if !rc_is_solid_voxel(cand) {
            var lo = lo_off;
            var hi = hi_off;
            for (var b = 0u; b < 4u; b++) {
                let mid = 0.5 * (lo + hi);
                if rc_is_solid_voxel(vec3(center.x, center.y + mid, center.z)) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let air_y = floor(center.y + hi) + 0.5;
            return vec4(center.x, air_y, center.z, 1.0);
        }
        lo_off = hi_off;
    }
    let nudge = spacing * 0.45;
    let wide = spacing * 0.65;
    var offsets = array<vec3<f32>, 9>(
        vec3(nudge, 0.0, 0.0),
        vec3(-nudge, 0.0, 0.0),
        vec3(0.0, 0.0, nudge),
        vec3(0.0, 0.0, -nudge),
        vec3(0.0, -nudge, 0.0),
        vec3(wide, 0.0, 0.0),
        vec3(-wide, 0.0, 0.0),
        vec3(0.0, 0.0, wide),
        vec3(0.0, 0.0, -wide),
    );
    for (var i = 0u; i < 9u; i++) {
        let cand = center + offsets[i];
        if !rc_is_solid_voxel(cand) {
            return vec4(cand, 1.0);
        }
    }
    return vec4(center, 0.0);
}

fn rc_horizon_bounce(rd: vec3<f32>, sun: vec3<f32>, pos: vec3<f32>) -> vec3<f32> {
    if rd.y >= 0.05 {
        return vec3(0.0);
    }
    let horizon_w = 1.0 - smoothstep(-0.20, 0.05, rd.y);
    let sun_lit = surface_sun(scene_sky, pos, sun) * max(sun.y, 0.05);
    let sky_lit = surface_irradiance(scene_sky, vec3(0.0, 1.0, 0.0), rc_eval_sky_sh(vec3(0.0, 1.0, 0.0)));
    let horizon_albedo = vec3(0.24, 0.21, 0.16);
    return horizon_albedo * (sun_lit + sky_lit) * (0.45 * horizon_w);
}

fn rc_is_newly_scrolled(world_cell: vec3<i32>, prev_origin: vec4<i32>, dims: vec3<i32>) -> bool {
    if prev_origin.w != 0 {
        return true;
    }
    return any(world_cell < prev_origin.xyz) || any(world_cell >= prev_origin.xyz + dims);
}

fn rc_write_probe_faces(
    is_l1: bool,
    tx: i32,
    ty: i32,
    tz: i32,
    ny: i32,
    faces: array<vec4<f32>, 6>,
) {
    for (var f = 0; f < 6; f++) {
        let coord = vec3<i32>(tx, f * ny + ty, tz);
        if is_l1 {
            textureStore(radiance_l1_out, coord, faces[f]);
        } else {
            textureStore(radiance_l0_out, coord, faces[f]);
        }
    }
}

fn rc_load_prev_face(is_l1: bool, tx: i32, ty: i32, tz: i32, ny: i32, f: i32) -> vec4<f32> {
    let coord = vec3<i32>(tx, f * ny + ty, tz);
    if is_l1 {
        return textureLoad(radiance_l1_prev, coord, 0);
    }
    return textureLoad(radiance_l0_prev, coord, 0);
}

fn rc_probe_ceiling_y(ro: vec3<f32>, max_dist: f32) -> f32 {
    var ceil_y = -1e30;
    let box_lo = ro.xz - vec2(max_dist);
    let box_hi = ro.xz + vec2(max_dist);
    let loc_lo = p.terrain_origin.xz;
    let loc_hi = loc_lo + p.terrain.xz;
    if p.terrain.x > 0.0 && all(box_hi >= loc_lo) && all(box_lo <= loc_hi) {
        ceil_y = max(ceil_y, min(p.terrain_origin.w, p.terrain_origin.y + p.terrain.y));
    }
    if p.distant.w >= 0.5 && all(box_hi >= vec2(0.0)) && all(box_lo <= p.distant_bounds.xz) {
        let cols = vec2<u32>(max(p.distant.xy, vec2(0.0)));
        let mip6 = rc_distant_mip6_layout(cols);
        if mip6.valid {
            let edge = max(p.distant.z, 1.0);
            let max_col = vec2<i32>(cols) - vec2(1);
            let q_lo = clamp(vec2<i32>(floor(box_lo / edge)), vec2(0), max_col);
            let q_hi = clamp(vec2<i32>(floor(box_hi / edge)), vec2(0), max_col);
            let qt_lo = vec2<u32>(q_lo) >> vec2(6u);
            let qt_hi = vec2<u32>(q_hi) >> vec2(6u);
            let span = (qt_hi - qt_lo) + vec2(1u);
            if span.x * span.y <= 16u {
                var max_mip_y = 0u;
                for (var tz = qt_lo.y; tz <= qt_hi.y; tz++) {
                    for (var tx = qt_lo.x; tx <= qt_hi.x; tx++) {
                        let w = distant_mip[mip6.o5 + tx + mip6.d5.x * tz];
                        max_mip_y = max(max_mip_y, w >> 16u);
                    }
                }
                ceil_y = max(ceil_y, f32(max_mip_y));
            } else {
                ceil_y = max(ceil_y, p.distant_bounds.y);
            }
        } else {
            ceil_y = max(ceil_y, p.distant_bounds.y);
        }
    }
    return ceil_y + 0.25;
}

fn rc_update_probe(
    is_l1: bool,
    local_cell: vec3<i32>,
    origin_cell: vec3<i32>,
    prev_origin: vec4<i32>,
    dims: vec3<i32>,
    spacing: f32,
    force_reset: bool,
    combat_boost: bool,
) {
    let world_cell = origin_cell + local_cell;
    let tx = i32(u32(world_cell.x) & 63u);
    let ty = local_cell.y;
    let tz = i32(u32(world_cell.z) & 63u);
    let ny = dims.y;

    let probe_center = (vec3<f32>(world_cell) + vec3(0.5)) * spacing;
    let air = rc_find_air_origin(probe_center, spacing);
    let reset = force_reset || rc_is_newly_scrolled(world_cell, prev_origin, dims);

    if air.w < 0.5 {
        // Deeply buried subterranean cell: skip ray trace cleanly with zero light leak.
        var dark: array<vec4<f32>, 6>;
        for (var f = 0; f < 6; f++) {
            dark[f] = vec4(0.0, 0.0, 0.0, 0.0);
        }
        rc_write_probe_faces(is_l1, tx, ty, tz, ny, dark);
        return;
    }

    let ro = air.xyz;
    let sun = safe_direction(p.sun.xyz);
    let max_dist = select(180.0, 460.0, is_l1);
    let local_steps = select(44, 32, is_l1);
    let dist_steps = select(28, 36, is_l1);
    let max_albedo = clamp(rc.hysteresis.w, 0.20, 0.84);
    let jitter = rc_probe_hash(world_cell, rc.frame_flags.y);

    var acc_rad: array<vec3<f32>, 6>;
    var acc_sky: array<f32, 6>;
    var acc_w: array<f32, 6>;
    for (var f = 0; f < 6; f++) {
        acc_rad[f] = vec3(0.0);
        acc_sky[f] = 0.0;
        acc_w[f] = 0.0;
    }

    let probe_ceil_y = rc_probe_ceiling_y(ro, max_dist);

    // 8 stratified Fibonacci rays covering the full 4*pi sphere.
    for (var r = 0u; r < 8u; r++) {
        let rd = rc_fibonacci_dir(r, jitter);
        var hit = RcRayHit(max_dist, vec3(0.0, 1.0, 0.0), 0u, 1.0, 0u);
        if min(ro.y, ro.y + rd.y * max_dist) <= probe_ceil_y {
            hit = rc_trace_world(ro, rd, max_dist, local_steps, dist_steps);
        }
        var ray_rad = vec3(0.0);
        var ray_sky = 0.0;

        if hit.material > 0u {
            let hit_pos = ro + rd * hit.t;
            let hit_n = select(
                safe_direction(hit.normal),
                vec3(0.0, 1.0, 0.0),
                dot(hit.normal, hit.normal) < 1e-8,
            );
            let albedo = min(rc_material_albedo(hit.material), vec3(max_albedo));
            let emissive = rc_material_emissive(hit.material);

            // 1. Direct sun + cloud shadow at hit point.
            let nl = max(0.0, dot(hit_n, sun));
            var direct_sun = vec3(0.0);
            if nl > 0.01 {
                let sun_vis = rc_trace_sun_visible(hit_pos + hit_n * 0.45, sun, 180.0);
                if sun_vis > 0.01 {
                    var cloud_vis = 1.0;
                    if projected_light() {
                        cloud_vis = projected_sun(scene_sky, hit_pos);
                    }
                    direct_sun = surface_sun(scene_sky, hit_pos, sun) * (nl * sun_vis * cloud_vis);
                }
            }

            // 2. Dynamic 64-slot CombatLight injection at hit point (explosions, fire, plasma, shields).
            let combat_irrad = rc_eval_combat_lights(hit_pos, hit_n);

            // 3. True multi-bounce feedback from previous frame's 2-cascade radiance cache
            //    (strictly energy-conserving: albedo <= 0.84 < 0.85 so feedback never diverges).
            let prev_gi = sample_radiance_cache_2cascade(
                radiance_l0_prev,
                radiance_l1_prev,
                radiance_sampler,
                rc,
                hit_pos,
                hit_n,
                select(3.5, 8.0, is_l1),
            );
            let sky_at_hit = surface_irradiance(scene_sky, hit_n, rc_eval_sky_sh(hit_n));
            // Continue to open sky at the outer edge, as we already do
            // beyond both volumes. Do not feed a hard L1 border back into L0.
            let prev_indirect = mix(sky_at_hit, sky_at_hit * prev_gi.sky_vis + prev_gi.bounce, prev_gi.coverage);
            let multi_bounce = albedo * prev_indirect;

            ray_rad = albedo * (direct_sun + combat_irrad) + multi_bounce + emissive;
            if hit.canopy_trans < 0.99 {
                ray_rad += vec3(0.05, 0.11, 0.035) * p.sun.w * (1.0 - hit.canopy_trans);
            }
            ray_sky = 0.0;
        } else {
            // Sky & horizon miss integration: gate below-horizon misses so downward rays
            // exceeding max_dist/max_steps never leak upper-sky light beneath overhangs.
            let horizon_gate = smoothstep(-0.04, 0.06, rd.y);
            ray_sky = hit.canopy_trans * horizon_gate;
            ray_rad = rc_horizon_bounce(rd, sun, ro);
            if hit.canopy_trans < 0.99 {
                ray_rad += vec3(0.06, 0.14, 0.045) * p.sun.w * (1.0 - hit.canopy_trans);
            }
        }

        ray_rad = min(max(ray_rad, vec3(0.0)), vec3(24.0));

        // Project onto Valve's 6 cardinal Ambient Cube faces (+X, -X, +Y, -Y, +Z, -Z).
        let wx_p = max(rd.x, 0.0);
        let wx_n = max(-rd.x, 0.0);
        let wy_p = max(rd.y, 0.0);
        let wy_n = max(-rd.y, 0.0);
        let wz_p = max(rd.z, 0.0);
        let wz_n = max(-rd.z, 0.0);

        acc_rad[0] += ray_rad * wx_p; acc_sky[0] += ray_sky * wx_p; acc_w[0] += wx_p;
        acc_rad[1] += ray_rad * wx_n; acc_sky[1] += ray_sky * wx_n; acc_w[1] += wx_n;
        acc_rad[2] += ray_rad * wy_p; acc_sky[2] += ray_sky * wy_p; acc_w[2] += wy_p;
        acc_rad[3] += ray_rad * wy_n; acc_sky[3] += ray_sky * wy_n; acc_w[3] += wy_n;
        acc_rad[4] += ray_rad * wz_p; acc_sky[4] += ray_sky * wz_p; acc_w[4] += wz_p;
        acc_rad[5] += ray_rad * wz_n; acc_sky[5] += ray_sky * wz_n; acc_w[5] += wz_n;
    }

    let base_alpha = select(rc.hysteresis.x, rc.hysteresis.y, is_l1);
    let boost_alpha = rc.hysteresis.z;
    var out_faces: array<vec4<f32>, 6>;
    for (var f = 0; f < 6; f++) {
        let prev = rc_load_prev_face(is_l1, tx, ty, tz, ny, f);
        if acc_w[f] <= 1e-4 {
            out_faces[f] = select(prev, vec4(0.0, 0.0, 0.0, 0.85), reset);
            continue;
        }
        let inv_w = 1.0 / acc_w[f];
        let curr = vec4(acc_rad[f] * inv_w, clamp(acc_sky[f] * inv_w, 0.0, 1.0));
        if reset {
            out_faces[f] = curr;
        } else {
            let prev_lum = dot(prev.rgb, vec3(0.2126, 0.7152, 0.0722));
            let curr_lum = dot(curr.rgb, vec3(0.2126, 0.7152, 0.0722));
            // Drive responsiveness from explicit dynamic events (`combat_boost`) or a high
            // asymmetric flash-onset threshold so 8-ray static MC variance never trips boost_alpha.
            let flash_onset = curr_lum > prev_lum * 2.5 + 0.6;
            let alpha = select(base_alpha, max(base_alpha, boost_alpha), combat_boost || flash_onset);
            out_faces[f] = mix(prev, curr, alpha);
        }
    }
    rc_write_probe_faces(is_l1, tx, ty, tz, ny, out_faces);
}

@compute @workgroup_size(4, 4, 4)
fn invalidate_l0(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = vec3<i32>(rc.l0_dims_inv.xyz);
    let local_cell = vec3<i32>(gid);
    if any(local_cell >= dims) { return; }
    let world_cell = rc.l0_origin_cell.xyz + local_cell;
    if !rc_is_newly_scrolled(world_cell, rc.l0_prev_origin, dims) { return; }
    let tx = i32(u32(world_cell.x) & 63u);
    let ty = local_cell.y;
    let tz = i32(u32(world_cell.z) & 63u);
    let seed = vec4(0.0, 0.0, 0.0, 0.85);
    var faces: array<vec4<f32>, 6>;
    for (var f = 0; f < 6; f++) {
        faces[f] = seed;
    }
    rc_write_probe_faces(false, tx, ty, tz, dims.y, faces);
}

@compute @workgroup_size(4, 4, 4)
fn invalidate_l1(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = vec3<i32>(rc.l1_dims_inv.xyz);
    let local_cell = vec3<i32>(gid);
    if any(local_cell >= dims) { return; }
    let world_cell = rc.l1_origin_cell.xyz + local_cell;
    if !rc_is_newly_scrolled(world_cell, rc.l1_prev_origin, dims) { return; }
    let tx = i32(u32(world_cell.x) & 63u);
    let ty = local_cell.y;
    let tz = i32(u32(world_cell.z) & 63u);
    let seed = vec4(0.0, 0.0, 0.0, 0.85);
    var faces: array<vec4<f32>, 6>;
    for (var f = 0; f < 6; f++) {
        faces[f] = seed;
    }
    rc_write_probe_faces(true, tx, ty, tz, dims.y, faces);
}

@compute @workgroup_size(4, 4, 4)
fn update_l0(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let brick_count = u32(max(rc.l0_origin_cell.w, 0));
    if wg_id.x >= brick_count || wg_id.x >= arrayLength(&active_bricks) {
        return;
    }
    let packed = active_bricks[wg_id.x];
    let bx = i32(packed & 255u);
    let by = i32((packed >> 8u) & 255u);
    let bz = i32((packed >> 16u) & 255u);
    let flags = packed >> 24u;
    let local_cell = vec3<i32>(bx * 4 + i32(lid.x), by * 4 + i32(lid.y), bz * 4 + i32(lid.z));
    let dims = vec3<i32>(rc.l0_dims_inv.xyz);
    if any(local_cell >= dims) {
        return;
    }
    let force_reset = (flags & 1u) != 0u;
    let combat_boost = (flags & 2u) != 0u;
    rc_update_probe(
        false,
        local_cell,
        rc.l0_origin_cell.xyz,
        rc.l0_prev_origin,
        dims,
        rc.l0_origin_spacing.w,
        force_reset,
        combat_boost,
    );
}

@compute @workgroup_size(8, 4, 2)
fn update_l1(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = vec3<i32>(rc.l1_dims_inv.xyz);
    let slice_phase = u32(rc.l1_origin_cell.w) & 7u;
    let lz = i32(gid.z * 8u + slice_phase);
    let local_cell = vec3<i32>(i32(gid.x), i32(gid.y), lz);
    if any(local_cell >= dims) {
        return;
    }
    let world_cell = rc.l1_origin_cell.xyz + local_cell;
    let force_reset = rc.l1_slice_prev_origin.w != 0
        || rc_is_newly_scrolled(world_cell, rc.l1_prev_origin, dims);
    let combat_boost = combat_lights.header.y != 0u;
    rc_update_probe(
        true,
        local_cell,
        rc.l1_origin_cell.xyz,
        rc.l1_slice_prev_origin,
        dims,
        rc.l1_origin_spacing.w,
        force_reset,
        combat_boost,
    );
}
