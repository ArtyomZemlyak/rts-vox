//! Conservative empty-space acceleration for the wrapped terrain window and
//! two-level `[min_y, max_y]` mipmap for distant column raymarching.
//! Only changed bricks and changed distant tiles are rebuilt.
use super::*;
use std::ops::Range;

const MAX_BRICKS: usize = TERRAIN_WORDS / 64;
pub(super) const DISTANT_MIP_BASE: usize = MAX_BRICKS + MAX_BRICKS / 64;
const DISTANT_L0_MAX: usize = (distant::MAX_SIDE as usize / 4) * (distant::MAX_SIDE as usize / 4);
const DISTANT_L1_MAX: usize = (distant::MAX_SIDE as usize / 16) * (distant::MAX_SIDE as usize / 16);
const DISTANT_MIP_WORDS: usize = DISTANT_L0_MAX + DISTANT_L1_MAX;
const RELIEF_BASE: usize = DISTANT_MIP_BASE + DISTANT_MIP_WORDS;
const RELIEF_COLUMNS: usize = 1280 * 1280;

// Rebuild touched XZ tiles plus a four-column filter halo. Physical
// addresses wrap. The shader rejects neighbours outside the logical window.
#[cfg(test)]
fn relief_tiles(indices: &[u32], dims: [u32; 3]) -> Vec<u32> {
    relief_tiles_with_seams(indices, dims, &[])
}

fn relief_tiles_with_seams(
    indices: &[u32],
    dims: [u32; 3],
    seam_origins: &[[i32; 3]],
) -> Vec<u32> {
    let [nx, ny, nz] = dims.map(|d| d / 8);
    let mut dirty = vec![false; (nx * nz) as usize];
    let mut mark_tile_halo = |x: u32, z: u32| {
        for dz in [nz - 1, 0, 1] {
            for dx in [nx - 1, 0, 1] {
                dirty[((x + dx) % nx + nx * ((z + dz) % nz)) as usize] = true;
            }
        }
    };
    for &i in indices {
        let x = i % nx;
        let z = i / (nx * ny);
        mark_tile_halo(x, z);
    }
    for origin in seam_origins {
        let ox = (origin[0].max(0) as u32 / 8) % nx;
        let oz = (origin[2].max(0) as u32 / 8) % nz;
        for edge_x in [ox, (ox + nx - 1) % nx] {
            for z in 0..nz {
                mark_tile_halo(edge_x, z);
            }
        }
        for edge_z in [oz, (oz + nz - 1) % nz] {
            for x in 0..nx {
                mark_tile_halo(x, edge_z);
            }
        }
    }
    dirty
        .iter()
        .enumerate()
        .filter_map(|(i, &v)| v.then_some(i as u32))
        .collect()
}

fn relief_keep_bounds(
    previous_origin: Option<[i32; 3]>,
    window: TerrainWindow,
    full_replace: bool,
) -> UVec4 {
    if full_replace {
        return UVec4::new(u32::MAX, u32::MAX, 0, 0);
    }
    let Some(prev) = previous_origin else {
        return UVec4::new(u32::MAX, u32::MAX, 0, 0);
    };
    let [ox, _, oz] = window.origin.map(|v| v as u32);
    let [px, _, pz] = prev.map(|v| v as u32);
    let kx0 = px.max(ox);
    let kz0 = pz.max(oz);
    let kx1 = (px + window.dims[0]).min(ox + window.dims[0]);
    let kz1 = (pz + window.dims[2]).min(oz + window.dims[2]);
    if kx0 < kx1 && kz0 < kz1 {
        UVec4::new(kx0, kz0, kx1, kz1)
    } else {
        UVec4::new(u32::MAX, u32::MAX, 0, 0)
    }
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ReliefWindow {
    origin: UVec4,
    keep: UVec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct DistantMipConfig {
    grid: UVec4,
    counts: UVec4,
}

pub(super) struct Bricks {
    pub buffer: Buffer,
    indices: Buffer,
    coarse_indices: Buffer,
    config: UniformBuffer<UVec4>,
    group: Option<([BufferId; 2], BindGroup)>,
    layout: BindGroupLayoutDescriptor,
    build: CachedComputePipelineId,
    reduce: CachedComputePipelineId,
    columns: CachedComputePipelineId,
    filter: CachedComputePipelineId,
    relief_indices: Buffer,
    relief_pending: u32,
    canopy: canopy::CanopyGrid,
    ground_history: ground_history::Heights,
    origin: UniformBuffer<ReliefWindow>,
    previous_origin: Option<[i32; 3]>,
    distant_config: UniformBuffer<DistantMipConfig>,
    distant_l0_indices: Buffer,
    distant_l1_indices: Buffer,
    distant_group: Option<([BufferId; 2], BindGroup)>,
    distant_layout: BindGroupLayoutDescriptor,
    distant_l0: CachedComputePipelineId,
    distant_l1: CachedComputePipelineId,
    distant_key: [u32; 4],
    distant_full: bool,
    distant_l0_pending: u32,
    distant_l1_pending: u32,
    distant_l0_dirty: Vec<u64>,
    distant_l1_dirty: Vec<u64>,
    pending: u32,
    coarse_pending: u32,
    dirty: Vec<u64>,
    full: bool,
    dims: [u32; 3],
}

impl Bricks {
    pub fn new(
        device: &RenderDevice,
        cache: &PipelineCache,
        shader: Handle<Shader>,
        distant_shader: Handle<Shader>,
    ) -> Self {
        let layout = BindGroupLayoutDescriptor::new(
            "terrain brick build",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<UVec4>(false),
                    storage_buffer_read_only::<Vec<u32>>(false),
                    storage_buffer_read_only::<Vec<u32>>(false),
                    storage_buffer::<Vec<u32>>(false),
                    storage_buffer_read_only::<Vec<u32>>(false),
                    storage_buffer_read_only::<Vec<u32>>(false),
                    uniform_buffer::<ReliefWindow>(false),
                ),
            ),
        );
        let build = cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("terrain brick build".into()),
            layout: vec![layout.clone()],
            shader: shader.clone(),
            entry_point: Some("build".into()),
            ..default()
        });
        let reduce = cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("terrain coarse brick build".into()),
            layout: vec![layout.clone()],
            shader: shader.clone(),
            entry_point: Some("reduce".into()),
            ..default()
        });
        let relief_pass = |name: &'static str| {
            cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some(name.into()),
                layout: vec![layout.clone()],
                shader: shader.clone(),
                entry_point: Some(name.into()),
                ..default()
            })
        };
        let columns = relief_pass("relief_columns");
        let filter = relief_pass("relief_filter");
        let distant_layout = BindGroupLayoutDescriptor::new(
            "distant column mip build",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<DistantMipConfig>(false),
                    storage_buffer_read_only::<Vec<u32>>(false),
                    storage_buffer::<Vec<u32>>(false),
                    storage_buffer_read_only::<Vec<u32>>(false),
                    storage_buffer_read_only::<Vec<u32>>(false),
                ),
            ),
        );
        let distant_l0 = cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("distant column mip l0".into()),
            layout: vec![distant_layout.clone()],
            shader: distant_shader.clone(),
            entry_point: Some("build_l0".into()),
            ..default()
        });
        let distant_l1 = cache.queue_compute_pipeline(ComputePipelineDescriptor {
            label: Some("distant column mip l1".into()),
            layout: vec![distant_layout.clone()],
            shader: distant_shader,
            entry_point: Some("build_l1".into()),
            ..default()
        });
        let make_buffer = |label, words: usize| {
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: (words * 4) as u64,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            buffer: make_buffer(
                "terrain occupied bricks and distant mip",
                RELIEF_BASE + 2 * RELIEF_COLUMNS + 2 * (RELIEF_COLUMNS / 64)
                    + crate::world_props::damage::CAP + canopy::WORDS + ground_history::WORDS,
            ),
            indices: make_buffer("terrain dirty bricks", DISTANT_MIP_BASE),
            coarse_indices: make_buffer("terrain dirty coarse bricks", DISTANT_MIP_BASE),
            config: UniformBuffer::from(UVec4::ZERO),
            group: None,
            layout,
            build,
            reduce,
            columns,
            filter,
            relief_indices: make_buffer("dirty relief tiles", RELIEF_COLUMNS / 64),
            relief_pending: 0,
            canopy: default(),
            ground_history: default(),
            origin: UniformBuffer::from(ReliefWindow::default()),
            previous_origin: None,
            distant_config: UniformBuffer::from(DistantMipConfig::default()),
            distant_l0_indices: make_buffer("distant dirty mip l0", DISTANT_L0_MAX),
            distant_l1_indices: make_buffer("distant dirty mip l1", DISTANT_L1_MAX),
            distant_group: None,
            distant_layout,
            distant_l0,
            distant_l1,
            distant_key: [0; 4],
            distant_full: false,
            distant_l0_pending: 0,
            distant_l1_pending: 0,
            distant_l0_dirty: vec![],
            distant_l1_dirty: vec![],
            pending: 0,
            coarse_pending: 0,
            dirty: vec![],
            full: false,
            dims: [0; 3],
        }
    }

    // Coverage changes on a new forest or presentation mode, including
    // transitions without any terrain upload. Reclassify the occupied
    // columns before the very next query; panning does not touch the grid.
    pub fn sync_canopy(&mut self, next: &canopy::CanopyGrid, queue: &RenderQueue) {
        if self.canopy.same_upload(next) {
            return;
        }
        queue.write_buffer(&self.buffer, (4 * canopy::BASE) as u64,
            super::le_bytes(next.upload()).as_ref());
        self.canopy = next.clone();
        self.full = true;
    }

    pub fn is_ready(&self) -> bool {
        self.distant_l0_pending == 0 && self.distant_l1_pending == 0 && self.pending == 0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        window: TerrainWindow,
        history: &ground_history::Heights,
        patches: &[Range<usize>],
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
        // The fit at the upper boundary depends on whether it is a
        // moving cache edge or the top of the actual world.
        if (self.distant_key[0] != 0) != (cols[0] != 0) {
            self.full = true;
        }
        if cols[0] == 0 || cols[1] == 0 {
            self.distant_key = [0; 4];
            self.distant_full = false;
            self.distant_l0_pending = 0;
            self.distant_l1_pending = 0;
        } else {
            let l0_w = cols[0].div_ceil(4) as usize;
            let l0_h = cols[1].div_ceil(4) as usize;
            let l0_total = l0_w * l0_h;
            let l1_w = l0_w.div_ceil(4);
            let l1_h = l0_h.div_ceil(4);
            let l1_total = l1_w * l1_h;
            if self.distant_key != next_key {
                self.distant_key = next_key;
                self.distant_l0_dirty = vec![0; l0_total.div_ceil(64)];
                self.distant_l1_dirty = vec![0; l1_total.div_ceil(64)];
                self.distant_full = true;
            }
            let total_col_words =
                (cols[0] as usize) * (cols[1] as usize) * if wide != 0 { 8 } else { 4 };
            let patched_words: usize = distant_patches.iter().map(|(_, w)| w.len()).sum();
            if distant_uploaded && patched_words >= total_col_words / 8 {
                self.distant_full = true;
            }
            if distant_uploaded && !self.distant_full {
                let stride = if wide != 0 { 8usize } else { 4usize };
                for (off, words) in distant_patches {
                    if words.is_empty() {
                        continue;
                    }
                    let first_col = off / stride;
                    let last_col = (off + words.len() - 1) / stride;
                    for col in first_col..=last_col.min((cols[0] as usize) * (cols[1] as usize) - 1)
                    {
                        let qx = col % cols[0] as usize;
                        let qz = col / cols[0] as usize;
                        let i0 = (qx >> 2) + l0_w * (qz >> 2);
                        let i1 = (qx >> 4) + l1_w * (qz >> 4);
                        self.distant_l0_dirty[i0 / 64] |= 1u64 << (i0 % 64);
                        self.distant_l1_dirty[i1 / 64] |= 1u64 << (i1 % 64);
                    }
                }
            }
            if self.distant_full
                || distant_uploaded
                || self.distant_l0_pending > 0
                || self.distant_l1_pending > 0
            {
                let (l0_count, l1_count, full_flag) = if self.distant_full {
                    (l0_total as u32, l1_total as u32, 0x8000_0000u32)
                } else {
                    let collect_bits = |bits_slice: &[u64]| -> Vec<u32> {
                        bits_slice
                            .iter()
                            .enumerate()
                            .flat_map(|(i, &bits)| {
                                let mut b = bits;
                                std::iter::from_fn(move || {
                                    if b == 0 {
                                        return None;
                                    }
                                    let bit = b.trailing_zeros();
                                    b &= b - 1;
                                    Some(i as u32 * 64 + bit)
                                })
                            })
                            .collect()
                    };
                    let l0_idx = collect_bits(&self.distant_l0_dirty);
                    let l1_idx = collect_bits(&self.distant_l1_dirty);
                    if !l0_idx.is_empty() {
                        queue.write_buffer(
                            &self.distant_l0_indices,
                            0,
                            super::le_bytes(&l0_idx).as_ref(),
                        );
                    }
                    if !l1_idx.is_empty() {
                        queue.write_buffer(
                            &self.distant_l1_indices,
                            0,
                            super::le_bytes(&l1_idx).as_ref(),
                        );
                    }
                    (l0_idx.len() as u32, l1_idx.len() as u32, 0u32)
                };
                self.distant_l0_pending = l0_count;
                self.distant_l1_pending = l1_count;
                if l0_count > 0 || l1_count > 0 {
                    self.distant_config.set(DistantMipConfig {
                        grid: UVec4::new(cols[0], cols[1], wide, word_offset),
                        counts: UVec4::new(l0_count | full_flag, l1_count | full_flag, 0, 0),
                    });
                    self.distant_config.write_buffer(device, queue);
                    let dcfg_id = self
                        .distant_config
                        .buffer()
                        .expect("distant mip config buffer")
                        .id();
                    let d_ids = [dcfg_id, terrain.id()];
                    if self
                        .distant_group
                        .as_ref()
                        .is_none_or(|(ids, _)| *ids != d_ids)
                    {
                        let bg = device.create_bind_group(
                            "distant column mip build",
                            &cache.get_bind_group_layout(&self.distant_layout),
                            &BindGroupEntries::sequential((
                                self.distant_config.binding().unwrap(),
                                terrain.as_entire_binding(),
                                self.buffer.as_entire_binding(),
                                self.distant_l0_indices.as_entire_binding(),
                                self.distant_l1_indices.as_entire_binding(),
                            )),
                        );
                        self.distant_group = Some((d_ids, bg));
                    }
                }
            }
        }

        // Misaligned or tiny diagnostic windows use the original voxel march.
        if window.dims.iter().any(|d| *d == 0 || d % 8 != 0)
            || window.origin.iter().any(|v| *v < 0 || v % 8 != 0)
        {
            self.dims = [0; 3];
            self.pending = 0;
            self.coarse_pending = 0;
            self.relief_pending = 0;
            return;
        }
        let count = window.words() / 64;
        let dims_changed = self.dims != window.dims;
        if dims_changed {
            self.dims = window.dims;
            self.dirty = vec![0; count.div_ceil(64)];
            self.full = true;
        }
        // The wrapped addresses overlap after a stream shift. Fit tiles on
        // both sides of the old and new window seams must be reclassified.
        let prev_origin = self.previous_origin;
        let moved = prev_origin != Some(window.origin);
        let y_moved = prev_origin.is_some_and(|p| p[1] != window.origin[1]);
        let mut references_changed = false;
        history.updates(&self.ground_history, |offset, data, tile| {
            queue.write_buffer(&self.buffer, (4 * offset) as u64, super::le_bytes(data).as_ref());
            if !self.full {
                references_changed |= ground_history::mark_columns(&mut self.dirty, window, tile);
            }
        });
        self.ground_history = history.extracted();
        if patches.is_empty() && self.pending == 0 && !self.full && !moved && !references_changed {
            return;
        }
        if y_moved
            || (moved && patches.is_empty())
            || patches.iter().map(|r| r.len()).sum::<usize>() >= window.words() / 8
        {
            self.full = true;
        }
        // Accumulate until submitted, even if a pipeline is still compiling.
        if !self.full {
            for span in patches {
                mark(&mut self.dirty, window.dims, span.clone());
            }
        }
        let indices: Vec<u32> = if self.full {
            vec![]
        } else {
            self.dirty
                .iter()
                .enumerate()
                .flat_map(|(i, &bits)| {
                    let mut b = bits;
                    std::iter::from_fn(move || {
                        if b == 0 {
                            return None;
                        }
                        let bit = b.trailing_zeros();
                        b &= b - 1;
                        Some(i as u32 * 64 + bit)
                    })
                })
                .collect()
        };
        self.pending = if self.full {
            count as u32
        } else {
            indices.len() as u32
        };
        if self.pending == 0 {
            self.relief_pending = 0;
            return;
        }
        if !self.full {
            queue.write_buffer(&self.indices, 0, super::le_bytes(&indices).as_ref());
        }
        self.coarse_pending = 0;
        if self.dims.iter().all(|n| n % 32 == 0) {
            let count = self.dims.iter().map(|n| n / 32).product::<u32>();
            if self.full {
                self.coarse_pending = count;
            } else {
                let coarse = coarse_dirty(&indices, self.dims);
                self.coarse_pending = coarse.len() as u32;
                queue.write_buffer(&self.coarse_indices, 0, super::le_bytes(&coarse).as_ref());
            }
        }
        let full_replace = dims_changed
            || prev_origin.is_none()
            || (patches.len() == 1 && patches[0] == (0..window.words()));
        let keep = relief_keep_bounds(prev_origin, window, full_replace);
        self.previous_origin = Some(window.origin);
        let [ox, oy, oz] = window.origin.map(|v| v as u32);
        self.origin.set(ReliefWindow {
            origin: UVec4::new(
                ox, oy, oz,
                u32::from(cols[0] != 0 && oy + window.dims[1] < distant_bounds.y as u32)
                    | (u32::from(history.active()) << 1),
            ),
            keep,
        });
        self.origin.write_buffer(device, queue);
        self.relief_pending = if window.dims[0] > 1280 || window.dims[2] > 1280 {
            0
        } else if self.full {
            window.dims[0] * window.dims[2] / 64
        } else {
            let mut seams = Vec::new();
            if moved {
                if let Some(prev) = prev_origin {
                    seams.push(prev);
                }
                seams.push(window.origin);
            }
            let tiles = relief_tiles_with_seams(&indices, window.dims, &seams);
            queue.write_buffer(&self.relief_indices, 0, super::le_bytes(&tiles).as_ref());
            tiles.len() as u32
        };
        self.config.set(UVec4::new(
            window.dims[0],
            window.dims[1],
            window.dims[2],
            self.pending | if self.full { 0x80000000 } else { 0 },
        ));
        self.config.write_buffer(device, queue);
        let cfg_buf_id = self.config.buffer().expect("brick config buffer").id();
        let group_ids = [cfg_buf_id, terrain.id()];
        if self.group.as_ref().is_none_or(|(ids, _)| *ids != group_ids) {
            let bg = device.create_bind_group(
                "terrain brick build",
                &cache.get_bind_group_layout(&self.layout),
                &BindGroupEntries::sequential((
                    self.config.binding().unwrap(),
                    terrain.as_entire_binding(),
                    self.indices.as_entire_binding(),
                    self.buffer.as_entire_binding(),
                    self.coarse_indices.as_entire_binding(),
                    self.relief_indices.as_entire_binding(),
                    self.origin.binding().unwrap(),
                )),
            );
            self.group = Some((group_ids, bg));
        }
    }

    pub fn encode(&mut self, cache: &PipelineCache, encoder: &mut CommandEncoder) -> bool {
        if self.distant_l0_pending > 0 || self.distant_l1_pending > 0 {
            let (Some(l0), Some(l1), Some((_, dgroup))) = (
                cache.get_compute_pipeline(self.distant_l0),
                cache.get_compute_pipeline(self.distant_l1),
                &self.distant_group,
            ) else {
                return false;
            };
            if self.distant_l0_pending > 0 {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some("distant column mip l0"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(l0);
                pass.set_bind_group(0, dgroup, &[]);
                pass.dispatch_workgroups(self.distant_l0_pending.div_ceil(64), 1, 1);
            }
            if self.distant_l1_pending > 0 {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some("distant column mip l1"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(l1);
                pass.set_bind_group(0, dgroup, &[]);
                pass.dispatch_workgroups(self.distant_l1_pending.div_ceil(64), 1, 1);
            }
            self.distant_l0_pending = 0;
            self.distant_l1_pending = 0;
            self.distant_full = false;
            self.distant_l0_dirty.fill(0);
            self.distant_l1_dirty.fill(0);
        }
        if self.pending == 0 {
            return true;
        }
        let (Some(columns), Some(filter)) = (
            cache.get_compute_pipeline(self.columns),
            cache.get_compute_pipeline(self.filter),
        ) else {
            return false;
        };
        let (Some(build), Some(reduce), Some((_, group))) = (
            cache.get_compute_pipeline(self.build),
            cache.get_compute_pipeline(self.reduce),
            &self.group,
        ) else {
            return false;
        };
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("terrain brick build"),
                timestamp_writes: None,
            });
            pass.set_pipeline(build);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(self.pending.min(65535), self.pending.div_ceil(65535), 1);
        }
        if self.coarse_pending != 0 {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("terrain coarse brick build"),
                timestamp_writes: None,
            });
            pass.set_pipeline(reduce);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(self.coarse_pending, 1, 1);
        }
        if self.relief_pending > 0 {
            for kernel in [columns, filter] {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some("terrain relief"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(kernel);
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups(self.relief_pending, 1, 1);
            }
        }
        self.pending = 0;
        self.coarse_pending = 0;
        self.relief_pending = 0;
        self.full = false;
        self.dirty.fill(0);
        true
    }
}

// Map changed 8³ bricks to their containing 32³ brick once each. The GPU
// reduces all 64 children, including removals, for every affected parent.
fn coarse_dirty(fine_indices: &[u32], dims: [u32; 3]) -> Vec<u32> {
    let fine = dims.map(|n| n / 8);
    let coarse = dims.map(|n| n / 32);
    let count = coarse.iter().product::<u32>() as usize;
    let mut marked = vec![0u64; count.div_ceil(64)];
    for &i in fine_indices {
        let x = i % fine[0];
        let y = i / fine[0] % fine[1];
        let z = i / (fine[0] * fine[1]);
        let parent = x / 4 + coarse[0] * (y / 4 + coarse[1] * (z / 4));
        marked[parent as usize / 64] |= 1u64 << (parent % 64);
    }
    marked
        .iter()
        .enumerate()
        .flat_map(|(i, &bits)| {
            let mut bits = bits;
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let bit = bits.trailing_zeros();
                bits &= bits - 1;
                Some(i as u32 * 64 + bit)
            })
        })
        .collect()
}

// A word is eight consecutive x voxels. Visit rows, not individual words;
// repeated y/z rows coalesce into a small bitset before any GPU upload.
fn mark(bits: &mut [u64], dims: [u32; 3], mut words: Range<usize>) {
    let nx = dims[0] as usize / 8;
    let ny = dims[1] as usize;
    while words.start < words.end {
        let row = words.start / nx;
        let x = words.start % nx;
        let n = (nx - x).min(words.end - words.start);
        let mut first = x + nx * ((row % ny) / 8 + ny / 8 * (row / ny / 8));
        let last = first + n;
        while first < last {
            let span = (64 - first % 64).min(last - first);
            bits[first / 64] |= (u64::MAX >> (64 - span)) << (first % 64);
            first += span;
        }
        words.start += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distant_mip_base_matches_shader_constants() {
        assert_eq!(DISTANT_MIP_BASE, 624_000);
        assert!(
            include_str!("../distant_mip.wgsl").contains("const MIP_BASE: u32 = 624000u;"),
            "distant_mip.wgsl MIP_BASE out of sync with DISTANT_MIP_BASE"
        );
        assert!(
            include_str!("../terrain_common.wgsl")
                .contains("const DISTANT_MIP_BASE: u32 = 624000u;"),
            "terrain_common.wgsl DISTANT_MIP_BASE out of sync with DISTANT_MIP_BASE"
        );
    }
    #[test]
    fn sparse_coarse_bricks_cover_every_changed_child_once() {
        for dims in [[32, 32, 32], [96, 64, 160], [1280, 192, 1280]] {
            let fine = dims.map(|n| n / 8);
            let coarse = dims.map(|n| n / 32);
            let count = fine.iter().product::<u32>();
            let changed: Vec<u32> = (0..count)
                .filter(|i| i % 113 == 0 || i % 127 == 3)
                .collect();
            let got = coarse_dirty(&changed, dims);
            let mut expected = std::collections::BTreeSet::new();
            for i in changed {
                let (x, y, z) = (i % fine[0], i / fine[0] % fine[1], i / (fine[0] * fine[1]));
                expected.insert(x / 4 + coarse[0] * (y / 4 + coarse[1] * (z / 4)));
            }
            assert_eq!(got, expected.into_iter().collect::<Vec<_>>());
            assert!(coarse_dirty(&[], dims).is_empty());
        }
    }
    #[test]
    fn dirty_rows_match_every_patched_voxel_including_wrap_and_partial_words() {
        for dims in [[24, 16, 40], [1280, 192, 1280]] {
            let count = dims.iter().product::<u32>() as usize / 512;
            let words = count * 64;
            let spans = [
                0..1,
                1..137,
                words / 2 - 13..words / 2 + 83,
                words - 191..words,
            ];
            let mut marked = vec![0; count.div_ceil(64)];
            let mut expected = marked.clone();
            for span in spans {
                mark(&mut marked, dims, span.clone());
                for word in span {
                    let i = word * 8;
                    let x = i % dims[0] as usize;
                    let y = i / dims[0] as usize % dims[1] as usize;
                    let z = i / (dims[0] * dims[1]) as usize;
                    let b = x / 8 + dims[0] as usize / 8 * (y / 8 + dims[1] as usize / 8 * (z / 8));
                    expected[b / 64] |= 1 << (b % 64);
                }
            }
            assert_eq!(marked, expected);
            mark(&mut marked, dims, 0..words);
            assert_eq!(
                marked.iter().map(|b| b.count_ones()).sum::<u32>() as usize,
                count
            );
        }
    }
}

#[test]
fn dirty_relief_wraps_and_merges_vertical_edits() {
    assert_eq!(RELIEF_BASE, 1059200);
    assert_eq!(
        relief_tiles(&[0, 4], [32, 32, 32]),
        [0, 1, 3, 4, 5, 7, 12, 13, 15]
    );
    let win = TerrainWindow {
        origin: [64, 0, 96],
        dims: [1280, 192, 1280],
    };
    assert_eq!(
        relief_keep_bounds(Some([32, 0, 96]), win, false),
        UVec4::new(64, 96, 1312, 1376)
    );
    assert_eq!(
        relief_keep_bounds(Some([32, 0, 96]), win, true),
        UVec4::new(u32::MAX, u32::MAX, 0, 0)
    );
}
