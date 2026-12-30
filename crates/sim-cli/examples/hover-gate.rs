//! Offline wake witnesses. Use --features foundry to match default blast.
//! A diagnostic thermal pulse deliberately precedes the next full tick.
//! Ordinary player pilot input. No weapon, velocity edit or synthesized water impulse.
#[path = "../src/fixture.rs"]
mod fixture;

use fx::Fx;
use modding::range::{RangeBlock, RangeLayout, RangeUnitKind as Kind};
use sim_core::blast::{battle::Order, BlastRange};
use std::{env, fs, path::Path};

fn serial(r: &mut BlastRange) {
    assert!(r.set_physics_workers(1) && r.set_navigation_workers(1));
}

fn lane(kind: Kind, x: i32) -> BlastRange {
    let mut m = RangeLayout::from_ron(include_str!("../../../data/fixture-drive.ron")).unwrap();
    m.units.truncate(1);
    m.unit_yaws.truncate(1);
    m.units[0].kind = kind;
    // The tracked water probe reaches only 4 dm down. Leave more
    // clearance for hovering craft (12 dm probe) over the same water.
    let deck = if kind == Kind::Tank { 21 } else { 24 };
    m.units[0].at = [x, deck, 384];
    // Preserve the 60 wet chunks and the full eight-frame moving window.
    // A 120 dm/s hull can reach x=345 after the spray-aligned fork.
    let (entry, exit) = (256, 352);
    let mut block = |min, max, material| m.blocks.push(RangeBlock { min, max, material });
    block([72, 16, 336], [560, 17, 432], 2);
    // Flat, dry approaches. Acceleration pitches the whole bounding box
    // into the pool long before the centre of a long hull reaches it.
    block([72, 17, 336], [entry, deck, 432], 2);
    block([exit, 17, 336], [560, deck, 432], 2);
    // Track centres at z=372 and 396 interpolate terrain at z=357,373,
    // 389,405 (5 dm detail, 16 dm grid). Both interpolation neighbours
    // must be on each runner. The centre remains open to the water.
    for (a, b) in [(336, 344), (356, 378), (388, 408), (416, 432)] {
        block([entry, 17, a], [exit, deck, b], 2);
    }
    // 12 * (2 + 2 + 1) wet chunks fit a single 64-chunk upload budget.
    for (a, b) in [(344, 356), (378, 388), (408, 416)] {
        block([entry, 17, a], [exit, 19, b], modding::water::MATERIAL);
    }
    m.validate().expect("invalid water lane");
    let mut r = BlastRange::with_layout(fixture::config(), m).expect("lane");
    serial(&mut r);
    r.start_free_control().expect("free control");
    assert_eq!(r.units.len(), 1);
    assert_eq!(r.units[0].kind, kind);
    for _ in 0..40 {
        r.step();
    }
    r
}

fn damage(r: &mut BlastRange) {
    let u = &r.units[0];
    let fuel = r.combustion.reservoir_cell(u);
    let mass = u.mobility.inverse_mass;
    // Part::Engine as in drive_fixture. Physical adjacency alone need
    // not connect the reservoir to the chassis across a Foundry seam.
    let engine = |p: [u8; 3]| {
        let [x, y, z] = p.map(usize::from);
        u.body.vol.get(x, y, z) && u.body.part_at(x, y, z) as u8 == 2
    };
    let joints = u.body.joints.as_deref().expect("Foundry assembly");
    let mut links = std::collections::BTreeSet::new();
    let mut studs = 0;
    for &(lo, axis) in joints.pins() {
        let mut hi = lo;
        hi[usize::from(axis)] += 1;
        for mut p in [lo, hi].into_iter().filter(|&p| engine(p)) {
            studs += 1;
            // These stock bays allow a rectilinear path to every engine
            // stud. Fail on a different design rather than assume a bond.
            for a in [2, 1, 0] {
                while p[a] != fuel[a] {
                    links.insert(p);
                    let mut q = p;
                    q[a] = if p[a] < fuel[a] { p[a] + 1 } else { p[a] - 1 };
                    assert!(
                        engine(q) && joints.joins(p, q, a),
                        "open link {p:?} to {q:?}"
                    );
                    p = q;
                }
            }
        }
    }
    let cells = fixture::root_cells(r, 0, |p| {
        // Keep face and edge neighbours of the reservoir. A bay without
        // separate studs retains its complete original 3x3x3 support.
        let d = [0, 1, 2].map(|a| p[a].abs_diff(fuel[a]));
        let near = d.iter().all(|&v| v <= 1) && (studs == 0 || d.contains(&0));
        engine(p) && !near && !links.contains(&p) && (d[0] != 0 || d[2] != 0)
    });
    println!("preserved engine studs={studs} link_cells={}", links.len());
    assert!(!cells.is_empty(), "no eligible engine cells");
    let before = r.thermals.melted;
    fixture::melt(r, 0, 0, &cells);
    // Run exactly the public melt phase now. A full tick with the raw dose
    // would first expose the neighbouring reservoir to ignition.
    r.thermals
        .step(&mut r.units, &mut r.matter, &r.thermal_tuning);
    assert_eq!(r.thermals.melted - before, cells.len() as u64);
    let u = &r.units[0];
    assert!(cells.iter().all(|p| {
        let [x, y, z] = p.map(usize::from);
        !u.body.vol.get(x, y, z) && u.removed.contains(p)
    }));
    assert!(u.status.alive && !u.status.engine && u.mobility.inverse_mass > mass);
    println!(
        "diagnostic engine melt={} fuel_anchor={fuel:?}",
        cells.len()
    );
}

#[derive(Debug, PartialEq, Eq)]
struct Sample {
    pos: [Fx; 3],
    velocity: Fx,
    connected: Fx,
    engine: Fx,
    traction: Fx,
    removed: usize,
    wet: u32,
    wet_top: i32,
    bounds_min_y: i32,
}

fn sample(r: &BlastRange, intact: bool, fuel: u64) -> Sample {
    let u = &r.units[0];
    assert!(u.status.alive && u.mobility.traction > Fx::ZERO);
    assert_eq!(u.status.engine, intact);
    assert_eq!(u.mobility.engine > Fx::ZERO, intact);
    if !intact {
        assert_eq!(u.mobility.engine, Fx::ZERO);
        assert!(
            u.integrity.engine > Fx::ZERO,
            "lost the connected fuel island"
        );
        assert!(!u.removed.is_empty());
    }
    assert!(fixture::balanced(r));
    assert_eq!(r.combustion.remaining(0, &r.matter), fuel);
    assert!(r.combustion.sources(&r.units, &r.matter).is_empty());
    let [a, b, c] = r.combustion.reservoir_cell(u).map(usize::from);
    assert!(u.body.vol.get(a, b, c));
    let stats = r.water.stats();
    assert!(stats.units > 0 && stats.units == stats.initial_units);
    // Positive coordinates. Same column and reach as unit_in_or_over_water.
    let [x, y, z] = u.motion.pos.map(Fx::to_int_trunc);
    assert_eq!(
        u.motion.pos[2],
        Fx::from_int(384),
        "left lane at tick {}",
        r.tick
    );
    let reach = if u.kind == Kind::Tank { 4 } else { 12 };
    assert!(x > 0 && y >= reach && z > 0);
    let wet = (y - reach..=y + 2)
        .map(|h| r.water.amount([x as u32, h as u32, z as u32]))
        .sum::<u32>();
    let floors = u.motion.floors;
    let bounds_min_y = u.bounds().0[1];
    let wet_top = (0..=y + 2)
        .rev()
        .find(|&h| r.water.amount([x as u32, h as u32, z as u32]) > 0)
        .unwrap_or(-1);
    assert!(
        wet > 0,
        "dry column at tick {} pos {:?}, wet_top={wet_top}, floors={floors:?}, bounds_min_y={bounds_min_y}",
        r.tick, u.motion.pos
    );
    Sample {
        pos: u.motion.pos,
        velocity: u.motion.drive.vel,
        connected: u.integrity.engine,
        engine: u.mobility.engine,
        traction: u.mobility.traction,
        removed: u.removed.len(),
        wet,
        wet_top,
        bounds_min_y,
    }
}

fn fork(bytes: &[u8]) -> BlastRange {
    let mut copy = BlastRange::restore(fixture::config(), bytes).expect("fork");
    serial(&mut copy);
    assert!(copy.snapshot() == bytes, "fork differs");
    copy
}

fn witness(dir: &Path, name: &str, mut r: BlastRange, intact: bool, moving: bool, fuel: u64) {
    let first = sample(&r, intact, fuel);
    // Last-contact probes are diagnostic scratch, not part of a blob.
    println!("{name} support before save {:?}", r.units[0].motion.floors);
    let path = dir.join(format!("{name}.bin"));
    let mut restored = fixture::save(path.to_str().expect("UTF-8 path"), &r);
    serial(&mut restored);
    assert_eq!(sample(&restored, intact, fuel), first);
    println!(
        "{name} start tick={} hash={:016x} {first:?}",
        r.tick,
        r.state_hash()
    );
    let start_tick = restored.tick;
    let mut valid = 0;
    let mut prev = first.pos;
    let mut speed = first.velocity;
    let last_frame = if moving { 8 } else { 30 };
    for frame in 0..=last_frame {
        if frame > 0 {
            r.step();
            restored.step();
        }
        let s = sample(&restored, intact, fuel);
        assert_eq!(s, sample(&r, intact, fuel));
        if moving {
            if s.velocity < Fx::from_ratio(1, 2) || (frame > 0 && s.pos[0] <= prev[0]) {
                break;
            }
            if !intact {
                assert!(
                    s.velocity <= speed,
                    "unexpected acceleration while coasting"
                );
            }
            speed = s.velocity;
        } else {
            assert_eq!(s.velocity, Fx::ZERO);
            assert_eq!([s.pos[0], s.pos[2]], [first.pos[0], first.pos[2]]);
        }
        prev = s.pos;
        valid = frame;
        if frame > 0 && (moving || frame == 30) {
            let hash = restored.state_hash();
            assert_eq!(hash, r.state_hash());
            println!(
                "{name} frame={frame} tick={} hash={hash:016x} x_dm={:.3} y_dm={:.3} v_dm_s={:.3} wet={} wet_top={} bounds_min_y={} floors={:?}",
                restored.tick,
                s.pos[0].to_f64_lossy(),
                s.pos[1].to_f64_lossy(),
                s.velocity.to_f64_lossy(),
                s.wet,
                s.wet_top,
                s.bounds_min_y,
                restored.units[0].motion.floors
            );
        }
    }
    assert!(valid > 0, "{name} has no usable post-load frames");
    if moving {
        assert!(
            (1..=valid).any(|i| (start_tick + i).is_multiple_of(restored.streams.tuning.dust.interval_ticks)),
            "{name} has no spray sample in its live interval"
        );
    }
    println!("VALID {name} through={valid}");
}

fn main() {
    assert!(
        cfg!(feature = "foundry"),
        "run with --features foundry to match blast"
    );
    let mut args = env::args().skip(1);
    let kind = match args.next().as_deref() {
        Some("aegis") => Kind::AegisVortexT1,
        Some("eidolon") => Kind::EidolonTank,
        Some("tank") => Kind::Tank,
        _ => panic!("hover-gate aegis|eidolon|tank NEW_DIRECTORY"),
    };
    let arg = args.next().expect("new output directory");
    assert!(args.next().is_none());
    let dir = Path::new(&arg);
    fs::create_dir(dir).expect("use a fresh directory under an existing parent");
    let base = lane(kind, 280);
    let fuel = base.combustion.remaining(0, &base.matter);
    assert!(fuel > 0);
    let start = sample(&base, true, fuel);
    assert_eq!(start.velocity, Fx::ZERO);

    let parked = base.snapshot();
    drop(base);
    for (name, intact) in [("idle", true), ("cold", false)] {
        let mut r = fork(&parked);
        if !intact {
            damage(&mut r);
        }
        // Identical settle time for control and melted hull, including
        // the larger Eidolon engine. Refuse any residual heat.
        for _ in 0..300 {
            r.step();
        }
        if r.thermals.hot() > 0 {
            println!(
                "heat at tick {} cells={} fuel={}/{} fire_sources={}",
                r.tick,
                r.thermals.hot(),
                r.combustion.remaining(0, &r.matter),
                fuel,
                r.combustion.sources(&r.units, &r.matter).len(),
            );
        }
        assert_eq!(r.thermals.hot(), 0, "residual heat");
        let p = r.units[0].motion.pos;
        assert_eq!([p[0], p[2]], [start.pos[0], start.pos[2]]);
        witness(dir, name, r, intact, false, fuel);
    }

    drop(parked);
    // Same layout. Run up on dry concrete before splitting the two
    // moving witnesses at the parked observation point.
    let mut base = lane(kind, 128);
    // Hold the ordinary forward key. A Move destination lets the route
    // planner steer onto either dry runner. No change to contacts, terrain
    // checks, braking, physical drive state or the input after the fork.
    let forward = Order::Pilot {
        throttle: 1,
        turn: 0,
        aim: [490, 39, 384],
        fire: false,
    };
    assert!(base.battle_order(0, forward, None), "pilot order rejected");
    for _ in 0..80 {
        base.step();
        let u = &base.units[0];
        assert_eq!(
            u.motion.pos[2], start.pos[2],
            "left lane at tick {}",
            base.tick
        );
        // A disabled engine leaves only two positive-speed post-load
        // frames. Fork *both* runs at the first wet position where the
        // ordinary spray cadence samples inside that shared interval.
        // One unrecorded physics step settles the damage before saving.
        let period = base.streams.tuning.dust.interval_ticks;
        let sampled = (2..=3).any(|offset| (base.tick + offset).is_multiple_of(period));
        if u.motion.pos[0] >= start.pos[0] && sampled {
            break;
        }
    }
    let rolling = sample(&base, true, fuel);
    assert!(
        rolling.velocity > Fx::from_int(2) && rolling.pos[0] >= start.pos[0],
        "normal move failed: {rolling:?}"
    );
    let rolling_blob = base.snapshot();
    drop(base);
    for (name, intact) in [("drive", true), ("coast", false)] {
        let mut r = fork(&rolling_blob);
        if !intact {
            damage(&mut r);
        }
        r.step();
        witness(dir, name, r, intact, true, fuel);
    }
    println!("PASS {kind:?}");
}
