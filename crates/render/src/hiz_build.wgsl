// 6-level reverse-Z max-depth Hi-Z pyramid builder + half-res 4-mip prev_hdr_color
// downsampler + 1-time water normal/foam packer.
// Self-contained WGSL: zero #import, zero #ifdef, zero signed remainder.

@group(0) @binding(0) var src_depth: texture_depth_2d;
@group(0) @binding(1) var dst_mip: texture_storage_2d<r32float, write>;
@group(0) @binding(2) var src_mip: texture_2d<f32>;

@group(0) @binding(3) var hdr_src: texture_2d<f32>;
@group(0) @binding(4) var linear_smp: sampler;
@group(0) @binding(5) var water_nrm_src: texture_2d<f32>;
@group(0) @binding(6) var water_foam_src: texture_2d<f32>;

struct FullscreenIn {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@compute @workgroup_size(8, 8, 1)
fn build_mip0(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst_mip);
    if gid.x >= dst_dims.x || gid.y >= dst_dims.y {
        return;
    }
    let src_u = max(textureDimensions(src_depth, 0), vec2<u32>(1u));
    let hi = vec2<i32>(src_u) - vec2<i32>(1, 1);
    // Exact conservative footprint [floor(k*src/dst), ceil((k+1)*src/dst) - 1]
    // so odd/NPOT viewports never drop any overlapping full-res occluder texel.
    let x0 = i32((gid.x * src_u.x) / dst_dims.x);
    let x1 = i32(((gid.x + 1u) * src_u.x - 1u) / dst_dims.x);
    let y0 = i32((gid.y * src_u.y) / dst_dims.y);
    let y1 = i32(((gid.y + 1u) * src_u.y - 1u) / dst_dims.y);

    var d = 0.0;
    for (var sy = y0; sy <= y1; sy = sy + 1) {
        for (var sx = x0; sx <= x1; sx = sx + 1) {
            d = max(d, textureLoad(src_depth, clamp(vec2<i32>(sx, sy), vec2<i32>(0), hi), 0));
        }
    }
    textureStore(dst_mip, vec2<i32>(gid.xy), vec4<f32>(d, 0.0, 0.0, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn downsample_mip(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst_mip);
    if gid.x >= dst_dims.x || gid.y >= dst_dims.y {
        return;
    }
    let src_dims = vec2<i32>(textureDimensions(src_mip, 0));
    let hi = max(src_dims - vec2<i32>(1, 1), vec2<i32>(0, 0));
    let base = vec2<i32>(gid.xy) * 2;

    var d = textureLoad(src_mip, clamp(base, vec2<i32>(0), hi), 0).r;
    d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), hi), 0).r);
    d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), hi), 0).r);
    d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), hi), 0).r);

    // Conservative NPOT reduction: when src = 2N + 1 -> dst = N, every cell k in 0..N
    // overlaps source texels {2k, 2k+1, 2k+2}, not just the last texel k == N - 1.
    let extra_x = ((u32(src_dims.x) & 1u) != 0u) && (base.x + 2 < src_dims.x);
    let extra_y = ((u32(src_dims.y) & 1u) != 0u) && (base.y + 2 < src_dims.y);
    if extra_x {
        d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(2, 0), vec2<i32>(0), hi), 0).r);
        d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(2, 1), vec2<i32>(0), hi), 0).r);
    }
    if extra_y {
        d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(0, 2), vec2<i32>(0), hi), 0).r);
        d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(1, 2), vec2<i32>(0), hi), 0).r);
    }
    if extra_x && extra_y {
        d = max(d, textureLoad(src_mip, clamp(base + vec2<i32>(2, 2), vec2<i32>(0), hi), 0).r);
    }
    textureStore(dst_mip, vec2<i32>(gid.xy), vec4<f32>(d, 0.0, 0.0, 1.0));
}

fn sanitize_hdr(c: vec3<f32>) -> vec3<f32> {
    let safe = select(vec3<f32>(0.0), c, c == c);
    return clamp(safe, vec3<f32>(0.0), vec3<f32>(16.0));
}

@fragment
fn fs_prev_hdr_downsample(in: FullscreenIn) -> @location(0) vec4<f32> {
    let dims = max(vec2<f32>(textureDimensions(hdr_src, 0)), vec2<f32>(1.0));
    let texel = vec2<f32>(1.0) / dims;
    let c0 = sanitize_hdr(textureSampleLevel(hdr_src, linear_smp, clamp(in.uv + vec2<f32>(-0.5, -0.5) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb);
    let c1 = sanitize_hdr(textureSampleLevel(hdr_src, linear_smp, clamp(in.uv + vec2<f32>( 0.5, -0.5) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb);
    let c2 = sanitize_hdr(textureSampleLevel(hdr_src, linear_smp, clamp(in.uv + vec2<f32>(-0.5,  0.5) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb);
    let c3 = sanitize_hdr(textureSampleLevel(hdr_src, linear_smp, clamp(in.uv + vec2<f32>( 0.5,  0.5) * texel, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb);
    let rgb = (c0 + c1 + c2 + c3) * 0.25;
    return vec4<f32>(rgb, 1.0);
}

@fragment
fn fs_water_mip_downsample(in: FullscreenIn) -> @location(0) vec4<f32> {
    let dims = max(vec2<f32>(textureDimensions(hdr_src, 0)), vec2<f32>(1.0));
    let texel = vec2<f32>(1.0) / dims;
    let c0 = textureSampleLevel(hdr_src, linear_smp, fract(in.uv + vec2<f32>(-0.5, -0.5) * texel), 0.0).rgb;
    let c1 = textureSampleLevel(hdr_src, linear_smp, fract(in.uv + vec2<f32>( 0.5, -0.5) * texel), 0.0).rgb;
    let c2 = textureSampleLevel(hdr_src, linear_smp, fract(in.uv + vec2<f32>(-0.5,  0.5) * texel), 0.0).rgb;
    let c3 = textureSampleLevel(hdr_src, linear_smp, fract(in.uv + vec2<f32>( 0.5,  0.5) * texel), 0.0).rgb;
    return vec4<f32>((c0 + c1 + c2 + c3) * 0.25, 1.0);
}

@fragment
fn fs_pack_water_norm_foam(in: FullscreenIn) -> @location(0) vec4<f32> {
    let nrm = textureSampleLevel(water_nrm_src, linear_smp, in.uv, 0.0).rg;
    let foam = textureSampleLevel(water_foam_src, linear_smp, in.uv, 0.0).r;
    return vec4<f32>(nrm.x, nrm.y, foam, 1.0);
}
