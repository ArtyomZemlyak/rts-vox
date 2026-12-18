//! Real, repeatable linked/legacy game captures. Only the editor's existing
//! layout and scenario event APIs act on the scene. The trace is read-only.
//! cargo run -p sim-cli --example studio-assemblies --profile sim-test -- OUT
//! Optional args after OUT: design, event, milli, steps, linked|legacy|both,
//! then a Studio scene path. "probe" instead of a mode runs a small sweep.
//! A seam can be named a+b, a+b@<face>, or joined into a series with ~.
//! The catalog's factory "supports" case targets the four roof bearings.
use fx::Fx;
use modding::{
    explosion::ExplosionConfig,
    range::{RangeLayout, RangeUnitKind as Kind},
};
use sim_core::{
    blast::{BlastRange, SnapshotLimits},
    damage::{Frame, V3},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::Path,
};

const DEFAULT: &str = include_str!("../../../data/asset-studio/fleet/meridian/scene.ron");
const CHARGE: &str = include_str!("../../../data/explosion.ron");
type Cell = [u8; 3];

fn field(kind: Kind, linked: bool, scene: Option<&str>) -> BlastRange {
    let mut l = RangeLayout::from_ron(scene.unwrap_or(DEFAULT)).unwrap();
    if scene.is_none() {
        l.clear_unit_bodies();
        if matches!(kind, Kind::Walker04) {
            l.size[1] = 640;
        }
        l.units[0].kind = kind;
        l.units[0].at = [256, 80, 256];
        l.target = l.units[0].at;
        l.linked_parts = linked;
    } else {
        assert_eq!(l.units.len(), 1);
        assert!(l.unit_bodies[&0].assembly.is_some());
        if !linked {
            l.unit_bodies.get_mut(&0).unwrap().assembly = None;
        }
    }
    let mut r = BlastRange::with_layout(ExplosionConfig::from_ron(CHARGE).unwrap(), l).unwrap();
    for _ in 0..31 {
        r.step();
    }
    assert!(r.units[0].status.alive);
    assert_eq!(r.units[0].body.joints.is_some(), linked);
    r
}

fn restored(r: &BlastRange) -> BlastRange {
    let copy = BlastRange::restore_with_limits(r.config, &r.snapshot(), SnapshotLimits::DEFAULT)
        .unwrap_or_else(|e| panic!("restore failed on tick {}: {e:?}", r.tick));
    assert_eq!(
        copy.state_hash(),
        r.state_hash(),
        "reload at tick {}",
        r.tick
    );
    copy
}
fn point(f: Frame, p: Cell) -> [i32; 3] {
    let q = f.world(p.map(|v| Fx::from_ratio(2 * i32::from(v) + 1, 2)));
    [q.x, q.y, q.z].map(|v| v.to_int_trunc())
}
fn at(r: &BlastRange, event: &str) -> [i32; 3] {
    let u = &r.units[0];
    if event == "core" {
        let c = u.body.core;
        let p = [c.0, c.1, c.2].map(|a| a + u.body.core_size / 2);
        return point(u.root_frame(usize::from(p[1])), p);
    }
    if let Some(position) = event.strip_prefix("at-") {
        let nums: Vec<_> = position.split('-').map(|s| s.parse().unwrap()).collect();
        return nums.try_into().unwrap();
    }
    let (event, nth) = event.split_once('@').map_or((event, None), |(name, n)| {
        (name, Some(n.parse::<usize>().expect("face index")))
    });
    let mut locations = vec![];
    for (i, b) in std::iter::once(&u.body)
        .chain(u.body.segments.iter().map(|s| &s.body))
        .enumerate()
    {
        let Some(j) = b.joints.as_deref() else {
            continue;
        };
        let pose = |p: Cell| {
            if i == 0 {
                u.root_frame(usize::from(p[1]))
            } else {
                u.seg_frames[i - 1]
            }
        };
        let name = |p| &j.names()[j.owner(p) as usize];
        if event == j.names()[0] && !j.mount().is_empty() {
            for &(_, q) in j.mount() {
                locations.push(point(pose(q), q));
            }
        } else {
            for &(p, axis) in j.pins() {
                let mut q = p;
                q[axis as usize] += 1;
                let (a, b) = (name(p), name(q));
                if event == format!("{a}+{b}")
                    || event == format!("{b}+{a}")
                    || a == event
                    || b == event
                {
                    locations.push(point(pose(p), p));
                }
            }
        }
    }
    assert!(!locations.is_empty(), "no seam {event}");
    if let Some(i) = nth {
        return locations[i];
    }
    let n = locations.len() as i64;
    let centre: [i64; 3] = std::array::from_fn(|k| locations.iter().map(|p| i64::from(p[k])).sum());
    *locations
        .iter()
        .min_by_key(|p| {
            (0..3)
                .map(|k| (i64::from(p[k]) * n - centre[k]).pow(2))
                .sum::<i64>()
        })
        .unwrap()
}

fn material(r: &BlastRange) -> u64 {
    let u = &r.units[0];
    std::iter::once(&u.body)
        .chain(u.body.segments.iter().map(|s| &s.body))
        .map(|b| u64::from(b.solid_count()))
        .sum()
}

fn summary(r: &BlastRange) -> (u64, usize, usize, u32, u64) {
    let mut cells = 0;
    let mut parts = 0;
    let mut flying = 0;
    let mut big = 0;
    let mut grams = 0;
    for f in &r.matter.debris.fragments {
        if f.paint.is_some() {
            cells += u64::from(f.count);
            parts += 1;
            flying += usize::from(!f.resting);
            big = big.max(f.count);
            grams += f.mass_g;
        }
    }
    (cells, parts, flying, big, grams)
}

fn pose(buf: &mut String, frame: &Frame, fragment: Option<&sim_core::burst::Fragment>) {
    let transform = |p: V3| {
        if let Some(f) = fragment {
            let d = p.sub(f.chunk.as_ref().unwrap().centre);
            f.position
                .add(f.basis[0].scale(d.x))
                .add(f.basis[1].scale(d.y))
                .add(f.basis[2].scale(d.z))
        } else {
            p
        }
    };
    let origin = transform(frame.world([Fx::ZERO; 3]));
    for i in 0..4 {
        let v = if i == 0 {
            origin
        } else {
            let mut s = [Fx::ZERO; 3];
            s[i - 1] = Fx::ONE;
            transform(frame.world(s)).sub(origin)
        };
        for c in [v.x, v.y, v.z] {
            // Fixed-point units of 1/10000 world voxel. Presentation only.
            write!(buf, ",{}", (c.raw() as i128 * 10000) >> 32).unwrap();
        }
    }
}

#[derive(Default)]
struct Trace {
    cells: String,
    frames: String,
    steps: String,
    known: BTreeMap<u64, (u32, usize)>,
    seen: BTreeSet<(usize, Cell)>,
}

impl Trace {
    fn new(r: &BlastRange) -> Self {
        let mut t = Self::default();
        let u = &r.units[0];
        t.steps
            .push_str("step,tick,alive,live,cells,parts,flying,big,grams,source_cells,hash\n");
        for (i, b) in std::iter::once(&u.body)
            .chain(u.body.segments.iter().map(|s| &s.body))
            .enumerate()
        {
            let trim = if i == 0 {
                "body".to_owned()
            } else {
                format!("trim.{i:02}")
            };
            let v = &b.vol;
            for z in 0..v.nz {
                for y in 0..v.ny {
                    for x in 0..v.nx {
                        let p = [x, y, z];
                        let [a, h, c] = p.map(usize::from);
                        if v.get(a, h, c) {
                            let name = b.joints.as_deref().map_or_else(
                                || trim.as_str(),
                                |j| j.names()[usize::from(j.owner(p))].as_str(),
                            );
                            let layer = u8::from(b.turret_y > 0 && y >= b.turret_y);
                            writeln!(
                                &mut t.cells,
                                "0,0,{i},{layer},{x},{y},{z},{name},{},{}",
                                b.finish_at(a, h, c),
                                b.part_at(a, h, c) as u8
                            )
                            .unwrap();
                        }
                    }
                }
            }
        }
        t
    }
    fn add(&mut self, r: &BlastRange, step: usize, total: u64) {
        let u = &r.units[0];
        assert!(r.matter.economy.ledger.balanced(), "ledger {:?}", u.kind);
        let live = material(r);
        let (cells, parts, flying, big, grams) = summary(r);
        assert_eq!(live + cells, total, "unaccounted body cells step {step}");
        assert_eq!(u.removed.len() + u.seg_removed.len(), cells as usize);
        let hash = if step % 10 == 0 { r.state_hash() } else { 0 };
        for (i, f) in std::iter::once(&u.pose)
            .chain(u.seg_frames.iter())
            .enumerate()
        {
            write!(self.frames, "{step},0,{i},0,0").unwrap();
            pose(&mut self.frames, f, None);
            self.frames.push('\n');
            if i == 0 && u.body.turret_y > 0 {
                write!(self.frames, "{step},0,0,1,0").unwrap();
                pose(
                    &mut self.frames,
                    &u.root_frame(u.body.turret_y as usize),
                    None,
                );
                self.frames.push('\n');
            }
        }
        for f in &r.matter.debris.fragments {
            if f.paint.is_none() {
                continue;
            }
            let Some(c) = &f.chunk else { continue };
            let i = c.segment.map_or(0, |s| usize::from(s) + 1);
            let fresh = self.known.insert(f.id, (f.count, i));
            if let Some(was) = fresh {
                assert_eq!(was, (f.count, i));
            }
            assert_eq!(c.template, 0);
            let b = if i == 0 {
                &u.body
            } else {
                &u.body.segments[i - 1].body
            };
            let mut layers = [false; 2];
            for &p in &c.cells {
                let layer = usize::from(c.turret_y > 0 && p[1] >= c.turret_y);
                layers[layer] = true;
                if fresh.is_some() {
                    continue;
                }
                assert!(self.seen.insert((i, p)), "cell cloned at step {step}");
                let [x, y, z] = p.map(usize::from);
                assert!(!b.vol.get(x, y, z));
                writeln!(self.cells, "{step},{},{i},{layer},{x},{y},{z}", f.id + 1).unwrap();
            }
            for (layer, used) in layers.into_iter().enumerate() {
                if !used {
                    continue;
                }
                write!(
                    self.frames,
                    "{step},{},{i},{layer},{}",
                    f.id + 1,
                    u8::from(f.resting)
                )
                .unwrap();
                pose(&mut self.frames, &c.frames[layer], Some(f));
                self.frames.push('\n');
            }
        }
        writeln!(
            self.steps,
            "{step},{},{},{live},{cells},{parts},{flying},{big},{grams},{},{hash:016x}",
            r.tick,
            u8::from(u.status.alive),
            self.seen.len()
        )
        .unwrap();
    }
    fn save(self, out: &Path) {
        fs::write(out.join("steps.csv"), self.steps).unwrap();
        fs::write(out.join("cells.csv"), self.cells).unwrap();
        fs::write(out.join("frames.csv"), self.frames).unwrap();
    }
}

fn run(out: &Path, mut r: BlastRange, spots: &[[i32; 3]], power: u32, steps: usize, check: bool) {
    let before = material(&r);
    let mut trace = Trace::new(&r);
    if check {
        fs::create_dir_all(out).unwrap();
        fs::write(out.join("before.bin"), r.snapshot()).unwrap();
        fs::write(
            out.join("scene.ron"),
            r.layout.as_ref().unwrap().to_ron().unwrap(),
        )
        .unwrap();
    }
    let spot = spots[0];
    assert!(r.scenario_charge(spot, power));
    let event = |step, at: [i32; 3]| format!("{step},{},{},{},{power}\n", at[0], at[1], at[2]);
    let mut events = event(0usize, spot);
    let mut sent = 1;
    let mut last = 0;
    let mut twin = check.then(|| restored(&r));
    if check {
        fs::write(out.join("start.bin"), r.snapshot()).unwrap();
        trace.add(&r, 0, before);
    }
    let mut biggest = 0;
    let mut peak = 0;
    let mut dead = 0;
    for step in 1..=steps {
        if sent < spots.len() && step > last + 12 && r.scenario_charge(spots[sent], power) {
            last = step - 1;
            events.push_str(&event(last, spots[sent]));
            if let Some(copy) = &mut twin {
                assert!(copy.scenario_charge(spots[sent], power));
                assert_eq!(copy.state_hash(), r.state_hash());
                fs::write(out.join(format!("start-{sent}.bin")), r.snapshot()).unwrap();
            }
            sent += 1;
        }
        r.step();
        if let Some(copy) = &mut twin {
            copy.step();
            if [1, 3, 7, 17, 40, steps].contains(&step) {
                assert_eq!(copy.state_hash(), r.state_hash(), "replay at {step}");
                *copy = restored(&r);
            }
            trace.add(&r, step, before);
            if [3, 20, steps].contains(&step) {
                fs::write(out.join(format!("step-{step}.bin")), r.snapshot()).unwrap();
            }
        }
        let (_, _, f, b, _) = summary(&r);
        peak = peak.max(f);
        biggest = biggest.max(b);
        if !r.units[0].status.alive && dead == 0 {
            dead = step;
        }
    }
    let (cells, parts, _, big, grams) = summary(&r);
    assert_eq!(cells + material(&r), before);
    println!("{} {spot:?} power={power} gone={cells}/{before} dead={dead} pieces={parts} flying_max={peak} big={big}/{biggest} g={grams} traced={} lost_frames={:?} hash={:016x}",
        out.file_name().unwrap().to_string_lossy(),trace.seen.len(),
        r.units[0].seg_gone.iter().enumerate().filter(|(_,gone)|**gone).map(|(i,_)|i+1).collect::<Vec<_>>(),r.state_hash());
    if spots.len() > 1 {
        println!("events {sent}/{} last={last}", spots.len());
    }
    if check {
        assert_eq!(sent, spots.len(), "extend the recording");
        fs::write(out.join("events.csv"), events).unwrap();
        if r.units[0].body.joints.is_some() {
            assert_eq!(trace.seen.len() as u64, cells, "missing source poses");
        }
        trace.save(out);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = Path::new(args.first().expect("OUTPUT"));
    let label = |i: usize, default: &str| args.get(i).cloned().unwrap_or_else(|| default.into());
    let kind = Kind::ALL
        .into_iter()
        .find(|k| format!("{k:?}") == label(1, "Fumarole"))
        .expect("known kind");
    let event = label(2, "core");
    let power = label(3, "9800").parse().unwrap();
    let n = label(4, "100").parse().unwrap();
    let mode = label(5, "both");
    let src = args.get(6).map(|path| fs::read_to_string(path).unwrap());
    assert!(["both", "linked", "legacy", "probe"].contains(&mode.as_str()));
    let registered = field(kind, true, src.as_deref());
    let series = if event == "supports" {
        "L.wall+roof@0~L.wall+roof@10~R.wall+roof@10~R.wall+roof@0"
    } else {
        &event
    };
    let spots = series
        .split('~')
        .map(|s| at(&registered, s))
        .collect::<Vec<_>>();
    if mode == "probe" {
        for strength in [power / 4, power / 2, power, power * 2] {
            let copy = restored(&registered);
            run(
                &folder.join(format!("{kind:?}-{event}")),
                copy,
                &spots,
                strength,
                n,
                false,
            );
        }
        return;
    }
    for variant in ["linked", "legacy"] {
        if mode != "both" && mode != variant {
            continue;
        }
        let r = if variant == "linked" {
            restored(&registered)
        } else {
            field(kind, false, src.as_deref())
        };
        run(
            &folder.join(format!("{kind:?}-{event}-{variant}")),
            r,
            &spots,
            power,
            n,
            true,
        );
    }
}
