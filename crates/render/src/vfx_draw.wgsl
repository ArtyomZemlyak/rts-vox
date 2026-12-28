// GPU indirect 6-way directional lit combat VFX renderer (smoke, fireballs, dust,
// debris smoke trails, steam) + velocity-stretched additive hot sparks/embers.
// Self-contained WGSL: no imports, no shader defs, zero signed remainder, clamped indices.

struct GpuParticle {
    pos_age: vec4<f32>,
    vel_life: vec4<f32>,
    size_phys: vec4<f32>,
    color_meta: vec4<u32>,
};

struct VfxDrawUniform {
    world_from_clip: mat4x4<f32>,
    clip_from_world: mat4x4<f32>,
    // xyz = camera world pos, w = 1.0 for orthographic, 0.0 for perspective
    camera_pos_ortho: vec4<f32>,
    // xyz = camera forward unit vector, w = sim_time
    camera_fwd_time: vec4<f32>,
    // xyz = sun direction toward sun, w = sun intensity
    sun_dir_intensity: vec4<f32>,
    // rgb = linear sun radiance tint, w = exposure/gain
    key_rgb: vec4<f32>,
    // rgb = upper hemisphere sky irradiance
    sky_up: vec4<f32>,
    // rgb = lower hemisphere ground bounce irradiance
    sky_down: vec4<f32>,
    section: vec4<f32>,
    // xy = viewport origin in target pixels, zw = viewport size in target pixels
    viewport_rect: vec4<f32>,
    // x = viewport_w, y = viewport_h, z = bucket_offset (0 or 32768), w = has_depth (1 or 0)
    viewport_bucket: vec4<u32>,
};

@group(0) @binding(0) var<uniform> draw: VfxDrawUniform;
@group(0) @binding(1) var<storage, read> particles: array<GpuParticle>;
@group(0) @binding(2) var<storage, read> visible_indices: array<u32>;
@group(0) @binding(3) var depth_tex: texture_depth_2d;

const ARCH_DENSE_SMOKE: u32 = 0u;
const ARCH_FIREBALL: u32 = 1u;
const ARCH_HOT_SPARK: u32 = 2u;
const ARCH_GROUND_DUST: u32 = 3u;
const ARCH_DEBRIS_TRAIL: u32 = 4u;
const ARCH_STEAM_VAPOR: u32 = 5u;
const ARCH_COLD_VAPOR: u32 = 6u;
const ARCH_FUEL: u32 = 7u;
const ARCH_WRECK_JET: u32 = 8u;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) quad_uv: vec2<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) right_world: vec3<f32>,
    @location(3) up_world: vec3<f32>,
    @location(4) view_fwd: vec3<f32>,
    @location(5) base_color: vec4<f32>,
    // x = life_t in [0,1], y = radius, z = archetype as f32, w = seed_phase
    @location(6) state: vec4<f32>,
    // Vent axis and ratio of the semi-axes. Only used for a ruptured hull.
    @location(7) @interpolate(flat) jet: vec4<f32>,
};

fn unit_vec3(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if len_sq > 1e-10 {
        return v * inverseSqrt(len_sq);
    }
    return fallback;
}

fn unpack_color(c: vec2<u32>) -> vec4<f32> {
    let r = f32(c.x & 65535u) * (16.0 / 65535.0);
    let g = f32((c.x >> 16u) & 65535u) * (16.0 / 65535.0);
    let b = f32(c.y & 65535u) * (16.0 / 65535.0);
    let a = f32((c.y >> 16u) & 65535u) * (2.0 / 65535.0);
    return vec4<f32>(r, g, b, a);
}

// Tight NDC bounds of an ellipsoid. After removing the projected
// centre, a tangent through coordinate t satisfies
// dot(r - t*w, r - t*w) = t*t*centre.w*centre.w.
fn vent_corner(centre: vec4<f32>, jet: vec4<f32>, radius: f32, corner: vec2<f32>) -> vec2<f32> {
    let m = transpose(draw.clip_from_world);
    let elong = (jet.w - 1.) * jet.xyz;
    let w = radius * (m[3].xyz + elong * dot(jet.xyz, m[3].xyz));
    let safe = centre.w * centre.w - dot(w, w);
    // Geometry crossing the eye plane has unbounded projected extent.
    // The fragment shader clips the integral to the near plane.
    if centre.w <= 0. || safe <= 1e-5 * centre.w * centre.w {return corner;}
    let c = centre.xy / centre.w;
    let x = radius * (m[0].xyz + elong * dot(jet.xyz, m[0].xyz)) - c.x * w;
    let y = radius * (m[1].xyz + elong * dot(jet.xyz, m[1].xyz)) - c.y * w;
    // Solve the smaller root by the product of the roots. Subtracting
    // almost equal full-screen extents can otherwise lose a visible edge.
    let b = vec2(dot(x, w), dot(y, w));
    let xx = vec2(dot(x, x), dot(y, y));
    let q = sqrt(b * b + safe * xx) + abs(b);
    let extent = select(q / safe, xx / max(q, vec2(1e-20)), corner * b > vec2(0.));
    return clamp(c + corner * extent, vec2(-1.), vec2(1.));
}

@vertex
fn vs_vfx(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> VsOut {
    var out: VsOut;
    out.clip_pos = vec4<f32>(0.0, 0.0, 2.0, 1.0);
    out.quad_uv = vec2<f32>(0.0);
    out.world_pos = vec3<f32>(0.0);
    out.right_world = vec3<f32>(1.0, 0.0, 0.0);
    out.up_world = vec3<f32>(0.0, 1.0, 0.0);
    out.view_fwd = vec3<f32>(0.0, 0.0, 1.0);
    out.base_color = vec4<f32>(0.0);
    out.state = vec4<f32>(0.0);
    out.jet = vec4<f32>(0.0);

    let vis_len = arrayLength(&visible_indices);
    let part_len = arrayLength(&particles);
    let vis_idx = draw.viewport_bucket.z + instance_index;
    if vis_idx >= vis_len || part_len == 0u {
        return out;
    }

    let raw_vis = visible_indices[vis_idx];
    if raw_vis == 0xFFFFFFFFu {
        return out;
    }
    let p_idx = raw_vis & 32767u;
    if p_idx >= part_len {
        return out;
    }

    let p = particles[p_idx];
    let life = p.vel_life.w;
    if life <= 0.0 {
        return out;
    }

    let age = max(p.pos_age.w, 0.0);
    let t = clamp(age / max(life, 1e-4), 0.0, 1.0);
    let packed_meta = p.color_meta.z;
    let arch = packed_meta & 255u;
    let stretch_max = 1.0 + f32((packed_meta >> 16u) & 255u) * (11.0 / 255.0);
    let seed = p.color_meta.w;
    let seed_phase = f32(seed & 4095u) * (6.2831853 / 4096.0);

    let center = p.pos_age.xyz;
    let vel = p.vel_life.xyz;
    let radius = max(mix(p.size_phys.x, p.size_phys.y, t), 0.05);

    // Camera-facing normal: orthographic uses constant -camera_fwd, perspective uses vector to eye.
    let neg_fwd = unit_vec3(-draw.camera_fwd_time.xyz, vec3<f32>(0.0, 0.0, 1.0));
    let view_fwd = select(
        unit_vec3(draw.camera_pos_ortho.xyz - center, neg_fwd),
        neg_fwd,
        draw.camera_pos_ortho.w > 0.5,
    );

    let ref_up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(view_fwd.y) > 0.96);
    var right = unit_vec3(cross(ref_up, view_fwd), vec3<f32>(1.0, 0.0, 0.0));
    var up = unit_vec3(cross(view_fwd, right), vec3<f32>(0.0, 1.0, 0.0));

    var semi_x = radius;
    var semi_y = radius;

    // Velocity-aligned stretching for sparks, tracers, and fast directional wisps.
    let v_perp = vel - view_fwd * dot(vel, view_fwd);
    let speed_perp = sqrt(dot(v_perp, v_perp));
    if arch == ARCH_WRECK_JET {
        // The quad only bounds the ray queries. Project an ellipsoid
        // aligned to the actual exhaust velocity, including end-on views.
        let axis = unit_vec3(vel, vec3(0., 1., 0.));
        let aspect = min(stretch_max, 1. + 0.032 * length(vel) * (1. - t));
        let along = clamp(dot(axis, view_fwd), -1., 1.);
        let projected = sqrt(1. + (aspect * aspect - 1.) * (1. - along * along));
        if speed_perp > 0.001 {
            right = v_perp / speed_perp;
            up = unit_vec3(cross(view_fwd, right), up);
        }
        semi_x = radius * projected;
        semi_y = radius;
        out.jet = vec4(axis, aspect);
    } else if stretch_max > 1.05 && speed_perp > 0.25 {
        let major = v_perp * (1.0 / speed_perp);
        let minor = unit_vec3(cross(view_fwd, major), up);
        let stretch_gain = select(0.032, 0.085, arch == ARCH_HOT_SPARK || arch == ARCH_FUEL);
        let aspect = clamp(1.0 + speed_perp * stretch_gain, 1.0, stretch_max);
        right = major;
        up = minor;
        semi_x = radius * aspect;
        semi_y = radius * select(1.0, 0.72, arch == ARCH_HOT_SPARK);
    } else {
        // Gentle per-particle billboard roll so billowing puffs never tile identically.
        let spin_dir = select(-1.0, 1.0, (seed & 1u) != 0u);
        let spin = seed_phase + age * (0.28 * spin_dir);
        let cs = cos(spin);
        let sn = sin(spin);
        let rot_r = right * cs + up * sn;
        let rot_u = up * cs - right * sn;
        right = rot_r;
        up = rot_u;
        if arch == ARCH_GROUND_DUST {
            semi_x = radius * 1.18;
            semi_y = radius * 0.78;
        }
    }

    // 2 triangles = 6 vertices for quad corners in [-1, 1]^2:
    // Tri 0 = (BL, BR, TR) = (v0, v1, v2), Tri 1 = (BL, TR, TL) = (v3, v4, v5).
    var corner = vec2<f32>(-1.0, -1.0);
    if vertex_index == 1u {
        corner = vec2<f32>(1.0, -1.0);
    } else if vertex_index == 2u || vertex_index == 4u {
        corner = vec2<f32>(1.0, 1.0);
    } else if vertex_index == 5u {
        corner = vec2<f32>(-1.0, 1.0);
    }

    let world_pos = center + right * (corner.x * semi_x) + up * (corner.y * semi_y);
    out.clip_pos = draw.clip_from_world * vec4<f32>(world_pos, 1.0);
    out.quad_uv = corner;
    out.world_pos = world_pos;
    out.right_world = right;
    out.up_world = up;
    out.view_fwd = view_fwd;
    out.base_color = unpack_color(p.color_meta.xy);
    out.state = vec4<f32>(t, radius, f32(arch), seed_phase);
    if arch == ARCH_WRECK_JET {
        // Supply the two offsets in units of the minor radius. Consecutive
        // emitter serials should not get nearly identical turbulence.
        out.right_world = right * (semi_x / radius);
        out.up_world = up * (semi_y / radius);
        if draw.camera_pos_ortho.w <= 0.5 {
            let at = draw.clip_from_world * vec4(center, 1.);
            let xy = vent_corner(at, out.jet, radius, corner);
            out.clip_pos = vec4(xy, 0.5, 1.);
            out.quad_uv = xy;
            out.world_pos = center;
            out.right_world = vec3(1. / max(at.w, 0.05), 0., 0.);
        } else {
            // The centre plane can be behind the near plane while the
            // far end of the volume is still in view (reverse Z).
            out.clip_pos.z = min(out.clip_pos.z, out.clip_pos.w);
        }
        out.state.w = hash21(vec2<i32>(i32(seed & 65535u), i32(seed >> 16u))) * 6.2831853;
    }
    return out;
}

fn hash21(q: vec2<i32>) -> f32 {
    var h = (bitcast<u32>(q.x) * 374761393u) + (bitcast<u32>(q.y) * 668265263u);
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn noise2d(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (vec2<f32>(3.0) - 2.0 * f);
    let a = hash21(i + vec2<i32>(0, 0));
    let b = hash21(i + vec2<i32>(1, 0));
    let c = hash21(i + vec2<i32>(0, 1));
    let d = hash21(i + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// 3-octave organic billowing cauliflower FBM for 6-way smoke/fire puffs.
fn billow_fbm(p: vec2<f32>, phase: f32) -> f32 {
    let shift = vec2<f32>(cos(phase) * 3.1, sin(phase) * 3.1);
    let q0 = p * 2.15 + shift;
    let n0 = noise2d(q0);
    let q1 = vec2<f32>(q0.x * 1.68 - q0.y * 1.12, q0.x * 1.12 + q0.y * 1.68) + vec2<f32>(7.3, 4.1);
    let n1 = noise2d(q1);
    let q2 = q1 * 1.92 + vec2<f32>(2.9, 8.7);
    let n2 = noise2d(q2);
    // Rounded cauliflower lobes (inverted ridged softness).
    let lobe0 = 1.0 - abs(n0 * 2.0 - 1.0) * 0.65;
    let lobe1 = 1.0 - abs(n1 * 2.0 - 1.0) * 0.55;
    return clamp(lobe0 * 0.56 + lobe1 * 0.30 + n2 * 0.14, 0.0, 1.0);
}

// Dual-lobe Henyey-Greenstein phase function for forward solar silver-lining + soft back-scatter.
fn hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 0.04);
    return (1.0 - g2) / (4.0 * 3.14159265 * denom * sqrt(denom));
}

fn unproject_point(m: mat4x4<f32>, ndc: vec2<f32>, z: f32) -> vec3<f32> {
    let h = m * vec4<f32>(ndc, z, 1.0);
    let w = select(min(h.w, -1e-30), max(h.w, 1e-30), h.w >= 0.0);
    return h.xyz / w;
}

// Signed distance along the reconstructed view ray. The volume uses
// the solid hit directly, while thin particles retain a soft contact.
fn scene_gap(frag_xy: vec2<f32>, world_pos: vec3<f32>) -> f32 {
    if draw.viewport_bucket.w == 0u {
        return 1e15;
    }
    let dims = vec2<i32>(textureDimensions(depth_tex));
    if dims.x <= 0 || dims.y <= 0 {
        return 1e15;
    }
    let px = clamp(vec2<i32>(floor(frag_xy)), vec2<i32>(0), dims - vec2<i32>(1));
    let scene_depth = textureLoad(depth_tex, px, 0);
    // Reverse-Z infinite sky is strictly 0.0; preserve distant ridges past 15 km.
    if scene_depth <= 0.0 {
        return 1e15;
    }
    let vp_origin = draw.viewport_rect.xy;
    let vp_size = max(draw.viewport_rect.zw, vec2<f32>(1.0));
    let uv = (vec2<f32>(px) + vec2<f32>(0.5) - vp_origin) / vp_size;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    // Reconstruct ray from z = 1.0 and z = 0.5 (full f32 precision for reverse-Z persp & ortho).
    let ro = unproject_point(draw.world_from_clip, ndc, 1.0);
    let mid_p = unproject_point(draw.world_from_clip, ndc, 0.5);
    let rd = unit_vec3(mid_p - ro, draw.camera_fwd_time.xyz);
    let scene_p = unproject_point(draw.world_from_clip, ndc, scene_depth);

    let scene_dist = dot(scene_p - ro, rd);
    let frag_dist = dot(world_pos - ro, rd);
    return scene_dist - frag_dist;
}

fn soft_depth_fade(frag_xy: vec2<f32>, world_pos: vec3<f32>, radius: f32) -> f32 {
    let diff = scene_gap(frag_xy, world_pos);
    let feather = max(radius * 0.85, 0.75);
    return smoothstep(-feather * 0.18, feather, diff);
}

// Blackbody emission ramp for incandescent fire cores and hot embers.
fn blackbody_fire(heat: f32) -> vec3<f32> {
    let crimson = vec3<f32>(1.15, 0.04, 0.004);
    let amber = vec3<f32>(4.0, 0.48, 0.02);
    let gold = vec3<f32>(7.2, 2.45, 0.22);
    let white_hot = vec3<f32>(11.5, 7.6, 3.1);
    let lo = mix(crimson, amber, smoothstep(0.15, 0.45, heat));
    let hi = mix(gold, white_hot, smoothstep(0.72, 1.0, heat));
    return mix(lo, hi, smoothstep(0.42, 0.74, heat));
}

// Motion is integrated in world space in vfx_sim. Evaluate one
// continuous noise field inside each moving ellipsoid, so orbiting
// reveals the sides of the plume and pausing freezes its folds.
fn vent_noise(p: vec3<f32>) -> f32 {
    let k = floor(p.z);
    let z = p.z - k;
    let offset = vec2(37., 17.);
    return mix(noise2d(p.xy + offset * k), noise2d(p.xy + offset * (k + 1.)),
        z * z * (3. - 2. * z));
}

fn vent_local(v: vec3<f32>, jet: vec4<f32>) -> vec3<f32> {
    return v + jet.xyz * (dot(v, jet.xyz) * (1. / jet.w - 1.));
}

// Intersect the actual sight line with the ellipsoid, then with the
// opaque scene and Laboratory cut. The parameter increases towards the eye.
fn wreck_vent(in: VsOut) -> vec4<f32> {
    let radius = in.state.y;
    let t = in.state.x;
    let axis = in.jet.xyz;
    var offset = in.right_world * in.quad_uv.x + in.up_world * in.quad_uv.y;
    var sight = in.view_fwd;
    var plane = in.world_pos;
    var until_near: f32;
    var inverse_w = 1.;
    if draw.camera_pos_ortho.w <= 0.5 {
        let eye = draw.camera_pos_ortho.xyz;
        let near_point = unproject_point(draw.world_from_clip, in.quad_uv, 1.);
        let ray = unit_vec3(near_point - eye, -in.view_fwd);
        // Use the nearest point to the centre as the origin to avoid
        // subtracting nearly equal roots for small volumes far away.
        let delta = in.world_pos - eye;
        let t_plane = dot(delta, ray);
        let side = ray * t_plane - delta;
        sight = -ray;
        offset = side / radius;
        plane += side;
        until_near = (t_plane - dot(near_point - eye, ray)) / radius;
        inverse_w = in.right_world.x;
    } else {
        // All orthographic sight lines have the same near-plane normal.
        let near_center = unproject_point(draw.world_from_clip, vec2(0.), 1.);
        until_near = dot(near_center - plane, sight) / radius;
    }
    let p = vent_local(offset, in.jet);
    let d = vent_local(sight, in.jet);
    let a = dot(d, d);
    let b = dot(p, d);
    let discriminant = b * b - a * (dot(p, p) - 1.);
    if discriminant <= 0. {discard;}
    let chord = sqrt(discriminant);
    var first = min(until_near, (-b + chord) / a);
    var last = (-b - chord) / a;
    last = max(last, -scene_gap(in.clip_pos.xy, plane) / radius);
    if dot(draw.section.xyz, draw.section.xyz) > 0.5 {
        let start = dot(plane, draw.section.xyz) + draw.section.w;
        let rate = dot(sight, draw.section.xyz) * radius;
        if rate > 1e-5 {
            last = max(last, -start / rate);
        } else if rate < -1e-5 {
            first = min(first, -start / rate);
        } else if start < 0. {discard;}
    }
    if first <= last {discard;}

    let phase = in.state.w;
    let shift = vec3(cos(phase), sin(phase), cos(phase * 2.4)) * 3.21;
    let key = unit_vec3(draw.sun_dir_intensity.xyz, vec3(0., 1., 0.));
    let sky = 0.64 * draw.sky_up.rgb + 0.24 * draw.sky_down.rgb;
    let lit = draw.key_rgb.rgb * draw.sun_dir_intensity.w;
    let warm = 1. - smoothstep(0.06, 0.84, t);
    let cloud = (1. - smoothstep(0.43, 1., t)) * (0.46 + 0.54 * smoothstep(0., 0.12, t));
    let fade = in.base_color.a * cloud;
    // Scene vertices project to clip w=1 in orthographic mode. Drop
    // sub-pixel folds in a wide view, retaining a continuous hot core.
    let m = draw.clip_from_world;
    let pixels = radius * 0.5 * draw.viewport_rect.w * inverse_w * length(vec3(m[0].y, m[1].y, m[2].y));
    let detail = smoothstep(3., 15., pixels);
    let count = select(5u, 7u, pixels > 18. && until_near > 2.);
    let step = (first - last) / f32(count);
    var transmission = 1.;
    var emitted = vec3(0.);
    for(var i=0u;i<count;i++) {
        let pos = p + d * (first - (f32(i) + 0.5) * step);
        let r2 = dot(pos, pos);
        let along = dot(pos, axis);
        let radial = pos - axis * along;
        // The middle travels faster than its cooler boundary. Advect
        // folds around the leading edge and let denser soot obscure them.
        let shear = along - t * (1.76 - 1.12 * dot(radial, radial));
        // Turbulent mixing: the coarse curl carves into the edge, finer
        // folds roll across the resulting facets of the combustion front.
        let q = radial * (2.26 + 0.63 * along) + axis * shear * 2.12 + shift;
        let fold = vent_noise(q) - 0.5;
        let swirl = vec3(fold, -0.75 * fold - t * 0.9, t - 0.58 * fold);
        let fine = vent_noise(q.yzx * 2.38 + swirl * 2.41) - 0.5;
        let edge = mix(0.18, 1., detail);
        var warp = fold * 1.24 + fine * (edge * 1.01);
        if pixels > 11. {
            let wisps = vent_noise(q.zxy * 5.47 + swirl.yzx * 3.2 + fine * 1.62);
            warp += (wisps - 0.5) * 0.69 * smoothstep(11., 32., pixels);
        }
        let body = 1. - r2;
        let skin = body + warp * 0.82;
        let mass = smoothstep(0.015, 0.27, body) * smoothstep(0.12, 0.76, skin);
        let alpha = 1. - exp(-step * fade * 2.42 * mass);
        let exit_heat = 0.17 + 0.66 * body + 0.91 * warp - 0.11 * along;
        let heat = clamp(exit_heat * warm - 0.14 * t, 0., 1.);
        let burn = smoothstep(0.10, 0.41, heat);
        let soot = in.base_color.rgb * (sky + lit * clamp(0.36 + 0.50 * dot(pos, key), 0.06, 0.88));
        let glow = blackbody_fire(heat) * (0.33 + 0.56 * heat);
        emitted += transmission * alpha * mix(soot, glow, burn);
        transmission *= 1. - alpha;
        if transmission < 0.012 {break;}
    }
    if transmission >= 0.997 {discard;}
    return vec4(emitted, 1. - transmission);
}

@fragment
fn fs_vfx_lit(in: VsOut) -> @location(0) vec4<f32> {
    let t = in.state.x;
    let radius = in.state.y;
    let arch = u32(in.state.z + 0.5);
    let phase = in.state.w;
    if arch == ARCH_WRECK_JET {return wreck_vent(in);}
    let uv = in.quad_uv;
    var p = uv;
    if arch == ARCH_FUEL {
        // The major axis follows projected buoyancy. Break up the tip,
        // keeping a shared, warmer root at the actual fuel position.
        let tip = smoothstep(-0.88, 0.88, uv.x);
        let bend = tip * (0.18 * sin(phase + 2.8 * uv.x - 6.4 * t) + 0.10 * sin(1.42 * phase + 4.5 * t));
        p = vec2<f32>(uv.x, (uv.y + bend) * mix(1.04, 2.16, tip));
    }
    let r2 = dot(p, p);
    if r2 >= 1.0 {
        discard;
    }
    if dot(draw.section.xyz, draw.section.xyz) > 0.5 {
        if dot(in.world_pos, draw.section.xyz) + draw.section.w < 0.0 {
            discard;
        }
    }

    let depth_fade = soft_depth_fade(in.clip_pos.xy, in.world_pos, radius);
    if depth_fade <= 0.002 {
        discard;
    }

    // Sculpted cauliflower density + finite-difference height gradient for 6-way basis.
    let drift = vec2<f32>(0.0, -t * 0.55);
    let b_c = billow_fbm(p + drift, phase);
    let eps = 0.085;
    let b_x = billow_fbm(p + drift + vec2<f32>(eps, 0.0), phase);
    let b_y = billow_fbm(p + drift + vec2<f32>(0.0, eps), phase);

    let r = sqrt(r2);
    let edge = 1.0 - r2;
    let dome_z = sqrt(max(0.0, edge));
    var radial_env = edge * edge * exp(-r2 * 1.15);
    var entrained = 0.0;
    if arch == ARCH_DENSE_SMOKE {
        // Coherent pockets moving through the column. A smooth radial
        // opacity curve alone leaves a row of perfectly circular caps,
        // especially where the vent rises into its own dust.
        let fold = noise2d(p * 3.75 + vec2<f32>(b_c * 0.7 + phase * 2.8, -t * 1.65));
        let vein = mix(fold, b_c, 0.44);
        entrained = smoothstep(0.33, 0.83, vein);
        let mantle = clamp(edge + (vein - 0.61) * 1.18, 0.0, 1.0);
        radial_env = edge * mantle * exp(-r2 * 1.08) * (0.32 + 0.72 * entrained);
    } else if arch == ARCH_FIREBALL {
        // Break the density contour before tone mapping. Modulating only
        // colour leaves a row of white discs at a close camera distance.
        let folds = noise2d(p * 4.85 + vec2<f32>(phase, -t * 2.45));
        let v = 0.62 * b_c + 0.38 * folds;
        let mantle = clamp(edge + (v - 0.65) * 0.91, 0.0, 1.0);
        radial_env = edge * mantle * exp(-r2 * 1.07) * mix(0.52, 1.18, folds);
    }

    // Organic billow erosion: wispy rounded edges, dense cauliflower core.
    let erode = mix(0.26, 0.04, smoothstep(0.0, 0.65, radial_env));
    let raw_rho = radial_env * mix(0.45, 1.48, b_c);
    let rho = max(0.0, raw_rho - erode) * smoothstep(0.0, 0.22, raw_rho);

    // Smooth life envelope: crisp attack, soft tail fade.
    let attack = smoothstep(0.0, select(0.11, 0.04, arch == ARCH_FIREBALL), t);
    let tail = 1.0 - smoothstep(select(0.45, 0.35, arch == ARCH_FIREBALL), 1.0, t);
    let alpha = clamp(rho * in.base_color.a * attack * tail * depth_fade * 1.45, 0.0, 0.96);
    if alpha <= 0.003 {
        discard;
    }

    // Analytical 6-Way Directional Lightmap Basis (Right, Left, Top, Bottom, Front, Back).
    let grad = vec2<f32>(b_c - b_x, b_c - b_y) * (0.48 / eps);
    let n_local = unit_vec3(
        vec3<f32>(p.x * 0.78 + grad.x * 0.42, p.y * 0.78 + grad.y * 0.42, dome_z * 0.92 + 0.15),
        vec3<f32>(0.0, 0.0, 1.0),
    );
    let tau = rho * (0.55 + 0.85 * dome_z);

    let w_r = clamp(n_local.x * 0.65 + 0.35, 0.0, 1.0) * exp(-tau * (1.0 - p.x) * 0.72);
    let w_l = clamp(-n_local.x * 0.65 + 0.35, 0.0, 1.0) * exp(-tau * (1.0 + p.x) * 0.72);
    let w_t = clamp(n_local.y * 0.65 + 0.35, 0.0, 1.0) * exp(-tau * (1.0 - p.y) * 0.72);
    let w_b = clamp(-n_local.y * 0.65 + 0.35, 0.0, 1.0) * exp(-tau * (1.0 + p.y) * 0.72);
    let w_f = clamp(n_local.z * 0.75 + 0.25, 0.0, 1.0) * exp(-tau * 0.32);
    let w_bk = exp(-tau * 1.38) * (0.30 + 0.70 * (1.0 - dome_z));

    let sun_dir = unit_vec3(draw.sun_dir_intensity.xyz, vec3<f32>(0.0, 1.0, 0.0));
    let sun_col = draw.key_rgb.rgb * draw.sun_dir_intensity.w;

    // Project sun direction into the world-aligned billboard 6-way frame.
    let ls = vec3<f32>(
        dot(sun_dir, in.right_world),
        dot(sun_dir, in.up_world),
        dot(sun_dir, in.view_fwd),
    );
    let six_way_sun = max(ls.x, 0.0) * w_r
        + max(-ls.x, 0.0) * w_l
        + max(ls.y, 0.0) * w_t
        + max(-ls.y, 0.0) * w_b
        + max(ls.z, 0.0) * w_f
        + max(-ls.z, 0.0) * w_bk;

    // Project world +Y into the 6-way frame for sky hemisphere & ground bounce lighting.
    let ly = vec3<f32>(in.right_world.y, in.up_world.y, in.view_fwd.y);
    let six_way_up = max(ly.x, 0.0) * w_r
        + max(-ly.x, 0.0) * w_l
        + max(ly.y, 0.0) * w_t
        + max(-ly.y, 0.0) * w_b
        + max(ly.z, 0.0) * w_f
        + max(-ly.z, 0.0) * w_bk;
    let six_way_dn = max(-ly.x, 0.0) * w_r
        + max(ly.x, 0.0) * w_l
        + max(-ly.y, 0.0) * w_t
        + max(ly.y, 0.0) * w_b
        + max(-ly.z, 0.0) * w_f
        + max(ly.z, 0.0) * w_bk;

    // Henyey-Greenstein forward scattering + Beer-Powder multi-scattering rim.
    let view_ray = unit_vec3(-in.view_fwd, vec3<f32>(0.0, 0.0, -1.0));
    let cos_sun = dot(view_ray, sun_dir);
    let raw_hg = 0.72 * hg_phase(cos_sun, 0.60) + 0.28 * hg_phase(cos_sun, -0.22);
    let phase_s = raw_hg / (1.0 + 0.14 * raw_hg);
    let powder = 1.0 - 0.45 * exp(-tau * 2.5);
    let silver_rim = sun_col * phase_s * powder * exp(-tau * 0.62) * (0.45 + 0.55 * w_bk);

    let direct_lit = sun_col * (six_way_sun * 0.72 + 0.08 * powder);
    let ambient_lit = draw.sky_up.rgb * (0.38 + 0.72 * six_way_up)
        + draw.sky_down.rgb * (0.28 + 0.72 * six_way_dn);

    let cavity = mix(0.62, 1.08, b_c);
    var albedo = in.base_color.rgb * cavity;
    if arch == ARCH_DENSE_SMOKE || arch == ARCH_DEBRIS_TRAIL {
        // Soot lightens subtly as it expands and entrains cool ambient air.
        albedo = mix(albedo * 0.78, albedo * 1.15, t);
        // Rich soot is more absorbing in the column. Leave dilute trails,
        // colder vapour and the illuminated rim on their own responses.
        if arch == ARCH_DENSE_SMOKE {
            let exhaust = 1.0 - smoothstep(0.47, 0.98, t);
            let density = min(1.0, tau * 0.65 + 0.42 * entrained);
            albedo *= mix(vec3(0.78, 0.75, 0.73), vec3(0.24, 0.25, 0.27), exhaust * density);
        }
    }

    var radiance = albedo * (direct_lit + ambient_lit + silver_rim);

    // Incandescent blackbody fire core for fireballs and hot early blast smoke.
    if arch == ARCH_FUEL {
        let tip = smoothstep(-0.72, 0.89, uv.x);
        let core = (1.0 - r) * (1.0 - 0.38 * tip);
        let fold = noise2d(vec2<f32>(uv.x * 2.6 - t * 1.76, uv.y * 4.2 + phase) + b_c);
        let front = 0.09 + 0.49 * core + 0.48 * (b_c - 0.5) + 0.18 * (1.0 - tip)
            + 0.40 * (fold - 0.5);
        let cool = 1.0 - smoothstep(0.10, 0.90, t);
        let heat = clamp(front * cool, 0.0, 0.92);
        let light = blackbody_fire(heat) * (0.42 + 0.56 * dome_z);
        radiance = mix(radiance * 0.65, light, smoothstep(0.035, 0.38, heat));
    } else if arch == ARCH_FIREBALL {
        // A brief hot vent rolls into an absorbing shell. Phase is a
        // stable spawn property, so pausing also freezes the fissures.
        let pockets = noise2d(p * 3.8 + vec2<f32>(phase * 2.91, -t * 1.8) + b_c);
        let flame = clamp(0.23 + 0.44 * (1.0 - r) + 0.56 * pockets - 0.24 * b_c, 0.0, 1.0);
        let heat = (1.0 - smoothstep(0.08, 0.76, t)) * flame;
        let fire_col = blackbody_fire(heat) * (0.38 + 0.59 * dome_z);
        radiance = mix(radiance * 0.70, fire_col, smoothstep(0.12, 0.50, heat));
    } else if arch == ARCH_DENSE_SMOKE && t < 0.34 {
        let warm = (1.0 - smoothstep(0.0, 0.34, t));
        let crack = smoothstep(0.45, 0.88, (1.0 - b_c) * dome_z);
        radiance = radiance + vec3<f32>(2.4, 0.42, 0.04) * (warm * warm * crack * 0.55);
    } else if arch == ARCH_STEAM_VAPOR {
        radiance = radiance + silver_rim * 0.35;
    }

    // Premultiplied alpha output (`src = One, dst = OneMinusSrcAlpha`).
    return vec4<f32>(radiance * alpha, alpha);
}

@fragment
fn fs_vfx_add(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.quad_uv;
    let r2 = dot(p, p);
    if r2 >= 1.0 {
        discard;
    }
    if dot(draw.section.xyz, draw.section.xyz) > 0.5 {
        if dot(in.world_pos, draw.section.xyz) + draw.section.w < 0.0 {
            discard;
        }
    }

    let t = in.state.x;
    let radius = in.state.y;
    let arch = u32(in.state.z + 0.5);

    let depth_fade = soft_depth_fade(in.clip_pos.xy, in.world_pos, max(radius * 0.5, 0.35));
    if depth_fade <= 0.002 {
        discard;
    }

    // Smooth C^1 zero-rim analytical Gaussian kernel.
    let edge = 1.0 - r2;
    let kernel = exp(-0.5 * r2 * 4.5) * edge * edge;
    if kernel <= 0.0005 {
        discard;
    }

    var rgb = in.base_color.rgb;
    var alpha = in.base_color.a * kernel * depth_fade;
    if arch == ARCH_HOT_SPARK {
        // +X follows projected velocity. A small incandescent head
        // fades into the much dimmer trail behind it. Keep the centre
        // of the head on the particle and inside the existing cull box.
        let variability = 0.5 + 0.5 * cos(in.state.w * 7.0);
        let aft = max(0.0, -p.x);
        let span = mix(5.4, 1.8, variability);
        let lateral = p.y * p.y;
        let head = exp(-p.x * p.x * 32.0 - 15.0 * lateral);
        let trail = exp(-aft * aft * span - 29.0 * lateral) * (1.0 - smoothstep(-0.15, 0.04, p.x));
        let heat = clamp(0.79 + 0.19 * variability - t * 0.90 - aft * 0.32, 0.0, 1.0);
        rgb = mix(rgb, blackbody_fire(heat), 0.87);
        let fade = 1.0 - smoothstep(0.36, 1.0, t);
        alpha = in.base_color.a * depth_fade * edge * edge * (head + trail * 0.60) * fade;
    } else {
        let core = 1.0 + 0.35 * kernel * kernel * kernel;
        rgb = rgb * core;
        alpha = alpha * (1.0 - smoothstep(0.25, 1.0, t));
    }

    return vec4<f32>(rgb * alpha, 0.0);
}
