//! CPU-only A/B. The proposed representations never become game state.
//! Use scripts/assembly_bench.py to feed actual registered X-fast roles.
use std::{fs, hint::black_box, mem::size_of, time::Instant};
use voxel::{
    store::{Paletted, CS},
    topo::unit::{core_connectivity, CoreBufs, UnitVol},
    Generator, World,
};

type Point = [usize; 3];

fn sample(mut a: impl FnMut() -> u64, mut b: impl FnMut() -> u64, batch: usize) -> (f64, f64) {
    // Both sides consume the exact same workload and report the same digest.
    assert_eq!(a(), b());
    fn measure(f: &mut impl FnMut() -> u64, n: usize) -> f64 {
        let t = Instant::now();
        for _ in 0..n {
            black_box(f());
        }
        t.elapsed().as_secs_f64() * 1e6 / n as f64
    }
    let mut left = Vec::new();
    let mut right = Vec::new();
    for i in 0..12 {
        if i % 2 == 0 {
            left.push(measure(&mut a, batch));
            right.push(measure(&mut b, batch));
        } else {
            right.push(measure(&mut b, batch));
            left.push(measure(&mut a, batch));
        }
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        (v[5] + v[6]) / 2.0
    };
    (median(left), median(right))
}

fn random(seed: &mut u32, limit: usize) -> usize {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    ((*seed as u64) * (limit as u64) >> 32) as usize
}

// Uniform air and solid entries need no payload. Mixed entries store
// one occupancy bit per cell. Immutable role/finish data stays shared.
// A first cut materialises only the touched block. A 2³ block is already
// just one byte and cheaper inline than a pointer, so it has no index.
#[derive(Clone)]
struct Blocks<const B: usize> {
    dims: Point,
    index: Vec<u32>,
    data: Vec<u8>,
}
const AIR: u32 = u32::MAX;
const SOLID: u32 = u32::MAX - 1;

impl<const B: usize> Blocks<B> {
    fn new(v: &UnitVol) -> Self {
        let dims = [v.nx, v.ny, v.nz].map(|s| usize::from(s).div_ceil(B));
        let n = dims.iter().product::<usize>();
        let mut b = Self {
            dims,
            index: if B == 2 { vec![] } else { vec![AIR; n] },
            data: vec![],
        };
        for id in 0..n {
            let at = [
                (id % dims[0]) * B,
                (id / dims[0] % dims[1]) * B,
                (id / dims[0] / dims[1]) * B,
            ];
            let mut payload = [0u8; 64];
            let mut n = 0;
            for k in 0..B * B * B {
                let [x, y, z] = [at[0] + k % B, at[1] + (k / B) % B, at[2] + k / (B * B)];
                if x < v.nx as usize && y < v.ny as usize && z < v.nz as usize && v.get(x, y, z) {
                    payload[k / 8] |= 1 << (k % 8);
                    n += 1;
                }
            }
            if B == 2 {
                b.data.push(payload[0]);
                continue;
            }
            if n == 0 {
                continue;
            }
            if n == B * B * B {
                b.index[id] = SOLID;
                continue;
            }
            b.index[id] = b.data.len() as u32;
            b.data.extend_from_slice(&payload[..B * B * B / 8]);
        }
        b.data.shrink_to_fit();
        b
    }
    #[inline]
    fn address(&self, [x, y, z]: Point) -> (usize, usize) {
        let id = x / B + self.dims[0] * (y / B + self.dims[1] * (z / B));
        let bit = x % B + B * (y % B + B * (z % B));
        (id, bit)
    }
    #[inline]
    fn get(&self, p: Point) -> bool {
        let (id, bit) = self.address(p);
        if B == 2 {
            return self.data[id] & (1 << bit) != 0;
        }
        match self.index[id] {
            AIR => false,
            SOLID => true,
            off => self.data[off as usize + bit / 8] & (1 << (bit % 8)) != 0,
        }
    }
    fn dig(&mut self, p: Point) {
        let (id, bit) = self.address(p);
        if B == 2 {
            self.data[id] &= !(1 << bit);
            return;
        }
        let offset = &mut self.index[id];
        match *offset {
            AIR => return,
            SOLID => {
                *offset = self.data.len() as u32;
                self.data.resize(self.data.len() + B * B * B / 8, 255);
            }
            _ => {}
        }
        self.data[*offset as usize + bit / 8] &= !(1 << (bit % 8));
    }
    // Current motion, support and damage systems consume X-major bits. This
    // cost is separate from timed point reads, and packed rows are expanded
    // directly into native words, never tested cell by cell.
    fn native(&self, size: Point) -> UnitVol {
        let [nx, ny, nz] = size;
        let mut out = UnitVol::new(nx as u8, ny as u8, nz as u8);
        let w = out.words as usize;
        for z in 0..nz {
            for y in 0..ny {
                for x in (0..nx).step_by(B) {
                    let (id, bit) = self.address([x, y, z]);
                    let row = if B == 2 {
                        self.data[id] >> (bit % 8)
                    } else {
                        match self.index[id] {
                            AIR => continue,
                            SOLID => 255,
                            off => self.data[off as usize + bit / 8] >> (bit % 8),
                        }
                    };
                    out.cols[(z * ny + y) * w + x / 64] |=
                        (u64::from(row) & ((1 << B) - 1)) << (x % 64);
                }
            }
        }
        out
    }
    fn bytes(&self) -> usize {
        self.index.capacity() * 4 + self.data.capacity() + size_of::<Self>()
    }
}

fn body<const B: usize>(name: &str, dims: Point, mm: u16, raw: &[u8]) {
    let [nx, ny, nz] = dims;
    let mut dense = UnitVol::new(nx as u8, ny as u8, nz as u8);
    let coord = |i: usize| [i % nx, i / nx % ny, i / nx / ny];
    let mut occupied = vec![];
    let mut core = None;
    for (i, &role) in raw.iter().enumerate() {
        if role != 0 {
            let [x, y, z] = coord(i);
            dense.set(x, y, z, true);
            if role == 2 && core.is_none() {
                core = Some((x as u8, y as u8, z as u8));
            }
            occupied.push([x, y, z]);
        }
    }
    let mut blocks = Blocks::<B>::new(&dense);
    let core = core.unwrap();
    let mut seed = 8841;
    let points: Vec<_> = (0..131072)
        .map(|i| {
            if i % 2 == 0 {
                coord(random(&mut seed, raw.len()))
            } else {
                occupied[random(&mut seed, occupied.len())]
            }
        })
        .collect();
    assert_eq!(blocks.native(dims).cols, dense.cols);
    let mut cuts = Vec::new();
    let mut targets = occupied.clone();
    targets.retain(|p| p.map(|a| a as u8) != [core.0, core.1, core.2]);
    for _ in 0..128 {
        let i = random(&mut seed, targets.len());
        cuts.push(targets.swap_remove(i));
    }
    let mut control = dense.clone();
    let mut edited = blocks.clone();
    for &[x, y, z] in &cuts {
        control.set(x, y, z, false);
        edited.dig([x, y, z]);
    }
    assert_eq!(edited.native(dims).cols, control.cols);
    assert_eq!(dense.solid_count() - control.solid_count(), 128);
    for i in 0..raw.len() {
        let [x, y, z] = coord(i);
        assert_eq!(edited.get([x, y, z]), control.get(x, y, z));
    }
    blocks.data.shrink_to_fit();
    let mut native_scratch = CoreBufs::new();
    let mut mixed_scratch = CoreBufs::new();
    let (a, b) = sample(
        || {
            black_box(&points)
                .iter()
                .map(|&[x, y, z]| u64::from(dense.get(x, y, z)))
                .sum()
        },
        || {
            black_box(&points)
                .iter()
                .map(|&p| u64::from(blocks.get(p)))
                .sum()
        },
        2,
    );
    let scale = 1000.0 / points.len() as f64;
    let hits = if raw.len() > 1_000_000 { 1 } else { 8 };
    let (c, d) = sample(
        || {
            let mut body = black_box(&dense).clone();
            for &[x, y, z] in &cuts {
                body.set(x, y, z, false);
            }
            u64::from(core_connectivity(&body, &mut native_scratch, core, 1).attached)
        },
        || {
            let mut body = black_box(&blocks).clone();
            for &p in &cuts {
                body.dig(p);
            }
            u64::from(core_connectivity(&body.native(dims), &mut mixed_scratch, core, 1).attached)
        },
        hits,
    );
    let full = if B == 2 {
        blocks.data.iter().filter(|&&b| b == 255).count()
    } else {
        blocks.index.iter().filter(|&&b| b == SOLID).count()
    };
    println!(
        "body,{name},{mm},{B},{},{},{},{},{:.3},{:.3},{c:.3},{d:.3}",
        occupied.len(),
        full,
        dense.cols.capacity() * 8 + size_of::<UnitVol>(),
        blocks.bytes(),
        a * scale,
        b * scale
    );
}

fn bodies(root: &Path) {
    for line in fs::read_to_string(root.join("grids.txt")).unwrap().lines() {
        let mut fields = line.split_whitespace();
        let k = fields.next().unwrap();
        let mm = fields.next().unwrap().parse().unwrap();
        let dims: Point = std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
        let data = fs::read(root.join(format!("{k}.roles"))).unwrap();
        let raw = &data[..dims.iter().product()];
        body::<2>(k, dims, mm, raw);
        body::<4>(k, dims, mm, raw);
        body::<8>(k, dims, mm, raw);
    }
}

use std::path::Path;
// Terrain experiment. One 32³ chunk is 3.2 m at the current world pitch.
// Eight 1.6 m sectors refine independently, losslessly, down to 10 cm.
// Experimental nibble payload uses the same material index range (0..15)
// in all benchmark columns. Widening is deliberately not being timed.
#[derive(Clone)]
enum Octant {
    Uniform(u16),
    Data(Box<[u8; 2048]>),
}
#[derive(Clone)]
struct Octants {
    slices: [Octant; 8],
    digest: u64,
}
fn hash(i: usize, m: u16) -> u64 {
    if m == 0 {
        return 0;
    }
    let mut v = ((i as u64) << 16 | u64::from(m)).wrapping_add(0x9e3779b97f4a7c15);
    v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
    v ^ (v >> 31)
}
impl Octants {
    fn from(p: &Paletted) -> Self {
        let slices = std::array::from_fn(|i| {
            let x = (i % 2) * 16;
            let z = (i / 2 % 2) * 16;
            let y = (i / 4) * 16;
            let first = p.get(x, y, z);
            let mut uniform = true;
            let mut data = [0u8; 2048];
            for j in 0..4096 {
                let m = p.get(x + j % 16, y + j / 256, z + j / 16 % 16);
                assert!(m < 16);
                uniform &= m == first;
                data[j / 2] |= (m as u8) << ((j % 2) * 4);
            }
            if uniform {
                Octant::Uniform(first)
            } else {
                Octant::Data(Box::new(data))
            }
        });
        Self {
            slices,
            digest: p.content_hash(),
        }
    }
    #[inline]
    fn address([x, y, z]: Point) -> (usize, usize) {
        (
            (y / 16) * 4 + (z / 16) * 2 + x / 16,
            (y % 16) * 256 + (z % 16) * 16 + x % 16,
        )
    }
    #[inline]
    fn get(&self, p: Point) -> u16 {
        let (i, j) = Self::address(p);
        match &self.slices[i] {
            Octant::Uniform(m) => *m,
            Octant::Data(bytes) => u16::from((bytes[j / 2] >> ((j % 2) * 4)) & 15),
        }
    }
    fn set(&mut self, p: Point, m: u16) {
        assert!(m < 16);
        let before = self.get(p);
        if before == m {
            return;
        }
        let (i, j) = Self::address(p);
        let [x, y, z] = p;
        self.digest ^= hash((y * 32 + z) * 32 + x, before) ^ hash((y * 32 + z) * 32 + x, m);
        if let Octant::Uniform(old) = self.slices[i] {
            self.slices[i] = Octant::Data(Box::new([old as u8 * 17; 2048]));
        }
        let Octant::Data(data) = &mut self.slices[i] else {
            unreachable!()
        };
        let shift = (j % 2) * 4;
        data[j / 2] = (data[j / 2] & !(15 << shift)) | ((m as u8) << shift);
    }
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + 2048
                * self
                    .slices
                    .iter()
                    .filter(|s| matches!(s, Octant::Data(_)))
                    .count()
    }
}

#[derive(Clone, Copy)]
struct Earth {
    relief: bool,
    certify: bool,
}
impl Generator for Earth {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        let top = if self.relief {
            118 + (x / 5 + z / 7) % 13
        } else {
            128
        };
        if y >= top {
            0
        } else if y == top - 1 {
            7
        } else {
            1
        }
    }
    fn uniform_box(&self, _: [u32; 3], max: [u32; 3]) -> Option<u16> {
        (self.certify && max[1] <= if self.relief { 117 } else { 127 }).then_some(1)
    }
}

fn terrain(relief: bool) {
    let label = if relief { "surface" } else { "deep" };
    let mut w = World::new(
        160,
        160,
        160,
        4096,
        Box::new(Earth {
            relief,
            certify: true,
        }),
    );
    let y = if relief { 96 } else { 32 };
    let ci = w.chunk_of(64, y, 64).unwrap();
    let mut p = w.build_chunk(ci);
    let mut oct = Octants::from(&p);
    let mut seed = 8841;
    let points: Vec<_> = (0..131072)
        .map(|_| std::array::from_fn(|_| random(&mut seed, 32)))
        .collect();
    // Every edit must be a mutation. Sampling the read probes directly
    // would include air, duplicates and material removed by earlier phases.
    let mut targets: Vec<_> = (0..32 * 32 * 32)
        .map(|i| [i % 32, (i / 32) % 32, i / 1024])
        .filter(|&[x, h, z]| p.get(x, h, z) != 0)
        .collect();
    let changes: Vec<_> = (0..4096 + 128)
        .map(|_| {
            let i = random(&mut seed, targets.len());
            targets.swap_remove(i)
        })
        .collect();
    let mut phase = 0;
    for edits in [0, 1, 128, 4096] {
        for &q in &changes[phase..edits] {
            let [x, h, z] = q;
            p.set(x, h, z, 0);
            oct.set(q, 0);
        }
        phase = edits;
        assert_eq!(p.content_hash(), oct.digest);
        for i in 0..32 * 32 * 32 {
            let [x, h, z] = [i % 32, i / 1024, i / 32 % 32];
            assert_eq!(p.get(x, h, z), oct.get([x, h, z]));
        }
        let (a, b) = sample(
            || {
                black_box(&points)
                    .iter()
                    .map(|&[x, h, z]| u64::from(p.get(x, h, z)))
                    .sum()
            },
            || {
                black_box(&points)
                    .iter()
                    .map(|&q| u64::from(oct.get(q)))
                    .sum()
            },
            2,
        );
        let (c, d) = sample(
            || {
                let mut m = black_box(&p).clone();
                for &[x, h, z] in &changes[4096..] {
                    m.set(x, h, z, 0);
                }
                let h = m.content_hash();
                black_box(m);
                h
            },
            || {
                let mut m = black_box(&oct).clone();
                for &q in &changes[4096..] {
                    m.set(q, 0);
                }
                let h = m.digest;
                black_box(m);
                h
            },
            500,
        );
        let scale = 1000.0 / points.len() as f64;
        println!(
            "terrain,{label},{edits},{},{},{:.3},{:.3},{c:.3},{d:.3}",
            size_of::<Paletted>() + p.bytes(),
            oct.bytes(),
            a * scale,
            b * scale
        );
    }
    // Prove a completely cold ten-metre block, then make the first cell
    // accessible through the normal queued edit path, including a chunk seam.
    if !relief {
        let lo = [16, 12, 16];
        let hi = [116, 112, 116];
        assert_eq!(w.uniform_box(lo, hi), Some(1));
        assert_eq!(w.diff_bytes(), 0);
        for x in [63, 64, 65] {
            w.queue_dig(x, 70, 64);
        }
        while w.has_pending_edits() {
            w.flush();
        }
        assert_eq!(w.uniform_box(lo, hi), None);
        assert_eq!(w.touched_chunks(), 2);
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let solid = !(y == 70 && z == 64 && (63..=65).contains(&x));
                    assert_eq!(w.material(x, y, z), u16::from(solid));
                    assert_eq!(w.solid(x, y, z), solid);
                }
            }
        }
        println!(
            "ten_metres,1000000,3,{},{}",
            w.touched_chunks(),
            w.diff_bytes()
        );
    }
    let old = World::new(
        160,
        160,
        160,
        4096,
        Box::new(Earth {
            relief,
            certify: false,
        }),
    );
    let template = old.build_chunk(old.chunk_of(64, 0, 64).unwrap());
    assert_eq!(
        old.build_chunk(ci).content_hash(),
        w.build_chunk(ci).content_hash()
    );
    // Isolate the first real materialisation. Control explicitly withholds
    // uniformity proof. Candidate can reuse a pristine uniform material.
    let finish = |mut p: Paletted| {
        p.set(9, 8, 7, 0);
        let h = p.content_hash();
        black_box(p);
        h
    };
    let (a, b) = sample(
        || finish(old.build_chunk(black_box(ci))),
        || {
            let lo = black_box([64, y, 64]);
            if w.uniform_box(lo, lo.map(|v| v + CS as u32)) == Some(1) {
                finish(template.clone())
            } else {
                finish(w.build_chunk(ci))
            }
        },
        8,
    );
    let (c, d) = sample(
        || finish(old.build_chunk(black_box(ci))),
        || finish(w.build_chunk(black_box(ci))),
        8,
    );
    println!("expand,{label},{a:.3},{b:.3},{c:.3},{d:.3}");
}

fn main() {
    assert_eq!(
        voxel::unit::WORLD_MM,
        100,
        "update sample distances for this pitch"
    );
    let root = std::env::args_os()
        .nth(1)
        .expect("folder containing grids.txt and *.roles");
    bodies(Path::new(&root));
    terrain(false);
    terrain(true);
}
