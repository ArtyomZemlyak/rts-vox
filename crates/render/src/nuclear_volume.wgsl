// GPU raymarched analytical volumetric nuclear mushroom cloud, rising stem,
// ground Mach-stem dust skirt, and supersonic Wilson condensation dome.
// Self-contained WGSL: no imports, no shader defs, zero signed remainder, clamped indices.

struct FullscreenIn {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

struct NuclearCloudGpu {
    // xyz = detonation ground origin, w = age (seconds)
    origin_age: vec4<f32>,
    // xyz = mushroom cap center (with wind lean), w = yield_scale
    cap_center_scale: vec4<f32>,
    // x = cap_height, y = cap_radius, z = torus_major_r, w = torus_minor_r
    cap_dims: vec4<f32>,
    // x = grow, y = crown_rollout, z = fade, w = seed_phase
    stage: vec4<f32>,
    // x = fireball_height, y = fireball_radius, z = fireball_heat, w = ember_heat
    fireball: vec4<f32>,
    // x = wilson_radius, y = wilson_strength, z = collar_height, w = collar_strength
    wilson: vec4<f32>,
    // x = stem_base_radius, y = stem_waist_radius, z = skirt_radius, w = skirt_height
    stem_skirt: vec4<f32>,
    // xyz = bounding sphere center, w = bounding sphere radius
    bounds: vec4<f32>,
};

struct NuclearUniform {
    world_from_clip: mat4x4<f32>,
    // xyz = camera pos, w = 1.0 if ortho else 0.0
    camera_pos_ortho: vec4<f32>,
    // xyz = camera forward, w = sim_time
    camera_fwd_time: vec4<f32>,
    // xyz = sun direction toward sun, w = sun intensity
    sun_dir_intensity: vec4<f32>,
    // rgb = linear sun radiance colour, w = exposure gain
    key_rgb: vec4<f32>,
    // rgb = upper hemisphere sky irradiance
    sky_up: vec4<f32>,
    // rgb = lower hemisphere ground bounce irradiance
    sky_down: vec4<f32>,
    // xyz = laboratory section cut normal, w = offset
    section: vec4<f32>,
    // x = active_count (0..4), y = has_depth (0 or 1), z = viewport_w, w = viewport_h
    counts: vec4<u32>,
    clouds: array<NuclearCloudGpu, 4>,
};

@group(0) @binding(0) var<uniform> uni: NuclearUniform;
@group(0) @binding(1) var depth_tex: texture_depth_2d;

fn unit_vec3(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if len_sq > 1e-10 {
        return v * inverseSqrt(len_sq);
    }
    return fallback;
}

fn smin(a: f32, b: f32, k: f32) -> f32 {
    let hk = max(k, 1e-4);
    let h = clamp(0.5 + 0.5 * (b - a) / hk, 0.0, 1.0);
    return mix(b, a, h) - hk * h * (1.0 - h);
}

fn hash31(q: vec3<i32>) -> f32 {
    var h = (bitcast<u32>(q.x) * 73856093u)
        ^ (bitcast<u32>(q.y) * 19349663u)
        ^ (bitcast<u32>(q.z) * 83492791u);
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn noise3d(p: vec3<f32>) -> f32 {
    let i = vec3<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0) - 2.0 * f);
    let n000 = hash31(i + vec3<i32>(0, 0, 0));
    let n100 = hash31(i + vec3<i32>(1, 0, 0));
    let n010 = hash31(i + vec3<i32>(0, 1, 0));
    let n110 = hash31(i + vec3<i32>(1, 1, 0));
    let n001 = hash31(i + vec3<i32>(0, 0, 1));
    let n101 = hash31(i + vec3<i32>(1, 0, 1));
    let n011 = hash31(i + vec3<i32>(0, 1, 1));
    let n111 = hash31(i + vec3<i32>(1, 1, 1));
    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    return mix(mix(nx00, nx10, u.y), mix(nx01, nx11, u.y), u.z);
}

// 3-octave cauliflower billow FBM (rounded convex lobes with dark recessed crevices).
fn billow_fbm3(p: vec3<f32>, detailed: bool) -> f32 {
    let n0 = noise3d(p);
    let b0 = 1.0 - abs(n0 * 2.0 - 1.0) * 0.72;
    let p1 = p * 2.07 + vec3<f32>(11.3, 5.7, 17.9);
    let n1 = noise3d(p1);
    let b1 = 1.0 - abs(n1 * 2.0 - 1.0) * 0.62;
    if !detailed {
        return clamp(b0 * 0.68 + b1 * 0.32, 0.0, 1.0);
    }
    let p2 = p1 * 2.13 + vec3<f32>(3.1, 19.4, 7.2);
    let n2 = noise3d(p2);
    return clamp(b0 * 0.54 + b1 * 0.30 + n2 * 0.16, 0.0, 1.0);
}

fn hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 0.04);
    return (1.0 - g2) / (4.0 * 3.14159265 * denom * sqrt(denom));
}

fn blackbody_nuclear(temp: f32) -> vec3<f32> {
    let deep_red = vec3<f32>(1.3, 0.045, 0.004);
    let molten_orange = vec3<f32>(5.2, 0.72, 0.03);
    let solar_gold = vec3<f32>(11.0, 4.2, 0.45);
    let flash_white = vec3<f32>(24.0, 19.0, 11.5);
    let lo = mix(deep_red, molten_orange, smoothstep(0.12, 0.45, temp));
    let hi = mix(solar_gold, flash_white, smoothstep(0.75, 1.25, temp));
    return mix(lo, hi, smoothstep(0.42, 0.78, temp));
}

// Evaluates the analytical multi-component nuclear SDF, billow density, thermal heat,
// and material weights at world point `pos`.
// Returns:
//   field.x = conservative signed distance (world units, negative inside cloud)
//   field.y = volumetric extinction density
//   field.z = internal incandescent heat [0..1.5]
//   field.w = material tag mix (0.0 = pyroclastic ash cap, 0.5 = earth dust skirt, 1.0 = white vapor collar)
fn sample_nuclear_field(c: NuclearCloudGpu, pos: vec3<f32>, detailed: bool) -> vec4<f32> {
    let origin = c.origin_age.xyz;
    let age = c.origin_age.w;
    let cap_center = c.cap_center_scale.xyz;
    let y_scale = max(c.cap_center_scale.w, 0.25);
    let cap_height = max(c.cap_dims.x, 10.0);
    let cap_radius = max(c.cap_dims.y, 10.0);
    let r_maj = c.cap_dims.z;
    let r_min = max(c.cap_dims.w, 8.0);
    let grow = c.stage.x;
    let rollout = c.stage.y;
    let fade = c.stage.z;
    let seed = c.stage.w;

    // 1. Toroidal Rolling Mushroom Cap (with poloidal vortex curl advection!)
    // Divide each stretched SDF by its maximum axis scale so |grad(sdf)| <= 1 (1-Lipschitz).
    let rel_cap = pos - cap_center;
    let rho_cap = sqrt(rel_cap.x * rel_cap.x + rel_cap.z * rel_cap.z);
    let dr_tor = rho_cap - r_maj;
    let dy_tor = rel_cap.y * 1.18;
    let d_torus = (sqrt(dr_tor * dr_tor + dy_tor * dy_tor) - r_min) * (1.0 / 1.18);
    // Domed upper anvil crown bridging the torus throat.
    let dome_rel = vec3<f32>(rel_cap.x, (rel_cap.y - r_min * 0.26) * 1.36, rel_cap.z);
    let d_dome = (sqrt(dot(dome_rel, dome_rel)) - (r_maj + r_min * 0.64)) * (1.0 / 1.36);
    let d_cap_base = smin(d_torus, d_dome, r_min * 0.44);

    // 2. Early Incandescent Fireball Sphere
    let lean_xz = cap_center.xz - origin.xz;
    let fb_center = origin + vec3<f32>(lean_xz.x * 0.65, c.fireball.x, lean_xz.y * 0.65);
    let fb_rel = pos - fb_center;
    let fb_r = c.fireball.y;
    let d_fireball = select(1e5, sqrt(dot(fb_rel, fb_rel)) - fb_r, fb_r > 1.0 && c.fireball.z > 0.005);

    // 3. Rising Buoyant Stem
    let y_from_ground = pos.y - origin.y;
    let h = clamp(y_from_ground / cap_height, 0.0, 1.0);
    let stem_swirl = vec2<f32>(
        sin(h * 7.5 - age * 0.45 + seed),
        cos(h * 6.5 - age * 0.38 + seed * 1.3),
    ) * (c.stem_skirt.y * 0.16 * grow);
    let stem_xz = origin.xz + lean_xz * (h * h) + stem_swirl;
    let stem_off = pos.xz - stem_xz;
    let stem_rad = mix(c.stem_skirt.x, c.stem_skirt.y, smoothstep(0.0, 0.28, h))
        + c.stem_skirt.y * 0.92 * smoothstep(0.66, 1.0, h);
    let stem_horiz = sqrt(dot(stem_off, stem_off)) - stem_rad;
    let stem_vert = max(-y_from_ground, y_from_ground - cap_height * 1.02);
    let stem_active = smoothstep(0.35, 1.45, age);
    let d_stem = select(1e5, max(stem_horiz, stem_vert), stem_active > 0.01);

    // 4. Ground Mach-Stem Dust Skirt (continuous 1-Lipschitz ellipsoid, zero vertical cutoff jump)
    let skirt_r = c.stem_skirt.z;
    let skirt_h = max(c.stem_skirt.w, 12.0);
    let g_rel = pos - origin;
    let rho_g = sqrt(g_rel.x * g_rel.x + g_rel.z * g_rel.z);
    let sk_rx = max(skirt_r * 0.48, 1.0);
    let sk_ry = max(skirt_h * 0.58, 1.0);
    let sk_dr = (rho_g - skirt_r * 0.56) / sk_rx;
    let sk_dy = (g_rel.y - skirt_h * 0.36) / sk_ry;
    let d_skirt_ellip = (sqrt(sk_dr * sk_dr + sk_dy * sk_dy) - 1.0) * min(sk_rx, sk_ry);
    let d_skirt = select(1e5, max(d_skirt_ellip, -g_rel.y - 12.0 * y_scale), skirt_r > 5.0);

    // 5. Secondary Stem Condensation Collar Ring (crisp white mid-stem vapor ring, 1-Lipschitz)
    let collar_strength = c.wilson.w;
    var d_collar = 1e5;
    if collar_strength > 0.01 {
        let ch = clamp(c.wilson.z / cap_height, 0.0, 1.0);
        let collar_xz = origin.xz + lean_xz * (ch * ch);
        let c_off = pos.xz - collar_xz;
        let c_rho = sqrt(dot(c_off, c_off));
        let c_maj = c.stem_skirt.y * 1.95;
        let c_min = c.stem_skirt.y * 0.42;
        let cdr = c_rho - c_maj;
        let cdy = (pos.y - (origin.y + c.wilson.z)) * 1.75;
        d_collar = (sqrt(cdr * cdr + cdy * cdy) - c_min) * (1.0 / 1.75);
    }

    // Combine smoke body components with smooth fillet transitions.
    let body_cap_stem = smin(d_cap_base, d_stem, 70.0 * y_scale);
    let body_all = smin(body_cap_stem, d_skirt, 55.0 * y_scale);
    let sdf_smoke = smin(body_all, d_fireball, 40.0 * y_scale);
    let sdf_min = min(sdf_smoke, d_collar);

    // Early out for empty-space SDF skipping (conservative margin for billow displacement).
    let disp_margin = 95.0 * y_scale;
    if sdf_min > disp_margin {
        return vec4<f32>(sdf_min - disp_margin, 0.0, 0.0, 0.0);
    }

    // Poloidal vortex curl advection in toroidal coordinates around the mushroom cap spine!
    // Guard both atan2 calls against (0, 0) NaN and keep tor_coord strictly 2*pi-periodic.
    var phi = 0.0;
    if rho_cap > 1e-4 {
        phi = atan2(rel_cap.z, rel_cap.x);
    }
    var theta = 0.0;
    let tor_r_sq = dr_tor * dr_tor + dy_tor * dy_tor;
    if tor_r_sq > 1e-8 {
        theta = atan2(dy_tor, dr_tor);
    }
    let poloidal_speed = 0.46 + 0.24 * rollout;
    let theta_adv = theta + age * poloidal_speed;
    let cap_w = smoothstep(cap_height * 0.45, cap_height * 0.88, y_from_ground);

    let tor_coord = vec3<f32>(
        cos(phi) * 2.15 + cos(theta_adv) * 0.95 + seed,
        sin(phi) * 2.15 + sin(theta_adv) * 0.95 + seed * 0.7,
        sin(theta_adv) * 1.85 + cos(phi - theta_adv) * 0.55 - age * 0.14,
    );
    let world_coord = (pos - origin) * (0.0052 / y_scale)
        + vec3<f32>(seed, -age * 0.42, seed * 1.37);

    let billow_world = billow_fbm3(world_coord, detailed);
    let billow_torus = billow_fbm3(tor_coord, detailed);
    let billow = mix(billow_world, billow_torus, cap_w * (0.35 + 0.50 * rollout));

    // Eroded smoke density inside the signed distance field.
    let erode_band = (62.0 + 30.0 * cap_w) * y_scale;
    let displaced_sdf = sdf_smoke + (0.58 - billow) * erode_band;
    let base_density = smoothstep(18.0 * y_scale, -52.0 * y_scale, displaced_sdf);

    // Stem density thins gracefully late in life while the cap remains stately.
    let late_stem_thin = 1.0 - smoothstep(8.0, 22.0, age) * (1.0 - cap_w) * 0.42;
    let smoke_opacity = smoothstep(0.10, 0.95, age) * fade * late_stem_thin;
    var density = base_density * (0.58 + 0.72 * billow) * smoke_opacity;

    // Early fireball overrides outer erosion for a crisp boiling plasma core.
    var heat = 0.0;
    if d_fireball < 45.0 * y_scale && c.fireball.z > 0.005 {
        let fb_erode = d_fireball + (0.52 - billow_world) * (36.0 * y_scale);
        let fb_mask = smoothstep(16.0 * y_scale, -34.0 * y_scale, fb_erode);
        density = max(density, fb_mask * (0.95 + 0.40 * billow_world));
        let fb_core = smoothstep(20.0 * y_scale, -fb_r * 0.48, d_fireball);
        let fissure = smoothstep(0.28, 0.85, (1.0 - billow_world) * 0.65 + fb_core * 0.55);
        heat = max(heat, c.fireball.z * fb_mask * (0.45 + 0.85 * fissure));
    }

    // Internal volcanic ember glow glowing through dark cooling crevices inside the rolling cap.
    if c.fireball.w > 0.005 && d_cap_base < 40.0 * y_scale {
        let under_cap = smoothstep(r_min * 0.55, -r_min * 0.45, rel_cap.y) * cap_w;
        let crevice = smoothstep(0.36, 0.82, 1.0 - billow);
        let core_prox = smoothstep(r_min * 0.65, -r_min * 0.35, d_torus);
        heat = max(heat, c.fireball.w * crevice * core_prox * (0.45 + 0.65 * under_cap) * 0.92);
    }

    // Material mix: 0.0 = charcoal/ash cap & stem, 0.5 = warm earth dust skirt, 1.0 = white collar.
    var mat_mix = smoothstep(35.0 * y_scale, -25.0 * y_scale, d_skirt - d_cap_base)
        * smoothstep(skirt_h * 1.45, skirt_h * 0.25, y_from_ground) * 0.5;

    // Blend in the translucent white mid-stem condensation collar ring.
    if collar_strength > 0.01 && d_collar < 28.0 * y_scale {
        let col_rho = smoothstep(22.0 * y_scale, -18.0 * y_scale, d_collar + (0.5 - billow_world) * 14.0 * y_scale);
        let col_add = col_rho * collar_strength * 0.68;
        if col_add > 0.01 {
            let w = col_add / max(density + col_add, 1e-4);
            mat_mix = mix(mat_mix, 1.0, w);
            density = density + col_add;
        }
    }

    return vec4<f32>(sdf_min, density, heat, mat_mix);
}

// Evaluates a single shell crossing (`t_near` front or `t_far` back) of the supersonic
// Wilson condensation dome + ground pressure shock ring.
// Returns premultiplied vec4(radiance * alpha, alpha).
fn eval_wilson_shell(
    c: NuclearCloudGpu,
    ro: vec3<f32>,
    rd: vec3<f32>,
    center: vec3<f32>,
    t_hit: f32,
    scene_dist: f32,
    sun_dir: vec3<f32>,
    sun_col: vec3<f32>,
    is_front: bool,
) -> vec4<f32> {
    if t_hit <= 0.5 || t_hit >= scene_dist {
        return vec4<f32>(0.0);
    }
    let strength = c.wilson.y;
    let r_dome = c.wilson.x;
    let origin = c.origin_age.xyz;
    let y_scale = max(c.cap_center_scale.w, 0.25);
    let hit_p = ro + rd * t_hit;

    // Hemisphere clipped softly at ground plane.
    let h_above = hit_p.y - origin.y;
    if h_above < -12.0 * y_scale {
        return vec4<f32>(0.0);
    }
    if dot(uni.section.xyz, uni.section.xyz) > 0.5 {
        if dot(hit_p, uni.section.xyz) + uni.section.w < 0.0 {
            return vec4<f32>(0.0);
        }
    }

    let n_out = unit_vec3(hit_p - center, vec3<f32>(0.0, 1.0, 0.0));
    let ndv = abs(dot(rd, n_out));
    // Iconic Fresnel limb brightening on the supersonic vapor shell!
    let fresnel = pow(clamp(1.0 - ndv, 0.0, 1.0), 1.95);

    let age = c.origin_age.w;
    let wisp_p = n_out * 5.2 + vec3<f32>(c.stage.w, -age * 0.55, c.stage.w * 1.4);
    let wisp = billow_fbm3(wisp_p, false);
    let evap_cut = smoothstep(0.18, 0.85, wisp + (strength - 0.55) * 0.65);

    // Ground Mach-stem pressure shock ring where the dome sweeps terrain.
    let ground_band = exp(-max(h_above, 0.0) / max(36.0 * y_scale, 8.0));
    let ground_cut = smoothstep(-8.0 * y_scale, 10.0 * y_scale, h_above);

    // Soft depth feather against mountains/terrain/buildings (zero hard seam!).
    let depth_feather = smoothstep(0.0, max(28.0 * y_scale, 6.0), scene_dist - t_hit);

    let shell_density = (0.14 + 0.86 * fresnel) * evap_cut * ground_cut * depth_feather;
    let shock_ring = ground_band * ground_cut * depth_feather * (0.45 + 0.55 * fresnel);
    let side_scale = select(0.45, 1.0, is_front);
    let alpha = clamp((shell_density * 0.62 + shock_ring * 0.42) * strength * side_scale, 0.0, 0.82);
    if alpha <= 0.002 {
        return vec4<f32>(0.0);
    }

    let cos_sun = dot(rd, sun_dir);
    let mie = hg_phase(cos_sun, 0.70);
    let phase_s = mie / (1.0 + 0.12 * mie);

    // Crisp sunlit white vapor + shock refraction specular glint + leaned internal fireball glow.
    let lean_xz = c.cap_center_scale.xz - origin.xz;
    let fb_pos = origin + vec3<f32>(lean_xz.x * 0.65, c.fireball.x, lean_xz.y * 0.65);
    let sun_dot = clamp(dot(n_out, sun_dir) * 0.55 + 0.45, 0.0, 1.0);
    let half_v = unit_vec3(sun_dir - rd, n_out);
    let glint = pow(clamp(dot(n_out, half_v), 0.0, 1.0), 42.0) * (0.35 + 0.65 * fresnel);
    let fb_dist_sq = max(dot(hit_p - fb_pos, hit_p - fb_pos), 100.0);
    let fb_glow = vec3<f32>(3.8, 1.65, 0.45) * (c.fireball.z * r_dome * r_dome * 0.22 / fb_dist_sq);

    let vapor_col = vec3<f32>(0.90, 0.94, 0.98) * (
        sun_col * (sun_dot * 0.72 + phase_s * 0.55 + glint * 1.45)
        + uni.sky_up.rgb * 0.95
        + uni.sky_down.rgb * 0.35
    ) + fb_glow * (0.35 + 0.65 * (1.0 - fresnel));

    // Add subtle warm kicked-up dust tint right at the ground shock-ring collar.
    let final_col = mix(vapor_col, vapor_col * vec3<f32>(0.98, 0.92, 0.84) + sun_col * 0.25, ground_band * 0.55);

    return vec4<f32>(final_col * alpha, alpha);
}

fn unproject_point(m: mat4x4<f32>, ndc: vec2<f32>, z: f32) -> vec3<f32> {
    let h = m * vec4<f32>(ndc, z, 1.0);
    let w = select(min(h.w, -1e-30), max(h.w, 1e-30), h.w >= 0.0);
    return h.xyz / w;
}

fn ray_sphere_span(ro: vec3<f32>, rd: vec3<f32>, center: vec3<f32>, radius: f32) -> vec2<f32> {
    let oc = ro - center;
    let b = dot(oc, rd);
    let c = dot(oc, oc) - radius * radius;
    let disc = b * b - c;
    if disc <= 0.0 {
        return vec2<f32>(1.0, 0.0);
    }
    let root = sqrt(disc);
    return vec2<f32>(max(0.0, -b - root), max(0.0, -b + root));
}

@fragment
fn fs_nuclear(in: FullscreenIn) -> @location(0) vec4<f32> {
    let active_count = min(uni.counts.x, 4u);
    if active_count == 0u {
        discard;
    }

    // Reconstruct exact camera ray from z = 1.0 and z = 0.5 (full f32 precision for
    // both infinite reverse-Z perspective and reverse-Z orthographic projections).
    let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
    let ro = unproject_point(uni.world_from_clip, ndc, 1.0);
    let mid_p = unproject_point(uni.world_from_clip, ndc, 0.5);
    let rd = unit_vec3(mid_p - ro, uni.camera_fwd_time.xyz);

    // Load scene depth for soft terrain/tank occlusion and contact feathering.
    // Gate infinite sky strictly on d > 0.0 so ridges past 15 km still occlude properly.
    var scene_dist = 1e9;
    if uni.counts.y != 0u {
        let dims = vec2<i32>(textureDimensions(depth_tex));
        if dims.x > 0 && dims.y > 0 {
            let px = clamp(vec2<i32>(floor(in.position.xy)), vec2<i32>(0), dims - vec2<i32>(1));
            let d = textureLoad(depth_tex, px, 0);
            if d > 0.0 {
                let scene_p = unproject_point(uni.world_from_clip, ndc, d);
                scene_dist = max(dot(scene_p - ro, rd), 0.0);
            }
        }
    }

    let sun_dir = unit_vec3(uni.sun_dir_intensity.xyz, vec3<f32>(0.0, 1.0, 0.0));
    let sun_col = uni.key_rgb.rgb * uni.sun_dir_intensity.w;
    let cos_sun = dot(rd, sun_dir);
    let raw_hg = 0.72 * hg_phase(cos_sun, 0.58) + 0.28 * hg_phase(cos_sun, -0.22);
    let phase_s = raw_hg / (1.0 + 0.14 * raw_hg);

    // Spatial-only IGN jitter removes raymarch banding and stays completely frozen on pause.
    let ign = fract(52.9829189 * fract(dot(floor(in.position.xy), vec2<f32>(0.06711056, 0.00583715))));

    var total_light = vec3<f32>(0.0);
    var total_trans = 1.0;

    for (var ci = 0u; ci < active_count; ci = ci + 1u) {
        let c = uni.clouds[ci];
        let span = ray_sphere_span(ro, rd, c.bounds.xyz, c.bounds.w);
        let t_start = span.x;
        let t_end = min(span.y, scene_dist);
        if t_end <= t_start {
            continue;
        }

        // 1. Evaluate analytic supersonic Wilson condensation dome split into front & back shells.
        var wilson_front = vec4<f32>(0.0);
        var wilson_back = vec4<f32>(0.0);
        let w_strength = c.wilson.y;
        let w_radius = c.wilson.x;
        if w_strength > 0.002 && w_radius > 5.0 {
            let w_center = c.origin_age.xyz + vec3<f32>(0.0, w_radius * 0.05, 0.0);
            let w_oc = ro - w_center;
            let w_b = dot(w_oc, rd);
            let w_c = dot(w_oc, w_oc) - w_radius * w_radius;
            let w_disc = w_b * w_b - w_c;
            if w_disc > 0.0 {
                let w_root = sqrt(w_disc);
                let t_near = -w_b - w_root;
                let t_far = -w_b + w_root;
                wilson_front = eval_wilson_shell(c, ro, rd, w_center, t_near, scene_dist, sun_dir, sun_col, true);
                wilson_back = eval_wilson_shell(c, ro, rd, w_center, t_far, scene_dist, sun_dir, sun_col, false);
            }
        }

        // 2. Raymarch volumetric mushroom cap + stem + fireball + ground Mach-stem dust skirt.
        let y_scale = max(c.cap_center_scale.w, 0.25);
        let seg_len = t_end - t_start;
        let base_step = max(seg_len / 56.0, 14.0 * y_scale);
        var t = t_start + ign * base_step * 0.85;

        var cloud_light = vec3<f32>(0.0);
        var cloud_trans = 1.0;
        let lean_xz = c.cap_center_scale.xz - c.origin_age.xz;
        let fb_center = c.origin_age.xyz + vec3<f32>(lean_xz.x * 0.65, c.fireball.x, lean_xz.y * 0.65);

        for (var step_i = 0u; step_i < 64u; step_i = step_i + 1u) {
            if t >= t_end || cloud_trans < 0.018 {
                break;
            }
            let pos = ro + rd * t;
            if dot(uni.section.xyz, uni.section.xyz) > 0.5 {
                if dot(pos, uni.section.xyz) + uni.section.w < 0.0 {
                    t = t + base_step;
                    continue;
                }
            }

            let sample = sample_nuclear_field(c, pos, true);
            let sdf = sample.x;
            let density = sample.y;
            if density <= 0.003 {
                // Conservative SDF empty-space acceleration.
                let jump = max(base_step, sdf * 0.65);
                t = t + jump;
                continue;
            }

            let dt = min(base_step, t_end - t);
            let heat = sample.z;
            let mat_mix = sample.w;

            // Soft depth contact feathering against scene geometry (zero hard intersection cut).
            let depth_feather = smoothstep(0.0, dt * 2.2, scene_dist - t);
            let eff_density = density * depth_feather;
            if eff_density <= 0.002 {
                t = t + dt;
                continue;
            }

            // 3-tap directional sun self-shadowing with dual-octave multi-scattering powder!
            let sh1 = sample_nuclear_field(c, pos + sun_dir * (48.0 * y_scale), false).y;
            let sh2 = sample_nuclear_field(c, pos + sun_dir * (145.0 * y_scale), false).y;
            let sh3 = sample_nuclear_field(c, pos + sun_dir * (310.0 * y_scale), false).y;
            let tau_sun = (sh1 * 0.55 + sh2 * 0.95 + sh3 * 1.15) * 1.45;
            let direct_trans = exp(-tau_sun) + 0.34 * exp(-tau_sun * 0.24);
            let powder = 1.0 - 0.48 * exp(-eff_density * 2.6);

            // Height-aware ambient sky vs warm ground bounce.
            let h_frac = clamp((pos.y - c.origin_age.y) / max(c.cap_dims.x, 1.0), 0.0, 1.0);
            let sky_lit = uni.sky_up.rgb * (0.42 + 0.68 * h_frac)
                + uni.sky_down.rgb * (0.72 - 0.48 * h_frac);

            // Internal nuclear fireball scatter illuminating the rolling ash billows from within!
            let to_fb = fb_center - pos;
            let fb_dsq = max(dot(to_fb, to_fb), 400.0);
            let fb_att = (c.fireball.z * 0.85 + c.fireball.w * 0.35)
                * (c.cap_dims.y * c.cap_dims.y * 0.38) / fb_dsq;
            let fb_scatter = vec3<f32>(3.6, 1.15, 0.18) * fb_att * (0.35 + 0.65 * exp(-eff_density * 1.1));

            // Albedo across ash/soot cap, warm earth dust skirt, and crisp white condensation collar.
            let cooling = smoothstep(0.0, 14.0, c.origin_age.w);
            let ash_cap = mix(vec3<f32>(0.24, 0.21, 0.18), vec3<f32>(0.34, 0.33, 0.31), cooling);
            let ash_stem = vec3<f32>(0.11, 0.10, 0.09);
            let soot_col = mix(ash_stem, ash_cap, smoothstep(0.35, 0.88, h_frac));
            let dust_col = vec3<f32>(0.27, 0.21, 0.145);
            let vapor_col = vec3<f32>(0.88, 0.92, 0.96);

            var albedo = mix(soot_col, dust_col, clamp(mat_mix * 2.0, 0.0, 1.0));
            albedo = mix(albedo, vapor_col, clamp((mat_mix - 0.5) * 2.0, 0.0, 1.0));

            let sun_scatter = sun_col * direct_trans * (0.46 + phase_s * powder * 1.15);
            var sample_col = albedo * (sun_scatter + sky_lit + fb_scatter);

            // Blackbody incandescent fireball & volcanic ember cracks.
            if heat > 0.02 {
                let bb = blackbody_nuclear(heat);
                sample_col = mix(sample_col, bb, smoothstep(0.05, 0.65, heat));
            }

            let ext_coeff = select(0.0085, 0.0135, heat > 0.45) / y_scale;
            let step_alpha = 1.0 - exp(-eff_density * dt * ext_coeff);
            cloud_light = cloud_light + cloud_trans * sample_col * step_alpha;
            cloud_trans = cloud_trans * (1.0 - step_alpha);
            t = t + dt;
        }

        // Composite Wilson dome shells in physical depth order: front OVER (cloud OVER back).
        let cloud_alpha = 1.0 - cloud_trans;
        let cb_rgb = cloud_light + cloud_trans * wilson_back.rgb;
        let cb_a = cloud_alpha + cloud_trans * wilson_back.a;
        let front_trans = 1.0 - wilson_front.a;
        let combined_rgb = wilson_front.rgb + front_trans * cb_rgb;
        let combined_a = wilson_front.a + front_trans * cb_a;

        total_light = total_light + total_trans * combined_rgb;
        total_trans = total_trans * (1.0 - combined_a);
        if total_trans < 0.015 {
            break;
        }
    }

    let out_alpha = clamp(1.0 - total_trans, 0.0, 1.0);
    if out_alpha <= 0.001 {
        discard;
    }
    return vec4<f32>(total_light, out_alpha);
}
