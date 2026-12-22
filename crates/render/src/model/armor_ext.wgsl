// Forward, opaque VXM2 shells only. Bevy 0.19.1 owns all PBR lighting.
#import bevy_pbr::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var grain_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var grain_sampler: sampler;
@group(#{MATERIAL_BIND_GROUP}) @binding(102) var<uniform> cavity_enabled: f32;

fn armor_unit(v:vec3<f32>,fallback:vec3<f32>)->vec3<f32> {
    let len2=dot(v,v);
    return select(fallback,v*inverseSqrt(max(len2,1e-10)),len2>1e-10);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var p = pbr_input_from_standard_material(in, front);
    let rough = p.material.perceptual_roughness;
    let emissive_peak = max(p.material.emissive.r, max(p.material.emissive.g, p.material.emissive.b));
    let coat = 1.0 - smoothstep(0.05, 0.35, emissive_peak);
#ifndef SCREEN_SPACE_AMBIENT_OCCLUSION
    // Bevy already estimates specular visibility in its SSAO variant. Else
    // reuse the filtered ORM read, excluding glass, lights and cold wrecks.
    let cavity = 1.0 - clamp(p.diffuse_occlusion.r, 0.0, 1.0);
    // Glossy titanium is metallic. Unpowered optical swatches are dielectric.
    let opaque = max(smoothstep(0.13, 0.17, rough), smoothstep(0.15, 0.55, p.material.metallic));
    let shell = coat * cavity_enabled * opaque;
    let visibility = 1.0 - shell * cavity * (0.40 + 0.40 * cavity);
    p.specular_occlusion = min(p.specular_occlusion, visibility);
#endif
#ifdef VERTEX_TANGENTS
#ifdef VERTEX_UVS_A
    let coord = in.uv * 100.0;
    let dcdx = dpdx(coord);
    let dcdy = dpdy(coord);
    let footprint = max(length(dcdx), length(dcdy)) * 512.0;
    var scale_guard = 1.0;
#ifdef VERTEX_POSITIONS
    let w_deriv = max(max(length(dpdx(in.world_position.xyz)), length(dpdy(in.world_position.xyz))), 1e-4);
    let uv_per_world = max(length(dcdx), length(dcdy)) / w_deriv;
    scale_guard = smoothstep(0.12, 0.55, uv_per_world);
#endif
    let surface_mask = smoothstep(0.14, 0.42, rough) * coat;
    let fade = (1.0 - smoothstep(0.65, 3.5, footprint)) * surface_mask * scale_guard;
    if fade > 0.001 {
        let g = textureSampleGrad(grain_texture, grain_sampler, coord, dcdx, dcdy);
        let n = armor_unit(in.world_normal, vec3(0.0, 1.0, 0.0));
        let axis = select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(n.y) > 0.9);
        let ortho = armor_unit(cross(n, axis), vec3(1.0, 0.0, 0.0));
        let t = armor_unit(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz), ortho);
        let frame = mat3x3<f32>(t, cross(n, t) * select(1.0, -1.0, in.world_tangent.w < 0.0), n);
        let base_raw = transpose(frame) * p.N;
        let base = armor_unit(vec3<f32>(base_raw.xy, max(base_raw.z, 0.05)), vec3<f32>(0.0, 0.0, 1.0));
        let rnm_gain = mix(0.20, 0.68, smoothstep(0.20, 0.65, rough));
        let xy = (g.rg * 2.0 - 1.0) * (fade * rnm_gain);
        let r = base + vec3<f32>(0.0, 0.0, 1.0);
        let u = vec3<f32>(-xy, sqrt(max(0.0, 1.0 - dot(xy, xy))));
        p.N = armor_unit(frame * (r * (dot(r, u) / max(r.z, 0.05)) - u), n);
        let gain = mix(0.08, 0.18, smoothstep(0.24, 0.55, rough));
        let floor_r = select(0.105, 0.78, rough >= 0.78);
        p.material.perceptual_roughness = clamp(rough + (g.b - 0.5) * gain * fade, floor_r, 1.0);
        p.material.base_color = vec4<f32>(p.material.base_color.rgb * (1.0 + (g.a - 0.5) * 0.035 * fade), p.material.base_color.a);
    }
#endif
#endif
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(p, apply_pbr_lighting(p));
    return out;
}
