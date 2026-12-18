//! Explicit timing only. Both worlds use the real range heightfield generator.
//! The control merely withholds the certificate during first materialisation.
use super::super::RangeTerrain;
use modding::range::RangeLayout;
use std::time::Instant;
use voxel::{Generator, World};

struct Ground(RangeTerrain, bool);
impl Generator for Ground {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        self.0.material(x, y, z)
    }
    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        self.0.column(x, z, y0, out)
    }
    fn batches_columns(&self) -> bool {
        self.0.batches_columns()
    }
    fn uniform_box(&self, lo: [u32; 3], hi: [u32; 3]) -> Option<u16> {
        self.0.uniform_box(lo, hi)
    }
    fn uniform_chunk(&self, lo: [u32; 3], hi: [u32; 3]) -> Option<u16> {
        self.1.then(|| self.0.uniform_chunk(lo, hi)).flatten()
    }
}

fn batch(world: &mut World, height: u32, digs: u32) -> u128 {
    let start = Instant::now();
    for z in 0..8 {
        for x in 0..8 {
            for j in 0..digs {
                world.queue_dig(32 * x + 4 + (j % 8), height, 32 * z + 4 + (j / 8));
            }
        }
    }
    while world.has_pending_edits() {
        world.flush();
    }
    start.elapsed().as_nanos()
}

fn run(layout: &RangeLayout, certified: bool) -> ([u128; 3], Vec<u8>) {
    let ground = Ground(RangeTerrain::new(false, Some(layout.clone())), certified);
    let mut w = World::new(256, 128, 256, 8192, Box::new(ground));
    assert_eq!(w.diff_bytes(), 0);
    // Warm up the identical allocator and fingerprint code outside timing.
    let warmup = w.chunk_of(128, 0, 128).unwrap();
    std::hint::black_box(w.build_chunk(warmup));
    let cold = batch(&mut w, 53, 1);
    assert_eq!(w.touched_chunks(), 64);
    let hot = batch(&mut w, 54, 64);
    assert_eq!(w.touched_chunks(), 64);
    let surface = batch(&mut w, 79, 1);
    assert_eq!(w.touched_chunks(), 128);
    for y in [53, 54, 79] {
        assert!(!w.solid(132, y, 132));
        assert_eq!(w.material(132, y, 132), 0);
        assert!(w.solid(131, y, 131));
    }
    let mut b = fx::blob::Blob::new();
    w.save(&mut b);
    ([cold, hot, surface], b.v)
}

#[test]
#[ignore = "manual paired timing on an idle host"]
fn time_real_range_digs() {
    let layout = RangeLayout::from_ron(include_str!(
        "../../../data/asset-studio/fleet/meridian/scene.ron"
    ))
    .unwrap();
    let mut results = [
        [Vec::new(), Vec::new(), Vec::new()],
        [Vec::new(), Vec::new(), Vec::new()],
    ];
    for i in 0..18 {
        let c = i % 2;
        let (first, a) = run(&layout, c == 1);
        let (second, b) = run(&layout, c == 0);
        assert_eq!(a, b, "material change in sample {i}");
        if i >= 2 {
            for j in 0..3 {
                results[c][j].push(first[j]);
                results[1 - c][j].push(second[j]);
            }
        }
    }
    for (j, key) in ["deep64", "hot4096", "surface64"].into_iter().enumerate() {
        for (c, data) in results.iter_mut().enumerate() {
            let row = &mut data[j];
            row.sort_unstable();
            println!(
                "ground,{key},{c},{},{},{}",
                row[4],
                (row[7] + row[8]) / 2,
                row[11]
            );
        }
    }
}
