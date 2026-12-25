//! Offline occupancy experiment. No renderer or changes to the source map.
//! Use --client to check the real replica instead of a prototype.
//! Usage: landscape-budget MAP.ron [--ticks N] [--expect-state HEX] [--compare] [--reads] [--client]
//! Always keep the real dense volume for an exact comparison. A kilometre map needs
//! a large host. The extra space reported below excludes allocator and Arc headers.
use modding::{
    explosion::ExplosionConfig,
    range::{RangeEditor, RangeLayout},
};
use sim_core::blast::{BlastRange, FLOOR};
use std::mem::size_of;
use std::sync::Arc;
use std::time::Instant;

const MAX_FLAT_READS_BYTES: u64 = 4 * 1024 * 1024 * 1024;

type Tile<const T: usize> = [[u64; T]; T];

/// The stable logical address is a 64-bit X word, Y, Z. A leaf spans one
/// word across X, T rows in Y and T lines in Z. Identical air, solid and
/// truncated boundary tiles have a single backing allocation apiece.
#[derive(Clone)]
struct Pages<const T: usize> {
    wx: usize,
    ny: usize,
    nz: usize,
    leaves: Vec<Arc<Tile<T>>>,
    mixed: usize,
    detached: usize,
}

impl<const T: usize> Pages<T> {
    fn build([nx, ny, nz]: [usize; 3], mut word_at: impl FnMut(usize, usize, usize) -> u64) -> Self {
        let wx = nx.div_ceil(64);
        assert!(nx > 0 && ny > 0 && nz > 0 && T > 0);
        let mut leaves = Vec::with_capacity(ny.div_ceil(T) * nz.div_ceil(T) * wx);
        let mut scratch = vec![[[0; T]; T]; wx];
        let tail = u64::MAX >> ((64 - nx % 64) % 64);
        let air = Arc::new([[0; T]; T]);
        let rock = Arc::new([[u64::MAX; T]; T]);
        let last = Arc::new([[tail; T]; T]);
        let mut mixed = 0;
        for y in (0..ny).step_by(T) {
            for z in (0..nz).step_by(T) {
                let h = T.min(ny - y);
                let d = T.min(nz - z);
                // Only valid entries are ever queried. Repeat the last real
                // row/line into padding so boundary slabs can still be uniform.
                for dy in 0..T {
                    let sy = y + dy.min(h - 1);
                    for dz in 0..T {
                        let sz = z + dz.min(d - 1);
                        for (xw, dst) in scratch.iter_mut().enumerate() {
                            dst[dy][dz] = word_at(xw, sy, sz);
                        }
                    }
                }
                for tile in &scratch {
                    let p = if tile == air.as_ref() {
                        air.clone()
                    } else if tile == rock.as_ref() {
                        rock.clone()
                    } else if tile == last.as_ref() {
                        last.clone()
                    } else {
                        mixed += 1;
                        Arc::new(*tile)
                    };
                    leaves.push(p);
                }
            }
        }
        Self {
            wx,
            ny,
            nz,
            leaves,
            mixed,
            detached: 0,
        }
    }

    #[cfg(test)]
    fn new([nx, ny, nz]: [usize; 3], words: &[u64]) -> Self {
        let wx = nx.div_ceil(64);
        assert_eq!(words.len(), wx * ny * nz);
        Self::build([nx, ny, nz], |xw, y, z| words[(y * nz + z) * wx + xw])
    }

    fn from_range(range: &BlastRange) -> Self {
        let size = range.size().map(|n| n as usize);
        Self::build(size, |xw, y, z| {
            range.world.occupancy_word(xw as u32, y as u32, z as u32)
        })
    }

    #[inline]
    fn id(&self, xw: usize, y: usize, z: usize) -> usize {
        ((y / T) * self.nz.div_ceil(T) + z / T) * self.wx + xw
    }

    #[inline]
    fn word(&self, xw: usize, y: usize, z: usize) -> u64 {
        self.leaves[self.id(xw, y, z)][y % T][z % T]
    }

    fn set(&mut self, x: usize, y: usize, z: usize, solid: bool) {
        let id = self.id(x / 64, y, z);
        let p = &mut self.leaves[id];
        let mask = 1u64 << (x % 64);
        if (p[y % T][z % T] & mask != 0) != solid {
            if Arc::strong_count(p) > 1 {
                self.detached += 1;
            }
            Arc::make_mut(p)[y % T][z % T] ^= mask;
        }
    }

    #[cfg(test)]
    fn verify(&self, words: &[u64]) {
        for (row, line) in words.chunks_exact(self.wx).enumerate() {
            for (xw, &word) in line.iter().enumerate() {
                let (y, z) = (row / self.nz, row % self.nz);
                assert_eq!(self.word(xw, y, z), word, "word {xw}, y {y}, z {z}");
            }
        }
    }

    fn verify_range(&self, range: &BlastRange) -> u64 {
        let mut checked = 0u64;
        for y in 0..self.ny {
            for z in 0..self.nz {
                for xw in 0..self.wx {
                    assert_eq!(
                        self.word(xw, y, z),
                        range.world.occupancy_word(xw as u32, y as u32, z as u32),
                        "word {xw}, y {y}, z {z}"
                    );
                }
                checked += self.wx as u64;
            }
        }
        checked
    }

    fn table_bytes(&self) -> usize {
        self.leaves.capacity() * size_of::<Arc<Tile<T>>>()
    }
}

fn probe<const T: usize>(range: &BlastRange) -> Pages<T> {
    let now = Instant::now();
    let map = Pages::<T>::from_range(range);
    let elapsed = now.elapsed().as_millis();
    let checked = map.verify_range(range);
    let table = map.table_bytes();
    let payload = (map.mixed + 3) * size_of::<Tile<T>>();
    println!(
        "tile={T} pages={} mixed={} page_table={table} payload_bound={payload} build_ms={elapsed} checked_words={checked}",
        map.leaves.len(),
        map.mixed,
    );
    map
}

/// Timings are directional. These loops model *address patterns*, and
/// exclude generating coordinates, classifying geometry or uploading it.
fn measure(name: &str, queries: usize, dense: impl Fn() -> u64, paged: impl Fn() -> u64) {
    use std::hint::black_box;
    let mut durations = [[0u128; 7]; 2];
    let expected = dense();
    assert_eq!(paged(), expected);
    for pass in 0..7 {
        for offset in 0..2 {
            let code = (pass + offset) % 2;
            let now = Instant::now();
            let checksum = if code == 0 {
                black_box(dense())
            } else {
                black_box(paged())
            };
            durations[code][pass] = now.elapsed().as_nanos();
            assert_eq!(checksum, expected);
        }
    }
    durations
        .iter_mut()
        .for_each(|values| values.sort_unstable());
    println!(
        "pattern={name} queries={queries} dense_ns={} paged_ns={} checksum={expected:016x}",
        durations[0][3], durations[1][3]
    );
}

fn access<const T: usize>(size: [usize; 3], ground: usize, bits: &[u64], pages: &Pages<T>) {
    let [nx, ny, nz] = size;
    let y = ground.min(ny - 1);
    let wx = nx.div_ceil(64);
    let flat = |x, y, z| bits[(y * nz + z) * wx + x];
    let page = |x, y, z| pages.word(x, y, z);
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut pick = |limit: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((seed >> 32) as usize) % limit
    };
    // Two monomorphised inner loops. No function pointer per word.
    macro_rules! time_pattern {
        ($name:literal,$queries:expr,|$fetch:ident|$sample:block) => {
            measure(
                $name,
                $queries,
                || {
                    let $fetch = flat;
                    $sample
                },
                || {
                    let $fetch = page;
                    $sample
                },
            )
        };
    }
    time_pattern!("plane", wx * nz, |fetch| {
        let mut acc = 0u64;
        for z in 0..nz {
            for x in 0..wx {
                acc = acc.wrapping_add(fetch(x, y, z));
            }
        }
        acc
    });
    let requests: Vec<_> = (0..1 << 20)
        .map(|_| (pick(wx), pick(ny), pick(nz)))
        .collect();
    time_pattern!("random", requests.len(), |fetch| {
        requests
            .iter()
            .fold(0u64, |acc, &(x, y, z)| acc.wrapping_add(fetch(x, y, z)))
    });
    // The mesher handles a 62-voxel chunk plus a one-voxel halo.
    // Time only interior chunks, each output assembled from two neighbours.
    if nx < 128 || ny < 128 || nz < 128 {
        return;
    }
    let interior = |dim: usize| (dim - 63) / 62;
    let cy = (y / 62).clamp(1, interior(ny));
    let regions: Vec<_> = (0..512)
        .map(|_| {
            let x = (1 + pick(interior(nx))) * 62 - 1;
            let z = (1 + pick(interior(nz))) * 62 - 1;
            (x / 64, x % 64, z)
        })
        .collect();
    time_pattern!("mesh", regions.len() * 4096, |fetch| {
        let mut acc = 0u64;
        for &(x, shift, z) in &regions {
            for yi in cy * 62 - 1..cy * 62 + 63 {
                for zi in z..z + 64 {
                    let row = (fetch(x, yi, zi) >> shift) | (fetch(x + 1, yi, zi) << (64 - shift));
                    acc = acc.wrapping_add(row);
                }
            }
        }
        acc
    });
}

fn replay<const T: usize>(base: &Pages<T>, range: &mut BlastRange, ticks: u32) -> u64 {
    let start = Instant::now();
    let mut mirror = base.clone();
    let fork = start.elapsed().as_micros();
    let mut edits = 0usize;
    let mut ns = 0u128;
    for _ in 0..ticks {
        range.step();
        // This is the ordered journal consumed by export_published_frame.
        let batch = range.world.edits();
        let now = Instant::now();
        for e in batch {
            mirror.set(e.x as usize, e.y as usize, e.z as usize, e.mat != 0);
        }
        ns += now.elapsed().as_nanos();
        edits += batch.len();
        // Multiple edits may share a word within this tick. Check after the
        // full batch, including unaffected bits of every edited word.
        for e in batch {
            let (xw, y, z) = (e.x as usize / 64, e.y as usize, e.z as usize);
            assert_eq!(
                mirror.word(xw, y, z),
                range.world.occupancy_word(xw as u32, e.y, e.z)
            );
        }
    }
    let checked = mirror.verify_range(range);
    let pages_copied = mirror.detached;
    let copy_bytes = pages_copied * size_of::<Tile<T>>();
    let hash = range.state_hash();
    println!("ticks={ticks} edits={edits} clone_us={fork} update_ns={ns} detached={pages_copied} copy_bytes={copy_bytes} table_bytes={} checked_words={checked} state={hash:016x}",
             mirror.table_bytes());
    hash
}

/// Exercise the actual publication protocol. Never call bits() on the
/// authoritative world or replica here: that would materialise a flat export.
fn client(range: &mut BlastRange, ticks: u32) -> Result<u64, String> {
    use sim_core::blast::published_frame::PublishedSimFrame;
    let start = Instant::now();
    let mut reader = range.build_replica()?;
    let initial = reader.world.private_bit_bytes();
    let initial_total = reader.world.bit_bytes();
    println!(
        "reader_bytes={initial} reader_total_bytes={initial_total} sim_bytes={} boot_us={}",
        range.world.bit_bytes(),
        start.elapsed().as_micros()
    );
    let mut frame = PublishedSimFrame::new();
    let mut edited = 0usize;
    let mut apply_ns = 0;
    for _ in 0..ticks {
        range.step();
        range.export_published_frame_for_epoch(1, &mut frame);
        let now = Instant::now();
        reader.apply_published_frame(&mut frame);
        apply_ns += now.elapsed().as_nanos();
        if reader.tick != range.tick {
            return Err(format!("reader tick {} vs {}", reader.tick, range.tick));
        }
        for e in range.world.edits() {
            let at = |s: &BlastRange| {
                (
                    s.world.occupancy_word(e.x / 64, e.y, e.z),
                    s.world.column_ceiling(e.x, e.z),
                    s.world.material(e.x, e.y, e.z),
                )
            };
            if at(range) != at(&reader) {
                return Err(format!(
                    "tick {} at {:?}, reader {:?}, sim {:?}",
                    range.tick,
                    [e.x, e.y, e.z],
                    at(&reader),
                    at(range)
                ));
            }
            edited += 1;
        }
    }
    let start = Instant::now();
    let [nx, ny, nz] = range.size();
    let wx = nx.div_ceil(64);
    let mut checked = 0u64;
    for y in 0..ny {
        for z in 0..nz {
            for xw in 0..wx {
                if reader.world.occupancy_word(xw, y, z) != range.world.occupancy_word(xw, y, z) {
                    return Err(format!("word mismatch at {xw} {y} {z} after {ticks} steps"));
                }
            }
            checked += wx as u64;
        }
    }
    let verify_us = start.elapsed().as_micros();
    for z in 0..nz {
        for x in 0..nx {
            if reader.world.column_ceiling(x, z) != range.world.column_ceiling(x, z) {
                return Err(format!("height mismatch at {x} {z} after {ticks} steps"));
            }
        }
    }
    let hash = range.state_hash();
    println!(
        "reader ticks={ticks} edits={edited} checked_words={checked} checked_heights={} verify_words_us={verify_us} apply_ns={apply_ns} end_bytes={} end_total_bytes={} state={hash:016x}",
        u64::from(nx) * u64::from(nz),
        reader.world.private_bit_bytes(),
        reader.world.bit_bytes(),
    );
    Ok(hash)
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or(
        "usage: landscape-budget MAP.ron [--ticks N] [--expect-state HEX] [--compare] [--reads] [--client]",
    )?;
    let mut verify_client = false;
    let mut compare = false;
    let mut reads = false;
    let mut expected = None;
    let mut ticks = 0;
    while let Some(a) = args.next() {
        if a == "--ticks" {
            ticks = args
                .next()
                .ok_or("missing tick count")?
                .to_string_lossy()
                .parse::<u32>()?;
        } else if a == "--client" {
            verify_client = true;
        } else if a == "--reads" {
            reads = true;
        } else if a == "--expect-state" {
            let hash = args.next().ok_or("missing hexadecimal state hash")?;
            expected = Some(u64::from_str_radix(&hash.to_string_lossy(), 16)?);
        } else if a == "--compare" {
            compare = true;
        } else {
            return Err("unexpected option".into());
        }
    }
    if verify_client && (compare || reads) {
        return Err("--client tests the real reader. Run --reads or --compare separately.".into());
    }
    if ticks == 0 && expected.is_some() {
        return Err("--expect-state requires --ticks N, N > 0".into());
    }
    println!("foundry={}", cfg!(feature = "foundry"));
    let raw = RangeLayout::from_ron(&std::fs::read_to_string(path)?)?;
    let editor = RangeEditor::from_ron(include_str!("../../../../data/range-editor.ron"))?;
    let ground = raw.ground_level.max(FLOOR + editor.subsoil_units);
    let layout = raw.with_ground_level(ground)?;
    let config = ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron"))?;
    let mut sim = BlastRange::with_layout(config, layout)?;
    if ticks > 0 {
        if !sim.set_ai_vs_ai(true) {
            return Err("use a two-sided battle scene for --ticks".into());
        }
        sim.start_battle()?;
        sim.set_physics_workers(2);
        sim.set_navigation_workers(2);
    }
    let [nx, ny, nz] = sim.size();
    let size = [nx as usize, ny as usize, nz as usize];
    let dense_bytes = u64::from(nx.div_ceil(64))
        .checked_mul(u64::from(ny))
        .and_then(|w| w.checked_mul(u64::from(nz)))
        .and_then(|w| w.checked_mul(size_of::<u64>() as u64))
        .ok_or("dense occupancy byte count overflows u64")?;
    println!(
        "width={} height={} depth={} dense_bytes={} sim_bytes={}",
        size[0],
        size[1],
        size[2],
        dense_bytes,
        sim.world.bit_bytes(),
    );
    if verify_client {
        let hash = client(&mut sim, ticks)?;
        if let Some(expected) = expected {
            if hash != expected {
                return Err(format!("expected {expected:016x}, replayed {hash:016x}").into());
            }
        }
        return Ok(());
    }
    if compare {
        drop(probe::<8>(&sim));
        drop(probe::<32>(&sim));
    }
    let base = probe::<16>(&sim);
    if reads {
        if dense_bytes > MAX_FLAT_READS_BYTES {
            return Err(format!(
                "--reads flat slice benchmark requires {dense_bytes} bytes (> {MAX_FLAT_READS_BYTES}); omit --reads or run --client"
            )
            .into());
        }
        let bits = sim.world.bits();
        access(size, sim.ground_level().max(0) as usize, bits, &base);
    }
    if ticks > 0 {
        let hash = replay(&base, &mut sim, ticks);
        if let Some(expected) = expected {
            if hash != expected {
                return Err(format!("expected {expected:016x}, replayed {hash:016x}. Check map, tick count, Foundry feature and battle settings.").into());
            }
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    run()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_patterns_cover_interior_chunks_and_clamped_height() {
        let size = [217, 134, 194];
        let dense: Vec<_> = (0..4 * size[1] * size[2])
            .map(|k| (k as u64).wrapping_mul(0x9e3779b97f4a7c15))
            .collect();
        access(size, 999, &dense, &Pages::<16>::new(size, &dense));
    }
    #[test]
    fn complete_and_partial_pages_match_each_word() {
        for [x, y, z] in [
            [1usize, 1, 1],
            [16, 8, 7],
            [64, 9, 13],
            [71, 11, 23],
            [257, 46, 16],
        ] {
            let size = [x, y, z];
            let mut dense: Vec<u64> = (0..x.div_ceil(64) * y * z)
                .map(|i| (i as u64).wrapping_mul(0x9e3779b97f4a7c15))
                .collect();
            for row in dense.chunks_exact_mut(x.div_ceil(64)) {
                *row.last_mut().unwrap() &= u64::MAX >> ((64 - x % 64) % 64);
            }
            let pages = Pages::<8>::new(size, &dense);
            pages.verify(&dense);
        }
    }
    #[test]
    fn editing_edge_air_and_solid_does_not_mutate_shared_pages() {
        let mut dense = vec![0; 8 * 8 * 3];
        for row in dense.chunks_exact_mut(3) {
            row[0] = u64::MAX;
            row[2] = 15;
        }
        let base = Pages::<4>::new([132, 8, 8], &dense);
        assert_eq!(base.mixed, 0);
        let mut copy = base.clone();
        copy.set(63, 0, 0, false);
        copy.set(62, 0, 0, false);
        copy.set(70, 0, 0, true);
        copy.set(131, 7, 7, false);
        copy.set(131, 7, 7, false);
        assert_eq!(copy.detached, 3);
        base.verify(&dense);
        dense[0] &= !(3 << 62);
        dense[1] = 1 << 6;
        *dense.last_mut().unwrap() = 7;
        copy.verify(&dense);
    }

    #[test]
    fn from_range_streams_paged_occupancy_and_reports_cow_private_bytes() {
        let mut raw =
            RangeLayout::from_ron(include_str!("../../../../data/range-cover.ron")).unwrap();
        // 10 * 352 * 640 * 8 = 18,022,400 B > 16 MiB paged threshold, preserving range-cover bounds.
        raw.size = [640, 352, 640];
        let editor =
            RangeEditor::from_ron(include_str!("../../../../data/range-editor.ron")).unwrap();
        let ground = raw.ground_level.max(FLOOR + editor.subsoil_units);
        let layout = raw.with_ground_level(ground).unwrap();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron")).unwrap();
        let sim = BlastRange::with_layout(config, layout).unwrap();
        let before = sim.world.bit_bytes();
        assert!(before < 2 * 1024 * 1024);
        let [nx, ny, nz] = sim.size();
        let pages = Pages::<16>::from_range(&sim);
        assert_eq!(
            pages.verify_range(&sim),
            u64::from(nx.div_ceil(64)) * u64::from(ny) * u64::from(nz)
        );
        assert_eq!(
            sim.world.bit_bytes(),
            before,
            "from_range/verify_range must not materialize sim.world.bits()"
        );
        let replica = sim.build_replica().unwrap();
        assert!(replica.world.private_bit_bytes() < 64 * 1024);
    }
}
