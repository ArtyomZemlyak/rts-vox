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

#ifdef LIGHTMAP
#import bevy_pbr::mesh_view_types::LIGHT_PROBE_FLAG_AFFECTS_LIGHTMAPPED_MESH_DIFFUSE;
#endif

const LIGHT_PROBE_FLAG_TOROIDAL_CLIPMAP: u32 = 4u;

#ifdef IRRADIANCE_VOLUMES_ARE_USABLE

struct IrradianceVolumeQuery {
    baked_irradiance: vec3<f32>,
    live_bounce: vec3<f32>,
    sky_vis_scale: f32,
    found_baked_diffuse: bool,
};

// See:
// https://advances.realtimerendering.com/s2006/Mitchell-ShadingInValvesSourceEngine.pdf
// Slide 28, "Ambient Cube Basis"
//
// Evaluates static baked irradiance volumes separately from a live GPU toroidal
// L1 radiance clipmap (`LIGHT_PROBE_FLAG_TOROIDAL_CLIPMAP`). When only a live
// toroidal clipmap is present (no baked probe matched), `found_baked_diffuse`
// remains `false` so `pbr_functions.wgsl` preserves `environment_map_light`'s
// Kulla-Conty rough-metal `FmsEms` and dielectric `Edss` energy conservation,
// modulating `environment_light.diffuse` by `sky_vis_scale` and adding
// `live_bounce * diffuse_color * diffuse_occlusion`.
fn irradiance_volume_eval(
    world_position: vec3<f32>,
    N: vec3<f32>,
    clusterable_object_index_ranges: ptr<function, ClusterableObjectIndexRanges>,
) -> IrradianceVolumeQuery {
    // Find all baked irradiance volumes that contain the fragment.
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

    if (total_weight > 0.0) {
        total_irradiance /= total_weight;
        return IrradianceVolumeQuery(total_irradiance, vec3(0.0f), 1.0f, true);
    }

    // Live GPU toroidal L1 radiance clipmap (`(Rx, 6*Ry, Rz)` Ambient Cube:
    // `+X, -X, +Y, -Y, +Z, -Z` stacked in Y; toroidal Repeat in X and Z,
    // clamped Y per band). Zero extra SSBOs.
    var has_clipmap = false;
    var live_bounce = vec3(0.0f);
    var sky_vis_scale = 1.0f;
    if (light_probes.irradiance_volume_count > 0) {
        let clip_idx = u32(clamp(light_probes.irradiance_volume_count - 1, 0, 7));
        let clip = light_probes.irradiance_volumes[clip_idx];
        if ((clip.flags & LIGHT_PROBE_FLAG_TOROIDAL_CLIPMAP) != 0u) {
            has_clipmap = true;
            if (clip.cubemap_index >= 0 && clip.intensity > 0.0f) {
            #ifdef MULTIPLE_LIGHT_PROBES_IN_ARRAY
                let clip_tex = irradiance_volumes[clip.cubemap_index];
            #else
                let clip_tex = irradiance_volume;
            #endif
                let atlas_res = vec3<f32>(textureDimensions(clip_tex));
                let rx = max(atlas_res.x, 1.0f);
                let ry = max(atlas_res.y * (1.0f / 6.0f), 1.0f);
                let rz = max(atlas_res.z, 1.0f);
                let dims = vec3<f32>(rx, ry, rz);
                // Normal bias matches `voxel_gi_common.wgsl` (`spacing * 0.22`) to prevent
                // subterranean black-probe bleed on grounded tanks, buildings, and foliage.
                let spacing = 1.0f / max(clip.parallax_correction_bounds.x * rx, 1e-6f);
                let biased_pos = world_position + N * (spacing * 0.22f);
                let lfw = transpose_affine_matrix(clip.light_from_world_transposed);
                let unit_pos = (lfw * vec4(biased_pos, 1.0f)).xyz;
                let rel = (unit_pos + vec3(0.5f)) * dims;
                let margin = min(rel, dims - rel);
                let falloff_hi = max(clip.falloff * dims, vec3(0.76f, 0.51f, 0.76f));
                let wx = smoothstep(0.75f, falloff_hi.x, margin.x);
                let wy = smoothstep(0.50f, falloff_hi.y, margin.y);
                let wz = smoothstep(0.75f, falloff_hi.z, margin.z);
                let clip_w = wx * wy * wz;
                if (clip_w > 0.0f) {
                    let inv_h = 1.0f / max(atlas_res.y, 1.0f);
                    let y_local = clamp((unit_pos.y + 0.5f) * ry, 0.502f, ry - 0.502f);
                    let u = biased_pos.x * clip.parallax_correction_bounds.x;
                    let w = biased_pos.z * clip.parallax_correction_bounds.z;
                    let fx = select(1.0f, 0.0f, N.x >= 0.0f);
                    let fy = select(3.0f, 2.0f, N.y >= 0.0f);
                    let fz = select(5.0f, 4.0f, N.z >= 0.0f);
                    let s_x = textureSampleLevel(clip_tex, irradiance_volume_sampler, vec3(u, (fx * ry + y_local) * inv_h, w), 0.0f);
                    let s_y = textureSampleLevel(clip_tex, irradiance_volume_sampler, vec3(u, (fy * ry + y_local) * inv_h, w), 0.0f);
                    let s_z = textureSampleLevel(clip_tex, irradiance_volume_sampler, vec3(u, (fz * ry + y_local) * inv_h, w), 0.0f);
                    let NN = N * N;
                    let bounce_rgb = max(s_x.rgb * NN.x + s_y.rgb * NN.y + s_z.rgb * NN.z, vec3(0.0f));
                    let sky_vis = clamp(s_x.a * NN.x + s_y.a * NN.y + s_z.a * NN.z, 0.0f, 1.0f);
                    live_bounce = bounce_rgb * (clip.intensity * clip_w);
                    sky_vis_scale = mix(1.0f, mix(0.72f, 1.0f, sky_vis), clip_w);
                }
            }
        }
    }

    // Standard baked-only views preserve Bevy's upstream `found_diffuse_indirect = true`;
    // toroidal clipmap views leave `found_baked_diffuse = false` so `environment_map_light`
    // retains Kulla-Conty `FmsEms` and dielectric `Edss`.
    return IrradianceVolumeQuery(vec3(0.0f), live_bounce, sky_vis_scale, !has_clipmap);
}

fn irradiance_volume_light(
    world_position: vec3<f32>,
    N: vec3<f32>,
    clusterable_object_index_ranges: ptr<function, ClusterableObjectIndexRanges>,
) -> vec3<f32> {
    let q = irradiance_volume_eval(world_position, N, clusterable_object_index_ranges);
    return select(q.live_bounce, q.baked_irradiance, q.found_baked_diffuse);
}

#endif  // IRRADIANCE_VOLUMES_ARE_USABLE
