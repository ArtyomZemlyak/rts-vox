//! Serial mineral contest with the same starts as the client. No rendering.
#[path = "../../battle_maps.rs"]
#[allow(dead_code)] // Catalogue preview size and compass labels belong to the client.
mod battle_maps;
#[path = "../src/fixture.rs"]
mod fixture;

use modding::{
    clock::HZ,
    range::strata::{MAT_ORE_ENERGY, MAT_ORE_FERRITE, MAT_ORE_RICH},
    range::RangeUnitKind as Kind,
    range_frontier::{Contest, Faction},
};
use sim_core::blast::{
    battle::{Order, Phase},
    BlastRange,
};
use std::{env, fs, io::Write, path::PathBuf, process::ExitCode};

const HELP: &str = "\
frontier-run [TICKS | --ticks N | --stop N] [--start N] [--checkpoint N]
  --player terrans|cybers|aliens|mycelium [--rival FACTION]
    Choose distinct factions. The default rival is Mycelium, or Terrans for Mycelium.
    Mycelium uses Living Veins. All other pairs use Proving Ground v2.
  --mode idle|player|auto   no local orders / tactical orders / CPU vs CPU
  --every N                 progress interval in ticks
  --out DIR                 write native tNNNNNN.bin at start, checkpoint and finish
  --save-every N            also save every N ticks from start (requires --out, up to 120 extra saves)
  --allow-long              required above ten seconds of simulated time
  --require-end             fail if the battle is still running at the limit
  --expect-hash HEX         compare the final authoritative hash
Ore percentages use confirmed ore only. Active hubs worked within the last 8 ticks.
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
    save_every: Option<u32>,
    out: Option<PathBuf>,
    require_end: bool,
    expected: Option<u64>,
}

fn faction(s: &str) -> Result<Faction, String> {
    battle_maps::faction_arg(s).ok_or_else(|| format!("unknown faction {s}"))
}

impl Run {
    fn save_at(&self, tick: u32, done: bool) -> bool {
        done || tick == self.start
            || tick == self.checkpoint
            || self
                .save_every
                .is_some_and(|step| tick >= self.start && (tick - self.start) % step == 0)
    }
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Run, String> {
    let mut player = Contest::stock().player;
    let mut rival = None;
    let mut mode = Mode::Idle;
    let mut start = 0;
    let mut stop = None;
    let mut checkpoint = None;
    let mut every = HZ;
    let mut save_every = None;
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
            "--save-every" => save_every = Some(number(&value()?)?),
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
    let rival = rival.unwrap_or_else(|| battle_maps::default_rival(player));
    if player == rival {
        return Err("choose two distinct factions".into());
    }
    let stop = stop.unwrap_or(HZ * 3);
    if start >= stop || every == 0 {
        return Err("need start < stop and every > 0".into());
    }
    if stop > 10 * HZ && !allow_long {
        return Err("pass --allow-long for runs over ten game seconds".into());
    }
    if let Some(step) = save_every {
        if step == 0 || out.is_none() {
            return Err("--save-every needs a positive interval and --out".into());
        }
        // The endpoints and the single checkpoint are written independently.
        let interior = (stop - start - 1) / step;
        if interior > 120 {
            return Err("increase --save-every to write at most 120 extra snapshots".into());
        }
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
        save_every,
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

fn verify(r: &BlastRange, tick: u32, expected: Contest) -> Result<(), String> {
    let (rules, p) = r.frontier().ok_or("missing contest")?;
    if rules != expected {
        return Err(format!(
            "tick={tick} contest rules or faction seats changed"
        ));
    }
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
    if [rules.player, rules.rival].contains(&Faction::Mycelium) {
        let view = r.colony_view().ok_or("missing living network")?;
        if p.account(rules.player == Faction::Mycelium).ore != view.delivered {
            return Err(format!("tick={tick} colony delivery mismatch"));
        }
    } else if r.colony_view().is_some() {
        return Err(format!("tick={tick} unexpected living network"));
    }
    for side in [true, false] {
        if rules.faction(side) != Faction::Aliens && p.account(side).fabricated != 0 {
            return Err(format!("tick={tick} unexpected fabrication side={side}"));
        }
    }
    Ok(())
}

fn orders(r: &BlastRange, rules: Contest) -> Vec<(usize, Order)> {
    let mut result = Vec::new();
    let Some(view) = r.enemy_ai_observation() else {
        return result;
    };
    for unit in view.units.iter().filter(|u| u.alive && u.allied) {
        let id = unit.id;
        if unit.kind == Kind::Tank && unit.armed {
            let priority = if rules.player == Faction::Mycelium {
                Kind::Crawler
            } else {
                rules.rival.objective_unit()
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
        if rules.player == Faction::Aliens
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

// Match the client display: truncate at tenths and never round up to a win.
fn percent(ore: u64, quota: u64) -> String {
    let tenths = u128::from(ore.min(quota)) * 1000 / u128::from(quota);
    format!("{}.{}", tenths / 10, tenths % 10)
}

#[derive(Default)]
struct Hubs {
    built: usize,
    fabricators: usize,
    mining: usize,
    fabricating: usize,
    sites: usize,
    delivered: u128,
    required: u128,
}

impl Hubs {
    fn summary(&self, side: &str) -> String {
        format!(
            "{side}_hubs={} {side}_fabricators={} {side}_active_miners={} {side}_active_fabricators={} {side}_hub_sites={} {side}_hub_build_iu={}/{}",
            self.built,
            self.fabricators,
            self.mining,
            self.fabricating,
            self.sites,
            self.delivered,
            self.required
        )
    }
}

// A finished chassis alone is not evidence of extraction. Count each living
// station once in the bounded history of confirmed cuts or converter output.
fn industry(r: &BlastRange) -> [Hubs; 2] {
    let mut sides = [Hubs::default(), Hubs::default()];
    for (id, unit) in r.units.iter().enumerate() {
        if !unit.status.alive || unit.kind != Kind::GrebenStorage || r.unit_under_construction(id) {
            continue;
        }
        let hubs = &mut sides[usize::from(!r.allied(id))];
        hubs.built += 1;
        hubs.fabricators += usize::from(r.mass_fabricator(id));
        if let Some(work) = r.industry_work().iter().find(|w| w.station == id) {
            if work.edge.is_some() {
                hubs.mining += 1;
            } else {
                hubs.fabricating += 1;
            }
        }
    }
    for site in r
        .construction_progress_views()
        .filter(|s| s.kind == Kind::GrebenStorage)
    {
        let hubs = &mut sides[usize::from(!site.allied)];
        hubs.sites += 1;
        hubs.delivered += u128::from(site.delivered);
        hubs.required += u128::from(site.required);
    }
    sides
}

fn report(r: &BlastRange) {
    let (rules, p) = r.frontier().unwrap();
    let c = r.colony_view();
    let l = &r.matter.economy.ledger;
    let [player, rival] = industry(r);
    let hubs = player.built + rival.built;
    let [a, b] = r.battle_counts();
    println!(
        "FRONTIER_PROGRESS tick={} phase={:?} player_ore_iu={} rival_ore_iu={} player_fabricated_iu={} rival_fabricated_iu={} player_store_iu={} rival_store_iu={} live_player={a} live_rival={b} hubs={hubs} colony_mined_iu={} colony_delivered_iu={} connected={} held_iu={} sunk_iu={} ledger_delta_iu={} player_ore_pct={} rival_ore_pct={} colony={} {} {}",
        r.tick,
        r.battle.phase,
        p.player.ore,
        p.rival.ore,
        p.player.fabricated,
        p.rival.fabricated,
        r.side_store(true).unwrap().0,
        r.side_store(false).unwrap().0,
        c.map_or(0, |v| v.mined),
        c.map_or(0, |v| v.delivered),
        c.map_or(0, |v| v.nodes.iter().filter(|n| n.connected).count()),
        l.in_containers(),
        l.sunk_total(),
        l.imbalance(),
        percent(p.player.ore, rules.quota(true)),
        percent(p.rival.ore, rules.quota(false)),
        c.is_some(),
        player.summary("player"),
        rival.summary("rival"),
    );
}

fn run(opt: Run) -> Result<(), String> {
    let (field, map) = battle_maps::mineral_field(opt.player, opt.rival)?;
    let rules = map.frontier.ok_or("missing mineral contest")?;
    if (rules.player, rules.rival) != (opt.player, opt.rival) {
        return Err("deployed faction mismatch".into());
    }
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
        "FRONTIER_BEGIN player={:?} rival={:?} mode={:?} hz={HZ} stop={} checkpoint={} player_goal_iu={} rival_goal_iu={} field={field}",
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
        verify(&r, t, rules)?;
        let done = t == opt.stop || r.battle.phase != Phase::Fighting;
        // Extra evidence files must never move the replay checkpoint or drop orders.
        let mark = opt.save_at(t, done);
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
            for (id, order) in orders(&r, rules) {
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
        verify(&replay, t, rules)?;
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
    if commands.next().is_some() {
        return Err("unconsumed replay orders".into());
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
    match options(env::args().skip(1)).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FRONTIER_FAIL fail=1 {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<Run, String> {
        options(words.iter().map(|s| (*s).to_owned()))
    }

    // Parse and deploy the actual RON layouts, without building a voxel world.
    #[test]
    fn all_ordered_pairs_use_the_client_starts() {
        use Faction::*;
        let seats = [
            ("terrans", Terrans),
            ("cybers", Cybers),
            ("aliens", Aliens),
            ("mycelium", Mycelium),
        ];
        let field = battle_maps::FIELDS
            .iter()
            .find(|f| f.name == "Полигон v2")
            .unwrap();
        let stock = modding::range_economy::Balance::stock().initial_matter;
        let plain =
            battle_maps::prepare(field.layout().unwrap(), Some(field), false, [stock; 2]).unwrap();
        let mut counts = [0, 0];
        for (a, player) in seats {
            for (b, rival) in seats {
                let parsed = parse(&["--player", a, "--rival", b]);
                if player == rival {
                    assert!(parsed.is_err());
                    assert!(battle_maps::mineral_field(player, rival).is_err());
                    continue;
                }
                let run = parsed.unwrap();
                assert_eq!((run.player, run.rival), (player, rival));
                let (name, mut map) = battle_maps::mineral_field(run.player, run.rival).unwrap();
                let rules = Contest {
                    player,
                    rival,
                    ..Contest::stock()
                };
                assert_eq!(map.frontier, Some(rules));
                if [player, rival].contains(&Mycelium) {
                    counts[0] += 1;
                    assert_eq!(name, "living-veins");
                    assert_eq!(map.colony.map(|c| c.allied), Some(player == Mycelium));
                    assert!(map == modding::range_frontier::living_veins(player, rival).unwrap());
                } else {
                    counts[1] += 1;
                    assert_eq!(name, "proving-ground-v2");
                    assert!(map.colony.is_none());
                    // Everything but the contest must match the normal v2 deployment.
                    map.frontier = None;
                    assert!(map == plain);
                }
            }
        }
        assert_eq!(counts, [6, 6]);
    }

    #[test]
    fn modes_defaults_and_absolute_tick_guards() {
        assert_eq!(
            parse(&["--player", "mycelium"]).unwrap().rival,
            Faction::Terrans
        );
        assert_eq!(
            parse(&["--player", "cybers"]).unwrap().rival,
            Faction::Mycelium
        );
        assert!(parse(&["--rival", "unknown"]).is_err());
        assert!(parse(&["--mode", "unknown"]).is_err());
        assert!(parse(&["--stop", "2", "--checkpoint", "2"]).is_err());
        assert!(parse(&["--stop", "3", "--start", "2", "--checkpoint", "1"]).is_err());
        assert!(parse(&["--every", "0"]).is_err());
        let long = (10 * HZ + 1).to_string();
        assert!(parse(&["--ticks", &long]).is_err());
        for (word, mode) in [
            ("idle", Mode::Idle),
            ("player", Mode::Player),
            ("auto", Mode::Auto),
        ] {
            let run = parse(&[
                "--player",
                "cybers",
                "--rival",
                "aliens",
                "--mode",
                word,
                "--allow-long",
                "--stop",
                &long,
                "--start",
                "1",
                "--checkpoint",
                "2",
                "--expect-hash",
                "0xabc",
                "--require-end",
            ])
            .unwrap();
            assert_eq!(run.mode, mode);
            assert_eq!((run.start, run.checkpoint, run.stop), (1, 2, 10 * HZ + 1));
            assert_eq!(run.expected, Some(0xabc));
            assert!(run.require_end);
        }
    }

    #[test]
    fn extra_saves_follow_start_and_preserve_the_replay_boundary() {
        let run = parse(&[
            "--start",
            "7",
            "--checkpoint",
            "16",
            "--stop",
            "60",
            "--out",
            "captures",
            "--save-every",
            "12",
        ])
        .unwrap();
        assert_eq!(run.checkpoint, 16);
        let marks: Vec<_> = (0..=60).filter(|&t| run.save_at(t, t == 60)).collect();
        assert_eq!(marks, [7, 16, 19, 31, 43, 55, 60]);
        assert!(run.save_at(3, true));
        assert!(parse(&["--save-every", "1"]).is_err());
        assert!(parse(&["--save-every", "0", "--out", "captures"]).is_err());
        assert!(parse(&["--save-every", "1", "--out", "captures", "--stop", "122"]).is_err());
        assert!(parse(&["--save-every", "1", "--out", "captures", "--stop", "121"]).is_ok());
    }

    #[test]
    fn ore_display_does_not_claim_a_win_before_the_quota() {
        assert_eq!(percent(0, 3), "0.0");
        assert_eq!(percent(1, 3), "33.3");
        assert_eq!(percent(u64::MAX - 1, u64::MAX), "99.9");
        assert_eq!(percent(3, 3), "100.0");
        assert_eq!(percent(4, 3), "100.0");
    }
}
