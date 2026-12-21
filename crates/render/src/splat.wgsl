// Self-contained analytical 2D Gaussian splat fragment shader (Bevy 0.19).
// No preprocessor imports, shader defs, 64-bit integers, or signed modulo.
struct SplatVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(4) world_tangent: vec4<f32>,
    @location(5) color: vec4<f32>,
    @location(6) @interpolate(flat) instance_index: u32,
};

struct SplatUniform {
    tint: vec4<f32>,
    params: vec4<f32>,
};

@group(3) @binding(0) var<uniform> material: SplatUniform;

fn splat_gaussian(uv: vec2<f32>, sharpness: f32) -> f32 {
    let p = uv * 2.0 - vec2<f32>(1.0, 1.0);
    let r2 = dot(p, p);
    if r2 >= 1.0 {
        return 0.0;
    }
    let edge = 1.0 - r2;
    return exp(-0.5 * r2 * sharpness) * edge * edge;
}

@fragment
fn fragment(in: SplatVertexOutput) -> @location(0) vec4<f32> {
    let w = splat_gaussian(in.uv, material.params.x);
    if w <= 0.0005 {
        discard;
    }
    // Retain a small white-hot centre and a wider chromatic penumbra.
    let core = 1.0 + material.params.y * w * w * w;
    let rgb = in.color.rgb * material.tint.rgb * core;
    let alpha = in.color.a * material.tint.a * w;
    if material.params.z > 0.5 {
        return vec4<f32>(rgb * alpha, 0.0);
    }
    return vec4<f32>(rgb, clamp(alpha, 0.0, 1.0));
}
