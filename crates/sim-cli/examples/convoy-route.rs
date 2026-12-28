//! Reproduce the approach to the Amber well. Start with assembly.bin from
//! expedition_playthrough. Pass a fresh output directory. The first firing
//! order is issued at that checkpoint. Orders change only with the guard.
//! With --verify before the paths, run a second, continuous copy serially
//! and check all navigation decisions and the complete command boundaries.
//! The final hash at the first active drill tick must match drill.bin.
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

// Issue identical player orders to the fresh and the restored state. The
// observation points do not mutate either vehicle or issue corrections.
fn orders(game: &mut BlastRange, setup: &modding::range::RangeLayout, last: Option<usize>) {
    let m = setup.expedition.as_ref().unwrap();
    let now = game.expedition_situation().unwrap();
    if last != now.next_guard {
        if let Some(guard) = now.next_guard {
            for id in 0..m.first_guard {
                if id != m.carrier && id != m.base && game.units[id].status.alive {
                    game.battle_order(id, Order::Attack(guard), None);
                }
            }
        } else {
            assert!(game.battle_order(m.carrier, Order::Dig(m.face(setup)), None));
            for id in 0..m.first_guard {
                if id != m.carrier && id != m.base && game.units[id].status.alive {
                    let spread = (id as i32 - 5) * 110;
                    game.battle_order(
                        id,
                        Order::Move,
                        Some([m.site[0] + 320 + spread, m.site[1] + 320]),
                    );
                }
            }
        }
    }
}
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
    let check = args.next_if(|a| a == "--verify").is_some();
    let [source, folder]: [PathBuf; 2] = args
        .map(PathBuf::from)
        .collect::<Vec<_>>()
        .try_into()
        .expect("assembly.bin and a fresh directory");
    let bytes = fs::read(source).unwrap();
    let mut game =
        BlastRange::restore(fixture::config(), &bytes).expect("wrong simulation or catalogue");
    assert!(game.snapshot() == bytes);
    let setup = modding::range_expedition::layout().unwrap();
    let m = setup.expedition.as_ref().unwrap();
    assert_eq!(game.expedition().unwrap().0, m);
    assert_eq!(game.tick, 1);
    game.set_physics_workers(1);
    game.set_navigation_workers(1);
    let start = game.state_hash();
    fs::create_dir(&folder).unwrap();
    let mut csv = BufWriter::new(fs::File::create_new(folder.join("approach.csv")).unwrap());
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
    let mut began = 0;
    let mut stopped = 0;
    while game.tick < modding::clock::HZ * 300 && game.battle.phase == Phase::Fighting {
        let now = game.expedition_situation().unwrap();
        if let Some(live) = continuous.as_ref() {
            same_tick(
                live,
                &game,
                game.tick <= 100 || now.cutting || last != now.next_guard || game.tick % 600 == 0,
                &folder,
            );
        }
        if now.cutting {
            break;
        }
        if let Some(live) = continuous.as_mut() {
            orders(live, &setup, last);
        }
        orders(&mut game, &setup, last);
        if last.is_some() && now.next_guard.is_none() {
            began = game.tick
        }
        last = now.next_guard;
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
    println!(
        "approach {start:016x} dig={began} stopped={stopped} drill={} hash={end:016x}",
        game.tick
    );
    assert!(began > 0 && game.expedition_situation().unwrap().cutting);
    assert!(game.matter.economy.ledger.balanced());
}
