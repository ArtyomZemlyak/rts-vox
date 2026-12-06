// One workgroup per physical 8^3 brick of the wrapped material window.
// Each brick packs `(min_y & 0xff) | (ceiling << 8) | (oct_mask << 16)` in one `u32`,
// where `oct_mask` is the 8-bit occupancy bitmap of its 2x2x2 octants (`4^3` voxels in
// `build`, `16^3` child octants in `reduce`) in `ox + 2 * (oy + 2 * oz)` order.
@group(0) @binding(0) var<uniform> config: vec4<u32>; // voxel dims, count
@group(0) @binding(1) var<storage, read> terrain: array<u32>;
@group(0) @binding(2) var<storage, read> dirty: array<u32>;
@group(0) @binding(3) var<storage, read_write> bricks: array<u32>;
@group(0) @binding(4) var<storage, read> dirty_coarse: array<u32>;

var<workgroup> ceiling: atomic<u32>;
var<workgroup> min_y: atomic<u32>;
var<workgroup> oct_mask: atomic<u32>;

@compute @workgroup_size(64)
fn build(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let item = group.x + group.y * 65535u;
    let count = config.w & 0x7fffffffu;
    if item >= count { return; }
    var index = item;
    if (config.w & 0x80000000u) == 0u { index = dirty[item]; }
    let dims = config.xyz / 8u;
    let b = vec3(index % dims.x, index / dims.x % dims.y, index / (dims.x * dims.y));
    if lane == 0u {
        atomicStore(&ceiling, 0u);
        atomicStore(&min_y, 8u);
        atomicStore(&oct_mask, 0u);
    }
    workgroupBarrier();
    let ly = lane & 7u;
    let lz = lane >> 3u;
    let y = b.y * 8u + ly;
    let z = b.z * 8u + lz;
    let row = terrain[b.x + dims.x * (y + config.y * z)];
    if row != 0u {
        atomicMax(&ceiling, ly + 1u);
        atomicMin(&min_y, ly);
        var xbits = 0u;
        if (row & 0x0000ffffu) != 0u { xbits |= 1u; }
        if (row & 0xffff0000u) != 0u { xbits |= 2u; }
        let oct_shift = 2u * ((ly >> 2u) + 2u * (lz >> 2u));
        atomicOr(&oct_mask, xbits << oct_shift);
    }
    workgroupBarrier();
    if lane == 0u {
        let c = atomicLoad(&ceiling);
        let my = select(0u, atomicLoad(&min_y), c > 0u);
        bricks[index] = (my & 0xffu) | ((c & 0xffu) << 8u) | ((atomicLoad(&oct_mask) & 0xffu) << 16u);
    }
}

// The coarse 32^3 level follows the fine level in the same buffer. This
// dispatch runs after all fine writes, so removals update bounds and masks.
@compute @workgroup_size(64)
fn reduce(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let dims = config.xyz / 32u;
    var index = group.x;
    if (config.w & 0x80000000u) == 0u { index = dirty_coarse[group.x]; }
    if index >= dims.x * dims.y * dims.z { return; }
    let b = vec3(index % dims.x, index / dims.x % dims.y, index / (dims.x * dims.y));
    let local = vec3(lane & 3u, (lane >> 2u) & 3u, lane >> 4u);
    let fine = config.xyz / 8u;
    let child = b * 4u + local;
    if lane == 0u {
        atomicStore(&ceiling, 0u);
        atomicStore(&min_y, 32u);
        atomicStore(&oct_mask, 0u);
    }
    workgroupBarrier();
    let cw = bricks[child.x + fine.x * (child.y + fine.y * child.z)];
    let h = (cw >> 8u) & 0xffu;
    if h > 0u {
        let cmin = cw & 0xffu;
        atomicMax(&ceiling, local.y * 8u + h);
        atomicMin(&min_y, local.y * 8u + cmin);
        let oct = (local.x >> 1u) + 2u * ((local.y >> 1u) + 2u * (local.z >> 1u));
        atomicOr(&oct_mask, 1u << oct);
    }
    workgroupBarrier();
    if lane == 0u {
        let c = atomicLoad(&ceiling);
        let my = select(0u, atomicLoad(&min_y), c > 0u);
        bricks[fine.x * fine.y * fine.z + index] =
            (my & 0xffu) | ((c & 0xffu) << 8u) | ((atomicLoad(&oct_mask) & 0xffu) << 16u);
    }
}
