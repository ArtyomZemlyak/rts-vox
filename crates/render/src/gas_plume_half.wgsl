// Skimming-light visibility uses the same packed terrain binding as the full pass.
// Half-resolution per-region organic volumetric plume integration `(L_i.rgb, T_i)`.
// `terrain_common.wgsl`, `gas_sampling.wgsl`, `mesh_shadows.wgsl`,
// `gas_plume_sampling.wgsl`, and `world_irradiance.wgsl` are prepended by the host.
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(8) var<storage, read> display: array<DisplayCell>;
@group(0) @binding(12) var<storage, read> gas_bounds: array<u32>;
struct GasRegionDraw {
    origin: vec4<f32>,
    source: vec4<f32>,
    weapon: vec4<f32>,
    charge: vec4<f32>,
    control: vec4<f32>,
    offsets: vec4<u32>,
};
struct GasRegions {
    count: vec4<u32>,
    regions: array<GasRegionDraw, 8>,
};
@group(0) @binding(14) var<uniform> gas_regions: GasRegions;
@group(0) @binding(17) var plume_out: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(31) var curl_worley_3d: texture_3d<f32>;
@group(0) @binding(32) var vfx_sampler: sampler;
@group(0) @binding(38) var<uniform> scene_sky: WorldSky;

fn cloud_light(pos: vec3<f32>) -> f32 {
    if p.key_rgb.w <= 0.0 || p.look.y != 0.0 { return 1.0; }
    if projected_light() { return projected_sun(scene_sky, pos); }
    return plume_cloud_light(pos);
}

@compute @workgroup_size(8, 8, 1)
fn build(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ri = gid.z;
    let region_count = min(gas_regions.count.x, 8u);
    if ri >= region_count { return; }
    let half_dims = vec2<i32>(textureDimensions(plume_out));
    let hp = vec2<i32>(gid.xy);
    if any(hp >= half_dims) { return; }
    let reg = gas_regions.regions[ri];
    if reg.control.z < 0.001 || dot(p.section.xyz, p.section.xyz) > 0.5 {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let bbase = reg.offsets.z;
    if gas_bounds[bbase + 3u] == 0u {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let full_dims = vec2<i32>(textureDimensions(depth));
    let fp = min(hp * 2, full_dims - vec2(1));
    let uv = (vec2<f32>(fp) + vec2(0.5)) / vec2<f32>(full_dims);
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = p.world_from_clip * vec4(ndc, 1.0, 1.0);
    let far = p.world_from_clip * vec4(ndc, 0.00001, 1.0);
    let clip_base = near.xyz / near.w;
    let rd = safe_direction(far.xyz / far.w - clip_base);
    let skipped = plume_camera_skip(clip_base,rd);
    let ro = clip_base + rd * skipped;
    let d = max(textureLoad(depth, fp, 0),water_front(fp));
    let opaque = p.world_from_clip * vec4(ndc, max(d, 0.00001), 1.0);
    let maxdist = max(0.0, length(opaque.xyz / opaque.w - clip_base) - skipped);
    let inv = 1.0 / select(vec3(1e-30), rd, rd != vec3(0.0));
    let lo = (reg.origin.xyz - ro) * inv;
    let hi = (reg.origin.xyz + vec3(f32(N) * reg.origin.w) - ro) * inv;
    let a = min(lo, hi);
    let b = max(lo, hi);
    var t = max(0.0, max(a.x, max(a.y, a.z)));
    let end = min(maxdist, min(b.x, min(b.y, b.z)));
    if end <= t {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let low = vec3<f32>(vec3(48u - gas_bounds[bbase], 48u - gas_bounds[bbase + 1u], 48u - gas_bounds[bbase + 2u]));
    let high = vec3<f32>(vec3(gas_bounds[bbase + 3u], gas_bounds[bbase + 4u], gas_bounds[bbase + 5u]));
    let padding = vec3(0.5 * reg.origin.w + 2.0 * reg.charge.z);
    let blo = (reg.origin.xyz + low * reg.origin.w - padding - ro) * inv;
    let bhi = (reg.origin.xyz + high * reg.origin.w + padding - ro) * inv;
    let ba = min(blo, bhi);
    let bb = max(blo, bhi);
    let seg_start = max(t, max(ba.x, max(ba.y, ba.z)));
    let seg_end = min(end, min(bb.x, min(bb.y, bb.z)));
    if seg_end <= seg_start {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    t = seg_start;

    let sun = safe_direction(p.sun.xyz);
    let is_steam = reg.weapon.x < -0.5;
    let age = reg.control.y / 60.0;
    let edge = max(reg.charge.z, 0.5);
    let step_base = edge * mix(0.95, 1.55, smoothstep(180.0, 900.0, seg_start));
    let reg_noise_off = plume_region_noise_offset(reg.source.xyz);
    // Spatial-only interleaved gradient jitter eliminates slice banding while freezing 100% on pause.
    let ign = fract(52.9829189 * fract(dot(vec2<f32>(fp), vec2(0.06711056, 0.00583715))));
    let reg_cells = max(vec3(1), vec3<i32>(round(vec3(f32(N) * reg.origin.w / edge))));
    let ro_rel = ro - reg.origin.xyz;
    let light_mask = plume_ray_energy_mask(ro, rd, t, seg_end);
    let plume_use_sh = p.world_quality.z > 0.5 && p.sky_sh[6].w > 0.5;
    let plume_up_dir = vec3(0.0, 1.0, 0.0);
    let plume_dn_dir = vec3(0.0, -1.0, 0.0);
    let plume_up_fb = select(p.sky.rgb * 0.75, eval_sky_sh(plume_up_dir), plume_use_sh);
    let plume_dn_fb = select(p.sky.rgb * vec3(0.50, 0.28, 0.14), eval_sky_sh(plume_dn_dir), plume_use_sh);
    let plume_sky_up = surface_irradiance(scene_sky, plume_up_dir, plume_up_fb);
    let plume_sky_down = surface_irradiance(scene_sky, plume_dn_dir, plume_dn_fb);

    var light = vec3(0.0);
    var transmit = 1.0;
    var rim_exposure = 0.0;
    t += ign * min(step_base * 0.65, (seg_end - t) * 0.5);

    var empty_run = 0u;
    var last_empty_stride = 0.0;
    var refine_until = seg_start;

    for (var step_i = 0; step_i < 160; step_i++) {
        let rem = seg_end - t;
        if rem <= 1e-3 || transmit < 0.020 { break; }
        let dt = min(step_base, rem);
        let sample_t = t + 0.5 * dt;
        let pos_rel = ro_rel + rd * sample_t;
        let sample = sample_display_smooth(pos_rel, edge, reg_cells, reg);
        if sample.detail.w <= 0.001 {
            if t < refine_until {
                t += dt;
                last_empty_stride = 0.0;
                empty_run = 0u;
            } else {
                // Adaptive empty-space acceleration: ramp stride from 1.5x up to 3.0x step_base
                // across consecutive empty samples so large empty AABB corners skip rapidly.
                let empty_mul = min(3.0, 1.5 + 0.375 * f32(empty_run));
                let stride = min(step_base * empty_mul, rem);
                t += stride;
                last_empty_stride = stride;
                empty_run = min(empty_run + 1u, 8u);
            }
            continue;
        }
        if last_empty_stride > step_base * 1.01 {
            // Step back half the preceding accelerated empty interval on first non-empty hit
            // so thin smoke wisps at the cloud boundary are never missed.
            let back = min(0.5 * last_empty_stride, t - seg_start);
            refine_until = t;
            last_empty_stride = 0.0;
            empty_run = 0u;
            if back > 1e-3 {
                t -= back;
                continue;
            }
        }
        empty_run = 0u;
        last_empty_stride = 0.0;
        let world_pos = ro + rd * sample_t;
        let gas_pos = pos_rel / reg.origin.w;
        let cw_coarse = textureSampleLevel(
            curl_worley_3d,
            vfx_sampler,
            world_pos * 0.011 + reg_noise_off + vec3(0.0, -p.world_quality.y * 0.025, 0.0),
            0.0,
        ).rg;
        // Distance-faded second micro-billow octave sharpens close cauliflower curls
        // with unit-sum normalized weights clamped to [0, 1] so mean luminance/density
        // matches the full-res depth-discontinuity fallback in `gas_draw.wgsl`.
        let detail_w = smoothstep(420.0, 95.0, sample_t) * 0.25;
        var cw = cw_coarse;
        if detail_w > 0.01 {
            let cw_fine = textureSampleLevel(
                curl_worley_3d,
                vfx_sampler,
                world_pos * 0.027 + reg_noise_off * 1.7 + vec3(0.37, -p.world_quality.y * 0.058, 0.71),
                0.0,
            ).rg;
            let cw_blend = clamp(cw_coarse * 0.64 + cw_fine * 0.36, vec2<f32>(0.0), vec2<f32>(1.0));
            cw = mix(cw_coarse, cw_blend, detail_w);
        }
        let sample_sun = surface_sun(scene_sky, world_pos, sun) * cloud_light(world_pos);
        let shaded = shade_organic_plume_sample_lit(
            sample,
            reg.offsets.x,
            gas_pos,
            world_pos,
            rd,
            sun,
            reg.origin.w,
            reg.source.xyz,
            reg.source.w,
            reg.charge.w,
            reg.weapon.x,
            age,
            is_steam,
            light_mask,
            cw,
            sample_sun,
            plume_sky_up,
            plume_sky_down,
        );
        if shaded.w > 0.0015 {
            // Gentle depth-contact feathering softens terrain intersections without
            // diverging sharply from the full-res depth-discontinuity fallback in `gas_draw.wgsl`.
            let contact_fade = mix(0.65, 1.0, smoothstep(0.0, max(edge * 0.35, 0.35), maxdist - sample_t));
            let ext_scale = select(select(0.58, 0.78, reg.weapon.x > 0.5), 0.36, is_steam);
            let opacity = 1.0 - exp(-shaded.w * contact_fade * dt * reg.control.z * ext_scale * p.weapon.w);
            light += transmit * shaded.xyz * opacity;
            rim_exposure += transmit * opacity * clamp(sample.detail.z, 0.0, 1.0) * exp(-shaded.w * 1.9);
            transmit *= 1.0 - opacity;
        }
        t += dt;
    }
    let rim_pos = ro + rd * (0.5 * (seg_start + seg_end));
    let rim_sun = surface_sun(scene_sky, rim_pos, sun) * cloud_light(rim_pos);
    light += select(
        plume_silver_lining(rd, sun, transmit, rim_exposure, is_steam),
        plume_silver_lining_sun(rd, sun, transmit, rim_exposure, is_steam, rim_sun),
        p.world_quality.z > 0.5,
    );
    textureStore(plume_out, hp, i32(ri), plume_result(light, transmit, is_steam));
}
