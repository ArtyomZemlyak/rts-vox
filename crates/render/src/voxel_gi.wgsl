// Reduced-resolution 2-cascade radiance cache sampling + coarse voxel sky occlusion
// fallback + contact-hardening soft sun penumbra pass.
// `terrain_common.wgsl` and `voxel_gi_common.wgsl` are prepended by the host.
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(6) var normals: texture_2d<f32>;
@group(0) @binding(15) var gi_sky_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var gi_bounce_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(42) var radiance_l0: texture_3d<f32>;
@group(0) @binding(43) var radiance_l1: texture_3d<f32>;
@group(0) @binding(44) var radiance_sampler: sampler;
@group(0) @binding(47) var<uniform> rc: RadianceCacheParams;

// Preserve near-field green pine canopy tint (`sky_vis.g - sky_vis.r` drives
// forest-floor needle blending in `gas_draw.wgsl`) and immediate 1-voxel crevice occlusion.
fn near_canopy_and_emissive(pos: vec3<f32>, normal: vec3<f32>, sun: vec3<f32>, code: u32) -> VoxelGi {
    let origin = pos + normal * 0.38 + vec3(0.0, 0.12, 0.0);
    var canopy_filter = vec3(1.0);
    var extra_bounce = vec3(0.0);
    var leaf_hits = 0u;
    var dists = array<f32, 3>(4.5, 11.5, 22.0);
    for (var s = 0u; s < 3u; s++) {
        let hm = sample_coarse_voxel(vec3<i32>(floor(origin + vec3(0.0, dists[s], 0.0))));
        if hm == 4u {
            canopy_filter = max(
                canopy_filter * min(vec3(1.0), vec3(0.48, 0.78, 0.38) * (p.gi_knobs.x / 0.64)),
                vec3(0.16, 0.44, 0.11),
            );
            extra_bounce += vec3(0.32, 0.62, 0.22) * p.sun.w * (0.045 / f32(leaf_hits + 1u));
            leaf_hits += 1u;
        }
    }
    if code == 4u && dot(normal, sun) < 0.25 {
        if sample_coarse_voxel(vec3<i32>(floor(pos + sun * 5.5))) == 0u {
            let wrap = clamp((0.25 - dot(normal, sun)) / 1.05, 0.0, 1.0);
            extra_bounce += vec3(0.32, 0.62, 0.22) * p.sun.w * (0.26 + 0.38 * wrap);
        }
    }
    return VoxelGi(canopy_filter, extra_bounce);
}

@compute @workgroup_size(8, 8, 1)
fn build(@builtin(global_invocation_id) gid: vec3<u32>) {
    let half_dims = vec2<i32>(textureDimensions(gi_sky_out));
    let hp = vec2<i32>(gid.xy);
    if any(hp >= half_dims) { return; }
    if u32(p.look.y) != 0u {
        textureStore(gi_sky_out, hp, vec4(0.0));
        textureStore(gi_bounce_out, hp, vec4(0.0));
        return;
    }
    let full_dims = vec2<i32>(textureDimensions(depth));
    let fp = min(hp * gi_pitch(full_dims, half_dims), full_dims - vec2(1));
    let d = textureLoad(depth, fp, 0);
    if d <= 0.0 {
        textureStore(gi_sky_out, hp, vec4(0.0));
        textureStore(gi_bounce_out, hp, vec4(0.0));
        return;
    }
    let uv = (vec2<f32>(fp) + vec2(0.5)) / vec2<f32>(full_dims);
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let opaque = p.world_from_clip * vec4(ndc, d, 1.0);
    let pos = opaque.xyz / opaque.w;
    let normal = textureLoad(normals, fp, 0).xyz * 2.0 - vec3(1.0);
    let sid_raw = textureLoad(surface_id, fp, 0).x;
    let material = sid_raw & 15u;
    let m = select(material, 0u, material == 15u);
    let section_face = dot(p.section.xyz, p.section.xyz) > 0.5
        && abs(dot(pos, p.section.xyz) + p.section.w) < 0.04
        && dot(normal, -p.section.xyz) > 0.98;
    if section_face || (sid_raw & 32u) != 0u {
        textureStore(gi_sky_out, hp, vec4(0.0));
        textureStore(gi_bounce_out, hp, vec4(0.0));
        return;
    }
    let sun = safe_direction(p.sun.xyz);
    var gi: VoxelGi;
    let use_radiance_cache = p.world_quality.x > 0.5
        && p.world_quality.z > 0.5
        && rc.frame_flags.x != 0u;
    if use_radiance_cache {
        let unit_n = safe_direction(normal);
        let normal_bias = select(4.5, 3.2, m == 0u);
        let sampled = sample_radiance_cache_2cascade(
            radiance_l0,
            radiance_l1,
            radiance_sampler,
            rc,
            pos,
            unit_n,
            normal_bias,
        );
        let gain = p.gi_knobs.z / 0.54;
        if sampled.coverage >= 0.999 {
            let near = near_canopy_and_emissive(pos, unit_n, sun, m);
            var sky_vis = near.sky_filter * mix(1.0 - p.gi_knobs.y, 1.0, sampled.sky_vis);
            var bounce_rgb = sampled.bounce * gain + near.bounce * (p.key_rgb.rgb * 0.78 * gain);
            // When Bevy PBR's L1 IrradianceVolume hook is also active on meshes (`m == 0u`),
            // balance the post-composite L0+L1 share so armor/buildings never double-bounce.
            if m == 0u && rc.frame_flags.w != 0u {
                sky_vis = mix(vec3(1.0), sky_vis, 0.55);
                bounce_rgb *= 0.55;
            }
            gi = VoxelGi(sky_vis, bounce_rgb);
        } else {
            let fb = voxel_sky_and_bounce(pos, normal, sun, m);
            if sampled.coverage > 0.001 {
                let near = near_canopy_and_emissive(pos, unit_n, sun, m);
                let rc_sky = near.sky_filter * mix(1.0 - p.gi_knobs.y, 1.0, sampled.sky_vis);
                let rc_bounce = sampled.bounce * gain + near.bounce * (p.key_rgb.rgb * 0.78 * gain);
                var sky_vis = mix(fb.sky_filter, rc_sky, sampled.coverage);
                var bounce_rgb = mix(fb.bounce, rc_bounce, sampled.coverage);
                if m == 0u && rc.frame_flags.w != 0u {
                    sky_vis = mix(vec3(1.0), sky_vis, mix(1.0, 0.55, sampled.coverage));
                    bounce_rgb *= mix(1.0, 0.55, sampled.coverage);
                }
                gi = VoxelGi(sky_vis, bounce_rgb);
            } else {
                gi = fb;
            }
        }
    } else {
        gi = voxel_sky_and_bounce(pos, normal, sun, m);
    }
    // Reuse gi_sky_out.w (rgba16float) to store `1.0 + soft_sun_vis` (0 new textures):
    // 2 strictly spatial IGN-rotated solar-disk cone rays (+-0.011 rad) give contact-hardening
    // soft penumbra with a bounded UHD sun-ray count (0.75 signals F3 exact fallback).
    var sky_w = 0.75;
    let sun_cast_base = p.world_quality.z > 0.5 && p.survey_grid.x > 0.0 && p.distant.w > 0.5 && sun.y >= 0.08;
    if p.world_quality.x > 0.5 && (m != 0u || !sun_cast_base) {
        let geom_facing = dot(normal, sun);
        let lit_side = select(geom_facing > -0.08, geom_facing > 0.05, m == 0u);
        var soft_sun_vis = 0.0;
        if lit_side {
            let vertical_scale = length(vec3(p.clip_from_world[0].y, p.clip_from_world[1].y, p.clip_from_world[2].y));
            let min_fp = 2.0 / max(vertical_scale * f32(full_dims.y), 1e-4);
            let op_dy = p.world_from_clip * vec4(ndc + vec2(0.0, 2.0 / max(f32(full_dims.y), 1.0)), d, 1.0);
            let fp_w = max(min_fp, length(op_dy.xyz / op_dy.w - pos));
            let smooth_hit = (sid_raw & 16u) != 0u;
            let surface_offset = select(
                select(select(0.12, 0.45, m >= 9u && m <= 10u), clamp(0.035 + 0.02 * fp_w, 0.035, 0.12), smooth_hit),
                0.25,
                m == 0u,
            );
            let up_ref = select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(sun.y) > 0.95);
            let sun_t = safe_direction(cross(up_ref, sun));
            let sun_b = cross(sun, sun_t);
            let ign = fract(52.9829189 * fract(dot(vec2<f32>(hp), vec2(0.06711056, 0.00583715))));
            let angle = ign * 3.14159265;
            let disk_off = (sun_t * cos(angle) + sun_b * sin(angle)) * 0.011;
            let soil = m == 1u || (m >= 6u && m <= 9u) || m == 11u || m == 14u;
            let bias = select(surface_offset, max(surface_offset, 0.55 + 0.34 * min(fp_w, 3.0)),
                soil && p.world_quality.z > 1.5);
            let origin = pos + normal * bias;
            let vis_a = select(0.0, 1.0, trace_ground_sun(origin, safe_direction(sun + disk_off), 240.0).material == 0u);
            let vis_b = select(0.0, 1.0, trace_ground_sun(origin, safe_direction(sun - disk_off), 240.0).material == 0u);
            soft_sun_vis = 0.5 * (vis_a + vis_b);
        }
        sky_w = 1.0 + soft_sun_vis;
    }
    textureStore(gi_sky_out, hp, vec4(gi.sky_filter, sky_w));
    textureStore(gi_bounce_out, hp, vec4(gi.bounce, f32(m)));
}
