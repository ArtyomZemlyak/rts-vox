// Half-resolution per-region cloud shadow `gas_shadow_at` and terrain/mesh impact
// shadow visibility `trace_terrain`, packed 16 bits per region into `rgba32uint`.
// `terrain_common.wgsl` and `gas_sampling.wgsl` are prepended by the host.
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(6) var normals: texture_2d<f32>;
struct GasRegionDraw {
    origin: vec4<f32>,
    source: vec4<f32>,
    weapon: vec4<f32>,
    charge: vec4<f32>,
    control: vec4<f32>,
    offsets: vec4<u32>,
};
struct GasRegions {
    count: vec4<u32>,
    regions: array<GasRegionDraw, 8>,
};
@group(0) @binding(14) var<uniform> gas_regions: GasRegions;
@group(0) @binding(19) var surf_out: texture_storage_2d<rgba32uint, write>;

const SURF_IMPACT_EPS: f32 = 0.00018;

fn surf_light_gain_for(charge_w: f32, source_w: f32) -> f32 {
    if charge_w < 0.5 { return 1.0; }
    let radius = min(source_w / 32.0, 1.0);
    return radius * radius;
}

fn surf_gas_shadow_at(reg: GasRegionDraw, pos: vec3<f32>, sun: vec3<f32>) -> f32 {
    if reg.control.z < 0.001 { return 1.0; }
    let first = (pos + sun * 9.0 - reg.origin.xyz) / reg.origin.w;
    let last = (pos + sun * 63.0 - reg.origin.xyz) / reg.origin.w;
    if any(max(first, last) <= vec3(-0.5)) || any(min(first, last) >= vec3(f32(N) + 0.5)) { return 1.0; }
    var density = 0.0;
    for (var j = 1; j <= 7; j++) {
        density += field_at(reg.offsets.x, (pos + sun * f32(j) * 9.0 - reg.origin.xyz) / reg.origin.w).w;
    }
    return exp(-density * 0.46);
}

@compute @workgroup_size(8, 8, 1)
fn build(@builtin(global_invocation_id) gid: vec3<u32>) {
    let half_dims = vec2<i32>(textureDimensions(surf_out));
    let hp = vec2<i32>(gid.xy);
    if any(hp >= half_dims) { return; }
    let region_count = min(gas_regions.count.x, 8u);
    if region_count == 0u || dot(p.section.xyz, p.section.xyz) > 0.5 {
        textureStore(surf_out, hp, vec4(0u));
        return;
    }
    let full_dims = vec2<i32>(textureDimensions(depth));
    let fp = min(hp * 2, full_dims - vec2(1));
    let d = textureLoad(depth, fp, 0);
    if d <= 0.0 {
        textureStore(surf_out, hp, vec4(0u));
        return;
    }
    let uv = (vec2<f32>(fp) + vec2(0.5)) / vec2<f32>(full_dims);
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = p.world_from_clip * vec4(ndc, 1.0, 1.0);
    let opaque = p.world_from_clip * vec4(ndc, d, 1.0);
    let world_pos = opaque.xyz / opaque.w;
    let maxdist = length(world_pos - near.xyz / near.w);
    let world_normal = textureLoad(normals, fp, 0).xyz * 2.0 - vec3(1.0);
    let m = surface_material(fp);
    let sun = safe_direction(p.sun.xyz);
    let fog_atten = exp(-maxdist * p.sky.w);

    var packed = array<u32, 4>(0u, 0u, 0u, 0u);
    for (var ri = 0u; ri < region_count; ri++) {
        let reg = gas_regions.regions[ri];
        let sh = surf_gas_shadow_at(reg, world_pos, sun);
        let sh_q = u32(round(clamp(sh, 0.0, 1.0) * 16383.0));
        var vis_bits = 0u;
        let is_steam = reg.weapon.x < -0.5;
        if !is_steam && reg.control.z > 0.001 {
            let age = reg.control.y / 60.0;
            let light_gain = surf_light_gain_for(reg.charge.w, reg.source.w);
            if m > 0u && m != 15u {
                let delta = reg.source.xyz - world_pos;
                let r = length(delta.xz);
                let needs_soot = m != 4u && r < 40.0 && age > 0.0;
                var flash = select(vec3(5.0, 0.75, 0.065), vec3(1.2, 1.65, 2.7), reg.weapon.x > 0.5);
                let decay = select(1.15, 4.0, reg.weapon.x > 0.5);
                var reach = 950.0;
                if reg.weapon.x > 1.5 { flash = vec3(1.1, 0.55, 2.1); reach = 400.0; }
                let direct = flash * light_gain * exp(-age * decay) * reach / (110.0 + dot(delta, delta))
                    * max(0.05, dot(world_normal, safe_direction(delta)));
                let peak = max(direct.x, max(direct.y, direct.z)) * reg.control.z * fog_atten;
                if needs_soot || peak > SURF_IMPACT_EPS {
                    let vis = length(delta)<=0.25 || trace_terrain(world_pos + world_normal * 0.45, safe_direction(delta), max(0.0, length(delta) - 5.0), true).material == 0u;
                    vis_bits = 0x4000u | select(0u, 0x8000u, vis);
                }
            } else if reg.weapon.z > 0.5 {
                let delta = reg.source.xyz - world_pos;
                let dist = length(delta);
                var pulse = 5.0 * exp(-age * select(1.15, 4.0, reg.weapon.x > 0.5)) * reg.control.z * light_gain;
                var peak_tint = 1.9;
                if reg.weapon.x > 1.5 { peak_tint = 2.0; pulse *= 0.7; }
                let upper = 4.0 * peak_tint * pulse * 220.0 / (60.0 + dist * dist) * max(0.0, dot(world_normal, safe_direction(delta)));
                if upper > SURF_IMPACT_EPS {
                    let vis = length(delta)<=0.25 || trace_terrain(world_pos + world_normal * 0.15, safe_direction(delta), max(0.0, dist - 0.25), false).material == 0u;
                    vis_bits = 0x4000u | select(0u, 0x8000u, vis);
                }
            }
        }
        let slot16 = (sh_q & 0x3fffu) | vis_bits;
        packed[ri >> 1u] |= slot16 << ((ri & 1u) * 16u);
    }
    textureStore(surf_out, hp, vec4(packed[0], packed[1], packed[2], packed[3]));
}
