//! Physical storage of the derived occupancy volume. Simulation workers
//! retain the original contiguous words. Large read replicas can store a
//! directory of 64 × 16 × 16 voxel tiles instead. Air, solid rock and the
//! last (partially filled) X word each have a shared, immutable tile.
//!
//! Coordinate order, reset, undo, material ownership and the wire format do
//! not depend on this choice. No compression or global scan during a tick.
use std::ops::{Index, IndexMut};
use std::sync::OnceLock;

const SIDE: usize = 16;
type Tile = [[u64; SIDE]; SIDE];
const COMMON: u32 = 3;
const BATCH: usize = 64;

pub(super) enum Occupancy {
    Dense(Vec<u64>),
    Paged(Box<Pages>),
}

pub(super) struct Pages {
    wx: usize,
    ny: usize,
    nz: usize,
    tags: Vec<u32>,
    // At most one partially filled allocation. Growing never moves old tiles.
    batches: Vec<Vec<Tile>>,
    // Compatibility for callers which explicitly request a *whole* &[u64].
    // Never used by the renderer. The first subsequent write retains the
    // requested flat storage instead of silently unpacking every frame.
    export: OnceLock<Vec<u64>>,
}

impl Pages {
    fn pack([nx, ny, nz]: [u32; 3], src: &[u64]) -> Option<Self> {
        let [nx, ny, nz] = [nx, ny, nz].map(|v| v as usize);
        let wx = nx.div_ceil(64);
        assert_eq!(src.len(), wx * ny * nz);
        let count = wx * ny.div_ceil(SIDE) * nz.div_ceil(SIDE);
        let max_bytes = std::mem::size_of_val(src);
        let tag_bytes = count * size_of::<u32>();
        if count == 0 || count > u32::MAX as usize - COMMON as usize || tag_bytes >= max_bytes {
            return None;
        }
        let tail = u64::MAX >> ((64 - nx % 64) % 64);
        let mut tags = Vec::with_capacity(count);
        let mut any = vec![0u64; wx];
        let mut all = vec![0u64; wx];
        let mut next = COMMON;
        // Vectorise the reductions along contiguous X words. Count first so
        // a noisy, uncompressible world falls back before allocating its data.
        for y in (0..ny).step_by(SIDE) {
            for z in (0..nz).step_by(SIDE) {
                any.fill(0);
                all.fill(u64::MAX);
                let d = (nz - z).min(SIDE);
                for yy in y..(y + SIDE).min(ny) {
                    let row = (yy * nz + z) * wx;
                    for line in src[row..row + wx * d].chunks_exact(wx) {
                        for i in 0..wx {
                            any[i] |= line[i];
                            all[i] &= line[i];
                        }
                    }
                }
                for (&or, &and) in any.iter().zip(&all) {
                    tags.push(if or == 0 {
                        0
                    } else if and == u64::MAX {
                        1
                    } else if or == tail && and == tail {
                        2
                    } else {
                        next += 1;
                        next - 1
                    });
                }
            }
        }
        let batches = (next as usize).div_ceil(BATCH);
        if tag_bytes + batches * (size_of::<Vec<Tile>>() + BATCH * size_of::<Tile>()) >= max_bytes {
            return None;
        }
        let mut s = Self {
            wx,
            ny,
            nz,
            tags,
            batches: Vec::with_capacity(batches),
            export: OnceLock::new(),
        };
        for word in [0, u64::MAX, tail] {
            s.push([[word; SIDE]; SIDE]);
        }
        // Copy only mixed tiles. Entries in unused Y/Z padding are unreachable.
        for (page, row) in s.tags.chunks_exact(wx).enumerate() {
            let y = page / nz.div_ceil(SIDE) * SIDE;
            let z = page % nz.div_ceil(SIDE) * SIDE;
            for (x, &tag) in row.iter().enumerate() {
                if tag < COMMON {
                    continue;
                }
                let mut tile = [[0; SIDE]; SIDE];
                for (j, out) in tile.iter_mut().take(ny - y).enumerate() {
                    let base = ((y + j) * nz + z) * wx + x;
                    for (k, v) in out.iter_mut().take(nz - z).enumerate() {
                        *v = src[base + k * wx];
                    }
                }
                let index = append(&mut s.batches, tile);
                debug_assert_eq!(index, tag);
            }
        }
        Some(s)
    }

    fn push(&mut self, tile: Tile) -> u32 {
        append(&mut self.batches, tile)
    }

    #[inline]
    fn address(&self, xw: usize, y: usize, z: usize) -> usize {
        (y / SIDE * self.nz.div_ceil(SIDE) + z / SIDE) * self.wx + xw
    }

    #[inline]
    fn tile(&self, tag: u32) -> &Tile {
        &self.batches[tag as usize / BATCH][tag as usize % BATCH]
    }

    #[inline]
    fn at(&self, xw: usize, y: usize, z: usize) -> &u64 {
        let tag = self.tags[self.address(xw, y, z)];
        &self.tile(tag)[y % SIDE][z % SIDE]
    }

    #[inline]
    fn split(&self, i: usize) -> [usize; 3] {
        let row = i / self.wx;
        assert!(row / self.nz < self.ny);
        [i % self.wx, row / self.nz, row % self.nz]
    }

    fn write(&mut self, i: usize) -> &mut u64 {
        let [xw, y, z] = self.split(i);
        let id = self.address(xw, y, z);
        let mut tag = self.tags[id];
        if tag < COMMON {
            tag = self.push(*self.tile(tag));
            self.tags[id] = tag;
        }
        &mut self.batches[tag as usize / BATCH][tag as usize % BATCH][y % SIDE][z % SIDE]
    }

    fn expand(&self) -> Vec<u64> {
        let mut dst = vec![0; self.wx * self.ny * self.nz];
        for (i, row) in dst.chunks_exact_mut(self.wx).enumerate() {
            for (xw, v) in row.iter_mut().enumerate() {
                *v = *self.at(xw, i / self.nz, i % self.nz);
            }
        }
        dst
    }
}

fn append(batches: &mut Vec<Vec<Tile>>, tile: Tile) -> u32 {
    if batches.last().is_none_or(|b| b.len() == BATCH) {
        batches.push(Vec::with_capacity(BATCH));
    }
    let i = (batches.len() - 1) * BATCH;
    let batch = batches.last_mut().unwrap();
    let tag = (i + batch.len()) as u32;
    batch.push(tile);
    tag
}

impl Occupancy {
    pub(super) fn copy_for_reader(&self, size: [u32; 3]) -> Self {
        match self {
            Self::Dense(src) => {
                if let Some(p) = Pages::pack(size, src) {
                    return Self::Paged(Box::new(p));
                }
                Self::Dense(src.clone())
            }
            Self::Paged(p) => Self::Paged(Box::new(Pages {
                wx: p.wx,
                ny: p.ny,
                nz: p.nz,
                tags: p.tags.clone(),
                batches: p.batches.clone(),
                export: OnceLock::new(),
            })),
        }
    }

    pub(super) fn compact(&mut self, size: [u32; 3]) {
        if let Self::Dense(src) = self {
            if let Some(p) = Pages::pack(size, src) {
                *self = Self::Paged(Box::new(p));
            }
        }
    }

    #[inline]
    pub(super) fn word(&self, xw: usize, y: usize, z: usize, wx: usize, nz: usize) -> u64 {
        match self {
            Self::Dense(v) => v[(y * nz + z) * wx + xw],
            Self::Paged(p) => *p.at(xw, y, z),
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
            Self::Paged(p) => {
                size_of::<Pages>()
                    + p.tags.capacity() * size_of::<u32>()
                    + p.batches.capacity() * size_of::<Vec<Tile>>()
                    + p.batches
                        .iter()
                        .map(|b| b.capacity() * size_of::<Tile>())
                        .sum::<usize>()
                    + p.export
                        .get()
                        .map_or(0, |v| v.capacity() * size_of::<u64>())
            }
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
                p.at(x, y, z)
            }
        }
    }
}

impl IndexMut<usize> for Occupancy {
    #[inline]
    fn index_mut(&mut self, i: usize) -> &mut u64 {
        if let Self::Paged(p) = self {
            if let Some(v) = p.export.take() {
                *self = Self::Dense(v);
            }
        }
        match self {
            Self::Dense(v) => &mut v[i],
            Self::Paged(p) => p.write(i),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Edit, Generator, Mat, World};
    use super::*;
    use fx::blob::{Blob, Scan};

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
        assert!(matches!(&other.bits,Occupancy::Paged(p) if p.export.get().is_none()));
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
        let mut author = Occupancy::Dense(vec![0; 4 * 128 * 128]);
        let mut reader = author.copy_for_reader([256, 128, 128]);
        assert!(matches!(reader, Occupancy::Paged(_)));
        let before = reader.bytes();
        for j in 0..13000usize {
            reader[j] |= 7;
        }
        assert_eq!(author[0], 0);
        let copy = reader.copy_for_reader([256, 128, 128]);
        let at = reader.as_slice().as_ptr();
        assert!(reader.bytes() > before);
        reader[0] = 255;
        assert_eq!(copy[0], 7);
        assert_eq!(reader.as_slice().as_ptr(), at);
        assert_eq!(reader.as_slice()[0], 255);
        author[0] = 1;
        assert_eq!(copy[0], 7);
    }

    #[test]
    fn writing_many_pages_isolated_even_across_batch_boundaries() {
        let size = [1025, 257, 137];
        let mut src = vec![0; 17 * 257 * 137];
        let mut v = Occupancy::Dense(src.clone());
        v.compact(size);
        assert!(matches!(v, Occupancy::Paged(_)));
        for i in (0..src.len()).step_by(263) {
            src[i] = i as u64 + 1;
            v[i] = src[i];
        }
        for (i, &word) in src.iter().enumerate() {
            assert_eq!(v[i], word);
        }
        assert_eq!(v.as_slice(), src);
    }
}
