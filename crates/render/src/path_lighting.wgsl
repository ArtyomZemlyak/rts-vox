// Short stochastic paths from the opaque prepass. All positions, distances
// and origin offsets are in dm. Only the optional variant enables ray queries.
// The host prepends the same bounded DDA and material tables used by probes.
@group(0) @binding(2) var path_depth: texture_depth_2d;
@group(0) @binding(6) var path_normals: texture_2d<f32>;
// RGB: visibility of the diffuse sky at the receiver. A: sun visibility or -1.
@group(0) @binding(15) var path_sky: texture_storage_2d<rgba16float, write>;
// RGB: bounced irradiance / pi, prior to receiver albedo. A: sample validity.
@group(0) @binding(16) var path_bounce: texture_storage_2d<rgba16float, write>;
@group(0) @binding(17) var path_reflection: texture_storage_2d<rgba16float, write>;
@group(0) @binding(24) var path_albedo_h: texture_2d_array<f32>;
@group(0) @binding(26) var path_rough_ao: texture_2d_array<f32>;
@group(0) @binding(28) var path_pbr_sampler: sampler;
@group(0) @binding(34) var path_survey: texture_2d_array<f32>;
// Frame, max segments, packed samples (low byte) and glossy period, tile width.
@group(0) @binding(48) var<uniform> path_state: vec4<u32>;

const PT_MAX_SEGMENTS: u32 = 2u;
const PT_MAX_SAMPLES: u32 = 4u;
const PT_MAX_STRIDE: u32 = 4u;
const PT_LOCAL_STEPS: i32 = 40;
const PT_DISTANT_STEPS: i32 = 28;
const PT_SUN_REACH: f32 = 240.0;
const PT_NEAR: f32 = 0.02;
const PT_TAU: f32 = 6.28318530718;

// A distinct shift at every pixel and dimension randomizes each additive
// sequence. Whole-word increments avoid a precision loss on long matches.
fn pt_mix(bits: u32) -> u32 {
    var v = bits;
    v = (v ^ (v >> 16u)) * 0x7feb352du;
    v = (v ^ (v >> 15u)) * 0x846ca68bu;
    return v ^ (v >> 16u);
}

fn pt_unit(bits: u32) -> f32 {
    // Open interval. Neither endpoint may generate a grazing hemisphere ray.
    return (f32(bits >> 9u) + 0.5) * (1.0 / 8388608.0);
}

fn pt_pair(key: u32, sequence: u32, step: vec2<u32>) -> vec2<f32> {
    let shifts = vec2(pt_mix(key ^ step.x), pt_mix(key ^ step.y));
    let bits = shifts + sequence * step;
    return vec2(pt_unit(bits.x), pt_unit(bits.y));
}

fn pt_remainder(x: u32, divisor: u32) -> u32 {
    return x - (x / divisor) * divisor;
}

// A 2x2 group of scheduler tiles covers all four quadrants of the unit
// square, one point in each row and column of a 4x4 grid. The four phases
// of one tile see the same strata in a different order. Rotate the whole
// pattern modulo one to hide grid boundaries. Low bits are independent per
// receiver. Use a separate shift for each pair of path dimensions.
fn pt_strata(pixel: vec2<u32>, stride: u32, frame: u32, key: u32,
             axes: vec2<u32>) -> vec2<u32> {
    let tile = pixel / vec2(stride);
    let cell = tile >> vec2(1u);
    let phase = pt_remainder(frame, stride * stride);
    let block = cell.x ^ (cell.y * 0x9e3779b9u) ^ ((phase >> 2u) * 0x7f4a7c15u);
    let group_shift = pt_mix(block ^ axes.x);
    let rotation = vec2(pt_mix(group_shift ^ axes.x), pt_mix(group_shift ^ axes.y));
    let a = (tile.x ^ phase) & 1u;
    let b = (tile.y ^ (phase >> 1u)) & 1u;
    let rank = vec2(((a ^ b) << 1u) | b, (b << 1u) | a);
    let jitter = vec2(pt_mix(key ^ axes.x), pt_mix(key ^ axes.y)) >> vec2(2u);
    return rotation + (rank << vec2(30u)) + jitter;
}

fn pt_sample_pair(start: vec2<u32>, sequence: u32, step: vec2<u32>) -> vec2<f32> {
    let bits = start + step * sequence;
    return vec2(pt_unit(bits.x), pt_unit(bits.y));
}

const PT_COSINE_STEP = vec2(0xc13fa9a9u, 0x91e10da5u);
const PT_SOLAR_STEP = vec2(0x6a09e667u, 0xbb67ae85u);

// Exactly one lane per complete tile, changing every frame. The shear
// permutes rows, then each tile rotates the schedule independently. An
// incomplete edge tile still visits every in-bounds lane once per cycle.
fn pt_selected(pixel: vec2<u32>, stride: u32, frame: u32) -> bool {
    if stride == 1u { return true; }
    let tile = pixel / vec2(stride);
    let count = stride * stride;
    let offset = pt_remainder(pt_mix(tile.x ^ (tile.y * 0x9e3779b9u)), count);
    let phase = pt_remainder(pt_remainder(frame, count) + offset, count);
    let x = pt_remainder(phase, stride);
    let y = pt_remainder(phase / stride + x, stride);
    return all(pixel - tile * stride == vec2(x, y));
}

fn pt_basis(n: vec3<f32>) -> mat3x3<f32> {
    let z = select(vec3(0.,0.,1.), vec3(1.,0.,0.), abs(n.z) > 0.9);
    let tangent = safe_direction(cross(z, n));
    return mat3x3(tangent, cross(n, tangent), n);
}

fn pt_cosine(u: vec2<f32>) -> vec3<f32> {
    let angle = u.x * PT_TAU;
    return vec3(sqrt(u.y) * vec2(cos(angle), sin(angle)), sqrt(1.0 - u.y));
}

fn pt_sun_direction(sun: vec3<f32>, u: vec2<f32>) -> vec3<f32> {
    // Integrate a uniform projected solar disk. The direct flux is already
    // integrated over its solid angle by surface_sun. Never add a second disk.
    var radius = 0.00465;
    if mesh_lights.n_directional_lights > 0u {
        let light = &mesh_lights.directional_lights[0];
        // Bevy's atmospheric SunDisk stores an angular diameter, in radians.
        if dot((*light).direction_to_light, sun) >= 0.999 {
            radius = clamp(0.5 * (*light).sun_disk_angular_size, 0., 0.1);
        }
    }
    let cone = pt_cosine(u).xy * radius;
    return safe_direction(pt_basis(sun) * vec3(cone, 1.0));
}

struct PtHit {
    // Negative: unverified segment. Zero: no surface within the ray radius.
    t: f32,
    normal: vec3<f32>,
    surface: PtSurface,
    transmittance: f32,
}

fn pt_empty(t: f32) -> PtHit {
    return PtHit(t, vec3(0.), PtSurface(vec3(0.), 1., 0., vec3(0.)), 1.);
}

fn pt_palette(m: u32) -> PtSurface {
    // Keep the procedural fallback and molten material in sync with probes.
    var roughness = 0.87;
    var metallic = 0.;
    if m == 3u || m == 9u || m == 10u {
        roughness = 0.46;
        metallic = 0.55;
    } else if m == 11u || m == 13u {
        roughness = 0.36;
    }
    return PtSurface(rc_material_albedo(m), roughness, metallic, rc_material_emissive(m));
}

// Secondary rays have no screen derivatives. Filter the actual TPBR scans
// at the projected ray width. RGB is already linear after sRGB sampling.
fn pt_scan(layer: u32, at: vec2<f32>, span: f32, width: f32) -> vec4<f32> {
    let texels = f32(textureDimensions(path_albedo_h, 0).x);
    let lod = max(0., log2(max(1., width * texels / span)));
    let uv = at / span;
    let rgb = textureSampleLevel(path_albedo_h, path_pbr_sampler, uv, i32(layer), lod).rgb;
    let ra = textureSampleLevel(path_rough_ao, path_pbr_sampler, uv, i32(layer), lod + 0.2);
    return vec4(rgb, clamp(ra.x, 0.12, 0.96));
}

fn pt_ground(m: u32, pos: vec3<f32>, n: vec3<f32>, distance_dm: f32) -> PtSurface {
    let fallback = pt_palette(m);
    let layers = min(textureNumLayers(path_albedo_h), textureNumLayers(path_rough_ao));
    let natural = m == 1u || (m >= 6u && m <= 8u);
    let mineral = m == 9u || m == 11u || m == 14u;
    let slab = m == 2u || m == 12u;
    if p.terrain_pbr.x < 0.5 || layers < 12u || p.world_quality.x < 0.5
        || !(natural || mineral || slab || m == 13u) {
        return fallback;
    }

    // In the bounded DDA a face is axis-aligned. Use the same physical
    // scales and dominant projection as the corresponding terrain material.
    let wall = n.y < 0.5;
    var xy = pos.xz;
    if abs(n.y) < 0.5 { xy = select(pos.xy, pos.zy, abs(n.x) > 0.5); }
    let width = clamp(0.35 + distance_dm * 0.037, 0.35, 7.);
    var layer = 0u;
    var span = 48.;
    if slab {
        layer = 10u;
        span = 36.;
    } else if m == 13u {
        layer = 11u;
        span = 36.;
    } else if mineral {
        layer = 7u;
        span = 58.;
    } else if wall || m == 6u {
        layer = select(6u, 7u, p.terrain_wrap.w <= 43.);
        span = select(64., 58., layer == 7u);
    } else if m == 7u {
        layer = 1u;
    } else if m == 8u {
        layer = 4u;
        span = 36.;
    }
    var scan = pt_scan(layer, xy, span, width);
    if mineral {
        // A visible vein is decided by the actual voxel, never the survey.
        scan = mix(scan, vec4(fallback.albedo, fallback.roughness), 0.65);
    }
    let solid = PtSurface(scan.rgb, scan.w, fallback.metallic, fallback.emission);
    let survey_layers = textureNumLayers(path_survey);
    if !natural || wall || survey_layers < 6u || any(p.survey_grid.xy <= vec2(0.)) {
        return solid;
    }
    let raw = pos.xz * p.survey_grid.xy;
    if any(raw < vec2(0.)) || any(raw > vec2(1.)) { return solid; }
    let inset = vec2(0.5) / vec2<f32>(textureDimensions(path_survey, 0));
    let uv = clamp(raw, inset, vec2(1.) - inset);
    let relief = textureSampleLevel(path_survey, path_pbr_sampler, uv, 0, 0.);
    let xz = relief.xy * 2. - vec2(1.);
    let up_y = sqrt(max(0.001, 1. - dot(xz, xz)));
    let height = dot(relief.zw, vec2(255., 65280.));
    let tolerance = 1.6 + 6. * (1. - up_y);
    var trust = 1. - smoothstep(tolerance, tolerance + 3., abs(pos.y - height));
    if local_contains(pos) {
        trust *= 1. - excavation_weight(pos);
    } else if p.distant.w > 1.5 && p.distant_bounds.y > 255. && p.distant.z > 0. {
        trust *= 1. - distant_loss(vec2<i32>(floor(pos.xz / p.distant.z)), pos.y);
    }
    if trust <= 0.001 { return solid; }

    // Select the dominant broad habitat without replaying the expensive
    // primary splat, normal, POM, track and contact shading on every bounce.
    let field = textureSampleLevel(path_survey, path_pbr_sampler, uv, 1, 0.);
    let plant = textureSampleLevel(path_survey, path_pbr_sampler, uv, 2, 0.);
    let wash = textureSampleLevel(path_survey, path_pbr_sampler, uv, 3, 0.);
    let biome = textureSampleLevel(path_survey, path_pbr_sampler, uv, 4, 0.);
    let land = textureSampleLevel(path_survey, path_pbr_sampler, uv, 5, 0.);
    let road = max(land.z, 1. - smoothstep(-17., 14., field.x * 144. - 64.));
    let shore = wash.z * (1. - road);
    let field_weight = (1. - road) * (1. - shore);
    var succession = vec4(0.);
    if survey_layers >= 23u {
        succession = textureSampleLevel(path_survey, path_pbr_sampler, uv, 22, 0.) * field_weight;
    }
    // The survey stores eroded shoulders and two deposits. Follow the
    // broad lobe of the visible material here. Individual joints are
    // smaller than the cone of most secondary rays. Keep the existing
    // two PBR lookups, using gravel instead of another biome if needed.
    var shelf = vec4(0.);
    if survey_layers >= 24u {
        shelf = textureSampleLevel(path_survey, path_pbr_sampler, uv, 23, 0.)
            * (field_weight * (1. - land.y));
    }
    let blocks = shelf.b * smoothstep(0.44, 0.81, up_y);
    let silt = shelf.a * (1. - 0.7 * blocks) * smoothstep(0.63, 0.9, up_y);
    let apron = max(blocks, 0.88 * silt);
    let rock = max(succession.b, smoothstep(0.17, 0.72, plant.g + 1.23 * (1. - up_y)) * (1. - road));
    let forest = max(succession.r, smoothstep(0.18, 0.79, biome.x) * field_weight) * (1. - rock);
    let grass = smoothstep(0.18, 0.74, 0.76 * plant.r + 0.32 * plant.b + 0.19)
        * (1. - forest) * (1. - rock) * field_weight;
    let extended = layers >= 20u;
    let tint = mix(vec3(1.63, 0.91, 0.65), vec3(0.75, 0.90, 0.52),
        smoothstep(0.31, 0.92, plant.b * 0.52 + 0.36 + 0.13 * field.z));
    var biome_scan: vec4<f32>;
    if road > 0.5 {
        biome_scan = pt_scan(4u, xy, 36., width);
    } else if apron > max(0.43, 0.68 * max(rock, max(forest, grass))) {
        biome_scan = pt_scan(4u, xy, 33., width) * vec4(1.12, 0.85, 0.69, 1.);
    } else if max(rock, shore) > max(0.4, max(forest, grass)) {
        if shore > rock {
            biome_scan = pt_scan(3u, xy, 48., width) * vec4(0.72, 0.76, 0.80, 0.75);
        } else {
            biome_scan = pt_scan(select(6u, 15u, extended), xy, select(64., 83., extended), width);
        }
    } else if forest > max(0.35, grass) {
        biome_scan = pt_scan(2u, xy, 40., width) * vec4(0.62, 0.60, 0.38, 1.);
    } else if grass > 0.35 {
        biome_scan = pt_scan(select(1u, 14u, extended), xy, select(48., 150., extended), width)
            * vec4(tint, 1.);
    } else {
        biome_scan = pt_scan(select(0u, 12u, extended), xy, select(48., 40., extended), width);
    }
    if max(shelf.x, apron) > 0.001 {
        // Mean iron staining and fresh fracture under the eroded cover.
        let coat = mix(vec3(0.71, 0.64, 0.59), vec3(1.13, 0.77, 0.53), land.w);
        let fresh = smoothstep(0.15, 0.83, shelf.y + 0.095);
        let split = mix(coat, vec3(1.07, 1.02, 0.95), fresh) * (0.83 + 0.17 * fresh);
        let face = shelf.x * rock * (1. - apron);
        let clay = mix(vec3(1.21, 0.96, 0.73), vec3(0.79, 0.65, 0.56), plant.b);
        let cap = silt * 0.75 * (1. - 0.73 * succession.b);
        let albedo = biome_scan.rgb * mix(vec3(1.), split, face) * mix(vec3(1.), clay, cap);
        let polished = biome_scan.w - 0.11 * face * fresh;
        let rough = mix(polished, mix(0.92, 0.66, plant.b), cap);
        biome_scan = vec4(albedo, clamp(rough, 0.16, 0.975));
    }
    let influence = max(max(road, shore), max(apron, max(rock, max(forest, grass))));
    scan = mix(scan, biome_scan, trust * (0.50 + 0.50 * influence));
    // A secondary cone sees the compacted bed and its broken margins.
    // Only hits inside the service footprint need the extra gravel scan.
    // Fine tread, live marks and normal relief remain primary-only.
    if survey_layers >= 13u && p.world_quality.z > 1.5 && up_y > .70 {
        let work = textureSampleLevel(path_survey, path_pbr_sampler, uv, 12, 0.);
        if max(work.r, max(work.g*work.b, work.a)) > .002 {
            let floodplain = max(succession.g, succession.b);
            let support = smoothstep(.70, .95, up_y);
            let route = service_route(work, support, .5, .5, 0., 1.-.42*floodplain);
            if max(route.hard, max(route.edge, route.run)) > .001 {
                // The camera projects layer 4 on a 2.3 m tile rotated by 37 degrees.
                let at = vec2(xy.x*.7986355-xy.y*.601815, xy.x*.601815+xy.y*.7986355);
                let gravel = pt_scan(4u, at, 23., width);
                // Mean exposure and sorting instead of sub-cone noise at each bounce.
                let coating = service_bed(scan, gravel, route, .87, .5, .505, .57, 0., .22, floodplain);
                scan = mix(scan, vec4(coating.material.rgb, clamp(coating.material.w, .31, .94)), trust);
            }
        }
    }
    let hue = valley_pigment(scan.rgb, field, plant, biome, land, succession, rock, trust * field_weight);
    return PtSurface(hue, scan.w, 0., vec3(0.));
}

fn pt_mesh(ro: vec3<f32>, rd: vec3<f32>, reach: f32, shadow: bool) -> PtHit {
    let len2 = dot(rd, rd);
    if !(all(abs(ro) < vec3(1e6)) && len2 > .998 && len2 < 1.002
        && reach > PT_NEAR && reach <= 1e4) {
        return pt_empty(-1.);
    }

    let hit = ray_surface(ro, rd, PT_NEAR, reach, shadow);
    if hit.t <= 0. || shadow { return pt_empty(hit.t); }
    return PtHit(hit.t, hit.normal, pt_mesh_surface(hit.tint, hit.face), 1.);
}

// Check only the part of the ray nearer than the closest mesh. The live
// volume excludes render occupancy 15 and trees replaced by real geometry.
// An exhausted DDA is NOT an open-sky result, even if a farther mesh exists.
fn pt_segment(ro: vec3<f32>, rd: vec3<f32>, reach: f32, shadow: bool) -> PtHit {
    var mesh = pt_mesh(ro, rd, reach, shadow);
    if mesh.t < 0. || (shadow && mesh.t > 0.) { return mesh; }
    let limit = select(reach, mesh.t, mesh.t > 0.);
    var ground = rc_trace_local(ro, rd, limit, PT_LOCAL_STEPS);
    if ground.exhausted != 0u { return pt_empty(-1.); }
    if p.distant.w > 0.5 && !(local_contains_safe(ro) && local_contains_safe(ro + rd*ground.t)) {
        // The probe tracer treats a missing mip pyramid as empty. A live
        // path leaving the local edit region instead falls back to base GI.
        if !rc_distant_mip6_layout(vec2<u32>(p.distant.xy)).valid { return pt_empty(-1.); }
        let far = rc_trace_distant_hier(ro, rd, ground.t, PT_DISTANT_STEPS);
        if far.exhausted != 0u { return pt_empty(-1.); }
        if far.material != 0u {
            // Only a ray starting inside the local volume could have met
            // local foliage before this distant hit. Never tint from behind.
            let through = select(far.canopy_trans, min(ground.canopy_trans, far.canopy_trans),
                                 local_contains(ro));
            ground = far;
            ground.canopy_trans = through;
        } else {
            ground.canopy_trans = min(ground.canopy_trans, far.canopy_trans);
        }
    }
    if ground.material != 0u {
        // A smoothed primary can straddle the coarser voxel surface.
        // Never paint a bogus near-zero return over a valid receiver.
        if !(ground.t >= PT_NEAR) { return pt_empty(-1.); }
        if shadow { return pt_empty(ground.t); }
        let point = ro + rd * ground.t;
        let surface = pt_ground(ground.material, point, ground.normal, ground.t);
        return PtHit(ground.t, ground.normal, surface, ground.canopy_trans);
    }
    mesh.transmittance = ground.canopy_trans;
    return mesh;
}

fn pt_visibility(ro: vec3<f32>, rd: vec3<f32>, reach: f32) -> f32 {
    let hit = pt_segment(ro, rd, reach, true);
    if hit.t < 0. { return -1.; }
    return select(hit.transmittance, 0., hit.t > 0.);
}

struct PtScatter {
    direction: vec3<f32>,
    weight: vec3<f32>,
}

// Split the BSDF into two integrals. Estimate one selected lobe and divide
// by its selection probability. The sample is used only for the next vertex.
// No extra sun or combat-light term is sampled at a sky miss.
fn pt_scatter(mat: PtSurface, n: vec3<f32>, v: vec3<f32>, u: vec2<f32>, choice: f32) -> PtScatter {
    let basis = pt_basis(n);
    let local_v = transpose(basis) * v;
    let f0 = pt_f0(mat);
    let kd = pt_diffuse(mat);
    let f_est = pt_fresnel(f0, local_v.z);
    let spec_energy = dot(f_est, vec3(1.));
    let total = spec_energy + dot(kd, vec3(1.));
    let probability = clamp(spec_energy / max(total, 1e-5), 0.10, 1.);
    if choice >= probability {
        return PtScatter(basis * pt_cosine(u), kd / max(1. - probability, 1e-6));
    }

    // Dupuy & Benyoub: visible GGX normals via a spherical cap in stretched
    // coordinates. With separable Smith, f*cos/pdf simplifies to F*G1(L).
    let alpha = mat.roughness * mat.roughness;
    let vh = safe_direction(vec3(alpha * local_v.xy, max(local_v.z, 1e-5)));
    let z = 1. - (1. + vh.z) * u.y;
    let r = sqrt(max(0., 1. - z*z));
    let phi = PT_TAU * u.x;
    let half_stretched = vh + vec3(r * cos(phi), r * sin(phi), z);
    let h = safe_direction(vec3(alpha * half_stretched.xy, max(0., half_stretched.z)));
    let outgoing = reflect(-local_v, h);
    if outgoing.z <= 0. || dot(h,h) < 0.99 {
        // Below-surface GGX events have zero contribution. Never resample.
        return PtScatter(n, vec3(0.));
    }
    let fr = pt_fresnel(f0, dot(local_v, h));
    let weight = fr * (pt_smith(saturate(outgoing.z), alpha * alpha) / probability);
    return PtScatter(safe_direction(basis * outgoing), weight);
}

// Weighted selection for direct illumination at a secondary hit. Deposit
// the sun as a candidate only if it shares this segment's visibility ray.
// Estimate the sum by dividing by the selected probability. Only the winner
// needs a shadow segment. Nothing survives the frame if a light disappears.
fn pt_select_light(ro: vec3<f32>, n: vec3<f32>, v: vec3<f32>, mat: PtSurface, key: u32,
                   sun_rgb: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    let count = min(combat_lights.header.x, 64u);
    var sum = dot(sun_rgb, vec3(1.));
    var unit_rgb = vec3(0.);
    var light_dir = direction;
    var reach = 0.;
    var solar = sum > 0.;
    if solar {
        unit_rgb = sun_rgb / sum;
        reach = PT_SUN_REACH;
    }
    for (var i = 0u; i < count; i++) {
        let lamp = combat_lights.lights[i];
        // COMBAT_LIGHT_FLAG_BOUNCE. A primary duplicate in the gas pass
        // still illuminates this secondary receiver.
        if (u32(lamp.color_flags.w) & 1u) == 0u { continue; }
        let radius = lamp.pos_radius.w;
        let delta = lamp.pos_radius.xyz - ro;
        let dsq = dot(delta, delta);
        if radius <= 0.5 || dsq >= radius * radius || dsq <= 0.01 || dot(delta, n) <= 0. {
            continue;
        }
        let d = sqrt(dsq);
        let l = delta / d;
        let edge = 1. - smoothstep(0.65 * radius, radius, d);
        let incident = lamp.color_flags.xyz * (edge / (60. + dsq));
        let rgb = incident * pt_response(mat, n, v, l);
        let importance = dot(rgb, vec3(1.));
        if !(importance > 1e-7) { continue; }
        sum += importance;
        if pt_unit(pt_mix(key ^ (i * 0x9e3779b9u))) * sum < importance {
            unit_rgb = rgb / importance;
            light_dir = l;
            reach = d - 0.04;
            solar = false;
        }
    }
    if reach <= PT_NEAR { return vec3(0.); }
    var visible = max(0., pt_visibility(ro, light_dir, reach));
    if solar && visible > 0. {
        visible = min(visible, ridge_sun(ro, direction, PT_SUN_REACH));
    }
    return unit_rgb * (sum * visible);
}

fn pt_solar_rgb(ro: vec3<f32>, n: vec3<f32>, v: vec3<f32>, mat: PtSurface,
                sun: vec3<f32>, direction: vec3<f32>, visibility: f32) -> vec3<f32> {
    if p.sun.w <= 0. || sun.y <= 0. || dot(n, direction) <= 0. { return vec3(0.); }
    var clouds = 1.;
    if projected_light() { clouds = projected_sun(scene_sky, ro); }
    return surface_sun(scene_sky, ro, sun) * (visibility * clouds) * pt_response(mat, n, v, direction);
}

fn pt_solar(ro: vec3<f32>, n: vec3<f32>, v: vec3<f32>, mat: PtSurface,
            sun: vec3<f32>, direction: vec3<f32>) -> vec3<f32> {
    if p.sun.w <= 0. || sun.y <= 0. || dot(n, direction) <= 0. { return vec3(0.); }
    let near_light = pt_visibility(ro, direction, PT_SUN_REACH);
    if near_light <= 0. { return vec3(0.); }
    let distant_light = ridge_sun(ro, direction, PT_SUN_REACH);
    let visible = min(near_light, distant_light);
    if visible <= 0. { return vec3(0.); }
    return pt_solar_rgb(ro, n, v, mat, sun, direction, visible);
}

// At a second diffuse hit and in the local reflection we have just one
// visibility ray. Sample the mixture even at night or in a sun-facing cut.
fn pt_late_direct(ro: vec3<f32>, n: vec3<f32>, v: vec3<f32>, mat: PtSurface,
                  sun: vec3<f32>, direction: vec3<f32>, key: u32) -> vec3<f32> {
    if combat_lights.header.x == 0u {
        return pt_solar(ro, n, v, mat, sun, direction);
    }
    let source = pt_solar_rgb(ro, n, v, mat, sun, direction, 1.);
    return pt_select_light(ro, n, v, mat, key, source, direction);
}

// Approximate only the unsampled tail. The cache stores indirect light and
// sky visibility, so the current vertex's direct lighting is never added twice.
// The host binds the latest committed L0/L1 at the cache reader slots.
fn pt_tail(pos: vec3<f32>, n: vec3<f32>, mat: PtSurface) -> vec3<f32> {
    let sky = surface_irradiance(scene_sky, n, rc_eval_sky_sh(n));
    var incoming = sky;
    if rc.frame_flags.x != 0u {
        let cached = sample_radiance_cache_2cascade(
            radiance_l0_prev, radiance_l1_prev, radiance_sampler, rc, pos, n, 3.2);
        incoming = mix(sky, sky * cached.sky_vis + cached.bounce, cached.coverage);
    }
    // Diffuse and low-frequency specular closure at the last vertex.
    return incoming * (pt_diffuse(mat) + pt_f0(mat));
}

struct PtEstimate {
    visibility: vec3<f32>,
    indirect: vec3<f32>,
    valid: f32,
}

fn pt_sample(origin: vec3<f32>, n: vec3<f32>, sun: vec3<f32>,
             key: u32, sequence: u32, max_segments: u32, shift: vec2<u32>) -> PtEstimate {
    // At the primary receiver, cos(theta)/pi is both the irradiance
    // kernel and the sampling density. Material shading is downstream.
    let first = pt_sample_pair(shift, sequence, PT_COSINE_STEP);
    var rd = safe_direction(pt_basis(n) * pt_cosine(first));
    var ro = origin;
    var weight = vec3(1.);
    var radiance = vec3(0.);
    var sky_visibility = vec3(0.);

    for (var segment = 0u; segment < max_segments; segment++) {
        let reach = select(180., 96., segment != 0u);
        let hit = pt_segment(ro, rd, reach, false);
        if hit.t < 0. { return PtEstimate(vec3(0.), vec3(0.), 0.); }
        // Unreplaced canopy attenuates incident flux. Match the green
        // transmittance expected by terrain material selection.
        let leaf = vec3(hit.transmittance);
        weight *= mix(leaf, leaf * vec3(0.60, 1., 0.50), 1. - hit.transmittance);
        if hit.t == 0. {
            let horizon = smoothstep(-0.04, 0.06, rd.y);
            if segment == 0u {
                // Leave primary sky tint, cloud exposure and AO to the
                // raster material. Do not copy sky into bounced energy.
                sky_visibility = weight * horizon;
            } else {
                // The second segment was already drawn from the BSDF.
                // The sky cube contains no solar disk. Explicit sampling of
                // the sun above the preceding surface handles it once.
                let background = probe_radiance(scene_sky, rd, 0.);
                var sky = background.rgb;
                if background.w <= 0. {
                    sky = surface_irradiance(scene_sky, rd, rc_eval_sky_sh(rd));
                }
                radiance += weight * sky * horizon;
            }
            break;
        }

        let point = ro + rd * hit.t;
        let normal = hit.normal;
        let v = -rd;
        let mat = hit.surface;
        ro = point + normal * 0.08;
        let disk_step = select(vec2(0x3c6ef373u, 0xa54ff53bu),
                               vec2(0x510e527fu, 0x9b05688du), segment != 0u);
        let solar_dir = pt_sun_direction(sun, pt_pair(key, sequence, disk_step));
        var emitted = mat.emission;
        if segment == 0u {
            // At the first bounce keep dedicated dimensions and separate
            // visibility for the sun and a sampled local emitter.
            emitted += pt_solar(ro, normal, v, mat, sun, solar_dir);
            if combat_lights.header.x != 0u {
                let light_key = pt_mix(key ^ (sequence * 0x629a292bu) ^ 0x9159015bu);
                emitted += pt_select_light(ro, normal, v, mat, light_key, vec3(0.), solar_dir);
            }
        } else {
            let secondary_key = pt_mix(key ^ (sequence * 0xe7d385adu) ^ 0x329cfadbu);
            emitted += pt_late_direct(ro, normal, v, mat, sun, solar_dir, secondary_key);
        }
        radiance += weight * emitted;
        if segment + 1u >= max_segments {
            radiance += weight * pt_tail(point, normal, mat);
            break;
        }
        let scatter_uv = pt_pair(key, sequence, vec2(0x1f83d9abu, 0x5be0cd19u));
        let choice = pt_unit(pt_mix(key ^ 0xcbbb9d5du) + sequence * 0xcbbb9d5du);
        let scatter = pt_scatter(mat, normal, v, scatter_uv, choice);
        weight *= scatter.weight;
        if !any(weight > vec3(0.)) { break; }
        rd = scatter.direction;
    }
    // Same firefly ceiling as the probe updater. Reject non-finite paths
    // instead of poisoning the temporal filter or writing FP16 infinities.
    if !all(abs(radiance) < vec3(1e20)) { return PtEstimate(vec3(0.), vec3(0.), 0.); }
    return PtEstimate(sky_visibility, clamp(radiance, vec3(0.), vec3(24.)), 1.);
}

// Reflection supplies incident radiance. Use the material's prepass band
// for the visible GGX sample. The forward BRDF retains continuous
// roughness, metallic, Fresnel and energy compensation.
// Alpha < 0: no observation. 0: keep the environment. 1: replace it.
fn pt_reflect(origin: vec3<f32>, n: vec3<f32>, v: vec3<f32>, sun: vec3<f32>,
              key: u32, sequence: u32, band: u32) -> vec4<f32> {
    let absent = vec4(0.,0.,0.,-1.);
    if !(dot(n, v) > .001) { return absent; }
    let widths = vec3(.135, .28, .47);
    let glossy = PtSurface(vec3(1.), widths[min(band,2u)], 1., vec3(0.));
    let uv = pt_pair(key, sequence, vec2(0x9e3779b9u, 0x7f4a7c15u));
    let scatter = pt_scatter(glossy, n, v, uv, 0.);
    if !any(scatter.weight > vec3(0.)) { return absent; }
    let hit = pt_segment(origin, scatter.direction, 180., false);
    if hit.t < 0. { return absent; }
    if hit.t == 0. { return vec4(0.); }
    let pos = origin + scatter.direction * hit.t;
    let secondary = pos + hit.normal * .08;
    let disk = pt_pair(key, sequence, vec2(0x8c67942bu, 0x8d42d70bu));
    let source = hit.surface.emission + pt_tail(pos, hit.normal, hit.surface) +
        pt_late_direct(secondary, hit.normal, -scatter.direction, hit.surface,
                       sun, pt_sun_direction(sun,disk),
                       pt_mix(key ^ (sequence * 0xa8367049u) ^ 0x634caaf7u));
    let light = scatter.weight * source * hit.transmittance;
    if !all(abs(light) < vec3(1e20)) { return absent; }
    return vec4(clamp(light,vec3(0.),vec3(24.)), 1.);
}

fn pt_skip(pixel: vec2<i32>) {
    textureStore(path_sky, pixel, vec4(0., 0., 0., -1.));
    textureStore(path_bounce, pixel, vec4(0.));
    textureStore(path_reflection, pixel, vec4(0.,0.,0.,-1.));
}

@compute @workgroup_size(8, 8, 1)
fn build(@builtin(global_invocation_id) gid: vec3<u32>) {
    let hp = vec2<i32>(gid.xy);
    let dimensions = vec2<i32>(textureDimensions(path_sky));
    if any(hp >= dimensions) { return; }
    let stride = clamp(path_state.w, 1u, PT_MAX_STRIDE);
    if p.look.y != 0. || !pt_selected(gid.xy, stride, path_state.x) {
        pt_skip(hp);
        return;
    }

    // Same sample locations as voxel_gi, including pitch-three and odd views.
    let full = vec2<i32>(textureDimensions(path_depth));
    let fp = min(hp * gi_pitch(full, dimensions), full - vec2(1));
    let depth_sample = textureLoad(path_depth, fp, 0);
    let sid = textureLoad(surface_id, fp, 0).x;
    if !(depth_sample > 0.) || (sid & 32u) != 0u {
        pt_skip(hp);
        return;
    }
    let ndc = (vec2<f32>(fp) + vec2(0.5)) / vec2<f32>(full) * vec2(2., -2.) + vec2(-1., 1.);
    let world = p.world_from_clip * vec4(ndc, depth_sample, 1.);
    let normal_sample = textureLoad(path_normals, fp, 0);
    let normal = safe_direction(normal_sample.xyz * 2. - vec3(1.));
    let band = gi_reflection_band(sid & 15u,normal_sample.w);
    if !(abs(world.w) > 1e-8 && dot(normal,normal) > 0.99) {
        pt_skip(hp);
        return;
    }
    let pos = world.xyz / world.w;
    let section_face = dot(p.section.xyz, p.section.xyz) > 0.5
        && abs(dot(pos, p.section.xyz) + p.section.w) < 0.04
        && dot(normal, -p.section.xyz) > 0.98;
    if section_face || !all(abs(pos) < vec3(1e6)) {
        pt_skip(hp);
        return;
    }
    let material = sid & 15u;
    let primary_mesh = material == 0u || material == 15u;
    let rounded = (sid & 16u) != 0u || earth(material);
    let bias = select(select(0.16, 0.70, rounded), 0.12, primary_mesh);
    let origin = pos + normal * bias;
    let cycles = path_state.x / (stride * stride);
    let key = pt_mix(gid.x ^ (gid.y * 0x9e3779b9u));
    let sun = safe_direction(p.sun.xyz);
    var sun_visibility = -1.;
    if sun.y > 0. && p.sun.w > 0. && dot(normal, sun) > 0. {
        let base_disk = pt_strata(gid.xy, stride, path_state.x, key, PT_SOLAR_STEP);
        let disk = pt_sample_pair(base_disk, cycles, PT_SOLAR_STEP);
        let direction = pt_sun_direction(sun, disk);
        sun_visibility = pt_visibility(origin, direction, PT_SUN_REACH);
        if primary_mesh && sun_visibility > 0. {
            sun_visibility = min(sun_visibility, ridge_sun(origin, direction, PT_SUN_REACH));
        }
    }

    let shift = pt_strata(gid.xy, stride, path_state.x, key, PT_COSINE_STEP);
    var accepted = 0.;
    var sky = vec3(0.);
    var bounce = vec3(0.);
    let max_segments = clamp(path_state.y, 1u, PT_MAX_SEGMENTS);
    let samples = clamp(path_state.z & 255u, 1u, PT_MAX_SAMPLES);
    for (var i = 0u; i < samples; i++) {
        let estimate = pt_sample(origin, normal, sun, key, cycles * samples + i, max_segments, shift);
        sky += estimate.visibility;
        bounce += estimate.indirect;
        accepted += estimate.valid;
    }
    if accepted == 0. {
        pt_skip(hp);
        return;
    }
    var local = vec4(0.,0.,0.,-1.);
    let period = path_state.z >> 8u;
    let tile = gid.xy / vec2(stride);
    if band < 3u && period > 0u && ((tile.x + tile.y + cycles) & (period - 1u)) == 0u {
        // d(world)/d(reverse depth) points toward the viewer for both cameras.
        let column = p.world_from_clip[2];
        let to_eye = safe_direction(column.xyz - pos * column.w);
        local = pt_reflect(origin, normal, to_eye, sun, key, cycles / max(1u,period), band);
    }
    textureStore(path_reflection, hp, local);
    textureStore(path_sky, hp, vec4(sky / accepted, sun_visibility));
    textureStore(path_bounce, hp, vec4(bounce / accepted, accepted));
}
