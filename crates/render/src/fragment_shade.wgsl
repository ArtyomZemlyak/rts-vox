// Zero-overdraw fragment colour shading pass (mesh_shadows.wgsl is embedded between
// the uniform header and this body by fragment_gpu.rs, completely self-contained).

struct GpuFragmentSlot {
    pos_scale: vec4<f32>,
    rot_curr: vec4<f32>,
    packed_meta: vec4<u32>,
};

struct GpuActiveMotion {
    delta_pos: vec4<f32>,
    rot_prev: vec4<f32>,
};

struct GpuMeshVertex {
    pos_shade: vec4<f32>,
    normal_pad: vec4<f32>,
};

@group(0) @binding(1) var<storage, read> slots: array<GpuFragmentSlot>;
@group(0) @binding(2) var<storage, read> active_motion: array<GpuActiveMotion>;
@group(0) @binding(3) var<storage, read> mesh_infos: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read> mesh_vertices: array<GpuMeshVertex>;
@group(0) @binding(5) var<storage, read> palette: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read> visible_meshlets: array<u32>;

struct ShadeVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) albedo: vec3<f32>,
    @location(3) @interpolate(flat) material: u32,
};

fn safe_normalize_v3(v: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if len_sq > 1e-12 {
        return v * inverseSqrt(len_sq);
    }
    return vec3<f32>(0.0, 1.0, 0.0);
}

fn safe_normalize_q(q: vec4<f32>) -> vec4<f32> {
    let len_sq = dot(q, q);
    if len_sq > 1e-12 {
        return q * inverseSqrt(len_sq);
    }
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}

fn quat_rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

fn fragment_battle_energy_light(
    pos: vec3<f32>,
    normal: vec3<f32>,
    view_dir: vec3<f32>,
    albedo: vec3<f32>,
    is_steel: bool,
) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    let count = min(u32(max(p.energy_count.x, 0.0)), 24u);
    for (var i = 0u; i < count; i = i + 1u) {
        let e = p.energy_sources[i];
        if e.energy.w <= 0.0 && e.beam.w <= 0.0 {
            continue;
        }
        let centre = select(e.beam.xyz, e.energy.xyz, e.energy.w > 0.0);
        let delta = centre - pos;
        let dist_sq = dot(delta, delta);
        let dist = max(sqrt(dist_sq), 0.001);
        let dir = delta / dist;
        var strength = select(e.beam.w * e.beam.w, 1.0, e.energy.w > 0.0);
        if e.weapon.x > 2.5 {
            strength = e.energy.w;
        }
        var tint = select(vec3<f32>(0.65, 1.0, 1.9), vec3<f32>(1.1, 0.45, 2.0), e.weapon.x > 1.5);
        if e.weapon.x > 2.5 {
            tint = select(vec3<f32>(1.8, 0.95, 0.32), e.control.xyz * 1.8, e.control.w > 0.5);
        }
        let atten = strength * 60.0 / (60.0 + dist_sq);
        let n_dot_l = max(0.0, dot(normal, dir));
        if n_dot_l > 0.0 {
            light += albedo * tint * atten * n_dot_l;
            if is_steel {
                let h = safe_normalize_v3(dir + view_dir);
                let spec = pow(max(0.0, dot(normal, h)), 20.0) * 0.35;
                light += tint * atten * spec;
            }
        }
    }
    return light;
}

@vertex
fn vs_shade(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> ShadeVertexOut {
    let vis_len = arrayLength(&visible_meshlets);
    let slots_len = arrayLength(&slots);
    let info_len = arrayLength(&mesh_infos);
    let vert_len = arrayLength(&mesh_vertices);
    let pal_len = arrayLength(&palette);
    if vis_len == 0u || slots_len == 0u || info_len == 0u || vert_len == 0u || pal_len == 0u {
        return ShadeVertexOut(vec4<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0), 0u);
    }

    let packed = visible_meshlets[min(instance_index, vis_len - 1u)];
    let slot_idx = packed >> 8u;
    let use_lod1 = (packed & 0x80u) != 0u;
    let local_meshlet = packed & 0x7fu;

    let slot = slots[min(slot_idx, slots_len - 1u)];
    let scale = slot.pos_scale.w;
    if scale <= 0.0 {
        return ShadeVertexOut(vec4<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0), 0u);
    }

    var pos = slot.pos_scale.xyz;
    var rot = slot.rot_curr;
    let active_idx = slot.packed_meta.z;
    let alpha = p.look.z;
    if active_idx != 0xffffffffu && active_idx < arrayLength(&active_motion) {
        let motion = active_motion[active_idx];
        pos = pos - motion.delta_pos.xyz * (1.0 - alpha);
        rot = safe_normalize_q(mix(motion.rot_prev, rot, alpha));
    }

    let mesh_id = slot.packed_meta.x;
    let info = mesh_infos[min(mesh_id, info_len - 1u)];
    let first_meshlet = select(info.x, info.w, use_lod1);
    let v_idx = (first_meshlet + local_meshlet) * 48u + (vertex_index & 63u);
    let v = mesh_vertices[min(v_idx, vert_len - 1u)];

    let colour_id = slot.packed_meta.y & 0xffffu;
    let material = slot.packed_meta.y >> 16u;
    let base_col = palette[min(colour_id, pal_len - 1u)].rgb;
    let metric_mode = u32(max(p.look.y, 0.0));
    let shade = select(v.pos_shade.w, 1.0, metric_mode > 0u);
    let albedo = base_col * shade;

    let world_pos = pos + quat_rotate(rot, v.pos_shade.xyz * scale);
    let world_nrm = safe_normalize_v3(quat_rotate(rot, v.normal_pad.xyz));
    let clip_pos = p.clip_from_world * vec4<f32>(world_pos, 1.0);
    return ShadeVertexOut(clip_pos, world_pos, world_nrm, albedo, material);
}

@fragment
fn fs_shade(in: ShadeVertexOut) -> @location(0) vec4<f32> {
    if dot(p.section.xyz, p.section.xyz) > 0.5 {
        if dot(in.world_pos, p.section.xyz) + p.section.w < 0.0 {
            discard;
        }
    }
    let normal = safe_normalize_v3(in.world_normal);
    let sun = safe_normalize_v3(p.sun.xyz);
    let metric_mode = u32(max(p.look.y, 0.0));
    if metric_mode > 0u {
        let metric_shade = 0.55 + 0.45 * max(0.0, dot(normal, sun));
        return vec4<f32>(in.albedo * metric_shade, 1.0);
    }

    let a_pt = p.world_from_clip * vec4<f32>(0.0, 0.0, 1.0, 1.0);
    let b_pt = p.world_from_clip * vec4<f32>(0.0, 0.0, 0.5, 1.0);
    let cam_forward = safe_normalize_v3(b_pt.xyz / b_pt.w - a_pt.xyz / a_pt.w);
    var view_dir = -cam_forward;
    var ray_dist = max(0.0, dot(in.world_pos - a_pt.xyz / a_pt.w, cam_forward));
    if p.look.w < 0.5 {
        let to_cam = p.camera.xyz - in.world_pos;
        ray_dist = length(to_cam);
        view_dir = to_cam / max(ray_dist, 1e-4);
    }

    let n_dot_l = max(0.0, dot(normal, sun));
    var visibility = 0.0;
    if n_dot_l > 0.0 {
        visibility = mesh_sun_visibility(in.world_pos, normal);
    }
    let diffuse = n_dot_l * mix(0.04, 1.0, visibility);

    let hemi = 0.5 + 0.5 * normal.y;
    let sky_hemi = vec3<f32>(0.26, 0.34, 0.44);
    let ground_hemi = vec3<f32>(0.15, 0.11, 0.075);
    let ambient = mix(ground_hemi, sky_hemi, hemi);
    let sun_colour = vec3<f32>(1.0, 0.82, 0.55) * p.sun.w;

    let is_steel = in.material == 3u;
    var lit: vec3<f32>;
    if is_steel {
        // Metallic steel (metallic = 0.65, perceptual_roughness = 0.63).
        let diffuse_part = in.albedo * 0.35 * (ambient + sun_colour * diffuse);
        let env_refl = mix(in.albedo, vec3<f32>(0.30, 0.38, 0.48), 0.35) * 0.65 * (0.32 + 0.68 * hemi);
        let half_vec = safe_normalize_v3(sun + view_dir);
        let n_dot_h = max(0.0, dot(normal, half_vec));
        let f0 = mix(vec3<f32>(0.04), in.albedo, 0.65);
        let spec = f0 * pow(n_dot_h, 18.0) * 0.75 * n_dot_l * visibility * p.sun.w;
        lit = diffuse_part + env_refl + spec;
    } else {
        lit = in.albedo * (ambient + sun_colour * diffuse);
    }

    // HDR emissive for molten slag/metal materials (13 | 14 | 16).
    if in.material == 13u || in.material == 14u || in.material == 16u {
        lit += vec3<f32>(2.0, 0.3, 0.025);
    }

    lit += fragment_battle_energy_light(in.world_pos, normal, view_dir, in.albedo, is_steel);

    let vertical_scale = length(vec3<f32>(
        p.clip_from_world[0].y,
        p.clip_from_world[1].y,
        p.clip_from_world[2].y,
    ));
    let fog = 1.0 - exp(-ray_dist * p.sky.w * min(1.0, 250.0 * vertical_scale));
    return vec4<f32>(mix(lit, p.sky.rgb, fog), 1.0);
}
