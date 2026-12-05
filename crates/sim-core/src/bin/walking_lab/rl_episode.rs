//! A persistent game-side environment for locomotion experiments.
use super::*;
use sim_core::blast::motion::floor;
use sim_core::blast::walking_arenas::parse_walker_token;
use sim_core::range_replay::{encode_live_commands, MAX_LIVE_COMMAND_BYTES};

const TICKS_PER_ACTION: u32 = 12;
const TICKS_PER_DETOUR: u32 = 36;
const PILOT_ACTIONS: [[i8; 2]; 5] = [[1, -1], [1, 1], [-1, 0], [0, -1], [0, 1]];
const FIRST_DETOUR: usize = PILOT_ACTIONS.len() + 1;
const ACTIONS: usize = FIRST_DETOUR + 2;

struct Episode {
    sim: BlastRange,
    goal: [i32; 2],
    timeout: u32,
    started: u32,
    distance: f64,
    last_progress: f64,
    previous_action: Option<usize>,
    terminated: bool,
    truncated: bool,
    tape: Option<Tape>,
    streaming: bool,
}

impl Episode {
    fn new(fixture: &SurfaceWatch, offset: i32, record: bool) -> Result<Self, &'static str> {
        let mut sim = BlastRange::restore(fixture.config, &fixture.snapshot)
            .ok_or("cannot restore course snapshot")?;
        let mut goal = fixture.goal;
        goal[1] = goal[1].checked_add(offset).ok_or("invalid course offset")?;
        if !(0..sim.world.nz as i32).contains(&goal[1]) {
            return Err("goal outside the course");
        }
        sim.set_walking_ml_override(Some(Arc::new(Tuning::disabled_zero())));
        let started = sim.tick;
        let tape = if record {
            let snapshot = sim.snapshot();
            if snapshot.len() > sim_core::range_replay::MAX_SNAPSHOT {
                return Err("snapshot exceeds replay limit");
            }
            sim.start_command_capture(fixture.ticks.div_ceil(TICKS_PER_ACTION) as usize)?;
            Some(Tape { snapshot, config: sim.config, start: started, end: started, records: Vec::new(), end_hash: 0 })
        } else {
            None
        };
        let distance = Self::distance(&sim, goal);
        Ok(Self {
            sim, goal, timeout: fixture.ticks, started, distance, last_progress: 0.0,
            previous_action: None, terminated: false, truncated: false, tape, streaming: false,
        })
    }

    fn distance(sim: &BlastRange, [x, z]: [i32; 2]) -> f64 {
        let [px, _, pz] = sim.units[0].motion.pos;
        (f64::from(x) - fx_to_f64(px)).hypot(f64::from(z) - fx_to_f64(pz))
    }

    fn goal_angle(&self) -> i32 {
        let [x, _, z] = self.sim.units[0].motion.pos;
        angle::atan2(Fx::from_int(self.goal[1]).sub(z).raw(), Fx::from_int(self.goal[0]).sub(x).raw())
    }

    fn detour(&self, side: i32) -> [i32; 2] {
        let [x, _, z] = self.sim.units[0].motion.pos;
        let forward = self.goal_angle();
        let across = forward + side * angle::QUARTER;
        let along = Fx::from_int(48);
        let wide = Fx::from_int(36);
        let tx = x.add(angle::cos(forward).mul(along)).add(angle::cos(across).mul(wide));
        let tz = z.add(angle::sin(forward).mul(along)).add(angle::sin(across).mul(wide));
        [
            tx.to_int_trunc().clamp(1, self.sim.world.nx as i32 - 2),
            tz.to_int_trunc().clamp(1, self.sim.world.nz as i32 - 2),
        ]
    }

    fn step(&mut self, action: usize) -> Result<f64, &'static str> {
        if self.terminated || self.truncated {
            return Err("reset a finished episode before stepping");
        }
        if action >= ACTIONS {
            return Err("unknown action");
        }
        let (order, destination) = if action == 0 {
            (Order::Move, Some(self.goal))
        } else if action >= FIRST_DETOUR {
            let side = if action == FIRST_DETOUR { -1 } else { 1 };
            (Order::Move, Some(self.detour(side)))
        } else {
            let [throttle, turn] = PILOT_ACTIONS[action - 1];
            (Order::Pilot { throttle, turn, aim: [self.goal[0], 0, self.goal[1]], fire: false }, None)
        };
        let continue_detour = action >= FIRST_DETOUR && self.sim.units[0].motion.destination.is_none();
        if self.previous_action != Some(action) || continue_detour {
            self.sim.execute_command(Command::Order { actor: 0, order, destination });
            self.previous_action = Some(action);
        }
        let duration = if action >= FIRST_DETOUR { TICKS_PER_DETOUR } else { TICKS_PER_ACTION };
        let action_tick = self.sim.tick;
        let mut arrived = false;
        for _ in 0..duration {
            self.sim.step();
            let walker = &self.sim.units[0];
            arrived = walker.status.alive && evaluate_unit_arrival(&walker.motion, self.goal).arrived();
            self.terminated = arrived || !walker.status.alive;
            self.truncated = !self.terminated && self.sim.tick - self.started >= self.timeout;
            if self.terminated || self.truncated {
                break;
            }
        }
        let distance = Self::distance(&self.sim, self.goal);
        self.last_progress = self.distance - distance;
        self.distance = distance;
        if (self.terminated || self.truncated) && self.tape.is_some() {
            let trace = self.sim.finish_command_capture().expect("active episode capture");
            let tape = self.tape.as_mut().unwrap();
            tape.end = self.sim.tick;
            tape.end_hash = self.sim.state_hash();
            assert!(trace.complete(), "episode capture must contain every action");
            tape.records = trace.records;
        }
        let completion = if arrived { 1.0 } else if self.terminated || self.truncated { -1.0 } else { 0.0 };
        let time_cost = 0.01 * f64::from(self.sim.tick - action_tick) / f64::from(TICKS_PER_ACTION);
        Ok(completion + self.last_progress / 256.0 - time_cost)
    }

    fn reply(&self, out: &mut impl Write, reward: f64) -> io::Result<()> {
        let walker = &self.sim.units[0];
        let motion = &walker.motion;
        let [x, _, z] = motion.pos;
        let heading = motion.drive.head;
        let error = angle::diff(self.goal_angle(), heading);
        let floor_at = |angle, distance| {
            let x = x.add(angle::cos(angle).mul(Fx::from_int(distance)));
            let z = z.add(angle::sin(angle).mul(Fx::from_int(distance)));
            floor(&self.sim.world, x.to_int_trunc(), z.to_int_trunc())
        };
        let base = floor_at(heading, 0);
        let look = [heading - angle::QUARTER / 2, heading, heading + angle::QUARTER / 2]
            .map(|bearing| floor_at(bearing, 32) - base);
        let arrived = walker.status.alive && evaluate_unit_arrival(motion, self.goal).arrived();
        write!(
            out,
            "{{\"observation\":[{error},{:.6},{:.6},{},{},{},{}],\"reward\":{reward:.8},\"terminated\":{},\"truncated\":{},\"arrived\":{arrived},\"ticks\":{}",
            self.last_progress, self.distance, look[0], look[1], look[2],
            self.previous_action.unwrap_or(0), self.terminated, self.truncated, self.sim.tick - self.started,
        )?;
        if self.streaming {
            let tape = self.tape.as_ref().expect("streamed episodes are recorded");
            let records = self.sim.captured_commands().unwrap_or(&tape.records);
            let commands = encode_live_commands(records);
            assert!(commands.len() <= MAX_LIVE_COMMAND_BYTES, "live command prefix exceeds replay limit");
            write!(out, ",\"tick\":{},\"commands\":{commands:?}", self.sim.tick)?;
            if self.terminated || self.truncated {
                write!(out, ",\"end_hash\":{}", tape.end_hash)?;
            }
        }
        writeln!(out, "}}")
    }

    fn start_stream(&mut self, path: &Path) -> io::Result<()> {
        let tape = self.tape.as_mut().filter(|_| self.sim.tick == self.started && !self.streaming)
            .ok_or_else(|| io::Error::other("live snapshot requires a fresh recorded episode"))?;
        tape.end_hash = self.sim.state_hash();
        let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
        write_atomic(path, &staging, &tape.encode(), false)?;
        self.streaming = true;
        Ok(())
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let tape = self.tape.as_ref()
            .filter(|_| self.terminated || self.truncated)
            .ok_or_else(|| io::Error::other("save requires a finished recorded episode"))?;
        let bytes = verify_tape(tape)?;
        let staging = path.with_added_extension(format!("partial.{}", std::process::id()));
        write_atomic(path, &staging, &bytes, false)
    }
}

type FixtureKey = (String, String, Option<usize>);

pub(super) fn serve() -> io::Result<()> {
    let mut fixtures = std::collections::BTreeMap::<FixtureKey, SurfaceWatch>::new();
    let mut episode: Option<Episode> = None;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let mut args = line.trim().split_whitespace();
        let result = match args.next() {
            Some("HELLO") if args.next().is_none() => {
                writeln!(out, concat!(
                    "{{\"version\":3,\"live_commands\":true,\"actions\":{},\"ticks_per_action\":{},\"ticks_per_detour\":{},",
                    "\"action_names\":[\"route\",\"forward_left\",\"forward_right\",\"reverse\",",
                    "\"turn_left\",\"turn_right\",\"detour_left\",\"detour_right\"],",
                    "\"observation_fields\":[\"heading_error\",\"progress\",\"distance\",\"floor_left\",",
                    "\"floor_forward\",\"floor_right\",\"previous_action\"]}}"
                ), ACTIONS, TICKS_PER_ACTION, TICKS_PER_DETOUR)
            }
            Some("RESET") => reset(&mut fixtures, &mut episode, args, &mut out),
            Some("STEP") => (|| {
                let action = args.next().and_then(|value| value.parse::<usize>().ok())
                    .filter(|_| args.next().is_none()).ok_or_else(|| io::Error::other("STEP requires an action"))?;
                let episode = episode.as_mut().ok_or_else(|| io::Error::other("reset before stepping"))?;
                let reward = episode.step(action).map_err(io::Error::other)?;
                episode.reply(&mut out, reward)
            })(),
            Some("SNAPSHOT") => (|| {
                let path = line.trim().strip_prefix("SNAPSHOT ").filter(|p| !p.is_empty())
                    .ok_or_else(|| io::Error::other("SNAPSHOT requires a path"))?;
                let episode = episode.as_mut().ok_or_else(|| io::Error::other("reset before taking a snapshot"))?;
                episode.start_stream(Path::new(path))?;
                writeln!(out, "{{\"tick\":{},\"commands\":[]}}", episode.started)
            })(),
            Some("SAVE") => (|| {
                let path = line.trim().strip_prefix("SAVE ").filter(|p| !p.is_empty())
                    .ok_or_else(|| io::Error::other("SAVE requires a path"))?;
                episode.as_ref().ok_or_else(|| io::Error::other("reset before saving"))?.save(Path::new(path))?;
                writeln!(out, "{{\"saved\":true}}")
            })(),
            Some("QUIT") => break,
            _ => Err(io::Error::other("unknown RL request")),
        };
        if let Err(error) = result {
            writeln!(out, "{{\"error\":{:?}}}", error.to_string())?;
        }
        out.flush()?;
    }
    Ok(())
}

fn reset(
    fixtures: &mut std::collections::BTreeMap<FixtureKey, SurfaceWatch>,
    episode: &mut Option<Episode>,
    args: std::str::SplitWhitespace<'_>,
    out: &mut impl Write,
) -> io::Result<()> {
    let err = |message| io::Error::other(message);
    let fields = args.collect::<Vec<_>>();
    let &[surface, walker, leg, offset, record] = fields.as_slice() else {
        return Err(err("RESET requires terrain, walker, lost leg or -, offset, and recording 0 or 1"));
    };
    let surface = EngineSurface::from_token(surface).ok_or_else(|| err("unknown terrain"))?;
    let walker = parse_walker_token(walker).ok_or_else(|| err("unknown walker"))?;
    let leg = if leg == "-" { None } else {
        Some(leg.parse::<usize>().map_err(|_| err("invalid lost leg"))?)
    };
    let offset = offset.parse::<i32>().map_err(|_| err("invalid offset"))?;
    let record = match record { "0" => false, "1" => true, _ => return Err(err("recording must be 0 or 1")) };
    let key = (surface.slug().to_owned(), sim_core::blast::walking_arenas::walker_slug(walker).to_owned(), leg);
    if !fixtures.contains_key(&key) {
        let (mut sim, goal) = setup_surface_case_unissued(surface, walker);
        if let Some(leg) = leg {
            if !remove_fixture_leg(&mut sim, 0, leg) {
                return Err(err("walker has no such removable leg"));
            }
        }
        materialize_arena_for_snapshot(&mut sim, surface);
        if fixtures.len() == 8 {
            fixtures.pop_first();
        }
        fixtures.insert(key.clone(), SurfaceWatch {
            snapshot: sim.snapshot(), config: sim.config, goal, ticks: surface.default_ticks(),
        });
    }
    let next = Episode::new(&fixtures[&key], offset, record).map_err(io::Error::other)?;
    next.reply(out, 0.0)?;
    *episode = Some(next);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::range_replay::decode_live_commands;

    #[test]
    fn experimental_recovery_actions_replay_to_the_terminal_state() {
        let mut fixture = SurfaceWatch::new(EngineSurface::RockyBoulders);
        fixture.ticks = 30;
        let mut episode = Episode::new(&fixture, 36, true).unwrap();
        assert!(episode.step(999).is_err());
        let mut prefixes = Vec::new();
        for action in [0, 1, FIRST_DETOUR] {
            episode.step(action).unwrap();
            if let Some(commands) = episode.sim.captured_commands() {
                prefixes.push((episode.sim.tick, encode_live_commands(commands)));
            }
        }
        assert!(episode.truncated && !episode.terminated);
        assert!(episode.step(0).is_err());
        let tape = episode.tape.as_ref().unwrap();
        assert_eq!(tape.records.len(), 3);
        assert_eq!(tape.end - tape.start, 30);
        assert_eq!(tape.end_hash, episode.sim.state_hash());
        for (index, (tick, bytes)) in prefixes.iter().enumerate() {
            assert_eq!(decode_live_commands(bytes, tape.start, *tick).unwrap(), tape.records[..=index]);
        }
        verify_tape(tape).unwrap();
    }
}
