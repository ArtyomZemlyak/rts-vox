//! Simultaneous tactical choices in an observable native fight.
use super::*;
use sim_core::range_replay::{Tactics, MAX_TACTIC_PACKS};
use std::{collections::VecDeque, path::PathBuf};

#[path = "roster_observation.rs"]
mod roster_observation;

const FAMILIES: [&str; 6] = ["open", "ridge", "shield", "crossing", "spider", "tanks10"];
const ARENA_CACHE: usize = 6;

#[derive(PartialEq, Eq)]
struct Case {
    seed: u64,
    family: &'static str,
    deployment: Deployment,
    variant: usize,
    mixed: bool,
}

impl Case {
    fn parse(fields: &str) -> io::Result<Self> {
        let fields = fields.split_whitespace().collect::<Vec<_>>();
        let [seed, family, deployment, variant, extra @ ..] = fields.as_slice() else {
            return Err(io::Error::other("RESET requires seed, family, deployment and layout index"));
        };
        let mixed = match extra {
            [] => false,
            ["mixed"] if *family != "tanks10" => true,
            _ => return Err(io::Error::other("mixed rosters apply only to the smaller arenas")),
        };
        Ok(Self {
            seed: seed.parse().map_err(|_| io::Error::other("invalid arena seed"))?,
            family: FAMILIES.into_iter().find(|possible| possible == family)
                .ok_or_else(|| io::Error::other("unknown arena family"))?,
            deployment: match *deployment {
                "close" => Deployment::Close,
                "approach" => Deployment::Approach,
                _ => return Err(io::Error::other("unknown deployment")),
            },
            variant: variant.parse::<usize>().ok().filter(|&variant| variant < 8)
                .ok_or_else(|| io::Error::other("layout index must be between 0 and 7"))?,
            mixed,
        })
    }

    fn build(&self) -> SkirmishArena {
        let mut arena = procedural_arena_variants(self.seed, self.variant..self.variant + 1,
                                                  Split::Holdout, self.deployment, Some(self.family), self.mixed)
            .pop().expect("validated procedural arena");
        if self.mixed {
            arena.name.push_str("_mixed");
        }
        arena
    }
}

struct Recording {
    path: PathBuf,
    tape: Tape,
}

enum Phase {
    Choose,
    Running(Option<Recording>),
    Finished,
}

struct Battle {
    range: BlastRange,
    arena: String,
    ticks: u32,
    start: u32,
    phase: Phase,
    decision_ticks: Option<u32>,
    next_decision: u32,
    choices: [u32; 2],
}

impl Battle {
    fn new(arena: &SkirmishArena, rules: &Arc<Tuning>, decision_ticks: Option<u32>) -> Self {
        let range = restore_match(arena, Arc::clone(rules), Arc::clone(rules), true);
        let start = range.tick;
        Self {
            range, arena: arena.name.clone(), ticks: arena.ticks, start, phase: Phase::Choose,
            decision_ticks, next_decision: start, choices: [0; 2],
        }
    }

    fn observations(&self, out: &mut impl Write, roster: bool) -> io::Result<()> {
        let observation = self.range.enemy_ai_observation()
            .ok_or_else(|| io::Error::other("battle observation unavailable"))?;
        let sides = if roster {
            let rows = roster_observation::encode(&self.range, &observation, self.start, self.ticks)?;
            format!("{rows:?}")
        } else {
            let rows = [true, false].map(|allied| {
                meta_policy_features(&self.range, &observation, allied, self.ticks, true)
            });
            format!("{rows:?}")
        };
        let units = [true, false].map(|allied| {
            self.range.units.iter().enumerate()
                .filter(|(id, unit)| unit.status.alive && self.range.allied(*id) == allied).count()
        });
        writeln!(out, "{{\"arena\":{:?},\"tick\":{},\"horizon\":{},\"units\":{units:?},\"observations\":{sides}}}",
                 self.arena, self.range.tick, self.ticks)
    }

    fn choices(fields: &mut dyn Iterator<Item = &str>, packs: &[Arc<Tuning>]) -> io::Result<[u32; 2]> {
        let mut next = || fields.next().and_then(|action| action.parse::<u32>().ok())
            .filter(|&id| (id as usize) < packs.len())
            .ok_or_else(|| io::Error::other("provide a valid tactic for each side"));
        Ok([next()?, next()?])
    }

    fn apply_choice(&mut self, packs: &[Arc<Tuning>], [blue, red]: [u32; 2]) {
        self.range.set_battle_ai_ml_overrides(
            Some(Arc::clone(&packs[blue as usize])), Some(Arc::clone(&packs[red as usize])),
        );
        self.choices = [blue, red];
        self.next_decision = self.range.tick.saturating_add(self.decision_ticks.unwrap_or(self.ticks));
    }

    fn begin(&mut self, out: &mut impl Write, packs: &[Arc<Tuning>], input: &str) -> io::Result<()> {
        if !matches!(self.phase, Phase::Choose) {
            return Err(io::Error::other("reset before choosing the opening"));
        }
        let mut fields = input.splitn(3, ' ');
        let choices = Self::choices(&mut fields, packs)?;
        let path = fields.next().filter(|path| !path.is_empty()).map(PathBuf::from);
        let recording = if let Some(path) = path {
            if path.extension().and_then(|extension| extension.to_str()) != Some("rtsr") {
                return Err(io::Error::other("recording path must end in .rtsr"));
            }
            let live = path.with_extension("live.rtsr");
            if path.exists() || live.exists() {
                return Err(io::Error::other("recording path already exists"));
            }
            let tactics = self.decision_ticks.map(|_| {
                Tactics::new(packs.to_vec(), choices).expect("validated tactics")
            });
            self.apply_choice(packs, choices);
            let tape = Tape {
                snapshot: self.range.snapshot(), config: self.range.config, start: self.start,
                end: self.start, records: Vec::new(), end_hash: self.range.state_hash(), tactics,
            };
            save_replay_tape(&live, &tape)?;
            Some(Recording { path, tape })
        } else {
            self.apply_choice(packs, choices);
            None
        };
        self.phase = Phase::Running(recording);
        if matches!(self.phase, Phase::Running(Some(_))) {
            let progress = assess_match(&self.range, true).battle_progress();
            writeln!(out, "{{\"tick\":{},\"battle_progress\":{progress}}}", self.start)
        } else {
            writeln!(out, "{{\"tick\":{}}}", self.start)
        }
    }

    fn at_decision(&self) -> bool {
        self.decision_ticks.is_some() && self.range.tick == self.next_decision
            && matches!(self.phase, Phase::Running(_))
    }

    fn stats(&self, out: &mut impl Write) -> io::Result<()> {
        if !matches!(self.phase, Phase::Running(_)) {
            return Err(io::Error::other("there is no running battle to inspect"));
        }
        let progress = assess_match(&self.range, true).battle_progress();
        writeln!(out, "{{\"tick\":{},\"battle_progress\":{progress}}}", self.range.tick)
    }

    fn decide(&mut self, out: &mut impl Write, packs: &[Arc<Tuning>], input: &str) -> io::Result<()> {
        if !self.at_decision() {
            return Err(io::Error::other("the next decision window is not ready"));
        }
        let mut fields = input.split_whitespace();
        let [blue, red] = Self::choices(&mut fields, packs)?;
        if fields.next().is_some() {
            return Err(io::Error::other("DECIDE requires exactly two tactics"));
        }
        let tick = self.range.tick;
        if self.choices != [blue, red] {
            if let Phase::Running(Some(recording)) = &mut self.phase {
                let tactics = recording.tape.tactics.as_mut().expect("decision recording");
                let mut switches = tactics.switches().to_vec();
                switches.push([tick, blue, red]);
                if !tactics.update_live(&switches, self.start, tick, tick + 1) {
                    return Err(io::Error::other("invalid tactic switch"));
                }
            }
        }
        self.apply_choice(packs, [blue, red]);
        writeln!(out, "{{\"tick\":{tick}}}")
    }

    fn advance(&mut self, out: &mut impl Write, budget: u32) -> io::Result<()> {
        if self.at_decision() {
            return Err(io::Error::other("choose both tactics before advancing"));
        }
        let Phase::Running(recording) = &mut self.phase else {
            return Err(io::Error::other("choose the opening before advancing"));
        };
        let end = self.start.saturating_add(self.ticks);
        let frontier = self.range.tick.saturating_add(budget).min(end).min(self.next_decision);
        while self.range.tick < frontier && both_sides_armed(&self.range) {
            self.range.step();
        }
        let tick = self.range.tick;
        let disarmed = !both_sides_armed(&self.range);
        let switches = recording.as_ref().and_then(|rec| rec.tape.tactics.as_ref())
            .map_or_else(|| "null".into(), |tactics| format!("{:?}", tactics.switches()));
        if tick < end && !disarmed {
            let ready = tick == self.next_decision;
            let progress = if recording.is_some() {
                assess_match(&self.range, true).battle_progress()
            } else {
                "null".into()
            };
            return writeln!(out, "{{\"tick\":{tick},\"done\":false,\"ready\":{ready},\"switches\":{switches},\"battle_progress\":{progress}}}");
        }
        let hash = self.range.state_hash();
        if let Some(recording) = recording {
            recording.tape.end = tick;
            recording.tape.end_hash = hash;
            save_replay_tape(&recording.path, &recording.tape)?;
        }
        self.phase = Phase::Finished;
        let result = assess_match(&self.range, true);
        writeln!(out, concat!(
            "{{\"tick\":{},\"done\":true,\"end_hash\":{},\"win\":{},\"score\":{:.8},",
            "\"alive\":[{},{}],\"armed\":[{},{}],\"damage\":[{:.8},{:.8}],\"disarmed\":{},\"switches\":{}}}"
        ), tick, hash, result.win, result.score, result.own_alive, result.opp_alive,
            result.own_armed, result.opp_armed, result.own_dmg_pct, result.opp_dmg_pct, disarmed, switches)
    }

    fn abort(&mut self, out: &mut impl Write) -> io::Result<()> {
        if !self.at_decision() {
            return Err(io::Error::other("abort at a decision window"));
        }
        let tick = self.range.tick;
        let hash = self.range.state_hash();
        let Phase::Running(recording) = &mut self.phase else { unreachable!() };
        let switches = recording.as_ref().and_then(|rec| rec.tape.tactics.as_ref())
            .map_or_else(|| "null".into(), |tactics| format!("{:?}", tactics.switches()));
        self.phase = Phase::Finished;
        writeln!(out, "{{\"tick\":{tick},\"end_hash\":{hash},\"switches\":{switches}}}")
    }
}

pub(super) fn serve(paths: &[String], decision_ticks: Option<u32>) -> io::Result<()> {
    let roster = paths.first().is_some_and(|path| path == "--roster-observations");
    let paths = if roster && decision_ticks.is_some() {
        &paths[1..]
    } else {
        paths
    };
    if roster && decision_ticks.is_none() {
        return Err(io::Error::other("roster observations require the battle tactics worker"));
    }
    if paths.is_empty() {
        return Err(io::Error::other("provide at least one tactic pack"));
    }
    if decision_ticks.is_some() && paths.len() >= MAX_TACTIC_PACKS {
        return Err(io::Error::other(format!("provide at most {} tactic packs", MAX_TACTIC_PACKS - 1)));
    }
    let mut packs = vec![Arc::new(Tuning::disabled_zero())];
    for path in paths {
        let pack = Tuning::from_ron(&fs::read_to_string(path)?)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
        if !pack.is_active() {
            return Err(io::Error::other("tactic pack must be an active ML model"));
        }
        packs.push(Arc::new(pack));
    }
    let mut arenas = VecDeque::<(Case, SkirmishArena)>::new();
    let mut battle = None::<Battle>;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let (command, args) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let result = match command {
            "HELLO" if args.is_empty() && roster => {
                use roster_observation::{FEATURE_COUNT, GLOBAL_FIELDS, SCALE, TEAM_SLOTS, UNIT_FIELDS};
                writeln!(out, concat!(
                    "{{\"version\":3,\"actions\":{},\"features\":{},\"families\":{:?},\"live_stats\":true,",
                    "\"layout\":{{\"scale\":{},\"team_slots\":{},\"global_fields\":{:?},\"unit_fields\":{:?}}}}}"
                ), packs.len(), FEATURE_COUNT, FAMILIES, SCALE, TEAM_SLOTS, GLOBAL_FIELDS, UNIT_FIELDS)
            }
            "HELLO" if args.is_empty() => writeln!(out,
                "{{\"version\":{},\"actions\":{},\"features\":{},\"families\":{FAMILIES:?},\"live_stats\":true}}",
                if decision_ticks.is_some() { 2 } else { 1 }, packs.len(), META_OPENING_INPUTS),
            "RESET" => (|| {
                if battle.as_ref().is_some_and(|battle| matches!(battle.phase, Phase::Running(_))) {
                    return Err(io::Error::other("finish the current fight before resetting"));
                }
                let case = Case::parse(args)?;
                let cached = arenas.iter().position(|(key, _)| *key == case)
                    .and_then(|index| arenas.remove(index));
                let (case, arena) = cached.unwrap_or_else(|| {
                    let arena = case.build();
                    (case, arena)
                });
                let next = Battle::new(&arena, &packs[0], decision_ticks);
                arenas.push_front((case, arena));
                arenas.truncate(ARENA_CACHE);
                next.observations(&mut out, roster)?;
                battle = Some(next);
                Ok(())
            })(),
            "START" => battle.as_mut().ok_or_else(|| io::Error::other("reset before starting"))
                .and_then(|battle| battle.begin(&mut out, &packs, args)),
            "DECIDE" if decision_ticks.is_some() => battle.as_mut()
                .ok_or_else(|| io::Error::other("reset before choosing tactics"))
                .and_then(|battle| battle.decide(&mut out, &packs, args)),
            "OBSERVE" if decision_ticks.is_some() && args.is_empty() => battle.as_ref()
                .filter(|battle| battle.at_decision())
                .ok_or_else(|| io::Error::other("the next decision window is not ready"))
                .and_then(|battle| battle.observations(&mut out, roster)),
            "STATS" if args.is_empty() => battle.as_ref()
                .ok_or_else(|| io::Error::other("reset before inspecting the battle"))
                .and_then(|battle| battle.stats(&mut out)),
            "ABORT" if decision_ticks.is_some() && args.is_empty() => battle.as_mut()
                .ok_or_else(|| io::Error::other("there is no battle to abort"))
                .and_then(|battle| battle.abort(&mut out)),
            "ADVANCE" => (|| {
                let budget = args.parse::<u32>().ok().filter(|&budget| budget > 0)
                    .ok_or_else(|| io::Error::other("ADVANCE requires a positive tick count"))?;
                battle.as_mut().ok_or_else(|| io::Error::other("reset before advancing"))?
                    .advance(&mut out, budget)
            })(),
            "QUIT" if args.is_empty() => break,
            _ => Err(io::Error::other("unknown battle opening request")),
        };
        if let Err(error) = result {
            writeln!(out, "{{\"error\":{:?}}}", error.to_string())?;
        }
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battle_stats_read_an_unrecorded_tactics_bout_without_changing_it() {
        let arena = Case::parse("73161 tanks10 close 0").unwrap().build();
        let rules = Arc::new(Tuning::disabled_zero());
        let mut battle = Battle::new(&arena, &rules, Some(80));
        let mut output = Vec::new();
        assert!(battle.stats(&mut output).is_err());
        battle.begin(&mut output, &[rules], "0 0").unwrap();
        let mut reading = Vec::new();
        battle.stats(&mut reading).unwrap();
        assert!(std::str::from_utf8(&reading).unwrap().contains("\"alive\":[10,10]"));
        battle.advance(&mut output, 80).unwrap();
        let state = battle.range.state_hash();
        reading.clear();
        battle.stats(&mut reading).unwrap();
        assert!(std::str::from_utf8(&reading).unwrap()
            .starts_with(&format!("{{\"tick\":{},", battle.range.tick)));
        assert_eq!(battle.range.state_hash(), state);
    }

    #[test]
    fn roster_observations_keep_casualties_slots_and_perspectives_distinct() {
        use roster_observation::{GLOBAL_FIELDS, SCALE, TEAM_SLOTS, UNIT_FIELDS};
        let case = Case::parse("73161 tanks10 close 0").unwrap();
        let mut battle = Battle::new(&case.build(), &Arc::new(Tuning::disabled_zero()), Some(80));
        let mut observation = battle.range.enemy_ai_observation().unwrap();
        let read = |battle: &Battle, observation: &Observation| {
            roster_observation::encode(&battle.range, observation, battle.start, battle.ticks).unwrap()
        };
        let field = |name| UNIT_FIELDS.iter().position(|field| *field == name).unwrap();
        let offset = |block, slot| GLOBAL_FIELDS.len() + (block * TEAM_SLOTS + slot) * UNIT_FIELDS.len();
        let first = read(&battle, &observation);
        assert_eq!(&first[0][..7], &[0, SCALE, SCALE, SCALE, SCALE, 0, 0]);
        for slot in 0..TEAM_SLOTS {
            let own = offset(0, slot);
            let other = offset(1, slot);
            assert_eq!(first[0][own + field("present")], SCALE);
            assert_eq!(first[0][own + field("tank")], SCALE);
            assert_eq!(first[0][own + field("across")] + first[1][other + field("across")], SCALE);
            assert_eq!(first[0][own + field("forward")] + first[1][other + field("forward")], SCALE);
        }
        let original = meta_policy_features(&battle.range, &observation, true, battle.ticks, true);
        for count in (4..10).rev() {
            battle.range.units[count].status.alive = false;
            observation.units[count].alive = false;
            let perspectives = read(&battle, &observation);
            assert_eq!(perspectives[0][1], count as u16 * 100);
            assert_eq!(perspectives[1][2], count as u16 * 100);
            assert_eq!(perspectives[0][5], (10 - count) as u16 * 100);
            assert_eq!(perspectives[0][offset(0, count) + field("present")], SCALE);
            assert_eq!(perspectives[0][offset(0, count) + field("alive")], 0);
            assert_eq!(perspectives[0][offset(0, count) + field("damage")], SCALE);
            let legacy = meta_policy_features(&battle.range, &observation, true, battle.ticks, true);
            assert_eq!(legacy[0], original[0]);
        }
        battle.range.units[0].motion.destination = Some([384, 384]);
        observation.units[0].ordered_target = Some(12);
        let [blue, red] = read(&battle, &observation);
        assert_eq!(blue[offset(0, 0) + field("target_slot")], 300);
        assert_eq!(blue[offset(0, 0) + field("has_destination")], SCALE);
        assert_eq!(blue[offset(0, 0) + field("destination_forward")], 300);
        assert_eq!(red[offset(1, 0) + field("destination_forward")], 700);
        assert_eq!(
            blue[offset(0, 0) + field("destination_across")] + red[offset(1, 0) + field("destination_across")],
            SCALE,
        );
    }

    #[test]
    fn battle_opening_chunks_preserve_the_sides_and_exact_native_replay() {
        let case = Case::parse("73161 tanks10 close 1").unwrap();
        let arena = case.build();
        let batch = procedural_arenas_with_rosters(case.seed, 2, Split::Holdout,
                                                  case.deployment, Some(case.family), false);
        assert_eq!(arena.snapshot, batch[1].snapshot);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::from_ron(include_str!("../../../../../data/battle-ai-ml.ron")).unwrap());
        let packs = [rules.clone(), model.clone()];
        let expected = simulate_controlled_world(
            restore_match(&arena, rules.clone(), model, true), arena.ticks, None, None, None,
        );
        let mut battle = Battle::new(&arena, &rules, None);
        let mut output = Vec::new();
        assert!(battle.advance(&mut output, 24).is_err());
        assert!(battle.begin(&mut output, &packs, "0 2").is_err());

        let root = std::env::temp_dir().join(format!("rts opening test {}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let tape_path = root.join("attempt.rtsr");
        battle.begin(&mut output, &packs, &format!("0 1 {}", tape_path.display())).unwrap();
        let live_path = tape_path.with_extension("live.rtsr");
        let live = Tape::decode(&fs::read(&live_path).unwrap()).unwrap();
        assert_eq!(live.start, live.end);
        assert!(!tape_path.exists());
        battle.advance(&mut output, 24).unwrap();
        assert!(!tape_path.exists());
        while !matches!(battle.phase, Phase::Finished) {
            battle.advance(&mut output, 24).unwrap();
        }
        assert!(battle.advance(&mut output, 24).is_err());
        assert_eq!(battle.range.tick, expected.tick);
        assert_eq!(battle.range.state_hash(), expected.state_hash());
        let tape = Tape::decode(&fs::read(&tape_path).unwrap()).unwrap();
        assert_eq!(tape.snapshot, live.snapshot);
        assert!(tape.records.is_empty());
        let replay = BlastRange::restore(tape.config, &tape.snapshot).unwrap();
        let replay = simulate_controlled_world(replay, tape.end - tape.start, None, None, None);
        assert_eq!(replay.state_hash(), tape.end_hash);
        fs::remove_file(live_path).unwrap();
        fs::remove_file(tape_path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn battle_tactics_decision_trace_preserves_mixed_approach_replay_state() {
        let arena = Case::parse("20261206 spider approach 3 mixed").unwrap().build();
        let packs = [Arc::new(Tuning::disabled_zero()), Arc::new(Tuning::stock())];
        let mut baseline = Battle::new(&arena, &packs[0], Some(80));
        let mut inspected = Battle::new(&arena, &packs[0], Some(80));
        inspected.range.enable_battle_ai_trace();
        for _ in 0..160 {
            baseline.range.step();
            inspected.range.step();
        }
        assert_eq!(baseline.range.state_hash(), inspected.range.state_hash());
        for battle in [&mut baseline, &mut inspected] {
            battle.apply_choice(&packs, [0, 1]);
            battle.range.step();
        }
        assert_eq!(inspected.range.battle_ai_trace().unwrap().tick, 160);
        assert_eq!(baseline.range.state_hash(), inspected.range.state_hash());
    }

    #[test]
    fn battle_tactics_windows_preserve_the_sides_and_exact_native_replay() {
        let arena = Case::parse("73161 tanks10 close 1").unwrap().build();
        let packs = [Arc::new(Tuning::disabled_zero()), Arc::new(Tuning::stock())];
        let mut battle = Battle::new(&arena, &packs[0], Some(24));
        let mut output = Vec::new();
        let root = std::env::temp_dir().join(format!("rts battle tactics {}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!("{}.rtsr", std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        battle.begin(&mut output, &packs, &format!("0 1 {}", path.display())).unwrap();
        assert!(battle.decide(&mut output, &packs, "1 0").is_err());
        battle.advance(&mut output, u32::MAX).unwrap();
        let first = battle.start + 24;
        assert_eq!(battle.range.tick, first);
        assert!(battle.advance(&mut output, 1).is_err());
        assert!(battle.decide(&mut output, &packs, "2 0").is_err());
        battle.decide(&mut output, &packs, "1 0").unwrap();
        battle.advance(&mut output, u32::MAX).unwrap();
        let second = first + 24;
        assert_eq!(battle.range.tick, second);
        battle.decide(&mut output, &packs, "1 1").unwrap();
        while !matches!(battle.phase, Phase::Finished) {
            if battle.at_decision() {
                battle.decide(&mut output, &packs, "1 1").unwrap();
            }
            battle.advance(&mut output, u32::MAX).unwrap();
        }
        let live_path = path.with_extension("live.rtsr");
        let mut live = Tape::decode(&fs::read(&live_path).unwrap()).unwrap();
        let tape = Tape::decode(&fs::read(&path).unwrap()).unwrap();
        let switches = [[first, 1, 0], [second, 1, 1]];
        let tactics = tape.tactics.as_ref().unwrap();
        assert_eq!(tactics.switches(), &switches);
        assert_eq!(tactics.choices_at(first), [0, 1]);
        assert_eq!(tactics.choices_at(first + 1), [1, 0]);
        assert_eq!(tactics.choices_at(tape.end), [1, 1]);
        let live_tactics = live.tactics.as_mut().unwrap();
        assert!(!live_tactics.update_live(&switches, tape.start, tape.start, first));
        assert!(live_tactics.update_live(&switches[..1], tape.start, tape.start, second));
        assert!(!live_tactics.update_live(&[[first, 1, 1]], tape.start, second, tape.end));
        assert!(live_tactics.update_live(&switches, tape.start, second, tape.end));
        for replay in [&live, &tape] {
            let mut world = BlastRange::restore(replay.config, &replay.snapshot).unwrap();
            while world.tick < tape.end {
                if world.tick == first || world.tick == second {
                    let mut before = world.state_hash();
                    replay.apply_tactics(&mut world);
                    assert_ne!(before, world.state_hash());
                    before = world.state_hash();
                    replay.apply_tactics(&mut world);
                    assert_eq!(before, world.state_hash());
                } else {
                    replay.apply_tactics(&mut world);
                }
                world.step();
            }
            assert_eq!(world.state_hash(), tape.end_hash);
        }
        fs::remove_file(live_path).unwrap();
        fs::remove_file(path).unwrap();
    }
}
