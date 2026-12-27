//! Matched combat saves and per-tick measurements on the actual proving ground.
//! From the repository root, run this binary with a case and a new output
//! directory. The optional third argument --drive adds one approach to the
//! wreck after capture. No display, PBR packs or graphics hardware required.
//!
//! Cases: salvo (three weapons), blast and annihilation (charges at a
//! tank's core), open (empty control lane). Only the latter three can drive.
//! Save coordinates are decimetres and motion uses signed Q32.32. The
//! sample at tick 45 precedes the optional movement order. Ground heights
//! exclude loose debris and units. surface.csv samples 128 by 128 ground
//! columns in contiguous decimetres around the target. Column headers after
//! tick,z_dm give the X coordinate. Verified files are written only after
//! the simulation has also run from the on-disk snapshot.
use modding::{
    explosion::ExplosionConfig,
    range::{RangeEditor, RangeLayout, RangeLoadout, RangeUnitDef, RangeUnitKind},
};
use sim_core::blast::{battle::Order, BlastRange, FLOOR};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Salvo,
    Blast,
    Annihilation,
    Open,
}

impl Case {
    fn parse(s: &str) -> Self {
        match s {
            "salvo" => Self::Salvo,
            "blast" => Self::Blast,
            "annihilation" => Self::Annihilation,
            "open" => Self::Open,
            _ => panic!("expected salvo, blast, annihilation or open"),
        }
    }
    fn preset(self) -> ExplosionConfig {
        let source = if self == Case::Annihilation {
            include_str!("../../../../data/anni-cannon.ron")
        } else {
            include_str!("../../../../data/explosion.ron")
        };
        ExplosionConfig::from_ron(source).expect("weapon preset")
    }
    fn duration(self) -> u32 {
        if self == Case::Salvo {
            110
        } else {
            45
        }
    }
    fn apply(self, r: &mut BlastRange) {
        if self == Case::Salvo {
            r.start_battle().expect("three clear lanes");
            for i in 0..3 {
                assert!(r.battle_order(i, Order::Attack(i + 3), None));
            }
        } else {
            r.start_free_control().expect("open range");
            if self != Case::Open {
                let u = &r.units[3];
                let (x, y, z) = u.body.core;
                let at = u.world_pos([x, y, z].map(usize::from));
                let power = if self == Case::Blast { 3500 } else { 1000 };
                assert!(r.scenario_charge(at, power));
            }
        }
    }
}

fn place(case: Case) -> RangeLayout {
    use RangeLoadout::{Annihilation, Blast, Kinetic};
    use RangeUnitKind::{Strider, Tank};
    let scene =
        fs::read_to_string("data/range-proving-ground-v2.ron").expect("run from repository root");
    let raw = RangeLayout::from_ron(&scene).expect("proving ground");
    let editor = RangeEditor::from_ron(include_str!("../../../../data/range-editor.ron"))
        .expect("range editor");
    let y = raw.ground_level.max(FLOOR + editor.subsoil_units);
    let mut map = raw.with_ground_level(y).expect("playable ground");
    let key = modding::ground_survey::terrain_key(&map);
    map.units.clear();
    map.unit_yaws.clear();
    map.unit_bodies.clear();
    map.unit_body_refs.clear();
    map.economy = None;
    map.ready = None;
    map.shields.clear();
    map.endless_battle = true;
    map.idle_enemies = true;
    assert!(!map.allow_overlap, "use the ordinary placement validator");
    let mut add = |allied, kind, at, weapon| {
        map.units.push(RangeUnitDef {
            allied,
            kind,
            at,
            weapon,
        })
    };
    add(true, Tank, [5400, y, 3590], Some(Blast));
    add(true, Tank, [5560, y, 3590], Some(Kinetic));
    add(true, Tank, [5720, y, 3590], Some(Annihilation));
    if case != Case::Open {
        add(false, Tank, [5400, y + 2, 3920], None);
    }
    add(false, Strider, [5560, y, 3890], None);
    add(false, Tank, [5720, y + 2, 3920], None);
    map.validate().expect("combat layout");
    assert_eq!(key, modding::ground_survey::terrain_key(&map));
    println!("Terrain {key:016x}");
    map
}

fn one_worker(s: &mut BlastRange) {
    assert!(s.battle_mode());
    assert!(s.set_physics_workers(1));
    assert!(s.set_navigation_workers(1));
}

fn observe(s: &BlastRange, case: Case, rows: &mut String) {
    let fs = &s.matter.debris.fragments;
    let moving = fs.iter().filter(|f| !f.resting).count();
    let groups = fs
        .iter()
        .filter(|f| !f.resting && f.chunk.is_some())
        .count();
    let painted = fs.iter().filter(|f| f.paint.is_some()).count();
    let flames = s.combustion.sources(&s.units, &s.matter);
    let impacts = s
        .battle
        .impacts
        .iter()
        .map(|h| format!("{:?}@{}/{}/{}", h.weapon, h.at[0], h.at[1], h.at[2]))
        .collect::<Vec<_>>()
        .join("|");
    let sources = flames
        .iter()
        .map(|p| {
            let [x, y, z] = p.at.map(|v| v.raw());
            let unit = p.unit.map_or_else(|| "spill".into(), |u| u.to_string());
            format!("{unit}@{x}/{y}/{z}")
        })
        .collect::<Vec<_>>()
        .join("|");
    let [x, y, z] = s.units[0].motion.pos.map(|v| v.raw());
    write!(
        rows,
        "{},{impacts},{},{},{moving},{groups},{painted},{},{},{sources},{x},{y},{z},{}",
        s.tick,
        s.removed,
        fs.len(),
        s.combustion.consumed,
        s.combustion.generated_heat,
        u8::from(s.units[0].motion.blocked)
    )
    .unwrap();
    // Record the actual tolerance and path. Crossing the wreck's centre,
    // completing the order and stopping in front of it are different observations.
    let m = &s.units[0].motion;
    let waypoints = m
        .path
        .iter()
        .skip(m.cursor)
        .map(|p| format!("{}/{}", p[0], p[1]))
        .collect::<Vec<_>>()
        .join("|");
    let dest = m
        .destination
        .map(|[x, z]| format!("{x}/{z}"))
        .unwrap_or_default();
    write!(
        rows,
        ",{},{},{},{},{},{dest},{waypoints}",
        m.arrival,
        m.drive.vel.raw(),
        m.drive.head,
        u8::from(m.searching()),
        u8::from(m.partial_path)
    )
    .unwrap();
    // Always use the same three lanes in the CSV, including the empty one.
    for i in 3..6 {
        if i == 3 && case == Case::Open {
            rows.push_str(",,,,,");
            continue;
        }
        let u = &s.units[i - usize::from(case == Case::Open)];
        let st = &u.status;
        write!(
            rows,
            ",{},{},{},{},{}",
            st.attached,
            u8::from(st.alive),
            u8::from(st.engine),
            u8::from(st.weapon),
            u8::from(st.sensor)
        )
        .unwrap();
    }
    rows.push('\n');
}

fn surface(s: &BlastRange, x: i32, z: i32) -> i32 {
    let h = (120..=438)
        .rev()
        .find(|&y| sim_core::blast::material(&s.world, [x, y, z]) != 0)
        .expect("lane inventory needs a solid floor")
        + 1;
    assert!(h < 439, "lane inventory clipped the surface");
    h
}

fn height_patch(s: &BlastRange, case: Case, rows: &mut String) {
    // The leftmost target in the camera (the high-X lane) receives the
    // annihilation round in the salvo. Single charges use the low-X lane.
    let x = if case == Case::Salvo { 5720 } else { 5400 };
    if rows.is_empty() {
        rows.push_str("tick,z_dm");
        for i in x - 64..x + 64 {
            write!(rows, ",{i}").unwrap();
        }
        rows.push('\n');
    }
    for z in 3920 - 64..3920 + 64 {
        write!(rows, "{},{z}", s.tick).unwrap();
        for i in x - 64..x + 64 {
            write!(rows, ",{}", surface(s, i, z)).unwrap();
        }
        rows.push('\n');
    }
}

fn cross_sections(s: &BlastRange, rows: &mut String) {
    // Surface across the first lane, including shoulders on both sides of
    // the nominal tank track. The back of this window reaches the hangar.
    for z in (3810..=4140).step_by(5) {
        for dx in [-55, -35, -16, 0, 16, 35, 55] {
            let x = 5400 + dx;
            let surface = surface(s, x, z);
            writeln!(rows, "{},{x},{z},{surface}", s.tick).unwrap();
        }
    }
}

#[derive(PartialEq)]
struct TerrainLog {
    profiles: String,
    patch: String,
}

fn flight(s: &mut BlastRange, case: Case, drive: bool) -> (u64, u64, String, TerrainLog) {
    let mut terrain = TerrainLog {
        profiles: String::from("tick,x_dm,z_dm,surface_dm\n"),
        patch: String::new(),
    };
    let impact_tick = if case == Case::Salvo { 84 } else { 1 };
    cross_sections(s, &mut terrain.profiles);
    height_patch(s, case, &mut terrain.patch);
    let mut trace = String::from(concat!(
        "tick,contacts,removed,fragments,moving,moving_groups,painted,fuel_spent,heat,",
        "sources_q32,x_q32,y_q32,z_q32,blocked,arrival_dm,speed_q32,heading,searching,",
        "partial,destination_dm,path_dm"
    ));
    for x in [5400, 5560, 5720] {
        for field in ["attached", "alive", "engine", "weapon", "sensor"] {
            write!(&mut trace, ",x{x}_{field}").unwrap();
        }
    }
    trace.push('\n');
    observe(s, case, &mut trace);
    while s.tick < case.duration() {
        s.step();
        observe(s, case, &mut trace);
        if s.tick == impact_tick {
            height_patch(s, case, &mut terrain.patch);
        }
    }
    let end = s.state_hash();
    cross_sections(s, &mut terrain.profiles);
    height_patch(s, case, &mut terrain.patch);
    if drive {
        assert!(s.battle_order(0, Order::Move, Some([5400, 3990])));
        for _ in 0..320 {
            s.step();
            observe(s, case, &mut trace);
        }
    }
    (end, s.state_hash(), trace, terrain)
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    assert!(
        (args.len() == 2 || args.len() == 3 && args[2] == "--drive"),
        "damage_fixture CASE NEW_DIRECTORY [--drive]"
    );
    let case = Case::parse(args[0].to_str().expect("case name"));
    let drive = args.len() == 3;
    assert!(
        !drive || case != Case::Salvo,
        "drive is for the single-target comparisons"
    );
    let out = Path::new(&args[1]);
    if let Some(parent) = out.parent().filter(|s| !s.as_os_str().is_empty()) {
        fs::create_dir_all(parent).expect("fixture parent");
    }
    fs::create_dir(out).expect("provide a new fixture directory");
    let config = case.preset();
    let mut s = BlastRange::with_layout(config, place(case)).expect("range simulation");
    one_worker(&mut s);
    case.apply(&mut s);
    let initial = s.state_hash();
    let file = out.join("start.bin");
    fs::write(&file, s.snapshot()).expect("write fixture");
    let (end, final_hash, rows, ground) = flight(&mut s, case, drive);
    drop(s);
    let bytes = fs::read(&file).expect("read fixture");
    let mut replay = BlastRange::restore(config, &bytes).expect("restore fixture");
    assert_eq!(initial, replay.state_hash());
    assert!(replay.snapshot() == bytes, "snapshot is not stable");
    one_worker(&mut replay);
    let (replayed, driven, again, check) = flight(&mut replay, case, drive);
    assert_eq!(end, replayed);
    assert_eq!(final_hash, driven);
    assert!(
        rows == again,
        "per-tick damage or movement changed after loading"
    );
    assert!(ground == check, "ground changed after loading");
    fs::write(out.join("ground.csv"), ground.profiles).expect("write cross sections");
    fs::write(out.join("surface.csv"), ground.patch).expect("write native heights");
    fs::write(out.join("ticks.csv"), rows).expect("write observations");
    let rate = sim_core::TICKS_PER_SECOND;
    let tick = replay.tick;
    let frame = case.duration();
    let receipt = format!(
        "case {case:?}\nrate {rate}\nstart {initial:016x}\n\
         frame {frame} {end:016x}\nfinal {tick} {final_hash:016x}\n"
    );
    fs::write(out.join("verified.txt"), &receipt).expect("write proof");
    print!("{receipt}");
}
