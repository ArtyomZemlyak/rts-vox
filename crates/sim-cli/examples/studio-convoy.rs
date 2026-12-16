//! Exercise the live model registry, movement and debris of three distinct
//! assemblies sharing one arena. No direct writes to the simulation state.
//! Use `OUTPUT --fleet` for production rigs, omit the flag for archived controls.
//! `--only cascade|traffic|convoy|column` limits an interactive investigation.
use modding::{explosion::ExplosionConfig, range::RangeLayout};
use sim_core::blast::{battle::Order, BlastRange, SnapshotLimits};
use std::{fs, path::Path};

const NAMES: [&str; 3] = ["fumarole", "iris", "meridian"];

fn fixture(sources: &[RangeLayout], places: &[(usize, i32, i32, u8)]) -> RangeLayout {
    let mut scene = sources[0].clone();
    if places.len() > 3 {
        scene.size = [832, 320, 832];
        let ground = scene.heightfield.as_mut().unwrap();
        ground.size = [26, 26];
        ground.heights.resize(26 * 26, scene.ground_level);
        if !ground.materials.is_empty() {
            ground.materials.resize(26 * 26, ground.materials[0]);
        }
    }
    scene.units.clear();
    scene.clear_unit_bodies();
    let mut first = [None; 3];
    scene.unit_yaws.clear();
    for (i, &(which, x, z, heading)) in places.iter().enumerate() {
        let map = &sources[which];
        let mut u = map.units[0].clone();
        u.at = [x, 80, z];
        scene.units.push(u);
        if let Some(owner) = first[which] {
            scene.unit_body_refs.insert(i, owner);
        } else {
            scene.unit_bodies.insert(i, map.unit_bodies[&0].clone());
            first[which] = Some(i);
        }
        scene.unit_yaws.push(heading);
    }
    let encoded = scene.to_ron().unwrap();
    RangeLayout::from_ron(&encoded).unwrap()
}

fn restore(r: &BlastRange) -> BlastRange {
    let next =
        BlastRange::restore_with_limits(r.config.clone(), &r.snapshot(), SnapshotLimits::DEFAULT)
            .unwrap();
    assert_eq!(r.state_hash(), next.state_hash());
    for (a, b) in r.units.iter().zip(&next.units) {
        assert_eq!(a.seg_frames, b.seg_frames);
        assert_eq!(a.segment_dents(), b.segment_dents());
    }
    next
}
fn save(r: &BlastRange, out: &Path, label: &str) {
    restore(r);
    fs::write(out.join(format!("{label}.bin")), r.snapshot()).unwrap();
    println!(
        "{label} start tick={} hash={:016x} links={:?}",
        r.tick,
        r.state_hash(),
        r.units
            .iter()
            .map(|u| u.seg_frames.len())
            .collect::<Vec<_>>()
    );
}

fn replay(r: &mut BlastRange, ticks: usize, out: &Path, label: &str) {
    let mut copy = restore(r);
    let at = r.units.iter().map(|u| u.at).collect::<Vec<_>>();
    let mut changes = vec![0; r.units.len()];
    let mut last = r
        .units
        .iter()
        .map(|u| u.seg_frames.clone())
        .collect::<Vec<_>>();
    let mut trace = String::from("step,id,x_mm,y_mm,z_mm,phase,blocked,changed,head\n");
    let mut stops = vec![0; r.units.len()];
    let mut travel = vec![0; r.units.len()];
    let mut blocked_wheel = false;
    for step in 0..ticks {
        let past = r
            .units
            .iter()
            .map(|u| (u.motion.pos, u.motion.drive.head, u.motion.phase))
            .collect::<Vec<_>>();
        r.step();
        copy.step();
        if step == 5 || step == 59 {
            assert_eq!(r.state_hash(), copy.state_hash());
            copy = restore(&copy);
        }
        for (i, u) in r.units.iter().enumerate() {
            let changed = u.seg_frames != last[i];
            let [x, y, z] = u.motion.pos.map(|v| (v.raw() as i128 * 100) >> 32);
            trace.push_str(&format!(
                "{step},{i},{x},{y},{z},{},{},{changed},{}\n",
                u.motion.phase, u.motion.blocked, u.motion.drive.head
            ));
            stops[i] += usize::from(u.motion.blocked);
            let (origin, heading, phase) = past[i];
            let advances = origin[0] != u.motion.pos[0] || origin[2] != u.motion.pos[2];
            travel[i] += usize::from(advances);
            if u.motion.blocked && !advances && heading == u.motion.drive.head {
                assert_eq!(
                    phase, u.motion.phase,
                    "rejected movement advanced the gait or axle at tick {}",
                    r.tick
                );
                if u.body.wheel_radius > 0 {
                    blocked_wheel = true;
                    assert!(!changed, "spinning wheel on a completely stopped vehicle");
                }
            }
            if changed {
                changes[i] += 1;
                last[i].clone_from(&u.seg_frames);
            }
        }
    }
    assert_eq!(r.state_hash(), copy.state_hash());
    println!(
        "{label} end tick={} hash={:016x} changes={changes:?} lost={} pieces={}",
        r.tick,
        r.state_hash(),
        r.units.iter().filter(|u| !u.status.alive).count(),
        r.matter.debris.fragments.len()
    );
    fs::write(out.join(format!("{label}-trajectory.csv")), trace).unwrap();
    println!("{label} blocked steps {stops:?} translations {travel:?}");
    if label == "traffic" {
        assert!(blocked_wheel && stops[2] > 0 && stops[2] < ticks && travel[2] + stops[2] == ticks);
    }
    if matches!(label, "convoy" | "column") {
        for (i, u) in r.units.iter().enumerate().take(r.units.len() - 1) {
            assert!(
                u.status.alive
                    && u.at != at[i]
                    && changes[i] == ticks
                    && stops[i] == 0
                    && travel[i] > 0,
                "{i} is not moving"
            );
        }
    }
    fs::write(
        out.join(format!("{label}.hash")),
        format!("{:016x}\n", r.state_hash()),
    )
    .unwrap();
}

// Keep two previously destroyed vehicles in the arena while the third
// breaks. Let the ordinary tick budget accept each successive event.
fn cascade(lineup: &BlastRange, out: &Path) {
    use std::{collections::BTreeSet, fmt::Write};
    let mut scene = restore(lineup);
    for id in [1, 2, 0] {
        let u = &scene.units[id];
        let b = &u.body;
        let mut centres = Vec::new();
        for x in 0..usize::from(b.vol.nx) {
            for y in 0..usize::from(b.vol.ny) {
                for z in 0..usize::from(b.vol.nz) {
                    if b.vol.get(x, y, z) && b.part_at(x, y, z) as u8 == 1 {
                        centres.push(u.world_pos([x, y, z]));
                    }
                }
            }
        }
        let at = centres[centres.len() / 2];
        let mut queued = restore(&scene);
        let mut waited = 0;
        while !scene.scenario_charge(at, 9800) {
            assert!(waited < 120, "no open slot for the next event");
            scene.step();
            queued.step();
            assert_eq!(scene.state_hash(), queued.state_hash());
            waited += 1;
        }
        println!("cascade event {id} at tick {}", scene.tick);
        if id == 0 {
            break;
        }
        let mut check = restore(&scene);
        for _ in 0..120 {
            scene.step();
            check.step();
            assert_eq!(scene.state_hash(), check.state_hash());
            if !scene.units[id].status.alive {
                break;
            }
        }
        assert!(!scene.units[id].status.alive);
    }
    save(&scene, out, "cascade-start");
    let mut copy = restore(&scene);
    for age in 1..=200 {
        scene.step();
        copy.step();
        assert_eq!(scene.state_hash(), copy.state_hash());
        if age == 100 {
            fs::write(
                out.join("cascade-start.hash"),
                format!("{:016x}\n", scene.state_hash()),
            )
            .unwrap();
        }
        if age == 52 {
            copy = restore(&scene);
        }
    }
    let mut rows = String::from("id,source,group,count,settled\n");
    let mut unique = BTreeSet::new();
    let mut totals = [(0usize, 0usize, 0usize); 3];
    for f in &scene.matter.debris.fragments {
        let Some(c) = &f.chunk else {
            assert!(f.paint.is_none());
            continue;
        };
        let id = usize::from(c.template);
        let b = scene.units[id].authored_template().unwrap();
        assert!(c.uses_cell_contacts(), "missing contact grid on fragment {}", f.id);
        let g = c.segment.map_or(0, |s| usize::from(s) + 1);
        let volume = if g == 0 {
            &b.vol
        } else {
            &b.segments[g - 1].body.vol
        };
        for p in &c.cells {
            let [x, y, z] = p.map(usize::from);
            assert!(volume.get(x, y, z) && unique.insert((id, g, *p)));
        }
        totals[id].0 += 1;
        totals[id].1 += c.cells.len();
        totals[id].2 += usize::from(!f.resting);
        writeln!(
            &mut rows,
            "{},{id},{g},{},{}",
            f.id,
            c.cells.len(),
            f.resting
        )
        .unwrap();
    }
    for (id, u) in scene.units.iter().enumerate() {
        let b = u.authored_template().unwrap();
        let n = b.solid_count() + b.segments.iter().map(|s| s.body.solid_count()).sum::<u32>();
        println!(
            "cascade {} parts/cells/flying {:?} of {n}",
            NAMES[id], totals[id]
        );
        assert!(!u.status.alive);
        assert_eq!(totals[id].1, n as usize);
    }
    fs::write(out.join("cascade.csv"), rows).unwrap();
    save(&scene, out, "cascade-remains");
}

fn main() {
    let dir = std::env::args_os().nth(1).expect("output directory");
    let mut args = std::env::args().skip(2);
    let mut fleet_drives = false;
    let mut only = None;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--fleet" => fleet_drives = true,
            "--only" => {
                let name = args.next().expect("expected case name");
                assert!(matches!(
                    name.as_str(),
                    "cascade" | "traffic" | "convoy" | "column"
                ));
                only = Some(name);
            }
            _ => panic!("unknown option {flag}"),
        }
    }
    let enabled = |case: &str| only.as_deref().is_none_or(|name| case == name);
    let out = Path::new(&dir);
    fs::create_dir_all(out).unwrap();
    let config =
        ExplosionConfig::from_ron(&fs::read_to_string("data/explosion.ron").unwrap()).unwrap();
    let root = if fleet_drives {
        "data/asset-studio/fleet"
    } else {
        "data/asset-studio"
    };
    let maps = NAMES.map(|name| {
        RangeLayout::from_ron(&fs::read_to_string(format!("{root}/{name}/scene.ron")).unwrap())
            .unwrap()
    });
    let layout = fixture(
        &maps,
        &[(0, 270, 291, 2), (1, 367, 366, 2), (2, 173, 216, 2)],
    );
    let mut lineup = BlastRange::with_layout(config.clone(), layout).unwrap();
    for _ in 0..31 {
        lineup.step();
    }
    assert_eq!(
        lineup
            .units
            .iter()
            .map(|u| u.body.segments.len())
            .collect::<Vec<_>>(),
        [1, 12, 4]
    );
    save(&lineup, out, "showcase");
    if enabled("cascade") {
        cascade(&lineup, out);
    }

    let starts = (0..8)
        .map(|i| {
            (
                i % 3,
                118 + 197 * (i / 2) as i32,
                131 + 322 * (i % 2) as i32,
                0,
            )
        })
        .collect::<Vec<_>>();
    let free = [
        (0, 160, 100, 0),
        (1, 204, 362, 0),
        (2, 424, 100, 0),
        (0, 424, 362, 0),
        (1, 684, 100, 0),
        (2, 684, 362, 0),
        (0, 424, 631, 0),
        (1, 684, 694, 0),
    ];
    // Each lane contains one drive type. Spacing leaves room for the
    // front row to travel the full 50 ticks without hitting an arena wall.
    let mut column = (0..32)
        .map(|i| {
            (
                ((i / 4) % 3) as usize,
                80 + 130 * (i % 4),
                70 + 99 * (i / 4),
                0,
            )
        })
        .collect::<Vec<_>>();
    column[31] = (1, 760, 763, 0);
    for (name, fleet, ticks, turn) in [
        ("traffic", starts.as_slice(), 260, 1),
        ("convoy", free.as_slice(), 260, 1),
        ("column", column.as_slice(), 50, 0),
    ] {
        if !enabled(name) {
            continue;
        }
        let mut layout = fixture(&maps, fleet);
        if name == "traffic" {
            // The production rover turns on a smaller circle. Place the idle
            // neighbour on its path to exercise the same stop / axle guard.
            layout.units[7].at = if fleet_drives {
                [295, 80, 276]
            } else {
                [709, 80, 719]
            };
        }
        layout.units[fleet.len() - 1].allied = false;
        let mut race = BlastRange::with_layout(config.clone(), layout).unwrap();
        race.start_battle().unwrap();
        for i in 0..fleet.len() - 1 {
            let p = race.units[i].at;
            assert!(race.battle_order(
                i,
                Order::Pilot {
                    throttle: 1,
                    turn,
                    aim: [p[0] + 40, p[1] + 24, p[2]],
                    fire: false
                },
                None
            ));
        }
        save(&race, out, name);
        replay(&mut race, ticks, out, name);
    }
}
