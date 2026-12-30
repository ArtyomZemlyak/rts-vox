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
    battle::{commands::Command, Order, Phase},
    BlastRange,
};
use std::{env, fs, io::Write, path::PathBuf, process::ExitCode};

const HELP: &str = "\
frontier-run [TICKS | --ticks N | --stop N] [--start N] [--checkpoint N]
  --player terrans|cybers|aliens|mycelium [--rival FACTION]
    Choose distinct factions. The default rival is Mycelium, or Terrans for Mycelium.
    Mycelium uses Living Veins. All other pairs use Proving Ground v2.
  --mode idle|player|auto   no local orders / tactical and alien industry orders / CPU vs CPU
  --mode captured|suppress  raid with confirmed captures, others idle / player
  --scene FIELD.ron         load an authored colony layout with the same opening as the game
  --pace RULES.ron          use Frontier rules with the selected CLI seats
  --every N                 progress interval in ticks
  --out DIR                 write native tNNNNNN.bin at start, checkpoint and finish
  --save-every N            also save every N ticks from start (requires --out, up to 120 extra saves)
  --sector X Z              observe a sector from the local colony root toward this map point
  --guide SET CLEAR         issue a real Base marker in that sector, then cancel with Hold
                            requires --sector and start <= SET < checkpoint < CLEAR < stop
  --allow-long              required above ten seconds of simulated time
  --shot-audit              trace projectile launches, contacts, changes of owner and objective losses
  --root-audit              trace root support, impacts, supply and HQ on the colony side
  --require-end             fail if the battle is still running at the limit
  --expect-hash HEX         compare the final authoritative hash
Ore percentages use confirmed ore only. Active hubs worked within the last 8 ticks.
All ticks are absolute. The opening always runs, even when --start hides it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Idle,
    Player,
    Auto,
    Captured,
    Suppress,
}

struct Run {
    player: Faction,
    rival: Faction,
    mode: Mode,
    scene: Option<PathBuf>,
    pace: Option<PathBuf>,
    start: u32,
    stop: u32,
    checkpoint: u32,
    every: u32,
    save_every: Option<u32>,
    sector: Option<[i32; 2]>,
    guide: Option<(u32, u32)>,
    out: Option<PathBuf>,
    root_audit: bool,
    shot_audit: bool,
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
    let mut scene = None;
    let mut pace = None;
    let mut start = 0;
    let mut stop = None;
    let mut checkpoint = None;
    let mut every = HZ;
    let mut save_every = None;
    let mut sector = None;
    let mut guide = None;
    let mut out = None;
    let mut expected = None;
    let mut root_audit = false;
    let mut shot_audit = false;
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
            "--scene" => {
                if scene.replace(PathBuf::from(value()?)).is_some() {
                    return Err("provide at most one --scene".into());
                }
            }
            "--pace" => {
                if pace.replace(PathBuf::from(value()?)).is_some() {
                    return Err("provide at most one --pace".into());
                }
            }
            "--mode" => {
                mode = match value()?.as_str() {
                    "idle" => Mode::Idle,
                    "player" => Mode::Player,
                    "auto" => Mode::Auto,
                    "captured" => Mode::Captured,
                    "suppress" => Mode::Suppress,
                    s => return Err(format!("unknown mode {s}")),
                }
            }
            "--start" => start = number(&value()?)?,
            "--every" => every = number(&value()?)?,
            "--save-every" => save_every = Some(number(&value()?)?),
            "--checkpoint" => checkpoint = Some(number(&value()?)?),
            "--sector" if sector.is_none() => {
                let coord = |s: String| {
                    s.parse::<i32>()
                        .map_err(|_| format!("bad sector coordinate {s}"))
                };
                sector = Some([coord(value()?)?, coord(value()?)?]);
            }
            "--guide" if guide.is_none() => guide = Some((number(&value()?)?, number(&value()?)?)),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--root-audit" => root_audit = true,
            "--shot-audit" => shot_audit = true,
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
    if matches!(mode, Mode::Captured | Mode::Suppress) && player != Faction::Mycelium {
        return Err("captured and suppress need the local mycelium faction".into());
    }
    if sector.is_some() && player != Faction::Mycelium {
        return Err("--sector requires --player mycelium".into());
    }
    if let Some((set, clear)) = guide {
        if sector.is_none()
            || set < start
            || set >= checkpoint
            || clear <= checkpoint
            || clear >= stop
        {
            return Err(
                "--guide requires --sector and start <= SET < checkpoint < CLEAR < stop".into(),
            );
        }
    }
    Ok(Run {
        player,
        rival,
        mode,
        scene,
        pace,
        start,
        stop,
        checkpoint,
        every,
        save_every,
        sector,
        guide,
        out,
        root_audit,
        shot_audit,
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

// A commander-only landing has no crawler to command yet. Use the same
// placement and production requests as the HUD. The sim still has to
// build the depot, power its coupler, pay for and physically launch a miner.
fn landing_order(r: &BlastRange, rules: Contest) -> Option<Command> {
    if rules.player != Faction::Aliens {
        return None;
    }
    let alive = |(id, u): &(usize, &sim_core::blast::RangeUnit)| {
        u.status.alive && r.allied(*id) && !r.unit_under_construction(*id)
    };
    let mut own = r.units.iter().enumerate().filter(alive);
    if let Some((actor, _)) = own.clone().find(|(id, _)| r.mass_fabricator(*id)) {
        if own.any(|(id, u)| u.kind == Kind::Crawler
            || r.production_queue(id).is_some_and(|q| q.contains(&Kind::Crawler)))
            || r.production_front(actor).is_some()
        {
            return None;
        }
        let kind = Kind::Crawler;
        let (price, _, _) = r.production_quote(actor, kind)?;
        return (r.production_accessible_matter(actor)? >= price)
            .then_some(Command::Produce { actor, kind });
    }
    let (actor, _) = own.find(|(_, u)| u.kind == Kind::Commander)?;
    let kind = Kind::GrebenStorage;
    if r.commander_tool_tip(actor).is_none()
        || !matches!(r.battle.actors[actor].order, Order::Auto | Order::Hold)
        || !r.order_queue(actor).is_empty()
    {
        return None;
    }
    // Recover an interrupted landing before quoting a second, full-price depot.
    if let Some(site) = r.construction_sites().into_iter()
        .find(|s| s.kind == kind && r.can_commander_build(actor, s.id))
    {
        return Some(Command::Order {
            actor,
            order: Order::Build(site.id),
            destination: None,
        });
    }
    if r.commander_accessible_matter(actor) < r.construction_cost(kind)? {
        return None;
    }
    let at = r.suggested_greben_site(actor)?;
    Some(Command::PlaceConstruction { actor, kind, at, queued: false })
}

// Use the same column samples as the G scanner. Work from the rim within
// reach first, then allow one approach. A missing sample includes protected
// structures and bays. Dig starts on the surface, never inside a buried lens.
fn bore_face(
    [x, z]: [i32; 2],
    reach: i32,
    mut survey: impl FnMut(i32, i32) -> Option<(u16, u32, i32)>,
) -> Option<[i32; 3]> {
    if reach <= 0 {
        return None;
    }
    for radius in [reach, 2 * reach] {
        let mut best = None;
        for [a, b] in [[10, 0], [9, 4], [7, 7], [4, 9]] {
            let (u, v) = (radius * a / 10, radius * b / 10);
            for [dx, dz] in [[u, v], [-v, u], [-u, -v], [v, -u]] {
                let (cx, cz) = (x + dx, z + dz);
                if let Some((_, count, top)) = survey(cx, cz) {
                    let key = (count, [cx, top - 1, cz]);
                    if best.is_none_or(|old| key > old) {
                        best = Some(key);
                    }
                }
            }
        }
        if let Some((_, face)) = best {
            return Some(face);
        }
    }
    None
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
        // The commander can take an exposed face. Only the crawler drills
        // through overburden and resumes with another shaft after unloading.
        if rules.player == Faction::Aliens
            && matches!(unit.kind, Kind::Crawler | Kind::Commander)
            && !r.unit_under_construction(id)
            && !r.hauling(id)
            && r.tank_fill(id).is_some_and(|(used, cap)| used < cap)
        {
            let [x, z] = unit.position;
            let Some(tool) = r.mining().and_then(|m| m.data().kind(unit.kind)) else {
                continue;
            };
            let radius = tool.dig_reach as i32;
            let order = r.battle.actors[id].order;
            let idle = matches!(order, Order::Auto | Order::Hold) && r.order_queue(id).is_empty();
            if unit.kind == Kind::Crawler {
                let crawler = &r.units[id];
                if !crawler.status.engine || !crawler.crawler_tool_intact()
                    || r.unit_mining_region(id).is_some()
                {
                    continue;
                }
                let spent = matches!(order, Order::Dig(_))
                    && r.tank_held(id) == Some(0)
                    && r.order_queue(id).len() <= 1
                    && r.crawler_bore_position(id).is_some_and(|p| p[1] <= 1);
                if !idle && !spent {
                    continue;
                }
            } else if !idle || r.commander_tool_tip(id).is_none() {
                continue;
            }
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
            // Preserve exposed faces for the normal landing, but keep the
            // drill off its own tracks and respect scanner exclusions.
            let face = if unit.kind == Kind::Crawler {
                best.filter(|(d2, [a, _, b])| {
                    *d2 >= (radius * 3 / 4).pow(2) && r.column_dominant_ore(*a, *b).is_some()
                })
                .map(|(_, p)| p)
                .or_else(|| bore_face([x, z], radius, |a, b| r.column_dominant_ore(a, b)))
            } else {
                best.map(|(_, p)| p)
            };
            if let Some(p) = face {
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
    // active_miners is station work. A mobile drill is a different actor
    // and cutting through cover is not evidence of ore credit.
    if rules.player == Faction::Aliens {
        for (id, u) in r.units.iter().enumerate() {
            if !u.status.alive || !r.allied(id) {
                continue;
            }
            if u.kind == Kind::Crawler {
                println!(
                    "FRONTIER_CRAWLER tick={} actor={id} order={:?} cutting={} hauling={} held_iu={}",
                    r.tick, r.battle.actors[id].order, r.crawler_bore_cutting(id),
                    r.hauling(id), r.tank_held(id).unwrap_or(0)
                );
            } else if r.production_front(id) == Some(Kind::Crawler) {
                if let Some((work, total, paid, cost)) = r.production_progress(id) {
                    println!(
                        "FRONTIER_CRAWLER_QUEUE tick={} producer={id} work={work}/{total} paid_iu={paid}/{cost}",
                        r.tick
                    );
                }
            }
        }
    }
}

#[path = "mycelium/helm.rs"]
mod helm;
#[path = "mycelium/recovery.rs"]
mod recovery;
#[path = "mycelium/suppression.rs"]
mod suppression;

fn pace_rules(deployed: Contest, text: &str) -> Result<Contest, String> {
    Ok(Contest {
        player: deployed.player,
        rival: deployed.rival,
        ..Contest::from_ron(text)?
    })
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RosterSlot {
    kind: Kind,
    allied: bool,
    alive: bool,
    building: bool,
}

impl RosterSlot {
    // Mirror advance_frontier: a root, a construction site, or the industrial
    // side's local Base does not keep that side in play.
    fn goal(self, rules: Contest) -> Option<bool> {
        (self.alive && !self.building && self.kind == rules.faction(self.allied).objective_unit())
            .then_some(self.allied)
    }
}

#[derive(Default)]
struct RosterAudit {
    slots: Vec<RosterSlot>,
    live: [usize; 2],
}

impl RosterAudit {
    fn observe(&mut self, r: &BlastRange, rules: Contest, tick: u32) {
        let mut live = [0usize; 2];
        for (id, unit) in r.units.iter().enumerate() {
            let current = RosterSlot {
                kind: unit.kind,
                allied: r.allied(id),
                alive: unit.status.alive,
                building: matches!(unit.kind, Kind::Commander | Kind::Base)
                    && r.unit_under_construction(id),
            };
            let old = self.slots.get(id).copied();
            if let Some(side) = current.goal(rules) {
                live[usize::from(!side)] += 1;
            }
            if old == Some(current) {
                continue;
            }
            if let Some(before) = old {
                if before.allied != current.allied {
                    println!("FRONTIER_OWNER tick={tick} slot={id} kind={:?} at={:?} from_allied={} to_allied={} alive={}",
                        current.kind, unit.at, before.allied, current.allied, current.alive);
                }
                self.slots[id] = current;
            } else {
                self.slots.push(current);
            }
            let before = old.and_then(|u| u.goal(rules));
            let after = current.goal(rules);
            if before != after || (before.is_some() && old.is_some_and(|u| u.kind != current.kind)) {
                println!("FRONTIER_OBJECTIVE tick={tick} slot={id} at={:?} previous={old:?} current={current:?} before_allied={before:?} now_allied={after:?}", unit.at);
            }
        }
        // Compare completed ticks, so simultaneous deaths, transfers or
        // completions do not announce a false elimination halfway through a scan.
        for (i, &remaining) in live.iter().enumerate() {
            if tick == 0 || remaining != self.live[i] {
                let side = i == 0;
                let faction = rules.faction(side);
                let lost = self.live[i] > 0 && remaining == 0;
                println!("FRONTIER_GOALS tick={tick} allied={side} faction={faction:?} kind={:?} live={remaining} lost_last={lost}",
                    faction.objective_unit());
            }
        }
        self.slots.truncate(r.units.len());
        self.live = live;
    }
}

fn run(opt: Run) -> Result<(), String> {
    let (field, mut map) = if let Some(path) = &opt.scene {
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let raw = modding::range::RangeLayout::from_ron(&text)?;
        let rules = Contest {
            player: opt.player,
            rival: opt.rival,
            ..raw.frontier.unwrap_or_else(Contest::stock)
        };
        ("authored-colony", rules.colony_field(raw)?)
    } else {
        battle_maps::mineral_field(opt.player, opt.rival)?
    };
    if let Some(path) = &opt.pace {
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let adjusted = pace_rules(map.frontier.ok_or("missing mineral contest")?, &text)?;
        map.frontier = Some(adjusted);
        map.validate()?;
        println!(
            "FRONTIER_PACE drill_permille={} seconds={} machine_quota={} colony_quota={}",
            adjusted.drill_permille.unwrap_or(1000),
            adjusted.seconds,
            adjusted.machine_quota,
            adjusted.colony_quota
        );
    }
    let rules = map.frontier.ok_or("missing mineral contest")?;
    if (rules.player, rules.rival) != (opt.player, opt.rival) {
        return Err("deployed faction mismatch".into());
    }
    let seed = map.colony;
    let mut audit = if opt.root_audit {
        Some(recovery::Audit::new(
            seed.ok_or("--root-audit needs a colony")?.allied,
        ))
    } else {
        None
    };
    let size = map.size;
    let mut r = BlastRange::with_layout(fixture::config(), map)?;
    serial(&mut r)?;
    if opt.mode == Mode::Auto && !r.set_ai_vs_ai(true) {
        return Err("AI refused".into());
    }
    r.start_battle()?;
    r.battle.trace_shots(opt.shot_audit);
    let mut roster = opt.shot_audit.then(RosterAudit::default);
    let sector = helm::Sector::new(&r, &opt, seed, size)?;
    if opt.mode == Mode::Auto && opt.guide.is_some() {
        println!("FRONTIER_GUIDE_NOTE manual_order_disables_allied_ai=true");
    }
    let mut before_clear = None;
    let mut raid =
        matches!(opt.mode, Mode::Captured | Mode::Suppress).then(suppression::Raid::default);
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
        let progress = mark || (t >= opt.start && (t - opt.start) % opt.every == 0);
        if progress {
            report(&r);
        }
        for event in r.battle.shot_events() {
            println!("FRONTIER_SHOT tick={t} {event:?}");
        }
        if let Some(trace) = &mut roster {
            trace.observe(&r, rules, t);
        }
        if let Some(trace) = &mut audit {
            trace.observe(&r, progress)?;
        }
        if let Some(s) = &sector {
            s.verify(&r)?;
            if t == opt.start {
                println!(
                    "FRONTIER_SECTOR_START tick={t} hash={:016x}",
                    r.state_hash()
                );
            }
            if progress || s.command(t).is_some() {
                s.report(&r)?;
            }
            if s.cancel_at(t) {
                before_clear = Some(r.state_hash());
            }
            if done && s.needs_more(t) {
                return Err(format!(
                    "match ended before the cancellation could be checked at tick={t}"
                ));
            }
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
        if let Some(policy) = raid.as_mut() {
            policy.observe(&r);
        }
        if done {
            break;
        }
        if let Some((id, order)) = sector.as_ref().and_then(|s| s.command(t)) {
            if !r.battle_order(id, order, None) {
                return Err(format!("tick={t} rejected colony order={order:?}"));
            }
            println!("FRONTIER_ORDER tick={t} actor={id} order={order:?}");
            log.push((t, Command::Order { actor: id, order, destination: None }));
            count += 1;
        }
        if let Some(policy) = raid.as_mut() {
            for (id, order) in policy.issue(&mut r)? {
                log.push((t, Command::Order { actor: id, order, destination: None }));
                count += 1;
            }
        }
        if matches!(opt.mode, Mode::Player | Mode::Suppress) && t % HZ == 0 {
            if let Some(command) = landing_order(&r, rules) {
                if !r.execute_command(command).accepted() {
                    return Err(format!("tick={t} rejected={command:?}"));
                }
                if t >= opt.start {
                    println!("FRONTIER_INPUT tick={t} {command:?}");
                }
                log.push((t, command));
                count += 1;
            }
            for (id, order) in orders(&r, rules) {
                if raid.as_ref().is_some_and(|policy| policy.owns(id)) {
                    continue;
                }
                if !r.battle_order(id, order, None) {
                    return Err(format!("tick={t} rejected={order:?}"));
                }
                if t >= opt.start {
                    println!("FRONTIER_ORDER tick={t} actor={id} order={order:?}");
                }
                log.push((t, Command::Order { actor: id, order, destination: None }));
                count += 1;
            }
        }
        if let Some(policy) = &raid {
            policy.verify_orders(&r)?;
        }
        let old_len = r.units.len();
        r.step();
        // Production appends paid hulls. Report the first observable state
        // even if a subsequent drone overwrites the factory's exit marker.
        if rules.player == Faction::Aliens && r.tick >= opt.start {
            for id in old_len..r.units.len() {
                if r.allied(id) && r.units[id].kind == Kind::Crawler {
                    println!("FRONTIER_CRAWLER_SPAWN tick={} actor={id}", r.tick);
                }
            }
        }
    }
    if let Some(policy) = &raid {
        policy.report()?;
    }
    if let Some(trace) = &audit {
        trace.summary();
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
        if let Some(s) = &sector {
            s.verify(&replay)?;
            if s.cancel_at(t) && Some(replay.state_hash()) != before_clear {
                return Err(format!(
                    "guided interval diverged before cancellation at {t}"
                ));
            }
        }
        if t == end {
            break;
        }
        while commands.peek().is_some_and(|v| v.0 == t) {
            let (_, command) = commands.next().unwrap();
            if !replay.execute_command(command).accepted() {
                return Err(format!("replay tick={t} rejected={command:?}"));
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
    if let Some((set, clear)) = opt.guide {
        let resumed = before_clear.ok_or("missing pre-cancellation hash")?;
        println!("FRONTIER_GUIDE set={set} restored={start} before_clear={resumed:016x} clear={clear} verified_until={end} marker=off");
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

    #[test]
    fn visitor_bore_orders_the_surface_of_covered_stock_ore() {
        use modding::range::RangeStrata;

        // Stock PG geology under a flat landing pad, without building a world.
        let strata = RangeStrata::stock_for_seed(0xd7d8_798c);
        let top = 272u32;
        let at = [1200, 1900];
        let reach = 120;
        let mut samples = 0;
        let face = bore_face(at, reach, |x, z| {
            samples += 1;
            let d2 = (x - at[0]).pow(2) + (z - at[1]).pow(2);
            assert!((100 * 100..=reach * reach).contains(&d2));
            if x <= at[0] {
                return None; // protected side of the depot
            }
            let bed = strata.column_profile(
                x as u32, z as u32, top, top as i32, [10000, 1024, 10000], false,
            );
            let is_ore = |y| matches!(
                bed.at(y), MAT_ORE_FERRITE | MAT_ORE_RICH | MAT_ORE_ENERGY
            );
            assert!(!is_ore(top - 2)); // rock under the surface skin
            let mut ore = (1..top - 1).step_by(top.div_ceil(96) as usize).filter(|&y| is_ore(y));
            let first = ore.next()?;
            Some((bed.at(first), 1 + ore.count() as u32, top as i32))
        });
        assert_eq!(samples, 16);
        let [x, y, _] = face.expect("crawler can reach a covered vein");
        assert!(x > at[0]);
        assert_eq!(y, top as i32 - 1);
    }

    #[test]
    fn visitor_bore_is_bounded_and_never_digs_a_rejected_column() {
        let mut calls = 0;
        assert_eq!(bore_face([0, 0], 100, |_, _| {
            calls += 1;
            None
        }), None);
        assert_eq!(calls, 32);
        let approach = |x, z| match (x, z) {
            (200, 0) => Some((MAT_ORE_ENERGY, 3, 90)),
            (0, 200) => Some((MAT_ORE_FERRITE, 6, 101)),
            _ => None,
        };
        assert_eq!(bore_face([0, 0], 100, approach), Some([0, 100, 200]));
    }

    #[test]
    fn frontier_pace_authored_scene_matches_the_client_in_both_directions() {
        assert!(parse(&["--scene", "one", "--scene", "two"]).is_err());
        let opt = parse(&["--scene", "field.ron", "--pace", "ab.ron"]).unwrap();
        assert_eq!(opt.scene, Some(PathBuf::from("field.ron")));
        let raw = modding::range::RangeLayout::from_ron(include_str!(
            "../../../data/range-living-veins.ron"
        )).unwrap();
        for (player, rival) in [(Faction::Mycelium, Faction::Cybers), (Faction::Cybers, Faction::Mycelium)] {
            let rules = Contest { player, rival, ..Contest::stock() };
            let (_, client) = battle_maps::mineral_field(player, rival).unwrap();
            assert_eq!(rules.colony_field(raw.clone()).unwrap(), client);
        }
    }

    #[test]
    fn frontier_pace_keeps_the_actual_seats_and_accepts_legacy_rules() {
        let cmd = [
            "--pace", "ab.ron", "--mode", "suppress", "--player", "mycelium", "--rival", "cybers",
        ];
        let opt = parse(&cmd).unwrap();
        assert_eq!(opt.pace, Some(PathBuf::from("ab.ron")));
        assert!(parse(&["--pace"]).is_err());
        assert!(parse(&["--pace", "a", "--pace", "b"]).is_err());
        let rules = Contest {
            player: opt.player,
            rival: opt.rival,
            ..Contest::stock()
        };
        let text = include_str!("../../../data/mineral-frontier.ron");
        assert_eq!(pace_rules(rules, text), Ok(rules));
        assert!(pace_rules(rules, "(unknown:true)").is_err());
    }

    #[test]
    fn frontier_guide_requires_a_marker_across_the_replay_boundary() {
        let words = ["--player", "mycelium", "--sector", "580", "420"];
        let opt = parse(&words).unwrap();
        assert_eq!(opt.sector, Some([580, 420]));
        assert_eq!(opt.guide, None);
        let mut guided = words.to_vec();
        guided.extend(["--guide", "1", "40"]);
        assert_eq!(parse(&guided).unwrap().guide, Some((1, 40)));
        for pair in [["30", "45"], ["1", "30"], ["1", "60"]] {
            let mut bad = words.to_vec();
            bad.extend(["--guide", pair[0], pair[1]]);
            assert!(parse(&bad).is_err());
        }
        assert!(parse(&["--player", "mycelium", "--guide", "1", "40"]).is_err());
        assert!(parse(&["--player", "aliens", "--sector", "580", "420"]).is_err());
    }

    #[test]
    fn frontier_suppression_is_opt_in_and_uses_the_colony_seat() {
        for mode in ["captured", "suppress"] {
            assert!(parse(&["--mode", mode, "--player", "mycelium", "--rival", "cybers"]).is_ok());
            assert!(parse(&["--mode", mode, "--player", "cybers", "--rival", "mycelium"]).is_err());
        }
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
    fn shot_audit_counts_only_completed_live_objectives_for_the_current_owner() {
        for player in [Faction::Terrans, Faction::Cybers, Faction::Aliens, Faction::Mycelium] {
            for rival in [Faction::Terrans, Faction::Cybers, Faction::Aliens, Faction::Mycelium] {
                if player == rival { continue; }
                let rules = Contest { player, rival, ..Contest::stock() };
                for (allied, faction) in [(true, player), (false, rival)] {
                    for kind in [Kind::Base, Kind::Commander, Kind::Tank] {
                        let unit = RosterSlot { kind, allied, alive: true, building: false };
                        let expected = if faction == Faction::Mycelium { Kind::Base } else { Kind::Commander };
                        assert_eq!(unit.goal(rules), (kind == expected).then_some(allied));
                        assert_eq!(RosterSlot { alive: false, ..unit }.goal(rules), None);
                        assert_eq!(RosterSlot { building: true, ..unit }.goal(rules), None);
                        let switched = RosterSlot { allied: !allied, ..unit };
                        assert_eq!(switched.goal(rules),
                            (kind == rules.faction(!allied).objective_unit()).then_some(!allied));
                    }
                }
            }
        }
    }

    #[test]
    fn root_audit_is_opt_in() {
        assert!(!parse(&["--stop", "10"]).unwrap().root_audit);
        assert!(!parse(&["--stop", "10"]).unwrap().shot_audit);
        assert!(parse(&["--stop", "10", "--root-audit"]).unwrap().root_audit);
        assert!(parse(&["--stop", "10", "--shot-audit"]).unwrap().shot_audit);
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
