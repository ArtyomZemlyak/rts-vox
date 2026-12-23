// Shared by the reduced-resolution pass and the terrain edge fallback.
// Derive pitch from the actual allocation, including odd-sized views.
fn gi_pitch(full: vec2<i32>, reduced: vec2<i32>) -> i32 {
    return select(2, 3, any(full > 2 * reduced));
}
struct VoxelGi {
    sky_filter: vec3<f32>,
    bounce: vec3<f32>,
};
fn sample_coarse_voxel(q: vec3<i32>) -> u32 {
    if local_contains(vec3<f32>(q)) && f32(q.y) >= p.terrain_origin.w { return 0u; }
    if p.world_quality.x>0.5 && local_contains(vec3<f32>(q)) && all(p.terrain.xz<=vec2(1280.0)) {
        let col=relief_at(vec2<u32>(q.xz));
        let dy=q.y-i32(col&65535u);
        if col!=0u && dy>= -2 && dy<=2 {
            let dh=f32(i32((col>>21u)&1023u)-512)/128.0;
            return select(0u,(col>>16u)&15u,f32(dy)+0.5<dh);
        }
    }
    // A single probe cannot advance across empty space. The packed word
    // is cheaper than traversing both levels of brick bounds first.
    // Replacement crowns already cast raster shadows and transmit light.
    // Probing the hidden scaffold as well would light them a second time,
    // but only at bilateral hits. Keep non-forest wood and windows intact.
    let material = raw_material(q);
    if canopy_cell(vec2<u32>(q.xz), material) { return 0u; }
    return material;
}
fn ground_bounce_tint(hm: u32) -> vec3<f32> {
    if hm == 2u { return vec3(0.46, 0.43, 0.37); }
    if hm == 12u { return vec3(0.38, 0.35, 0.30); }
    if hm == 6u { return vec3(0.38, 0.35, 0.29); }
    if hm == 7u { return vec3(0.28, 0.38, 0.16); }
    if hm == 8u { return vec3(0.50, 0.36, 0.19); }
    return vec3(0.42, 0.26, 0.13);
}
fn is_bounce_ground(hm: u32) -> bool {
    return hm == 1u || hm == 2u || hm == 6u || hm == 7u || hm == 8u || hm == 12u;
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
    var dists = array<f32, 4>(4.5, 13.0, 25.5, 42.0);
    for (var i = 0u; i < 4u; i++) {
        var dir = dirs[i];
        let low_probe = i == 1u || i == 3u;
        if normal.y >= -0.35 && dot(dir, normal) < 0.05 {
            dir = safe_direction(dir - 2.0 * dot(dir, normal) * normal);
        } else if normal.y < -0.35 && low_probe {
            dir = safe_direction(vec3(dir.x, -0.46, dir.z));
        }
        var probe_sky = vec3(1.0);
        var leaf_hits = 0u;
        for (var s = 0u; s < 4u; s++) {
            let dist = dists[s];
            let hm = sample_coarse_voxel(vec3<i32>(floor(probe_origin + dir * dist)));
            if hm == 0u || hm == 15u { continue; }
            if hm == 4u {
                probe_sky = max(probe_sky * min(vec3(1.0), vec3(0.48, 0.78, 0.38) * (p.gi_knobs.x / 0.64)), vec3(0.16, 0.44, 0.11));
                bounce += vec3(0.32, 0.62, 0.22) * p.sun.w * (0.045 / f32(leaf_hits + 1u));
                leaf_hits += 1u;
                continue;
            }
            let occ = 1.0 - 0.52 * (dist - 4.5) / 37.5;
            probe_sky *= 1.0 - p.gi_knobs.y * occ;
            if hm == 13u || hm == 14u || hm == 16u {
                var slag = select(vec3(0.55, 0.17, 0.035), vec3(1.15, 0.28, 0.045), hm == 13u);
                if hm == 16u { slag = vec3(0.92, 0.44, 0.09); }
                bounce += slag * (1.0 - dist / 48.0) * 0.26 * vert_weight;
            } else if low_probe && vert_weight > 0.02 && is_bounce_ground(hm) {
                let prev_sp = probe_origin + dir * max(1.0, dist - 5.0);
                if sample_coarse_voxel(vec3<i32>(floor(prev_sp + sun * 6.0))) == 0u {
                    bounce += ground_bounce_tint(hm) * p.sun.w * (1.0 - dist / 48.0) * 0.24 * vert_weight;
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
        let foot_p = pos + normal * 6.0 - vec3(0.0, 4.5, 0.0);
        let fm = sample_coarse_voxel(vec3<i32>(floor(foot_p)));
        if fm == 13u || fm == 14u || fm == 16u {
            var slag_foot = select(vec3(0.50, 0.15, 0.03), vec3(1.05, 0.26, 0.04), fm == 13u);
            if fm == 16u { slag_foot = vec3(0.84, 0.40, 0.08); }
            bounce += slag_foot * 0.22 * vert_weight;
        } else if is_bounce_ground(fm) {
            if sample_coarse_voxel(vec3<i32>(floor(pos + normal * 6.0 + sun * 6.0))) == 0u {
                bounce += ground_bounce_tint(fm) * p.sun.w * 0.16 * vert_weight;
            }
        }
    }
    return VoxelGi(sky_sum, bounce * select(vec3(1.0),p.key_rgb.rgb*0.78,p.world_quality.z>0.5) * (p.gi_knobs.z / 0.54));
}
