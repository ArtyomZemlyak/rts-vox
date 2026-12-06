//! A single simultaneous opening decision followed by an observable native fight.
use super::*;
use std::{collections::VecDeque, path::PathBuf};

const FAMILIES: [&str; 6] = ["open", "ridge", "shield", "crossing", "spider", "tanks10"];
const ARENA_CACHE: usize = 6;

#[derive(PartialEq, Eq)]
struct Case {
    seed: u64,
    family: &'static str,
    deployment: Deployment,
    variant: usize,
}

impl Case {
    fn parse(fields: &str) -> io::Result<Self> {
        let fields = fields.split_whitespace().collect::<Vec<_>>();
        let [seed, family, deployment, variant] = fields.as_slice() else {
            return Err(io::Error::other("RESET requires seed, family, deployment and layout index"));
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
        })
    }

    fn build(&self) -> SkirmishArena {
        procedural_arena_variants(self.seed, self.variant..self.variant + 1,
                                 Split::Holdout, self.deployment, Some(self.family), false)
            .pop().expect("validated procedural arena")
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
}

impl Battle {
    fn new(arena: &SkirmishArena, rules: &Arc<Tuning>) -> Self {
        let range = restore_match(arena, Arc::clone(rules), Arc::clone(rules), true);
        let start = range.tick;
        Self { range, arena: arena.name.clone(), ticks: arena.ticks, start, phase: Phase::Choose }
    }

    fn observations(&self, out: &mut impl Write) -> io::Result<()> {
        let observation = self.range.enemy_ai_observation()
            .ok_or_else(|| io::Error::other("opening observation unavailable"))?;
        let sides = [true, false].map(|allied| {
            meta_policy_features(&self.range, &observation, allied, self.ticks, true)
        });
        let units = [true, false].map(|allied| {
            (0..self.range.units.len()).filter(|&id| self.range.allied(id) == allied).count()
        });
        writeln!(out, "{{\"arena\":{:?},\"tick\":{},\"horizon\":{},\"units\":{units:?},\"observations\":{sides:?}}}",
                 self.arena, self.start, self.ticks)
    }

    fn begin(&mut self, out: &mut impl Write, packs: &[Arc<Tuning>], input: &str) -> io::Result<()> {
        if !matches!(self.phase, Phase::Choose) {
            return Err(io::Error::other("reset before choosing the opening"));
        }
        let mut fields = input.splitn(3, ' ');
        let mut tactic = || fields.next().and_then(|action| action.parse::<usize>().ok())
            .and_then(|action| packs.get(action)).cloned()
            .ok_or_else(|| io::Error::other("START requires a valid tactic for each side"));
        let blue = tactic()?;
        let red = tactic()?;
        let path = fields.next().filter(|path| !path.is_empty()).map(PathBuf::from);
        self.range.set_battle_ai_ml_overrides(Some(blue), Some(red));
        let recording = if let Some(path) = path {
            if path.extension().and_then(|extension| extension.to_str()) != Some("rtsr") {
                return Err(io::Error::other("recording path must end in .rtsr"));
            }
            let live = path.with_extension("live.rtsr");
            if path.exists() || live.exists() {
                return Err(io::Error::other("recording path already exists"));
            }
            let tape = Tape {
                snapshot: self.range.snapshot(), config: self.range.config, start: self.start,
                end: self.start, records: Vec::new(), end_hash: self.range.state_hash(),
            };
            save_replay_tape(&live, &tape)?;
            Some(Recording { path, tape })
        } else {
            None
        };
        self.phase = Phase::Running(recording);
        writeln!(out, "{{\"tick\":{}}}", self.start)
    }

    fn advance(&mut self, out: &mut impl Write, budget: u32) -> io::Result<()> {
        let Phase::Running(recording) = &mut self.phase else {
            return Err(io::Error::other("choose the opening before advancing"));
        };
        let end = self.start.saturating_add(self.ticks);
        let frontier = self.range.tick.saturating_add(budget).min(end);
        while self.range.tick < frontier && both_sides_armed(&self.range) {
            self.range.step();
        }
        let tick = self.range.tick;
        let disarmed = !both_sides_armed(&self.range);
        if tick < end && !disarmed {
            return writeln!(out, "{{\"tick\":{tick},\"done\":false}}");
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
            "\"alive\":[{},{}],\"armed\":[{},{}],\"damage\":[{:.8},{:.8}],\"disarmed\":{}}}"
        ), tick, hash, result.win, result.score, result.own_alive, result.opp_alive,
            result.own_armed, result.opp_armed, result.own_dmg_pct, result.opp_dmg_pct, disarmed)
    }
}

pub(super) fn serve(paths: &[String]) -> io::Result<()> {
    if paths.is_empty() {
        return Err(io::Error::other("provide at least one tactic pack"));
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
            "HELLO" if args.is_empty() => writeln!(out,
                "{{\"version\":1,\"actions\":{},\"features\":{},\"families\":{FAMILIES:?}}}",
                packs.len(), META_OPENING_INPUTS),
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
                let next = Battle::new(&arena, &packs[0]);
                arenas.push_front((case, arena));
                arenas.truncate(ARENA_CACHE);
                next.observations(&mut out)?;
                battle = Some(next);
                Ok(())
            })(),
            "START" => battle.as_mut().ok_or_else(|| io::Error::other("reset before starting"))
                .and_then(|battle| battle.begin(&mut out, &packs, args)),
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
        let mut battle = Battle::new(&arena, &rules);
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
}
