// Sparse presentation updates. `spans[0]` holds the active descriptor count;
// each descriptor at `1 + span_id * 3` is `(destination, value offset, length)`
// in three u32s. Persistent buffers may retain larger capacity across frames.
@group(0) @binding(0) var<storage, read> spans: array<u32>;
@group(0) @binding(1) var<storage, read> values: array<u32>;
@group(0) @binding(2) var<storage, read_write> terrain: array<u32>;
@compute @workgroup_size(64)
fn apply(@builtin(workgroup_id) group: vec3<u32>,
         @builtin(local_invocation_index) lane: u32,
         @builtin(num_workgroups) groups: vec3<u32>) {
    if arrayLength(&spans) == 0u { return; }
    let span_id = (group.x + group.y * groups.x) * 4u + lane / 16u;
    if span_id >= spans[0] { return; }
    let descriptor = 1u + span_id * 3u;
    if descriptor + 2u >= arrayLength(&spans) { return; }
    let start = spans[descriptor];
    let offset = spans[descriptor + 1u];
    let length = spans[descriptor + 2u];
    for (var j = lane % 16u; j < length; j += 16u) {
        if start + j < arrayLength(&terrain) && offset + j < arrayLength(&values) {
            terrain[start + j] = values[offset + j];
        }
    }
}
