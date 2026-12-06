// Half-resolution coarse voxel sky occlusion and single-bounce radiosity pass.
// `terrain_common.wgsl` is prepended by the host.
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(6) var normals: texture_2d<f32>;
@group(0) @binding(15) var gi_sky_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var gi_bounce_out: texture_storage_2d<rgba16float, write>;

struct VoxelGi {
    sky_filter: vec3<f32>,
    bounce: vec3<f32>,
};
fn sample_coarse_voxel(q: vec3<i32>) -> u32 {
    if local_contains(vec3<f32>(q)) && f32(q.y) >= p.terrain_origin.w { return 0u; }
    let skip = brick_space(q);
    if q.y >= skip.x { return 0u; }
    return raw_material(q);
}
fn ground_bounce_tint(hm: u32) -> vec3<f32> {
    if hm == 6u { return vec3(0.38, 0.35, 0.29); }
    if hm == 7u { return vec3(0.26, 0.38, 0.14); }
    if hm == 8u { return vec3(0.50, 0.36, 0.19); }
    return vec3(0.42, 0.26, 0.13);
}
fn voxel_sky_and_bounce(pos: vec3<f32>, normal: vec3<f32>, sun: vec3<f32>, code: u32) -> VoxelGi {
    let probe_origin = pos + normal * 0.38 + vec3(0.0, 0.12, 0.0);
    let vert_weight = 1.0 - max(0.0, normal.y);
    var sky_sum = vec3(0.0);
    var bounce = vec3(0.0);
    var dirs = array<vec3<f32>, 4>(
        vec3(0.5798, 0.7610, 0.2909),
        vec3(-0.3796, 0.4201, 0.8242),
        vec3(-0.5798, 0.7610, -0.2909),
        vec3(0.3796, 0.4201, -0.8242)
    );
    var dists = array<f32, 4>(4.0, 10.0, 18.0, 28.0);
    for (var i = 0u; i < 4u; i++) {
        var dir = dirs[i];
        let low_probe = i == 1u || i == 3u;
        if normal.y >= -0.35 && dot(dir, normal) < 0.05 {
            dir = normalize(dir - 2.0 * dot(dir, normal) * normal);
        } else if normal.y < -0.35 && low_probe {
            dir = normalize(vec3(dir.x, -0.46, dir.z));
        }
        var probe_sky = vec3(1.0);
        var leaf_hits = 0u;
        for (var s = 0u; s < 4u; s++) {
            let dist = dists[s];
            let hm = sample_coarse_voxel(vec3<i32>(floor(probe_origin + dir * dist)));
            if hm == 0u || hm == 15u { continue; }
            if hm == 4u {
                probe_sky = max(probe_sky * vec3(0.48, 0.78, 0.38), vec3(0.16, 0.44, 0.11));
                bounce += vec3(0.32, 0.62, 0.22) * p.sun.w * (0.045 / f32(leaf_hits + 1u));
                leaf_hits += 1u;
                continue;
            }
            let occ = 1.0 - 0.52 * (dist - 4.0) / 24.0;
            probe_sky *= 1.0 - 0.66 * occ;
            if hm == 13u || hm == 14u || hm == 16u {
                var slag = select(vec3(0.55, 0.17, 0.035), vec3(1.15, 0.28, 0.045), hm == 13u);
                if hm == 16u { slag = vec3(0.92, 0.44, 0.09); }
                bounce += slag * (1.0 - dist / 32.0) * 0.26 * vert_weight;
            } else if low_probe && vert_weight > 0.02 && (hm == 1u || hm == 6u || hm == 7u || hm == 8u) {
                let prev_sp = probe_origin + dir * max(1.0, dist - 4.5);
                if sample_coarse_voxel(vec3<i32>(floor(prev_sp + sun * 6.0))) == 0u {
                    bounce += ground_bounce_tint(hm) * p.sun.w * (1.0 - dist / 32.0) * 0.22 * vert_weight;
                }
            }
            break;
        }
        sky_sum += probe_sky * 0.25;
    }
    if code == 4u && dot(normal, sun) < 0.25 {
        if sample_coarse_voxel(vec3<i32>(floor(pos + sun * 5.5))) == 0u {
            let wrap = clamp((0.25 - dot(normal, sun)) / 1.05, 0.0, 1.0);
            bounce += vec3(0.32, 0.62, 0.22) * p.sun.w * (0.26 + 0.38 * wrap);
        }
    } else if vert_weight > 0.15 {
        let foot_p = pos + normal * 5.0 - vec3(0.0, 4.0, 0.0);
        let fm = sample_coarse_voxel(vec3<i32>(floor(foot_p)));
        if fm == 13u || fm == 14u || fm == 16u {
            var slag_foot = select(vec3(0.50, 0.15, 0.03), vec3(1.05, 0.26, 0.04), fm == 13u);
            if fm == 16u { slag_foot = vec3(0.84, 0.40, 0.08); }
            bounce += slag_foot * 0.22 * vert_weight;
        } else if fm == 1u || fm == 6u || fm == 7u || fm == 8u {
            if sample_coarse_voxel(vec3<i32>(floor(pos + normal * 5.0 + sun * 6.0))) == 0u {
                bounce += ground_bounce_tint(fm) * p.sun.w * 0.14 * vert_weight;
            }
        }
    }
    return VoxelGi(sky_sum, bounce);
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
    let fp = min(hp * 2, full_dims - vec2(1));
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
    let m = raw_material(vec3<i32>(floor(pos - normal * 0.08)));
    let section_face = dot(p.section.xyz, p.section.xyz) > 0.5
        && abs(dot(pos, p.section.xyz) + p.section.w) < 0.04
        && dot(normal, -p.section.xyz) > 0.98;
    if m == 0u || m == 15u || section_face {
        textureStore(gi_sky_out, hp, vec4(0.0));
        textureStore(gi_bounce_out, hp, vec4(0.0));
        return;
    }
    let gi = voxel_sky_and_bounce(pos, normal, normalize(p.sun.xyz), m);
    textureStore(gi_sky_out, hp, vec4(gi.sky_filter, 1.0));
    textureStore(gi_bounce_out, hp, vec4(gi.bounce, f32(m)));
}
