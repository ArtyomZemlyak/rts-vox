// Depth + normal + motion-vector prepass and directional shadow cascade passes.
// Self-contained WGSL: no imports, no preprocessor directives, zero signed remainder, clamped indices.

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

struct FragmentViewUniform {
    clip_from_world: mat4x4<f32>,
    unjittered_clip_from_world: mat4x4<f32>,
    prev_clip_from_world: mat4x4<f32>,
    params: vec4<f32>,
    section: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view_uni: FragmentViewUniform;
@group(0) @binding(1) var<storage, read> slots: array<GpuFragmentSlot>;
@group(0) @binding(2) var<storage, read> active_motion: array<GpuActiveMotion>;
@group(0) @binding(3) var<storage, read> mesh_infos: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read> mesh_vertices: array<GpuMeshVertex>;
@group(0) @binding(5) var<storage, read> visible_meshlets: array<u32>;

struct PrepassOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) prev_world_pos: vec3<f32>,
    @location(3) @interpolate(flat) band: f32,
};

struct PrepassMotionOut {
    @location(0) normal: vec4<f32>,
    @location(1) motion: vec2<f32>,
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

fn eval_vertex(
    vertex_index: u32,
    instance_index: u32,
    out_pos: ptr<function, vec3<f32>>,
    out_prev_pos: ptr<function, vec3<f32>>,
    out_nrm: ptr<function, vec3<f32>>,
    out_band: ptr<function, f32>,
) -> bool {
    let vis_len = arrayLength(&visible_meshlets);
    let slots_len = arrayLength(&slots);
    let info_len = arrayLength(&mesh_infos);
    let vert_len = arrayLength(&mesh_vertices);
    if vis_len == 0u || slots_len == 0u || info_len == 0u || vert_len == 0u {
        *out_pos = vec3<f32>(0.0);
        *out_prev_pos = vec3<f32>(0.0);
        *out_nrm = vec3<f32>(0.0, 1.0, 0.0);
        return false;
    }
    let packed = visible_meshlets[min(instance_index, vis_len - 1u)];
    let slot_idx = packed >> 8u;
    let use_lod1 = (packed & 0x80u) != 0u;
    let local_meshlet = packed & 0x7fu;

    let slot = slots[min(slot_idx, slots_len - 1u)];
    let scale = slot.pos_scale.w;
    if scale <= 0.0 {
        *out_pos = vec3<f32>(0.0);
        *out_prev_pos = vec3<f32>(0.0);
        *out_nrm = vec3<f32>(0.0, 1.0, 0.0);
        return false;
    }

    let base_pos = slot.pos_scale.xyz;
    let base_rot = slot.rot_curr;
    var pos = base_pos;
    var rot = base_rot;
    var prev_pos = base_pos;
    var prev_rot = base_rot;
    let active_idx = slot.packed_meta.z;
    let alpha = view_uni.params.x;
    let prev_alpha = view_uni.params.y;
    if active_idx != 0xffffffffu && active_idx < arrayLength(&active_motion) {
        let motion = active_motion[active_idx];
        let rot_t = clamp(alpha, 0.0, 1.0);
        let prev_rot_t = clamp(prev_alpha, 0.0, 1.0);
        pos = base_pos - motion.delta_pos.xyz * (1.0 - alpha);
        rot = safe_normalize_q(mix(motion.rot_prev, base_rot, rot_t));
        // Preserve linear velocity extrapolation across sim-tick rollover (`prev_alpha` in `[-1, 0]`)
        // while keeping quaternion interpolation strictly within `[0, 1]`.
        prev_pos = base_pos - motion.delta_pos.xyz * (1.0 - prev_alpha);
        prev_rot = safe_normalize_q(mix(motion.rot_prev, base_rot, prev_rot_t));
    }

    let mesh_id = slot.packed_meta.x;
    let info = mesh_infos[min(mesh_id, info_len - 1u)];
    let first_meshlet = select(info.x, info.w, use_lod1);
    let v_idx = (first_meshlet + local_meshlet) * 48u + (vertex_index & 63u);
    let v = mesh_vertices[min(v_idx, vert_len - 1u)];

    let local_scaled = v.pos_shade.xyz * scale;
    *out_pos = pos + quat_rotate(rot, local_scaled);
    *out_prev_pos = prev_pos + quat_rotate(prev_rot, local_scaled);
    *out_nrm = safe_normalize_v3(quat_rotate(rot, v.normal_pad.xyz));
    // Nominal widths of tumbled steel (0.37) and scorched steel (0.60).
    // Only the colour pass needs per-pixel grain. Rocks and neutral test
    // chips keep the broad environment, with no local reflection ray.
    let m = slot.packed_meta.y >> 16u;
    *out_band = select(1., 2./3., m == 3u || m == 9u || m == 10u);
    return true;
}

@vertex
fn vs_prepass(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> PrepassOut {
    var world_pos: vec3<f32>;
    var prev_world_pos: vec3<f32>;
    var world_nrm: vec3<f32>;
    var band = 1.;
    if !eval_vertex(vertex_index, instance_index, &world_pos, &prev_world_pos, &world_nrm, &band) {
        return PrepassOut(
            vec4<f32>(0.0, 0.0, 0.0, 0.0),
            vec3<f32>(0.0, 1.0, 0.0),
            vec3<f32>(0.0),
            vec3<f32>(0.0),
            1.,
        );
    }
    let clip_pos = view_uni.clip_from_world * vec4<f32>(world_pos, 1.0);
    return PrepassOut(clip_pos, world_nrm, world_pos, prev_world_pos, band);
}

@fragment
fn fs_prepass(in: PrepassOut) -> @location(0) vec4<f32> {
    if dot(view_uni.section.xyz, view_uni.section.xyz) > 0.5 {
        if dot(in.world_pos, view_uni.section.xyz) + view_uni.section.w < 0.0 {
            discard;
        }
    }
    let n = safe_normalize_v3(in.world_normal);
    return vec4<f32>(n * 0.5 + vec3<f32>(0.5), in.band);
}

@fragment
fn fs_prepass_motion(in: PrepassOut) -> PrepassMotionOut {
    if dot(view_uni.section.xyz, view_uni.section.xyz) > 0.5 {
        if dot(in.world_pos, view_uni.section.xyz) + view_uni.section.w < 0.0 {
            discard;
        }
    }
    let n = safe_normalize_v3(in.world_normal);
    let curr_clip = view_uni.unjittered_clip_from_world * vec4<f32>(in.world_pos, 1.0);
    let prev_clip = view_uni.prev_clip_from_world * vec4<f32>(in.prev_world_pos, 1.0);
    var motion = vec2<f32>(2.0, 2.0);
    if curr_clip.w > 1e-6 && prev_clip.w > 1e-6 {
        motion = (curr_clip.xy / curr_clip.w - prev_clip.xy / prev_clip.w) * vec2<f32>(0.5, -0.5);
    }
    return PrepassMotionOut(vec4<f32>(n * 0.5 + vec3<f32>(0.5), in.band), motion);
}

@vertex
fn vs_shadow(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> @builtin(position) vec4<f32> {
    var world_pos: vec3<f32>;
    var prev_world_pos: vec3<f32>;
    var world_nrm: vec3<f32>;
    var band = 1.;
    if !eval_vertex(vertex_index, instance_index, &world_pos, &prev_world_pos, &world_nrm, &band) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    var clip_pos = view_uni.clip_from_world * vec4<f32>(world_pos, 1.0);
    // Orthographic directional shadow cascade: clamp near-plane casters onto z = w
    // so shadow casters between the sun and the cascade near plane are never clipped.
    clip_pos.z = min(clip_pos.z, clip_pos.w);
    return clip_pos;
}
