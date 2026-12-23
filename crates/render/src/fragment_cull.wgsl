// 5-view GPU compute frustum, projected pixel size, cascade size, and LOD culler.
// Self-contained WGSL: no imports, no preprocessor directives, clamped array indices.

struct GpuFragmentSlot {
    pos_scale: vec4<f32>,
    rot_curr: vec4<f32>,
    packed_meta: vec4<u32>,
};

struct GpuActiveMotion {
    delta_pos: vec4<f32>,
    rot_prev: vec4<f32>,
};

struct IndirectArgs {
    vertex_count: u32,
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
};

struct FragmentCullUniform {
    main_clip_from_world: mat4x4<f32>,
    main_planes: array<vec4<f32>, 6>,
    cascade_clip_from_world: array<mat4x4<f32>, 4>,
    cascade_scales: array<vec4<f32>, 4>,
    params: vec4<f32>,
    section: vec4<f32>,
    counts: vec4<u32>,
};

@group(0) @binding(0) var<uniform> cull: FragmentCullUniform;
@group(0) @binding(1) var<storage, read> slots: array<GpuFragmentSlot>;
@group(0) @binding(2) var<storage, read> active_motion: array<GpuActiveMotion>;
@group(0) @binding(3) var<storage, read> mesh_infos: array<vec4<u32>>;
@group(0) @binding(4) var<storage, read_write> indirect_args: array<IndirectArgs>;
@group(0) @binding(5) var<storage, read_write> visible_meshlets: array<u32>;

fn emit_visible(view_idx: u32, slot_idx: u32, mesh_id: u32, use_lod1: bool) {
    let args_len = arrayLength(&indirect_args);
    let info_len = arrayLength(&mesh_infos);
    if view_idx >= args_len || info_len == 0u {
        return;
    }
    let info = mesh_infos[min(mesh_id, info_len - 1u)];
    if info.y == 0u {
        return;
    }
    let meshlet_count = select(info.y, 1u, use_lod1);
    let slice_cap = cull.counts.z;
    let base = atomicAdd(&indirect_args[view_idx].instance_count, meshlet_count);
    if base >= slice_cap {
        return;
    }
    let limit = min(meshlet_count, slice_cap - base);
    let slice_offset = view_idx * slice_cap;
    let lod_bit = select(0u, 0x80u, use_lod1);
    let vis_len = arrayLength(&visible_meshlets);
    for (var m = 0u; m < limit; m = m + 1u) {
        let out_idx = slice_offset + base + m;
        if out_idx < vis_len {
            visible_meshlets[out_idx] = (slot_idx << 8u) | lod_bit | (m & 0x7fu);
        }
    }
}

@compute @workgroup_size(64)
fn cull_fragments(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(num_workgroups) num_wg: vec3<u32>,
    @builtin(local_invocation_index) local_idx: u32,
) {
    let slot_idx = (wg_id.x + wg_id.y * num_wg.x) * 64u + local_idx;
    if slot_idx >= cull.counts.x || slot_idx >= arrayLength(&slots) {
        return;
    }
    let slot = slots[slot_idx];
    let scale = slot.pos_scale.w;
    if scale <= 0.0 {
        return;
    }

    var pos = slot.pos_scale.xyz;
    let active_idx = slot.packed_meta.z;
    let moving = active_idx != 0xffffffffu && active_idx < arrayLength(&active_motion);
    if moving {
        let motion = active_motion[active_idx];
        pos = pos - motion.delta_pos.xyz * (1.0 - cull.params.x);
    }

    let radius = bitcast<f32>(slot.packed_meta.w);
    let diameter = 2.0 * radius;
    let mesh_id = slot.packed_meta.x;

    // View 0: Main camera 6-plane frustum sphere test + pixel size cull/LOD.
    var vis_main = true;
    for (var p_i = 0u; p_i < 6u; p_i = p_i + 1u) {
        let pl = cull.main_planes[p_i];
        if dot(pl.xyz, pos) + pl.w < -radius {
            vis_main = false;
            break;
        }
    }
    if vis_main && dot(cull.section.xyz, cull.section.xyz) > 0.5 {
        if dot(pos, cull.section.xyz) + cull.section.w < -radius {
            vis_main = false;
        }
    }
    if vis_main {
        let clip = cull.main_clip_from_world * vec4<f32>(pos, 1.0);
        let px_diam = (diameter * cull.params.y) / max(clip.w, 1e-4);
        if px_diam >= 0.35 {
            let use_lod1 = px_diam < 2.2;
            emit_visible(0u, slot_idx, mesh_id, use_lod1);
        }
    }

    // Views 1..=num_cascades: Directional shadow cascades.
    // The main draw above keeps every visible chip. Moving fragments (including
    // the landing interpolation tick) must cover more of a shadow texel.
    let chip_radius = cull.params.w;
    if radius < chip_radius * select(1.0, 1.45, moving) { return; }
    let far_radius = cull.params.z * select(1.0, 1.20, moving);
    let min_texels = select(1.25, 1.85, moving && radius < far_radius);
    let n_cascades = min(cull.counts.y, 4u);
    for (var c = 0u; c < n_cascades; c = c + 1u) {
        if c >= 2u && radius < far_radius {
            continue;
        }
        let c_scale = cull.cascade_scales[c];
        if diameter < c_scale.w * min_texels {
            continue;
        }
        let c_clip = cull.cascade_clip_from_world[c] * vec4<f32>(pos, 1.0);
        let rx = radius * c_scale.x;
        let ry = radius * c_scale.y;
        let rz = radius * c_scale.z;
        if abs(c_clip.x) <= 1.0 + rx && abs(c_clip.y) <= 1.0 + ry && c_clip.z >= -rz {
            let use_lod1 = c > 0u;
            emit_visible(1u + c, slot_idx, mesh_id, use_lod1);
        }
    }
}

@compute @workgroup_size(8)
fn clamp_indirect(@builtin(local_invocation_index) idx: u32) {
    if idx < 5u && idx < arrayLength(&indirect_args) {
        atomicMin(&indirect_args[idx].instance_count, cull.counts.z);
    }
}
