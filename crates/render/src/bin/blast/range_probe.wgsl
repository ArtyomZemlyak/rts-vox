// GPU compute HDR cubemap sky-probe synthesis for Bevy's IBL filter pipeline.
// Self-contained WGSL: zero #import directives, zero shader defs, zero signed %,
// guarded vector normalizations, 1/16 sampled textures, 0/8 storage buffers.

struct RangeProbeUniform {
    sun: vec4<f32>,            // xyz = sun direction, w = sun strength
    key_rgb: vec4<f32>,        // rgb = key linear RGB, w = inverse exposure/ibl scale
    sky_fill: vec4<f32>,       // rgb = sky fill linear RGB, w = clear-sky dome gain
    sky_up: vec4<f32>,         // rgb = cosine-weighted upward sky integral, w = dome dusk factor
    transmitted: vec4<f32>,    // rgb = transmitted direct sun irradiance, w = sun altitude (asin)
    overcast_slate: vec4<f32>, // rgb = overcast deck slate tint, w = overcast sky luma
    params: vec4<f32>,         // x = cubemap face size, y = mode (0=clear/dusk, 1=overcast), z/w = reserved
    sky_sh: array<vec4<f32>, 7>,
};

@group(0) @binding(0) var<uniform> u: RangeProbeUniform;
@group(0) @binding(1) var range_sky_tex: texture_2d<f32>;
@group(0) @binding(2) var sky_sampler: sampler;
@group(0) @binding(3) var out_cube: texture_storage_2d_array<rgba16float, write>;

const FRAC_PI_2: f32 = 1.57079632679;
const INV_TAU: f32 = 0.15915494309;
const INV_FRAC_PI_2: f32 = 0.63661977237;

fn safe_direction(v: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if len_sq > 1e-12 {
        return v * inverseSqrt(len_sq);
    }
    return vec3<f32>(0.0, 1.0, 0.0);
}

fn smooth_range(low: f32, high: f32, t: f32) -> f32 {
    let x = clamp((t - low) / max(high - low, 1e-6), 0.0, 1.0);
    return x * x * (3.0 - 2.0 * x);
}

fn cube_direction(face: u32, cu: f32, cv: f32) -> vec3<f32> {
    var d = vec3<f32>(0.0, 1.0, 0.0);
    if face == 0u {
        d = vec3<f32>(1.0, -cv, cu);
    } else if face == 1u {
        d = vec3<f32>(-1.0, -cv, -cu);
    } else if face == 2u {
        d = vec3<f32>(cu, 1.0, -cv);
    } else if face == 3u {
        d = vec3<f32>(cu, -1.0, cv);
    } else if face == 4u {
        d = vec3<f32>(cu, -cv, -1.0);
    } else {
        d = vec3<f32>(-cu, -cv, 1.0);
    }
    return safe_direction(d);
}

fn eval_sky_sh(n: vec3<f32>) -> vec3<f32> {
    let v = vec4<f32>(n, 1.0);
    let q = vec4<f32>(n.x * n.y, n.y * n.z, n.z * n.z, n.z * n.x);
    let c1 = n.x * n.x - n.y * n.y;
    let r = dot(u.sky_sh[0], v) + dot(u.sky_sh[3], q) + u.sky_sh[6].x * c1;
    let g = dot(u.sky_sh[1], v) + dot(u.sky_sh[4], q) + u.sky_sh[6].y * c1;
    let b = dot(u.sky_sh[2], v) + dot(u.sky_sh[5], q) + u.sky_sh[6].z * c1;
    return max(vec3<f32>(r, g, b), vec3<f32>(0.0));
}

// Clear-sky light is cooler out of the solar aureole. Preserve each ray's
// luminance before the diffuse and glossy filters. No offsets at black.
fn open_sky_rgb(light: vec3<f32>, height: f32, blue: f32, dusk: f32, halo: f32) -> vec3<f32> {
    let daylight = vec3<f32>(0.52, 1.035, 1.61);
    let twilight = vec3<f32>(0.48, 1.07, 1.72);
    let shift = light * mix(daylight, twilight, dusk);
    let y = vec3<f32>(0.2126, 0.7152, 0.0722);
    let balanced = shift * (dot(light, y) / max(dot(shift, y), 1e-8));
    let clear = max(blue, 0.0);
    let gain = (1.0 - 0.94 * halo) * (0.44 + 0.56 * smoothstep(0.07, 0.62, height));
    return mix(light, balanced, gain * (1.0 - 0.48 * clear * clear));
}

fn dome_upper(rd: vec3<f32>) -> vec3<f32> {
    let sun = u.sun.xyz;
    let azimuth = atan2(rd.x * sun.z - rd.z * sun.x, rd.x * sun.x + rd.z * sun.z);
    let e = asin(clamp(rd.y, 0.0, 1.0));
    let k = u.transmitted.w;
    let lat = select(
        0.660 * e / max(k, 1e-5),
        0.660 + (FRAC_PI_2 - 0.660) * (e - k) / max(FRAC_PI_2 - k, 1e-5),
        e > k,
    );
    let uv = vec2<f32>(
        fract(0.59949 + azimuth * INV_TAU),
        clamp(1.0 - lat * INV_FRAC_PI_2, 0.0005, 0.9995),
    );
    let sample_rg = textureSampleLevel(range_sky_tex, sky_sampler, uv, 0.0).rg;
    let light = exp2(sample_rg.x * 6.0 - 4.0);
    let blue = clamp((0.505 - sample_rg.y) * 4.5, -0.23, 1.0);
    let sky = vec3<f32>(1.0 - 0.69 * blue, 1.0 - 0.12 * blue, 1.0 + 1.33 * blue) * light;
    let dusk = u.sky_up.w;
    let tint = mix(
        vec3<f32>(1.08, 1.04, 1.0),
        vec3<f32>(1.42, 0.76, 0.57),
        dusk * (1.0 - clamp(blue, 0.0, 1.0)),
    );
    let cos_sun = clamp(dot(rd, sun), 0.0, 1.0);
    let c2 = cos_sun * cos_sun;
    let c4 = c2 * c2;
    let c8 = c4 * c4;
    let haze = c8 * c8;
    let light_rgb = sky * tint * (1.92 - 0.79 * dusk) + vec3<f32>(1.6, 0.58, 0.17) * dusk * haze;
    return open_sky_rgb(light_rgb, rd.y, blue, dusk, haze);
}

fn clear_horizon(d: vec3<f32>) -> vec3<f32> {
    let sun = u.sun.xyz;
    let dir = safe_direction(vec3<f32>(d.x, 0.14, d.z));
    let sh = eval_sky_sh(dir);
    let dusk = 1.0 - smooth_range(0.16, 0.36, sun.y);
    let cos_s = dot(dir, sun);
    let b1 = clamp(cos_s * 0.5 + 0.5, 0.0, 1.0);
    let broad = b1 * b1 * b1;
    let t1 = max(cos_s, 0.0);
    let t2 = t1 * t1;
    let t4 = t2 * t2;
    let tight = t4 * t4;
    let haze = mix(vec3<f32>(0.075, 0.082, 0.095), vec3<f32>(0.135, 0.088, 0.062), dusk);
    let mie = (0.22 + 0.06 * dusk) * broad + (0.38 + 0.10 * dusk) * tight;
    return sh * (2.12 + 0.40 * smooth_range(0.14, 0.45, sun.y))
        + haze
        + u.key_rgb.rgb * (mie * clamp(u.sun.w / 3.0, 0.35, 1.35));
}

fn terrain_bounce(d: vec3<f32>) -> vec3<f32> {
    let n = safe_direction(vec3<f32>(-d.x * 0.86, 1.0, -d.z * 0.86));
    let up = 0.5 + 0.5 * n.y;
    return vec3<f32>(0.21, 0.177, 0.141)
        * (u.transmitted.rgb * max(dot(n, u.sun.xyz), 0.0) + u.sky_up.rgb * up);
}

fn overcast_glow(cos_sun: f32, atten: f32) -> vec3<f32> {
    let half_c = clamp(0.5 * cos_sun + 0.5, 0.0, 1.0);
    let broad = half_c * half_c;
    let core = broad * broad * half_c;
    return u.key_rgb.rgb * (u.overcast_slate.w * (0.15 * broad + 0.11 * core) * atten);
}

fn overcast_radiance(d: vec3<f32>) -> vec3<f32> {
    let sun = u.sun.xyz;
    if d.y >= 0.0 {
        let y = max(d.y, 0.0);
        let elev = y * (1.35 - 0.35 * y);
        let layer = 1.0 + 0.028 * sin(d.x * 1.7 + d.z * 1.3) * y * (1.0 - 0.35 * y);
        let deck = u.overcast_slate.rgb * (1.34 + 0.54 * elev) * layer;
        let atten = 0.65 + 0.35 * smooth_range(0.0, 0.35, y);
        return deck + overcast_glow(clamp(dot(d, sun), -1.0, 1.0), atten);
    }
    let n = safe_direction(vec3<f32>(-d.x * 0.65, 1.0, -d.z * 0.65));
    let up = 0.5 + 0.5 * n.y;
    let bounce_tint = vec3<f32>(0.22, 0.22, 0.21);
    let base_bounce = u.sky_fill.rgb * bounce_tint * (1.15 + 0.45 * max(sun.y, 0.0));
    let slope_return = bounce_tint
        * (u.sky_up.rgb * (0.38 * up) + u.transmitted.rgb * max(dot(n, sun), 0.0));
    let h_cos = clamp(d.x * sun.x + d.z * sun.z, -1.0, 1.0);
    let horizon_at = u.overcast_slate.rgb * 1.34 + overcast_glow(h_cos, 0.65);
    return mix(base_bounce + slope_return, horizon_at, 1.0 - smooth_range(0.0, 0.65, -d.y));
}

@compute @workgroup_size(8, 8, 1)
fn synthesize_probe(@builtin(global_invocation_id) id: vec3<u32>) {
    let size_u = u32(u.params.x);
    if id.x >= size_u || id.y >= size_u || id.z >= 6u {
        return;
    }
    let inv_size = 1.0 / max(u.params.x, 1.0);
    let cu = (2.0 * f32(id.x) + 1.0) * inv_size - 1.0;
    let cv = (2.0 * f32(id.y) + 1.0) * inv_size - 1.0;
    let d = cube_direction(id.z, cu, cv);

    var radiance = vec3<f32>(0.0);
    if u.params.y > 0.5 {
        radiance = overcast_radiance(d);
    } else {
        let gain = u.sky_fill.w;
        if d.y < 0.0 {
            let ground = terrain_bounce(d);
            radiance = mix(ground, clear_horizon(d), exp(7.0 * d.y));
        } else if d.y < 0.094 {
            radiance = mix(clear_horizon(d), dome_upper(d) * gain, smooth_range(0.0, 0.094, d.y));
        } else {
            radiance = dome_upper(d) * gain;
        }
    }

    let scaled = clamp(radiance * u.key_rgb.w, vec3<f32>(0.0), vec3<f32>(65504.0));
    textureStore(out_cube, vec2<i32>(id.xy), i32(id.z), vec4<f32>(scaled, 1.0));
}
