// Half-resolution per-region organic volumetric plume integration `(L_i.rgb, T_i)`.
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

fn load_display_clamped(
    display_base: u32,
    side: u32,
    gas_base: u32,
    q: vec3<i32>,
    reg_cells: vec3<i32>,
    reg: GasRegionDraw,
) -> DisplayCell {
    if any(q < vec3(0)) || any(q >= reg_cells) {
        return DisplayCell(vec4(0.0), vec4(0.0));
    }
    if side > 0u && side <= 64u && all(q < vec3(i32(side))) {
        let c = vec3<u32>(q);
        return display[display_base + c.x + side * (c.y + side * c.z)];
    }
    return display_cell_at(gas_base, q, reg.origin.w, reg.charge.z, reg.control.y, reg.weapon.x, reg.source.w);
}

// Trilinear interpolation over the 64^3 DisplayCell grid removes all axis-aligned
// voxel steps and flat cubic cell faces from volumetric smoke plumes.
fn sample_display_smooth(
    pos_rel: vec3<f32>,
    edge: f32,
    reg_cells: vec3<i32>,
    reg: GasRegionDraw,
) -> DisplayCell {
    let side = reg.offsets.w;
    let gas_base = reg.offsets.x;
    let display_base = reg.offsets.y;
    let u = pos_rel / edge - vec3(0.5);
    let b = vec3<i32>(floor(u));
    // Fast empty-space skip: inspect the nearest cell first; if neither it nor the
    // coarse trilinear gas field can show, skip the 8-corner trilinear fetch.
    let nearest = clamp(vec3<i32>(floor(pos_rel / edge)), vec3(0), reg_cells - vec3(1));
    let probe = load_display_clamped(display_base, side, gas_base, nearest, reg_cells, reg);
    if !gas_may_show(field_at(gas_base, pos_rel / reg.origin.w)) && probe.detail.w <= 0.001 {
        return DisplayCell(vec4(0.0), vec4(0.0));
    }
    let f = fract(u);
    let s = f * f * (vec3(3.0) - 2.0 * f);
    let c000 = load_display_clamped(display_base, side, gas_base, b, reg_cells, reg);
    let c100 = load_display_clamped(display_base, side, gas_base, b + vec3(1, 0, 0), reg_cells, reg);
    let c010 = load_display_clamped(display_base, side, gas_base, b + vec3(0, 1, 0), reg_cells, reg);
    let c110 = load_display_clamped(display_base, side, gas_base, b + vec3(1, 1, 0), reg_cells, reg);
    let c001 = load_display_clamped(display_base, side, gas_base, b + vec3(0, 0, 1), reg_cells, reg);
    let c101 = load_display_clamped(display_base, side, gas_base, b + vec3(1, 0, 1), reg_cells, reg);
    let c011 = load_display_clamped(display_base, side, gas_base, b + vec3(0, 1, 1), reg_cells, reg);
    let c111 = load_display_clamped(display_base, side, gas_base, b + vec3(1, 1, 1), reg_cells, reg);

    let m00 = mix(c000.matter, c100.matter, s.x);
    let m10 = mix(c010.matter, c110.matter, s.x);
    let m01 = mix(c001.matter, c101.matter, s.x);
    let m11 = mix(c011.matter, c111.matter, s.x);
    let matter = mix(mix(m00, m10, s.y), mix(m01, m11, s.y), s.z);

    let d00 = mix(c000.detail, c100.detail, s.x);
    let d10 = mix(c010.detail, c110.detail, s.x);
    let d01 = mix(c001.detail, c101.detail, s.x);
    let d11 = mix(c011.detail, c111.detail, s.x);
    let detail = mix(mix(d00, d10, s.y), mix(d01, d11, s.y), s.z);
    return DisplayCell(matter, detail);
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
    let seg_start = max(t, max(ba.x, max(ba.y, ba.z)));
    let seg_end = min(end, min(bb.x, min(bb.y, bb.z)));
    if seg_end <= seg_start {
        textureStore(plume_out, hp, i32(ri), vec4(0.0, 0.0, 0.0, 1.0));
        return;
    }
    t = seg_start;

    let sun = normalize(p.sun.xyz);
    let is_steam = reg.weapon.x < -0.5;
    let age = reg.control.y / 60.0;
    let edge = max(reg.charge.z, 0.5);
    let step_base = edge * 0.92;
    // Spatial-only interleaved gradient jitter eliminates slice banding while freezing 100% on pause.
    let ign = fract(52.9829189 * fract(dot(vec2<f32>(fp), vec2(0.06711056, 0.00583715))));
    let reg_cells = max(vec3(1), vec3<i32>(round(vec3(f32(N) * reg.origin.w / edge))));
    let ro_rel = ro - reg.origin.xyz;
    let light_mask = plume_ray_energy_mask(ro, rd, t, seg_end);

    var light = vec3(0.0);
    var transmit = 1.0;
    t += ign * min(step_base * 0.65, (seg_end - t) * 0.5);

    for (var step_i = 0; step_i < 256; step_i++) {
        let rem = seg_end - t;
        if rem <= 1e-3 || transmit < 0.012 { break; }
        let dt = min(step_base, rem);
        let sample_t = t + 0.5 * dt;
        let pos_rel = ro_rel + rd * sample_t;
        let sample = sample_display_smooth(pos_rel, edge, reg_cells, reg);
        if sample.detail.w <= 0.001 {
            // Coarse empty space: take a slightly wider stride without skipping thin boundary wisps.
            t += min(step_base * 1.45, rem);
            continue;
        }
        let world_pos = ro + rd * sample_t;
        let gas_pos = pos_rel / reg.origin.w;
        let wisp = noise(pos_rel / (edge * 1.15) - vec3(0.0, p.weapon.y * 1.05, 0.0));
        let shaded = shade_organic_plume_sample(
            sample,
            reg.offsets.x,
            gas_pos,
            world_pos,
            rd,
            sun,
            reg.origin.w,
            reg.source.xyz,
            reg.source.w,
            reg.charge.w,
            reg.weapon.x,
            age,
            is_steam,
            light_mask,
            wisp,
        );
        if shaded.w > 0.0015 {
            let ext_scale = select(select(0.58, 0.78, reg.weapon.x > 0.5), 0.36, is_steam);
            let opacity = 1.0 - exp(-shaded.w * dt * reg.control.z * ext_scale * p.weapon.w);
            light += transmit * shaded.xyz * opacity;
            transmit *= 1.0 - opacity;
        }
        t += dt;
    }
    textureStore(plume_out, hp, i32(ri), plume_result(light, transmit, is_steam));
}
