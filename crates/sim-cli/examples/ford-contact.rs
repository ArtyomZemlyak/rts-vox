//! Proving Ground v2 water contact at the south bank. Run with exactly one
//! of tank, strider, charge and a new output directory. Load start.bin with
//! the matching model catalogue and --weapon shell. A run compares the
//! continuous simulation to that file, including the water column each tick.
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
fn main() {
    let mut argv = env::args().skip(1);
    let which = argv.next().expect("tank, strider or charge");
    let dir = PathBuf::from(argv.next().expect("new directory"));
    assert!(argv.next().is_none());
    let (kind, x, z, ticks) = match which.as_str() {
        "tank" => (Kind::Tank, 3447, 4170, 225),
        "strider" => (Kind::Strider, 3445, 4176, 234),
        "charge" => (Kind::Tank, 3447, 4170, 65),
        _ => panic!("expected tank, strider or charge"),
    };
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
