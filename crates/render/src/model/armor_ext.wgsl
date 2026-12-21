// Forward, opaque VXM2 shells only. Bevy 0.19.1 owns all PBR lighting.
#import bevy_pbr::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
}

@group(#{MATERIAL_BIND_GROUP}) @binding(100) var grain_texture: texture_2d<f32>;
@group(#{MATERIAL_BIND_GROUP}) @binding(101) var grain_sampler: sampler;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> FragmentOutput {
    var p = pbr_input_from_standard_material(in, front);
#ifdef VERTEX_TANGENTS
    let coord = in.uv * 100.0;
    let footprint = max(length(dpdx(coord)), length(dpdy(coord))) * 512.0;
    let fade = 1.0 - smoothstep(0.65, 3.5, footprint);
    let g = textureSample(grain_texture, grain_sampler, coord);
    let n = normalize(in.world_normal);
    let t = normalize(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz));
    let frame = mat3x3<f32>(t, cross(n, t) * in.world_tangent.w, n);
    let base = transpose(frame) * p.N;
    let xy = (g.rg * 2.0 - 1.0) * fade;
    let r = base + vec3<f32>(0.0, 0.0, 1.0);
    let u = vec3<f32>(-xy, sqrt(max(0.0, 1.0 - dot(xy, xy))));
    p.N = normalize(frame * (r * (dot(r, u) / max(r.z, 0.0001)) - u));
    p.material.perceptual_roughness = clamp(p.material.perceptual_roughness + (g.b - 0.5) * 0.16 * fade, 0.0, 1.0);
    p.material.base_color = vec4<f32>(p.material.base_color.rgb * (1.0 + (g.a - 0.5) * 0.08 * fade), p.material.base_color.a);
#endif
    var out: FragmentOutput;
    out.color = main_pass_post_lighting_processing(p, apply_pbr_lighting(p));
    return out;
}
