//! Reproduce the approach to the Amber well. Start with assembly.bin from
//! expedition_playthrough. Pass a fresh output directory. The first firing
//! order is issued at that checkpoint. Orders change only with the guard.
//! With --verify before the paths, run a second, continuous copy serially
//! and check all navigation decisions and the complete command boundaries.
//! Add --expect-drill FILE to also require byte equality with a full
//! playthrough checkpoint at the first active drill tick.
//! Or use --delivery delivery.bin NEW_FOLDER for the return leg. It records
//! the same per-tick diagnostics without issuing any orders.
#[path = "../src/fixture.rs"]
mod fixture;

use sim_core::blast::{
    battle::{Order, Phase},
    BlastRange,
};
use std::{
    env, fs,
    io::{BufWriter, Write},
    path::PathBuf,
};

#[path = "../../expedition_opening.rs"]
mod expedition_opening;

fn same_tick(fresh: &BlastRange, loaded: &BlastRange, full: bool, folder: &std::path::Path) {
    assert_eq!(fresh.tick, loaded.tick);
    let tick = fresh.tick;
    let mut mismatched = fresh.expedition_situation() != loaded.expedition_situation();
    let pose = |r: &sim_core::blast::RangeUnit| {
        let m = &r.motion;
        (
            r.at,
            m.pos,
            m.drive.head,
            m.drive.vel,
            m.blocked,
            m.recovery_state(),
            m.search_pending(),
            m.frontier_nodes(),
            m.destination,
            m.partial_path,
            m.cursor,
            m.path.get(m.cursor).copied(),
        )
    };
    assert_eq!(fresh.units.len(), loaded.units.len());
    for (id, (a, b)) in fresh.units.iter().zip(&loaded.units).enumerate() {
        if pose(a) != pose(b) || a.motion.path != b.motion.path {
            eprintln!(
                "first pose mismatch at tick {tick} id={id} kind={:?} live={:?} restored={:?}",
                a.kind,
                pose(a),
                pose(b)
            );
            mismatched = true;
            break;
        }
    }
    if full || mismatched {
        let a = fresh.snapshot();
        let b = loaded.snapshot();
        if a != b || mismatched {
            let first = a
                .iter()
                .zip(&b)
                .position(|(x, y)| x != y)
                .unwrap_or(a.len().min(b.len()));
            fs::write(folder.join("live.bin"), &a).unwrap();
            fs::write(folder.join("restored.bin"), &b).unwrap();
            eprintln!("first difference tick={tick} byte={first}");
            let mut section = None;
            let mut next = None;
            let _ = BlastRange::restore_observed(fixture::config(), &a, |name, offset, id| {
                if offset <= first {
                    section = Some((name, offset, id));
                } else if next.is_none() {
                    next = Some((name, offset, id));
                }
            });
            eprintln!("section={section:?} next={next:?}");
            panic!(
                "divergence tick={tick} byte={first} len={}/{}",
                a.len(),
                b.len()
            );
        }
        if tick > 100 || tick == 1 || tick % 20 == 0 {
            eprintln!("snapshot match tick={tick} bytes={}", a.len())
        }
    }
}

fn main() {
    let mut args = env::args_os().skip(1).peekable();
    let delivery = args.next_if(|a| a == "--delivery").is_some();
    let check = args.next_if(|a| a == "--verify").is_some();
    let reference = args
        .next_if(|a| a == "--expect-drill")
        .map(|_| PathBuf::from(args.next().expect("--expect-drill requires a file")));
    assert!(
        !delivery || (!check && reference.is_none()),
        "use --delivery alone"
    );
    let [source, folder]: [PathBuf; 2] = args
        .map(PathBuf::from)
        .collect::<Vec<_>>()
        .try_into()
        .expect("a mission checkpoint and a fresh directory");
    let bytes = fs::read(source).unwrap();
    let mut game =
        BlastRange::restore(fixture::config(), &bytes).expect("wrong simulation or catalogue");
    assert!(game.snapshot() == bytes);
    drop(bytes);
    let setup = modding::range_expedition::layout().unwrap();
    let m = setup.expedition.as_ref().unwrap();
    assert_eq!(game.expedition().unwrap().0, m);
    let initial_tick = game.tick;
    let trace = if delivery {
        let (_, p) = game.expedition().unwrap();
        assert_eq!(p.ticks, m.ticks());
        assert!(p.core_mass > 0);
        assert_eq!(game.battle.phase, Phase::Fighting);
        assert_eq!(game.units[m.carrier].motion.destination, Some(m.dock));
        "delivery.csv"
    } else {
        assert_eq!(initial_tick, 1);
        "approach.csv"
    };
    game.set_physics_workers(1);
    game.set_navigation_workers(1);
    let start = game.state_hash();
    fs::create_dir(&folder).unwrap();
    let mut csv = BufWriter::new(fs::File::create_new(folder.join(trace)).unwrap());
    writeln!(csv,"tick,guards,x,z,yaw,speed1024,blocked,blocked_ticks,retries,escape,fine,coarse,nodes,cursor,len,partial,next_x,next_z,nearest,near_x,near_z,alive").unwrap();
    let mut continuous = check.then(|| {
        let mut new = BlastRange::with_layout(fixture::config(), setup.clone()).unwrap();
        new.set_physics_workers(1);
        new.set_navigation_workers(1);
        new.start_battle().unwrap();
        assert!(!new.battle_order(m.carrier, Order::Dig(m.face(&setup)), None));
        new.step();
        new
    });
    let mut last = None;
    let mut began = if delivery { initial_tick } else { 0 };
    let mut stopped = 0;
    let base_tick = if delivery { initial_tick } else { 0 };
    while game.tick - base_tick < modding::clock::HZ * 300 && game.battle.phase == Phase::Fighting {
        let now = game.expedition_situation().unwrap();
        if let Some(live) = continuous.as_ref() {
            same_tick(
                live,
                &game,
                game.tick <= 100 || now.cutting || last != now.next_guard || game.tick % 600 == 0,
                &folder,
            );
        }
        if !delivery {
            if now.cutting {
                break;
            }
            if let Some(live) = continuous.as_mut() {
                let guard = live.expedition_situation().unwrap().next_guard;
                assert_eq!(guard, now.next_guard, "guard choice at tick {}", game.tick);
                expedition_opening::issue(live, &setup, last, guard);
            }
            expedition_opening::issue(&mut game, &setup, last, now.next_guard);
            if last.is_some() && now.next_guard.is_none() {
                began = game.tick
            }
            last = now.next_guard;
        }
        let vehicle = &game.units[m.carrier];
        let [x, _, z] = vehicle.at;
        let motion = &vehicle.motion;
        let (fine, coarse, age) = motion.search_pending();
        let [tries, escape] = motion.recovery_state();
        let [nx, nz] = motion.path.get(motion.cursor).copied().unwrap_or([-1, -1]);
        let (other, u) = game
            .units
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != m.carrier)
            .min_by_key(|(_, u)| {
                let dx = i64::from(u.at[0] - x);
                let dz = i64::from(u.at[2] - z);
                dx * dx + dz * dz
            })
            .unwrap();
        if began > 0 && motion.drive.vel.raw() == 0 {
            stopped += 1;
        }
        writeln!(
            csv,
            "{},{},{x},{z},{},{},{},{age},{tries},{escape},{},{},{},{},{},{},{nx},{nz},{other},{},{},{}",
            game.tick,
            now.guards,
            motion.drive.head,
            motion.drive.vel.raw() >> 22,
            u8::from(motion.blocked),
            u8::from(fine),
            u8::from(coarse),
            motion.frontier_nodes(),
            motion.cursor,
            motion.path.len(),
            u8::from(motion.partial_path),
            u.at[0],
            u.at[2],
            u8::from(u.status.alive),
        )
        .unwrap();
        if let Some(live) = continuous.as_mut() {
            live.step();
        }
        game.step();
    }
    csv.flush().unwrap();
    let end = game.state_hash();
    assert!(game.matter.economy.ledger.balanced());
    if delivery {
        println!(
            "delivery {start:016x} depart={initial_tick} stopped={stopped} dock={} hash={end:016x}",
            game.tick
        );
        assert_eq!(game.battle.phase, Phase::Victory);
        return;
    }
    println!(
        "approach {start:016x} dig={began} stopped={stopped} drill={} hash={end:016x}",
        game.tick
    );
    assert!(began > 0 && game.expedition_situation().unwrap().cutting);
    if let Some(path) = reference {
        let expected = fs::read(&path).expect("read playthrough drill checkpoint");
        let actual = game.snapshot();
        if actual != expected {
            let byte = actual
                .iter()
                .zip(&expected)
                .position(|(a, b)| a != b)
                .unwrap_or(actual.len().min(expected.len()));
            panic!(
                "drill checkpoint {path:?} differs at byte {byte}, lengths {}/{}",
                actual.len(),
                expected.len()
            );
        }
        println!("verified drill bytes={}", actual.len());
    }
}
