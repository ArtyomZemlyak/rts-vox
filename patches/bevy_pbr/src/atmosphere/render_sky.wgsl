enable dual_source_blending;

#import bevy_pbr::atmosphere::{
    bindings::{view, settings, atmosphere, lights},
    functions::{
        sample_transmittance_lut,
        sample_sky_view_lut, direction_world_to_atmosphere,
        uv_to_ray_direction, uv_to_ndc, sample_aerial_view_lut,
        sample_sun_radiance, ndc_to_camera_dist, raymarch_atmosphere, 
        get_aerial_origin, max_atmosphere_distance
    },
};

#import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput

#ifdef MULTISAMPLED
@group(0) @binding(13) var depth_texture: texture_depth_multisampled_2d;
#else
@group(0) @binding(13) var depth_texture: texture_depth_2d;
#endif

struct RenderSkyOutput {
#ifdef DUAL_SOURCE_BLENDING
    @location(0) @blend_src(0) inscattering: vec4<f32>,
    @location(0) @blend_src(1) transmittance: vec4<f32>,
#else
    @location(0) inscattering: vec4<f32>,
#endif
}

// Pure-ALU integer hash and C2 quintic value noise (NaN-safe, zero modulo, zero derivatives).
fn cloud_hash(q: vec2<i32>) -> f32 {
    var h = u32(q.x) * 374761393u + u32(q.y) * 668265263u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn cloud_noise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = cloud_hash(i);
    let b = cloud_hash(i + vec2<i32>(1, 0));
    let c = cloud_hash(i + vec2<i32>(0, 1));
    let d = cloud_hash(i + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn cloud_rot(p: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(p.x * 0.80 - p.y * 0.60, p.x * 0.60 + p.y * 0.80);
}

// Return the broad weather cell alongside its detail, using the same four samples.
fn cloud_fbm4(p_in: vec2<f32>) -> vec2<f32> {
    var p = p_in;
    var amp = 0.52;
    let group = cloud_noise(p);
    var sum = amp * group;
    p = cloud_rot(p * 2.06) + vec2<f32>(13.7, 7.3);
    amp *= 0.50;
    sum += amp * cloud_noise(p);
    p = cloud_rot(p * 2.09) + vec2<f32>(5.2, 19.4);
    amp *= 0.50;
    sum += amp * cloud_noise(p);
    p = cloud_rot(p * 2.04) + vec2<f32>(21.1, 3.8);
    amp *= 0.50;
    sum += amp * cloud_noise(p);
    return vec2<f32>(sum * (1.0 / 0.975), group);
}

fn cloud_fbm3(p_in: vec2<f32>) -> f32 {
    var p = p_in;
    var sum = 0.0;
    var amp = 0.56;
    sum += amp * cloud_noise(p);
    p = cloud_rot(p * 2.07) + vec2<f32>(11.4, 8.9);
    amp *= 0.50;
    sum += amp * cloud_noise(p);
    p = cloud_rot(p * 2.05) + vec2<f32>(6.3, 17.2);
    amp *= 0.50;
    sum += amp * cloud_noise(p);
    return sum * (1.0 / 0.98);
}

// Rationalized spherical-shell intersection distance (avoids flat-plane horizon stretching and f32 cancellation).
fn cloud_shell_dist(r: f32, mu: f32, h_shell: f32) -> f32 {
    let r_safe = max(r, 1.0);
    let dh = max(atmosphere.inner_radius + h_shell - r_safe, 100.0);
    let u = dh / r_safe;
    let mu_c = max(mu, 0.0);
    let disc = sqrt(max(mu_c * mu_c + u * (2.0 + u), 1e-8));
    return (dh * (2.0 + u)) / max(mu_c + disc, 1e-5);
}

fn cloud_hg(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 0.002);
    return (1.0 - g2) / (12.5663706 * denom * sqrt(denom));
}

// 2-layer procedural atmospheric clouds (2200m cumulus deck + 7500m high cirrus wisps).
// Perspective sky pixels only; zero new bindings, zero derivatives, calibrated to Bevy luminance.
fn shade_sky_clouds(
    world_pos: vec3<f32>,
    r: f32,
    ray_dir_ws: vec3<f32>,
    sky_base: vec3<f32>,
    sun_radiance: vec3<f32>,
    transmittance: vec3<f32>,
) -> vec4<f32> {
    if view.clip_from_view[3].w == 1.0 || ray_dir_ws.y <= 0.015 || lights.n_directional_lights == 0u {
        return vec4<f32>(sky_base + sun_radiance * transmittance, 1.0);
    }

    let light0 = &lights.directional_lights[0u];
    let raw_sun = (*light0).direction_to_light;
    let sun_dir = raw_sun * inverseSqrt(max(dot(raw_sun, raw_sun), 1e-8));
    let sun_color = (*light0).color.rgb;
    let sun_elev = sun_dir.y;
    let dusk_t = 1.0 - smoothstep(0.16, 0.36, sun_elev);
    let coolness = clamp((sun_color.b - sun_color.r) / max(sun_color.b, 1e-3), 0.0, 1.0);
    let overcast_t = smoothstep(0.015, 0.06, coolness);
    let cos_theta = clamp(dot(ray_dir_ws, sun_dir), -1.0, 1.0);

    // Slight non-zero -z avoids fast_atan2(0.0, 0.0) degeneracy at the exact zenith pole.
    let sky_zenith = sample_sky_view_lut(r, vec3<f32>(0.0, 0.999, -0.0447));

    // Layer 2: High-altitude wind-stretched cirrus wisps (h2 = 7500 m).
    let t2 = cloud_shell_dist(r, ray_dir_ws.y, 7500.0);
    let p2_m = world_pos.xz + ray_dir_ws.xz * t2;
    let w_dir = vec2<f32>(0.866, 0.500);
    let w_perp = vec2<f32>(-0.500, 0.866);
    let c_u = dot(p2_m, w_dir) * 0.000046 + 1.7;
    let c_v = dot(p2_m, w_perp) * 0.000148 - 2.3;
    let c_warp = (cloud_noise(vec2<f32>(c_u * 1.4, c_v * 0.75)) - 0.5) * 0.72;
    let c_uv = vec2<f32>(c_u + c_warp * 0.45, c_v + c_warp);
    let cirrus_macro = cloud_fbm3(c_uv);
    let cirrus_streak = cloud_fbm3(vec2<f32>(c_uv.x * 0.65 + 4.1, c_uv.y * 2.15 - 3.7));
    let cirrus_raw = smoothstep(0.51, 0.84, cirrus_macro) * smoothstep(0.32, 0.78, cirrus_streak);
    let cirrus_horiz = smoothstep(0.015, 0.14, ray_dir_ws.y);
    let cirrus_alpha = clamp(cirrus_raw * cirrus_horiz * mix(0.32, 0.21, overcast_t), 0.0, 0.54);

    let r_cirrus = min(atmosphere.inner_radius + 7500.0, atmosphere.outer_radius - 100.0);
    let sun_t2 = sample_transmittance_lut(r_cirrus, max(sun_elev, 0.015));
    let sun_lum2 = sun_color * sun_t2 * 0.31830988;
    let cirrus_phase = 0.55 + clamp(cloud_hg(cos_theta, 0.58) * 1.85, 0.0, 2.2);
    let cirrus_tint = mix(vec3<f32>(1.00, 0.99, 0.97), vec3<f32>(1.18, 0.82, 0.52), dusk_t);
    let cirrus_tint_mood = mix(cirrus_tint, vec3<f32>(0.90, 0.92, 0.95), overcast_t);
    let cirrus_direct = sun_lum2 * cirrus_tint_mood * (0.46 * cirrus_phase);
    let cirrus_amb = mix(sky_zenith * 0.65, sky_base * 0.75, 0.45);
    let aero_t2 = exp(-t2 * mix(0.000009, 0.000014, dusk_t));
    let cirrus_col = mix(sky_base, cirrus_direct + cirrus_amb, aero_t2);

    // Layer 1: Mid-altitude billowy cumulus deck (h1 = 2200 m).
    let t1 = cloud_shell_dist(r, ray_dir_ws.y, 2200.0);
    let p1_m = world_pos.xz + ray_dir_ws.xz * t1;
    let p1_uv = p1_m * 0.000285 + vec2<f32>(3.4, -5.1);
    let field = cloud_fbm4(p1_uv);
    let cum_base = field.x;
    let group_cover = smoothstep(0.26, 0.62, field.y);
    let cum_billow = 1.0 - abs(cloud_noise(p1_uv * 2.85 + vec2<f32>(17.3, 9.1)) * 2.0 - 1.0);
    let cum_cov = mix(mix(0.46, 0.48, dusk_t), 0.34, overcast_t);
    let erosion = (1.0 - cum_billow) * mix(0.14, 0.055, group_cover);
    let cum_eroded = cum_base - cum_cov - erosion - (1.0 - group_cover) * (0.12 - 0.09 * overcast_t);
    let cum_density = smoothstep(0.0, 0.21, cum_eroded);
    let cum_horiz = smoothstep(0.015, 0.11, ray_dir_ws.y);
    let cum_alpha = clamp(cum_density * (0.80 + 0.20 * cum_billow) * cum_horiz * mix(0.92, 0.96, overcast_t), 0.0, 0.95);

    let sun_vis = (1.0 - cum_alpha * 0.90) * (1.0 - cirrus_alpha * 0.32);
    var out_col = sky_base + sun_radiance * transmittance * sun_vis;
    out_col = mix(out_col, cirrus_col, cirrus_alpha);

    if cum_alpha > 0.002 {
        // 1-step directional sun self-shadowing + Beer-Powder multiple scattering + HG silver lining.
        let sun_proj = sun_dir.xz / max(sun_elev, 0.24);
        let proj_len = length(sun_proj);
        let sun_step = select(sun_proj, sun_proj * (2.6 / max(proj_len, 1e-4)), proj_len > 2.6);
        let sh_base = cloud_fbm3(p1_uv + sun_step * 0.17);
        let sh_density = max(sh_base - cum_cov, 0.0);
        // Flatten the dense base. Keep the smaller lobes in the sunward cap.
        let underside = smoothstep(0.32, 0.86, cum_density) * group_cover;
        let thickness = cum_density * (1.22 + 0.58 * cum_billow) + underside * 0.42;
        let optical_depth = sh_density * 4.4 + thickness;
        let beer = exp(-optical_depth * 1.15);
        let beer_ms = exp(-optical_depth * 0.32) * 0.54;
        let powder = 1.0 - 0.52 * exp(-cum_density * 4.5);
        let direct_att = max(beer, beer_ms) * powder;

        let hg_fwd = cloud_hg(cos_theta, 0.72);
        let hg_back = cloud_hg(cos_theta, -0.22);
        let phase = mix(hg_back, hg_fwd, 0.62);
        let hg_gain = clamp(0.46 + phase * 2.55, 0.38, 3.6);
        let sunward = smoothstep(-0.09, 0.13, cum_base - sh_base);
        let rim_mask = smoothstep(0.015, 0.24, cum_density) * (1.0 - smoothstep(0.32, 0.82, cum_density));
        let silver_rim = clamp(0.12 + hg_fwd * 2.15, 0.0, 2.2) * rim_mask * sunward * (1.0 - overcast_t * 0.76);

        let r_cumulus = min(atmosphere.inner_radius + 2200.0, atmosphere.outer_radius - 100.0);
        let sun_t1 = sample_transmittance_lut(r_cumulus, max(sun_elev, 0.02));
        let sun_lum1 = sun_color * sun_t1 * 0.31830988;
        let top_warmth = mix(vec3<f32>(1.03, 1.00, 0.96), vec3<f32>(1.16, 0.84, 0.56), dusk_t);
        let top_tint = mix(top_warmth, vec3<f32>(0.92, 0.94, 0.97), overcast_t);
        let cum_direct = sun_lum1 * top_tint * (direct_att * hg_gain * 0.82 + silver_rim * 0.55);

        let cool_base = mix(vec3<f32>(0.80, 0.88, 1.04), vec3<f32>(0.76, 0.78, 0.98), dusk_t);
        let amb_depth = mix(0.92, 0.49, underside);
        let ground_bounce = sun_lum1 * atmosphere.ground_albedo * max(sun_elev, 0.06) * (0.42 - 0.16 * underside);
        let cum_amb = mix(sky_zenith * 0.72, sky_base * 0.78, 0.42) * cool_base * amb_depth + ground_bounce;

        let aero_t1 = exp(-t1 * mix(0.000024, 0.000038, dusk_t));
        let cum_col = mix(sky_base, cum_direct + cum_amb, aero_t1);
        out_col = mix(out_col, cum_col, cum_alpha);
    }

    let cloud_trans = (1.0 - cirrus_alpha) * (1.0 - cum_alpha);
    return vec4<f32>(out_col, cloud_trans);
}

@fragment
fn main(in: FullscreenVertexOutput) -> RenderSkyOutput {
    let depth = textureLoad(depth_texture, vec2<i32>(in.position.xy), 0);

    let ray_dir_ws = uv_to_ray_direction(in.uv);
    let world_pos = get_aerial_origin(in.uv);
    let r = length(world_pos);
    let up = normalize(world_pos);
    let mu = dot(ray_dir_ws, up);
    let max_samples = settings.sky_max_samples;
    let should_raymarch = settings.rendering_method == 1u;

    var transmittance: vec3<f32>;
    var inscattering: vec3<f32>;

    let sun_radiance = sample_sun_radiance(ray_dir_ws);

    if depth == 0.0 {
        let ray_dir_as = direction_world_to_atmosphere(ray_dir_ws);
        transmittance = sample_transmittance_lut(r, mu);
        inscattering = sample_sky_view_lut(r, ray_dir_as);
        if should_raymarch {
            let t_max = max_atmosphere_distance(r, mu);
            let result = raymarch_atmosphere(world_pos, ray_dir_ws, t_max, max_samples, in.uv, true);
            inscattering = result.inscattering;
            transmittance = result.transmittance;
        }
        let sky_clouds = shade_sky_clouds(world_pos, r, ray_dir_ws, inscattering, sun_radiance, transmittance);
        inscattering = sky_clouds.rgb;
        transmittance *= sky_clouds.a;
    } else {
        let t = ndc_to_camera_dist(vec3(uv_to_ndc(in.uv), depth));
        if should_raymarch {
            let result = raymarch_atmosphere(world_pos, ray_dir_ws, t, max_samples, in.uv, false);
            inscattering = result.inscattering;
            transmittance = result.transmittance;
        } else {
            let column = sample_aerial_view_lut(in.uv, t, r, mu);
            inscattering = column.inscattering;
            transmittance = column.transmittance;
        }
    }

    // exposure compensation
    inscattering *= view.exposure;
    
#ifdef DUAL_SOURCE_BLENDING
    return RenderSkyOutput(vec4(inscattering, 0.0), vec4(transmittance, 1.0));
#else
    let mean_transmittance = (transmittance.r + transmittance.g + transmittance.b) / 3.0;
    return RenderSkyOutput(vec4(inscattering, mean_transmittance));
#endif
    
}
