// Cloud-Synced Volumetric Valley Mist & God-Rays:
// 1) Half-resolution temporal raymarch compute pass (16 steps, IGN jitter,
//    exponential valley height-mist, exact clouds.rs cloud-shadow sync,
//    dual-lobe Henyey-Greenstein forward scattering, temporal disocclusion clamp).
// 2) Full-resolution depth-aware 4-tap bilateral upsample & HDR composite pass.
// Shared shadow declarations from mesh_shadows.wgsl: zero #import directives, zero shader defs, zero signed %,
// guarded normalizations, <= 7/16 sampled textures, 0/8 storage buffers.

struct VolumetricMistUniform {
    world_from_clip: mat4x4<f32>,
    prev_clip_from_world: mat4x4<f32>,
    camera: vec4<f32>,       // xyz = camera world pos (dm), w = sim_time_s
    forward: vec4<f32>,      // xyz = view depth axis for shadow cascades, w = wet response
    sun: vec4<f32>,          // xyz = sun dir, w = sun strength
    key_rgb: vec4<f32>,      // rgb = direct sun linear RGB, w = cloud shadow amp
    sky: vec4<f32>,          // rgb = sky fill linear RGB, w = haze density
    cloud_pivot: vec4<f32>,  // xyz = cloud projector pivot (dm), w = cloud contrast [0..1]
    valley_cfg: vec4<f32>,   // x = valley datum y (dm), y = scale height (dm), z = wisp amp, w = is_ortho
    march_cfg: vec4<f32>,    // x = max_march_dist (dm), y = near_clear_dist (dm), z = full_w, w = full_h
    mist_cfg: vec4<f32>,     // x = base_density, y = max_opacity, z = enabled (0/1), w = readability_scale
    scatter_cfg: vec4<f32>,  // x = hg_g, y = god_ray_gain, z = ambient_gain, w = sun_vis_scale
    temporal_cfg: vec4<f32>, // x = history_valid (0/1), y = blend_alpha, z = jitter_frame, w = world quality / map profile
    basin_uv: vec4<f32>,     // inverse field extent in dm, then actual map size
};

@group(0) @binding(0) var<uniform> u: VolumetricMistUniform;
@group(0) @binding(1) var view_depth: texture_depth_2d;
@group(0) @binding(2) var prev_mist: texture_2d<f32>;
@group(0) @binding(3) var prev_depth: texture_2d<f32>;
@group(0) @binding(4) var cloud_deck: texture_2d<f32>;
@group(0) @binding(5) var linear_clamp: sampler;
@group(0) @binding(6) var out_mist: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var out_depth: texture_storage_2d<r32float, write>;
@group(0) @binding(8) var basin_tex: texture_2d<f32>;

@group(0) @binding(12) var scene_tex: texture_2d<f32>;
@group(0) @binding(13) var up_view_depth: texture_depth_2d;
@group(0) @binding(14) var mist_half: texture_2d<f32>;
@group(0) @binding(15) var depth_half: texture_2d<f32>;
@group(0) @binding(16) var<uniform> up_u: VolumetricMistUniform;

const PI: f32 = 3.14159265359;
const BASIN_SCALE: f32 = 0.47;
const CLOUD_PERIOD_INV: f32 = 1.0 / 13600.0;

// The last section of an orthographic ray stays on the terrain, even
// if foreground summits force the near plane behind the camera. Debris
// in front of the optical cutoff must not receive the column behind it.
fn layer_interval(range: vec2<f32>, distance: f32, tactical: bool) -> vec2<f32> {
    let stop = select(min(distance, range.x), distance, tactical);
    let anchor = max(stop - range.x, range.y);
    return vec2(max(select(range.y, anchor, tactical), 0.0), stop);
}

// Perspective reverse Z is reciprocal in distance. Under parallel
// projection use world distance in units of two atmospheric scale heights.
// The factor of 0.2 bounds the width for nearly horizontal rays.
fn depth_error(a: f32, b: f32, ortho_gain: f32) -> f32 {
    let delta = abs(a - b);
    return select(delta / max(max(a, b), 1e-6), delta * ortho_gain, ortho_gain > 0.0);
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

fn hash2_mist(q: vec2<i32>) -> f32 {
    var h = bitcast<u32>(q.x) * 374761393u + bitcast<u32>(q.y) * 668265263u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 65535u) * (1.0 / 65535.0);
}

fn mist_noise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let w = f * f * (vec2<f32>(3.0) - 2.0 * f);
    let a = hash2_mist(i);
    let b = hash2_mist(i + vec2<i32>(1, 0));
    let c = hash2_mist(i + vec2<i32>(0, 1));
    let d = hash2_mist(i + vec2<i32>(1, 1));
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

// Interleaved gradient noise (blue-noise-like high-frequency spatial dithering)
// animated temporally with R2 low-discrepancy shift; zero modulo ops.
fn spatio_temporal_jitter(px: vec2<i32>, frame: f32) -> f32 {
    let p = vec2<f32>(px) + vec2<f32>(5.588238 * frame, 5.588238 * frame);
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Henyey-Greenstein phase function normalized so isotropic scattering = 1.0.
fn hg_phase_norm(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 0.002);
    return (1.0 - g2) / (denom * sqrt(denom));
}

// Exact mirror of `projected_sun` in `world_irradiance.wgsl` and `clouds.rs`
// so volumetric sun shafts stay 100% locked to projected ground cloud shadows.
fn cloud_transmission_at(pos: vec3<f32>, sun: vec3<f32>) -> f32 {
    if u.cloud_pivot.w <= 0.005 || sun.y <= 0.06 {
        return 1.0;
    }
    let az = safe_dir2(sun.xz);
    let right = vec2<f32>(az.y, -az.x);
    let pivot = u.cloud_pivot.xz + vec2<f32>(21.0, 12.0) * u.camera.w;
    let q = pos.xz - pivot - sun.xz * ((pos.y - u.cloud_pivot.y) / max(sun.y, 0.08));
    let uv = fract(vec2<f32>(0.5) - vec2<f32>(dot(q, right), dot(q, az)) * CLOUD_PERIOD_INV);
    let raw = textureSampleLevel(cloud_deck, linear_clamp, uv, 0.0).r;
    // Deepen sun-shaft contrast cleanly between open sky gaps and cloud banks.
    let shaped = smoothstep(0.32, 0.96, raw);
    return mix(1.0, 0.12 + 0.88 * shaped, u.cloud_pivot.w);
}

// Match the sun that illuminates the terrain. No density or colour is
// stored in shadow depth. Other lights and unshadowed skies stay intact.
fn valley_light(sun: vec3<f32>) -> u32 {
    let count = min(mesh_lights.n_directional_lights, $DIRECTIONALu);
    for (var i = 0u; i < count; i++) {
        let light = &mesh_lights.directional_lights[i];
        if ((*light).flags & 1u) != 0u && (*light).num_cascades != 0u
            && dot((*light).direction_to_light, sun) > 0.99 {
            return i;
        }
    }
    return $DIRECTIONALu;
}

// The same directional array contains mesh casters and the current
// terrain silhouette injected by terrain_cast. A sample just inside a
// cascade edge can share its footprint with the next larger cascade.
fn valley_visibility(light_id: u32, pos: vec3<f32>) -> f32 {
    let light = &mesh_lights.directional_lights[light_id];
    let count = min((*light).num_cascades, $CASCADESu);
    let z = dot(pos - u.camera.xyz, u.forward.xyz);
    var left = 1.0;
    var blocked = 0.0;
    for (var i = 0u; i < count; i++) {
        let c = &(*light).cascades[i];
        let far = (*c).far_bound;
        if z >= far { continue; }
        let layer = (*light).depth_texture_base_index + i;
        if layer >= textureNumLayers(mesh_shadow_maps) { break; }
        let bias = (*light).direction_to_light * max((*light).shadow_depth_bias, 0.0);
        let clip = (*c).clip_from_world * vec4<f32>(pos + bias, 1.0);
        if clip.w <= 0.0 { continue; }
        let q = clip.xyz / clip.w;
        let uv = q.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
        let edge = min(uv, 1.0 - uv);
        let pad = min(min(edge.x, edge.y), min(q.z, 1.0 - q.z));
        if pad <= 0.0 { continue; }
        let blend = select(clamp((*light).cascades_overlap_proportion, 0.0, 0.12),
                           0.08, i + 1u == count);
        let weight = smoothstep(0.0, 0.007, pad) *
            smoothstep(0.0, max(0.001, far * blend), far - z);
        let lit = textureSampleCompareLevel(
            mesh_shadow_maps, mesh_shadow_sampler, uv, i32(layer), q.z);
        blocked += left * weight * (1.0 - lit);
        left *= 1.0 - weight;
        if left <= 0.002 { break; }
    }
    return clamp(1.0 - blocked, 0.0, 1.0);
}

// The depth integral of exp(-max(h, 0)) with a constant continuation
// below the basin datum. h is dimensionless. Using endpoint densities
// directly would darken ridges too much at a grazing camera angle.
fn basin_column(h0: f32, h1: f32) -> f32 {
    let a = min(h0, h1);
    let b = max(h0, h1);
    let span = b - a;
    if span < 0.006 {
        return exp(-max(0.0, 0.5 * (a + b)));
    }
    let below = min(b, 0.0) - min(a, 0.0);
    let above = exp(-max(a, 0.0)) - exp(-max(b, 0.0));
    return clamp((below + above) / span, 0.0, 1.0);
}

// Sample equal amounts of the exponential profile along a perspective ray.
// Below the valley datum density is constant. Above it the inverse of the
// integrated column is logarithmic. Reflect the CDF for a descending ray.
struct MistPath {
    density: f32,
    mass: f32,
    flat: f32,
    bottom_inv: f32,
    slope_inv: f32,
    down: bool,
};

fn mist_path(h0: f32, h1: f32) -> MistPath {
    let a = min(h0, h1);
    let b = max(h0, h1);
    let span = b - a;
    let column = basin_column(a, b);
    let flat = min(0.0, b) - min(0.0, a);
    let mapped = span > 0.006 && b > 0.0 && a < 12.0;
    return MistPath(column, column * span, flat, exp(clamp(a, 0.0, 12.0)),
        select(0.0, 1.0 / max(span, 1e-6), mapped), h0 > h1);
}

fn mist_fraction(path: MistPath, q: f32) -> f32 {
    if path.slope_inv == 0.0 {
        return q;
    }
    let mass = select(q, 1.0 - q, path.down) * path.mass;
    let upper = max(0.0, mass - path.flat) * path.bottom_inv;
    let extent = min(path.flat, mass) - log(max(1e-8, 1.0 - upper));
    let f = clamp(extent * path.slope_inv, 0.0, 1.0);
    return select(f, 1.0 - f, path.down);
}

// The middle layer contributes to the same optical depth in both passes.
fn mineral_tau(altitude: f32, direction: f32, distance: f32, sun_y: f32) -> f32 {
    let start = 780.0;
    let finish = clamp(distance, start, 28500.0);
    let y0 = altitude / 1790.0;
    let dy = direction / 1790.0;
    let column = basin_column(y0 + dy * start, y0 + dy * finish);
    let tilt = 1.0 - smoothstep(0.24, 0.81, abs(direction));
    let dusk = 1.0 - smoothstep(0.19, 0.41, sun_y);
    let depth = (finish - start) * column * mix(0.35, 1.0, tilt);
    return depth * mix(0.000024, 0.000032, dusk);
}

// The dry component is regional dust. Only the low, moisture-bearing
// layer follows the survey. Fade to the old profile at the edge so the
// extended ridges do not show the playable rectangle.
// x = local density factor. y = moisture column toward the sun before
// applying elevation and extinction. A zero response keeps the original
// density expression, including its evaluation order.
fn valley_factor(water: f32, altitude: f32, wisp: vec2<f32>, sun: vec3<f32>, key: vec3<f32>,
    response: f32, sun_inv_h: f32) -> vec2<f32> {
    // Bracket sin(elevation) for the site's two baked sun directions.
    let dusk = 1.0 - smoothstep(0.243, 0.433, sun.y);
    let rain = smoothstep(0.01, 0.06, key.b - key.r);
    // Moist air stays below a moving inversion. The regional haze keeps
    // its original vertical profile. Break the wet layer above the crowns
    // so distant faces seen over the water retain their relief.
    let curl = dot(wisp - vec2(0.5), vec2(0.62, 0.38));
    let ceiling = mix(66.0, 78.0, dusk) + 80.0 * curl;
    let layer = 1.0 - smoothstep(ceiling - 38.0, ceiling + 38.0, altitude);
    let concentration = mix(4.85, 6.4, dusk) + 0.9 * rain;
    let moisture = smoothstep(7.0 / 255.0, 202.0 / 255.0, water);
    if response <= 0.0 {
        return vec2(0.35 + (0.18 + concentration * layer) * moisture, 0.0);
    }
    // Bank coverage is a source proxy, not an unbounded droplet count.
    // Keep the weak-source slope. Only the wet fraction below the
    // inversion saturates. Above it regional haze is unchanged.
    let source = concentration * moisture;
    let wet = source / (1.0 + response * source);
    let density = 0.35 + 0.18 * moisture + wet * layer;
    if sun_inv_h <= 0.0 || wet <= 0.0 || layer <= 0.0 {
        return vec2(density, 0.0);
    }
    // Exact vertical integral of the smooth inversion at this sample:
    // full column below the lower shoulder plus the cubic's remaining area.
    // Locally plane-parallel approximation, no second march or texture tap.
    let bottom = ceiling - 38.0;
    let t = clamp((altitude - bottom) / 76.0, 0.0, 1.0);
    let r = 1.0 - t;
    let height = max(bottom - altitude, 0.0) + 38.0 * r * r * r * (1.0 + t);
    // Midpoint estimate of the slowly varying exponential. Reciprocal
    // quadratic matches exp(-h) up to second order at the valley floor.
    let h = max(0.0, altitude + 0.5 * height) * sun_inv_h;
    let column = wet * height / (1.0 + h * (1.0 + 0.5 * h));
    return vec2(density, column);
}

fn valley_weight(p: vec2<f32>, uv: vec4<f32>) -> f32 {
    let edge = min(p, uv.zw - p);
    return smoothstep(0.0, 248.0, min(edge.x, edge.y));
}

fn local_mist(pos: vec3<f32>, wisp: vec2<f32>, uv: vec4<f32>, datum: f32,
    sun: vec3<f32>, key: vec3<f32>, response: f32, sun_inv_h: f32) -> vec2<f32> {
    let regional = vec2(1.0, 0.0);
    if uv.x <= 0.0 { return regional; }
    let edge = valley_weight(pos.xz, uv);
    if edge <= 0.0 { return regional; }
    let offset = (wisp - vec2(0.5)) * 49.0;
    let water = textureSampleLevel(basin_tex, linear_clamp, (pos.xz + offset) * uv.xy, 0.0).r;
    let local = valley_factor(water, pos.y - datum, wisp, sun, key, response, sun_inv_h);
    return vec2(mix(1.0, local.x, edge), local.y * edge);
}

// The march and the exposure meter use the same 8x8 group of 2x2 footprints.
// One signed exposure stop per slice. The range dimension suppresses halos
// where a bright field meets the dark side of a vehicle. No history or
// screen average is carried across a camera cut or a flash.
@group(0) @binding(17) var meter_store: texture_storage_3d<rgba16float, write>;
@group(0) @binding(18) var meter_grid: texture_3d<f32>;

const METER_ZERO: f32 = -4.;
const LUMA: vec3<f32> = vec3(.2126, .7152, .0722);
var<workgroup> log_rows: array<vec2<f32>, 64>;
var<workgroup> log_bins: array<vec4<f32>, 64>;

fn meter_tile(group: vec2<u32>, lane: vec2<u32>, fp: vec2<i32>, valid: bool, d: f32) {
    // All lanes (including partial edge tiles) reach both barriers.
    let index = lane.y * 8u + lane.x;
    let dims = vec2<f32>(textureDimensions(scene_tex));
    let uv = (vec2<f32>(fp) + vec2(1.)) / dims;
    let luma = dot(textureSampleLevel(scene_tex, linear_clamp, uv, 0.).rgb, LUMA);
    let useful = valid && d > 0. && luma > .00002 && luma < 6.;
    let value = select(.18, luma, useful);
    let ev = clamp(log2(value / .18), -7., 4.);
    log_rows[index] = vec2(ev, select(0., 1., useful));
    workgroupBarrier();

    // Each lane splats one row into one range slice. Moments are relative
    // to the slice to retain half-float precision near black.
    let centre = METER_ZERO + f32(lane.x);
    var row = vec4(0.);
    for (var i = 0u; i < 8u; i++) {
        let other = log_rows[lane.y * 8u + i];
        let r = other.x - centre;
        let k = 1. / (1. + .53 * r * r);
        let w = k * k * other.y;
        row += vec4(r*w, w, r*r*w, other.y);
    }
    log_bins[index] = row;
    workgroupBarrier();

    if lane.y == 0u {
        var tile = vec4(0.);
        for (var i = 0u; i < 8u; i++) {
            tile += log_bins[i * 8u + lane.x];
        }
        // Restore absolute EV moments before trilinear interpolation.
        tile.z += 2. * centre * tile.x + centre * centre * tile.y;
        tile.x += centre * tile.y;
        textureStore(meter_store, vec3<i32>(vec3(group, lane.x)), tile * (1. / 64.));
    }
}

@compute @workgroup_size(8, 8, 1)
fn raymarch_mist(@builtin(global_invocation_id) id: vec3<u32>,
                 @builtin(local_invocation_id) lane: vec3<u32>,
                 @builtin(workgroup_id) group: vec3<u32>) {
    let half_dims = vec2<i32>(textureDimensions(out_mist));
    let hp = vec2<i32>(i32(id.x), i32(id.y));
    let valid = all(hp < half_dims);
    let full_dims = vec2<i32>(textureDimensions(view_depth));
    let fp = clamp(hp * 2, vec2<i32>(0), full_dims - vec2<i32>(1));
    let d_cur = textureLoad(view_depth, fp, 0);
    if u.temporal_cfg.w > 1.5 {
        meter_tile(group.xy, lane.xy, fp, valid, d_cur);
    }
    if !valid { return; }

    if u.mist_cfg.z < 0.5 || u.mist_cfg.x <= 1e-7 {
        textureStore(out_mist, hp, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        textureStore(out_depth, hp, vec4<f32>(d_cur, 0.0, 0.0, 0.0));
        return;
    }

    let full_f = max(vec2<f32>(full_dims), vec2<f32>(1.0));
    let uv = (vec2<f32>(fp) + vec2<f32>(0.5)) / full_f;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near_h = u.world_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    let mid_h = u.world_from_clip * vec4<f32>(ndc, 0.5, 1.0);
    let origin = near_h.xyz / max(abs(near_h.w), 1e-6);
    let rd = safe_dir3(mid_h.xyz / max(abs(mid_h.w), 1e-6) - origin);
    // Negative near must neither move the air column nor shift a sky
    // history sample. Project every parallel ray onto the real eye plane.
    let ro = select(origin, origin + rd * dot(u.camera.xyz - origin, rd), u.valley_cfg.w > 0.5);

    let max_march = max(u.march_cfg.x, 100.0);
    let is_sky = d_cur <= 0.0;
    var t_surf = max_march;
    var surf_world = ro + rd * max_march;
    if !is_sky {
        let hit_h = u.world_from_clip * vec4<f32>(ndc, d_cur, 1.0);
        surf_world = hit_h.xyz / max(abs(hit_h.w), 1e-6);
        t_surf = max(0.0, dot(surf_world - ro, rd));
    }

    let basin = u.temporal_cfg.w > 1.5 && u.valley_cfg.w < 0.5;
    let field = u.temporal_cfg.w > 1.5;
    let tactical = field && !basin;
    let limits = layer_interval(vec2(max_march, u.march_cfg.y), t_surf, tactical);
    let t_start = limits.x;
    let t_end = select(limits.y, 0.0, tactical && is_sky);

    var inscatter = vec3<f32>(0.0);
    var transmittance = 1.0;

    if t_end > t_start + 2.0 {
        let steps = 16u;
        let ds = (t_end - t_start) / f32(steps);
        let jitter = spatio_temporal_jitter(hp, u.temporal_cfg.z);
        let sun = safe_dir3(u.sun.xyz);
        var sun_id = $DIRECTIONALu;
        if field && u.scatter_cfg.w > 0.0 {
            sun_id = valley_light(sun);
        }
        let cos_theta = dot(rd, sun);
        let hg_fwd = hg_phase_norm(cos_theta, clamp(u.scatter_cfg.x, 0.05, 0.88));
        let hg_broad = hg_phase_norm(cos_theta, 0.22);
        let phase = mix(hg_broad, hg_fwd, 0.64);

        let valley_y = u.valley_cfg.x;
        let inv_scale_h = 1.0 / max(u.valley_cfg.y, 12.0);
        let wisp_amp = u.valley_cfg.z;
        let base_sigma = u.mist_cfg.x * u.mist_cfg.w * select(1.0, BASIN_SCALE, field);
        // Only direct sunlight travels down through the additional moist
        // layer. Both legs use the same extinction and scale height.
        let incident = u.forward.w > 0.0 && u.scatter_cfg.w > 0.0;
        let sun_inv_h = select(0.0, inv_scale_h, incident);
        let sun_sigma = base_sigma / max(sun.y, 0.08);
        let sun_color = u.key_rgb.rgb * (u.sun.w * u.scatter_cfg.w * u.scatter_cfg.y);
        let sky_color = u.sky.rgb * u.scatter_cfg.z;
        let drift = vec2<f32>(0.009, 0.005) * u.camera.w;

        var path: MistPath;
        if field {
            let altitude = ro.y - valley_y;
            path = mist_path((altitude + t_start * rd.y) * inv_scale_h,
                (altitude + t_end * rd.y) * inv_scale_h);
        }
        for (var k = 0u; k < steps; k = k + 1u) {
            let q = f32(k) + jitter;
            var t = t_start + q * ds;
            var h_falloff = path.density;
            if field {
                t = mix(t_start, t_end, mist_fraction(path, q / f32(steps)));
            } else {
                h_falloff = exp(-max(ro.y + rd.y * t - valley_y, 0.0) * inv_scale_h);
            }
            let pos = ro + rd * t;

            // Soft organic valley mist wisps (drifting gently on sim time).
            let n1 = mist_noise(pos.xz * 0.0017 + drift);
            let n2 = mist_noise(pos.xz * 0.0041 - drift * 0.7);
            let wisp = 1.0 + wisp_amp * ((n1 * 0.65 + n2 * 0.35) - 0.5);
            let medium = local_mist(pos, vec2(n1, n2), u.basin_uv, valley_y, sun,
                u.key_rgb.rgb, u.forward.w, sun_inv_h);
            let sigma_t = max(base_sigma * h_falloff * wisp * medium.x, 0.0);
            if sigma_t <= 1e-7 {
                continue;
            }

            let cloud_vis = cloud_transmission_at(pos, sun);
            // Deep valley hollows below datum receive softer indirect fill vs sunlit shafts.
            let ridge_vis = smoothstep(-28.0, 26.0, pos.y - valley_y);
            let step_tau = sigma_t * ds;
            var sunlight = cloud_vis * (0.35 + 0.65 * ridge_vis);
            // Negligible optical weight at high altitude. Only the direct
            // source term can be blocked. Never attenuate sky or extinction.
            if sun_id < $DIRECTIONALu && step_tau > 0.000035 {
                sunlight *= valley_visibility(sun_id, pos);
            }
            if incident && medium.y > 0.0 {
                // Beer-Lambert on the incident leg. The eye leg below
                // already integrates extinction over its own path.
                let solar_tau = sun_sigma * medium.y * wisp;
                sunlight *= exp(-solar_tau);
            }
            let direct_light = sun_color * (sunlight * phase);

            let step_tr = exp(-step_tau);
            inscatter += transmittance * (direct_light + sky_color) * (1.0 - step_tr);
            transmittance *= step_tr;
            if transmittance < 0.08 {
                break;
            }
        }
    }

    // The thin mineral layer is local to the Proving Ground. Integrate it
    // through the whole valley, independently of the 16 close fog samples.
    // The sky LUT still supplies the molecular atmosphere and sky colour.
    if basin && !is_sky && t_surf > 780.0 {
        let diffuse_tr = exp(-mineral_tau(ro.y - u.valley_cfg.x, rd.y, t_surf, u.sun.y));
        let facing = max(dot(rd, safe_dir3(u.sun.xyz)), 0.0);
        let glint = facing * facing;
        let air = u.sky.rgb * vec3(0.76, 0.83, 0.93)
            + u.key_rgb.rgb * (0.024 + 0.11 * glint * glint) * u.scatter_cfg.w;
        inscatter += transmittance * (1.0 - diffuse_tr) * air;
        transmittance *= diffuse_tr;
    }

    // Enforce tactical readability opacity cap so silhouettes stay crisp.
    let min_trans = clamp(1.0 - u.mist_cfg.y, 0.25, 1.0);
    if transmittance < min_trans {
        let orig_op = max(1.0 - transmittance, 1e-5);
        let cap_op = 1.0 - min_trans;
        inscatter *= cap_op / orig_op;
        transmittance = min_trans;
    }

    var curr = vec4<f32>(max(inscatter, vec3<f32>(0.0)), clamp(transmittance, 0.0, 1.0));

    // Temporal reprojection with depth-disocclusion rejection & anti-ghost clamp.
    if u.temporal_cfg.x > 0.5 {
        let prev_clip = u.prev_clip_from_world * vec4<f32>(surf_world, 1.0);
        if prev_clip.w > 0.001 {
            let prev_ndc = prev_clip.xyz / prev_clip.w;
            let prev_uv = prev_ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
            if all(prev_uv >= vec2<f32>(0.002)) && all(prev_uv <= vec2<f32>(0.998)) {
                // Full-res depth is sampled at fp = 2 * hp (uv * full_f = 2 * hp + 0.5),
                // so half-res texel centers lie at (prev_uv * full_f * 0.5 + 0.25) / half_dims.
                let prev_half_pos = prev_uv * full_f * 0.5 + vec2<f32>(0.25);
                let ref_d = select(prev_ndc.z, 0.0, is_sky);
                var gain = 0.0;
                if u.valley_cfg.w > 0.5 {
                    // Inverse of the previous projected depth slope. Use
                    // the previous clip so that a camera cut doesn't alter
                    // the units of the stored sample.
                    let m = u.prev_clip_from_world;
                    let z = vec3(m[0].z, m[1].z, m[2].z);
                    let slope2 = max(dot(z,z), 1e-16);
                    gain = max(abs(z.y), 0.2 * sqrt(slope2)) /
                        (slope2 * 2.0 * max(u.valley_cfg.y, 12.0));
                }
                // The four history colours need the same four depth tests.
                // One nearest depth cannot validate bilinear colour at a
                // silhouette. Give rejected samples back to the current ray.
                let origin_px = prev_half_pos - 0.5;
                let corner = vec2<i32>(floor(origin_px));
                let frac = fract(origin_px);
                var accepted = 0.0;
                var colour = vec4<f32>(0.);
                for (var i = 0; i < 4; i++) {
                    let offset = vec2<i32>(i & 1, i >> 1u);
                    let axis = select(vec2(1.) - frac, frac, offset != vec2(0));
                    let bilinear = axis.x * axis.y;
                    if bilinear < 1e-4 { continue; }
                    let q = clamp(corner + offset, vec2(0), half_dims - vec2(1));
                    let d = textureLoad(prev_depth, q, 0).r;
                    if (d <= 0.) != is_sky { continue; }
                    let dz = depth_error(d, ref_d, gain);
                    let weight = bilinear * (1. - smoothstep(0.05, 0.20, dz));
                    if weight <= 0. { continue; }
                    colour += weight * textureLoad(prev_mist, q, 0);
                    accepted += weight;
                }
                let motion_uv = length(prev_uv - uv);
                let trust = accepted * (1.0 - smoothstep(0.08, 0.22, motion_uv));
                if trust > 0.02 {
                    let hist = colour / accepted;
                    let hist_clamped = clamp(
                        hist,
                        curr * vec4<f32>(0.55, 0.55, 0.55, 0.85) - vec4<f32>(0.01, 0.01, 0.01, 0.06),
                        curr * vec4<f32>(1.65, 1.65, 1.65, 1.15) + vec4<f32>(0.03, 0.03, 0.03, 0.06),
                    );
                    let alpha = mix(1.0, clamp(u.temporal_cfg.y, 0.08, 0.5), trust);
                    curr = mix(hist_clamped, curr, alpha);
                }
            }
        }
    }

    textureStore(out_mist, hp, curr);
    textureStore(out_depth, hp, vec4<f32>(d_cur, 0.0, 0.0, 0.0));
}

struct In {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// A subpixel cable, pine needle or rail may have no sample at its own
// depth. Bilateral normalization then gives it the whole mountain's fog.
// Keep the sampled illumination, but bound the optical length by the
// foreground ray including the densest permitted wisp at every point.
fn edge_mist(px: vec2<i32>, depth: f32, haze: vec4<f32>, missing: bool) -> vec4<f32> {
    let uv = (vec2<f32>(px) + 0.5) / vec2<f32>(textureDimensions(up_view_depth));
    let ndc = uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0);
    let near = up_u.world_from_clip * vec4(ndc, 1.0, 1.0);
    let sky = depth <= 0.0;
    let hit = up_u.world_from_clip * vec4(ndc, select(depth, 0.5, sky), 1.0);
    let tactics = up_u.valley_cfg.w > 0.5;
    if tactics && sky { return vec4(0.,0.,0.,1.); }
    let origin = near.xyz / max(abs(near.w), 1e-6);
    let point = hit.xyz / max(abs(hit.w), 1e-6);
    // At depth one, point and origin coincide. Parallel rays always
    // have the same direction, including directly on the near plane.
    let rd = safe_dir3(select(point - origin, -up_u.world_from_clip[2].xyz, tactics));
    let ro = select(origin, origin + rd * dot(up_u.camera.xyz - origin, rd), tactics);
    let far = max(up_u.march_cfg.x, 100.0);
    let distance = select(max(0.0, dot(point - ro, rd)), far, sky);
    let limits = layer_interval(vec2(far, up_u.march_cfg.y), distance, tactics);
    let start = limits.x;
    let end = limits.y;
    let y = ro.y - up_u.valley_cfg.x;
    let inv_h = 1.0 / max(up_u.valley_cfg.y, 12.0);
    var low_tau = 0.0;
    if end > start + 2.0 {
        let local = (end - start) * basin_column(
            (y + rd.y * start) * inv_h, (y + rd.y * end) * inv_h);
        low_tau = local * up_u.mist_cfg.x * up_u.mist_cfg.w * BASIN_SCALE;
        // Only a missing or deeper half-resolution neighbour reaches
        // this path. Use the same height-weighted path through the map,
        // with no animated jitter on a one-pixel silhouette.
        if up_u.basin_uv.x > 0.0 {
            let path = mist_path((y + rd.y * start) * inv_h, (y + rd.y * end) * inv_h);
            var mean = 0.0;
            for (var k = 0u; k < 4u; k++) {
                let t = mix(start, end, mist_fraction(path, 0.125 + 0.25 * f32(k)));
                // Half-res neighbours already contain solar attenuation.
                // Rebuild extinction only, using the very same wet response.
                mean += 0.25 * local_mist(ro + rd * t, vec2(0.5), up_u.basin_uv,
                    up_u.valley_cfg.x, up_u.sun.xyz, up_u.key_rgb.rgb, up_u.forward.w, 0.0).x;
            }
            low_tau *= mean;
        }
    }
    let dust_tau = select(mineral_tau(y, rd.y, distance, up_u.sun.y), 0.0, sky || tactics);
    let cap = clamp(up_u.mist_cfg.y, 0.0, 0.75);
    if missing {
        // A one-pixel silhouette (or gap) may have no half-res sample of
        // its own depth class. Reconstruct the mean column on the actual
        // ray. A one-pixel hole between backlit needles shares the nearby
        // source term but must keep its own path length and extinction.
        let low_tr = exp(-low_tau);
        let dust_tr = exp(-dust_tau);
        var low = up_u.sky.rgb * up_u.scatter_cfg.z;
        let opacity_near = 1.0 - haze.a;
        if opacity_near > 0.0007 && low_tau > 0.0001 {
            let ct = dot(rd, safe_dir3(up_u.sun.xyz));
            let phase = mix(hg_phase_norm(ct, 0.22),
                hg_phase_norm(ct, clamp(up_u.scatter_cfg.x, 0.05, 0.88)), 0.64);
            let direct = up_u.key_rgb.rgb *
                (up_u.sun.w * up_u.scatter_cfg.w * up_u.scatter_cfg.y * phase);
            // Recover only incident sunlight. Cap its magnitude by the
            // unoccluded phase lobe, and do not import a neighbour's tint.
            let excess = (haze.rgb / opacity_near) - low;
            let sun_vis = clamp(dot(excess, direct) / max(dot(direct, direct), 1e-8), 0.0, 1.0);
            low += direct * (sun_vis * smoothstep(0.0007, 0.004, opacity_near));
        }
        let facing = max(dot(rd, safe_dir3(up_u.sun.xyz)), 0.0);
        let glint = facing * facing;
        let dust = up_u.sky.rgb * vec3(0.76, 0.83, 0.93)
            + up_u.key_rgb.rgb * (0.024 + 0.11 * glint * glint) * up_u.scatter_cfg.w;
        let opacity = 1.0 - low_tr * dust_tr;
        let light = (1.0 - low_tr) * low + low_tr * (1.0 - dust_tr) * dust;
        return vec4(light * min(1.0, cap / max(opacity, 1e-6)), 1.0 - min(opacity, cap));
    }
    let peak = 1.0 + 0.5 * abs(up_u.valley_cfg.z);
    let permitted = min(1.0 - exp(-(low_tau * peak + dust_tau)), cap);
    let scale = min(1.0, permitted / max(1.0 - haze.a, 1e-6));
    return vec4(haze.rgb * scale, 1.0 - (1.0 - haze.a) * scale);
}

fn exposure_meter(input: In, pre: vec4<f32>, depth_value:f32) -> vec4<f32> {
    if up_u.temporal_cfg.w <= 1.5 || !(depth_value > 0.) { return pre; }
    let source = max(pre.rgb, vec3(0.));
    let value = dot(source, LUMA);
    if !(value > .002 && value < 3.2) { return pre; }
    let here = log2(value / .18);
    let unlit = textureLoad(scene_tex, vec2<i32>(input.position.xy), 0).rgb;
    let anchor = dot(unlit, LUMA);
    let guide = log2(select(value, anchor, anchor > .00002 && anchor < 6.) / .18);
    let grid = vec3<f32>(textureDimensions(meter_grid));
    let uvw = vec3(input.position.xy / 16., guide - METER_ZERO + .5) / grid;
    let sums = textureSampleLevel(meter_grid, linear_clamp, uvw, 0.);
    let average = sums.x / max(sums.y, .0001);
    let spread = max(0., sums.z / max(sums.y, .0001) - average * average);
    let confidence = smoothstep(.035,.31,sums.y) * smoothstep(.05,.46,sums.w);
    let detail = (guide-average) * confidence * smoothstep(.008,.11,spread);
    let base_value = here - detail;
    let low_sun = 1. - smoothstep(.26, .41, up_u.sun.y);
    // Do not crush the forest interior or make already bright metal
    // and the solar disk bloom. A single stop offset preserves chroma.
    let toe = smoothstep(-4.3, -1.52, here);
    let highlight = 1. - smoothstep(1.7, 3.8, here);
    let pivot = mix(.05, -.75, low_sun);
    let c = base_value-pivot;
    let dark = 1. - smoothstep(-2.2,0.,base_value);
    let shape = mix(.465,.302,smoothstep(-.8,.78,c));
    let reserve = .10*(1.-smoothstep(-3.,-1.6,base_value));
    let gain = c*shape/(1.+.49*abs(c)) + clamp(detail*.255,-.20,.22) +
        reserve + .11*low_sun*dark;
    return vec4(source*exp2(clamp(gain,-.50,.50)*toe*highlight),pre.a);
}

@fragment
fn upsample_mist(input: In) -> @location(0) vec4<f32> {
    let px = vec2<i32>(input.position.xy);
    let base = textureLoad(scene_tex, px, 0);
    let d_full = textureLoad(up_view_depth, px, 0);
    if up_u.mist_cfg.z < 0.5 {
        return exposure_meter(input, base, d_full);
    }

    let half_dims = vec2<i32>(textureDimensions(mist_half));
    let max_hp = max(half_dims - vec2<i32>(1), vec2<i32>(0));
    let full_sky = d_full <= 0.0;
    // Raymarch stores the exact current depth and ray at 2*hp, not the
    // centre of a 2x2 square. This also covers odd-sized viewports.
    if all((px & vec2<i32>(1)) == vec2<i32>(0)) {
        let tap = textureLoad(mist_half, px / 2, 0);
        let rgb = max(base.rgb * clamp(tap.a, 0.0, 1.0) + max(tap.rgb, vec3(0.0)), vec3(0.0));
        return exposure_meter(input, vec4(rgb,base.a),d_full);
    }

    // Depth-aware 4-tap bilateral upsample across the surrounding half-res texels.
    let h_pos = vec2<f32>(px) * 0.5;
    let h0 = clamp(vec2<i32>(floor(h_pos)), vec2<i32>(0), max_hp);
    let h1 = min(h0 + vec2<i32>(1, 1), max_hp);
    let frac = clamp(h_pos - vec2<f32>(h0), vec2<f32>(0.0), vec2<f32>(1.0));

    let taps = array<vec2<i32>, 4>(
        h0,
        vec2<i32>(h1.x, h0.y),
        vec2<i32>(h0.x, h1.y),
        h1,
    );
    let bw = array<f32, 4>(
        (1.0 - frac.x) * (1.0 - frac.y),
        frac.x * (1.0 - frac.y),
        (1.0 - frac.x) * frac.y,
        frac.x * frac.y,
    );

    let tactical = up_u.temporal_cfg.w > 1.5 && up_u.valley_cfg.w > 0.5;
    let axis = up_u.world_from_clip[2].xyz;
    let gain = select(0.0, max(0.2 * length(axis), abs(axis.y)) /
        (2.0 * max(up_u.valley_cfg.y, 12.0)), up_u.valley_cfg.w > 0.5);
    var mist_acc = vec4<f32>(0.0);
    var w_acc = 0.0;
    var best_tap = h0;
    var best_err = 1e9;
    var best_weight = 0.0;
    var best_depth = 0.0;
    var depth_acc = 0.0;
    var has_match = false;

    for (var i = 0u; i < 4u; i = i + 1u) {
        let tp = taps[i];
        let dh = textureLoad(depth_half, tp, 0).r;
        let tap_sky = dh <= 0.0;
        if tap_sky != full_sky {
            continue;
        }
        has_match = true;
        let err = select(depth_error(d_full, dh, gain), 0.0, full_sky);
        let wd = exp(-err * 14.0);
        if err < best_err {
            best_weight = wd;
            best_err = err;
            best_tap = tp;
            best_depth = dh;
        }
        let w = bw[i] * wd;
        mist_acc += textureLoad(mist_half, tp, 0) * w;
        w_acc += w;
        depth_acc += w * dh;
    }

    // With only one odd coordinate, both nonzero bilinear weights
    // can land on the wrong side of an edge. A much closer zero-weight
    // tap wins then. Flat surfaces retain their exact bilinear weights.
    let blend = w_acc > max(1e-5, 0.125 * best_weight);
    var mist = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if has_match {
        mist = select(textureLoad(mist_half, best_tap, 0),
            mist_acc / max(w_acc, 1e-6), blend);
    }
    let sampled_depth = select(best_depth, depth_acc / max(w_acc, 1e-6), blend);
    let missing = !has_match || (!full_sky && best_err > 0.36 && (tactical || best_depth > d_full));
    let behind = select((sampled_depth < 0.92 * d_full), ((d_full - sampled_depth) * gain > 0.08), tactical);
    if up_u.temporal_cfg.w > 1.5 && (missing || (!full_sky && behind)) {
        if missing && !has_match && !tactical {
            // All four taps cross the silhouette. Use their local radiance
            // to estimate a scalar light fraction, never their final colour.
            mist = vec4(0.0);
            for (var k = 0u; k < 4u; k++) {
                mist += textureLoad(mist_half, taps[k], 0) * bw[k];
            }
        }
        mist = edge_mist(px, d_full, mist, missing);
    }
    let out_rgb = max(base.rgb * clamp(mist.a, 0.0, 1.0) + max(mist.rgb, vec3<f32>(0.0)), vec3<f32>(0.0));
    return exposure_meter(input,vec4(out_rgb,base.a),d_full);
}
