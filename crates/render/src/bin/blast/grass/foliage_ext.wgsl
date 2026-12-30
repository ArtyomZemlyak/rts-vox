// Wave A1: Living blast-reactive foliage PBR MaterialExtension (`FoliageExt`).
// Serves forward vertex + fragment AND prepass/shadow vertex + fragment from one
// shared displacement and fade core so DepthPrepass, NormalPrepass, MotionVectorPrepass,
// CSM shadows, and main forward shading stay pixel-locked with zero prepass halos.
// Zero signed modulo operators and zero unsafe unit-vector divides.

#ifdef PREPASS_PIPELINE
#import bevy_pbr::{
    prepass_bindings,
    prepass_io::{Vertex, VertexOutput},
    pbr_bindings,
    pbr_types,
    pbr_functions,
    pbr_prepass_functions,
    mesh_bindings::mesh,
    mesh_functions,
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
}
#ifdef PREPASS_FRAGMENT
#import bevy_pbr::prepass_io::FragmentOutput
#endif
#ifdef DEFERRED_PREPASS
#import bevy_pbr::rgb9e5
#endif
#ifdef BINDLESS
#import bevy_render::bindless::{bindless_samplers_filtering, bindless_textures_2d}
#import bevy_pbr::pbr_bindings::material_indices
#endif
#else
#import bevy_pbr::{
    forward_io::{Vertex, VertexOutput, FragmentOutput},
    mesh_functions,
    mesh_view_bindings as view_bindings,
    pbr_fragment::pbr_input_with_base_color_bias,
    pbr_functions::{alpha_discard, apply_pbr_lighting_with_canopy, main_pass_post_lighting_processing},
    view_transformations::position_world_to_clip,
}
#endif

struct FoliageEnv {
    // xy = prevailing wind XZ unit dir, z = wind speed, w = sim_time seconds.
    wind: vec4<f32>,
    // rgb = biome chlorophyll SSS tint (linear, clamped <= 1), a = SSS strength (<= 0.35).
    sss_tint: vec4<f32>,
    // xy = near-ring center XZ (dm), z = fade inner radius (dm), w = fade outer radius (dm, <= 0 disables).
    ring_fade: vec4<f32>,
    // x = sway amplitude scale, y = flutter freq scale, z = atlas row count (1 or 2), w = conservative pivot height (dm).
    canopy: vec4<f32>,
    // Mirrored from GasParams::pressure: xyz = world pos (dm), w > 0 blast radius, w < 0 hover cushion.
    pressure: array<vec4<f32>, 8>,
    // Mirrored from GasParams::pressure_age (8 ages in seconds packed across two vec4s).
    pressure_age: array<vec4<f32>, 2>,
    // Previous-frame wind (xy = dir, z = wind speed, w = prev_sim_time) for MOTION_VECTOR_PREPASS.
    prev_wind: vec4<f32>,
    // Previous-frame GasParams::pressure slots for MOTION_VECTOR_PREPASS.
    prev_pressure: array<vec4<f32>, 8>,
    // Previous-frame GasParams::pressure_age slots for MOTION_VECTOR_PREPASS.
    prev_pressure_age: array<vec4<f32>, 2>,
    // Detail bias magnitude, UV area of a card and two pixel-area thresholds.
    spray: vec4<f32>,
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var<uniform> foliage: FoliageEnv;
// Compact 48 KiB spatial stamp table (<= 64 KiB Main-World ShaderBuffer):
//   [0]:          header (origin_x, origin_z, inv_cell, active_stamp_count)
//   [1..513):     32x32 spatial cells packed 2 per vec4 (start_even, count_even, start_odd, count_odd)
//   [513..1025):  2048 stamp index refs packed 4 per vec4
//   [1025..3073): up to 1024 stamps, 2 vec4s each:
//                 a = (pos.x, pos.y, pos.z, extent)
//                 b = (dir.x, dir.y, secondary, encoded_kind_strength)
//                 encoded_kind_strength: [0,1) Tread, [1,2) Hover, [2,3) Blast.
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var<storage, read> foliage_stamps: array<vec4<f32>>;

const STAMP_GRID_BASE: u32 = 1u;
const STAMP_REFS_BASE: u32 = 513u;
const STAMP_DATA_BASE: u32 = 1025u;
const MAX_BEND_RAD: f32 = 1.134464; // 65 degrees

fn foliage_unit2(v: vec2<f32>, fallback: vec2<f32>) -> vec2<f32> {
    let len2 = dot(v, v);
    return select(fallback, v * inverseSqrt(max(len2, 1e-10)), len2 > 1e-10);
}

fn foliage_unit3(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len2 = dot(v, v);
    return select(fallback, v * inverseSqrt(max(len2, 1e-10)), len2 > 1e-10);
}

fn foliage_ign(frag_xy: vec2<f32>) -> f32 {
    let f = 52.9829189 * fract(dot(frag_xy, vec2<f32>(0.06711056, 0.00583715)));
    return fract(f);
}

// The two 4 x 2 cutout atlases lose the fine openings between stems
// under steep views. Only sharpen sprays with enough projected area.
// Approaching a grazing angle or a distant view restores normal mip
// selection before individual blades can flicker. The main and depth
// passes must evaluate the same bias before any fragment is discarded.
fn spray_detail(in: VertexOutput) -> f32 {
#ifdef VERTEX_UVS_A
    if foliage.spray.x <= 0.0 { return 0.0; }
    let x = dpdx(in.uv);
    let y = dpdy(in.uv);
    let uv_area = abs(x.x * y.y - x.y * y.x);
    let pixels = foliage.spray.y / max(uv_area, 1e-8);
    return foliage.spray.x * smoothstep(foliage.spray.z, foliage.spray.w, pixels);
#else
    return 0.0;
#endif
}

fn foliage_height_weight(uv: vec2<f32>) -> f32 {
    let rows = foliage.canopy.z;
    var local_v = clamp(uv.y, 0.0, 1.0);
    if rows > 1.5 {
        let scaled = clamp(uv.y, 0.0, 0.9999) * rows;
        local_v = scaled - floor(scaled);
    }
    let raw_h = clamp(1.0 - local_v, 0.0, 1.0);
    // Pine atlas tiles carry root pivots in [0.90, 1.0]; lock roots strictly at h = 0.
    let deadzone = select(0.02, 0.11, foliage.canopy.w > 10.0);
    return smoothstep(deadzone, 0.98, raw_h);
}

fn pressure_age_at(slot: u32, use_prev: bool) -> f32 {
    let v = select(
        foliage.pressure_age[slot >> 2u],
        foliage.prev_pressure_age[slot >> 2u],
        use_prev,
    );
    let lane = slot & 3u;
    if lane == 0u {
        return v.x;
    } else if lane == 1u {
        return v.y;
    } else if lane == 2u {
        return v.z;
    }
    return v.w;
}

struct StampSample {
    crush: f32,
    splay_dir: vec2<f32>,
    blast_defol: f32,
    scorch: f32,
    blast_lean: vec2<f32>,
}

fn sample_foliage_stamps(wp: vec3<f32>) -> StampSample {
    var out = StampSample(0.0, vec2<f32>(0.0), 0.0, 0.0, vec2<f32>(0.0));
    let buf_len = arrayLength(&foliage_stamps);
    if buf_len <= STAMP_DATA_BASE {
        return out;
    }
    let header = foliage_stamps[0u];
    if header.w < 0.5 || header.z <= 0.0 {
        return out;
    }
    let cell_f = floor((wp.xz - header.xy) * header.z);
    if cell_f.x < 0.0 || cell_f.y < 0.0 || cell_f.x >= 32.0 || cell_f.y >= 32.0 {
        return out;
    }
    let cx = u32(cell_f.x);
    let cz = u32(cell_f.y);
    let cell_idx = cz * 32u + cx;
    let pair = foliage_stamps[STAMP_GRID_BASE + (cell_idx >> 1u)];
    let is_odd = (cell_idx & 1u) != 0u;
    let ref_start = u32(max(select(pair.x, pair.z, is_odd), 0.0));
    let ref_count = min(u32(max(select(pair.y, pair.w, is_odd), 0.0)), 8u);
    if ref_count == 0u {
        return out;
    }

    let max_stamps = u32(header.w);
    for (var k: u32 = 0u; k < 8u; k = k + 1u) {
        if k >= ref_count {
            break;
        }
        let ref_k = ref_start + k;
        let ref_word = STAMP_REFS_BASE + (ref_k >> 2u);
        if ref_word >= STAMP_DATA_BASE {
            break;
        }
        let rv = foliage_stamps[ref_word];
        let lane = ref_k & 3u;
        var s_idx_f = rv.x;
        if lane == 1u {
            s_idx_f = rv.y;
        } else if lane == 2u {
            s_idx_f = rv.z;
        } else if lane == 3u {
            s_idx_f = rv.w;
        }
        let s_idx = u32(max(s_idx_f, 0.0));
        if s_idx >= max_stamps {
            continue;
        }
        let base = STAMP_DATA_BASE + s_idx * 2u;
        if base + 1u >= buf_len {
            continue;
        }
        let sa = foliage_stamps[base];
        let sb = foliage_stamps[base + 1u];
        let extent = max(sa.w, 0.5);
        let secondary = max(sb.z, 0.5);
        let encoded = sb.w;
        let dy = abs(wp.y - sa.y);

        if encoded >= 2.0 {
            // Blast crater scorch, radial outward lean, and blast defoliation.
            let strength = clamp(encoded - 2.0, 0.0, 1.0);
            if dy > max(extent * 0.95, 36.0) {
                continue;
            }
            let d = wp.xz - sa.xz;
            let r2 = dot(d, d);
            let outer = extent * 1.35;
            if r2 > outer * outer {
                continue;
            }
            let r = sqrt(max(r2, 1e-6));
            let rad = foliage_unit2(d, vec2<f32>(1.0, 0.0));
            let defol_w = strength * (1.0 - smoothstep(secondary * 0.45, extent * 0.98, r));
            let scorch_w = strength * (1.0 - smoothstep(secondary * 0.30, outer, r));
            out.blast_defol = max(out.blast_defol, defol_w);
            out.scorch = max(out.scorch, scorch_w);
            out.blast_lean += rad * (scorch_w * 0.65);
        } else if encoded >= 1.0 {
            // Hover ground-effect residual press and dust smudge.
            let strength = clamp(encoded - 1.0, 0.0, 1.0);
            if dy > select(14.0, 48.0, foliage.canopy.w > 10.0) {
                continue;
            }
            let d = wp.xz - sa.xz;
            let r2 = dot(d, d);
            if r2 > extent * extent {
                continue;
            }
            let r = sqrt(max(r2, 1e-6));
            let rad = foliage_unit2(d, vec2<f32>(1.0, 0.0));
            let w = strength * (1.0 - smoothstep(extent * 0.35, extent, r));
            out.crush = max(out.crush, w * 0.48);
            out.splay_dir += rad * (w * 0.60);
            out.scorch = max(out.scorch, w * 0.14);
        } else if encoded > 0.005 {
            // Tracked vehicle rut: flatten blades and splay outward from track centerline.
            let strength = clamp(encoded, 0.0, 1.0);
            if dy > select(12.0, 48.0, foliage.canopy.w > 10.0) {
                continue;
            }
            let d = wp.xz - sa.xz;
            let dir = foliage_unit2(sb.xy, vec2<f32>(1.0, 0.0));
            let perp = vec2<f32>(-dir.y, dir.x);
            let along = dot(d, dir);
            let across = dot(d, perp);
            if abs(along) > extent + 1.2 || abs(across) > secondary * 1.35 {
                continue;
            }
            let w_long = 1.0 - smoothstep(extent * 0.72, extent + 1.1, abs(along));
            let w_lat = 1.0 - smoothstep(secondary * 0.68, secondary * 1.28, abs(across));
            let w = strength * w_long * w_lat;
            if w > 0.001 {
                out.crush = max(out.crush, w);
                let side_sign = select(-1.0, 1.0, across >= 0.0);
                out.splay_dir += (perp * side_sign * 0.85 + dir * 0.35) * w;
            }
        }
    }
    return out;
}

struct FoliageDisp {
    offset: vec3<f32>,
    normal_tilt: vec3<f32>,
}

fn compute_foliage_displacement(
    wp: vec3<f32>,
    h: f32,
    vert_above_ground: f32,
    use_prev: bool,
) -> FoliageDisp {
    if h <= 0.0005 || vert_above_ground <= 0.0005 {
        return FoliageDisp(vec3<f32>(0.0), vec3<f32>(0.0));
    }

    let wind_v = select(foliage.wind, foliage.prev_wind, use_prev);
    let sim_t = wind_v.w;
    let wind_dir = foliage_unit2(wind_v.xy, vec2<f32>(0.832, 0.555));
    let wind_perp = vec2<f32>(-wind_dir.y, wind_dir.x);
    let wind_speed = max(wind_v.z, 0.0);
    let sway_scale = foliage.canopy.x;
    let freq_scale = max(foliage.canopy.y, 0.2);

    // 1. Multi-frequency traveling wind gusts + fine high-frequency flutter.
    let gust_coord = dot(wp.xz, wind_dir) * 0.032 - sim_t * (1.75 + wind_speed * 0.85);
    let cross_coord = dot(wp.xz, wind_perp) * 0.021 + sim_t * 0.42;
    let gust = 0.55 + 0.45 * sin(gust_coord + 0.65 * sin(cross_coord));
    let sway = sin(dot(wp.xz, wind_dir) * 0.135 - sim_t * 2.95 + sin(wp.x * 0.047) * 1.25);
    let flutter_phase = (wp.x * 0.41 + wp.z * 0.37) + sim_t * (6.4 * freq_scale);
    let flutter = sin(flutter_phase) * 0.34 + cos(flutter_phase * 1.618) * 0.18;

    let wind_rad = wind_speed * sway_scale * (0.24 * gust + 0.12 * sway);
    var bend_vec = wind_dir * wind_rad + wind_perp * (wind_speed * sway_scale * 0.095 * flutter);

    // 2. Live blast shockwaves (pressure[i].w > 0) + Hover downwash cushions (pressure[i].w < 0).
    let shock_gain = mix(0.45, 1.0, clamp(sway_scale, 0.0, 1.0));
    for (var i: u32 = 0u; i < 8u; i = i + 1u) {
        let p = select(foliage.pressure[i], foliage.prev_pressure[i], use_prev);
        if abs(p.w) < 1e-4 {
            continue;
        }
        let delta = wp - p.xyz;
        if p.w > 0.0 {
            // Expanding Kind::Blast shockwave with radial bend up to 65 deg + damped elastic rebound.
            let r0 = p.w;
            let age = max(pressure_age_at(i, use_prev), 0.0);
            let max_reach = max(r0 * 4.5, 45.0);
            let r2 = dot(delta.xz, delta.xz);
            if age > 4.8 || abs(delta.y) > max(r0 * 1.45, 34.0) || r2 > max_reach * max_reach {
                continue;
            }
            let r = sqrt(max(r2, 1e-6));
            let rad = foliage_unit2(delta.xz, wind_dir);
            // Match terrain blast wavefront speed and propagate overpressure smoothly outward.
            let c_wave = max(r0 * 4.2, 85.0);
            let t_arrive = r / c_wave;
            let dt = age - t_arrive;
            let arrival = smoothstep(-0.06, 0.035, dt);
            if arrival <= 0.001 {
                continue;
            }
            let norm_r = r / max(r0 * 1.65, 12.0);
            let dist_atten = 1.0 / (1.0 + norm_r * norm_r);
            let dt_pos = max(dt, 0.0);
            let impulse = exp(-dt_pos * 2.35);
            let rebound = exp(-dt_pos * 1.60) * cos(dt_pos * (7.4 * freq_scale));
            let signed_push = dist_atten * (0.68 * impulse + 0.32 * rebound) * arrival;
            bend_vec += rad * (signed_push * MAX_BEND_RAD * shock_gain);
        } else {
            // Continuous Hover downwash cushion (pressure[i].w = -0.74 * hull_width).
            let cushion_r = -p.w;
            let outer_r = cushion_r * 2.25;
            let r2 = dot(delta.xz, delta.xz);
            if abs(delta.y) > max(18.0, cushion_r * 1.6) || r2 > outer_r * outer_r {
                continue;
            }
            let r = sqrt(max(r2, 1e-6));
            let rad = foliage_unit2(delta.xz, wind_dir);
            let tang = vec2<f32>(-rad.y, rad.x);
            let u = r / max(cushion_r, 1.0);
            let ring_w = (1.0 - smoothstep(0.65, 2.25, u)) * (0.35 + 0.65 * smoothstep(0.05, 0.45, u));
            let swirl = 0.24 * sin(sim_t * 13.5 + r * 0.42);
            let downwash_rad = 0.86 * ring_w * shock_gain;
            bend_vec += (rad + tang * swirl) * downwash_rad;
        }
    }

    // 3. Persistent track crush/splay and crater blast lean/defoliation from FoliageStampBuffer.
    let st = sample_foliage_stamps(wp);
    let is_woods = foliage.canopy.w > 10.0;
    let crush_guard = select(1.0, 0.14, is_woods);
    let crush = clamp(st.crush * crush_guard, 0.0, 1.0);
    let defol = clamp(st.blast_defol * select(1.0, 0.55, is_woods), 0.0, 1.0);
    bend_vec += st.blast_lean * (0.65 * shock_gain);

    // Clamp total deflection angle strictly to <= 65 degrees and scale all deformation by
    // actual/conservative vertex height above terrain so foliage compresses toward y >= root_y
    // and NEVER plunges underground even under combined 65 deg blast + track crush + defoliation.
    let bend_len2 = dot(bend_vec, bend_vec);
    let theta = min(sqrt(max(bend_len2, 0.0)), MAX_BEND_RAD);
    let bend_dir = foliage_unit2(bend_vec, wind_dir);

    let bend_reach = vert_above_ground * h;
    var dxz = bend_dir * (sin(theta) * bend_reach);

    // Unified multiplicative vertical compression clamped strictly to <= 0.88 of above-ground height.
    let bend_keep = 1.0 - (1.0 - cos(theta)) * h;
    let crush_keep = 1.0 - crush * 0.62;
    let defol_keep_y = 1.0 - defol * 0.36;
    let keep_y = max(bend_keep * crush_keep * defol_keep_y, 0.12);
    let dy = -min(vert_above_ground * (1.0 - keep_y), vert_above_ground * 0.88);

    // Apply vehicle track crush horizontal splay proportional to actual vertex height.
    if crush > 0.001 {
        let splay = foliage_unit2(st.splay_dir, wind_perp);
        dxz += splay * (crush * vert_above_ground * 0.55);
    }

    let tilt = vec3<f32>(bend_dir.x, 0.0, bend_dir.y) * (sin(theta) * 0.42 * h);
    return FoliageDisp(vec3<f32>(dxz.x, dy, dxz.y), tilt);
}

fn foliage_ring_fade(wp_xz: vec2<f32>) -> f32 {
    if foliage.ring_fade.w <= 0.0 {
        return 1.0;
    }
    let dist = length(wp_xz - foliage.ring_fade.xy);
    return 1.0 - smoothstep(foliage.ring_fade.z, foliage.ring_fade.w, dist);
}

#ifdef PREPASS_PIPELINE

@vertex
fn vertex(vertex: Vertex) -> VertexOutput {
    var out: VertexOutput;

    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    let base_wp = mesh_functions::mesh_position_local_to_world(
        world_from_local,
        vec4<f32>(vertex.position, 1.0),
    );
    var h = 0.0;
#ifdef VERTEX_UVS_A
    out.uv = vertex.uv;
    h = foliage_height_weight(vertex.uv);
#endif
    var vert_above_ground = max(foliage.canopy.w, 0.5) * h;
#ifdef VERTEX_UVS_B
    out.uv_b = vertex.uv_b;
    vert_above_ground = max(vertex.uv_b.x, 0.0);
#endif

    let disp = compute_foliage_displacement(base_wp.xyz, h, vert_above_ground, false);
    out.world_position = vec4<f32>(base_wp.xyz + disp.offset, 1.0);
    out.position = position_world_to_clip(out.world_position.xyz);

#ifdef UNCLIPPED_DEPTH_ORTHO_EMULATION
    out.unclipped_depth = out.position.z;
    out.position.z = min(out.position.z, 1.0);
#endif

#ifdef NORMAL_PREPASS_OR_DEFERRED_PREPASS
#ifdef VERTEX_NORMALS
    let base_wn = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);
    out.world_normal = foliage_unit3(base_wn + disp.normal_tilt, vec3<f32>(0.0, 1.0, 0.0));
#else
    out.world_normal = vec3<f32>(0.0, 1.0, 0.0);
#endif
#ifdef VERTEX_TANGENTS
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(
        world_from_local,
        vertex.tangent,
        vertex.instance_index,
    );
#endif
#endif

#ifdef VERTEX_COLORS
    out.color = vertex.color;
#endif

#ifdef MOTION_VECTOR_PREPASS
    let prev_model = mesh_functions::get_previous_world_from_local(vertex.instance_index);
    let prev_base = mesh_functions::mesh_position_local_to_world(
        prev_model,
        vec4<f32>(vertex.position, 1.0),
    );
    let prev_disp = compute_foliage_displacement(prev_base.xyz, h, vert_above_ground, true);
    out.previous_world_position = vec4<f32>(prev_base.xyz + prev_disp.offset, 1.0);
#endif

#ifdef VERTEX_OUTPUT_INSTANCE_INDEX
    out.instance_index = vertex.instance_index;
#endif

#ifdef VISIBILITY_RANGE_DITHER
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
        vertex.instance_index,
        world_from_local[3],
    );
#endif

    return out;
}

fn foliage_prepass_alpha_discard(in: VertexOutput) {
#ifdef MAY_DISCARD
    let detail = spray_detail(in);
#ifdef BINDLESS
    let slot = mesh[in.instance_index].material_and_lightmap_bind_group_slot & 0xffffu;
    var output_color: vec4<f32> = pbr_bindings::material_array[material_indices[slot].material].base_color;
    let flags = pbr_bindings::material_array[material_indices[slot].material].flags;
    let alpha_cutoff = pbr_bindings::material_array[material_indices[slot].material].alpha_cutoff;
#else
    var output_color: vec4<f32> = pbr_bindings::material.base_color;
    let flags = pbr_bindings::material.flags;
    let alpha_cutoff = pbr_bindings::material.alpha_cutoff;
#endif

#ifdef VERTEX_UVS
#ifdef STANDARD_MATERIAL_BASE_COLOR_UV_B
    var uv = in.uv_b;
#else
    var uv = in.uv;
#endif
#ifdef BINDLESS
    let uv_transform = pbr_bindings::material_array[material_indices[slot].material].uv_transform;
#else
    let uv_transform = pbr_bindings::material.uv_transform;
#endif
    uv = (uv_transform * vec3<f32>(uv, 1.0)).xy;
    if (flags & pbr_types::STANDARD_MATERIAL_FLAGS_BASE_COLOR_TEXTURE_BIT) != 0u {
        output_color = output_color * textureSampleBias(
#ifdef BINDLESS
            bindless_textures_2d[material_indices[slot].base_color_texture],
            bindless_samplers_filtering[material_indices[slot].base_color_sampler],
#else
            pbr_bindings::base_color_texture,
            pbr_bindings::base_color_sampler,
#endif
            uv,
            view.mip_bias - detail,
        );
    }
#endif

    let ring = foliage_ring_fade(in.world_position.xz);
    let st = sample_foliage_stamps(in.world_position.xyz);
    let defol_keep = 1.0 - st.blast_defol * 0.58;
    output_color.a = output_color.a * ring * defol_keep;

    let alpha_mode = flags & pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_RESERVED_BITS;
    if alpha_mode == pbr_types::STANDARD_MATERIAL_FLAGS_ALPHA_MODE_MASK {
        if ring <= 0.001 || output_color.a < alpha_cutoff {
            discard;
        }
    } else if ring <= 0.001 || (ring < 0.999 && ring < foliage_ign(in.position.xy)) {
        discard;
    }
#else
    let ring = foliage_ring_fade(in.world_position.xz);
    if ring <= 0.001 {
        discard;
    }
    if ring < 0.999 && ring < foliage_ign(in.position.xy) {
        discard;
    }
#endif
}

#ifdef PREPASS_FRAGMENT
@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
#ifdef BINDLESS
    let slot = mesh[in.instance_index].material_and_lightmap_bind_group_slot & 0xffffu;
    let flags = pbr_bindings::material_array[material_indices[slot].material].flags;
#else
    let flags = pbr_bindings::material.flags;
#endif

#ifdef VISIBILITY_RANGE_DITHER
    pbr_functions::visibility_range_dither(in.position, in.visibility_range_dither);
#endif

    foliage_prepass_alpha_discard(in);

    var out: FragmentOutput;
#ifdef UNCLIPPED_DEPTH_ORTHO_EMULATION
    out.frag_depth = in.unclipped_depth;
#endif

#ifdef NORMAL_PREPASS
    let double_sided = (flags & pbr_types::STANDARD_MATERIAL_FLAGS_DOUBLE_SIDED_BIT) != 0u;
    let world_normal = pbr_functions::prepare_world_normal(
        in.world_normal,
        double_sided,
        is_front,
    );
    out.normal = vec4<f32>(world_normal * 0.5 + vec3<f32>(0.5), 1.0);
#endif

#ifdef MOTION_VECTOR_PREPASS
    out.motion_vector = pbr_prepass_functions::calculate_motion_vector(
        in.world_position,
        in.previous_world_position,
    );
#endif

#ifdef DEFERRED_PREPASS
    out.deferred = vec4<u32>(0u, rgb9e5::vec3_to_rgb9e5_(vec3<f32>(0.2, 0.3, 0.1)), 0u, 0u);
    out.deferred_lighting_pass_id = 1u;
#endif

    return out;
}
#else
@fragment
fn fragment(in: VertexOutput) {
    foliage_prepass_alpha_discard(in);
}
#endif

#else // Forward main pass

@vertex
fn vertex(vertex: Vertex) -> VertexOutput {
    var out: VertexOutput;

    let world_from_local = mesh_functions::get_world_from_local(vertex.instance_index);
    var h = 0.0;
#ifdef VERTEX_UVS_A
    out.uv = vertex.uv;
    h = foliage_height_weight(vertex.uv);
#endif
    var vert_above_ground = max(foliage.canopy.w, 0.5) * h;
#ifdef VERTEX_UVS_B
    out.uv_b = vertex.uv_b;
    // Only the static woodland stores three packed visibility channels
    // in the optional height lane. Decode before raster interpolation.
    if foliage.canopy.w > 10.0 && vertex.uv_b.y < -0.5 {
        let tr = unpack4x8unorm(u32(-vertex.uv_b.y - 1.0)).rgb;
        let solar = saturate(1.0 - dot(vec2(1.0) - tr.xy, foliage.ring_fade.xy));
        out.uv_b = vec2(solar, -1.0 - tr.z);
    }
    vert_above_ground = max(vertex.uv_b.x, 0.0);
#endif

    var disp = FoliageDisp(vec3<f32>(0.0), vec3<f32>(0.0));
#ifdef VERTEX_POSITIONS
    let base_wp = mesh_functions::mesh_position_local_to_world(
        world_from_local,
        vec4<f32>(vertex.position, 1.0),
    );
    disp = compute_foliage_displacement(base_wp.xyz, h, vert_above_ground, false);
    out.world_position = vec4<f32>(base_wp.xyz + disp.offset, 1.0);
    out.position = position_world_to_clip(out.world_position.xyz);
#endif

#ifdef VERTEX_NORMALS
    let base_wn = mesh_functions::mesh_normal_local_to_world(vertex.normal, vertex.instance_index);
    out.world_normal = foliage_unit3(base_wn + disp.normal_tilt, vec3<f32>(0.0, 1.0, 0.0));
#else
    out.world_normal = vec3<f32>(0.0, 1.0, 0.0);
#endif

#ifdef VERTEX_TANGENTS
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(
        world_from_local,
        vertex.tangent,
        vertex.instance_index,
    );
#endif

#ifdef VERTEX_COLORS
    out.color = vertex.color;
#endif

#ifdef VERTEX_OUTPUT_INSTANCE_INDEX
    out.instance_index = vertex.instance_index;
#endif

#ifdef VISIBILITY_RANGE_DITHER
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(
        vertex.instance_index,
        world_from_local[3],
    );
#endif

    return out;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let detail = spray_detail(in);
    var p = pbr_input_with_base_color_bias(in, is_front, -detail);

    // Smooth radial ring-edge alpha fade (42..48 m on grass.rs) + crater blast defoliation.
    let ring = foliage_ring_fade(in.world_position.xz);
    let st = sample_foliage_stamps(in.world_position.xyz);
    let defol_keep = 1.0 - st.blast_defol * 0.58;
    p.material.base_color.a = p.material.base_color.a * ring * defol_keep;

    if ring <= 0.001 {
        discard;
    }
#ifndef MAY_DISCARD
    if ring < 0.999 && ring < foliage_ign(in.position.xy) {
        discard;
    }
#endif

    let edge_coverage = p.material.base_color.a;
    p.material.base_color = alpha_discard(p.material, p.material.base_color);

    // Blast scorch darkening/roughness + vehicle track soil smudge.
    let crush_darken = 1.0 - st.crush * 0.18;
    var rgb = p.material.base_color.rgb * crush_darken;
    let scorch = clamp(st.scorch, 0.0, 1.0);
    if scorch > 0.001 {
        let char_rgb = vec3<f32>(0.028, 0.024, 0.020);
        rgb = mix(rgb, char_rgb, scorch * 0.78);
        p.material.perceptual_roughness = mix(p.material.perceptual_roughness, 0.98, scorch * 0.85);
    }
    p.material.base_color = vec4<f32>(rgb, p.material.base_color.a);

    var h_tip = 0.65;
#ifdef VERTEX_UVS_A
    h_tip = foliage_height_weight(in.uv);
#endif

    var needle_pass = 1.0;
    if foliage.canopy.w > 10.0 {
        // These masks show a whole tree. Filtered coverage gives a continuous
        // measure of gaps between tips. Use it only for light transport,
        // leaving coverage identical to the depth and shadow passes.
        let fringe = 1.0 - smoothstep(0.42, 0.96, edge_coverage);
        let exposed = saturate(0.08 + 0.70 * h_tip + 0.30 * fringe);
        let sky_open = mix(0.70, 1.0, exposed);
        p.diffuse_occlusion = min(p.diffuse_occlusion, vec3<f32>(sky_open));
        p.specular_occlusion = min(p.specular_occlusion, sky_open);
        needle_pass = (0.58 + 0.80 * exposed) * (1.0 + 0.32 * fringe);
        let flush = mix(vec3<f32>(0.86, 0.92, 1.02),
                        vec3<f32>(1.20, 1.12, 0.96), exposed);
        let needles = mix(flush, vec3<f32>(1.0), scorch);
        p.material.base_color = vec4<f32>(p.material.base_color.rgb * needles, p.material.base_color.a);
    }

    // Bound the leaf response before the sun, cloud texture, local shadows
    // and exposure. A leaf behind rock must not emit the missing sunlight.
    var sss = vec3<f32>(0.0);
    if view_bindings::lights.n_directional_lights > 0u && foliage.sss_tint.a > 0.001 {
        let sun_l = view_bindings::lights.directional_lights[0u];
        let sun_dir = foliage_unit3(sun_l.direction_to_light, vec3<f32>(0.0, 1.0, 0.0));
        let sun_horizon = smoothstep(0.0, 0.14, sun_dir.y);
        let back_dir = foliage_unit3(sun_dir + p.N * 0.35, sun_dir);
        let back_lobe = pow(saturate(dot(-p.V, back_dir)), 3.0);
        let wrap_sun = saturate((dot(p.N, sun_dir) + 0.45) * 0.689655);
        let thickness = mix(0.28, 1.0, h_tip);
        let sss_raw = min(foliage.sss_tint.a, 0.35)
            * (0.68 * back_lobe + 0.144 * wrap_sun)
            * thickness * needle_pass
            * (1.0 - scorch * 0.90);
        let tint = clamp(foliage.sss_tint.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        sss = p.material.base_color.rgb * tint * (0.318309886 * sun_horizon * min(sss_raw, 0.35));
    }

    var out: FragmentOutput;
    var sun_limit = 1.0;
#ifdef VERTEX_UVS_B
    if foliage.canopy.w > 10.0 && in.uv_b.y < -0.5 {
        sun_limit = saturate(in.uv_b.x);
        let sky = saturate(-in.uv_b.y - 1.0);
        p.diffuse_occlusion *= sky;
        p.specular_occlusion *= sky;
    }
#endif
    let lit = apply_pbr_lighting_with_canopy(p, sss, sun_limit);
    out.color = main_pass_post_lighting_processing(p, lit);
    return out;
}

#endif
