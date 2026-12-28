//! Reproduce the approach to the Amber well. Start with assembly.bin from
//! expedition_playthrough. Pass a fresh output directory. The first firing
//! order is issued at that checkpoint. Orders change only with the guard.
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

fn main() {
    let [source, folder]: [PathBuf; 2] = env::args_os()
        .skip(1)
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
    let mut last = None;
    let mut began = 0;
    let mut stopped = 0;
    while game.tick < modding::clock::HZ * 300 && game.battle.phase == Phase::Fighting {
        let now = game.expedition_situation().unwrap();
        if now.cutting {
            break;
        }
        if last != now.next_guard {
            if let Some(guard) = now.next_guard {
                for id in 0..m.first_guard {
                    if id != m.carrier && id != m.base && game.units[id].status.alive {
                        game.battle_order(id, Order::Attack(guard), None);
                    }
                }
            } else {
                began = game.tick;
                assert!(game.battle_order(m.carrier, Order::Dig(m.face(&setup)), None));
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
