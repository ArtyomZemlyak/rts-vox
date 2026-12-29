//! External scene proof. Set up a single additional player order, never a scripted pose.
use super::{fixture, serial, BlastRange, Kind, RangeEditor, RangeLayout, RangeUnitDef, FLOOR};
use sim_core::blast::{
    battle::Order,
    placement::{Rejection, Validator},
    RangeTerrain,
};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};

type Point = [i32; 2];
const USAGE: &str = "--scene MAP.ron [--ford|--ford-x X Z U W] [--from X Z --to X Z] [--ticks N]";

#[derive(Clone, Copy, Debug)]
struct Route {
    lo: Point,
    hi: Point,
    from: Point,
    to: Point,
    axis: usize, // 0 = X, 1 = Z
    limit: u32,
}

fn pair(args: &mut impl Iterator<Item = String>) -> Result<Point, String> {
    let mut number = || args.next().and_then(|s| s.parse().ok()).ok_or(USAGE);
    Ok([number()?, number()?])
}

impl Route {
    fn parse(size: [u32; 3], mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let (mut window, mut from, mut to, mut ticks) = (None, None, None, None);
        while let Some(key) = args.next() {
            match key.as_str() {
                "--ford" | "--ford-x" if window.is_none() => {
                    window = Some((
                        pair(&mut args)?,
                        pair(&mut args)?,
                        usize::from(key == "--ford"),
                    ));
                }
                "--from" if from.is_none() => from = Some(pair(&mut args)?),
                "--to" if to.is_none() => to = Some(pair(&mut args)?),
                "--ticks" if ticks.is_none() => {
                    ticks = Some(
                        args.next()
                            .and_then(|s| s.parse::<u32>().ok())
                            .filter(|n| (1..=20_000).contains(n))
                            .ok_or("expected --ticks 1..=20000")?,
                    );
                }
                _ => return Err(USAGE.into()),
            }
        }
        let world = [size[0] as i32, size[2] as i32];
        let (lo, hi, mut axis) = window.unwrap_or(([0; 2], world, 0));
        if (0..2).any(|i| lo[i] < 0 || hi[i] > world[i] || lo[i] >= hi[i]) {
            return Err(format!(
                "invalid half-open ford {lo:?}..{hi:?} on {world:?}"
            ));
        }
        let (from, to) = match (from, to) {
            (Some(a), Some(b)) => (a, b),
            (None, None) if window.is_some() => {
                let mut a = lo;
                a[1 - axis] = lo[1 - axis] + (hi[1 - axis] - lo[1 - axis]) / 2;
                let mut b = a;
                b[axis] = hi[axis] - 1;
                (a, b)
            }
            _ => return Err(USAGE.into()),
        };
        if [from, to]
            .iter()
            .any(|p| (0..2).any(|i| p[i] < lo[i] || p[i] >= hi[i]))
        {
            return Err("both centres must be inside the map and requested ford".into());
        }
        let dx = (from[0] - to[0]).abs();
        let dz = (from[1] - to[1]).abs();
        if window.is_none() {
            axis = usize::from(dz > dx);
        }
        if (from[axis] - to[axis]).abs() < dx.max(dz).max(1) {
            return Err("route must advance along the ford axis".into());
        }
        Ok(Self {
            lo,
            hi,
            from,
            to,
            axis,
            limit: ticks.unwrap_or(600),
        })
    }

    fn progress(self, at: Point) -> i32 {
        (at[self.axis] - self.from[self.axis])
            * (self.to[self.axis] - self.from[self.axis]).signum()
    }

    fn yaw(self) -> u8 {
        self.axis as u8
            + if self.to[self.axis] < self.from[self.axis] {
                2
            } else {
                0
            }
    }

    // Signed transverse distance to the rounded centre line. Endpoints
    // are nonnegative, but a long diagonal can overflow a 32-bit product.
    fn line_offset(self, at: Point) -> Option<(usize, i32)> {
        let t = i64::from(self.progress(at));
        let n = i64::from(self.progress(self.to));
        let side = 1 - self.axis;
        if !(0..=n).contains(&t) {
            return None;
        }
        let lane =
            (i64::from(self.from[side]) * (n - t) + i64::from(self.to[side]) * t + n / 2) / n;
        Some((t as usize, lane as i32 - at[side]))
    }

    fn on_line(self, at: Point) -> Option<usize> {
        let (progress, offset) = self.line_offset(at)?;
        (offset == 0).then_some(progress)
    }
}

// The middle of the longest actual crossing, never a dry gap between ponds.
fn wet_span(line: &[bool]) -> Result<(usize, usize), String> {
    if line.first() != Some(&false) || line.last() != Some(&false) {
        return Err("both approaches must start dry".into());
    }
    let (mut begin, mut best) = (0, (0, 0));
    for (i, &wet) in line.iter().enumerate() {
        if wet {
            if i + 1 - begin > best.1 - best.0 {
                best = (begin, i + 1);
            }
        } else {
            begin = i + 1;
        }
    }
    if best.0 == best.1 {
        return Err("no initial liquid across the requested line".into());
    }
    Ok(best)
}

// The seeded line chooses a channel, not the vehicle trajectory. Count
// actual contacts only while that line lies under the transverse footprint.
// Repeated ticks at the same coordinate must not turn a puddle into a ford.
struct Crossing {
    start: usize,
    stations: Vec<u8>, // unseen, traversed dry/off-line, traversed wet
    // These counters cover the entire CSV, including runoff and other pools.
    all_wet: Option<(u32, u32)>,
    wet_ticks: u32,
    entry: Option<u32>,
    previous: bool,
    pending: Option<(u32, Vec<u8>)>,
    saved: Option<u32>,
    exit: Option<u32>,
}

impl Crossing {
    fn new(a: usize, b: usize) -> Self {
        Self {
            start: a,
            stations: vec![0; b - a],
            all_wet: None,
            wet_ticks: 0,
            entry: None,
            previous: false,
            pending: None,
            saved: None,
            exit: None,
        }
    }

    // Only keep the middle snapshot once the next sample is also wet.
    // A dry stone invalidates this candidate and allows another attempt.
    fn observe(
        &mut self,
        tick: u32,
        sample: Option<(usize, i32)>,
        footprint: std::ops::Range<i32>,
        wet: bool,
        snapshot: impl FnOnce() -> Vec<u8>,
    ) -> Option<Vec<u8>> {
        if wet {
            self.all_wet.get_or_insert((tick, tick)).1 = tick;
            self.wet_ticks += 1;
        }
        let n = self.stations.len();
        let contact = sample.and_then(|(progress, offset)| {
            let i = progress.checked_sub(self.start)?;
            let station = self.stations.get_mut(i)?;
            let hit = wet && footprint.contains(&offset);
            *station = (*station).max(if hit { 2 } else { 1 });
            hit.then_some(i)
        });
        let Some(i) = contact else {
            self.previous = false;
            self.pending = None;
            return None;
        };
        let bank = n.div_ceil(3);
        if i < bank {
            self.entry.get_or_insert(tick);
        }
        let confirmed = self.pending.take().map(|(save, data)| {
            self.saved = Some(save);
            data
        });
        // Keep the last qualifying contact in the exit third. Later runoff
        // outside the interval or footprint only changes the global counters.
        if self.saved.is_some_and(|mid| mid < tick) && i >= n - bank {
            self.exit = Some(tick);
        }
        if self.saved.is_none() && self.entry.is_some() && self.previous && i >= n / 2 {
            self.pending = Some((tick, snapshot()));
        }
        self.previous = true;
        confirmed
    }

    fn proof(&self) -> Option<(u32, u32, u32)> {
        let (entry, save, exit) = (self.entry?, self.saved?, self.exit?);
        // Require both outer thirds in order and a wet majority among
        // distinct sampled positions. Allow skips from speed and small rocks.
        let wet = self.stations.iter().filter(|&&s| s == 2).count();
        let dry = self.stations.iter().filter(|&&s| s == 1).count();
        (entry < save && save < exit && wet > dry).then_some((entry, save, exit))
    }
}

// Use the same validator as scene construction at both banks. The only
// vertical adjustment allowed is the actual rise of soil under this body.
fn bank(map: &mut RangeLayout, id: usize, point: Point) -> Result<[i32; 3], String> {
    let gates = Validator::default();
    let [x, z] = point;
    let (lo, hi) = gates.runtime_bounds(map.units[id].kind, [x, 0, z], map.unit_yaw(id));
    if [0, 2]
        .into_iter()
        .any(|i| lo[i] < 1 || hi[i] >= map.size[i] as i32 - 1)
    {
        return Err(format!("vehicle footprint outside world at {point:?}"));
    }
    if !(lo[0]..hi[0]).contains(&x) || !(lo[2]..hi[2]).contains(&z) {
        return Err(format!("vehicle anchor outside its footprint at {point:?}"));
    }
    let w = (hi[0] - lo[0]) as u32;
    let h = (hi[2] - lo[2]) as u32;
    let cells = RangeTerrain::survey_window(map.clone(), [lo[0] as u32, lo[2] as u32], [w, h])?;
    let base = cells[((z - lo[2]) as u32 * w + (x - lo[0]) as u32) as usize][0];
    if base == 0 || cells.iter().any(|c| c[2] > 0) {
        return Err(format!(
            "bank {point:?} needs dry soil under the entire vehicle"
        ));
    }
    let top = cells.iter().map(|c| c[0]).max().unwrap();
    // Bound retries like the stock ford fixture, including highly uneven maps.
    for y in base..=top.min(base.saturating_add(27)) {
        map.units[id].at = [x, i32::from(y), z];
        match gates.validate(map) {
            Ok(()) => return Ok(map.units[id].at),
            Err(Rejection::Terrain) => continue,
            Err(reason) => return Err(format!("bank {point:?}: {reason}")),
        }
    }
    Err(format!(
        "bank {point:?} intersects terrain or a solid obstacle"
    ))
}

#[path = "support.rs"]
mod support;

const CSV_HEADER: &str = "tick,x,ground_y,z,speed_raw,blocked,near_liquid,mass,cells,active,absorbed,vapor,\
    bed_y,bed_liquid,axis_liquid,grounded,sole_supported,sole_wet,wet_sole_x,wet_sole_y_raw,wet_sole_z,contact,bed_column,units_per_voxel,\
    bed_end,tread_columns,tread_x,tread_y_raw,tread_z,tread_bed,tread_cell,tread_liquid";

// Preserve the original centre measurement separately from sole evidence.
// Both are compared again after restoring the wet checkpoint.
#[derive(Debug, PartialEq, Eq)]
struct Frame {
    tick: u32,
    at: [i32; 3],
    pos: [i64; 3],
    head: i32,
    speed: i64,
    blocked: bool,
    destination: Option<Point>,
    liquid: u64,
    support: support::Evidence,
    cells: usize,
    active: usize,
    mass: u64,
    absorbed: u64,
    vapor: u64,
}

impl Frame {
    fn wet(&self) -> bool {
        self.support.wet(self.at[1], self.liquid)
    }

    fn dry(&self) -> bool {
        self.liquid == 0 && self.support.bed_liquid == 0
            && self.support.sole_wet == 0 && self.support.tread_columns == 0
    }

    fn csv(&self, log: &mut impl Write) -> std::io::Result<()> {
        let [x, y, z] = self.at;
        let s = &self.support;
        let [sx, sy, sz] = s.first_wet.unwrap_or([-1; 3]);
        let [tx, ty, tz, bottom, cell, amount] = s.tread.unwrap_or([-1; 6]);
        writeln!(
            log,
            "{},{x},{y},{z},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{sx},{sy},{sz},{},{},{},{},{},{tx},{ty},{tz},{bottom},{cell},{amount}",
            self.tick,
            self.speed,
            u8::from(self.blocked),
            self.liquid,
            self.mass,
            self.cells,
            self.active,
            self.absorbed,
            self.vapor,
            s.bed_y,
            s.bed_liquid,
            s.axis_liquid,
            u8::from(s.grounded),
            s.sole_supported,
            s.sole_wet,
            u8::from(self.wet()),
            s.bed_column,
            s.units_per_voxel,
            s.bed_end,
            s.tread_columns,
        )
    }
}

/// The raw centre band does not know where the feet are. Keep it separate
/// from the contact decision, including when it falls inside the bed.
fn column_liquid(
    y: i32,
    height: i32,
    solid: impl Fn(i32) -> bool,
    amount: impl Fn(i32) -> u32,
) -> u64 {
    let mut liquid = 0;
    for h in (y - 4).max(0)..=(y + 2).min(height - 1) {
        let n = amount(h);
        if n > 0 && !(h.min(y)..=h.max(y)).any(&solid) {
            liquid += u64::from(n);
        }
    }
    liquid
}

fn frame(sim: &BlastRange, id: usize, route: Route, initial: u64) -> Result<Frame, String> {
    let unit = sim.units.get(id).ok_or("probe unit missing")?;
    let m = &unit.motion;
    let at = m.ground_pos().map(|v| v.to_int_trunc());
    let [x, y, z] = at;
    if !unit.status.alive
        || !(0..sim.size()[1] as i32).contains(&y)
        || (0..2).any(|i| at[2 * i] < route.lo[i] || at[2 * i] >= route.hi[i])
    {
        return Err(format!(
            "unit lost or centre outside route at t={} {at:?}",
            sim.tick
        ));
    }
    let support = support::measure(sim, unit, route, at);
    let liquid = column_liquid(
        y,
        sim.size()[1] as i32,
        |k| sim.world.solid(x as u32, k as u32, z as u32),
        |k| sim.water.amount([x as u32, k as u32, z as u32]),
    );
    let s = sim.water.stats();
    if s.units != initial || s.initial_units != initial {
        return Err(format!(
            "water balance changed at t={}: {} != {initial}",
            sim.tick, s.units
        ));
    }
    Ok(Frame {
        tick: sim.tick,
        at,
        pos: m.pos.map(|v| v.raw()),
        head: m.drive.head,
        speed: m.drive.vel.raw(),
        blocked: m.blocked,
        destination: m.destination,
        liquid,
        support,
        cells: s.cells,
        active: s.active,
        mass: s.units,
        absorbed: s.absorbed_units,
        vapor: s.vapor_units,
    })
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

fn check_output(dir: &Path) -> Result<(), String> {
    if dir.try_exists().map_err(io_error)? {
        return Err(format!("choose a new output directory: {}", dir.display()));
    }
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    for folder in parent.canonicalize().map_err(io_error)?.ancestors() {
        if folder.join("scene.ron").is_file()
            && (folder.join("world.json").is_file()
                || folder.join("source/base.ron").is_file()
                || (folder.join("plan.json").is_file() && folder.join("surface").is_dir()))
        {
            return Err("keep proof files outside the published map".into());
        }
    }
    Ok(())
}

pub(super) fn run(
    kind: Kind,
    dir: &Path,
    mut args: impl Iterator<Item = String>,
) -> Result<(), String> {
    let path = args.next().ok_or(USAGE)?;
    check_output(dir)?;
    let raw = RangeLayout::from_ron(&fs::read_to_string(&path).map_err(io_error)?)?;
    let route = Route::parse(raw.size, args)?;
    let editor = RangeEditor::from_ron(include_str!("../../../../data/range-editor.ron"))?;
    let ground = raw.ground_level.max(FLOOR + editor.subsoil_units);
    let mut map = raw.with_ground_level(ground)?;
    if map.allow_overlap {
        return Err("overlap-enabled laboratories cannot prove placement".into());
    }
    let key = modding::ground_survey::terrain_key(&map);
    let seed_cells = map.authored_water_cells();
    let battle = map.battle;
    let id = map.units.len();
    // Freeze existing default headings before switching to free-control mode.
    map.unit_yaws = (0..id).map(|i| map.unit_yaw(i)).collect();
    map.battle = true;
    map.units.push(RangeUnitDef {
        kind,
        allied: true,
        at: [0; 3],
        weapon: None,
    });
    map.unit_yaws.push(route.yaw());
    let axis = 2 * route.axis;
    let (lo, hi) = Validator::default().runtime_bounds(kind, [0; 3], route.yaw());
    if route.progress(route.to) < hi[axis] - lo[axis] {
        return Err("route shorter than the vehicle".into());
    }
    let goal = bank(&mut map, id, route.to)?;
    let start = bank(&mut map, id, route.from)?;
    if modding::ground_survey::terrain_key(&map) != key || map.authored_water_cells() != seed_cells
    {
        return Err("fixture changed authored terrain or water boxes".into());
    }
    let mut sim = BlastRange::with_layout(fixture::config(), map)?;
    serial(&mut sim);
    Validator::default()
        .runtime(&sim, kind, goal, route.yaw())
        .map_err(|reason| format!("exit occupied in initialized world: {reason}"))?;
    let initial = sim.water.stats().initial_units;
    let mut line = vec![false; route.progress(route.to) as usize + 1];
    let mut free = 0_u64;
    for ([x, _, z], n) in sim.water.cells() {
        free += u64::from(n);
        if let Some(i) = route.on_line([x as i32, z as i32]) {
            // Water under a bridge or separated from the bed cannot
            // define the target span even if the surface later moves.
            if !line[i] {
                let bed = sim_core::blast::motion::floor(&sim.world, x as i32, z as i32);
                line[i] = bed > 0
                    && bed < sim.size()[1] as i32
                    && sim.water.amount([x, bed as u32, z])
                        >= sim.water.tuning.units_per_voxel.div_ceil(4);
            }
        }
    }
    if initial == 0 || initial != free {
        return Err(format!(
            "no seeded water or inconsistent ledger {free}/{initial}"
        ));
    }
    let (a, b) = wet_span(&line)?;
    let mut crossing = Crossing::new(a, b);
    let side = 2 * (1 - route.axis);
    let footprint = lo[side]..hi[side];
    println!(
        "scene={path:?} terrain={key:016x} ground={ground} original_battle={battle} \
              probe={id}:{kind:?} start={start:?} goal={goal:?} route={route:?} \
              seeded_span_dm={a}..{b} seed_boxes_dm3={seed_cells} initial_units={initial}"
    );
    sim.start_free_control()?;
    if sim.tick != 0
        || sim.units.get(id).is_none_or(|u| {
            u.kind != kind || u.motion.ground_pos().map(|v| v.to_int_trunc()) != start
        })
        || !sim.battle_order(id, Order::Move, Some(route.to))
    {
        return Err("probe not at requested spawn or Move refused".into());
    }
    let radius = sim.units[id].motion.arrival.max(1) + 1;
    if a as i32 <= radius || route.progress(route.to) - (b as i32 - 1) <= radius {
        return Err("dry approaches shorter than the arrival tolerance".into());
    }
    fs::create_dir(dir).map_err(io_error)?;
    let file = dir.join("wet.bin");
    let mut log = BufWriter::new(fs::File::create(dir.join("contact.csv")).map_err(io_error)?);
    writeln!(log, "{CSV_HEADER}").map_err(io_error)?;
    let mut rows = Vec::new();
    let mut reached = false;
    for tick in 0..=route.limit {
        if tick != 0 {
            sim.step();
        }
        let row = frame(&sim, id, route, initial)?;
        let [x, _, z] = row.at;
        row.csv(&mut log).map_err(io_error)?;
        if row.tick != tick || (tick == 0 && !row.dry()) {
            return Err(format!("invalid clock or wet spawn {row:?}"));
        }
        if let Some(bytes) = crossing.observe(
            tick,
            route.line_offset([x, z]),
            footprint.clone(),
            row.wet(),
            || sim.snapshot(),
        ) {
            fs::write(&file, bytes).map_err(io_error)?;
        }
        // No destination clearing by the probe. Require the original goal
        // within the vehicle's own arrival radius plus integer quantization.
        reached =
            row.dry() && (x - route.to[0]).abs() <= radius && (z - route.to[1]).abs() <= radius;
        rows.push(row);
        if reached {
            break;
        }
    }
    log.flush().map_err(io_error)?;
    let end = sim.tick;
    let wet = crossing.wet_ticks;
    let (channel_entered, mid, channel_last_wet) =
        crossing.proof().filter(|_| reached).ok_or_else(|| {
            format!(
                "incomplete crossing: reached={reached} span={a}..{b} first={:?} mid={:?} \
             last={:?} wet={wet} end={end} at={:?}",
                crossing.entry,
                crossing.saved,
                crossing.exit,
                rows.last().unwrap().at
            )
        })?;
    let (entered, last_wet) = crossing.all_wet.ok_or("missing water contacts")?;
    let tail = sim.state_hash();
    drop(sim);

    // Read back the actual wet save. Resume its order without reissuing it.
    let bytes = fs::read(&file).map_err(io_error)?;
    let mut replay = BlastRange::restore(fixture::config(), &bytes).ok_or("wet save rejected")?;
    if replay.tick != mid || replay.snapshot() != bytes {
        return Err("wet save changed on restore".into());
    }
    drop(bytes);
    serial(&mut replay);
    for expected in &rows[mid as usize..] {
        if expected.tick != mid {
            replay.step();
        }
        let got = frame(&replay, id, route, initial)?;
        if &got != expected {
            return Err(format!(
                "first divergence expected={expected:?} restored={got:?}"
            ));
        }
    }
    if replay.state_hash() != tail {
        return Err("final full state diverged after wet restore".into());
    }
    let [x0, z0] = route.from;
    let [x1, z1] = route.to;
    let result = format!(
        "{kind:?} terrain={key:016x} start={start:?} goal={goal:?} \
        entered={entered} wet_save={mid} last_wet={last_wet} wet_ticks={wet} arrived={end} \
        units={initial} restored_tail={tail:016x} workers=1 \
        channel_entered={channel_entered} channel_last_wet={channel_last_wet} \
        seeded_span_dm={a}..{b} axis={} footprint={}..{} radius={radius}\n\
        route={x0},{z0},{x1},{z1}\n",
        route.axis, footprint.start, footprint.end
    );
    fs::write(dir.join("verified.txt"), &result).map_err(io_error)?;
    print!("{result}");
    Ok(())
}

#[cfg(test)]
#[path = "crossing_tests.rs"]
mod crossing_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn route(args: &str) -> Result<Route, String> {
        Route::parse([384, 256, 512], args.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn ford_uses_half_open_ground_windows_and_positive_z_heading() {
        let path = route("--ford 48 80 144 280").unwrap();
        assert_eq!((path.from, path.to, path.yaw()), ([96, 80], [96, 279], 1));
        assert_eq!(path.on_line([96, 200]), Some(120));
        assert_eq!(path.on_line([97, 200]), None);
        let reverse = route("--ford-x 48 80 344 280 --from 320 220 --to 70 120").unwrap();
        assert_eq!((reverse.yaw(), reverse.on_line([195, 170])), (2, Some(125)));
        assert_eq!(reverse.on_line([321, 220]), None);
        assert_eq!(route("--from 10 200 --to 60 20").unwrap().yaw(), 3);
        assert_eq!(route("--ford-x 20 110 280 210").unwrap().yaw(), 0);
    }

    #[test]
    fn malformed_or_unsafe_routes_fail_before_world_construction() {
        for args in [
            "",
            "--from 1 2",
            "--from 10 10 --to 10 10",
            "--from -1 1 --to 10 50",
            "--ford 0 0 385 512",
            "--ford 0 0 30 0",
            "--ford 0 0 120 220 --ticks 0",
            "--ford 0 0 120 220 --ticks 20001",
            "--ford 0 0 120 220 --ticks 2 --ticks 4",
            "--ford 0 0 120 220 --from 30 40 --to 120 215",
            "--ford 0 0 120 220 --from 30 40 --to 110 41",
            "--from 0 0 --to 2147483647 -2147483648",
        ] {
            assert!(route(args).is_err(), "{args}");
        }
    }

    #[test]
    fn seed_midpoint_never_lands_between_two_pools() {
        assert!(wet_span(&[false; 6]).is_err());
        assert!(wet_span(&[true, true, false]).is_err());
        assert!(wet_span(&[false, true]).is_err());
        assert_eq!(
            wet_span(&[false, true, false, false, true, true, true, false]).unwrap(),
            (4, 7)
        );
    }
}
