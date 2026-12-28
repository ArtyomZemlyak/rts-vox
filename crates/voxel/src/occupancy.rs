//! Physical storage of the derived occupancy volume.
//!
//! Small grids (`<= 16 MiB` dense) keep a flat `Vec<u64>` buffer. Large worlds
//! (`1x1 km`, `2x2 km`, and read replicas) store a two-level copy-on-write
//! hierarchy:
//! - Level 1 (`64 x 32 x 32` macro-blocks, segmented into `4 KiB` `Arc` pages)
//!   resolves uniform sky (`TAG_EMPTY`), uniform interior bedrock (`TAG_FULL`),
//!   and uniform partial-X boundary bedrock (`TAG_TAIL`) with zero heap backing.
//! - Level 2 (`MacroBlock`, `8 x 4` sub-slots of `64 x 4 x 8` voxels = `256 B`
//!   per mixed `SubTile`) allocates `Arc<SubTile>` leaves only for actual
//!   surface-crossing boundary strips, and immediately recompacts both
//!   `SubTile`s and `MacroBlock`s back to zero-heap uniform tags whenever
//!   digs or fills make a region uniform again.
//!
//! Coordinate order, reset, undo, material ownership, state hashes, and wire
//! formats do not depend on physical occupancy layout.

use std::ops::Index;
use std::sync::{Arc, OnceLock};

use super::Generator;
use crate::store::{AIR, CS};

/// Worlds whose flat occupancy volume exceeds 16 MiB build and run directly on
/// [`Occupancy::Paged`], keeping small unit-test grids flat while cutting
/// kilometre-scale RAM from `~15..60 GiB` down to `< 150..450 MiB`.
pub(super) const PAGED_THRESHOLD_BYTES: u64 = 16 * 1024 * 1024;

const MACRO_Y: usize = 32;
const MACRO_Z: usize = 32;
const SUB_Y: usize = 4;
const SUB_Z: usize = 8;
const SUB_Y_COUNT: usize = MACRO_Y / SUB_Y; // 8
const SUB_Z_COUNT: usize = MACRO_Z / SUB_Z; // 4
const SUB_SLOTS: usize = SUB_Y_COUNT * SUB_Z_COUNT; // 32

const TAG_EMPTY: u32 = 0;
const TAG_FULL: u32 = 1;
const TAG_TAIL: u32 = 2;
const COMMON: u32 = 3;
const COMMON_U8: u8 = 3;

/// `1024 * 4 B = 4 KiB` per COW L1 directory page.
const L1_PAGE: usize = 1024;
/// `256 * 8 B = 2 KiB` per COW macro-pointer directory slab.
const MACRO_PAGE: usize = 256;

type SubTile = [[u64; SUB_Z]; SUB_Y];
type L1Chunk = [u32; L1_PAGE];
type MacroSlab = [Option<Arc<MacroBlock>>; MACRO_PAGE];

#[derive(Clone)]
struct MacroBlock {
    /// Sub-slot index `((sy << 2) | sz)` in `0..32`:
    /// `0` = all `0`, `1` = all `u64::MAX`, `2` = all `tail`,
    /// `>= 3` => `tiles[(tag - 3) as usize]`.
    tags: [u8; SUB_SLOTS],
    tiles: Vec<Arc<SubTile>>,
}

#[derive(Clone)]
pub(super) enum Occupancy {
    Dense(Vec<u64>),
    Paged(Box<Pages>),
}

pub(super) struct Pages {
    nx: usize,
    wx: usize,
    ny: usize,
    nz: usize,
    my: usize,
    mz: usize,
    tail: u64,
    l1_len: usize,
    l1: Vec<Arc<L1Chunk>>,
    macros: Vec<Arc<MacroSlab>>,
    macros_len: usize,
    free_macros: Vec<u32>,
    /// Compatibility flat view for callers explicitly requesting `&[u64]` via
    /// `World::bits()`. Never populated during normal simulation or rendering.
    export: OnceLock<Vec<u64>>,
}

impl Clone for Pages {
    fn clone(&self) -> Self {
        Self {
            nx: self.nx,
            wx: self.wx,
            ny: self.ny,
            nz: self.nz,
            my: self.my,
            mz: self.mz,
            tail: self.tail,
            l1_len: self.l1_len,
            l1: self.l1.clone(),
            macros: self.macros.clone(),
            macros_len: self.macros_len,
            free_macros: self.free_macros.clone(),
            export: OnceLock::new(),
        }
    }
}

#[inline]
fn empty_macro_slab() -> Arc<MacroSlab> {
    Arc::new(std::array::from_fn(|_| None))
}

#[inline]
fn tail_mask(nx: usize) -> u64 {
    if nx == 0 {
        0
    } else {
        u64::MAX >> ((64 - nx % 64) % 64)
    }
}

#[inline]
fn classify_subtile(
    tile: &SubTile,
    y_len: usize,
    z_len: usize,
    full_word: u64,
    full_tag: u8,
) -> Option<u8> {
    let first = tile[0][0];
    let tag = if first == 0 {
        TAG_EMPTY as u8
    } else if first == full_word {
        full_tag
    } else {
        return None;
    };
    for row in tile.iter().take(y_len) {
        for &w in row.iter().take(z_len) {
            if w != first {
                return None;
            }
        }
    }
    Some(tag)
}

#[inline]
fn classify_macro(tags: &[u8; SUB_SLOTS], sy_len: usize, sz_len: usize) -> Option<u8> {
    let first = tags[0];
    if first >= COMMON_U8 {
        return None;
    }
    for sy in 0..sy_len {
        let base = sy << 2;
        for sz in 0..sz_len {
            if tags[base | sz] != first {
                return None;
            }
        }
    }
    Some(first)
}

#[inline]
fn certify_half(g: &dyn Generator, lo: [u32; 3], hi: [u32; 3]) -> Option<bool> {
    let cs = CS as u32;
    let mat = if hi[0] - lo[0] == cs && hi[1] - lo[1] == cs && hi[2] - lo[2] == cs {
        g.uniform_chunk(lo, hi)
    } else {
        g.uniform_box(lo, hi)
    };
    mat.map(|m| m != AIR)
}

/// During a paged build, 64 by 32 columns share one scratch buffer.
/// Retain a proof for each aligned 8 by 8 floor tile while materials
/// are live. A missing point leaves its entire tile for the exact reader.
pub(super) type FloorPass<'a> = ([super::Mat; 2], &'a [OnceLock<super::FloorTile>]);

#[derive(Clone, Copy)]
struct FloorSpan {
    bounds: [u16; 2],
    bare: bool,
    points: u8,
}

impl FloorSpan {
    const EMPTY: Self = Self {
        bounds: [u16::MAX, 0],
        bare: true,
        points: 0,
    };

    #[inline]
    fn record(&mut self, base: usize, filled: &[super::Mat], yielding: [super::Mat; 2]) {
        // The prefix ends at the highest solid cell, or is empty.
        // A buried solid below base may yield. Do not guess its material.
        let mut n = filled.len();
        while n > 0 && (filled[n - 1] == AIR || yielding.contains(&filled[n - 1])) {
            n -= 1;
        }
        if n == 0 && base != 0 {
            return;
        }
        let y = (base + n) as u16;
        self.bounds = [self.bounds[0].min(y), self.bounds[1].max(y)];
        self.bare &= n == filled.len();
        self.points += 1;
    }
}

#[inline]
fn publish_floors(
    (key, slots): FloorPass<'_>,
    spans: &[FloorSpan; 8 * (MACRO_Z / 8)],
    origin: [usize; 2],
    extent: [usize; 2],
    stride: usize,
) {
    let [x0, z0] = origin;
    let [width, depth] = extent;
    for z in (0..depth).step_by(8) {
        for x in (0..width).step_by(8) {
            let span = spans[z + x / 8];
            if usize::from(span.points) != (width - x).min(8) * (depth - z).min(8) {
                continue;
            }
            let flat = (span.bare && span.bounds[0] == span.bounds[1]).then_some(span.bounds[0]);
            let slot = (z0 + z) / 8 * stride + (x0 + x) / 8;
            let result = slots[slot].set((key, span.bounds, flat, span.bare));
            debug_assert!(result.is_ok(), "overlapping floor tiles");
        }
    }
}

struct BandOut {
    l1_band: Vec<u32>,
    macros: Vec<Arc<MacroBlock>>,
}

impl Pages {
    fn new_empty([nx, ny, nz]: [usize; 3]) -> Self {
        let wx = nx.div_ceil(64);
        let my = ny.div_ceil(MACRO_Y);
        let mz = nz.div_ceil(MACRO_Z);
        let l1_len = wx * my * mz;
        let l1_pages = l1_len.div_ceil(L1_PAGE);
        let zero_page: Arc<L1Chunk> = Arc::new([TAG_EMPTY; L1_PAGE]);
        let l1 = (0..l1_pages).map(|_| Arc::clone(&zero_page)).collect();
        Self {
            nx,
            wx,
            ny,
            nz,
            my,
            mz,
            tail: tail_mask(nx),
            l1_len,
            l1,
            macros: Vec::new(),
            macros_len: 0,
            free_macros: Vec::new(),
            export: OnceLock::new(),
        }
    }

    fn from_flat_parts(
        [nx, ny, nz]: [usize; 3],
        flat_l1: &[u32],
        blocks: Vec<Arc<MacroBlock>>,
    ) -> Self {
        let wx = nx.div_ceil(64);
        let my = ny.div_ceil(MACRO_Y);
        let mz = nz.div_ceil(MACRO_Z);
        let l1_len = wx * my * mz;
        assert_eq!(flat_l1.len(), l1_len);
        let l1_pages = l1_len.div_ceil(L1_PAGE);
        let zero_page: Arc<L1Chunk> = Arc::new([TAG_EMPTY; L1_PAGE]);
        let full_page: Arc<L1Chunk> = Arc::new([TAG_FULL; L1_PAGE]);
        let mut l1 = Vec::with_capacity(l1_pages);
        for chunk in flat_l1.chunks(L1_PAGE) {
            if chunk.iter().all(|&t| t == TAG_EMPTY) {
                l1.push(Arc::clone(&zero_page));
            } else if chunk.len() == L1_PAGE && chunk.iter().all(|&t| t == TAG_FULL) {
                l1.push(Arc::clone(&full_page));
            } else {
                let mut page = [TAG_EMPTY; L1_PAGE];
                page[..chunk.len()].copy_from_slice(chunk);
                l1.push(Arc::new(page));
            }
        }
        let macros_len = blocks.len();
        let slab_count = macros_len.div_ceil(MACRO_PAGE);
        let mut macros = Vec::with_capacity(slab_count);
        let mut iter = blocks.into_iter();
        for _ in 0..slab_count {
            let slab: MacroSlab = std::array::from_fn(|_| iter.next());
            macros.push(Arc::new(slab));
        }
        Self {
            nx,
            wx,
            ny,
            nz,
            my,
            mz,
            tail: tail_mask(nx),
            l1_len,
            l1,
            macros,
            macros_len,
            free_macros: Vec::new(),
            export: OnceLock::new(),
        }
    }

    fn pack_macro_from_scratch(
        scratch: &[[u64; MACRO_Z]],
        y_base: usize,
        y_len: usize,
        z_len: usize,
        full_word: u64,
        full_tag: u32,
    ) -> Result<u32, Arc<MacroBlock>> {
        let mut or_all = 0u64;
        let mut and_all = u64::MAX;
        for row in &scratch[y_base..y_base + y_len] {
            for &w in &row[..z_len] {
                or_all |= w;
                and_all &= w;
            }
        }
        if or_all == 0 {
            return Ok(TAG_EMPTY);
        }
        if or_all == full_word && and_all == full_word {
            return Ok(full_tag);
        }

        let sy_len = y_len.div_ceil(SUB_Y);
        let sz_len = z_len.div_ceil(SUB_Z);
        let mut tags = [TAG_EMPTY as u8; SUB_SLOTS];
        let mut tiles: Vec<Arc<SubTile>> = Vec::new();
        let full_tag_u8 = full_tag as u8;

        for sy in 0..sy_len {
            let ly0 = sy * SUB_Y;
            let sub_yl = (y_len - ly0).min(SUB_Y);
            for sz in 0..sz_len {
                let lz0 = sz * SUB_Z;
                let sub_zl = (z_len - lz0).min(SUB_Z);
                let mut sub_or = 0u64;
                let mut sub_and = u64::MAX;
                for ly in 0..sub_yl {
                    for &w in &scratch[y_base + ly0 + ly][lz0..lz0 + sub_zl] {
                        sub_or |= w;
                        sub_and &= w;
                    }
                }
                let sub_idx = (sy << 2) | sz;
                if sub_or == 0 {
                    tags[sub_idx] = TAG_EMPTY as u8;
                } else if sub_or == full_word && sub_and == full_word {
                    tags[sub_idx] = full_tag_u8;
                } else {
                    let mut tile = [[0u64; SUB_Z]; SUB_Y];
                    for (ly, dst_row) in tile.iter_mut().take(sub_yl).enumerate() {
                        dst_row[..sub_zl]
                            .copy_from_slice(&scratch[y_base + ly0 + ly][lz0..lz0 + sub_zl]);
                    }
                    let id = tiles.len();
                    let arc = match tiles.iter().find(|t| ***t == tile) {
                        Some(existing) => Arc::clone(existing),
                        None => Arc::new(tile),
                    };
                    tiles.push(arc);
                    tags[sub_idx] = (id as u8) + COMMON_U8;
                }
            }
        }
        tiles.shrink_to_fit();
        Err(Arc::new(MacroBlock { tags, tiles }))
    }

    /// Build paged occupancy and exact per-column ceilings directly from `g`
    /// in parallel across `Z` macro-bands without ever allocating a flat
    /// `Vec<u64>` volume.
    pub(super) fn build_with_ceiling(
        [nx, ny, nz]: [u32; 3],
        g: &(dyn Generator + Send + Sync),
        threads: usize,
        floor: Option<FloorPass<'_>>,
    ) -> (Self, Vec<u16>) {
        let [nxu, nyu, nzu] = [nx as usize, ny as usize, nz as usize];
        let mut ceiling = vec![0u16; nxu * nzu];
        if nxu == 0 || nyu == 0 || nzu == 0 {
            return (Self::new_empty([nxu, nyu, nzu]), ceiling);
        }
        let wx = nxu.div_ceil(64);
        let my = nyu.div_ceil(MACRO_Y);
        let mz = nzu.div_ceil(MACRO_Z);
        let tail = tail_mask(nxu);

        let threads = threads.clamp(1, mz);
        let mzw = mz.div_ceil(threads);
        let bands = mz.div_ceil(mzw);
        let ceil_slices: Vec<&mut [u16]> = ceiling.chunks_mut(mzw * MACRO_Z * nxu).collect();

        let build_band = |b: usize, ceil_band: &mut [u16]| -> BandOut {
            let mz0 = b * mzw;
            let mz1 = ((b + 1) * mzw).min(mz);
            let band_z0 = mz0 * MACRO_Z;
            let band_mz = mz1 - mz0;
            let mut l1_band = vec![TAG_EMPTY; band_mz * my * wx];
            let mut macros: Vec<Arc<MacroBlock>> = Vec::new();
            let mut scratch = vec![[0u64; MACRO_Z]; nyu];
            let mut col = vec![AIR; nyu];
            let mut cert0 = vec![None; my];
            let mut cert1 = vec![None; my];

            for mz_idx in mz0..mz1 {
                let z0 = mz_idx * MACRO_Z;
                let z1 = (z0 + MACRO_Z).min(nzu);
                let z_len = z1 - z0;
                let local_mz = mz_idx - mz0;

                for xw in 0..wx {
                    let x0 = xw * 64;
                    let x1 = (x0 + 64).min(nxu);
                    let x_len = x1 - x0;
                    let full_word = if xw + 1 == wx { tail } else { u64::MAX };
                    let full_tag = if full_word == u64::MAX {
                        TAG_FULL
                    } else {
                        TAG_TAIL
                    };

                    let w0 = x_len.min(CS);
                    let has_h1 = x_len > CS;
                    let w1 = x_len.saturating_sub(CS);

                    for my_idx in 0..my {
                        let y0 = (my_idx * MACRO_Y) as u32;
                        let y1 = ((my_idx + 1) * MACRO_Y).min(nyu) as u32;
                        cert0[my_idx] = certify_half(
                            g,
                            [x0 as u32, y0, z0 as u32],
                            [(x0 + w0) as u32, y1, z1 as u32],
                        );
                        cert1[my_idx] = if has_h1 {
                            certify_half(
                                g,
                                [(x0 + CS) as u32, y0, z0 as u32],
                                [x1 as u32, y1, z1 as u32],
                            )
                        } else {
                            cert0[my_idx]
                        };
                    }

                    let prefix_solid = |certs: &[Option<bool>]| -> usize {
                        certs.iter().take_while(|&&c| c == Some(true)).count()
                    };
                    let suffix_air_start = |certs: &[Option<bool>]| -> usize {
                        let trailing = certs
                            .iter()
                            .rev()
                            .take_while(|&&c| c == Some(false))
                            .count();
                        my - trailing
                    };

                    let lo0 = prefix_solid(&cert0);
                    let hi0 = suffix_air_start(&cert0);
                    let (lo1, hi1) = if has_h1 {
                        (prefix_solid(&cert1), suffix_air_start(&cert1))
                    } else {
                        (lo0, hi0)
                    };

                    let common_lo = lo0.min(lo1);
                    let common_hi = hi0.max(hi1);

                    // Below `common_lo`, both halves are certified solid.
                    for my_idx in 0..common_lo {
                        l1_band[(local_mz * my + my_idx) * wx + xw] = full_tag;
                    }
                    // Above `common_hi`, both halves are certified air (`TAG_EMPTY` already).

                    if common_lo == common_hi {
                        let top = (common_lo * MACRO_Y).min(nyu) as u16;
                        if top != 0 {
                            for z in z0..z1 {
                                let row = (z - band_z0) * nxu;
                                ceil_band[row + x0..row + x1].fill(top);
                            }
                        }
                        continue;
                    }

                    let sy0 = common_lo * MACRO_Y;
                    let sy1 = (common_hi * MACRO_Y).min(nyu);
                    for row in &mut scratch[sy0..sy1] {
                        row[..z_len].fill(0);
                    }

                    let mut spans = [FloorSpan::EMPTY; 8 * (MACRO_Z / 8)];
                    let mut highest_top = sy0;
                    // Fill each 32-voxel X half across `[common_lo .. common_hi)`.
                    let halves: [(usize, usize, usize, usize, usize); 2] = [
                        (x0, w0, 0, lo0, hi0),
                        (x0 + CS, w1, 32, lo1, hi1),
                    ];
                    for &(hx0, hw, hshift, hlo, hhi) in halves.iter().take(1 + usize::from(has_h1))
                    {
                        let hmask = ((1u64 << hw) - 1) << hshift;
                        let cert_solid_end = (hlo * MACRO_Y).min(sy1);
                        highest_top = highest_top.max(cert_solid_end);
                        for row in &mut scratch[sy0..cert_solid_end] {
                            for w in &mut row[..z_len] {
                                *w |= hmask;
                            }
                        }
                        if hlo == hhi {
                            let top = (hlo * MACRO_Y).min(nyu) as u16;
                            if top != 0 {
                                for z in z0..z1 {
                                    let row = (z - band_z0) * nxu;
                                    ceil_band[row + hx0..row + hx0 + hw].fill(top);
                                }
                            }
                        } else {
                            let hy0 = hlo * MACRO_Y;
                            let hy1 = (hhi * MACRO_Y).min(nyu);
                            let hlen = hy1 - hy0;
                            for lz in 0..z_len {
                                let z = z0 + lz;
                                let ceil_row = (z - band_z0) * nxu;
                                for lx in 0..hw {
                                    let x = hx0 + lx;
                                    let bit = 1u64 << (hshift + lx);
                                    let n = g.column_prefix(
                                        x as u32, z as u32, hy0 as u32, &mut col[..hlen],
                                    );
                                    let written = &col[..hlen][..n];
                                    let mut highest: Option<usize> = None;
                                    for (dy, &m) in written.iter().enumerate() {
                                        if m != AIR {
                                            scratch[hy0 + dy][lz] |= bit;
                                            highest = Some(dy);
                                        }
                                    }
                                    let used = highest.map_or(0, |dy| dy + 1);
                                    let top = hy0 + used;
                                    highest_top = highest_top.max(top);
                                    ceil_band[ceil_row + x] = top as u16;
                                    if let Some((key, _)) = floor {
                                        let tile = lz / 8 * 8 + (hshift + lx) / 8;
                                        spans[tile].record(hy0, &written[..used], key);
                                    }
                                }
                            }
                        }
                    }

                    if let Some(pass) = floor {
                        publish_floors(pass, &spans, [x0, z0], [x_len, z_len], nxu.div_ceil(8));
                    }

                    // Slots start empty. Do not pack known air again.
                    let mut prev_mixed: Option<(usize, Arc<MacroBlock>)> = None;
                    for my_idx in common_lo..highest_top.div_ceil(MACRO_Y) {
                        let y_base = my_idx * MACRO_Y;
                        let y_len = (nyu - y_base).min(MACRO_Y);
                        let slot = (local_mz * my + my_idx) * wx + xw;
                        if y_len == MACRO_Y {
                            if let Some((prev_y, ref prev_block)) = prev_mixed {
                                let same = (0..MACRO_Y).all(|ly| {
                                    scratch[y_base + ly][..z_len] == scratch[prev_y + ly][..z_len]
                                });
                                if same {
                                    let id = macros.len() as u32;
                                    macros.push(Arc::clone(prev_block));
                                    l1_band[slot] = id + COMMON;
                                    continue;
                                }
                            }
                        }
                        match Self::pack_macro_from_scratch(
                            &scratch, y_base, y_len, z_len, full_word, full_tag,
                        ) {
                            Ok(u_tag) => l1_band[slot] = u_tag,
                            Err(block) => {
                                if y_len == MACRO_Y {
                                    prev_mixed = Some((y_base, Arc::clone(&block)));
                                }
                                let id = macros.len() as u32;
                                macros.push(block);
                                l1_band[slot] = id + COMMON;
                            }
                        }
                    }
                }
            }
            BandOut { l1_band, macros }
        };

        let outs: Vec<BandOut> = if bands == 1 {
            let mut slices = ceil_slices;
            vec![build_band(0, slices.pop().unwrap_or(&mut []))]
        } else {
            std::thread::scope(|sc| {
                let handles: Vec<_> = ceil_slices
                    .into_iter()
                    .enumerate()
                    .map(|(b, slice)| sc.spawn(move || build_band(b, slice)))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("paged occupancy builder worker"))
                    .collect()
            })
        };

        let total_macros: usize = outs.iter().map(|o| o.macros.len()).sum();
        assert!(
            total_macros <= (u32::MAX - COMMON) as usize,
            "mixed macro-block count exceeds u32 tag space"
        );
        let mut flat_l1 = Vec::with_capacity(wx * my * mz);
        let mut all_macros = Vec::with_capacity(total_macros);
        for out in outs {
            let offset = all_macros.len() as u32;
            for mut tag in out.l1_band {
                if tag >= COMMON {
                    tag += offset;
                }
                flat_l1.push(tag);
            }
            all_macros.extend(out.macros);
        }
        (
            Self::from_flat_parts([nxu, nyu, nzu], &flat_l1, all_macros),
            ceiling,
        )
    }

    fn pack([nx, ny, nz]: [u32; 3], src: &[u64]) -> Option<Self> {
        let [nxu, nyu, nzu] = [nx, ny, nz].map(|v| v as usize);
        let wx = nxu.div_ceil(64);
        assert_eq!(src.len(), wx * nyu * nzu);
        if nxu == 0 || nyu == 0 || nzu == 0 {
            return None;
        }
        let max_bytes = std::mem::size_of_val(src);
        let my = nyu.div_ceil(MACRO_Y);
        let mz = nzu.div_ceil(MACRO_Z);
        let l1_len = wx * my * mz;
        let l1_pages = l1_len.div_ceil(L1_PAGE);
        let min_l1_bytes = size_of::<Pages>() + l1_pages * size_of::<Arc<L1Chunk>>() + size_of::<L1Chunk>();
        if min_l1_bytes >= max_bytes {
            return None;
        }

        let tail = tail_mask(nxu);
        let mut flat_l1 = vec![TAG_EMPTY; l1_len];
        let mut blocks: Vec<Arc<MacroBlock>> = Vec::new();
        let mut scratch = [[0u64; MACRO_Z]; MACRO_Y];

        for mz_idx in 0..mz {
            let z0 = mz_idx * MACRO_Z;
            let z_len = (nzu - z0).min(MACRO_Z);
            for my_idx in 0..my {
                let y0 = my_idx * MACRO_Y;
                let y_len = (nyu - y0).min(MACRO_Y);
                for xw in 0..wx {
                    let full_word = if xw + 1 == wx { tail } else { u64::MAX };
                    let full_tag = if full_word == u64::MAX {
                        TAG_FULL
                    } else {
                        TAG_TAIL
                    };
                    for ly in 0..y_len {
                        let base = ((y0 + ly) * nzu + z0) * wx + xw;
                        for lz in 0..z_len {
                            scratch[ly][lz] = src[base + lz * wx] & full_word;
                        }
                    }
                    let slot = (mz_idx * my + my_idx) * wx + xw;
                    match Self::pack_macro_from_scratch(
                        &scratch, 0, y_len, z_len, full_word, full_tag,
                    ) {
                        Ok(u_tag) => flat_l1[slot] = u_tag,
                        Err(block) => {
                            if blocks.len() >= (u32::MAX - COMMON) as usize {
                                return None;
                            }
                            let id = blocks.len() as u32;
                            blocks.push(block);
                            flat_l1[slot] = id + COMMON;
                        }
                    }
                }
            }
        }

        let pages = Self::from_flat_parts([nxu, nyu, nzu], &flat_l1, blocks);
        (pages.bytes() < max_bytes).then_some(pages)
    }

    #[inline]
    fn common_word(&self, tag: u32) -> u64 {
        match tag {
            TAG_EMPTY => 0,
            TAG_FULL => u64::MAX,
            _ => self.tail,
        }
    }

    #[inline]
    fn l1_index(&self, xw: usize, my_idx: usize, mz_idx: usize) -> usize {
        (mz_idx * self.my + my_idx) * self.wx + xw
    }

    #[inline]
    fn l1_at(&self, xw: usize, my_idx: usize, mz_idx: usize) -> u32 {
        let idx = self.l1_index(xw, my_idx, mz_idx);
        self.l1[idx / L1_PAGE][idx % L1_PAGE]
    }

    #[inline]
    fn set_l1(&mut self, idx: usize, tag: u32) {
        Arc::make_mut(&mut self.l1[idx / L1_PAGE])[idx % L1_PAGE] = tag;
    }

    #[inline]
    fn macro_block(&self, l1_tag: u32) -> &MacroBlock {
        let mid = (l1_tag - COMMON) as usize;
        self.macros[mid / MACRO_PAGE][mid % MACRO_PAGE]
            .as_ref()
            .expect("live macro block")
    }

    #[inline]
    fn macro_block_mut(&mut self, mid: usize) -> &mut MacroBlock {
        let slot = &mut Arc::make_mut(&mut self.macros[mid / MACRO_PAGE])[mid % MACRO_PAGE];
        Arc::make_mut(slot.as_mut().expect("live macro block"))
    }

    fn alloc_macro(&mut self, block: MacroBlock) -> u32 {
        if let Some(id) = self.free_macros.pop() {
            let mid = id as usize;
            Arc::make_mut(&mut self.macros[mid / MACRO_PAGE])[mid % MACRO_PAGE] =
                Some(Arc::new(block));
            return id;
        }
        assert!(
            self.macros_len < (u32::MAX - COMMON) as usize,
            "mixed macro-block count exceeds u32 tag space"
        );
        let mid = self.macros_len;
        self.macros_len += 1;
        if mid / MACRO_PAGE == self.macros.len() {
            self.macros.push(empty_macro_slab());
        }
        Arc::make_mut(&mut self.macros[mid / MACRO_PAGE])[mid % MACRO_PAGE] = Some(Arc::new(block));
        mid as u32
    }

    fn free_macro(&mut self, mid: usize) {
        Arc::make_mut(&mut self.macros[mid / MACRO_PAGE])[mid % MACRO_PAGE] = None;
        self.free_macros.push(mid as u32);
    }

    #[inline]
    fn word(&self, xw: usize, y: usize, z: usize) -> u64 {
        let l1_tag = self.l1_at(xw, y >> 5, z >> 5);
        if l1_tag < COMMON {
            return self.common_word(l1_tag);
        }
        let block = self.macro_block(l1_tag);
        let sub = (((y & 31) >> 2) << 2) | ((z & 31) >> 3);
        let stag = block.tags[sub];
        if stag < COMMON_U8 {
            return self.common_word(u32::from(stag));
        }
        block.tiles[(stag - COMMON_U8) as usize][y & 3][z & 7]
    }

    #[inline]
    fn modify_word(&mut self, xw: usize, y: usize, z: usize, f: impl FnOnce(u64) -> u64) -> bool {
        let my_idx = y >> 5;
        let mz_idx = z >> 5;
        let idx = self.l1_index(xw, my_idx, mz_idx);
        let l1_tag = self.l1[idx / L1_PAGE][idx % L1_PAGE];
        let old = if l1_tag < COMMON {
            self.common_word(l1_tag)
        } else {
            let block = self.macro_block(l1_tag);
            let sub = (((y & 31) >> 2) << 2) | ((z & 31) >> 3);
            let stag = block.tags[sub];
            if stag < COMMON_U8 {
                self.common_word(u32::from(stag))
            } else {
                block.tiles[(stag - COMMON_U8) as usize][y & 3][z & 7]
            }
        };
        let raw_next = f(old);
        let next = if xw + 1 == self.wx {
            raw_next & self.tail
        } else {
            raw_next
        };
        if next == old {
            return false;
        }

        let full_word = if xw + 1 == self.wx {
            self.tail
        } else {
            u64::MAX
        };
        let full_tag = if full_word == u64::MAX {
            TAG_FULL as u8
        } else {
            TAG_TAIL as u8
        };

        let macro_y_len = (self.ny - my_idx * MACRO_Y).min(MACRO_Y);
        let macro_z_len = (self.nz - mz_idx * MACRO_Z).min(MACRO_Z);
        let macro_sy_len = macro_y_len.div_ceil(SUB_Y);
        let macro_sz_len = macro_z_len.div_ceil(SUB_Z);

        let sy = (y & 31) >> 2;
        let sz = (z & 31) >> 3;
        let sub = (sy << 2) | sz;
        let sub_y_len = (macro_y_len - sy * SUB_Y).min(SUB_Y);
        let sub_z_len = (macro_z_len - sz * SUB_Z).min(SUB_Z);
        let ly = y & 3;
        let lz = z & 7;

        if l1_tag < COMMON {
            let mut tile = [[0u64; SUB_Z]; SUB_Y];
            if old != 0 {
                for row in tile.iter_mut().take(sub_y_len) {
                    row[..sub_z_len].fill(old);
                }
            }
            tile[ly][lz] = next;

            let mut tags = [l1_tag as u8; SUB_SLOTS];
            let mut tiles = Vec::new();
            if let Some(u_stag) =
                classify_subtile(&tile, sub_y_len, sub_z_len, full_word, full_tag)
            {
                tags[sub] = u_stag;
                if let Some(u_mtag) = classify_macro(&tags, macro_sy_len, macro_sz_len) {
                    self.set_l1(idx, u32::from(u_mtag));
                    return true;
                }
            } else {
                tiles.push(Arc::new(tile));
                tags[sub] = COMMON_U8;
            }
            let mid = self.alloc_macro(MacroBlock { tags, tiles });
            self.set_l1(idx, mid + COMMON);
            return true;
        }

        let mid = (l1_tag - COMMON) as usize;
        let block = self.macro_block_mut(mid);
        let stag = block.tags[sub];
        if stag < COMMON_U8 {
            let mut tile = [[0u64; SUB_Z]; SUB_Y];
            if old != 0 {
                for row in tile.iter_mut().take(sub_y_len) {
                    row[..sub_z_len].fill(old);
                }
            }
            tile[ly][lz] = next;
            if let Some(u_stag) =
                classify_subtile(&tile, sub_y_len, sub_z_len, full_word, full_tag)
            {
                block.tags[sub] = u_stag;
            } else {
                let t_idx = block.tiles.len();
                block.tiles.push(Arc::new(tile));
                block.tags[sub] = (t_idx as u8) + COMMON_U8;
            }
        } else {
            let t_idx = (stag - COMMON_U8) as usize;
            Arc::make_mut(&mut block.tiles[t_idx])[ly][lz] = next;
            if next == 0 || next == full_word {
                if let Some(u_stag) = classify_subtile(
                    &block.tiles[t_idx],
                    sub_y_len,
                    sub_z_len,
                    full_word,
                    full_tag,
                ) {
                    block.tiles.swap_remove(t_idx);
                    if t_idx < block.tiles.len() {
                        let moved_old = (block.tiles.len() as u8) + COMMON_U8;
                        let moved_new = (t_idx as u8) + COMMON_U8;
                        for t in &mut block.tags {
                            if *t == moved_old {
                                *t = moved_new;
                                break;
                            }
                        }
                    } else if block.tiles.is_empty() {
                        block.tiles = Vec::new();
                    }
                    block.tags[sub] = u_stag;
                }
            }
        }

        let recompact_to = if block.tiles.is_empty() {
            classify_macro(&block.tags, macro_sy_len, macro_sz_len)
        } else {
            None
        };
        if let Some(u_mtag) = recompact_to {
            self.free_macro(mid);
            self.set_l1(idx, u32::from(u_mtag));
        }
        true
    }

    fn any_solid_box(&self, lo: [u32; 3], hi: [u32; 3]) -> bool {
        let first_xw = (lo[0] >> 6) as usize;
        let last_xw = (hi[0] >> 6) as usize;
        let low_mask = u64::MAX << (lo[0] & 63);
        let high_mask = u64::MAX >> (63 - (hi[0] & 63));
        let my0 = (lo[1] as usize) >> 5;
        let my1 = (hi[1] as usize) >> 5;
        let mz0 = (lo[2] as usize) >> 5;
        let mz1 = (hi[2] as usize) >> 5;

        for mz_idx in mz0..=mz1 {
            let z0 = (lo[2] as usize).max(mz_idx * MACRO_Z);
            let z1 = (hi[2] as usize).min(mz_idx * MACRO_Z + MACRO_Z - 1);
            let sz0 = (z0 & 31) >> 3;
            let sz1 = (z1 & 31) >> 3;

            for my_idx in my0..=my1 {
                let y0 = (lo[1] as usize).max(my_idx * MACRO_Y);
                let y1 = (hi[1] as usize).min(my_idx * MACRO_Y + MACRO_Y - 1);
                let sy0 = (y0 & 31) >> 2;
                let sy1 = (y1 & 31) >> 2;

                for xw in first_xw..=last_xw {
                    let x_mask = if first_xw == last_xw {
                        low_mask & high_mask
                    } else if xw == first_xw {
                        low_mask
                    } else if xw == last_xw {
                        high_mask
                    } else {
                        u64::MAX
                    };

                    let l1_tag = self.l1_at(xw, my_idx, mz_idx);
                    if l1_tag == TAG_EMPTY {
                        continue;
                    }
                    if l1_tag < COMMON {
                        // `hi[0] < self.nx`, so `x_mask` has at least one in-bounds bit
                        // that is set in both `u64::MAX` and `self.tail`.
                        return true;
                    }

                    let block = self.macro_block(l1_tag);
                    for sy in sy0..=sy1 {
                        let sub_y_base = my_idx * MACRO_Y + sy * SUB_Y;
                        let ly0 = y0.saturating_sub(sub_y_base);
                        let ly1 = (y1 - sub_y_base).min(SUB_Y - 1);
                        for sz in sz0..=sz1 {
                            let stag = block.tags[(sy << 2) | sz];
                            if stag == TAG_EMPTY as u8 {
                                continue;
                            }
                            if stag < COMMON_U8 {
                                return true;
                            }
                            let sub_z_base = mz_idx * MACRO_Z + sz * SUB_Z;
                            let lz0 = z0.saturating_sub(sub_z_base);
                            let lz1 = (z1 - sub_z_base).min(SUB_Z - 1);
                            let tile = &block.tiles[(stag - COMMON_U8) as usize];
                            for row in &tile[ly0..=ly1] {
                                for &w in &row[lz0..=lz1] {
                                    if w & x_mask != 0 {
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        false
    }

    fn column_top_below(&self, x: u32, z: u32, y_exclusive: u32) -> u32 {
        let limit = y_exclusive.min(self.ny as u32);
        if limit == 0 || x as usize >= self.nx || z as usize >= self.nz {
            return 0;
        }
        let xw = (x >> 6) as usize;
        let bit = 1u64 << (x & 63);
        let zu = z as usize;
        let mz_idx = zu >> 5;
        let sz = (zu & 31) >> 3;
        let lz = zu & 7;
        let mut y = (limit - 1) as usize;

        loop {
            let my_idx = y >> 5;
            let l1_tag = self.l1_at(xw, my_idx, mz_idx);
            if l1_tag == TAG_EMPTY {
                if my_idx == 0 {
                    return 0;
                }
                y = my_idx * MACRO_Y - 1;
                continue;
            }
            if l1_tag < COMMON {
                return (y + 1) as u32;
            }
            let block = self.macro_block(l1_tag);
            let mut sy = (y & 31) >> 2;
            let mut top_ly = y & 3;
            loop {
                let stag = block.tags[(sy << 2) | sz];
                if stag == TAG_FULL as u8 || stag == TAG_TAIL as u8 {
                    return (my_idx * MACRO_Y + sy * SUB_Y + top_ly + 1) as u32;
                }
                if stag >= COMMON_U8 {
                    let tile = &block.tiles[(stag - COMMON_U8) as usize];
                    for ly in (0..=top_ly).rev() {
                        if tile[ly][lz] & bit != 0 {
                            return (my_idx * MACRO_Y + sy * SUB_Y + ly + 1) as u32;
                        }
                    }
                }
                if sy == 0 {
                    break;
                }
                sy -= 1;
                top_ly = SUB_Y - 1;
            }
            if my_idx == 0 {
                return 0;
            }
            y = my_idx * MACRO_Y - 1;
        }
    }

    fn fill_chunk_cols(&self, [cx, cy, cz]: [u32; 3], cols: &mut [u32]) {
        assert_eq!(cols.len(), CS * CS);
        let cs = CS as u32;
        let (ox, oy, oz) = (cx * cs, cy * cs, cz * cs);
        let width = (self.nx as u32).saturating_sub(ox).min(cs);
        if width == 0 || oy as usize >= self.ny || oz as usize >= self.nz {
            return;
        }
        let mask = u32::MAX >> (32 - width);
        let y_end = self.ny.saturating_sub(oy as usize).min(CS);
        let z_end = self.nz.saturating_sub(oz as usize).min(CS);
        let xw = (ox >> 6) as usize;
        let shift = ox & 63;
        let my_idx = cy as usize;
        let mz_idx = cz as usize;

        let l1_tag = self.l1_at(xw, my_idx, mz_idx);
        if l1_tag == TAG_EMPTY {
            return;
        }
        if l1_tag < COMMON {
            let col_val = ((self.common_word(l1_tag) >> shift) as u32) & mask;
            if col_val != 0 {
                for z in 0..z_end {
                    cols[z * CS..z * CS + y_end].fill(col_val);
                }
            }
            return;
        }

        let block = self.macro_block(l1_tag);
        let sy_end = y_end.div_ceil(SUB_Y);
        let sz_end = z_end.div_ceil(SUB_Z);
        for sy in 0..sy_end {
            let y0 = sy * SUB_Y;
            let yl = (y_end - y0).min(SUB_Y);
            for sz in 0..sz_end {
                let z0 = sz * SUB_Z;
                let zl = (z_end - z0).min(SUB_Z);
                let stag = block.tags[(sy << 2) | sz];
                if stag == TAG_EMPTY as u8 {
                    continue;
                }
                if stag < COMMON_U8 {
                    let col_val = ((self.common_word(u32::from(stag)) >> shift) as u32) & mask;
                    if col_val != 0 {
                        for lz in 0..zl {
                            let base = (z0 + lz) * CS + y0;
                            cols[base..base + yl].fill(col_val);
                        }
                    }
                } else {
                    let tile = &block.tiles[(stag - COMMON_U8) as usize];
                    for ly in 0..yl {
                        for lz in 0..zl {
                            cols[(z0 + lz) * CS + y0 + ly] =
                                ((tile[ly][lz] >> shift) as u32) & mask;
                        }
                    }
                }
            }
        }
    }

    #[inline]
    fn split(&self, i: usize) -> [usize; 3] {
        let row = i / self.wx;
        assert!(row / self.nz < self.ny);
        [i % self.wx, row / self.nz, row % self.nz]
    }

    #[inline]
    fn at_ref(&self, xw: usize, y: usize, z: usize) -> &u64 {
        static ZERO: u64 = 0;
        static FULL: u64 = u64::MAX;
        let l1_tag = self.l1_at(xw, y >> 5, z >> 5);
        if l1_tag < COMMON {
            return match l1_tag {
                TAG_EMPTY => &ZERO,
                TAG_FULL => &FULL,
                _ => &self.tail,
            };
        }
        let block = self.macro_block(l1_tag);
        let sub = (((y & 31) >> 2) << 2) | ((z & 31) >> 3);
        let stag = block.tags[sub];
        if stag < COMMON_U8 {
            return match u32::from(stag) {
                TAG_EMPTY => &ZERO,
                TAG_FULL => &FULL,
                _ => &self.tail,
            };
        }
        &block.tiles[(stag - COMMON_U8) as usize][y & 3][z & 7]
    }

    fn expand(&self) -> Vec<u64> {
        let mut dst = vec![0u64; self.wx * self.ny * self.nz];
        for y in 0..self.ny {
            for z in 0..self.nz {
                let row = (y * self.nz + z) * self.wx;
                for xw in 0..self.wx {
                    dst[row + xw] = self.word(xw, y, z);
                }
            }
        }
        dst
    }

    fn bytes(&self) -> usize {
        // Count distinct resident `Arc` L1 pages, MacroBlocks, and SubTiles
        // via deterministic sorted pointer dedup (no HashSet).
        let mut l1_ptrs: Vec<usize> = self.l1.iter().map(|p| Arc::as_ptr(p) as usize).collect();
        l1_ptrs.sort_unstable();
        l1_ptrs.dedup();

        let mut unique_blocks: Vec<(usize, &MacroBlock)> = self
            .macros
            .iter()
            .flat_map(|slab| slab.iter().flatten())
            .map(|entry| (Arc::as_ptr(entry) as usize, entry.as_ref()))
            .collect();
        unique_blocks.sort_unstable_by_key(|&(ptr, _)| ptr);
        unique_blocks.dedup_by_key(|(ptr, _)| *ptr);

        let mut macro_vec_bytes = 0usize;
        let mut tile_ptrs: Vec<usize> = Vec::new();
        for &(_, block) in &unique_blocks {
            macro_vec_bytes +=
                size_of::<MacroBlock>() + block.tiles.capacity() * size_of::<Arc<SubTile>>();
            for tile in &block.tiles {
                tile_ptrs.push(Arc::as_ptr(tile) as usize);
            }
        }
        tile_ptrs.sort_unstable();
        tile_ptrs.dedup();
        let macro_bytes = macro_vec_bytes + tile_ptrs.len() * size_of::<SubTile>();

        size_of::<Pages>()
            + self.l1.capacity() * size_of::<Arc<L1Chunk>>()
            + l1_ptrs.len() * size_of::<L1Chunk>()
            + self.macros.capacity() * size_of::<Arc<MacroSlab>>()
            + self.macros.len() * size_of::<MacroSlab>()
            + macro_bytes
            + self.free_macros.capacity() * size_of::<u32>()
            + self
                .export
                .get()
                .map_or(0, |v| v.capacity() * size_of::<u64>())
    }

    #[cfg(test)]
    fn live_macro_blocks(&self) -> usize {
        self.macros
            .iter()
            .map(|slab| slab.iter().filter(|e| e.is_some()).count())
            .sum()
    }

    #[cfg(test)]
    fn live_subtiles(&self) -> usize {
        self.macros
            .iter()
            .flat_map(|slab| slab.iter().flatten())
            .map(|b| b.tiles.len())
            .sum()
    }

    fn private_bytes(&self) -> usize {
        let mut total = size_of::<Pages>()
            + self.l1.capacity() * size_of::<Arc<L1Chunk>>()
            + self.macros.capacity() * size_of::<Arc<MacroSlab>>()
            + self.free_macros.capacity() * size_of::<u32>()
            + self
                .export
                .get()
                .map_or(0, |v| v.capacity() * size_of::<u64>());
        for p in &self.l1 {
            if Arc::strong_count(p) == 1 {
                total += size_of::<L1Chunk>();
            }
        }
        for slab in &self.macros {
            if Arc::strong_count(slab) > 1 {
                continue;
            }
            total += size_of::<MacroSlab>();
            for block in slab.iter().flatten() {
                if Arc::strong_count(block) > 1 {
                    continue;
                }
                total +=
                    size_of::<MacroBlock>() + block.tiles.capacity() * size_of::<Arc<SubTile>>();
                for tile in &block.tiles {
                    if Arc::strong_count(tile) == 1 {
                        total += size_of::<SubTile>();
                    }
                }
            }
        }
        total
    }
}

impl Occupancy {
    #[inline]
    pub(super) fn should_page([nx, ny, nz]: [u32; 3]) -> bool {
        let words =
            u128::from(nx.div_ceil(64)) * u128::from(ny) * u128::from(nz);
        words * (size_of::<u64>() as u128) > u128::from(PAGED_THRESHOLD_BYTES)
    }

    pub(super) fn base_allocation_bytes([nx, ny, nz]: [u64; 3]) -> Option<u64> {
        const LANDSCAPE_RELIEF_MACROS: u64 = 1_280 / (MACRO_Y as u64);
        let wx = nx.div_ceil(64);
        let words = wx.checked_mul(ny)?.checked_mul(nz)?;
        let dense_bytes = words.checked_mul(size_of::<u64>() as u64)?;
        if dense_bytes <= PAGED_THRESHOLD_BYTES {
            return Some(dense_bytes);
        }
        let my = ny.div_ceil(MACRO_Y as u64);
        let mz = nz.div_ceil(MACRO_Z as u64);
        let l1_entries = wx.checked_mul(my)?.checked_mul(mz)?;
        let l1_pages = l1_entries.div_ceil(L1_PAGE as u64);
        let per_page = (size_of::<L1Chunk>() + size_of::<Arc<L1Chunk>>()) as u64;
        let l1_bytes = l1_pages
            .checked_mul(per_page)?
            .checked_add(size_of::<Pages>() as u64)?;
        // Conservative paged envelope: L1 directory + per-macro-block directory
        // headroom across the stock 1,280-voxel landscape band + a two-subtile
        // surface band, plus worst-case mixed `MacroBlock + 32 SubTile` bytes
        // for any vertical height above 1,280 voxels so tall forged snapshots
        // cannot bypass `SnapshotLimits`.
        let base_entries = wx
            .checked_mul(my.min(LANDSCAPE_RELIEF_MACROS))?
            .checked_mul(mz)?;
        let extra_entries = l1_entries - base_entries;
        let full_mixed_macro_bytes = (size_of::<MacroBlock>()
            + size_of::<Option<Arc<MacroBlock>>>()
            + SUB_SLOTS * (size_of::<SubTile>() + size_of::<Arc<SubTile>>()))
            as u64;
        let macro_headroom = base_entries
            .checked_mul(32)?
            .checked_add(extra_entries.checked_mul(full_mixed_macro_bytes)?)?;
        let surface_band = wx
            .checked_mul(nz.div_ceil(SUB_Z as u64))?
            .checked_mul((2 * size_of::<SubTile>()) as u64)?;
        l1_bytes
            .checked_add(macro_headroom)?
            .checked_add(surface_band)
    }

    pub(super) fn build_paged(
        size: [u32; 3],
        g: &(dyn Generator + Send + Sync),
        threads: usize,
        floor: Option<FloorPass<'_>>,
    ) -> (Self, Vec<u16>) {
        let (pages, ceiling) = Pages::build_with_ceiling(size, g, threads, floor);
        (Self::Paged(Box::new(pages)), ceiling)
    }

    pub(super) fn from_dense_or_paged(size: [u32; 3], bits: Vec<u64>) -> Self {
        if Self::should_page(size) {
            if let Some(p) = Pages::pack(size, &bits) {
                return Self::Paged(Box::new(p));
            }
        }
        Self::Dense(bits)
    }

    pub(super) fn copy_for_reader(&self, size: [u32; 3]) -> Self {
        match self {
            Self::Dense(src) => {
                if let Some(p) = Pages::pack(size, src) {
                    return Self::Paged(Box::new(p));
                }
                Self::Dense(src.clone())
            }
            Self::Paged(p) => Self::Paged(p.clone()),
        }
    }

    pub(super) fn compact(&mut self, size: [u32; 3]) {
        match self {
            Self::Dense(src) => {
                if let Some(p) = Pages::pack(size, src) {
                    *self = Self::Paged(Box::new(p));
                }
            }
            Self::Paged(p) => {
                let _ = p.export.take();
            }
        }
    }

    #[inline]
    pub(super) fn word(&self, xw: usize, y: usize, z: usize, wx: usize, nz: usize) -> u64 {
        match self {
            Self::Dense(v) => v[(y * nz + z) * wx + xw],
            Self::Paged(p) => p.word(xw, y, z),
        }
    }

    #[inline]
    pub(super) fn set_bit(
        &mut self,
        x: u32,
        y: u32,
        z: u32,
        solid: bool,
        wx: usize,
        nz: usize,
    ) -> bool {
        let xw = (x >> 6) as usize;
        let mask = 1u64 << (x & 63);
        let (yu, zu) = (y as usize, z as usize);
        match self {
            Self::Dense(v) => {
                let slot = &mut v[(yu * nz + zu) * wx + xw];
                let was = *slot & mask != 0;
                if was == solid {
                    return false;
                }
                if solid {
                    *slot |= mask;
                } else {
                    *slot &= !mask;
                }
                true
            }
            Self::Paged(p) => {
                let changed = p.modify_word(xw, yu, zu, |old| {
                    if solid {
                        old | mask
                    } else {
                        old & !mask
                    }
                });
                if changed {
                    let _ = p.export.take();
                }
                changed
            }
        }
    }

    #[inline]
    pub(super) fn update_word_masked(
        &mut self,
        xw: usize,
        y: usize,
        z: usize,
        mask: u64,
        bits: u64,
        wx: usize,
        nz: usize,
    ) -> bool {
        let insert = bits & mask;
        match self {
            Self::Dense(v) => {
                let slot = &mut v[(y * nz + z) * wx + xw];
                let next = (*slot & !mask) | insert;
                if *slot == next {
                    return false;
                }
                *slot = next;
                true
            }
            Self::Paged(p) => {
                let changed = p.modify_word(xw, y, z, |old| (old & !mask) | insert);
                if changed {
                    let _ = p.export.take();
                }
                changed
            }
        }
    }

    #[inline]
    pub(super) fn any_solid_box(&self, lo: [u32; 3], hi: [u32; 3], wx: usize, nz: usize) -> bool {
        match self {
            Self::Dense(v) => {
                let first = (lo[0] >> 6) as usize;
                let last = (hi[0] >> 6) as usize;
                let low_mask = u64::MAX << (lo[0] & 63);
                let high_mask = u64::MAX >> (63 - (hi[0] & 63));
                if first == last {
                    let mask = low_mask & high_mask;
                    for y in lo[1]..=hi[1] {
                        let mut row = (y as usize * nz + lo[2] as usize) * wx + first;
                        for _ in lo[2]..=hi[2] {
                            if v[row] & mask != 0 {
                                return true;
                            }
                            row += wx;
                        }
                    }
                } else {
                    for y in lo[1]..=hi[1] {
                        let mut row = (y as usize * nz + lo[2] as usize) * wx;
                        for _ in lo[2]..=hi[2] {
                            if v[row + first] & low_mask != 0
                                || (row + first + 1..row + last).any(|i| v[i] != 0)
                                || v[row + last] & high_mask != 0
                            {
                                return true;
                            }
                            row += wx;
                        }
                    }
                }
                false
            }
            Self::Paged(p) => p.any_solid_box(lo, hi),
        }
    }

    #[inline]
    pub(super) fn column_top_below(
        &self,
        x: u32,
        z: u32,
        y_exclusive: u32,
        wx: usize,
        nz: usize,
    ) -> u32 {
        match self {
            Self::Dense(v) => {
                let xw = (x >> 6) as usize;
                let mask = 1u64 << (x & 63);
                let base = z as usize * wx + xw;
                let stride = nz * wx;
                for y in (0..y_exclusive).rev() {
                    if v[y as usize * stride + base] & mask != 0 {
                        return y + 1;
                    }
                }
                0
            }
            Self::Paged(p) => p.column_top_below(x, z, y_exclusive),
        }
    }

    #[inline]
    pub(super) fn fill_chunk_cols(
        &self,
        [cx, cy, cz]: [u32; 3],
        [nx, ny, nz]: [u32; 3],
        wx: usize,
        cols: &mut [u32],
    ) {
        assert_eq!(cols.len(), CS * CS);
        cols.fill(0);
        match self {
            Self::Dense(v) => {
                let cs = CS as u32;
                let (ox, oy, oz) = (cx * cs, cy * cs, cz * cs);
                let width = nx.saturating_sub(ox).min(cs);
                if width == 0 {
                    return;
                }
                let mask = u32::MAX >> (32 - width);
                let z_end = nz.saturating_sub(oz).min(cs) as usize;
                let y_end = ny.saturating_sub(oy).min(cs) as usize;
                let xw = (ox >> 6) as usize;
                let shift = ox & 63;
                let nzu = nz as usize;
                for y in 0..y_end {
                    let row_y = (oy as usize + y) * nzu;
                    for z in 0..z_end {
                        let word = v[(row_y + oz as usize + z) * wx + xw];
                        cols[z * CS + y] = ((word >> shift) as u32) & mask;
                    }
                }
            }
            Self::Paged(p) => p.fill_chunk_cols([cx, cy, cz], cols),
        }
    }

    pub(super) fn as_slice(&self) -> &[u64] {
        match self {
            Self::Dense(v) => v,
            Self::Paged(p) => p.export.get_or_init(|| p.expand()),
        }
    }

    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Dense(v) => v.capacity() * size_of::<u64>(),
            Self::Paged(p) => p.bytes(),
        }
    }

    pub(super) fn private_bytes(&self) -> usize {
        match self {
            Self::Dense(v) => v.capacity() * size_of::<u64>(),
            Self::Paged(p) => p.private_bytes(),
        }
    }
}

impl Index<usize> for Occupancy {
    type Output = u64;
    #[inline]
    fn index(&self, i: usize) -> &u64 {
        match self {
            Self::Dense(v) => &v[i],
            Self::Paged(p) => {
                let [x, y, z] = p.split(i);
                p.at_ref(x, y, z)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{snapshot::Snapshot, Edit, Generator, Mat, World};
    use super::*;
    use crate::bodies::Bodies;
    use crate::collapse::CollapseLayer;
    use crate::los::line_of_sight;
    use fx::blob::{Blob, Scan};
    use fx::rng::Rng;

    struct Terrace(u32);
    impl Generator for Terrace {
        fn material(&self, x: u32, y: u32, z: u32) -> Mat {
            if y < self.0 + ((x ^ z) & 7) {
                2
            } else {
                0
            }
        }
    }

    fn force_paged_world(
        [nx, ny, nz]: [u32; 3],
        max_edits: usize,
        g: Box<dyn Generator + Send + Sync>,
        threads: usize,
    ) -> World {
        let gen: Arc<dyn Generator + Send + Sync> = Arc::from(g);
        let (bits, ceiling) = Occupancy::build_paged([nx, ny, nz], gen.as_ref(), threads, None);
        World::with_occupancy([nx, ny, nz], max_edits, gen, bits, ceiling, None)
    }

    fn assert_matches(world: &World, other: &World) {
        assert_eq!(world.ceiling, other.ceiling);
        for y in 0..=world.ny {
            for z in 0..=world.nz {
                for xw in 0..=world.bit_words_per_row() {
                    let word = world.occupancy_word(xw, y, z);
                    assert_eq!(word, other.occupancy_word(xw, y, z), "word {xw} {y} {z}");
                    if y < world.ny && z < world.nz && xw < world.wx {
                        let i = ((y * world.nz + z) * world.wx + xw) as usize;
                        assert_eq!(word, world.bits()[i]);
                        assert_eq!(word, other.bits[i]);
                    } else {
                        assert_eq!(word, 0);
                    }
                }
            }
        }
        let mut a = Blob::new();
        let mut b = Blob::new();
        world.save(&mut a);
        other.save(&mut b);
        assert!(a.v == b.v);
        assert!(matches!(&other.bits, Occupancy::Paged(p) if p.export.get().is_none()));
    }

    #[test]
    fn partial_tiles_shifted_reads_and_save_restore_are_layout_independent() {
        let make = || World::new(267, 130, 133, 128, Box::new(Terrace(52)));
        let mut author = make();
        let mut reader = author.pristine_reader(128).unwrap();
        assert_matches(&author, &reader);
        let before = reader.bit_bytes();
        assert!(before < author.bit_bytes());
        reader.reset_generator_regions(Box::new(Terrace(52)), &[([0, 0], [267, 133])]);
        assert_eq!(reader.bit_bytes(), before, "unchanged pages detached");
        assert_matches(&author, &reader);
        let marks = [
            [0, 0, 0],
            [63, 3, 121],
            [64, 129, 130],
            [254, 118, 0],
            [266, 8, 132],
            [266, 128, 132],
            [77, 54, 24],
        ];
        for [x, y, z] in marks {
            let edit = Edit::put(x, y, z, if author.solid(x, y, z) { 0 } else { 3 });
            author.queue_edit(edit);
            reader.queue_edit(edit);
        }
        while author.queued() > 0 {
            author.flush();
            reader.flush();
        }
        assert!(author.pristine_reader(128).is_none());
        assert_matches(&author, &reader);
        for [x, y, z] in marks {
            for dx in [0u32, 1, 6, 16, 63] {
                let left = x.saturating_sub(dx);
                for n in [0, 1, 4, 32, 63, 64, 80] {
                    assert_eq!(
                        author.solid_bits(left, y, z, n),
                        reader.solid_bits(left, y, z, n)
                    );
                }
                let lo = [left.min(6), y, z];
                let hi = [x.max(195), y, z];
                assert_eq!(author.any_solid_box(lo, hi), reader.any_solid_box(lo, hi));
            }
        }
        let mut b = Blob::new();
        reader.save(&mut b);
        let mut restored = make().pristine_reader(128).unwrap();
        assert!(restored.load(&mut Scan::new(&b.v)));
        assert_matches(&author, &restored);
        author.restore_pristine();
        reader.restore_pristine();
        restored.restore_pristine();
        assert_matches(&author, &reader);
        assert_matches(&author, &restored);
        let area = [([0, 0], [267, 133])];
        for w in [&mut author, &mut reader] {
            w.reset_generator_regions(Box::new(Terrace(64)), &area);
        }
        assert_matches(&author, &reader);
    }

    #[test]
    fn mixed_volume_and_tiny_grids_keep_dense_storage() {
        let size = [256, 128, 128];
        let mut bits = Occupancy::Dense((0..4 * 128 * 128).collect());
        let old = bits.as_slice().as_ptr();
        bits.compact(size);
        assert!(matches!(bits, Occupancy::Dense(_)));
        assert_eq!(bits.as_slice().as_ptr(), old);
        assert!(Pages::pack([8, 1, 1], &[0]).is_none());
    }

    #[test]
    fn explicit_export_stays_valid_across_repeated_writes_and_reader_is_independent() {
        let size = [256, 128, 128];
        let (wx, nz) = (4usize, 128usize);
        let mut author = Occupancy::Dense(vec![0; wx * 128 * nz]);
        let mut reader = author.copy_for_reader(size);
        assert!(matches!(reader, Occupancy::Paged(_)));
        let before = reader.bytes();
        for j in 0..13000usize {
            let xw = j % wx;
            let row = j / wx;
            reader.update_word_masked(xw, row / nz, row % nz, 7, 7, wx, nz);
        }
        assert_eq!(author[0], 0);
        let copy = reader.copy_for_reader(size);
        assert_eq!(reader.as_slice()[0], 7);
        assert!(reader.bytes() > before);
        reader.update_word_masked(0, 0, 0, u64::MAX, 255, wx, nz);
        assert!(
            matches!(reader, Occupancy::Paged(_)),
            "mutating after as_slice() must drop cached export and keep Occupancy::Paged"
        );
        assert_eq!(copy[0], 7);
        assert_eq!(reader.as_slice()[0], 255);
        reader.compact(size);
        assert!(matches!(&reader, Occupancy::Paged(p) if p.export.get().is_none()));
        author.update_word_masked(0, 0, 0, 1, 1, wx, nz);
        assert_eq!(copy[0], 7);
    }

    #[test]
    fn writing_many_pages_isolated_even_across_batch_boundaries() {
        let size = [1025, 257, 137];
        let (wx, nz) = (17usize, 137usize);
        let tail = tail_mask(size[0] as usize);
        let mut src = vec![0; wx * 257 * nz];
        let mut v = Occupancy::Dense(src.clone());
        v.compact(size);
        assert!(matches!(v, Occupancy::Paged(_)));
        for i in (0..src.len()).step_by(263) {
            let xw = i % wx;
            let row = i / wx;
            let raw = i as u64 + 1;
            let masked = if xw + 1 == wx { raw & tail } else { raw };
            src[i] = masked;
            v.update_word_masked(xw, row / nz, row % nz, u64::MAX, raw, wx, nz);
        }
        for (i, &word) in src.iter().enumerate() {
            assert_eq!(v[i], word);
        }
        assert_eq!(v.as_slice(), src);
    }

    /// Terrain generator with multi-layer overhangs, arches, caves, and an optional
    /// exact `uniform_box` certificate so we can verify both certified and
    /// uncertified `fill_bits_paged` builds against `Occupancy::Dense`.
    struct OverhangTerrain {
        certify: bool,
    }
    impl Generator for OverhangTerrain {
        fn material(&self, x: u32, y: u32, z: u32) -> Mat {
            // Bedrock floor frame at y == 0.
            if y == 0 {
                return 1;
            }
            // Stepped canyon & cliff: left half higher than right half across a 32-chunk seam.
            let ridge = if x < 96 { 22 } else { 11 };
            let wave = ((x.wrapping_mul(5) ^ z.wrapping_mul(3)) & 7) + ((z / 11) % 5);
            let h = ridge + wave;
            // Subsurface cave network.
            let cave = y >= 6 && y + 3 < h && ((x / 3 + y / 2 + z / 4) % 9 == 0);
            if y < h && !cave {
                return (2 + ((x + y + z) % 3)) as Mat;
            }
            // Multi-layer bridge / overhang arch spanning chunk & page boundaries (`31..33`, `63..65`).
            if (28..=72).contains(&x) && (14..=52).contains(&z) {
                if (38..=41).contains(&y) {
                    return 3;
                }
                // Support pillar only at one end so undercutting it detaches the overhang!
                if (29..=34).contains(&x) && (30..=35).contains(&z) && y < 38 {
                    return 3;
                }
            }
            // Second high floating canopy layer + foliage for navigation floor tests.
            if (60..=110).contains(&x) && (20..=45).contains(&z) && (54..=56).contains(&y) {
                return if y == 56 { 4 } else { 2 };
            }
            AIR
        }

        fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<Mat> {
            if !self.certify {
                return None;
            }
            if max[1] <= 6 {
                // Below caves (`y < 6`), material varies in ID (1..=4) unless we only certify
                // uniform material when constant; return None where IDs vary, or certify pure bedrock band:
                if max[1] <= 1 {
                    return Some(1);
                }
                return None;
            }
            if min[1] >= 60 {
                return Some(AIR);
            }
            None
        }
    }

    fn paged_with_floors<G: Generator + Send + Sync + 'static>(
        size: [u32; 3],
        field: G,
        key: [Mat; 2],
        threads: usize,
    ) -> World {
        let gen: Arc<dyn Generator + Send + Sync> = Arc::new(field);
        let floors = World::empty_floor_tiles(size[0], size[2]);
        let (bits, ceiling) =
            Occupancy::build_paged(size, gen.as_ref(), threads, Some((key, floors.as_slice())));
        World::with_occupancy(size, 128, gen, bits, ceiling, Some(floors))
    }

    #[test]
    fn occupied_prefix_reuses_complete_tiles_without_reusing_sky_or_another_profile() {
        struct Sparse(OverhangTerrain);
        impl Generator for Sparse {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                self.0.material(x, y, z)
            }
            fn column_prefix(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) -> usize {
                self.column(x, z, y0, out);
                let end = out.iter().rposition(|&m| m != AIR).map_or(0, |i| i + 1);
                // Recycled scratch may contain solids all the way to the sky.
                out[end..].fill(9);
                end
            }
            fn uniform_chunk(&self, a: [u32; 3], b: [u32; 3]) -> Option<Mat> {
                self.0.uniform_chunk(a, b)
            }
        }
        let [nx, ny, nz] = [149, 131, 69];
        let key = [2, 4];
        let dense = World::new(
            nx,
            ny,
            nz,
            128,
            Box::new(OverhangTerrain { certify: false }),
        );
        dense.prepare_navigation(key);
        for threads in [1, 3] {
            let paged = paged_with_floors(
                [nx, ny, nz],
                Sparse(OverhangTerrain { certify: true }),
                key,
                threads,
            );
            assert_matches(&dense, &paged);
            // No solid prefix was certified, so every material down to
            // y=0 was available. Partial border tiles also get an answer.
            for tz in 0..nz.div_ceil(8) {
                for tx in 0..nx.div_ceil(8) {
                    let p = paged.prepared_floor_tile_detail(tx, tz, key);
                    assert_eq!(
                        p,
                        dense.prepared_floor_tile_detail(tx, tz, key),
                        "{tx} {tz}"
                    );
                    assert!(p.is_some());
                }
            }
            paged.prepare_navigation(key);
            let cold = paged.pristine_reader_for_navigation(128, [1, 4]).unwrap();
            assert!(cold.prepared_floor_tile(0, 0, key).is_none());
            cold.prepare_navigation([1, 4]);
            assert_eq!(
                cold.prepared_floor_tile(0, 0, [1, 4]),
                dense.floor_tile(0, 0, [1, 4])
            );

            let mut reader = paged.pristine_reader_for_navigation(128, key).unwrap();
            let old = paged.prepared_floor_tile_detail(7, 3, key);
            assert_eq!(reader.prepared_floor_tile_detail(7, 3, key), old);
            reader.prepare_navigation(key);
            reader.queue_edit(Edit::put(63, 113, 31, 3));
            reader.flush();
            reader.refresh_dirty_floor_tiles(key);
            assert_eq!(reader.prepared_floor_tile(7, 3, key).unwrap()[1], 114);
            assert_eq!(paged.prepared_floor_tile_detail(7, 3, key), old);
            assert!(!paged.solid(63, 113, 31));
            assert!(reader.pristine_reader_for_navigation(128, key).is_none());
        }
    }

    #[test]
    fn occupied_prefix_never_guesses_a_floor_below_the_material_interval() {
        struct Slab;
        impl Generator for Slab {
            fn material(&self, x: u32, y: u32, _: u32) -> Mat {
                match (x, y) {
                    (_, 0..=31) => 1,
                    (0..=7, 32..=41) => 4,
                    (8..=15, 32..=37) => 2,
                    (8..=15, 41) => 4,
                    _ => AIR,
                }
            }
            fn uniform_box(&self, a: [u32; 3], b: [u32; 3]) -> Option<Mat> {
                if b[1] <= 32 {
                    Some(1)
                } else if a[0] >= 32 || a[1] >= 64 {
                    Some(AIR)
                } else {
                    None
                }
            }
        }
        let key = [4, 5];
        let paged = paged_with_floors([129, 129, 35], Slab, key, 2);
        // The first 8 columns fully cover certified ground in yielding
        // material. In the second eight the stone was generated explicitly.
        assert_eq!(paged.prepared_floor_tile(0, 0, key), None);
        assert_eq!(
            paged.prepared_floor_tile_detail(1, 0, key),
            Some(([38, 38], false))
        );
        assert_eq!(paged.prepared_floor_tile(4, 0, key), None);
        paged.prepare_navigation(key);
        let dense = World::new(129, 129, 35, 128, Box::new(Slab));
        dense.prepare_navigation(key);
        assert_matches(&dense, &paged);
        for z in 0..35u32.div_ceil(8) {
            for x in 0..129u32.div_ceil(8) {
                assert_eq!(
                    dense.prepared_floor_tile_detail(x, z, key),
                    paged.prepared_floor_tile_detail(x, z, key)
                );
            }
        }
    }

    #[test]
    fn fill_bits_paged_is_bit_exact_across_thread_counts_and_certificates() {
        // Deliberately non-multiple of 64 (X), 32/4 (Y), and 32/8 (Z):
        // nx = 149 (wx = 3, tail = 21 bits), ny = 70 (my = 3, last subtile y_len = 2),
        // nz = 69 (mz = 3, last subtile z_len = 5).
        let size = [149u32, 70, 69];
        let dense = World::new(
            size[0],
            size[1],
            size[2],
            4096,
            Box::new(OverhangTerrain { certify: false }),
        );
        assert!(matches!(dense.bits, Occupancy::Dense(_)));

        for certify in [false, true] {
            for threads in [1usize, 2, 3, 8, 64] {
                let paged = force_paged_world(
                    size,
                    4096,
                    Box::new(OverhangTerrain { certify }),
                    threads,
                );
                assert_matches(&dense, &paged);
            }
        }

        // Also test asymmetric 32-wide half-chunk certification (`left` solid to 64, `right` solid to 32).
        struct SplitStep;
        impl Generator for SplitStep {
            fn material(&self, x: u32, y: u32, _z: u32) -> Mat {
                let h = if (x % 64) < 32 { 64 } else { 32 };
                if y < h { 2 } else { AIR }
            }
            fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<Mat> {
                if max[0] - min[0] <= 32 && (min[0] / 32) == ((max[0] - 1) / 32) {
                    let h = if ((min[0] / 32) % 2) == 0 { 64 } else { 32 };
                    if max[1] <= h {
                        return Some(2);
                    }
                    if min[1] >= h {
                        return Some(AIR);
                    }
                }
                None
            }
        }
        let d_step = World::new(141, 99, 67, 1024, Box::new(SplitStep));
        let p_step = force_paged_world([141, 99, 67], 1024, Box::new(SplitStep), 4);
        assert_matches(&d_step, &p_step);
    }

    #[test]
    fn recompaction_recovers_zero_heap_sentinels_across_empty_full_tail_and_planes() {
        struct AllAir;
        impl Generator for AllAir {
            fn material(&self, _: u32, _: u32, _: u32) -> Mat {
                AIR
            }
            fn uniform_box(&self, _: [u32; 3], _: [u32; 3]) -> Option<Mat> {
                Some(AIR)
            }
        }
        struct AllRock;
        impl Generator for AllRock {
            fn material(&self, _: u32, _: u32, _: u32) -> Mat {
                2
            }
            fn uniform_box(&self, _: [u32; 3], _: [u32; 3]) -> Option<Mat> {
                Some(2)
            }
        }

        // Non-aligned dimensions exercise interior (`u64::MAX`) + tail (`nx % 64 != 0`)
        // + partial Y/Z macro & subtile boundaries (`ny = 38`, `nz = 45`).
        let size = [77u32, 38, 45];
        let wx = size[0].div_ceil(64) as usize;
        let nz = size[2] as usize;

        // 1. Empty -> Mixed -> Full/Tail -> Mixed -> Empty + free-list slot recycling!
        let (mut occ, _) = Occupancy::build_paged(size, &AllAir, 2, None);
        let baseline_empty_bytes = occ.bytes();
        {
            let Occupancy::Paged(p) = &occ else { panic!() };
            assert_eq!(p.live_macro_blocks(), 0);
            assert_eq!(p.live_subtiles(), 0);
        }

        // Scatter single voxels across interior and partial-X/Y/Z boundary pages.
        let probes = [
            [0, 0, 0],
            [31, 3, 7],
            [32, 4, 8],
            [63, 31, 31],
            [0, 32, 0],
            [64, 0, 32],
            [64, 32, 32],
            [76, 37, 44],
        ];
        for &[x, y, z] in &probes {
            assert!(occ.set_bit(x, y, z, true, wx, nz));
            assert!(!occ.set_bit(x, y, z, true, wx, nz), "idempotent set");
        }
        let macros_after_first_wave = {
            let Occupancy::Paged(p) = &occ else { panic!() };
            assert!(p.live_macro_blocks() >= 3);
            assert!(p.live_subtiles() >= 4);
            p.macros_len
        };

        // Dig every probe voxel back to air: all SubTiles and MacroBlocks must recompact to 0!
        for &[x, y, z] in &probes {
            assert!(occ.set_bit(x, y, z, false, wx, nz));
            assert!(!occ.set_bit(x, y, z, false, wx, nz), "idempotent clear");
        }
        {
            let Occupancy::Paged(p) = &occ else { panic!() };
            assert_eq!(p.live_macro_blocks(), 0, "mixed -> empty must free all macro blocks");
            assert_eq!(p.live_subtiles(), 0, "mixed -> empty must free all subtiles");
            // Re-scattering must recycle freed macro IDs instead of growing `macros_len`.
            let _ = baseline_empty_bytes;
        }
        for &[x, y, z] in &probes {
            assert!(occ.set_bit(x, y, z, true, wx, nz));
        }
        {
            let Occupancy::Paged(p) = &occ else { panic!() };
            assert_eq!(
                p.macros_len, macros_after_first_wave,
                "recycled macro IDs must prevent unbounded table growth"
            );
        }
        for &[x, y, z] in &probes {
            occ.set_bit(x, y, z, false, wx, nz);
        }

        // Fill the entire partial-X tail macro-block (`x in 64..77, y in 32..38, z in 32..45`)
        // voxel-by-voxel until it becomes 100% solid -> must recompact to `TAG_TAIL` (0 blocks, 0 subtiles)!
        for y in 32..38 {
            for z in 32..45 {
                for x in 64..77 {
                    occ.set_bit(x, y, z, true, wx, nz);
                }
            }
        }
        {
            let Occupancy::Paged(p) = &occ else { panic!() };
            assert_eq!(
                p.live_macro_blocks(),
                0,
                "completely filled partial-X/Y/Z boundary macro-block must recompact to TAG_TAIL"
            );
            assert_eq!(p.live_subtiles(), 0);
            assert_eq!(p.l1_at(1, 1, 1), TAG_TAIL);
        }

        // 2. Solid (TAG_FULL & TAG_TAIL) -> Mixed -> Solid recompaction, plus 4-aligned plane!
        let (mut solid_occ, _) = Occupancy::build_paged(size, &AllRock, 2, None);
        {
            let Occupancy::Paged(p) = &solid_occ else { panic!() };
            assert_eq!(p.live_macro_blocks(), 0);
            assert_eq!(p.live_subtiles(), 0);
            assert_eq!(p.l1_at(0, 0, 0), TAG_FULL);
            assert_eq!(p.l1_at(1, 0, 0), TAG_TAIL);
        }
        // Carve holes in both TAG_FULL (`xw=0`) and TAG_TAIL (`xw=1`), then refill them.
        for &[x, y, z] in &probes {
            assert!(solid_occ.set_bit(x, y, z, false, wx, nz));
        }
        {
            let Occupancy::Paged(p) = &solid_occ else { panic!() };
            assert!(p.live_macro_blocks() >= 3);
            assert!(p.live_subtiles() >= 4);
        }
        for &[x, y, z] in &probes {
            assert!(solid_occ.set_bit(x, y, z, true, wx, nz));
        }
        {
            let Occupancy::Paged(p) = &solid_occ else { panic!() };
            assert_eq!(p.live_macro_blocks(), 0, "mixed -> solid must free all macro blocks");
            assert_eq!(p.live_subtiles(), 0, "mixed -> solid must free all subtiles");
        }

        // Carve `y in 16..32` across `x in 0..64, z in 0..32` to create a 4-aligned flat plane at y=16:
        // MacroBlock (0, 0, 0) stays mixed (y<16 FULL, y>=16 EMPTY) with ZERO `SubTile`s allocated!
        for y in 16..32 {
            for z in 0..32 {
                solid_occ.update_word_masked(0, y, z, u64::MAX, 0, wx, nz);
            }
        }
        {
            let Occupancy::Paged(p) = &solid_occ else { panic!() };
            assert_eq!(p.live_macro_blocks(), 1);
            assert_eq!(
                p.live_subtiles(),
                0,
                "4-voxel-aligned horizontal surface needs zero SubTile allocations"
            );
        }
    }

    #[test]
    fn dense_and_paged_match_across_random_edits_collapse_los_navigation_and_snapshots() {
        let size = [149u32, 70, 69];
        let mut dense = World::new(
            size[0],
            size[1],
            size[2],
            50_000,
            Box::new(OverhangTerrain { certify: false }),
        );
        let mut paged = force_paged_world(
            size,
            50_000,
            Box::new(OverhangTerrain { certify: true }),
            4,
        );
        assert!(matches!(dense.bits, Occupancy::Dense(_)));
        assert!(matches!(paged.bits, Occupancy::Paged(_)));

        dense.prepare_navigation([4, 5]);
        paged.prepare_navigation([4, 5]);

        let mut c_dense = CollapseLayer::new(&dense);
        let mut c_paged = CollapseLayer::new(&paged);
        let mut b_dense = Bodies::new(2048, fx::Fx::from_int(10));
        let mut b_paged = Bodies::new(2048, fx::Fx::from_int(10));

        // 1. Undercut the overhang support pillar (`x in 29..=34, z in 30..=35, y = 18..=21`)
        // plus 1,200 random digs/fills crossing chunk (32), word (64), macro (32), and subtile (4x8) seams!
        let mut rng = Rng::new(0x52B_9A6E, 0xC011_A95E);
        for round in 0..6u32 {
            if round == 1 {
                for x in 29..=34 {
                    for z in 30..=35 {
                        for y in 18..=21 {
                            dense.queue_dig(x, y, z);
                            paged.queue_dig(x, y, z);
                        }
                    }
                }
            } else {
                for _ in 0..240 {
                    let x = rng.below(size[0]);
                    let y = rng.below(size[1]);
                    let z = rng.below(size[2]);
                    let mat = if rng.below(3) == 0 {
                        (1 + rng.below(5)) as Mat
                    } else {
                        AIR
                    };
                    let e = Edit {
                        x,
                        y,
                        z,
                        mat,
                        by: rng.below(4),
                    };
                    dense.queue_edit(e);
                    paged.queue_edit(e);
                }
            }

            let fd = dense.flush();
            let fp = paged.flush();
            assert_eq!(fd.applied, fp.applied);
            assert_eq!(fd.noop, fp.noop);
            assert_eq!(fd.materialized, fp.materialized);
            assert_eq!(dense.edits(), paged.edits());
            assert_eq!(dense.taken(), paged.taken());

            let edits_d = dense.edits().to_vec();
            let edits_p = paged.edits().to_vec();
            let sd = c_dense.apply(&mut dense, &edits_d, &mut b_dense);
            let sp = c_paged.apply(&mut paged, &edits_p, &mut b_paged);
            assert_eq!(sd.detached, sp.detached, "round {round} collapse detached");
            assert_eq!(sd.cells, sp.cells, "round {round} collapse cells");
            assert_eq!(sd.nodes, sp.nodes, "round {round} collapse nodes");
            assert_eq!(sd.edges, sp.edges, "round {round} collapse edges");
            assert_eq!(sd.frontier, sp.frontier, "round {round} collapse frontier");
            assert_eq!(b_dense.list.len(), b_paged.list.len());

            dense.flush_transfers();
            paged.flush_transfers();
            dense.refresh_dirty_floor_tiles([4, 5]);
            paged.refresh_dirty_floor_tiles([4, 5]);
        }
        // Pump remaining collapse frontier promotions to quiescence.
        for _ in 0..32 {
            if !c_dense.pending() && !c_paged.pending() {
                break;
            }
            let sd = c_dense.apply(&mut dense, &[], &mut b_dense);
            let sp = c_paged.apply(&mut paged, &[], &mut b_paged);
            assert_eq!(sd.detached, sp.detached);
            assert_eq!(sd.cells, sp.cells);
            assert_eq!(sd.frontier, sp.frontier);
            dense.flush_transfers();
            paged.flush_transfers();
        }
        assert!(!c_dense.pending() && !c_paged.pending());
        assert!(
            !b_paged.list.is_empty(),
            "undercut overhang must actually detach into rigid bodies"
        );
        assert_matches(&dense, &paged);

        // 2. Verify bit-exact LOS parity across 400 random ray pairs.
        for _ in 0..400 {
            let a = (
                rng.below(size[0] + 8) as i32 - 4,
                rng.below(size[1] + 8) as i32 - 4,
                rng.below(size[2] + 8) as i32 - 4,
            );
            let b = (
                rng.below(size[0] + 8) as i32 - 4,
                rng.below(size[1] + 8) as i32 - 4,
                rng.below(size[2] + 8) as i32 - 4,
            );
            assert_eq!(line_of_sight(&dense, a, b), line_of_sight(&paged, a, b));
        }

        // 3. Verify bit-exact `any_solid_box`, `solid_bits`, and `navigation_floor` queries.
        for _ in 0..400 {
            let lo = size.map(|n| rng.below(n + 4));
            let hi = [
                lo[0] + rng.below(90),
                lo[1] + rng.below(45),
                lo[2] + rng.below(45),
            ];
            assert_eq!(dense.any_solid_box(lo, hi), paged.any_solid_box(lo, hi));
            let n = rng.below(80);
            assert_eq!(
                dense.solid_bits(lo[0], lo[1], lo[2], n),
                paged.solid_bits(lo[0], lo[1], lo[2], n)
            );
        }
        for tz in 0..size[2].div_ceil(8) {
            for tx in 0..size[0].div_ceil(8) {
                assert_eq!(
                    dense.floor_tile(tx, tz, [4, 5]),
                    paged.floor_tile(tx, tz, [4, 5])
                );
                assert_eq!(
                    dense.probe_floor_tile(tx, tz, [4, 5]),
                    paged.probe_floor_tile(tx, tz, [4, 5])
                );
            }
        }
        assert_eq!(
            dense.prepared_floor_passage([0, 0], [16, 8], [4, 5], true, 6),
            paged.prepared_floor_passage([0, 0], [16, 8], [4, 5], true, 6)
        );

        // 4. Verify `Snapshot::capture` + `World::save/load` + `World::clone()` COW isolation!
        let snap_d = Snapshot::capture(&dense, [10, 0, 10], [120, 65, 65]).unwrap();
        let snap_p = Snapshot::capture(&paged, [10, 0, 10], [120, 65, 65]).unwrap();
        assert_eq!(snap_d.hash(), snap_p.hash());

        let mut cow_clone = paged.clone();
        paged.queue_edit(Edit::put(50, 62, 25, 3));
        paged.flush();
        cow_clone.queue_edit(Edit::put(52, 62, 25, 4));
        cow_clone.flush();
        assert!(paged.solid(50, 62, 25));
        assert!(!paged.solid(52, 62, 25));
        assert!(!cow_clone.solid(50, 62, 25), "COW World clone must stay isolated");
        assert!(cow_clone.solid(52, 62, 25));

        let mut saved = Blob::new();
        paged.save(&mut saved);
        let mut loaded = force_paged_world(
            size,
            50_000,
            Box::new(OverhangTerrain { certify: true }),
            2,
        );
        assert!(loaded.load(&mut Scan::new(&saved.v)));
        let mut dense_loaded = World::new(
            size[0],
            size[1],
            size[2],
            50_000,
            Box::new(OverhangTerrain { certify: false }),
        );
        assert!(dense_loaded.load(&mut Scan::new(&saved.v)));
        assert_matches(&dense_loaded, &loaded);
    }

    /// Procedural kilometre-scale hilly terrain (`1x1 km` and `2x2 km`) with
    /// ridges, valleys, and cliffs spanning multiple Y sub-tiles so boundary
    /// mixed pages are realistically populated across the entire map.
    struct KilometreTerrain;
    impl KilometreTerrain {
        #[inline]
        fn height(x: u32, z: u32) -> u32 {
            // Smooth multi-scale rolling hills & terraces in `y = 128..196`
            // (spans multiple 4-voxel SubTiles and crosses 32-voxel MacroBlocks!).
            let coarse_x = x / 64;
            let coarse_z = z / 64;
            let hill = ((coarse_x.wrapping_mul(17) ^ coarse_z.wrapping_mul(31)) % 37)
                + ((x / 16 + z / 16) % 19);
            let micro = ((x / 3 + z / 5) & 3) + ((x ^ z) & 1);
            128 + hill + micro
        }
    }
    impl Generator for KilometreTerrain {
        fn material(&self, x: u32, y: u32, z: u32) -> Mat {
            if y < Self::height(x, z) {
                2
            } else {
                AIR
            }
        }
        fn column(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) {
            let h = Self::height(x, z);
            for (i, dst) in out.iter_mut().enumerate() {
                *dst = if (y0 + i as u32) < h { 2 } else { AIR };
            }
        }
        fn uniform_box(&self, _min: [u32; 3], max: [u32; 3]) -> Option<Mat> {
            // Minimum height anywhere on the map is 128; maximum height is < 192.
            if max[1] <= 128 {
                return Some(2);
            }
            if _min[1] >= 192 {
                return Some(AIR);
            }
            None
        }
    }

    #[test]
    fn kilometre_1x1_allocates_under_256_mib_and_2x2_km_builds_without_oom() {
        // 1. 1x1 km (`10000 x 1280 x 10000`): dense flat volume would be
        // `157 * 1280 * 10000 * 8 = 16,076,800,000` bytes (~14.97 GiB)!
        let size_1km = [10_000u32, 1_280, 10_000];
        let dense_1km_bytes =
            u64::from(size_1km[0].div_ceil(64)) * u64::from(size_1km[1]) * u64::from(size_1km[2]) * 8;
        assert!(dense_1km_bytes > 14 * 1024 * 1024 * 1024);

        let mut world_1km = World::new(
            size_1km[0],
            size_1km[1],
            size_1km[2],
            65_536,
            Box::new(KilometreTerrain),
        );
        assert!(
            matches!(world_1km.bits, Occupancy::Paged(_)),
            "1x1 km authoritative World must use Occupancy::Paged"
        );
        let paged_1km_bytes = world_1km.bit_bytes();
        assert!(
            paged_1km_bytes < 256 * 1024 * 1024,
            "1x1 km occupancy used {} MiB, exceeding 256 MiB ceiling",
            paged_1km_bytes / (1024 * 1024)
        );

        // Verify COW clone (`pristine_reader` and `Occupancy::clone`) duplicates < 64 KiB!
        let cow = world_1km.bits.copy_for_reader(size_1km);
        let Occupancy::Paged(cow_pages) = &cow else {
            panic!("reader copy must stay Paged");
        };
        assert!(
            cow_pages.private_bytes() < 256 * 1024,
            "COW clone allocated {} bytes of private heap instead of sharing Arc pages",
            cow_pages.private_bytes()
        );

        // Spot-check exact occupancy, ceiling, digs, fills, and COW isolation on 1x1 km.
        for &(x, z) in &[(1, 1), (5_000, 5_000), (9_998, 9_998), (63, 31), (64, 32)] {
            let h = KilometreTerrain::height(x, z);
            assert_eq!(world_1km.column_ceiling(x, z), h);
            assert!(world_1km.solid(x, h - 1, z));
            assert!(!world_1km.solid(x, h, z));
        }
        let h_mid = KilometreTerrain::height(5_000, 5_000);
        world_1km.queue_dig(5_000, h_mid - 1, 5_000);
        world_1km.queue_edit(Edit::put(5_000, 600, 5_000, 3));
        world_1km.flush();
        assert!(!world_1km.solid(5_000, h_mid - 1, 5_000));
        assert!(world_1km.solid(5_000, 600, 5_000));
        assert_eq!(world_1km.column_ceiling(5_000, 5_000), 601);
        // COW clone still sees pristine terrain!
        assert_eq!(
            cow.word(5_000 >> 6, (h_mid - 1) as usize, 5_000, 157, 10_000)
                & (1u64 << (5_000 & 63))
                != 0,
            true
        );
        assert_eq!(
            cow.word(5_000 >> 6, 600, 5_000, 157, 10_000) & (1u64 << (5_000 & 63)),
            0
        );
        drop(cow);
        drop(world_1km);

        // 2. 2x2 km (`20000 x 1280 x 20000`): dense flat volume would be
        // `313 * 1280 * 20000 * 8 = 64,102,400,000` bytes (~59.70 GiB, instant OOM)!
        let size_2km = [20_000u32, 1_280, 20_000];
        let base_2km = World::base_allocation_bytes(size_2km).expect("2x2 km base bytes fit u64");
        assert!(
            base_2km < 4 * 1024 * 1024 * 1024,
            "2x2 km base allocation {} exceeds 4 GiB",
            base_2km
        );

        let mut world_2km = World::new(
            size_2km[0],
            size_2km[1],
            size_2km[2],
            65_536,
            Box::new(KilometreTerrain),
        );
        assert!(matches!(world_2km.bits, Occupancy::Paged(_)));
        let paged_2km_bytes = world_2km.bit_bytes();
        assert!(
            paged_2km_bytes < 1024 * 1024 * 1024,
            "2x2 km occupancy used {} MiB, exceeding 1 GiB",
            paged_2km_bytes / (1024 * 1024)
        );
        let h_far = KilometreTerrain::height(19_995, 19_995);
        assert_eq!(world_2km.column_ceiling(19_995, 19_995), h_far);
        assert!(!world_2km.any_solid_box([0, 250, 0], [19_999, 1_279, 19_999]));
        assert!(world_2km.any_solid_box([19_990, 0, 19_990], [19_999, 10, 19_999]));
        assert!(line_of_sight(&world_2km, (100, 300, 100), (19_900, 300, 19_900)).clear);

        world_2km.queue_edit(Edit::put(10_000, 300, 10_000, 3));
        world_2km.flush();
        assert!(!line_of_sight(&world_2km, (100, 300, 100), (19_900, 300, 19_900)).clear);
        let snap_2km =
            Snapshot::capture(&world_2km, [9_990, 290, 9_990], [10_010, 310, 10_010]).unwrap();
        assert_eq!(snap_2km.material([10_000, 300, 10_000]), 3);
    }

    #[test]
    fn paged_world_never_downgrades_to_dense_after_bits_export_and_tracks_private_bytes() {
        // 5 * 512 * 832 * 8 = 17,039,360 B (> 16 MiB PAGED_THRESHOLD_BYTES), nx % 64 = 7.
        let size = [263u32, 512, 832];
        let mut world = World::new(size[0], size[1], size[2], 512, Box::new(Terrace(48)));
        assert!(matches!(world.bits, Occupancy::Paged(_)));
        let base_paged_bytes = world.bit_bytes();
        assert!(base_paged_bytes < 2 * 1024 * 1024);

        let mut replica = world.pristine_reader(512).unwrap();
        let initial_private = replica.private_bit_bytes();
        assert!(
            initial_private < 64 * 1024,
            "fresh COW replica private_bit_bytes was {initial_private}, expected < 64 KiB"
        );
        assert_eq!(replica.bit_bytes(), base_paged_bytes);

        // Force flat export via `world.bits()`, then edit: must drop cached export and stay Paged!
        assert_eq!(world.bits().len(), 5 * 512 * 832);
        assert!(world.bit_bytes() > 16 * 1024 * 1024);

        world.queue_edit(Edit::put(100, 200, 100, 3));
        world.flush();
        assert!(
            matches!(&world.bits, Occupancy::Paged(p) if p.export.get().is_none()),
            "editing after bits() must invalidate export without downgrading to Occupancy::Dense"
        );
        assert!(world.bit_bytes() < 2 * 1024 * 1024);
        assert!(world.solid(100, 200, 100));
        assert!(!replica.solid(100, 200, 100));

        // Populate export again, then test `update_word_masked` (via region reset) and `compact_reader`.
        let _ = world.bits();
        assert!(world.bit_bytes() > 16 * 1024 * 1024);
        world.reset_generator_regions(Box::new(Terrace(48)), &[([96, 96], [128, 128])]);
        assert!(matches!(&world.bits, Occupancy::Paged(p) if p.export.get().is_none()));
        assert!(!world.solid(100, 200, 100));

        let pre_export_private = replica.private_bit_bytes();
        assert!(pre_export_private < 64 * 1024);
        let _ = replica.bits();
        assert!(replica.private_bit_bytes() > 16 * 1024 * 1024);
        replica.compact_reader();
        assert!(matches!(&replica.bits, Occupancy::Paged(p) if p.export.get().is_none()));
        assert_eq!(replica.private_bit_bytes(), pre_export_private);

        // Single edit on replica detaches at most one L1Chunk + MacroSlab + MacroBlock + SubTile (< 16 KiB).
        replica.queue_edit(Edit::put(12, 120, 12, 3));
        replica.flush();
        assert!(replica.private_bit_bytes() > pre_export_private);
        assert!(replica.private_bit_bytes() - pre_export_private < 16 * 1024);
    }

    #[test]
    fn tall_forged_layouts_exceed_16_gib_bound_and_checkerboard_cliffs_share_macro_blocks() {
        let limit_16_gib = 16u64 * 1024 * 1024 * 1024;
        let combined = |s: [u32; 3]| -> u64 {
            World::base_allocation_bytes(s)
                .zip(CollapseLayer::base_allocation_bytes(s))
                .and_then(|(w, c)| w.checked_add(c))
                .expect("checked world + collapse bytes")
        };

        // Legitimate large horizontal worlds fit comfortably within 16 GiB.
        assert!(combined([10_000, 1_280, 10_000]) < 2 * 1024 * 1024 * 1024);
        assert!(combined([16_384, 512, 16_384]) < 2 * 1024 * 1024 * 1024);
        assert!(combined([20_000, 1_280, 20_000]) < 4 * 1024 * 1024 * 1024);

        // Forged tall worlds that could pack a < 2 MiB alternating heightfield are rejected > 16 GiB.
        assert!(
            combined([8_192, 16_384, 8_192]) > limit_16_gib,
            "[8192, 16384, 8192] reported {} B, must exceed 16 GiB",
            combined([8_192, 16_384, 8_192])
        );
        assert!(
            combined([4_096, 16_384, 4_096]) > limit_16_gib,
            "[4096, 16384, 4096] reported {} B, must exceed 16 GiB",
            combined([4_096, 16_384, 4_096])
        );

        // Direct build of an adversarial 16-cell alternating `h = 1 / 2047` checkerboard
        // on `[512, 2048, 512]` (64 MiB dense > 16 MiB) must share identical vertical cliff
        // MacroBlocks & SubTiles instead of allocating 64+ MiB of duplicate tiles.
        struct CheckerboardCliff;
        impl CheckerboardCliff {
            #[inline]
            fn h(x: u32, z: u32) -> u32 {
                if ((x / 16) ^ (z / 16)) & 1 == 0 {
                    1
                } else {
                    2_047
                }
            }
        }
        impl Generator for CheckerboardCliff {
            fn material(&self, x: u32, y: u32, z: u32) -> Mat {
                if y < Self::h(x, z) { 2 } else { AIR }
            }
            fn column(&self, x: u32, z: u32, y0: u32, out: &mut [Mat]) {
                let h = Self::h(x, z);
                for (i, dst) in out.iter_mut().enumerate() {
                    *dst = if (y0 + i as u32) < h { 2 } else { AIR };
                }
            }
        }

        let mut cliff_world = World::new(512, 2_048, 512, 512, Box::new(CheckerboardCliff));
        assert!(matches!(cliff_world.bits, Occupancy::Paged(_)));
        assert!(
            cliff_world.bit_bytes() < 4 * 1024 * 1024,
            "checkerboard cliff world used {} B, expected < 4 MiB via consecutive-Y Arc sharing",
            cliff_world.bit_bytes()
        );
        assert_eq!(cliff_world.column_ceiling(0, 0), 1);
        assert_eq!(cliff_world.column_ceiling(16, 0), 2_047);
        assert!(!cliff_world.solid(5, 1_000, 5));
        assert!(cliff_world.solid(20, 1_000, 5));

        // Mutating one shared intermediate Y layer detaches only that MacroBlock via COW.
        cliff_world.queue_edit(Edit::put(5, 1_000, 5, 3));
        cliff_world.flush();
        assert!(cliff_world.solid(5, 1_000, 5));
        assert!(!cliff_world.solid(5, 1_032, 5), "adjacent Y MacroBlock must not alias");
        assert!(cliff_world.solid(20, 1_032, 5));
    }

    #[test]
    fn from_bits_masks_dirty_tail_padding_and_preserves_tail_recompaction() {
        struct AllRock;
        impl Generator for AllRock {
            fn material(&self, _: u32, _: u32, _: u32) -> Mat {
                2
            }
        }

        // 1. Small Dense world (`nx = 77`, `wx = 2`, `tail = (1 << 13) - 1`).
        let tail_77 = tail_mask(77);
        let dirty_small = vec![u64::MAX; 2 * 38 * 45];
        let mut dense_w = World::from_bits(77, 38, 45, 256, Box::new(AllRock), dirty_small)
            .expect("valid dense from_bits");
        assert!(matches!(dense_w.bits, Occupancy::Dense(_)));
        assert_eq!(dense_w.occupancy_word(1, 0, 0), tail_77);
        assert_eq!(dense_w.bits()[1], tail_77);
        dense_w.compact_reader();
        {
            let Occupancy::Paged(p) = &dense_w.bits else {
                panic!("uniform solid world must compact to Paged");
            };
            assert_eq!(p.l1_at(0, 0, 0), TAG_FULL);
            assert_eq!(p.l1_at(1, 0, 0), TAG_TAIL);
            assert_eq!(p.live_macro_blocks(), 0);
            assert_eq!(p.live_subtiles(), 0);
        }

        // 2. Large `should_page` world (`[333, 256, 264]`, `wx = 6`, `333 % 64 = 13`,
        // `6 * 256 * 264 * 8 = 3,244,032` -> use `[333, 512, 520]`: `6 * 512 * 520 * 8 = 12.7 MiB`,
        // `[333, 512, 700]`: `6 * 512 * 700 * 8 = 17,203,200 B > 16 MiB`).
        let tail_333 = tail_mask(333);
        let dirty_large = vec![u64::MAX; 6 * 512 * 700];
        let mut paged_w = World::from_bits(333, 512, 700, 256, Box::new(AllRock), dirty_large)
            .expect("valid paged from_bits");
        {
            let Occupancy::Paged(p) = &paged_w.bits else {
                panic!("large from_bits world must pack to Occupancy::Paged");
            };
            assert_eq!(p.l1_at(4, 0, 0), TAG_FULL);
            assert_eq!(p.l1_at(5, 0, 0), TAG_TAIL);
            assert_eq!(p.live_macro_blocks(), 0);
            assert_eq!(p.live_subtiles(), 0);
        }
        assert_eq!(paged_w.occupancy_word(5, 10, 10), tail_333);

        // Dig and restore an interior voxel inside the tail block (`x = 331 < nx - 1` in `xw = 5`):
        // must cleanly recompact back to `TAG_TAIL` with zero leaked SubTiles or MacroBlocks!
        paged_w.queue_dig(331, 10, 10);
        paged_w.flush();
        {
            let Occupancy::Paged(p) = &paged_w.bits else { panic!() };
            assert_eq!(p.live_macro_blocks(), 1);
            assert_eq!(p.live_subtiles(), 1);
        }
        paged_w.queue_edit(Edit::put(331, 10, 10, 2));
        paged_w.flush();
        {
            let Occupancy::Paged(p) = &paged_w.bits else { panic!() };
            assert_eq!(p.live_macro_blocks(), 0, "restored tail block must recompact");
            assert_eq!(p.live_subtiles(), 0, "restored tail subtile must recompact");
            assert_eq!(p.l1_at(5, 0, 0), TAG_TAIL);
        }
        assert_eq!(paged_w.occupancy_word(5, 10, 10), tail_333);
    }

    #[test]
    fn fill_chunk_cols_zeroes_dirty_reused_buffers_identically_across_dense_and_paged() {
        // `nx = 77` (`wx = 2`, `77 % 64 = 13 <= 32`), `ny = 70`, `nz = 69` exercises:
        // - `TAG_EMPTY` sky chunks (`cy = 2`),
        // - `TAG_FULL` / `TAG_TAIL` bedrock chunks,
        // - `TAG_TAIL` upper half (`cx = 3`, `width = 0` out-of-bounds) and `nx = 99` (`cx = 2..3`),
        // - mixed `SubTile`s where upper 32 bits (`shift = 32`) are all zero,
        // - partial Y (`70 % 32 = 6`) and partial Z (`69 % 32 = 5`) boundary padding!
        for size in [[77u32, 70, 69], [96u32, 68, 66]] {
            let mut dense = World::new(
                size[0],
                size[1],
                size[2],
                2048,
                Box::new(OverhangTerrain { certify: false }),
            );
            let mut paged = force_paged_world(
                size,
                2048,
                Box::new(OverhangTerrain { certify: true }),
                2,
            );
            // Make chunk (0, 0, 0) solid in `x = 0..16` only (`shift = 32` chunk `(1, 0, 0)` has `col_val == 0`).
            for z in 0..8 {
                for x in 32..64 {
                    if x < size[0] {
                        dense.queue_dig(x, 0, z);
                        paged.queue_dig(x, 0, z);
                    }
                }
            }
            dense.flush();
            paged.flush();

            let mut buf_dense = [0xDEAD_BEEFu32; CS * CS];
            let mut buf_paged = [0xCAFE_BABEu32; CS * CS];
            for cz in 0..=3 {
                for cy in 0..=3 {
                    for cx in 0..=4 {
                        buf_dense.fill(0xDEAD_BEEF);
                        buf_paged.fill(0xCAFE_BABE);
                        dense.fill_chunk_cols([cx, cy, cz], &mut buf_dense);
                        paged.fill_chunk_cols([cx, cy, cz], &mut buf_paged);
                        assert_eq!(
                            buf_dense, buf_paged,
                            "fill_chunk_cols mismatch for size {size:?} chunk [{cx}, {cy}, {cz}]"
                        );
                    }
                }
            }
        }
    }
}
