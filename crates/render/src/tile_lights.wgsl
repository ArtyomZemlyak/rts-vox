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
};

@group(0) @binding(0) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var<uniform> p: Params;
@group(0) @binding(4) var<storage, read_write> tile_masks: array<vec4<u32>>;

var<workgroup> has_surf: atomic<u32>;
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
    let rd = normalize(far.xyz / far.w - ro);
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
    let tile_idx = gid.x + tiles_x * gid.y;
    if tile_idx >= arrayLength(&tile_masks) { return; }
    let count = min(u32(p.energy_count.x), 24u);
    if count == 0u {
        if lane == 0u { tile_masks[tile_idx] = vec4(0u,0u,0u,pressure_mask(gid.xy,dims)); }
        return;
    }
    if lane == 0u {
        atomicStore(&has_surf, 0u);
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
    }
    workgroupBarrier();

    let px = vec2<i32>(gid.xy * 16u + lid.xy);
    if all(px < dims) {
        let uv = (vec2<f32>(px) + vec2(0.5)) / vec2<f32>(dims);
        let ndc = vec2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
        let near = p.world_from_clip * vec4(ndc, 1.0, 1.0);
        let ro = near.xyz / near.w;
        let d = textureLoad(depth_tex, px, 0);
        let opaque_mesh = p.world_from_clip * vec4(ndc, max(d, 0.00001), 1.0);
        let wpos_mesh = opaque_mesh.xyz / opaque_mesh.w;
        let ray_dist = length(wpos_mesh - ro);
        if ray_dist >= 4000000.0 {
            atomicStore(&ray_saturated, 1u);
        } else {
            atomicMax(&max_ray_u, u32(clamp(ceil(ray_dist), 0.0, 4000000.0)));
        }
        if d > 0.0 {
            atomicStore(&has_surf, 1u);
            let opaque_raw = p.world_from_clip * vec4(ndc, d, 1.0);
            let wpos_raw = opaque_raw.xyz / opaque_raw.w;
            let lo_p = min(wpos_mesh, wpos_raw);
            let hi_p = max(wpos_mesh, wpos_raw);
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
            if atomicLoad(&aabb_saturated) != 0u {
                atomicOr(&out_surf_terrain, 1u << lane);
                atomicOr(&out_surf_mesh, 1u << lane);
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
                if e.weapon.x > 3.5 && dsq >= 900.0 { strength = 0.0; }
                var tint = select(vec3(0.65, 1.0, 1.9), vec3(1.1, 0.45, 2.0), e.weapon.x > 1.5);
                if e.weapon.x > 2.5 { tint = select(vec3(1.8, 0.95, 0.32), e.control.xyz * 1.8, e.control.w > 0.5); }
                let peak_tint = max(tint.x, max(tint.y, tint.z));
                // Exact upper bound for terrain (`albedo = 1.0, gain = 125.0, IMPACT_LIGHT_EPSILON = 0.00025`).
                if peak_tint * strength * 125.0 / (60.0 + dsq) > 0.00024 {
                    atomicOr(&out_surf_terrain, 1u << lane);
                }
                // 0.75 * 0.82 diffuse + 3.2 specular < 4, including dark paint.
                if 4.0 * peak_tint * strength * 220.0 / (60.0 + dsq) > 0.00024 {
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
                    let dir = normalize(e.energy.xyz - e.beam.xyz + vec3(0.0001));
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
    workgroupBarrier();
    if lane == 0u {
        tile_masks[tile_idx] = vec4(
            atomicLoad(&out_surf_terrain),
            atomicLoad(&out_surf_mesh),
            atomicLoad(&out_vol),
            pressure_mask(gid.xy,dims),
        );
    }
}
