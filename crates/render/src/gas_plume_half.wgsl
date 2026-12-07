// Half-resolution per-region volumetric plume integration `(L_i.rgb, T_i)`.
// `terrain_common.wgsl` and `gas_sampling.wgsl` are prepended by the host.
@group(0) @binding(2) var depth: texture_depth_2d;
@group(0) @binding(8) var<storage, read> display: array<DisplayCell>;
@group(0) @binding(12) var<storage, read> gas_bounds: array<u32>;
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
@group(0) @binding(17) var plume_out: texture_storage_2d_array<rgba16float, write>;

fn plume_hot_for(weapon_x: f32, t: f32) -> vec3<f32> {
    if weapon_x > 1.5 {
        return mix(mix(vec3(0.05, 0.03, 0.09), vec3(0.55, 0.25, 1.1), smoothstep(0.9, 1.7, t)),
            vec3(2.4, 1.3, 4.2), smoothstep(1.8, 2.9, t));
    }
    if weapon_x > 0.5 {
        return mix(mix(vec3(0.045, 0.09, 0.17), vec3(0.20, 0.55, 1.8), smoothstep(0.9, 1.8, t)),
            vec3(0.45, 1.65, 5.2), smoothstep(2.2, 3.2, t));
    }
    let red = vec3(1.3, 0.025, 0.001);
    let orange = vec3(3.8, 0.42, 0.008);
    let gold = vec3(4.8, 1.25, 0.04);
    let white = vec3(9.0, 5.8, 2.0);
    return mix(mix(red, orange, smoothstep(0.7, 1.4, t)), mix(gold, white, smoothstep(2.5, 3.1, t)), smoothstep(1.6, 2.4, t));
}

@compute @workgroup_size(8, 8, 1)
fn build(@builtin(global_invocation_id) gid: vec3<u32>) {
    let ri = gid.z;
    let region_count = min(gas_regions.count.x, 8u);
    if ri >= region_count { return; }
    let half_dims = vec2<i32>(textureDimensions(plume_out));
    let hp = vec2<i32>(gid.xy);
    if any(hp >= half_dims) { return; }
    let reg = gas_regions.regions[ri];
    if reg.control.z < 0.001 || dot(p.section.xyz, p.section.xyz) > 0.5 {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let bbase = reg.offsets.z;
    if gas_bounds[bbase + 3u] == 0u {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let full_dims = vec2<i32>(textureDimensions(depth));
    let fp = min(hp * 2, full_dims - vec2(1));
    let uv = (vec2<f32>(fp) + vec2(0.5)) / vec2<f32>(full_dims);
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = p.world_from_clip * vec4(ndc, 1.0, 1.0);
    let far = p.world_from_clip * vec4(ndc, 0.00001, 1.0);
    let ro = near.xyz / near.w;
    let rd = normalize(far.xyz / far.w - ro);
    let d = textureLoad(depth, fp, 0);
    let opaque = p.world_from_clip * vec4(ndc, max(d, 0.00001), 1.0);
    let maxdist = length(opaque.xyz / opaque.w - ro);
    let inv = 1.0 / select(vec3(1e-30), rd, rd != vec3(0.0));
    let lo = (reg.origin.xyz - ro) * inv;
    let hi = (reg.origin.xyz + vec3(f32(N) * reg.origin.w) - ro) * inv;
    let a = min(lo, hi);
    let b = max(lo, hi);
    var t = max(0.0, max(a.x, max(a.y, a.z)));
    let end = min(maxdist, min(b.x, min(b.y, b.z)));
    if end <= t {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let low = vec3<f32>(vec3(48u - gas_bounds[bbase], 48u - gas_bounds[bbase + 1u], 48u - gas_bounds[bbase + 2u]));
    let high = vec3<f32>(vec3(gas_bounds[bbase + 3u], gas_bounds[bbase + 4u], gas_bounds[bbase + 5u]));
    let padding = vec3(0.5 * reg.origin.w + 2.0 * reg.charge.z);
    let blo = (reg.origin.xyz + low * reg.origin.w - padding - ro) * inv;
    let bhi = (reg.origin.xyz + high * reg.origin.w + padding - ro) * inv;
    let ba = min(blo, bhi);
    let bb = max(blo, bhi);
    if min(end, min(bb.x, min(bb.y, bb.z))) < max(t, max(ba.x, max(ba.y, ba.z))) {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let sun = normalize(p.sun.xyz);
    let is_steam = reg.weapon.x < -0.5;
    let age = reg.control.y / 60.0;
    var light = vec3(0.0);
    var transmit = 1.0;
    let edge = reg.charge.z;
    var normal = vec3(0.0, 1.0, 0.0);
    let side = reg.offsets.w;
    let gas_base = reg.offsets.x;
    let display_base = reg.offsets.y;
    let reg_cells = max(vec3(1), vec3<i32>(round(vec3(f32(N) * reg.origin.w / edge))));
    let ro_rel = ro - reg.origin.xyz;
    for (var step_i = 0; step_i < 360; step_i++) {
        let rem = end - t;
        if rem <= 1e-4 || transmit < 0.012 { break; }
        let sample_t = min(t + min(0.002, 0.5 * rem), end);
        let pos_rel = ro_rel + rd * sample_t;
        let vi = clamp(vec3<i32>(floor(pos_rel / edge)), vec3(0), reg_cells - vec3(1));
        let centre = (vec3<f32>(vi) + vec3(0.5)) * edge;
        let gas_pos = centre / reg.origin.w;
        var sample: DisplayCell;
        if side > 0u && side <= 64u && all(vi >= vec3(0)) && all(vi < vec3(i32(side))) {
            let cell = vec3<u32>(vi);
            sample = display[display_base + cell.x + side * (cell.y + side * cell.z)];
        } else {
            sample = display_cell_at(gas_base, vi, reg.origin.w, reg.charge.z, reg.control.y, reg.weapon.x, reg.source.w);
        }
        let gm = sample.matter;
        let pos_t_rel = ro_rel + rd * t;
        let face_rel = select(vec3<f32>(vi), vec3<f32>(vi) + vec3(1.0), rd > vec3(0.0)) * edge;
        let distance = select((face_rel - pos_t_rel) * inv, vec3(1e30), rd == vec3(0.0));
        let dt = max(0.005, min(distance.x, min(distance.y, distance.z)));
        let opt_dt = min(dt, rem);
        if gas_may_show(gm) {
            let detail = sample.detail.x;
            let grain = sample.detail.y;
            let occupancy = sample.detail.w;
            if occupancy > 0.12 + grain * 0.15 {
                let shade = 0.37 + 0.63 * max(0.0, dot(normal, sun));
                let self_shadow = sample.detail.z;
                let dust = 1.0 - smoothstep(26.0, 49.0, reg.origin.y + centre.y);
                let base = mix(vec3(0.105, 0.12, 0.135), vec3(0.21, 0.16, 0.095), dust);
                let interior_glow = field_at(gas_base, gas_pos + rd * 2.5).x;
                var inner_colour = select(vec3(0.26, 0.048, 0.004), vec3(0.04, 0.07, 0.12), reg.weapon.x > 0.5);
                if reg.weapon.x > 1.5 { inner_colour = vec3(0.07, 0.03, 0.13); }
                var fire_phase = 1.0;
                if reg.weapon.x <= 0.5 {
                    let flame_pattern = smoothstep(0.42, 0.78, detail * 0.80 + grain * 0.20);
                    let fire_end = mix(0.65, 1.20, clamp((reg.source.w - 24.0) / 56.0, 0.0, 1.0));
                    fire_phase = (1.0 - smoothstep(0.06, fire_end, age + (grain - 0.5) * 0.38)) * flame_pattern;
                }
                let smoke = base * (0.23 + shade * self_shadow * 1.55) +
                    inner_colour * interior_glow * exp(-age * 0.45) * fire_phase;
                let temperature = gm.x * 1.6 + 0.3 + (detail - 0.45) * 0.8;
                let energy_mottle = smoothstep(0.36, 0.79, detail * 0.55 + grain * 0.45);
                let glow = select(smoothstep(0.7, 1.18, temperature) * fire_phase,
                    smoothstep(1.15, 2.55, temperature) * mix(0.08, 1.0, energy_mottle), reg.weapon.x > 0.5);
                let radiance = plume_hot_for(reg.weapon.x, select(min(temperature, 2.35), temperature, reg.weapon.x > 0.5));
                let flame_light = select(0.30 + shade * 0.40, 0.48 + shade * 0.52, reg.weapon.x > 0.5);
                var colour = mix(smoke, radiance * flame_light, glow);
                if is_steam {
                    colour = mix(vec3(0.44, 0.50, 0.57), vec3(0.78, 0.83, 0.88), shade * self_shadow);
                }
                let density = max(0.0, occupancy - (0.12 + grain * 0.15));
                let ext_scale = select(select(0.55, 0.75, reg.weapon.x > 0.5), 0.36, is_steam);
                let opacity = 1.0 - exp(-density * opt_dt * reg.control.z * ext_scale * p.weapon.w);
                light += transmit * colour * opacity;
                transmit *= 1.0 - opacity;
            }
        }
        normal = vec3(0.0);
        if distance.x <= distance.y && distance.x <= distance.z { normal.x = -sign(rd.x); }
        else if distance.y <= distance.z { normal.y = -sign(rd.y); }
        else { normal.z = -sign(rd.z); }
        t += dt + 0.004;
    }
    textureStore(plume_out, hp, i32(ri), vec4(light, transmit));
}
