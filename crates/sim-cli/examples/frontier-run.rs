//! Replayable, serial Living Veins encounter. No rendering or world edits.
#[path = "../src/fixture.rs"]
mod fixture;

use modding::{
    clock::HZ,
    range::RangeUnitKind as Kind,
    range_frontier::{Contest, Faction, living_veins},
    range::strata::{MAT_ORE_ENERGY, MAT_ORE_FERRITE, MAT_ORE_RICH},
};
use sim_core::blast::{
    BlastRange,
    battle::{Order, Phase},
};
use std::{env, fs, io::Write, path::PathBuf, process::ExitCode};

const HELP: &str = "\
frontier-run [TICKS | --ticks N | --stop N] [--start N] [--checkpoint N]
  --player terrans|cybers|aliens|mycelium [--rival FACTION]
  --mode idle|player|auto   no local orders / tactical orders / CPU vs CPU
  --every N                 progress interval in ticks
  --out DIR                 write native tNNNNNN.bin at start, checkpoint and finish
  --allow-long              required above ten seconds of simulated time
  --require-end             fail if the battle is still running at the limit
  --expect-hash HEX         compare the final authoritative hash
All ticks are absolute. The opening always runs, even when --start hides it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Idle,
    Player,
    Auto,
}

struct Run {
    player: Faction,
    rival: Faction,
    mode: Mode,
    start: u32,
    stop: u32,
    checkpoint: u32,
    every: u32,
    out: Option<PathBuf>,
    require_end: bool,
    expected: Option<u64>,
}

fn faction(s: &str) -> Result<Faction, String> {
    match s {
        "terrans" => Ok(Faction::Terrans),
        "cybers" => Ok(Faction::Cybers),
        "aliens" => Ok(Faction::Aliens),
        "mycelium" => Ok(Faction::Mycelium),
        _ => Err(format!("unknown faction {s}")),
    }
}

fn options() -> Result<Run, String> {
    let mut args = env::args().skip(1);
    let mut player = Contest::stock().player;
    let mut rival = None;
    let mut mode = Mode::Idle;
    let mut start = 0;
    let mut stop = None;
    let mut checkpoint = None;
    let mut every = HZ;
    let mut out = None;
    let mut expected = None;
    let mut require_end = false;
    let mut allow_long = false;
    let number = |s: &str| s.parse::<u32>().map_err(|_| format!("invalid tick {s}"));
    while let Some(flag) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag.as_str() {
            "--player" => player = faction(&value()?)?,
            "--rival" => rival = Some(faction(&value()?)?),
            "--mode" => {
                mode = match value()?.as_str() {
                    "idle" => Mode::Idle,
                    "player" => Mode::Player,
                    "auto" => Mode::Auto,
                    s => return Err(format!("unknown mode {s}")),
                }
            }
            "--start" => start = number(&value()?)?,
            "--every" => every = number(&value()?)?,
            "--checkpoint" => checkpoint = Some(number(&value()?)?),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--require-end" => require_end = true,
            "--allow-long" => allow_long = true,
            "--expect-hash" => {
                let s = value()?;
                expected = Some(
                    u64::from_str_radix(s.trim_start_matches("0x"), 16)
                        .map_err(|_| format!("invalid hexadecimal hash {s}"))?,
                );
            }
            s if s == "--ticks" || s == "--stop" || !s.starts_with('-') => {
                if stop.is_some() {
                    return Err("give only one of TICKS, --ticks or --stop".into());
                }
                stop = Some(if s.starts_with('-') {
                    number(&value()?)?
                } else {
                    number(s)?
                });
            }
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    let fungus = Faction::Mycelium;
    let rival = rival.unwrap_or(if player == fungus {
        Faction::Terrans
    } else {
        fungus
    });
    if (player == fungus) == (rival == fungus) {
        return Err("one seat must be mycelium and the other an expedition".into());
    }
    let stop = stop.unwrap_or(HZ * 3);
    if start >= stop || every == 0 {
        return Err("need start < stop and every > 0".into());
    }
    if stop > 10 * HZ && !allow_long {
        return Err("pass --allow-long for runs over ten game seconds".into());
    }
    let checkpoint = checkpoint.unwrap_or(start + (stop - start) / 2);
    if !(start..stop).contains(&checkpoint) {
        return Err("need start <= checkpoint < stop".into());
    }
    Ok(Run {
        player,
        rival,
        mode,
        start,
        stop,
        checkpoint,
        every,
        out,
        require_end,
        expected,
    })
}

fn serial(r: &mut BlastRange) -> Result<(), String> {
    if !r.set_navigation_workers(1) || !r.set_physics_workers(1) || r.worker_counts() != [1, 1] {
        return Err("serial workers unavailable".into());
    }
    Ok(())
}

fn verify(r: &BlastRange, tick: u32) -> Result<(), String> {
    let (rules, p) = r.frontier().ok_or("missing contest")?;
    let ledger = &r.matter.economy.ledger;
    if !ledger.balanced() {
        return Err(format!(
            "tick={tick} ledger_delta_iu={}",
            ledger.imbalance()
        ));
    }
    let phase = p.outcome(rules).map_or(Phase::Fighting, |(phase, _)| phase);
    if r.tick != tick || p.ticks != tick || r.battle.phase != phase || r.worker_counts() != [1, 1] {
        return Err(format!(
            "tick={tick} actual={} score_tick={} phase={:?} expected={phase:?} workers={:?}",
            r.tick,
            p.ticks,
            r.battle.phase,
            r.worker_counts()
        ));
    }
    let view = r.colony_view().ok_or("missing living network")?;
    if p.account(rules.player == Faction::Mycelium).ore != view.delivered {
        return Err(format!("tick={tick} colony delivery mismatch"));
    }
    for side in [true, false] {
        if rules.faction(side) != Faction::Aliens && p.account(side).fabricated != 0 {
            return Err(format!("tick={tick} unexpected fabrication side={side}"));
        }
    }
    Ok(())
}

fn orders(r: &BlastRange, faction: Faction) -> Vec<(usize, Order)> {
    let mut result = Vec::new();
    let Some(view) = r.enemy_ai_observation() else {
        return result;
    };
    for unit in view.units.iter().filter(|u| u.alive && u.allied) {
        let id = unit.id;
        if unit.kind == Kind::Tank && unit.armed {
            let priority = if faction == Faction::Mycelium {
                Kind::Crawler
            } else {
                Kind::Base
            };
            let target = view
                .units
                .iter()
                .filter(|v| v.alive && !v.allied)
                .min_by_key(|v| {
                    (
                        !unit.in_weapon_reach(v),
                        v.kind != priority,
                        !v.armed,
                        unit.position[0].abs_diff(v.position[0])
                            + unit.position[1].abs_diff(v.position[1]),
                        v.id,
                    )
                });
            if let Some(v) = target {
                if unit.ordered_target != Some(v.id) {
                    result.push((id, Order::Attack(v.id)));
                }
            }
        }
        // Visitors without replicators give an ordinary dig order at an exposed face.
        if faction == Faction::Aliens
            && unit.kind == Kind::Crawler
            && !r.hauling(id)
            && matches!(r.battle.actors[id].order, Order::Auto | Order::Hold)
        {
            let [x, z] = unit.position;
            let Some(tool) = r.mining().and_then(|m| m.data().kind(Kind::Crawler)) else {
                continue;
            };
            let radius = tool.dig_reach as i32;
            let stride = (tool.dig_radius / 2).max(1) as usize;
            let mut best = None;
            for dx in (-radius..=radius).step_by(stride) {
                for dz in (-radius..=radius).step_by(stride) {
                    let (a, b) = (x + dx, z + dz);
                    if a <= 0 || b <= 0 || a >= r.size()[0] as i32 || b >= r.size()[2] as i32 {
                        continue;
                    }
                    let h = r.world.column_ceiling(a as u32, b as u32);
                    if h == 0 {
                        continue;
                    }
                    let mat = r.world.material(a as u32, h - 1, b as u32);
                    if matches!(mat, MAT_ORE_FERRITE | MAT_ORE_RICH | MAT_ORE_ENERGY) {
                        let key = (dx * dx + dz * dz, [a, h as i32 - 1, b]);
                        if best.is_none_or(|old| key < old) {
                            best = Some(key);
                        }
                    }
                }
            }
            if let Some((_, p)) = best {
                result.push((id, Order::Dig(p)));
            }
        }
    }
    result
}

fn report(r: &BlastRange) {
    let (_, p) = r.frontier().unwrap();
    let c = r.colony_view().unwrap();
    let l = &r.matter.economy.ledger;
    let hubs = r
        .units
        .iter()
        .enumerate()
        .filter(|(i, u)| {
            u.status.alive && u.kind == Kind::GrebenStorage && !r.unit_under_construction(*i)
        })
        .count();
    let [a, b] = r.battle_counts();
    println!(
        "FRONTIER_PROGRESS tick={} phase={:?} player_ore_iu={} rival_ore_iu={} player_fabricated_iu={} rival_fabricated_iu={} player_store_iu={} rival_store_iu={} live_player={a} live_rival={b} hubs={hubs} colony_mined_iu={} colony_delivered_iu={} connected={} held_iu={} sunk_iu={} ledger_delta_iu={}",
        r.tick,
        r.battle.phase,
        p.player.ore,
        p.rival.ore,
        p.player.fabricated,
        p.rival.fabricated,
        r.side_store(true).unwrap().0,
        r.side_store(false).unwrap().0,
        c.mined,
        c.delivered,
        c.nodes.iter().filter(|n| n.connected).count(),
        l.in_containers(),
        l.sunk_total(),
        l.imbalance()
    );
}

fn run(opt: Run) -> Result<(), String> {
    let map = living_veins(opt.player, opt.rival)?;
    let rules = map.frontier.unwrap();
    let mut r = BlastRange::with_layout(fixture::config(), map)?;
    serial(&mut r)?;
    if opt.mode == Mode::Auto && !r.set_ai_vs_ai(true) {
        return Err("AI refused".into());
    }
    r.start_battle()?;
    if let Some(dir) = &opt.out {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    println!(
        "FRONTIER_BEGIN player={:?} rival={:?} mode={:?} hz={HZ} stop={} checkpoint={} player_goal_iu={} rival_goal_iu={}",
        opt.player,
        opt.rival,
        opt.mode,
        opt.stop,
        opt.checkpoint,
        rules.quota(true),
        rules.quota(false)
    );
    let mut checkpoint = None;
    let mut log = Vec::new();
    let mut count = 0;
    for t in 0..=opt.stop {
        verify(&r, t)?;
        let done = t == opt.stop || r.battle.phase != Phase::Fighting;
        let mark = t == opt.start || t == opt.checkpoint || done;
        if mark || (t >= opt.start && (t - opt.start) % opt.every == 0) {
            report(&r);
        }
        if mark {
            let bytes = r.snapshot();
            if let Some(dir) = &opt.out {
                let file = dir.join(format!("t{t:06}.bin"));
                fs::File::create_new(&file)
                    .and_then(|mut f| f.write_all(&bytes))
                    .map_err(|e| format!("{} {e}", file.display()))?;
            }
            if t == opt.checkpoint || (done && checkpoint.is_none()) {
                checkpoint = Some((t, bytes, r.state_hash()));
                log.clear();
            }
        }
        if done {
            break;
        }
        if opt.mode == Mode::Player && t % HZ == 0 {
            for (id, order) in orders(&r, opt.player) {
                if !r.battle_order(id, order, None) {
                    return Err(format!("tick={t} rejected={order:?}"));
                }
                if t >= opt.start {
                    println!("FRONTIER_ORDER tick={t} actor={id} order={order:?}");
                }
                log.push((t, id, order));
                count += 1;
            }
        }
        r.step();
    }
    let end = r.tick;
    let hash = r.state_hash();
    let phase = r.battle.phase;
    let outcome = r.frontier().unwrap().1.outcome(rules);
    drop(r);
    let (start, bytes, saved) = checkpoint.ok_or("missing save")?;
    let mut replay =
        BlastRange::restore_serial(fixture::config(), &bytes).ok_or("restore rejected")?;
    serial(&mut replay)?;
    if replay.state_hash() != saved {
        return Err(format!("restore mismatch tick={start}"));
    }
    let mut commands = log.into_iter().peekable();
    for t in start..=end {
        verify(&replay, t)?;
        if t == end {
            break;
        }
        while commands.peek().is_some_and(|v| v.0 == t) {
            let (_, id, order) = commands.next().unwrap();
            if !replay.battle_order(id, order, None) {
                return Err(format!("replay order tick={t}"));
            }
        }
        replay.step();
    }
    if replay.state_hash() != hash || opt.expected.is_some_and(|e| e != hash) {
        return Err(format!(
            "tick={end} hash={hash:016x} replay={:016x} expected={:?}",
            replay.state_hash(),
            opt.expected
        ));
    }
    if opt.require_end && outcome.is_none() {
        return Err(format!("tick={end} battle unfinished"));
    }
    println!(
        "FRONTIER_END fail=0 tick={end} phase={phase:?} outcome={outcome:?} orders={count} restored={start} replay_ticks={} hash={hash:016x}",
        end - start
    );
    Ok(())
}

fn main() -> ExitCode {
    if env::args().any(|s| s == "--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match options().and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FRONTIER_FAIL fail=1 {e}");
            ExitCode::FAILURE
        }
    }
}
