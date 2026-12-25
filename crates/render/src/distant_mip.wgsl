// Two-level exact [min_y, max_y] mipmap over `distant` terrain columns (`bricks` tail)
// plus standalone 6-level (`L0 = 2x2` .. `L5 = 64x64`) hierarchical `[min_y, max_y]` pyramid
// (`distant_mip_out`) for 4K empty-space raymarch skipping and conservative 2x2-min shadow casting.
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

// 6-level hierarchical `[min_y, max_y]` pyramid (`L0 = 2x2` .. `L5 = 64x64` distant cells).
// `min_y` (low 16 bits, decimetres) is the conservative supported column top (`<= every child top`,
// `0` on zero-height holes or unsupported void overhangs); `max_y` (high 16 bits, decimetres) is
// the exact maximum occupied span top across all 4 column spans (`>= every child top`).
struct PyramidConfig {
    grid: vec4<u32>,                 // [cols_x, cols_z, wide, word_offset]
    levels: array<vec4<u32>, 6>,     // [src_base, dst_base, src_w | (src_h << 16), dst_w | (dst_h << 16)]
    dispatches: array<vec4<u32>, 6>, // [dirty_offset, count | full_flag, 0, 0]
};

@group(0) @binding(5) var<uniform> pyramid_cfg: PyramidConfig;
@group(0) @binding(6) var<storage, read_write> distant_mip_out: array<u32>;
@group(0) @binding(7) var<storage, read> pyramid_dirty: array<u32>;

@compute @workgroup_size(64)
fn mip6_l0(@builtin(global_invocation_id) gid: vec3<u32>) {
    let cols = pyramid_cfg.grid.xy;
    let lv = pyramid_cfg.levels[0];
    let dp = pyramid_cfg.dispatches[0];
    let dst_dims = vec2(lv.w & 0xffffu, lv.w >> 16u);
    let count = dp.y & 0x7fffffffu;
    if gid.x >= count || dst_dims.x == 0u { return; }
    var tile_idx = gid.x;
    if (dp.y & 0x80000000u) == 0u {
        tile_idx = pyramid_dirty[dp.x + gid.x];
    }
    if tile_idx >= dst_dims.x * dst_dims.y { return; }
    let tz = tile_idx / dst_dims.x;
    let tx = tile_idx - tz * dst_dims.x;
    var min_y = 0xffffu;
    var max_y = 0u;
    let wide = pyramid_cfg.grid.z != 0u;
    let word_offset = pyramid_cfg.grid.w;
    for (var dz = 0u; dz < 2u; dz++) {
        let qz = tz * 2u + dz;
        if qz >= cols.y { continue; }
        for (var dx = 0u; dx < 2u; dx++) {
            let qx = tx * 2u + dx;
            if qx >= cols.x { continue; }
            var col_min = 0u;
            var col_max = 0u;
            var grow = true;
            if wide {
                let base = word_offset + (qx + cols.x * qz) * 8u;
                for (var s = 0u; s < 4u; s++) {
                    let lo = terrain[base + s * 2u];
                    let hi = terrain[base + s * 2u + 1u];
                    let b_s = lo & 0xffffu;
                    let t_s = lo >> 16u;
                    let body = hi & 0xfu;
                    let cap = (hi >> 4u) & 0xfu;
                    if grow {
                        if b_s <= col_min && t_s > col_min && body != 4u && body != 5u && cap != 4u && cap != 5u {
                            col_min = t_s;
                        } else {
                            grow = false;
                        }
                    }
                    col_max = max(col_max, t_s);
                }
            } else {
                let base = word_offset + (qx + cols.x * qz) * 4u;
                for (var s = 0u; s < 4u; s++) {
                    let w = terrain[base + s];
                    let b_s = w & 0xffu;
                    let t_s = (w >> 8u) & 0xffu;
                    let body = (w >> 16u) & 0xfu;
                    let cap = (w >> 20u) & 0xfu;
                    if grow {
                        if b_s <= col_min && t_s > col_min && body != 4u && body != 5u && cap != 4u && cap != 5u {
                            col_min = t_s;
                        } else {
                            grow = false;
                        }
                    }
                    col_max = max(col_max, t_s);
                }
            }
            min_y = min(min_y, col_min);
            max_y = max(max_y, col_max);
        }
    }
    let my = select(0u, min_y, min_y <= max_y);
    distant_mip_out[lv.y + tile_idx] = (my & 0xffffu) | (max_y << 16u);
}

fn mip6_reduce(tid: u32, level: u32) {
    let lv = pyramid_cfg.levels[level];
    let dp = pyramid_cfg.dispatches[level];
    let src_dims = vec2(lv.z & 0xffffu, lv.z >> 16u);
    let dst_dims = vec2(lv.w & 0xffffu, lv.w >> 16u);
    let count = dp.y & 0x7fffffffu;
    if tid >= count || dst_dims.x == 0u { return; }
    var tile_idx = tid;
    if (dp.y & 0x80000000u) == 0u {
        tile_idx = pyramid_dirty[dp.x + tid];
    }
    if tile_idx >= dst_dims.x * dst_dims.y { return; }
    let tz = tile_idx / dst_dims.x;
    let tx = tile_idx - tz * dst_dims.x;
    var min_y = 0xffffu;
    var max_y = 0u;
    for (var dz = 0u; dz < 2u; dz++) {
        let cz = tz * 2u + dz;
        if cz >= src_dims.y { continue; }
        for (var dx = 0u; dx < 2u; dx++) {
            let cx = tx * 2u + dx;
            if cx >= src_dims.x { continue; }
            let w = distant_mip_out[lv.x + cx + src_dims.x * cz];
            min_y = min(min_y, w & 0xffffu);
            max_y = max(max_y, w >> 16u);
        }
    }
    let my = select(0u, min_y, min_y <= max_y);
    distant_mip_out[lv.y + tile_idx] = (my & 0xffffu) | (max_y << 16u);
}

@compute @workgroup_size(64)
fn mip6_l1(@builtin(global_invocation_id) gid: vec3<u32>) { mip6_reduce(gid.x, 1u); }

@compute @workgroup_size(64)
fn mip6_l2(@builtin(global_invocation_id) gid: vec3<u32>) { mip6_reduce(gid.x, 2u); }

@compute @workgroup_size(64)
fn mip6_l3(@builtin(global_invocation_id) gid: vec3<u32>) { mip6_reduce(gid.x, 3u); }

@compute @workgroup_size(64)
fn mip6_l4(@builtin(global_invocation_id) gid: vec3<u32>) { mip6_reduce(gid.x, 4u); }

@compute @workgroup_size(64)
fn mip6_l5(@builtin(global_invocation_id) gid: vec3<u32>) { mip6_reduce(gid.x, 5u); }
