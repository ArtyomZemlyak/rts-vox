//! GPU 6-level `[min_y, max_y]` distant-column mipmap pyramid (`L0 = 2x2` .. `L5 = 64x64`).
//!
//! Packed `u32 = (min_y & 0xFFFF) | (max_y << 16)` in decimetres:
//! - `min_y` is the conservative supported column top (`<= every child column top`, `0` on
//!   zero-height holes or unsupported overhangs over air) for phantom-shadow-free `terrain_cast`.
//! - `max_y` is the exact maximum occupied span top across all 4 column spans (`>= every child
//!   column top`, including bridges, foliage canopies, and floating overhangs) for pixel-exact
//!   hierarchical empty-space skipping in `terrain_prepass.wgsl` and `gas_draw.wgsl`.
//! - Stored in a dedicated read-only storage buffer (`~256..341 KiB` on battle maps, growing on
//!   demand for 10 km ranges) — zero sampled-texture slot cost across every pipeline.
use super::*;
use std::sync::Arc;

pub const LEVELS: usize = 6;
/// Initial storage capacity (`65,536` `u32`s = `256 KiB`), resized on demand for larger grids.
pub const INITIAL_WORDS: usize = 65_536;
const INITIAL_DIRTY_WORDS: usize = 4_096;
const ENTRY_POINTS: [&str; LEVELS] = [
    "mip6_l0", "mip6_l1", "mip6_l2", "mip6_l3", "mip6_l4", "mip6_l5",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PyramidLayout {
    pub cols: [u32; 2],
    pub dims: [[u32; 2]; LEVELS],
    pub offsets: [u32; LEVELS],
    pub total_words: usize,
}

impl PyramidLayout {
    pub fn new(cols: [u32; 2]) -> Self {
        if cols[0] == 0 || cols[1] == 0 {
            return Self {
                cols: [0, 0],
                dims: [[0, 0]; LEVELS],
                offsets: [0; LEVELS],
                total_words: 0,
            };
        }
        let mut dims = [[0u32; 2]; LEVELS];
        let mut offsets = [0u32; LEVELS];
        let mut cur = cols;
        let mut cursor = 0u32;
        for level in 0..LEVELS {
            cur = [cur[0].div_ceil(2), cur[1].div_ceil(2)];
            dims[level] = cur;
            offsets[level] = cursor;
            cursor += cur[0] * cur[1];
        }
        Self {
            cols,
            dims,
            offsets,
            total_words: cursor as usize,
        }
    }

    #[inline]
    pub fn word_index(&self, level: usize, tx: u32, tz: u32) -> usize {
        (self.offsets[level] + tx + self.dims[level][0] * tz) as usize
    }
}

#[inline]
pub fn pack_bounds(min_y: u32, max_y: u32) -> u32 {
    let my = if min_y <= max_y { min_y } else { 0 };
    (my & 0xffff) | ((max_y & 0xffff) << 16)
}

#[inline]
pub fn unpack_bounds(word: u32) -> (u32, u32) {
    (word & 0xffff, word >> 16)
}

#[inline]
pub fn column_bounds(
    terrain_words: &[u32],
    cols: [u32; 2],
    wide: bool,
    word_offset: usize,
    qx: u32,
    qz: u32,
) -> (u32, u32) {
    let mut col_min = 0u32;
    let mut col_max = 0u32;
    let mut grow = true;
    if wide {
        let base = word_offset + ((qx + cols[0] * qz) as usize) * 8;
        for s in 0..4 {
            let lo = terrain_words[base + s * 2];
            let hi = terrain_words[base + s * 2 + 1];
            let b_s = lo & 0xffff;
            let t_s = lo >> 16;
            let body = hi & 0xf;
            let cap = (hi >> 4) & 0xf;
            if grow {
                if b_s <= col_min
                    && t_s > col_min
                    && body != 4
                    && body != 5
                    && cap != 4
                    && cap != 5
                {
                    col_min = t_s;
                } else {
                    grow = false;
                }
            }
            col_max = col_max.max(t_s);
        }
    } else {
        let base = word_offset + ((qx + cols[0] * qz) as usize) * 4;
        for s in 0..4 {
            let w = terrain_words[base + s];
            let b_s = w & 0xff;
            let t_s = (w >> 8) & 0xff;
            let body = (w >> 16) & 0xf;
            let cap = (w >> 20) & 0xf;
            if grow {
                if b_s <= col_min
                    && t_s > col_min
                    && body != 4
                    && body != 5
                    && cap != 4
                    && cap != 5
                {
                    col_min = t_s;
                } else {
                    grow = false;
                }
            }
            col_max = col_max.max(t_s);
        }
    }
    (col_min, col_max)
}

/// Authoritative CPU mirror of `mip6_l0..mip6_l5` in `distant_mip.wgsl`.
pub fn build_cpu(
    terrain_words: &[u32],
    cols: [u32; 2],
    wide: bool,
    word_offset: usize,
) -> (PyramidLayout, Vec<u32>) {
    let layout = PyramidLayout::new(cols);
    if layout.total_words == 0 {
        return (layout, Vec::new());
    }
    let mut out = vec![0u32; layout.total_words];
    let [w0, h0] = layout.dims[0];
    for tz in 0..h0 {
        for tx in 0..w0 {
            let mut min_y = 0xffffu32;
            let mut max_y = 0u32;
            for dz in 0..2u32 {
                let qz = tz * 2 + dz;
                if qz >= cols[1] {
                    continue;
                }
                for dx in 0..2u32 {
                    let qx = tx * 2 + dx;
                    if qx >= cols[0] {
                        continue;
                    }
                    let (cmin, cmax) = column_bounds(terrain_words, cols, wide, word_offset, qx, qz);
                    min_y = min_y.min(cmin);
                    max_y = max_y.max(cmax);
                }
            }
            out[layout.word_index(0, tx, tz)] = pack_bounds(min_y, max_y);
        }
    }
    for level in 1..LEVELS {
        let [sw, sh] = layout.dims[level - 1];
        let [dw, dh] = layout.dims[level];
        for tz in 0..dh {
            for tx in 0..dw {
                let mut min_y = 0xffffu32;
                let mut max_y = 0u32;
                for dz in 0..2u32 {
                    let cz = tz * 2 + dz;
                    if cz >= sh {
                        continue;
                    }
                    for dx in 0..2u32 {
                        let cx = tx * 2 + dx;
                        if cx >= sw {
                            continue;
                        }
                        let (cmin, cmax) = unpack_bounds(out[layout.word_index(level - 1, cx, cz)]);
                        min_y = min_y.min(cmin);
                        max_y = max_y.max(cmax);
                    }
                }
                out[layout.word_index(level, tx, tz)] = pack_bounds(min_y, max_y);
            }
        }
    }
    (layout, out)
}

/// Sparse dirty-tile incremental CPU mirror of `DistantMip::prepare` + `mip6_l0..mip6_l5`.
pub fn patch_cpu(
    pyramid: &mut [u32],
    layout: &PyramidLayout,
    terrain_words: &[u32],
    wide: bool,
    word_offset: usize,
    patches: &[(usize, &[u32])],
) {
    if layout.total_words == 0 || patches.is_empty() {
        return;
    }
    let stride = if wide { 8usize } else { 4usize };
    let total_cols = (layout.cols[0] as usize) * (layout.cols[1] as usize);
    let mut dirty: [Vec<u64>; LEVELS] = std::array::from_fn(|lv| {
        let len = (layout.dims[lv][0] as usize) * (layout.dims[lv][1] as usize);
        vec![0u64; len.div_ceil(64)]
    });
    for &(off, words) in patches {
        if words.is_empty() {
            continue;
        }
        let first_col = off / stride;
        let last_col = ((off + words.len() - 1) / stride).min(total_cols.saturating_sub(1));
        if first_col > last_col {
            continue;
        }
        for col in first_col..=last_col {
            let qx = (col % layout.cols[0] as usize) as u32;
            let qz = (col / layout.cols[0] as usize) as u32;
            for lv in 0..LEVELS {
                let shift = (lv + 1) as u32;
                let idx = ((qx >> shift) + layout.dims[lv][0] * (qz >> shift)) as usize;
                dirty[lv][idx / 64] |= 1u64 << (idx % 64);
            }
        }
    }
    for (lv, bits) in dirty.iter().enumerate() {
        let [dw, dh] = layout.dims[lv];
        for (word_i, &mask) in bits.iter().enumerate() {
            let mut b = mask;
            while b != 0 {
                let bit = b.trailing_zeros();
                b &= b - 1;
                let tile_idx = word_i as u32 * 64 + bit;
                if tile_idx >= dw * dh {
                    continue;
                }
                let tz = tile_idx / dw;
                let tx = tile_idx - tz * dw;
                let mut min_y = 0xffffu32;
                let mut max_y = 0u32;
                if lv == 0 {
                    for dz in 0..2u32 {
                        let qz = tz * 2 + dz;
                        if qz >= layout.cols[1] {
                            continue;
                        }
                        for dx in 0..2u32 {
                            let qx = tx * 2 + dx;
                            if qx >= layout.cols[0] {
                                continue;
                            }
                            let (cmin, cmax) = column_bounds(
                                terrain_words,
                                layout.cols,
                                wide,
                                word_offset,
                                qx,
                                qz,
                            );
                            min_y = min_y.min(cmin);
                            max_y = max_y.max(cmax);
                        }
                    }
                } else {
                    let [sw, sh] = layout.dims[lv - 1];
                    for dz in 0..2u32 {
                        let cz = tz * 2 + dz;
                        if cz >= sh {
                            continue;
                        }
                        for dx in 0..2u32 {
                            let cx = tx * 2 + dx;
                            if cx >= sw {
                                continue;
                            }
                            let (cmin, cmax) =
                                unpack_bounds(pyramid[layout.word_index(lv - 1, cx, cz)]);
                            min_y = min_y.min(cmin);
                            max_y = max_y.max(cmax);
                        }
                    }
                }
                pyramid[layout.word_index(lv, tx, tz)] = pack_bounds(min_y, max_y);
            }
        }
    }
}

#[derive(Clone, Copy, Default, ShaderType)]
struct PyramidConfig {
    grid: UVec4,
    levels: [UVec4; LEVELS],
    dispatches: [UVec4; LEVELS],
}

pub(super) struct DistantMip {
    pub buffer: Buffer,
    buffer_words: usize,
    dirty_buf: Buffer,
    dirty_cap: usize,
    config: UniformBuffer<PyramidConfig>,
    group: Option<([BufferId; 4], BindGroup)>,
    layout: BindGroupLayoutDescriptor,
    pipelines: [CachedComputePipelineId; LEVELS],
    key: [u32; 4],
    pyramid_layout: PyramidLayout,
    full: bool,
    pending: [u32; LEVELS],
    dirty_bits: [Vec<u64>; LEVELS],
}

impl DistantMip {
    pub fn new(device: &RenderDevice, cache: &PipelineCache, shader: Handle<Shader>) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "distant 6-level mip pyramid",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::COMPUTE,
                (
                    (1, storage_buffer_read_only::<Vec<u32>>(false)),
                    (5, uniform_buffer::<PyramidConfig>(false)),
                    (6, storage_buffer::<Vec<u32>>(false)),
                    (7, storage_buffer_read_only::<Vec<u32>>(false)),
                ),
            ),
        );
        let pipelines = std::array::from_fn(|lv| {
            cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some(ENTRY_POINTS[lv].into()),
                layout: vec![layout.clone()],
                shader: shader.clone(),
                entry_point: Some(ENTRY_POINTS[lv].into()),
                ..default()
            })
        });
        let make_buf = |label, words: usize| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: (words * 4) as u64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            buffer: make_buf("distant 6-level mip pyramid", INITIAL_WORDS),
            buffer_words: INITIAL_WORDS,
            dirty_buf: make_buf("distant 6-level dirty indices", INITIAL_DIRTY_WORDS),
            dirty_cap: INITIAL_DIRTY_WORDS,
            config: UniformBuffer::from(PyramidConfig::default()),
            group: None,
            layout,
            pipelines,
            key: [0; 4],
            pyramid_layout: PyramidLayout::new([0, 0]),
            full: false,
            pending: [0; LEVELS],
            dirty_bits: std::array::from_fn(|_| Vec::new()),
        }
    }

    pub fn is_ready(&self) -> bool {
        self.pending.iter().all(|&n| n == 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        distant_uploaded: bool,
        distant_patches: &[(usize, Arc<[u32]>)],
        distant: Vec4,
        distant_bounds: Vec4,
        terrain: &Buffer,
        device: &RenderDevice,
        queue: &RenderQueue,
        cache: &PipelineCache,
    ) {
        let cols = if distant.w >= 0.5 {
            [distant.x.max(0.0) as u32, distant.y.max(0.0) as u32]
        } else {
            [0, 0]
        };
        let wide = u32::from(distant_bounds.y > 255.0);
        let word_offset = distant_bounds.w.max(0.0) as u32;
        let next_key = [cols[0], cols[1], wide, word_offset];
        if cols[0] == 0 || cols[1] == 0 {
            self.key = [0; 4];
            self.pyramid_layout = PyramidLayout::new([0, 0]);
            self.full = false;
            self.pending = [0; LEVELS];
            return;
        }
        if self.key != next_key {
            self.key = next_key;
            self.pyramid_layout = PyramidLayout::new(cols);
            for lv in 0..LEVELS {
                let len = (self.pyramid_layout.dims[lv][0] as usize)
                    * (self.pyramid_layout.dims[lv][1] as usize);
                self.dirty_bits[lv] = vec![0u64; len.div_ceil(64)];
            }
            if self.pyramid_layout.total_words > self.buffer_words {
                let cap = self.pyramid_layout.total_words.max(INITIAL_WORDS);
                self.buffer = device.create_buffer(&BufferDescriptor {
                    label: Some("distant 6-level mip pyramid"),
                    size: (cap * 4) as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.buffer_words = cap;
                self.group = None;
            }
            self.full = true;
        }
        let stride = if wide != 0 { 8usize } else { 4usize };
        let total_cols = (cols[0] as usize) * (cols[1] as usize);
        let total_col_words = total_cols * stride;
        let patched_words: usize = distant_patches.iter().map(|(_, w)| w.len()).sum();
        if distant_uploaded && patched_words >= total_col_words / 8 {
            self.full = true;
        }
        if distant_uploaded && !self.full {
            for (off, words) in distant_patches {
                if words.is_empty() {
                    continue;
                }
                let first_col = off / stride;
                let last_col = ((off + words.len() - 1) / stride).min(total_cols.saturating_sub(1));
                if first_col > last_col {
                    continue;
                }
                for col in first_col..=last_col {
                    let qx = (col % cols[0] as usize) as u32;
                    let qz = (col / cols[0] as usize) as u32;
                    for lv in 0..LEVELS {
                        let shift = (lv + 1) as u32;
                        let idx = ((qx >> shift) + self.pyramid_layout.dims[lv][0] * (qz >> shift))
                            as usize;
                        self.dirty_bits[lv][idx / 64] |= 1u64 << (idx % 64);
                    }
                }
            }
        }
        let has_pending = self.pending.iter().any(|&n| n > 0);
        if !self.full && !distant_uploaded && !has_pending {
            return;
        }

        let mut levels_meta = [UVec4::ZERO; LEVELS];
        for lv in 0..LEVELS {
            let [dw, dh] = self.pyramid_layout.dims[lv];
            let [sw, sh] = if lv == 0 {
                cols
            } else {
                self.pyramid_layout.dims[lv - 1]
            };
            let src_base = if lv == 0 {
                0
            } else {
                self.pyramid_layout.offsets[lv - 1]
            };
            let dst_base = self.pyramid_layout.offsets[lv];
            levels_meta[lv] = UVec4::new(
                src_base,
                dst_base,
                (sw & 0xffff) | (sh << 16),
                (dw & 0xffff) | (dh << 16),
            );
        }

        let mut dispatches = [UVec4::ZERO; LEVELS];
        if self.full {
            for lv in 0..LEVELS {
                let count = self.pyramid_layout.dims[lv][0] * self.pyramid_layout.dims[lv][1];
                self.pending[lv] = count;
                dispatches[lv] = UVec4::new(0, count | 0x8000_0000, 0, 0);
            }
        } else {
            let mut packed_dirty = Vec::new();
            for lv in 0..LEVELS {
                let offset = packed_dirty.len() as u32;
                for (word_i, &bits) in self.dirty_bits[lv].iter().enumerate() {
                    let mut b = bits;
                    while b != 0 {
                        let bit = b.trailing_zeros();
                        b &= b - 1;
                        packed_dirty.push(word_i as u32 * 64 + bit);
                    }
                }
                let count = (packed_dirty.len() as u32) - offset;
                self.pending[lv] = count;
                dispatches[lv] = UVec4::new(offset, count, 0, 0);
            }
            if !packed_dirty.is_empty() {
                if packed_dirty.len() > self.dirty_cap {
                    let next_cap = packed_dirty.len().next_power_of_two().max(INITIAL_DIRTY_WORDS);
                    self.dirty_buf = device.create_buffer(&BufferDescriptor {
                        label: Some("distant 6-level dirty indices"),
                        size: (next_cap * 4) as u64,
                        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    self.dirty_cap = next_cap;
                    self.group = None;
                }
                queue.write_buffer(&self.dirty_buf, 0, super::le_bytes(&packed_dirty).as_ref());
            }
        }

        if self.pending.iter().all(|&n| n == 0) {
            return;
        }

        self.config.set(PyramidConfig {
            grid: UVec4::new(cols[0], cols[1], wide, word_offset),
            levels: levels_meta,
            dispatches,
        });
        self.config.write_buffer(device, queue);
        let cfg_id = self
            .config
            .buffer()
            .expect("distant 6-level mip config buffer")
            .id();
        let ids = [terrain.id(), cfg_id, self.buffer.id(), self.dirty_buf.id()];
        if self.group.as_ref().is_none_or(|(k, _)| *k != ids) {
            let bg = device.create_bind_group(
                "distant 6-level mip pyramid",
                &cache.get_bind_group_layout(&self.layout),
                &BindGroupEntries::with_indices((
                    (1, terrain.as_entire_binding()),
                    (5, self.config.binding().unwrap()),
                    (6, self.buffer.as_entire_binding()),
                    (7, self.dirty_buf.as_entire_binding()),
                )),
            );
            self.group = Some((ids, bg));
        }
    }

    pub fn encode(&mut self, cache: &PipelineCache, encoder: &mut CommandEncoder) -> bool {
        if self.pending.iter().all(|&n| n == 0) {
            return true;
        }
        let Some((_, group)) = &self.group else {
            return false;
        };
        let mut compiled = [None; LEVELS];
        for lv in 0..LEVELS {
            if self.pending[lv] > 0 {
                let Some(pipe) = cache.get_compute_pipeline(self.pipelines[lv]) else {
                    return false;
                };
                compiled[lv] = Some(pipe);
            }
        }
        for lv in 0..LEVELS {
            let count = self.pending[lv];
            if count == 0 {
                continue;
            }
            let pipe = compiled[lv].expect("compiled mip6 level pipeline");
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some(ENTRY_POINTS[lv]),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
        }
        self.pending = [0; LEVELS];
        self.full = false;
        for bits in &mut self.dirty_bits {
            bits.fill(0);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn naga_validates_distant_mip_6_level_pyramid() {
        let src = include_str!("../distant_mip.wgsl");
        assert!(
            !src.lines().any(|line| line.trim_start().starts_with('#')) && !src.contains('$'),
            "distant_mip.wgsl must remain self-contained without directives or placeholders"
        );
        for (line_no, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for (idx, _) in code.match_indices('%') {
                let prev = code[..idx].trim_end();
                assert!(
                    prev.ends_with("idx") || prev.ends_with('u'),
                    "distant_mip.wgsl:{line_no} suspicious modulo in `{code}`"
                );
            }
        }
        for ep in ["build_l0", "build_l1", "mip6_l0", "mip6_l1", "mip6_l2", "mip6_l3", "mip6_l4", "mip6_l5"] {
            assert!(
                src.contains(&format!("fn {ep}(")),
                "distant_mip.wgsl missing entry point {ep}"
            );
        }
        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );
        let id = AssetId::<Shader>::Uuid {
            uuid: bevy::asset::uuid::Uuid::from_u128(0x7390_d157),
        };
        let mut shader = Shader::from_wgsl(src.to_owned(), "distant_mip.wgsl");
        shader.validate_shader = ValidateShader::Enabled;
        cache.set_shader(id, shader);
        cache
            .get(0, id, &[])
            .unwrap_or_else(|e| panic!("distant_mip.wgsl failed Naga validation: {e:?}"));
    }

    #[test]
    fn six_level_pyramid_preserves_exact_min_max_across_overhangs_holes_and_odd_grids() {
        // Verify battle-scale 512x512 column pyramid memory footprint (~256 KiB L0 + 1/3 mip tail = 341.25 KiB).
        let battle_layout = PyramidLayout::new([512, 512]);
        assert_eq!(
            battle_layout.dims,
            [[256, 256], [128, 128], [64, 64], [32, 32], [16, 16], [8, 8]]
        );
        assert_eq!(battle_layout.total_words * 4, 349_440);

        for (cols, height) in [
            ([1u32, 1u32], 192usize),
            ([3, 5], 192),
            ([17, 13], 1024),
            ([65, 63], 1024),
            ([129, 67], 192),
        ] {
            let wide = height > 255;
            let stride = distant::column_words(height as u32);
            let word_offset = 19usize;
            let mut terrain = vec![0u32; word_offset + (cols[0] as usize) * (cols[1] as usize) * stride];

            for qz in 0..cols[1] {
                for qx in 0..cols[0] {
                    let mut col = vec![0u16; height];
                    if (qx, qz) == (cols[0] / 2, cols[1] / 2) && cols[0] > 2 {
                        // Explicit zero-height hole in the interior: all voxels 0.
                    } else if qx == 2 && qz == 1 && cols[0] > 3 && cols[1] > 2 {
                        // Unsupported floating overhang over empty air at y = 0.
                        let hi = (height - 16).min(180);
                        col[hi - 20..hi].fill(3);
                    } else if qx == 4 && qz == 3 && cols[0] > 5 && cols[1] > 4 {
                        // Multi-span ground + bridge + tree canopy overhang.
                        col[..42].fill(1);
                        col[41] = 7;
                        col[70..78].fill(2);
                        col[110..126].fill(4);
                    } else if qx == 5 && qz == 2 && cols[0] > 6 && cols[1] > 3 {
                        // Buried subterranean cave inside solid bedrock.
                        let top = if wide { 412 } else { 148 };
                        col[..top].fill(1);
                        col[top - 1] = 6;
                        col[30..52].fill(0);
                    } else {
                        let base_h = if wide { 280 } else { 36 };
                        let top = base_h + ((qx * 13 + qz * 7) as usize % 95);
                        col[..top].fill(1);
                        col[top - 1] = 7;
                    }
                    let encoded = distant::encode_presentation(&col);
                    let dst = word_offset + ((qx + cols[0] * qz) as usize) * stride;
                    terrain[dst..dst + stride].copy_from_slice(&encoded[..stride]);
                }
            }

            let (layout, pyramid) = build_cpu(&terrain, cols, wide, word_offset);
            for lv in 0..LEVELS {
                let block = 2u32 << lv;
                let [dw, dh] = layout.dims[lv];
                assert_eq!(dw, cols[0].div_ceil(block));
                assert_eq!(dh, cols[1].div_ceil(block));
                for tz in 0..dh {
                    for tx in 0..dw {
                        let (got_min, got_max) = unpack_bounds(pyramid[layout.word_index(lv, tx, tz)]);
                        assert!(got_min <= got_max, "lv={lv} ({tx},{tz}) min {got_min} > max {got_max}");

                        let qx0 = tx * block;
                        let qz0 = tz * block;
                        let qx1 = (qx0 + block).min(cols[0]);
                        let qz1 = (qz0 + block).min(cols[1]);
                        assert!(qx0 < qx1 && qz0 < qz1);

                        let mut has_nonzero = false;
                        let mut has_zero_support = false;
                        for qz in qz0..qz1 {
                            for qx in qx0..qx1 {
                                let (cmin, cmax) =
                                    column_bounds(&terrain, cols, wide, word_offset, qx, qz);
                                // Conservative bounds invariant:
                                // min_y <= every child column top (both supported ground top and max span top),
                                // max_y >= every child column top (across all spans/overhangs).
                                assert!(
                                    got_min <= cmin && got_min <= cmax,
                                    "cols={cols:?} lv={lv} tile=({tx},{tz}) child=({qx},{qz}): got_min={got_min} > child=({cmin},{cmax})"
                                );
                                assert!(
                                    got_max >= cmax && got_max >= cmin,
                                    "cols={cols:?} lv={lv} tile=({tx},{tz}) child=({qx},{qz}): got_max={got_max} < child=({cmin},{cmax})"
                                );
                                if cmax > 0 {
                                    has_nonzero = true;
                                }
                                if cmin == 0 {
                                    has_zero_support = true;
                                }
                            }
                        }
                        if has_zero_support {
                            assert_eq!(
                                got_min, 0,
                                "zero-height hole or void overhang must pull min_y to 0 at lv={lv} ({tx},{tz})"
                            );
                        } else if has_nonzero {
                            // Odd grid border tiles with strictly positive columns must NEVER be
                            // polluted with phantom zeros from out-of-bounds padding.
                            assert!(
                                got_min > 0,
                                "odd grid border tile lv={lv} ({tx},{tz}) polluted by out-of-bounds zero"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn incremental_dirty_patches_match_full_6_level_rebuild_bit_for_bit() {
        let cols = [131u32, 99u32];
        let height = 512usize;
        let stride = distant::MAX_COLUMN_WORDS;
        let word_offset = 32usize;
        let mut terrain = vec![0u32; word_offset + (cols[0] as usize) * (cols[1] as usize) * stride];

        let encode_col = |top: usize, overhang: Option<(usize, usize)>| -> [u32; 8] {
            let mut c = vec![0u16; height];
            if top > 0 {
                c[..top].fill(1);
                c[top - 1] = 6;
            }
            if let Some((y0, y1)) = overhang {
                c[y0..y1].fill(3);
            }
            distant::encode_presentation(&c)
        };

        for qz in 0..cols[1] {
            for qx in 0..cols[0] {
                let top = 180 + ((qx * 11 + qz * 17) as usize % 120);
                let words = encode_col(top, None);
                let dst = word_offset + ((qx + cols[0] * qz) as usize) * stride;
                terrain[dst..dst + stride].copy_from_slice(&words);
            }
        }

        let (layout, mut incremental) = build_cpu(&terrain, cols, true, word_offset);
        let edits: &[&[(u32, u32, usize, Option<(usize, usize)>)]] = &[
            // Excavate a 3 m crater + add an overhang nearby.
            &[
                (40, 50, 140, None),
                (41, 50, 136, None),
                (40, 51, 138, None),
                (41, 51, 135, None),
                (12, 19, 210, Some((260, 276))),
            ],
            // Blast a hole all the way to y = 0 and touch odd border corner (130, 98).
            &[(41, 51, 0, None), (130, 98, 95, None), (0, 0, 310, None)],
            // Collapse the overhang and restore crater floor slightly (e.g. debris fill).
            &[(12, 19, 205, None), (41, 51, 142, None)],
        ];

        for &batch in edits {
            let mut raw_patches = Vec::new();
            for &(qx, qz, top, oh) in batch {
                let col_idx = (qx + cols[0] * qz) as usize;
                let rel_off = col_idx * stride;
                let words = encode_col(top, oh);
                terrain[word_offset + rel_off..word_offset + rel_off + stride]
                    .copy_from_slice(&words);
                raw_patches.push((rel_off, words));
            }
            let patch_refs: Vec<(usize, &[u32])> = raw_patches
                .iter()
                .map(|(off, w)| (*off, w.as_slice()))
                .collect();
            patch_cpu(&mut incremental, &layout, &terrain, true, word_offset, &patch_refs);
            let (_, expected) = build_cpu(&terrain, cols, true, word_offset);
            assert_eq!(incremental, expected);
        }
    }

    #[test]
    fn contiguous_buried_strata_preserve_col_min_while_air_gaps_and_crater_trees_do_not_lift_it() {
        for height in [192usize, 512usize] {
            let wide = height > 255;
            let stride = distant::column_words(height as u32);
            let top = if wide { 412usize } else { 156usize };
            let cols = [8u32, 4u32];
            let word_offset = 7usize;
            let mut terrain =
                vec![0u32; word_offset + (cols[0] as usize) * (cols[1] as usize) * stride];

            let put_col = |buf: &mut [u32], qx: u32, qz: u32, col: &[u16]| {
                let enc = distant::encode_presentation(col);
                let dst = word_offset + ((qx + cols[0] * qz) as usize) * stride;
                buf[dst..dst + stride].copy_from_slice(&enc[..stride]);
            };

            // Default solid mountain plateau across all columns.
            for qz in 0..cols[1] {
                for qx in 0..cols[0] {
                    let mut col = vec![0u16; height];
                    col[..top].fill(6);
                    col[top - 1] = 7;
                    put_col(&mut terrain, qx, qz, &col);
                }
            }

            // (0, 0): Solid column with buried ore seam (palette 11) -> 3 contiguous spans.
            {
                let mut col = vec![0u16; height];
                col[..40].fill(6);
                col[40..60].fill(11);
                col[60..top].fill(6);
                col[top - 1] = 7;
                put_col(&mut terrain, 0, 0, &col);
            }
            // (1, 0): Solid column with buried concrete foundation (2), worn rock (12), and blast slag (13).
            {
                let mut col = vec![0u16; height];
                col[..28].fill(6);
                col[28..52].fill(2);
                col[52..84].fill(12);
                col[84..top].fill(13);
                put_col(&mut terrain, 1, 0, &col);
            }
            assert_eq!(
                column_bounds(&terrain, cols, wide, word_offset, 0, 0),
                (top as u32, top as u32),
                "buried ore seam inside uninterrupted solid column must not collapse col_min (wide={wide})"
            );
            assert_eq!(
                column_bounds(&terrain, cols, wide, word_offset, 1, 0),
                (top as u32, top as u32),
                "buried foundation/worn-rock/slag strata must advance col_min to top (wide={wide})"
            );

            // Tile (0, 0) in L0 covers (0..2, 0..2), which are all uninterrupted `top` columns
            // despite buried non-{1,6,7,8} seams!
            let (layout, pyramid) = build_cpu(&terrain, cols, wide, word_offset);
            assert_eq!(
                unpack_bounds(pyramid[layout.word_index(0, 0, 0)]),
                (top as u32, top as u32),
                "L0 tile min_y must stay at full mountain top across buried seams (wide={wide})"
            );

            // (2, 1): Subterranean cave air gap [30..52] inside solid bedrock.
            {
                let mut col = vec![0u16; height];
                col[..top].fill(6);
                col[30..52].fill(0);
                put_col(&mut terrain, 2, 1, &col);
            }
            assert_eq!(
                column_bounds(&terrain, cols, wide, word_offset, 2, 1),
                (30, top as u32),
                "subterranean air gap must stop col_min at cave floor while keeping col_max (wide={wide})"
            );

            // (3, 1): Unsupported overhang over empty air at y = 0.
            {
                let mut col = vec![0u16; height];
                col[90..120].fill(3);
                put_col(&mut terrain, 3, 1, &col);
            }
            assert_eq!(
                column_bounds(&terrain, cols, wide, word_offset, 3, 1),
                (0, 120),
                "floating overhang over y=0 void must keep col_min=0 (wide={wide})"
            );

            // (4, 1): Tree trunk (5) + canopy (4) standing directly on crater floor (y = 64),
            // plus an overhanging beam touching top of canopy [116..124].
            {
                let mut col = vec![0u16; height];
                col[..64].fill(6);
                col[64..92].fill(5);
                col[92..116].fill(4);
                col[116..124].fill(2);
                put_col(&mut terrain, 4, 1, &col);
            }
            assert_eq!(
                column_bounds(&terrain, cols, wide, word_offset, 4, 1),
                (64, 124),
                "trees (4, 5) touching crater floor must stop col_min at crater floor (wide={wide})"
            );

            // (5, 1): Tree growing at y = 0 inside a deep crater excavated to y = 0.
            {
                let mut col = vec![0u16; height];
                col[..24].fill(5);
                col[24..44].fill(4);
                put_col(&mut terrain, 5, 1, &col);
            }
            assert_eq!(
                column_bounds(&terrain, cols, wide, word_offset, 5, 1),
                (0, 44),
                "tree rooted at y=0 inside deep crater must keep col_min=0 (wide={wide})"
            );
        }
    }
}
