#define_import_path bevy_pbr::irradiance_volume

#import bevy_pbr::light_probe::{
    light_probe_iterator_new,
    light_probe_iterator_next,
    transpose_affine_matrix,
}
#import bevy_pbr::mesh_view_bindings::{
    irradiance_volumes,
    irradiance_volume,
    irradiance_volume_sampler,
    light_probes,
};
#import bevy_pbr::clustered_forward::ClusterableObjectIndexRanges

#ifdef ENVIRONMENT_MAP
#ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
#import bevy_pbr::mesh_view_bindings::{diffuse_environment_maps, environment_map_sampler};
#else
#import bevy_pbr::mesh_view_bindings::{diffuse_environment_map, environment_map_sampler};
#endif
#endif

#ifdef LIGHTMAP
#import bevy_pbr::mesh_view_types::LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE;
#endif

const LIGHT_PROBE_FLAG_TOROIDAL_CLIPMAP: u32 = 4u;

fn iv_quat_rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn iv_sample_view_diffuse_env(N: vec3<f32>) -> vec3<f32> {
#ifdef ENVIRONMENT_MAP
    if (light_probes.view_cubemap_index < 0) {
        return vec3(0.0);
    }
    var dir = iv_quat_rotate(light_probes.view_rotation, N);
    dir.z = -dir.z;
#ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
    let diff = textureSampleLevel(
        diffuse_environment_maps[light_probes.view_cubemap_index],
        environment_map_sampler,
        dir,
        0.0,
    ).rgb;
#else
    let diff = textureSampleLevel(
        diffuse_environment_map,
        environment_map_sampler,
        dir,
        0.0,
    ).rgb;
#endif
    return diff * light_probes.intensity_for_view;
#else
    return vec3(0.0);
#endif
}

#ifdef IRRADIANCE_VOLUMES_ARE_USABLE

// See:
// https://advances.realtimerendering.com/s2006/Mitchell-ShadingInValvesSourceEngine.pdf
// Slide 28, "Ambient Cube Basis"
fn irradiance_volume_light(
    world_position: vec3<f32>,
    N: vec3<f32>,
    clusterable_object_index_ranges: ptr<function, ClusterableObjectIndexRanges>,
) -> vec3<f32> {
    // Find all irradiance volumes that contain the fragment. We're going to
    // accumulate all the irradiance from them in a weighted sum.
    var iterator = light_probe_iterator_new(
        world_position,
        /*is_irradiance_volume=*/ true,
        clusterable_object_index_ranges,
    );

    var total_weight = 0.0;
    var total_irradiance = vec3(0.0);

    while (true) {
        var query_result = light_probe_iterator_next(&iterator);

        // If there was no irradiance volume found, we're done.
        if (query_result.texture_index < 0) {
            break;
        }
        if ((query_result.flags & LIGHT_PROBE_FLAG_TOROIDAL_CLIPMAP) != 0u) {
            continue;
        }

        // If we're lightmapped, and the irradiance volume contributes no diffuse
        // light, then bail out.
    #ifdef LIGHTMAP
        if ((query_result.flags & LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE) == 0u) {
            continue;
        }
    #endif  // LIGHTMAP

    #ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
        let irradiance_volume_texture = irradiance_volumes[query_result.texture_index];
    #else
        let irradiance_volume_texture = irradiance_volume;
    #endif

        let atlas_resolution = vec3<f32>(textureDimensions(irradiance_volume_texture));
        let resolution = vec3<f32>(textureDimensions(irradiance_volume_texture) / vec3(1u, 2u, 3u));

        // Make sure to clamp to the edges to avoid texture bleed.
        var unit_pos = (query_result.light_from_world * vec4(world_position, 1.0f)).xyz;
        let stp = clamp((unit_pos + 0.5) * resolution, vec3(0.5f), resolution - vec3(0.5f));
        let uvw = stp / atlas_resolution;

        // The bottom half of each cube slice is the negative part, so choose it if applicable on each
        // slice.
        let neg_offset = select(vec3(0.0f), vec3(0.5f), N < vec3(0.0f));

        let uvw_x = uvw + vec3(0.0f, neg_offset.x, 0.0f);
        let uvw_y = uvw + vec3(0.0f, neg_offset.y, 1.0f / 3.0f);
        let uvw_z = uvw + vec3(0.0f, neg_offset.z, 2.0f / 3.0f);

        let rgb_x = textureSampleLevel(irradiance_volume_texture, irradiance_volume_sampler, uvw_x, 0.0).rgb;
        let rgb_y = textureSampleLevel(irradiance_volume_texture, irradiance_volume_sampler, uvw_y, 0.0).rgb;
        let rgb_z = textureSampleLevel(irradiance_volume_texture, irradiance_volume_sampler, uvw_z, 0.0).rgb;

        // Use Valve's formula to sample.
        let NN = N * N;
        total_irradiance += (rgb_x * NN.x + rgb_y * NN.y + rgb_z * NN.z) * query_result.intensity *
            query_result.weight;

        total_weight += query_result.weight;
    }

    // Live GPU toroidal L1 radiance clipmap (`(Rx, 6*Ry, Rz)` Ambient Cube:
    // `+X, -X, +Y, -Y, +Z, -Z` stacked in Y; toroidal Repeat in X and Z,
    // clamped Y per band). Zero extra SSBOs.
    var has_clipmap = false;
    if (light_probes.irradiance_volume_count > 0) {
        let clip_idx = u32(clamp(light_probes.irradiance_volume_count - 1, 0, 7));
        let clip = light_probes.irradiance_volumes[clip_idx];
        if ((clip.flags & LIGHT_PROBE_FLAG_TOROIDAL_CLIPMAP) != 0u) {
            has_clipmap = true;
            if (total_weight < 0.999 && clip.cubemap_index >= 0 && clip.intensity > 0.0) {
                let lfw = transpose_affine_matrix(clip.light_from_world_transposed);
                let unit_pos = (lfw * vec4(world_position, 1.0f)).xyz;
                let falloff = max(clip.falloff, vec3(0.0001f));
                let axis_w = saturate((1.0f - 2.0f * abs(unit_pos)) / (2.0f * falloff));
                let clip_w = min(min(axis_w.x, axis_w.y), axis_w.z);
                if (clip_w > 0.0f) {
                #ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
                    let clip_tex = irradiance_volumes[clip.cubemap_index];
                #else
                    let clip_tex = irradiance_volume;
                #endif
                    let atlas_res = vec3<f32>(textureDimensions(clip_tex));
                    let ry = max(atlas_res.y * (1.0f / 6.0f), 1.0f);
                    let inv_h = 1.0f / max(atlas_res.y, 1.0f);
                    let y_local = clamp((unit_pos.y + 0.5f) * ry, 0.5f, ry - 0.5f);
                    let u = world_position.x * clip.parallax_correction_bounds.x;
                    let w = world_position.z * clip.parallax_correction_bounds.z;
                    let fx = select(1.0f, 0.0f, N.x >= 0.0f);
                    let fy = select(3.0f, 2.0f, N.y >= 0.0f);
                    let fz = select(5.0f, 4.0f, N.z >= 0.0f);
                    let s_x = textureSampleLevel(clip_tex, irradiance_volume_sampler, vec3(u, (fx * ry + y_local) * inv_h, w), 0.0f);
                    let s_y = textureSampleLevel(clip_tex, irradiance_volume_sampler, vec3(u, (fy * ry + y_local) * inv_h, w), 0.0f);
                    let s_z = textureSampleLevel(clip_tex, irradiance_volume_sampler, vec3(u, (fz * ry + y_local) * inv_h, w), 0.0f);
                    let NN = N * N;
                    let bounce_rgb = max(s_x.rgb * NN.x + s_y.rgb * NN.y + s_z.rgb * NN.z, vec3(0.0f));
                    let sky_vis = clamp(s_x.a * NN.x + s_y.a * NN.y + s_z.a * NN.z, 0.0f, 1.0f);
                    let env_diff = iv_sample_view_diffuse_env(N);
                    let clip_irrad = env_diff * mix(0.72f, 1.0f, sky_vis) + bounce_rgb * clip.intensity;
                    let rem_w = (1.0f - total_weight) * clip_w;
                    total_irradiance += clip_irrad * rem_w;
                    total_weight += rem_w;
                }
            }
        }
    }

    // Preserve seamless view diffuse environment lighting outside the L1 clipmap
    // or when the clipmap is inactive (Legacy/F3), since Bevy sets
    // `found_diffuse_indirect = true` whenever `IRRADIANCE_VOLUME` is active.
    if (has_clipmap && total_weight < 0.999) {
        let env_diff = iv_sample_view_diffuse_env(N);
        total_irradiance += env_diff * (1.0f - total_weight);
        total_weight = 1.0f;
    }

    if (total_weight != 0.0) {
        total_irradiance /= total_weight;
    }

    return total_irradiance;
}

#endif  // IRRADIANCE_VOLUMES_ARE_USABLE
