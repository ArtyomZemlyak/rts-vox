// Two-level exact [min_y, max_y] mipmap over `distant` terrain columns.
// Stored in the tail of `bricks` starting at `MIP_BASE` (`624000u` = `MAX_BRICKS + MAX_BRICKS / 64`).
// Supports both full-grid build (`0x80000000u` flag) and sparse dirty-tile updates.
const MIP_BASE: u32 = 624000u;

struct MipConfig {
    grid: vec4<u32>,   // [cols_x, cols_z, wide, word_offset]
    counts: vec4<u32>, // [l0_count | full_flag, l1_count | full_flag, 0, 0]
};

@group(0) @binding(0) var<uniform> config: MipConfig;
@group(0) @binding(1) var<storage, read> terrain: array<u32>;
@group(0) @binding(2) var<storage, read_write> bricks: array<u32>;
@group(0) @binding(3) var<storage, read> dirty_l0: array<u32>;
@group(0) @binding(4) var<storage, read> dirty_l1: array<u32>;

@compute @workgroup_size(64)
fn build_l0(@builtin(global_invocation_id) gid: vec3<u32>) {
    let cols = config.grid.xy;
    let l0_dims = (cols + vec2(3u)) >> vec2(2u);
    let count = config.counts.x & 0x7fffffffu;
    if gid.x >= count { return; }
    var tile_idx = gid.x;
    if (config.counts.x & 0x80000000u) == 0u { tile_idx = dirty_l0[gid.x]; }
    if tile_idx >= l0_dims.x * l0_dims.y { return; }
    let tile = vec2(tile_idx % l0_dims.x, tile_idx / l0_dims.x);
    var min_y = 0xffffu;
    var max_y = 0u;
    let wide = config.grid.z != 0u;
    let word_offset = config.grid.w;
    for (var dz = 0u; dz < 4u; dz++) {
        let qz = tile.y * 4u + dz;
        if qz >= cols.y { continue; }
        for (var dx = 0u; dx < 4u; dx++) {
            let qx = tile.x * 4u + dx;
            if qx >= cols.x { continue; }
            if wide {
                let base = word_offset + (qx + cols.x * qz) * 8u;
                for (var s = 0u; s < 4u; s++) {
                    let w = terrain[base + s * 2u];
                    let top = w >> 16u;
                    if top > 0u {
                        min_y = min(min_y, w & 0xffffu);
                        max_y = max(max_y, top);
                    }
                }
            } else {
                let base = word_offset + (qx + cols.x * qz) * 4u;
                for (var s = 0u; s < 4u; s++) {
                    let w = terrain[base + s];
                    let top = (w >> 8u) & 0xffu;
                    if top > 0u {
                        min_y = min(min_y, w & 0xffu);
                        max_y = max(max_y, top);
                    }
                }
            }
        }
    }
    let my = select(0u, min_y, max_y > 0u);
    bricks[MIP_BASE + tile_idx] = (my & 0xffffu) | (max_y << 16u);
}

@compute @workgroup_size(64)
fn build_l1(@builtin(global_invocation_id) gid: vec3<u32>) {
    let cols = config.grid.xy;
    let l0_dims = (cols + vec2(3u)) >> vec2(2u);
    let l1_dims = (l0_dims + vec2(3u)) >> vec2(2u);
    let count = config.counts.y & 0x7fffffffu;
    if gid.x >= count { return; }
    var tile_idx = gid.x;
    if (config.counts.y & 0x80000000u) == 0u { tile_idx = dirty_l1[gid.x]; }
    if tile_idx >= l1_dims.x * l1_dims.y { return; }
    let tile = vec2(tile_idx % l1_dims.x, tile_idx / l1_dims.x);
    let l1_base = MIP_BASE + l0_dims.x * l0_dims.y;
    var min_y = 0xffffu;
    var max_y = 0u;
    for (var dz = 0u; dz < 4u; dz++) {
        let qz = tile.y * 4u + dz;
        if qz >= l0_dims.y { continue; }
        for (var dx = 0u; dx < 4u; dx++) {
            let qx = tile.x * 4u + dx;
            if qx >= l0_dims.x { continue; }
            let w = bricks[MIP_BASE + qx + l0_dims.x * qz];
            let top = w >> 16u;
            if top > 0u {
                min_y = min(min_y, w & 0xffffu);
                max_y = max(max_y, top);
            }
        }
    }
    let my = select(0u, min_y, max_y > 0u);
    bricks[l1_base + tile_idx] = (my & 0xffffu) | (max_y << 16u);
}
