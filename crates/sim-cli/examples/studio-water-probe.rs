//! Headless Studio water acceptance. No scenario edits, RNG or custom forces.
//! studio-water-probe [--scene] MAP.ron [--window X Z WIDTH DEPTH] [--ticks 300]
//! XZ in dm, max exclusive. Default window covers the authored water seeds.
//! Positive net_out moves free liquid + pore water from window to remainder.
//! Bounds differ only by unlocated vapour. Surface = top liquid cell per XZ
//! with an air voxel above it in the static world. Levels are in dm.
//! lost/gained compare open XZ columns against tick 0. runs_over_air counts
//! unsupported runs (includes valid falling liquid). Both are diagnostics.
//! A nonzero exit means invalid input, drift or failed save/restore.
use fx::blob::Blob;
use modding::{
    explosion::ExplosionConfig,
    range::{RangeEditor, RangeLayout},
    water::MATERIAL,
};
use sim_core::blast::{BlastRange, SnapshotLimits, FLOOR};
use std::{
    collections::BTreeMap, env, fs, path::PathBuf, process::ExitCode, time::Instant,
};

type Window = [u32; 4]; // low x,z then high x,z
const USAGE: &str = "studio-water-probe [--scene] MAP.ron [--window X Z WIDTH DEPTH] [--ticks N]";

fn options() -> Result<(PathBuf, Option<Window>, u32), String> {
    let mut args = env::args_os().skip(1);
    let (mut scene, mut window, mut ticks) = (None, None, None);
    while let Some(key) = args.next() {
        let mut number = || args.next().and_then(|s| s.to_str()?.parse::<u32>().ok()).ok_or(USAGE);
        if key == "--window" && window.is_none() {
            let (x, z, w, d) = (number()?, number()?, number()?, number()?);
            if w == 0 || d == 0 {
                return Err("empty window".into());
            }
            window = Some([x, z, x.checked_add(w).ok_or(USAGE)?, z.checked_add(d).ok_or(USAGE)?]);
        } else if key == "--ticks" && ticks.is_none() {
            ticks = Some(number()?);
        } else if key == "--scene" && scene.is_none() {
            scene = Some(PathBuf::from(args.next().ok_or(USAGE)?));
        } else if scene.is_none() && !key.to_string_lossy().starts_with('-') {
            scene = Some(PathBuf::from(key));
        } else {
            return Err(USAGE.into());
        }
    }
    let n = ticks.unwrap_or(300);
    if n == 0 {
        return Err("expected at least one tick".into());
    }
    Ok((scene.ok_or(USAGE)?, window, n))
}

fn outside([x, z, u, w]: Window, [a, b]: [u32; 2]) -> usize {
    usize::from(a < x || b < z || a >= u || b >= w)
}

#[derive(Default)]
struct Region {
    liquid: u64,
    pore: u64,
    cells: usize,
    over_air: usize,
    covered: usize,
    partial: usize,
    open: Vec<[u32; 2]>,
    // Physical top height in units_per_voxel per dm, with pressure capped.
    levels: BTreeMap<u64, usize>,
}

impl Region {
    fn mass(&self) -> i128 {
        i128::from(self.liquid) + i128::from(self.pore)
    }

    fn describe(&self, name: &str, start: &Self, unit: u32) {
        let (lost, gained) = open_changes(&start.open, &self.open);
        let mut ranks = [0; 5];
        let mut seen = 0;
        for (&y, &n) in &self.levels {
            for (i, q) in [0, 10, 50, 90, 100].into_iter().enumerate() {
                let k = (self.open.len()-1)*q/100;
                if (seen..seen+n).contains(&k) {
                    ranks[i] = y;
                }
            }
            seen += n;
        }
        let heights = if self.open.is_empty() {
            "dry".to_owned()
        } else {
            ranks.map(|y| format!("{:.3}", y as f64 / f64::from(unit))).join("/")
        };
        println!("  {name} liquid={} pore={} cells={} open_dm2={} lost={} gained={} \
                  covered={} partial_top={} runs_over_air={} y_dm_min_p10_p50_p90_max={heights}",
                 self.liquid, self.pore, self.cells, self.open.len(), lost, gained,
                 self.covered, self.partial, self.over_air);
    }
}

// Merge just the occupied XZ columns. Cost is independent of map area.
fn open_changes(a: &[[u32; 2]], b: &[[u32; 2]]) -> (usize, usize) {
    let (mut i, mut j, mut common) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        let (p, q) = (a[i], b[j]);
        common += usize::from(p == q);
        i += usize::from(p <= q);
        j += usize::from(q <= p);
    }
    (a.len()-common, b.len()-common)
}

fn measure(sim: &BlastRange, window: Window) -> Result<[Region; 2], String> {
    let stats = sim.water.stats();
    let mut parts = [Region::default(), Region::default()];
    let unit = sim.water.tuning.units_per_voxel;
    // The public sparse iterator is ordered X,Z,Y. Only one solid lookup
    // per top and one below the first wet voxel of each continuous run.
    let mut cells = sim.water.cells().peekable();
    let mut previous: Option<[u32; 3]> = None;
    while let Some(([x, y, z], n)) = cells.next() {
        let r = &mut parts[outside(window, [x, z])];
        r.cells += 1;
        r.liquid += u64::from(n);
        if previous.is_some_and(|p| p >= [x, z, y]) {
            return Err("water iterator no longer strictly XZY".into());
        }
        if y > 0 && previous != Some([x, z, y-1]) && !sim.world.solid(x, y-1, z) {
            r.over_air += 1;
        }
        previous = Some([x, z, y]);
        if cells.peek().is_some_and(|([u, _, w], _)| (*u, *w) == (x, z)) {
            continue;
        }
        if sim.world.solid(x, y+1, z) {
            r.covered += 1;
            continue;
        }
        r.open.push([x, z]);
        r.partial += usize::from(n < unit);
        let level = u64::from(y)*u64::from(unit) + u64::from(n.min(unit));
        *r.levels.entry(level).or_default() += 1;
    }
    for ([x, _, z], _, n) in sim.water.diagnostic_wet_cells() {
        parts[outside(window, [x, z])].pore += u64::from(n);
    }
    if parts[0].cells + parts[1].cells != stats.cells
        || parts[0].pore + parts[1].pore != stats.absorbed_units
        || parts[0].mass() + parts[1].mass() + i128::from(stats.vapor_units) != i128::from(stats.units)
    {
        return Err(format!("sparse water data disagree with ledger at tick {}", sim.tick));
    }
    Ok(parts)
}

fn timing(name: &str, samples: &mut [f64]) {
    let first = samples[0];
    samples.sort_unstable_by(f64::total_cmp);
    let n = samples.len();
    println!("timing_ms phase={name} n={n} first={first:.3} mean={:.3} p50={:.3} p95={:.3} max={:.3}",
             samples.iter().sum::<f64>() / n as f64, samples[(n-1)/2],
             samples[n - n/20 - 1], samples[n-1]);
}

fn run() -> Result<(), String> {
    let (file, requested, ticks) = options()?;
    let load = Instant::now();
    let raw = RangeLayout::from_ron(&fs::read_to_string(&file).map_err(|e| e.to_string())?)?;
    let editor = RangeEditor::from_ron(include_str!("../../../data/range-editor.ron"))?;
    let ground = raw.ground_level.max(FLOOR + editor.subsoil_units);
    let map = raw.with_ground_level(ground)?;
    let [nx, _, nz] = map.size;
    let [x, z, u, w] = requested.unwrap_or_else(|| {
        let mut rect = [nx, nz, 0, 0];
        for b in map.blocks.iter().filter(|b| b.material == MATERIAL) {
            rect[0] = rect[0].min(b.min[0] as u32);
            rect[1] = rect[1].min(b.min[2] as u32);
            rect[2] = rect[2].max(b.max[0] as u32);
            rect[3] = rect[3].max(b.max[2] as u32);
        }
        if rect[2] == 0 { [0, 0, nx, nz] } else { rect }
    });
    if x >= u || z >= w || u > nx || w > nz {
        return Err("window outside map".into());
    }
    let window = [x, z, u, w];
    let authored = map.authored_water_cells();
    let cfg = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))?;
    let mut sim = BlastRange::with_layout(cfg.clone(), map)?;
    if !sim.set_physics_workers(1) || !sim.set_navigation_workers(1) {
        return Err("could not select serial workers".into());
    }
    let seed = sim.water.stats();
    let unit = sim.water.tuning.units_per_voxel;
    println!("map={} ground={ground} window_xz_max_exclusive={window:?} seed_box_dm3={authored} units_per_dm3={unit} \
              max_cells={} workers={:?} load_ms={:.3}", file.display(), sim.water.tuning.max_cells,
             sim.worker_counts(), load.elapsed().as_secs_f64()*1e3);
    if seed.units == 0 || seed.units != seed.initial_units {
        return Err("no actual seeded water or inconsistent initial ledger".into());
    }
    let original = measure(&sim, window)?;
    if original[0].liquid == 0 {
        eprintln!("note: no initial liquid inside this window");
    }
    let report = |sim: &BlastRange, parts: &[Region; 2]| {
        let s = sim.water.stats();
        let outside_change = parts[1].mass() - original[1].mass();
        let inside_loss = original[0].mass() - parts[0].mass();
        // No spatial ledger exists for pore drying. Each unit of lost
        // vapour could have left either side, so only bound the net flux.
        let bounds = if window == [0, 0, nx, nz] { [0, 0] } else { [outside_change, inside_loss] };
        println!("tick={} units={} liquid={} pore={} vapor={} drift={} cells={} active={} \
                  last_checks={} last_transfers={} net_out_units={bounds:?}",
                 sim.tick, s.units, s.units-s.absorbed_units-s.vapor_units, s.absorbed_units,
                 s.vapor_units, i128::from(s.units)-i128::from(seed.initial_units),
                 s.cells, s.active, s.checks, s.transfers);
        parts[0].describe("inside", &original[0], unit);
        parts[1].describe("outside", &original[1], unit);
    };
    report(&sim, &original);
    let (mut steps, mut flow) = (Vec::new(), Vec::new());
    let mut peak_active = seed.active;
    let mut peak_cells = seed.cells;
    for tick in 1..=ticks {
        let (mut begin, mut end) = (None, None);
        let t = Instant::now();
        // Two real observer boundaries on the physics worker. This spans
        // water obstacles, flow, erosion and wet notifications, not body contact.
        sim.step_observed_detail(
            |phase| if phase == "water_flow" { end = Some(Instant::now()); },
            |phase| if phase == "debris_bodies" { begin = Some(Instant::now()); },
            |_, _| {},
        );
        steps.push(t.elapsed().as_secs_f64()*1e3);
        let span = begin.zip(end).and_then(|(a, b)| b.checked_duration_since(a))
            .ok_or("water phase boundaries missing or out of order")?;
        flow.push(span.as_secs_f64()*1e3);
        let s = sim.water.stats();
        if s.units != seed.initial_units || s.initial_units != seed.initial_units {
            return Err(format!("mass changed at tick {} from {} to {} units",
                               sim.tick, seed.initial_units, s.units));
        }
        peak_active = peak_active.max(s.active);
        peak_cells = peak_cells.max(s.cells);
        if tick == 120 || tick == ticks {
            report(&sim, &measure(&sim, window)?);
        }
    }
    drop(original);
    timing("step", &mut steps);
    timing("obstacles_flow_erosion", &mut flow);
    println!("peak_cells={peak_cells} peak_active={peak_active}");
    // Same authoritative bytes and limits as asset-studio-check. Drop the
    // first world before loading and reuse the hash scratch for re-encoding.
    let mut bytes = Blob::new();
    let save = Instant::now();
    let hash = sim.state_hash_with_scratch(&mut bytes);
    let save_ms = save.elapsed().as_secs_f64()*1e3;
    let len = bytes.v.len();
    drop(sim);
    let load = Instant::now();
    let restored = BlastRange::restore_with_limits(cfg, &bytes.v, SnapshotLimits::DEFAULT)
        .map_err(|e| format!("restore: {e}"))?;
    let restore_ms = load.elapsed().as_secs_f64()*1e3;
    if restored.state_hash_with_scratch(&mut bytes) != hash || bytes.v.len() != len {
        return Err("state changed across save and restore".into());
    }
    println!("OK restore_tick={} bytes={len} state={hash:016x} \
              save_hash_ms={save_ms:.3} restore_ms={restore_ms:.3}", restored.tick);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("studio-water-probe: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_is_half_open_in_both_axes() {
        let w = [42, 80, 47, 84];
        assert_eq!(outside(w, [42, 80]), 0);
        assert_eq!(outside(w, [46, 83]), 0);
        assert_eq!(outside(w, [47, 83]), 1);
        assert_eq!(outside(w, [46, 84]), 1);
    }

    #[test]
    fn equal_area_can_hide_both_holes_and_spills() {
        let a = [[2, 9], [3, 3], [3, 4]];
        let b = [[2, 9], [3, 4], [9, 8]];
        assert_eq!(open_changes(&a, &b), (1, 1));
        assert_eq!(open_changes(&[], &a), (0, 3));
        assert_eq!(open_changes(&b, &[]), (3, 0));
    }
}
