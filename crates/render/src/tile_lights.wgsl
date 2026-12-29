// Conservative 16x16 screen-tile culling for up to 24 battle energy lights and
// volumetric bolts/strikes. Preserves ascending 0..24 light evaluation order.
struct EnergySource { energy:vec4<f32>, beam:vec4<f32>, weapon:vec4<f32>, control:vec4<f32> };
struct Params {
    world_from_clip: mat4x4<f32>, camera: vec4<f32>, origin: vec4<f32>, source: vec4<f32>,
    control: vec4<f32>, chemistry: vec4<f32>, charge: vec4<f32>, terrain: vec4<f32>,
    terrain_origin: vec4<f32>,
    clip_from_world: mat4x4<f32>, sun: vec4<f32>, sky: vec4<f32>,
    energy:vec4<f32>, beam:vec4<f32>, weapon:vec4<f32>, look:vec4<f32>, distant:vec4<f32>, distant_bounds:vec4<f32>,
    energy_count:vec4<f32>, energy_sources:array<EnergySource,24>,
    terrain_wrap:vec4<f32>,
    section:vec4<f32>,
    gi_knobs:vec4<f32>,
    key_rgb:vec4<f32>, world_quality:vec4<f32>, ripples:array<vec4<f32>,8>,
    pressure:array<vec4<f32>,8>, pressure_age:array<vec4<f32>,2>,
    terrain_pbr:vec4<f32>, sky_sh:array<vec4<f32>,7>,
    survey_grid:vec4<f32>, survey_apron:vec4<f32>,
    light_meter:vec4<f32>,
    stable_from_clip:mat4x4<f32>, previous_from_clip:mat4x4<f32>,
};

@group(0) @binding(0) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var<uniform> p: Params;
@group(0) @binding(4) var<storage, read_write> tile_masks: array<vec4<u32>>;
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
struct GpuCombatLight {
    pos_radius: vec4<f32>,
    color_flags: vec4<f32>,
};
struct CombatLightBuffer {
    header: vec4<u32>,
    lights: array<GpuCombatLight, 64>,
};
@group(0) @binding(13) var<storage, read> combat_lights: CombatLightBuffer;
@group(0) @binding(14) var<uniform> gas_regions: GasRegions;
@group(0) @binding(23) var water_depth: texture_depth_2d;

var<workgroup> has_surf: atomic<u32>;
var<workgroup> has_any_surf: atomic<u32>;
var<workgroup> aabb_saturated: atomic<u32>;
var<workgroup> bmin_x: atomic<u32>;
var<workgroup> bmin_y: atomic<u32>;
var<workgroup> bmin_z: atomic<u32>;
var<workgroup> bmax_x: atomic<u32>;
var<workgroup> bmax_y: atomic<u32>;
var<workgroup> bmax_z: atomic<u32>;
var<workgroup> max_ray_u: atomic<u32>;
var<workgroup> ray_saturated: atomic<u32>;
var<workgroup> out_surf_terrain: atomic<u32>;
var<workgroup> out_surf_mesh: atomic<u32>;
var<workgroup> out_vol: atomic<u32>;
var<workgroup> out_gas_vol: atomic<u32>;
var<workgroup> out_gas_recv: atomic<u32>;
var<workgroup> out_combat_lo: atomic<u32>;
var<workgroup> out_combat_hi: atomic<u32>;

// Receiver-relative support of the trilinear density field along a solar ray.
// Parallel axes either exclude the ray or impose no finite distance bound.
fn smoke_span(lo:vec3<f32>,hi:vec3<f32>,sun:vec3<f32>)->vec2<f32> {
    let parallel=abs(sun)<vec3(1.e-8);
    if any(parallel & ((lo>vec3(0.)) | (hi<vec3(0.)))) {return vec2(0.);}
    let inv=vec3(1.)/select(sun,vec3(1.),parallel);
    let a=select(min(lo*inv,hi*inv),vec3(-1.e12),parallel);
    let b=select(max(lo*inv,hi*inv),vec3(1.e12),parallel);
    return vec2(max(.25,max(a.x,max(a.y,a.z))),min(b.x,min(b.y,b.z)));
}

fn safe_dir(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-10));
}

fn bias_floor(v: f32) -> u32 {
    return u32(clamp(floor(v * 4.0) + 131072.0, 0.0, 524287.0));
}
fn bias_ceil(v: f32) -> u32 {
    return u32(clamp(ceil(v * 4.0) + 131072.0, 0.0, 524287.0));
}
fn unbias(u: u32) -> f32 {
    return (f32(u) - 131072.0) * 0.25;
}
fn ray_at_uv(uv: vec2<f32>) -> array<vec3<f32>, 2> {
    let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = p.world_from_clip * vec4(ndc, 1.0, 1.0);
    let far = p.world_from_clip * vec4(ndc, 0.00001, 1.0);
    let ro = near.xyz / near.w;
    let rd = safe_dir(far.xyz / far.w - ro);
    return array<vec3<f32>, 2>(ro, rd);
}
// Exact Euclidean distance between finite ray segment `[ro, ro + rd * limit]` and `[a, b]`.
fn seg_dist(ro: vec3<f32>, rd: vec3<f32>, a: vec3<f32>, b: vec3<f32>, limit: f32) -> f32 {
    let v = b - a;
    let vv = dot(v, v);
    if vv <= 0.0001 {
        let t0 = clamp(dot(a - ro, rd), 0.0, limit);
        return length(ro + rd * t0 - a);
    }
    let w = ro - a;
    let rv = dot(rd, v);
    let denom = vv - rv * rv;
    var u0 = 0.0;
    if denom > 0.0001 {
        u0 = clamp((dot(v, w) - rv * dot(rd, w)) / denom, 0.0, 1.0);
    }
    let t1 = clamp(dot(a + v * u0 - ro, rd), 0.0, limit);
    let u1 = clamp(dot(ro + rd * t1 - a, v) / vv, 0.0, 1.0);
    let t2 = clamp(dot(a + v * u1 - ro, rd), 0.0, limit);
    let u2 = clamp(dot(ro + rd * t2 - a, v) / vv, 0.0, 1.0);
    return length(ro + rd * t2 - (a + v * u2));
}

// The fourth word is independent of the 24 light bits. Reject a front only
// when its enclosing volume lies wholly outside a clip-space tile plane.
// The bound uses the maximum possible |ndc|, including a perspective near cut.
fn pressure_mask(tile:vec2<u32>,dims:vec2<i32>)->u32 {
    let size=vec2<f32>(dims);
    let centre=(vec2<f32>(tile)*16.0+8.0)*2.0/size-1.0;
    let m=transpose(p.clip_from_world);
    let scale=vec2(length(m[0].xyz),length(m[1].xyz))+vec2(length(m[3].xyz));
    var mask=0u;
    for(var i=0u;i<8u;i++) {
        let f=p.pressure[i];
        if f.w==0.0 {break;}
        let clip=p.clip_from_world*vec4(f.xyz,1.0);
        let radius=select(2.0+1.21*abs(f.w),2.0*f.w,f.w>0.0);
        let d=abs(vec2(clip.x,-clip.y)-centre*clip.w);
        if all(d<=scale*radius+vec2(17.0)*abs(clip.w)/size) {mask|=1u<<i;}
    }
    return mask;
}

@compute @workgroup_size(16, 16, 1)
fn build(
    @builtin(workgroup_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(local_invocation_index) lane: u32,
) {
    let dims = vec2<i32>(textureDimensions(depth_tex));
    let tiles_x = (u32(dims.x) + 15u) >> 4u;
    let tiles_y = (u32(dims.y) + 15u) >> 4u;
    if gid.x >= tiles_x || gid.y >= tiles_y { return; }
    let tile_count = tiles_x * tiles_y;
    let tile_idx = gid.x + tiles_x * gid.y;
    if tile_idx >= arrayLength(&tile_masks) { return; }
    let count = min(u32(p.energy_count.x), 24u);
    let reg_count = min(gas_regions.count.x, 8u);
    let combat_count = min(combat_lights.header.x, 64u);
    if count == 0u && reg_count == 0u && combat_count == 0u {
        if lane == 0u {
            tile_masks[tile_idx] = vec4(0u,0u,0u,pressure_mask(gid.xy,dims)|0x01000000u);
            if tile_count + tile_idx < arrayLength(&tile_masks) {
                tile_masks[tile_count + tile_idx] = vec4(0u, 0u, 0u, 0x64000000u);
            }
        }
        return;
    }
    if lane == 0u {
        atomicStore(&has_surf, 0u);
        atomicStore(&has_any_surf, 0u);
        atomicStore(&aabb_saturated, 0u);
        atomicStore(&bmin_x, 0xffffffffu);
        atomicStore(&bmin_y, 0xffffffffu);
        atomicStore(&bmin_z, 0xffffffffu);
        atomicStore(&bmax_x, 0u);
        atomicStore(&bmax_y, 0u);
        atomicStore(&bmax_z, 0u);
        atomicStore(&max_ray_u, 0u);
        atomicStore(&ray_saturated, 0u);
        atomicStore(&out_surf_terrain, 0u);
        atomicStore(&out_surf_mesh, 0u);
        atomicStore(&out_vol, 0u);
        atomicStore(&out_gas_vol, 0u);
        atomicStore(&out_gas_recv, 0u);
        atomicStore(&out_combat_lo, 0u);
        atomicStore(&out_combat_hi, 0u);
    }
    workgroupBarrier();

    let px = vec2<i32>(gid.xy * 16u + lid.xy);
    if all(px < dims) {
        let uv = (vec2<f32>(px) + vec2(0.5)) / vec2<f32>(dims);
        let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let near = p.world_from_clip * vec4(ndc, 1.0, 1.0);
        let ro = near.xyz / near.w;
        let d = textureLoad(depth_tex, px, 0);
        let wd = select(0.0, textureLoad(water_depth, px, 0), p.world_quality.w >= 0.5);
        let d_any = max(d, wd);
        let opaque_mesh = p.world_from_clip * vec4(ndc, max(d, 0.00001), 1.0);
        let wpos_mesh = opaque_mesh.xyz / opaque_mesh.w;
        let ray_dist = length(wpos_mesh - ro);
        if ray_dist >= 4000000.0 {
            atomicStore(&ray_saturated, 1u);
        } else {
            atomicMax(&max_ray_u, u32(clamp(ceil(ray_dist), 0.0, 4000000.0)));
        }
        if d_any > 0.0 {
            atomicStore(&has_any_surf, 1u);
            if d > 0.0 {
                atomicStore(&has_surf, 1u);
            }
            let opaque_raw = p.world_from_clip * vec4(ndc, d_any, 1.0);
            let wpos_raw = opaque_raw.xyz / opaque_raw.w;
            var lo_p = wpos_raw;
            var hi_p = wpos_raw;
            if d > 0.0 {
                let bed_raw = p.world_from_clip * vec4(ndc, d, 1.0);
                let wpos_bed = bed_raw.xyz / bed_raw.w;
                lo_p = min(lo_p, min(wpos_mesh, wpos_bed));
                hi_p = max(hi_p, max(wpos_mesh, wpos_bed));
            }
            if any(lo_p < vec3(-32700.0)) || any(hi_p > vec3(98200.0)) {
                atomicStore(&aabb_saturated, 1u);
            } else {
                atomicMin(&bmin_x, bias_floor(lo_p.x));
                atomicMin(&bmin_y, bias_floor(lo_p.y));
                atomicMin(&bmin_z, bias_floor(lo_p.z));
                atomicMax(&bmax_x, bias_ceil(hi_p.x));
                atomicMax(&bmax_y, bias_ceil(hi_p.y));
                atomicMax(&bmax_z, bias_ceil(hi_p.z));
            }
        }
    }
    workgroupBarrier();

    if lane < count {
        let e = p.energy_sources[lane];
        // 1. Surface light culling against the tile's exact opaque world AABB.
        if atomicLoad(&has_surf) != 0u && (e.energy.w > 0.0 || e.beam.w > 0.0) {
            let terrain_only = e.weapon.x > 4.5;
            if atomicLoad(&aabb_saturated) != 0u {
                atomicOr(&out_surf_terrain, 1u << lane);
                if !terrain_only {
                    atomicOr(&out_surf_mesh, 1u << lane);
                }
            } else {
                let tmin = vec3(unbias(atomicLoad(&bmin_x)), unbias(atomicLoad(&bmin_y)), unbias(atomicLoad(&bmin_z)));
                let tmax = vec3(unbias(atomicLoad(&bmax_x)), unbias(atomicLoad(&bmax_y)), unbias(atomicLoad(&bmax_z)));
                let centre = select(e.beam.xyz, e.energy.xyz, e.energy.w > 0.0);
                let closest = clamp(centre, tmin, tmax);
                let dsq = dot(centre - closest, centre - closest);
                var strength = select(e.beam.w * e.beam.w, 1.0, e.energy.w > 0.0);
                if e.weapon.x > 2.5 { strength = e.energy.w; }
                // AABB distance is a lower bound. Keep the same compact support
                // as both receivers without attenuating at the tile centre.
                if terrain_only {
                    let r_max = max(e.weapon.z, 1.0);
                    if dsq >= r_max * r_max { strength = 0.0; }
                } else if e.weapon.x > 3.5 && dsq >= 900.0 {
                    strength = 0.0;
                }
                var tint = select(vec3(0.65, 1.0, 1.9), vec3(1.1, 0.45, 2.0), e.weapon.x > 1.5);
                if e.weapon.x > 2.5 { tint = select(vec3(1.8, 0.95, 0.32), e.control.xyz * 1.8, e.control.w > 0.5); }
                let peak_tint = max(tint.x, max(tint.y, tint.z));
                // Exact upper bound for terrain (`albedo = 1.0, gain = 125.0, IMPACT_LIGHT_EPSILON = 0.00025`).
                if peak_tint * strength * 125.0 / (60.0 + dsq) > 0.00024 {
                    atomicOr(&out_surf_terrain, 1u << lane);
                }
                // 0.75 * 0.82 diffuse + 3.2 specular < 4, including dark paint.
                if !terrain_only && 4.0 * peak_tint * strength * 220.0 / (60.0 + dsq) > 0.00024 {
                    atomicOr(&out_surf_mesh, 1u << lane);
                }
            }
        }
        // 2. Volumetric bolt/strike culling against the tile's camera ray bundle.
        if p.energy_count.w >= 0.5 && e.weapon.x >= 0.5 && e.weapon.x <= 2.5 {
            if atomicLoad(&ray_saturated) != 0u {
                atomicOr(&out_vol, 1u << lane);
            } else {
                let fdims = vec2<f32>(dims);
                let p0 = vec2<f32>(gid.xy * 16u);
                let p1 = min(p0 + vec2(16.0), fdims);
                let mid = ray_at_uv((p0 + p1) * 0.5 / fdims);
                let c00 = ray_at_uv(p0 / fdims);
                let c10 = ray_at_uv(vec2(p1.x, p0.y) / fdims);
                let c01 = ray_at_uv(vec2(p0.x, p1.y) / fdims);
                let c11 = ray_at_uv(p1 / fdims);
                let spread0 = max(
                    max(length(c00[0] - mid[0]), length(c10[0] - mid[0])),
                    max(length(c01[0] - mid[0]), length(c11[0] - mid[0])),
                ) * 1.02;
                let spread_slope = max(
                    max(length(c00[1] - mid[1]), length(c10[1] - mid[1])),
                    max(length(c01[1] - mid[1]), length(c11[1] - mid[1])),
                ) * 1.02;
                let min_cos = max(
                    min(
                        min(dot(c00[1], mid[1]), dot(c10[1], mid[1])),
                        min(dot(c01[1], mid[1]), dot(c11[1], mid[1])),
                    ),
                    0.25,
                );
                let max_ray = f32(atomicLoad(&max_ray_u)) / min_cos + 2.0;
                var hit_vol = false;
                if e.beam.w > 0.01 {
                    let r_muz = max(18.0, 2.8 * (0.6 + e.beam.w * 2.5));
                    let t_proj = clamp((dot(e.beam.xyz - mid[0], mid[1]) + spread0 + r_muz) / min_cos, 0.0, max_ray);
                    let pad = spread0 + spread_slope * t_proj + 2.0;
                    if seg_dist(mid[0], mid[1], e.beam.xyz, e.beam.xyz, max_ray) <= r_muz + pad {
                        hit_vol = true;
                    }
                }
                if !hit_vol && e.energy.w > 0.0 {
                    let dir = safe_dir(e.energy.xyz - e.beam.xyz);
                    let rear = max(min(82.0, length(e.energy.xyz - e.beam.xyz)), e.energy.w * 3.6 + 4.0);
                    let a = e.energy.xyz - dir * rear;
                    let b = e.energy.xyz + dir * (e.energy.w * 3.6 + 4.0);
                    let r_fly = max(22.0, e.energy.w * 5.0);
                    let t_proj = clamp((max(dot(a - mid[0], mid[1]), dot(b - mid[0], mid[1])) + spread0 + r_fly) / min_cos, 0.0, max_ray);
                    let pad = spread0 + spread_slope * t_proj + 2.0;
                    if seg_dist(mid[0], mid[1], a, b, max_ray) <= r_fly + pad {
                        hit_vol = true;
                    }
                }
                if !hit_vol && e.control.z > 0.5 {
                    let age = e.control.y / 60.0;
                    if age < 1.05 {
                        let a = select(e.energy.xyz, mix(e.beam.xyz, e.energy.xyz, 0.55), age < 0.13);
                        let r_strike = 100.0;
                        let t_proj = clamp((max(dot(a - mid[0], mid[1]), dot(e.energy.xyz - mid[0], mid[1])) + spread0 + r_strike) / min_cos, 0.0, max_ray);
                        let pad = spread0 + spread_slope * t_proj + 2.0;
                        if seg_dist(mid[0], mid[1], a, e.energy.xyz, max_ray) <= r_strike + pad {
                            hit_vol = true;
                        }
                    }
                }
                if hit_vol {
                    atomicOr(&out_vol, 1u << lane);
                }
            }
        }
    }
    if lane >= 32u && lane < 32u + reg_count {
        let ri = lane - 32u;
        let reg = gas_regions.regions[ri];
        if reg.control.z >= 0.001 {
            let bit = 1u << ri;
            let start = reg.offsets.z;
            let has_bounds = start + 5u < arrayLength(&gas_bounds) && gas_bounds[start + 3u] != 0u;
            var low = vec3(0.0);
            var high = vec3(0.0);
            if has_bounds {
                low = vec3<f32>(vec3(48u - gas_bounds[start], 48u - gas_bounds[start + 1u], 48u - gas_bounds[start + 2u])) * reg.origin.w;
                high = vec3<f32>(vec3(gas_bounds[start + 3u], gas_bounds[start + 4u], gas_bounds[start + 5u])) * reg.origin.w;
                if atomicLoad(&ray_saturated) != 0u {
                    atomicOr(&out_gas_vol, bit);
                } else {
                    let jitter = vec3(0.5 * reg.origin.w + 2.0 * reg.charge.z);
                    let box_min = reg.origin.xyz + low - jitter;
                    let box_max = reg.origin.xyz + high + jitter;
                    let bc = 0.5 * (box_min + box_max);
                    let br = length(0.5 * max(box_max - box_min, vec3(0.0))) + 1.5;
                    let fdims = vec2<f32>(dims);
                    let p0 = vec2<f32>(gid.xy * 16u);
                    let p1 = min(p0 + vec2(16.0), fdims);
                    let mid = ray_at_uv((p0 + p1) * 0.5 / fdims);
                    let c00 = ray_at_uv(p0 / fdims);
                    let c10 = ray_at_uv(vec2(p1.x, p0.y) / fdims);
                    let c01 = ray_at_uv(vec2(p0.x, p1.y) / fdims);
                    let c11 = ray_at_uv(p1 / fdims);
                    let spread0 = max(
                        max(length(c00[0] - mid[0]), length(c10[0] - mid[0])),
                        max(length(c01[0] - mid[0]), length(c11[0] - mid[0])),
                    ) * 1.02;
                    let spread_slope = max(
                        max(length(c00[1] - mid[1]), length(c10[1] - mid[1])),
                        max(length(c01[1] - mid[1]), length(c11[1] - mid[1])),
                    ) * 1.02;
                    let min_cos = max(
                        min(
                            min(dot(c00[1], mid[1]), dot(c10[1], mid[1])),
                            min(dot(c01[1], mid[1]), dot(c11[1], mid[1])),
                        ),
                        0.25,
                    );
                    let max_ray = f32(atomicLoad(&max_ray_u)) / min_cos + 2.0;
                    let t_proj = clamp((dot(bc - mid[0], mid[1]) + spread0 + br) / min_cos, 0.0, max_ray);
                    let pad = spread0 + spread_slope * t_proj + 2.0;
                    if seg_dist(mid[0], mid[1], bc, bc, max_ray) <= br + pad {
                        atomicOr(&out_gas_vol, bit);
                    }
                }
            }
            if atomicLoad(&has_any_surf) != 0u {
                if atomicLoad(&aabb_saturated) != 0u {
                    atomicOr(&out_gas_recv, bit);
                } else {
                    let tmin = vec3(unbias(atomicLoad(&bmin_x)), unbias(atomicLoad(&bmin_y)), unbias(atomicLoad(&bmin_z)));
                    let tmax = vec3(unbias(atomicLoad(&bmax_x)), unbias(atomicLoad(&bmax_y)), unbias(atomicLoad(&bmax_z)));
                    var hit_recv = false;
                    if has_bounds {
                        let sun = safe_dir(p.sun.xyz);
                        let pad = vec3(reg.origin.w * 0.5 + 2.5);
                        let span = smoke_span(low + reg.origin.xyz - tmax - pad, high + reg.origin.xyz - tmin + pad, sun);
                        hit_recv = sun.y > 0.0 && span.y > span.x;
                    }
                    if !hit_recv && atomicLoad(&has_surf) != 0u && reg.weapon.x >= -0.5 {
                        let near_xz = clamp(reg.source.xz, tmin.xz, tmax.xz);
                        let d_xz = reg.source.xz - near_xz;
                        if dot(d_xz, d_xz) < 1380.0 {
                            hit_recv = true;
                        } else {
                            let near_p = clamp(reg.source.xyz, tmin, tmax);
                            let d_3d = reg.source.xyz - near_p;
                            let dsq_3d = dot(d_3d, d_3d);
                            let age = reg.control.y / 60.0;
                            let r_norm = min(reg.source.w / 32.0, 1.0);
                            let s_gain = select(1.0, r_norm * r_norm, reg.charge.w >= 0.5);
                            let gain = s_gain * reg.control.z * exp(-age * select(1.15, 4.0, reg.weapon.x > 0.5));
                            let max_bound = select(4513.0 / (110.0 + dsq_3d), 8500.0 / (60.0 + dsq_3d), reg.weapon.z > 0.5);
                            if max_bound * gain > 0.00024 {
                                hit_recv = true;
                            }
                        }
                    }
                    if hit_recv {
                        atomicOr(&out_gas_recv, bit);
                    }
                }
            }
        }
    }
    if lane >= 64u && lane < 64u + combat_count {
        let ci = lane - 64u;
        let cl = combat_lights.lights[ci];
        let radius = cl.pos_radius.w;
        if atomicLoad(&has_surf) != 0u && radius > 0.5 {
            var hit_combat = false;
            if atomicLoad(&aabb_saturated) != 0u {
                hit_combat = true;
            } else {
                let tmin = vec3(unbias(atomicLoad(&bmin_x)), unbias(atomicLoad(&bmin_y)), unbias(atomicLoad(&bmin_z)));
                let tmax = vec3(unbias(atomicLoad(&bmax_x)), unbias(atomicLoad(&bmax_y)), unbias(atomicLoad(&bmax_z)));
                let closest = clamp(cl.pos_radius.xyz, tmin, tmax);
                let delta = cl.pos_radius.xyz - closest;
                let dsq = dot(delta, delta);
                let peak = max(cl.color_flags.x, max(cl.color_flags.y, cl.color_flags.z));
                if dsq < radius * radius && peak / (60.0 + dsq) > 0.00024 {
                    hit_combat = true;
                }
            }
            if hit_combat {
                if ci < 32u {
                    atomicOr(&out_combat_lo, 1u << ci);
                } else {
                    atomicOr(&out_combat_hi, 1u << (ci - 32u));
                }
            }
        }
    }
    workgroupBarrier();
    if lane == 0u {
        let gas_packed = ((atomicLoad(&out_gas_vol) & 0xffu) << 8u)
            | ((atomicLoad(&out_gas_recv) & 0xffu) << 16u)
            | 0x01000000u;
        tile_masks[tile_idx] = vec4(
            atomicLoad(&out_surf_terrain),
            atomicLoad(&out_surf_mesh),
            atomicLoad(&out_vol),
            (pressure_mask(gid.xy,dims) & 0xffu) | gas_packed,
        );
        if tile_count + tile_idx < arrayLength(&tile_masks) {
            let clo = atomicLoad(&out_combat_lo);
            let chi = atomicLoad(&out_combat_hi);
            let active_in_tile = countOneBits(clo) + countOneBits(chi);
            tile_masks[tile_count + tile_idx] = vec4(
                clo,
                chi,
                active_in_tile,
                0x64000000u | (combat_count & 0xffu),
            );
        }
    }
}
