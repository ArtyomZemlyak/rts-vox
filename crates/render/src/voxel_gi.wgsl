// Reduced-resolution coarse voxel sky occlusion and single-bounce radiosity pass.
// `terrain_common.wgsl` is prepended by the host.
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(6) var normals: texture_2d<f32>;
@group(0) @binding(15) var gi_sky_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var gi_bounce_out: texture_storage_2d<rgba16float, write>;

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
    let gi = voxel_sky_and_bounce(pos, normal, sun, m);
    // Reuse gi_sky_out.w (rgba16float) to store `1.0 + soft_sun_vis` (0 new textures):
    // 2 strictly spatial IGN-rotated solar-disk cone rays (+-0.011 rad) give contact-hardening
    // soft penumbra with a bounded UHD sun-ray count (0.75 signals F3 exact fallback).
    var sky_w = 0.75;
    if p.world_quality.x > 0.5 {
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
            let soil = m == 1u || (m >= 6u && m <= 8u);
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
