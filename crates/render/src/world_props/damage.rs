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
        while x < end && self.bits.len() <= CAP {
            let u = x as u32 % nx;
            let brick = ((u >> 3) + (nx >> 3) * ((v >> 3) + (ny >> 3) * (w >> 3))) as usize;
            if self.bits[brick] == 0 {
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
