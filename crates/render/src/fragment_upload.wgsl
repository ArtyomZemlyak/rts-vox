// Sparse scatter upload of dirty fragment slots into the persistent GPU slot table.
// `patch_indices[0]` holds the active patch count; slot destinations follow at `1 + idx`.
// Self-contained WGSL: no imports, no preprocessor directives, clamped array indices.

struct GpuFragmentSlot {
    pos_scale: vec4<f32>,
    rot_curr: vec4<f32>,
    packed_meta: vec4<u32>,
};

@group(0) @binding(0) var<storage, read> patch_indices: array<u32>;
@group(0) @binding(1) var<storage, read> patch_slots: array<GpuFragmentSlot>;
@group(0) @binding(2) var<storage, read_write> slots: array<GpuFragmentSlot>;

@compute @workgroup_size(64)
fn scatter_patches(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(num_workgroups) num_wg: vec3<u32>,
    @builtin(local_invocation_index) local_idx: u32,
) {
    if arrayLength(&patch_indices) == 0u {
        return;
    }
    let idx = (wg_id.x + wg_id.y * num_wg.x) * 64u + local_idx;
    if idx >= patch_indices[0] || idx + 1u >= arrayLength(&patch_indices) || idx >= arrayLength(&patch_slots) {
        return;
    }
    let dst = patch_indices[idx + 1u];
    if dst < arrayLength(&slots) {
        slots[dst] = patch_slots[idx];
    }
}
