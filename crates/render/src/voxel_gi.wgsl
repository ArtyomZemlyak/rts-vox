// Half-resolution coarse voxel sky occlusion and single-bounce radiosity pass.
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
    let material = raw_material(vec3<i32>(floor(pos - normal * 0.08)));
    let m = select(material, 0u, material == 15u);
    let section_face = dot(p.section.xyz, p.section.xyz) > 0.5
        && abs(dot(pos, p.section.xyz) + p.section.w) < 0.04
        && dot(normal, -p.section.xyz) > 0.98;
    if section_face {
        textureStore(gi_sky_out, hp, vec4(0.0));
        textureStore(gi_bounce_out, hp, vec4(0.0));
        return;
    }
    let gi = voxel_sky_and_bounce(pos, normal, normalize(p.sun.xyz), m);
    textureStore(gi_sky_out, hp, vec4(gi.sky_filter, 1.0));
    textureStore(gi_bounce_out, hp, vec4(gi.bounce, f32(m)));
}
