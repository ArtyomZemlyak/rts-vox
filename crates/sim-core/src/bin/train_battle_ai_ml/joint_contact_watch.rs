use super::*;

#[derive(Clone, Copy)]
pub(super) struct Options<'a> {
    tape: &'a Path,
    allied: bool,
}

impl<'a> Options<'a> {
    pub(super) fn new(tape: &'a Path, side: Option<&str>) -> Self {
        let allied = match side.unwrap_or("Allied") {
            "Allied" => true,
            "Enemy" => false,
            _ => panic!("forecast watch side must be Allied or Enemy"),
        };
        assert_eq!(tape.extension().and_then(|ext| ext.to_str()), Some("rtsr"),
                   "forecast watch path must end in .rtsr");
        for path in [tape.to_owned(), tape.with_extension("live.rtsr"), tape.with_extension("control.rtsr")] {
            assert!(!path.exists(), "forecast watch tape already exists: {}", path.display());
        }
        Self { tape, allied }
    }
}

pub(super) struct Capture<'a> {
    tape: Option<&'a Path>,
    control: Option<Tape>,
    pub(super) selected: Option<Tape>,
}

impl<'a> Capture<'a> {
    pub(super) fn new(options: Options<'a>, allied: bool) -> Self {
        Self {
            tape: (options.allied == allied).then_some(options.tape),
            control: None,
            selected: None,
        }
    }

    pub(super) fn snapshot(&self, world: &BlastRange) -> Option<Tape> {
        self.tape.map(|_| Tape {
            snapshot: world.snapshot(),
            config: world.config,
            start: world.tick,
            end: world.tick,
            records: Vec::new(),
            tactics: None,
            end_hash: world.state_hash(),
        })
    }

    pub(super) fn publish_horizon(&self, horizon: u32) {
        if self.tape.is_some() {
            println!("CONTACT_HORIZON\t{horizon}");
        }
    }

    pub(super) fn start_control(&mut self, world: &mut BlastRange) {
        if self.tape.is_some() && both_sides_armed(world) {
            // The alternative snapshot is taken after the same decision tick.
            world.step();
            self.control = self.snapshot(world);
        }
    }

    pub(super) fn finish_control(self, world: BlastRange, end: u32, allied: bool) -> MatchOutcome {
        let world = finish_trial_world(world, end);
        if let Some(mut tape) = self.control {
            let path = self.tape.expect("captured control").with_extension("control.rtsr");
            seal(&path, &world, &mut tape);
        }
        assess_match(&world, allied)
    }

    pub(super) fn finish_candidate(
        &mut self,
        world: BlastRange,
        end: u32,
        allied: bool,
        side: &str,
        key: [usize; 3],
    ) -> MatchOutcome {
        let unchanged = key == [3, 0, 0];
        let tape = if unchanged { self.control.take() } else { self.selected.take() };
        let finished = self.finish_recorded(world, end, side, key, tape, unchanged);
        assess_match(&finished, allied)
    }

    pub(super) fn finish_breadth(
        &self,
        world: BlastRange,
        end: u32,
        allied: bool,
        plan: Option<Plan>,
        tape: Option<Tape>,
    ) -> BlastRange {
        let side = if allied { "Allied" } else { "Enemy" };
        let key = plan.map_or([3, 0, 0], contact_key);
        self.finish_recorded(world, end, side, key, tape, false)
    }

    fn finish_recorded(
        &self,
        mut world: BlastRange,
        end: u32,
        side: &str,
        key: [usize; 3],
        tape: Option<Tape>,
        copy_control: bool,
    ) -> BlastRange {
        let Some((path, mut tape)) = self.tape.zip(tape) else {
            return finish_trial_world(world, end);
        };
        // One immutable starting snapshot. Progress events expose the real simulated frontier.
        save_replay_tape(&path.with_extension("live.rtsr"), &tape).expect("save forecast live tape");
        let advance = |world: &BlastRange, hash: Option<u64>| {
            let hash = hash.map_or_else(|| "-".to_owned(), |value| value.to_string());
            let progress = assess_match(world, true).battle_progress();
            println!("CONTACT_LIVE\t{side}\t{}\t{hash}\t{key:?}\t{progress}", world.tick);
        };
        advance(&world, None);
        while world.tick < end && both_sides_armed(&world) {
            let frontier = world.tick.saturating_add(24).min(end);
            while world.tick < frontier && both_sides_armed(&world) {
                world.step();
            }
            if world.tick < end && both_sides_armed(&world) {
                advance(&world, None);
            }
        }
        seal(path, &world, &mut tape);
        if copy_control {
            save_replay_tape(&path.with_extension("control.rtsr"), &tape)
                .expect("save unchanged forecast control tape");
        }
        advance(&world, Some(tape.end_hash));
        world
    }
}

fn seal(path: &Path, world: &BlastRange, tape: &mut Tape) {
    tape.end = world.tick;
    tape.end_hash = world.state_hash();
    save_replay_tape(path, tape).expect("seal forecast tape");
}
