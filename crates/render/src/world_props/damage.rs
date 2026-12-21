//! Half-open world owners and sparse 512-bit masks indexed by wrapped 8³ brick.
//! A damaged segment hands back to exact DDA, including the newly exposed cut.
use crate::gas::TerrainWindow;

pub const BASE: usize = 4_387_200;
pub const DIRECTORY: usize = 614_400;
pub const CAP: usize = DIRECTORY + 65_536 * 16;
pub type Point = [i32; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub lo: Point,
    pub hi: Point,
}
impl Bounds {
    pub fn intersection(self, other: Self) -> Option<Self> {
        let lo = [0, 1, 2].map(|i| self.lo[i].max(other.lo[i]));
        let hi = [0, 1, 2].map(|i| self.hi[i].min(other.hi[i]));
        (0..3).all(|i| lo[i] < hi[i]).then_some(Self { lo, hi })
    }
    pub fn subtract(self, other: Self, out: &mut Vec<Self>) {
        let Some(cut) = self.intersection(other) else {
            out.push(self);
            return;
        };
        let mut core = self;
        for i in [0, 2, 1] {
            if core.lo[i] < cut.lo[i] {
                let mut piece = core;
                piece.hi[i] = cut.lo[i];
                out.push(piece);
                core.lo[i] = cut.lo[i];
            }
            if core.hi[i] > cut.hi[i] {
                let mut piece = core;
                piece.lo[i] = cut.hi[i];
                out.push(piece);
                core.hi[i] = cut.hi[i];
            }
        }
    }
}

pub struct Mask<'a> {
    pub window: TerrainWindow,
    pub words: &'a [u32],
    pub bits: Vec<u32>,
}
impl Mask<'_> {
    pub fn cell(&self, p: Point) -> u32 {
        self.window
            .index(p)
            .map_or(0, |i| (self.words[i / 8] >> (4 * (i & 7))) & 15)
    }
    pub fn mark_row(&mut self, [mut x, y, z]: Point, end: i32) {
        let [nx, ny, nz] = self.window.dims;
        let (v, w) = (y as u32 % ny, z as u32 % nz);
        while x < end {
            let u = x as u32 % nx;
            let brick = ((u >> 3) + (nx >> 3) * ((v >> 3) + (ny >> 3) * (w >> 3))) as usize;
            if self.bits[brick] == 0 {
                if self.bits.len() + 16 > CAP {
                    break;
                }
                self.bits[brick] = self.bits.len() as u32;
                self.bits.resize(self.bits.len() + 16, 0);
            }
            let bit = (u & 7) + 8 * ((v & 7) + 8 * (w & 7));
            let n = ((end - x) as u32).min(8 - (u & 7));
            let slot = self.bits[brick] as usize + (bit / 32) as usize;
            self.bits[slot] |= ((1u32 << n) - 1) << (bit & 31);
            x += n as i32;
        }
    }
    pub fn clear_row(&mut self, [mut x, y, z]: Point, end: i32) {
        let [nx, ny, nz] = self.window.dims;
        let (v, w) = (y as u32 % ny, z as u32 % nz);
        while x < end {
            let u = x as u32 % nx;
            let brick = ((u >> 3) + (nx >> 3) * ((v >> 3) + (ny >> 3) * (w >> 3))) as usize;
            let n = ((end - x) as u32).min(8 - (u & 7));
            let addr = self.bits[brick] as usize;
            if addr != 0 {
                let bit = (u & 7) + 8 * ((v & 7) + 8 * (w & 7));
                let slot = addr + (bit / 32) as usize;
                self.bits[slot] &= !(((1u32 << n) - 1) << (bit & 31));
            }
            x += n as i32;
        }
    }
    pub fn intact(&self, b: Bounds, mat: u32) -> bool {
        let [x, y, z] = b.lo;
        for k in z..b.hi[2] {
            for j in y..b.hi[1] {
                let mut i = x;
                while i < b.hi[0] {
                    let slot = self.window.index([i, j, k]).unwrap();
                    let n = (b.hi[0] - i).min(8 - (slot & 7) as i32);
                    let mask = (u32::MAX >> (32 - 4 * n)) << (4 * (slot & 7));
                    if (self.words[slot / 8] ^ (mat * 0x11111111)) & mask != 0 {
                        return false;
                    }
                    i += n;
                }
            }
        }
        true
    }
    pub fn cover(&mut self, b: Bounds) {
        for z in b.lo[2]..b.hi[2] {
            for y in b.lo[1]..b.hi[1] {
                self.mark_row([b.lo[0], y, z], b.hi[0]);
            }
        }
    }
    pub fn uncover(&mut self, b: Bounds) {
        for z in b.lo[2]..b.hi[2] {
            for y in b.lo[1]..b.hi[1] {
                self.clear_row([b.lo[0], y, z], b.hi[0]);
            }
        }
    }
}

#[test]
fn world_props_opening_damage_and_wrapped_mask() {
    let window = TerrainWindow {
        origin: [8, 0, 0],
        dims: [16, 8, 8],
    };
    let mut words = vec![0x22222222; window.words()];
    let b = Bounds {
        lo: [13, 1, 1],
        hi: [21, 5, 5],
    };
    let cut = Bounds {
        lo: [16, 1, 1],
        hi: [18, 4, 5],
    };
    let mut pieces = vec![];
    b.subtract(cut, &mut pieces);
    let mut mask = Mask {
        window,
        words: &words,
        bits: vec![0; DIRECTORY],
    };
    for p in pieces {
        assert!(mask.intact(p, 2));
        mask.cover(p);
    }
    for x in 8..24 {
        let u = x % 16;
        let off = mask.bits[u / 8] as usize;
        assert_eq!(
            mask.bits[off + 2] & (1 << (8 + u % 8)) != 0,
            (13..21).contains(&x) && !(16..18).contains(&x)
        );
    }
    words[window.index([14, 2, 2]).unwrap() / 8] = 0;
    let mask = Mask {
        window,
        words: &words,
        bits: vec![0; DIRECTORY],
    };
    assert!(!mask.intact(b, 2));
    assert!(!mask.intact(cut, 2) || mask.bits.iter().all(|&x| x == 0));
}

#[test]
fn world_props_mark_row_respects_cap_and_clear_row_preserves_neighbors() {
    let window = TerrainWindow {
        origin: [0, 0, 0],
        dims: [1280, 192, 1280],
    };
    let mut mask = Mask {
        window,
        words: &[],
        bits: vec![0; DIRECTORY],
    };
    // Pre-fill bits right to `CAP - 16` so exactly one more 16-word brick fits.
    mask.bits.resize(CAP - 16, 0);
    mask.mark_row([0, 0, 0], 16);
    assert_eq!(mask.bits.len(), CAP);
    assert_ne!(mask.bits[0], 0);
    // Second brick `[8..16]` could not allocate past CAP.
    assert_eq!(mask.bits[1], 0);
    // Marking additional cells inside already-allocated brick 0 still works at CAP.
    mask.mark_row([0, 1, 0], 8);
    assert_eq!(mask.bits.len(), CAP);
    let addr = mask.bits[0] as usize;
    assert_eq!(mask.bits[addr] & 0xff, 0xff);
    assert_eq!((mask.bits[addr] >> 8) & 0xff, 0xff);
    // Clearing `[2..6]` on row y=0 preserves `[0..2]`, `[6..8]`, and row y=1.
    mask.clear_row([2, 0, 0], 6);
    assert_eq!(mask.bits[addr] & 0xff, 0b1100_0011);
    assert_eq!((mask.bits[addr] >> 8) & 0xff, 0xff);
}
