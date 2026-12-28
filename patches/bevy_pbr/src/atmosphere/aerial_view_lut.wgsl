#import bevy_pbr::{
    atmosphere::{
        bindings::settings,
        functions::{
            sample_density_lut, sample_local_inscattering, uv_to_ray_direction, get_aerial_origin,
            MIN_EXTINCTION, ABSORPTION_DENSITY, SCATTERING_DENSITY,
        },
    }
}


@group(0) @binding(13) var aerial_view_lut_out: texture_storage_3d<rgba16float, write>;

@compute
@workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) idx: vec3<u32>) {
    if any(idx.xy >= settings.aerial_view_lut_size.xy) { return; }

    let uv = (vec2<f32>(idx.xy) + 0.5) / vec2<f32>(settings.aerial_view_lut_size.xy);
    let ray_dir = uv_to_ray_direction(uv);
    let world_pos = get_aerial_origin(uv);
    let slices = f32(settings.aerial_view_lut_size.z);
    let steps = max(1u, settings.aerial_view_lut_samples);
    let unit_length = settings.aerial_view_lut_max_distance / (slices * slices);
    let paired = textureDimensions(aerial_view_lut_out).z == 2u * settings.aerial_view_lut_size.z;
    var total_inscattering = vec3(0.0);
    var total_depth = vec3(0.0);
    var throughput = vec3(1.0);

    for (var slice_i: u32 = 0; slice_i < settings.aerial_view_lut_size.z; slice_i++) {
        let k = f32(slice_i);
        let start = unit_length * k*k;
        let dt = unit_length * (2.*k + 1.) / f32(steps);
        for (var step_i: u32 = 0; step_i < steps; step_i++) {
            // The midpoint selects the source. Integrate the whole interval,
            // including the last half-step before every stored boundary.
            let t_i = start + (f32(step_i) + .5) * dt;
            let sample_pos = world_pos + ray_dir * t_i;
            let local_r = length(sample_pos);

            let absorption = sample_density_lut(local_r, ABSORPTION_DENSITY);
            let scattering = sample_density_lut(local_r, SCATTERING_DENSITY);
            let extinction = absorption + scattering;

            let sample_optical_depth = extinction * dt;
            let sample_transmittance = exp(-sample_optical_depth);

            let source = sample_local_inscattering(scattering, ray_dir, sample_pos);
            // Stable integral of exp(-tau) in the optically thin near slices.
            let tau = sample_optical_depth;
            let thin = dt * (vec3(1.) - tau * (vec3(.5) - tau * (1./6.)));
            let thick = (vec3(1.) - sample_transmittance) / max(extinction, MIN_EXTINCTION);
            let s_int = source * select(thick, thin, tau < vec3(.005));
            total_inscattering += throughput * s_int;

            total_depth += sample_optical_depth;
            throughput *= sample_transmittance;
            if !paired && all(throughput < vec3(0.001)) {
                break;
            }
        }

        // A cumulative integral stays monotonic even at high optical depth.
        let log_inscattering = log(max(total_inscattering, vec3(1e-12)));
        textureStore(aerial_view_lut_out, vec3(idx.xy, slice_i), vec4(log_inscattering, 0.0));
        if paired {
            let at = vec3(idx.xy, slice_i + settings.aerial_view_lut_size.z);
            textureStore(aerial_view_lut_out, at, vec4(min(total_depth, vec3(80.)), 0.));
        }
    }
}
