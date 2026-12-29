//! Proving Ground v2 water contact at the south bank. Run with exactly one
//! of tank, strider, charge and a new output directory. Load start.bin with
//! the matching model catalogue and --weapon shell. A run compares the
//! continuous simulation to that file, including the water column each tick.
//!
//! Optional: tank|strider <new-dir> --mid [--start archive.bin] [--workers N].
//! Compare a live crossing to its mid-contact restore, then optionally restore
//! once more with N workers. This separate mode writes only text receipts.
//!
//! Studio: tank|strider <new-dir> --scene FILE.ron --ford X Z U W [--ticks N]
//! Use --ford-x to cross along X. Override the centre line with --from X Z
//! and --to X Z, or specify just the two points for an unrestricted route.
#[path = "ford_contact/scene.rs"]
mod scene;
#[path = "../src/fixture.rs"]
mod fixture;

use modding::range::{RangeEditor, RangeLayout, RangeUnitDef, RangeUnitKind as Kind};
use sim_core::blast::{BlastRange, FLOOR};
use std::{env, fmt::Write as _, fs, path::PathBuf};

const AIM: [i32; 2] = [3440, 4450];
const SPLASH: [u32; 2] = [3471, 4288];

fn crossing(kind: Kind, x: i32, z: i32) -> BlastRange {
    let raw =
        RangeLayout::from_ron(include_str!("../../../data/range-proving-ground-v2.ron")).unwrap();
    let editor = RangeEditor::from_ron(include_str!("../../../data/range-editor.ron")).unwrap();
    let ground = raw.ground_level.max(FLOOR + editor.subsoil_units);
    let mut map = raw.with_ground_level(ground).unwrap();
    map.units.clear();
    map.unit_yaws.clear();
    map.unit_bodies.clear();
    map.unit_body_refs.clear();
    map.economy = None;
    map.ready = None;
    map.shields.clear();
    map.endless_battle = true;
    map.idle_enemies = true;
    let base = map.heightfield.as_ref().unwrap().height(x, z).unwrap();
    map.units.extend([
        RangeUnitDef {
            allied: true,
            kind,
            at: [x, base, z],
            weapon: None,
        },
        RangeUnitDef {
            allied: false,
            kind: Kind::Tank,
            at: [8500, ground, 8100],
            weapon: None,
        },
    ]);
    let gates = sim_core::blast::placement::Validator::default();
    for dy in 0..28 {
        map.units[0].at[1] = base + dy;
        if gates.validate(&map).is_ok() {
            break;
        }
    }
    gates.validate(&map).expect("dry bank placement");
    map.validate().expect("range layout");
    let key = modding::ground_survey::terrain_key(&map);
    println!("terrain={key:016x} rate={}", sim_core::TICKS_PER_SECOND);
    BlastRange::with_layout(fixture::config(), map).expect("range")
}

fn serial(r: &mut BlastRange) {
    assert!(r.battle_mode() && r.set_physics_workers(1) && r.set_navigation_workers(1));
}

#[derive(Debug, PartialEq, Eq)]
struct Contact {
    tick: u32,
    at: [i32; 3],
    vel: i64,
    under: u32,
    wet: bool,
    pond: u32,
    mass: u64,
}
fn contact(r: &BlastRange) -> Contact {
    let actor = &r.units[0];
    let [x, y, z] = actor.motion.pos.map(|v| v.to_int_trunc().max(0) as u32);
    let column = |x, z| (265..345).map(|h| r.water.amount([x, h, z])).sum();
    let wet = (y.saturating_sub(4)..=y + 2).any(|h| r.water.amount([x, h, z]) > 0);
    Contact {
        tick: r.tick,
        at: actor.at,
        vel: actor.motion.drive.vel.raw(),
        under: column(x, z),
        wet,
        pond: column(SPLASH[0], SPLASH[1]),
        mass: r.water.stats().units,
    }
}
// Optional proof, entirely separate from the original start.bin replay.
// A single world is alive at any time. Reuse one scratch buffer for water
// every tick and full engine hashes only at selected checkpoints.
#[derive(Debug, PartialEq, Eq)]
struct Sample {
    unit: Contact,
    pos: [i64; 3],
    core: [i32; 3],
    alive: bool,
    blocked: bool,
    cells: usize,
    active: usize,
    absorbed: u64,
    vapor: u64,
    delta_revision: u64,
    water: u64,
    scene: Option<u64>,
}

fn sample(r: &BlastRange, before: u64, mid: u32, end: u32, buf: &mut fx::blob::Blob) -> Sample {
    use std::{collections::hash_map::DefaultHasher, hash::Hasher};
    let tick = r.tick;
    let actor = &r.units[0];
    let (a, b, c) = actor.body.core;
    let s = r.water.stats();
    // Public canonical water encoding includes all occupied coordinates and
    // amounts, the work queue, moisture, fall, heat and pressure state.
    buf.v.clear();
    r.water.save(buf);
    let mut digest = DefaultHasher::new(); // Compare within this executable only.
    digest.write(&buf.v);
    let water = digest.finish();
    let key = tick == 0 || tick == mid || tick == mid + 1 || tick == end
        || matches!(tick, 96 | 197 | 203 | 211 | 220 | 225);
    Sample {
        unit: contact(r),
        pos: actor.motion.pos.map(|v| v.raw()),
        core: actor.world_pos([a, b, c].map(usize::from)),
        alive: actor.status.alive,
        blocked: actor.motion.blocked,
        cells: s.cells,
        active: s.active,
        absorbed: s.absorbed_units,
        vapor: s.vapor_units,
        // Loading reconstructs the mesh revision. No previous step exists in
        // the restored world at mid, so compare increments from mid+1.
        delta_revision: if tick == mid { 0 } else { r.water.revision().wrapping_sub(before) },
        water,
        scene: key.then(|| r.state_hash_with_scratch(buf)),
    }
}

fn check_tail(
    checkpoint: &[u8],
    rows: &[Sample],
    mid: u32,
    end: u32,
    workers: usize,
    buf: &mut fx::blob::Blob,
) {
    let mut r = BlastRange::restore(fixture::config(), checkpoint).expect("restore wet checkpoint");
    assert_eq!(r.tick, mid);
    assert!(r.snapshot().as_slice() == checkpoint, "noncanonical wet checkpoint t={mid}");
    assert!(r.set_physics_workers(workers) && r.set_navigation_workers(workers));
    for tick in mid..=end {
        let before = r.water.revision();
        if tick > mid {
            r.step();
        }
        let actual = sample(&r, before, mid, end, buf);
        assert_eq!(&rows[tick as usize], &actual, "first mismatch tick={tick} workers={workers}");
    }
    println!("matched wet restore {mid}..={end}, workers={workers}");
}

fn proof(
    kind: Kind,
    origin: [i32; 2],
    end: u32,
    dir: &std::path::Path,
    mut args: impl Iterator<Item = String>,
) {
    let mut archive = None;
    let mut compare = None;
    while let Some(key) = args.next() {
        match key.as_str() {
            "--start" if archive.is_none() => {
                archive = Some(PathBuf::from(args.next().expect("--start <file.bin>")));
            }
            "--workers" if compare.is_none() => {
                let n = args.next().expect("--workers N").parse::<usize>().expect("worker count");
                assert!((1..=8).contains(&n), "expected 1..=8 workers");
                compare = Some(n);
            }
            _ => panic!("expected --mid [--start file.bin] [--workers N]"),
        }
    }
    let mid = if kind == Kind::Tank { 100 } else { 73 };
    let [x, z] = origin;
    let mut sim = if let Some(path) = archive {
        let bytes = fs::read(&path).expect("read supplied ford snapshot");
        let r = BlastRange::restore(fixture::config(), &bytes)
            .expect("archive rejected: check save version, Foundry catalogue and configuration");
        assert!(r.snapshot() == bytes, "archive did not round-trip exactly");
        println!("archive={}", path.display());
        r // The archived move order is already present.
    } else {
        let mut r = crossing(kind, x, z);
        serial(&mut r);
        r.start_battle().unwrap();
        fixture::order_move(&mut r, 0, AIM);
        r
    };
    assert_eq!(sim.tick, 0, "expected the beginning of a crossing");
    assert_eq!(sim.units[0].kind, kind);
    let [sx, _, sz] = sim.units[0].at;
    assert_eq!([sx, sz], origin, "wrong ford start");
    serial(&mut sim);
    fs::create_dir(dir).expect("new proof directory");

    let mut buf = fx::blob::Blob::new();
    let mut rows = Vec::with_capacity(end as usize + 1);
    let mut checkpoint = Vec::new();
    let mut csv = String::from(
        "tick,contact,column,pond,mass,cells,active,absorbed,vapor,revision,revision_step,water_hash,state_hash\n",
    );
    for tick in 0..=end {
        let before = sim.water.revision();
        if tick != 0 {
            sim.step();
        }
        assert_eq!(sim.tick, tick);
        let row = sample(&sim, before, mid, end, &mut buf);
        if tick == mid {
            assert!(row.unit.wet && row.unit.under > 0, "expected real contact at {mid}");
            checkpoint = sim.snapshot();
        }
        let hash = row.scene.map_or_else(String::new, |value| format!("{value:016x}"));
        writeln!(
            csv, "{tick},{},{},{},{},{},{},{},{},{},{},{:016x},{hash}",
            u8::from(row.unit.wet), row.unit.under, row.unit.pond, row.unit.mass, row.cells,
            row.active, row.absorbed, row.vapor, sim.water.revision(), row.delta_revision, row.water,
        ).unwrap();
        rows.push(row);
    }
    assert!(rows[0].unit.pond > 0 && !rows[0].unit.wet);
    assert!(rows.iter().any(|s| s.unit.at[2] >= AIM[1] - 5), "far bank not reached");
    let tail = &rows[end as usize];
    assert!(tail.alive && !tail.unit.wet);
    drop(sim);
    fs::write(dir.join("reference.csv"), csv).unwrap();
    check_tail(&checkpoint, &rows, mid, end, 1, &mut buf);
    let workers = compare.unwrap_or(1);
    if workers != 1 {
        check_tail(&checkpoint, &rows, mid, end, workers, &mut buf);
    }
    let result = format!(
        "{kind:?} start={:016x} mid={mid}:{:016x} end={end}:{:016x} serial=1 compare={workers}",
        rows[0].scene.unwrap(), rows[mid as usize].scene.unwrap(), tail.scene.unwrap(),
    );
    fs::write(dir.join("verified-mid.txt"), format!("{result}\n")).unwrap();
    println!("{result}");
}

fn main() {
    let mut argv = env::args().skip(1);
    let which = argv.next().expect("tank, strider or charge");
    let dir = PathBuf::from(argv.next().expect("new directory"));
    let (kind, x, z, ticks) = match which.as_str() {
        "tank" => (Kind::Tank, 3447, 4170, 225),
        "strider" => (Kind::Strider, 3445, 4176, 234),
        "charge" => (Kind::Tank, 3447, 4170, 65),
        _ => panic!("expected tank, strider or charge"),
    };
    if let Some(flag) = argv.next() {
        if flag == "--scene" && which != "charge" {
            if let Err(error) = scene::run(kind, &dir, argv) {
                eprintln!("ford-contact: {error}");
                std::process::exit(1);
            }
            return;
        }
        assert!(flag == "--mid" && which != "charge", "expected tank|strider <new-dir> --mid");
        return proof(kind, [x, z], ticks, &dir, argv);
    }
    fs::create_dir(&dir).expect("create a new output directory");
    let mut sim = crossing(kind, x, z);
    serial(&mut sim);
    let charge = which == "charge";
    if charge {
        sim.start_free_control().expect("charge setup");
        let [x, z] = SPLASH;
        let h = (265..345)
            .rev()
            .find(|&h| sim.water.amount([x, h, z]) > 0)
            .expect("flooded aim point");
        let at = [x as i32, h as i32 + 2, z as i32];
        assert!(sim.scenario_charge(at, 2200));
        println!("charge={at:?}");
    } else {
        sim.start_battle().unwrap();
        fixture::order_move(&mut sim, 0, AIM);
    }
    let file = dir.join("start.bin");
    let head = sim.state_hash();
    fs::write(&file, sim.snapshot()).unwrap();
    let mut rows = vec![contact(&sim)];
    assert!(rows[0].pond > 0);
    while sim.tick < ticks {
        sim.step();
        rows.push(contact(&sim));
    }
    let tail = sim.state_hash();
    drop(sim);
    let bytes = fs::read(file).unwrap();
    let mut replay = BlastRange::restore(fixture::config(), &bytes).expect("restore");
    assert!(bytes == replay.snapshot(), "noncanonical checkpoint");
    drop(bytes);
    assert_eq!(head, replay.state_hash());
    serial(&mut replay);
    let mut csv = String::from("tick,x,y,z,speed_raw,column,contact,pond,mass\n");
    for row in &rows {
        if row.tick > 0 {
            replay.step();
        }
        assert_eq!(row, &contact(&replay));
        let [x, y, z] = row.at;
        writeln!(
            csv,
            "{},{x},{y},{z},{},{},{},{},{}",
            row.tick,
            row.vel,
            row.under,
            u8::from(row.wet),
            row.pond,
            row.mass
        )
        .unwrap();
    }
    assert_eq!(tail, replay.state_hash());
    let wet = rows.iter().filter(|r| r.wet).count();
    if charge {
        assert!(
            rows.iter().any(|r| r.pond != rows[0].pond),
            "water not disturbed"
        );
    } else {
        assert!(wet > 0 && !rows[0].wet && !rows.last().unwrap().wet);
        assert!(
            rows.iter().any(|r| r.at[2] >= AIM[1] - 5),
            "far bank not reached"
        );
        assert!(replay.units[0].status.alive);
    }
    fs::write(dir.join("contact.csv"), csv).unwrap();
    fs::write(
        dir.join("verified.txt"),
        format!("{head:016x} {tail:016x} {ticks}\n"),
    )
    .unwrap();
    println!("replayed {which} ticks={ticks} wet={wet} {head:016x} -> {tail:016x}");
}
