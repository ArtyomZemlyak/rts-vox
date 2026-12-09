//! A persistent game-side environment for locomotion experiments.
use super::*;
use sim_core::blast::motion::floor;
use sim_core::blast::walking_arenas::parse_walker_token;
use sim_core::range_replay::{encode_live_commands, MAX_LIVE_COMMAND_BYTES};

const TICKS_PER_ACTION: u32 = 12;
const TICKS_PER_DETOUR: u32 = 36;
const MAX_LOOKAHEAD_TICKS: u32 = 720;
const PROFILE_DISTANCES: [i32; 8] = [8, 16, 24, 32, 48, 64, 80, 96];
const PILOT_ACTIONS: [[i8; 2]; 5] = [[1, -1], [1, 1], [-1, 0], [0, -1], [0, 1]];
const FIRST_DETOUR: usize = PILOT_ACTIONS.len() + 1;
const ACTIONS: usize = FIRST_DETOUR + 2;

/// An opening waypoint that stays active until the walker clears the space
/// beside the missing leg. Returns to the original goal on an exact sim tick.
#[derive(Clone, Copy)]
struct StartDetour {
    waypoint: [i32; 2],
    spawn_z: i32,
    away: i32,
    clearance: i32,
}

struct Episode {
    fixture: Arc<SurfaceWatch>,
    course_seed: Option<u64>,
    offset: i32,
    actions: Vec<usize>,
    sim: BlastRange,
    goal: [i32; 2],
    timeout: u32,
    started: u32,
    distance: f64,
    last_progress: f64,
    previous_action: Option<usize>,
    start_detour: Option<StartDetour>,
    detour_in_progress: Option<StartDetour>,
    back_short_allowed: bool,
    terminated: bool,
    truncated: bool,
    tape: Option<Tape>,
    streaming: bool,
}

impl Episode {
    fn new(fixture: Arc<SurfaceWatch>, offset: i32, record: bool) -> Result<Self, &'static str> {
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
            Some(Tape { snapshot, config: sim.config, start: started, end: started, records: Vec::new(), tactics: None, end_hash: 0 })
        } else {
            None
        };
        let distance = Self::distance(&sim, goal);
        let timeout = fixture.ticks;
        Ok(Self {
            fixture, course_seed: None, offset, actions: Vec::new(), sim, goal, timeout, started, distance, last_progress: 0.0,
            previous_action: None, start_detour: None, detour_in_progress: None, back_short_allowed: false,
            terminated: false, truncated: false, tape, streaming: false,
        })
    }

    fn opening_route(&self, forward: i32, across: i32, clearance: i32) -> Result<StartDetour, &'static str> {
        if self.previous_action.is_some() || self.start_detour.is_some() || self.terminated || self.truncated {
            return Err("a start detour must be selected once before stepping");
        }
        let motion = &self.sim.units[0].motion;
        let missing = motion.legs_lost.iter().position(|&leg| leg)
            .and_then(|leg| motion.rigs().get(leg)).ok_or("a start detour requires a missing leg")?;
        let away = -(missing.hip.z.raw().signum() as i32);
        let spawn_z = motion.pos[2].to_int_trunc();
        let waypoint = [motion.pos[0].to_int_trunc() + forward, spawn_z + away * across];
        if away == 0 || waypoint[0] < 1 || self.goal[0] <= waypoint[0] || waypoint[1] < 1
            || waypoint[1] >= self.sim.world.nz as i32 - 1
        {
            return Err("the start detour is outside this course");
        }
        Ok(StartDetour { waypoint, spawn_z, away, clearance })
    }

    fn enable_wide_start(&mut self) -> Result<(), &'static str> {
        let start = self.wide_opening()?;
        self.start_detour = Some(start);
        self.detour_in_progress = Some(start);
        Ok(())
    }

    fn enable_back_short(&mut self) -> Result<(), &'static str> {
        let start = self.back_short_opening().ok_or("short retreat requires eligible detached debris at reset")?;
        self.start_detour = Some(start);
        self.detour_in_progress = Some(start);
        Ok(())
    }

    fn wide_opening(&self) -> Result<StartDetour, &'static str> {
        self.opening_route(82, 100, 58)
    }

    fn back_short_opening(&self) -> Option<StartDetour> {
        if !self.back_short_allowed {
            return None;
        }
        // The measured start for the boulder curriculum. Reacquire the goal after lateral clearance.
        self.opening_route(-16, 72, 38).ok()
    }

    fn start_route_context(&self, out: &mut impl Write, debris: bool) -> io::Result<()> {
        let opening = self.wide_opening().map_err(io::Error::other)?;
        let spawn_x = self.sim.units[0].motion.pos[0].to_int_trunc();
        write!(out, "{{\"forward\":{},\"lateral\":{}",
            self.goal[0] - spawn_x, opening.away * (self.goal[1] - opening.spawn_z))?;
        if debris {
            let side = self.back_short_opening().map_or(0, |detour| -detour.away);
            write!(out, ",\"back_short_side\":{side}")?;
        }
        writeln!(out, "}}")
    }

    fn compare_start_routes(&self, out: &mut impl Write, debris: bool) -> io::Result<()> {
        let opening = self.wide_opening().map_err(io::Error::other)?;
        let back_short = debris.then(|| self.back_short_opening()).flatten();
        let branches = [None, Some(opening), back_short].into_par_iter()
            .take(if back_short.is_some() { 3 } else { 2 }).enumerate().map(|(action, start_detour)| {
            let mut branch = Self::new(Arc::clone(&self.fixture), self.offset, false).map_err(io::Error::other)?;
            branch.sim.set_physics_workers(1);
            branch.sim.set_navigation_workers(1);
            branch.start_detour = start_detour;
            branch.detour_in_progress = start_detour;
            let mut reward = 0.0;
            while !branch.terminated && !branch.truncated {
                reward += branch.step_capped(0, u32::MAX).map_err(io::Error::other)?;
            }
            let walker = &branch.sim.units[0];
            Ok(Preview {
                action, elapsed: branch.sim.tick - branch.started, remaining: branch.distance, reward,
                arrived: walker.status.alive && evaluate_unit_arrival(&walker.motion, self.goal).arrived(),
                done: true, hash: branch.sim.state_hash(),
            })
        }).collect::<io::Result<Vec<_>>>()?;
        write!(out, "{{\"branches\":")?;
        write_previews(out, branches)?;
        writeln!(out, "}}")
    }

    fn finish_start_detour_if_clear(&mut self) {
        let Some(start) = self.detour_in_progress else { return };
        let motion = &self.sim.units[0].motion;
        let lateral = start.away * (motion.pos[2].to_int_trunc() - start.spawn_z);
        if lateral >= start.clearance || motion.destination.is_none() {
            self.detour_in_progress = None;
            self.sim.execute_command(Command::Order { actor: 0, order: Order::Move, destination: Some(self.goal) });
        }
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

    fn terrain_profile(&self, out: &mut impl Write) -> io::Result<()> {
        let motion = &self.sim.units[0].motion;
        let [x, _, z] = motion.pos;
        let [dx, dz] = [Fx::from_int(self.goal[0]).sub(x), Fx::from_int(self.goal[1]).sub(z)];
        let across = self.goal_angle() + angle::QUARTER;
        let world = &self.sim.world;
        let base = floor(world, x.to_int_trunc(), z.to_int_trunc());
        let ground = [-36, 0, 36].map(|lane| {
            let width = Fx::from_int(lane);
            let side_x = angle::cos(across).mul(width);
            let side_z = angle::sin(across).mul(width);
            PROFILE_DISTANCES.map(|percent| {
                let fraction = Fx::from_ratio(percent, 100);
                let sample_x = x.add(dx.mul(fraction)).add(side_x).to_int_trunc().clamp(0, world.nx as i32 - 1);
                let sample_z = z.add(dz.mul(fraction)).add(side_z).to_int_trunc().clamp(0, world.nz as i32 - 1);
                floor(world, sample_x, sample_z) - base
            })
        });
        write!(out, "{{\"ground\":{ground:?},\"missing_hip\":")?;
        if let Some(hip) = motion.legs_lost.iter().position(|&lost| lost)
            .and_then(|leg| motion.rigs().get(leg)).map(|rig| rig.hip)
        {
            write!(out, "[{},{}]", hip.x.to_int_trunc(), hip.z.to_int_trunc())?;
        } else {
            write!(out, "null")?;
        }
        writeln!(out, "}}")
    }

    fn step(&mut self, action: usize) -> Result<f64, &'static str> {
        let reward = self.step_capped(action, u32::MAX)?;
        self.actions.push(action);
        Ok(reward)
    }

    fn step_capped(&mut self, action: usize, limit: u32) -> Result<f64, &'static str> {
        if self.terminated || self.truncated {
            return Err("reset a finished episode before stepping");
        }
        if action >= ACTIONS {
            return Err("unknown action");
        }
        if action != 0 {
            self.detour_in_progress = None;
        }
        let (order, destination) = if action == 0 {
            let destination = self.detour_in_progress.map_or(self.goal, |start| start.waypoint);
            (Order::Move, Some(destination))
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
        for _ in 0..duration.min(limit) {
            self.finish_start_detour_if_clear();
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
        if self.terminated || self.truncated {
            self.seal_recording();
        }
        let completion = if arrived { 1.0 } else if self.terminated || self.truncated { -1.0 } else { 0.0 };
        let time_cost = 0.01 * f64::from(self.sim.tick - action_tick) / f64::from(TICKS_PER_ACTION);
        Ok(completion + self.last_progress / 256.0 - time_cost)
    }

    fn seal_recording(&mut self) {
        if let Some(tape) = &mut self.tape {
            let trace = self.sim.finish_command_capture().expect("active episode capture");
            tape.end = self.sim.tick;
            tape.end_hash = self.sim.state_hash();
            assert!(trace.complete(), "episode capture must contain every action");
            tape.records = trace.records;
        }
    }

    fn truncate(&mut self) {
        if !self.terminated && !self.truncated {
            self.truncated = true;
            self.seal_recording();
        }
    }

    fn preview(&self, ticks: u32, actions: &[usize]) -> io::Result<Vec<Preview>> {
        Ok(self.preview_series(&[ticks], actions)?.into_iter().map(|branch| branch[0]).collect())
    }

    fn preview_series(&self, checkpoints: &[u32], actions: &[usize]) -> io::Result<Vec<Vec<Preview>>> {
        if self.terminated || self.truncated {
            return Err(io::Error::other("reset a finished episode before previewing"));
        }
        if checkpoints.is_empty() || checkpoints.iter().any(|ticks| !(1..=MAX_LOOKAHEAD_TICKS).contains(ticks))
            || actions.is_empty() || actions.len() > ACTIONS
            || actions.iter().any(|&action| action >= ACTIONS)
        {
            return Err(io::Error::other("LOOKAHEAD requires 1–720 ticks and valid actions"));
        }
        // A shorter or unaligned checkpoint could split an action that an
        // independent longer preview would have executed in one command.
        if checkpoints.len() > 1
            && (checkpoints[0] < TICKS_PER_DETOUR
                || checkpoints.iter().any(|ticks| !ticks.is_multiple_of(TICKS_PER_ACTION))
                || checkpoints.windows(2).any(|pair| pair[0] >= pair[1]))
        {
            return Err(io::Error::other("LOOKAHEAD_SERIES needs increasing multiples of 12 starting at 36 or later"));
        }
        if actions.iter().enumerate().any(|(i, action)| actions[..i].contains(action)) {
            return Err(io::Error::other("LOOKAHEAD actions must be distinct"));
        }
        let origin = self.sim.state_hash();
        actions.par_iter().map(|&action| {
            let mut branch = Self::new(Arc::clone(&self.fixture), self.offset, false).map_err(io::Error::other)?;
            branch.sim.set_physics_workers(1);
            branch.sim.set_navigation_workers(1);
            branch.start_detour = self.start_detour;
            branch.detour_in_progress = self.start_detour;
            // Replaying the prefix preserves live support state, including damaged rigs.
            for &previous in &self.actions {
                branch.step_capped(previous, u32::MAX).map_err(io::Error::other)?;
            }
            if branch.sim.state_hash() != origin {
                return Err(io::Error::other("preview prefix diverges from the current state"));
            }
            let mut reward = branch.step_capped(action, checkpoints[0]).map_err(io::Error::other)?;
            checkpoints.iter().map(|&ticks| {
                let end = self.sim.tick.saturating_add(ticks);
                while branch.sim.tick < end && !(branch.terminated || branch.truncated) {
                    reward += branch.step_capped(0, end - branch.sim.tick).map_err(io::Error::other)?;
                }
                let walker = &branch.sim.units[0];
                Ok(Preview {
                    action,
                    elapsed: branch.sim.tick - self.sim.tick,
                    remaining: branch.distance,
                    reward,
                    arrived: walker.status.alive && evaluate_unit_arrival(&walker.motion, self.goal).arrived(),
                    done: branch.terminated || branch.truncated,
                    hash: branch.sim.state_hash(),
                })
            }).collect()
        }).collect()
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
            "{{\"observation\":[{error},{:.6},{:.6},{},{},{},{}],\"reward\":{reward:.8},\"terminated\":{},\"truncated\":{},\"arrived\":{arrived},\"ticks\":{},\"goal\":[{},{}]",
            self.last_progress, self.distance, look[0], look[1], look[2],
            self.previous_action.unwrap_or(0), self.terminated, self.truncated, self.sim.tick - self.started,
            self.goal[0], self.goal[1],
        )?;
        if self.sim.tick == self.started {
            if let Some(seed) = self.course_seed {
                write!(out, ",\"course_seed\":{seed}")?;
            }
            let lost_leg = motion.legs_lost.iter().position(|&lost| lost);
            match lost_leg {
                Some(leg) => write!(out, ",\"lost_leg\":{leg}")?,
                None => write!(out, ",\"lost_leg\":null")?,
            }
        }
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

#[derive(Clone, Copy, Debug, PartialEq)]
struct Preview {
    action: usize,
    elapsed: u32,
    remaining: f64,
    reward: f64,
    arrived: bool,
    done: bool,
    hash: u64,
}

fn write_previews(out: &mut impl Write, branches: impl IntoIterator<Item = Preview>) -> io::Result<()> {
    write!(out, "[")?;
    for (index, branch) in branches.into_iter().enumerate() {
        if index != 0 {
            write!(out, ",")?;
        }
        write!(out, concat!("{{\"action\":{},\"elapsed\":{},\"remaining\":{:.6},\"reward\":{:.8},",
                            "\"arrived\":{},\"done\":{},\"hash\":{}}}"),
               branch.action, branch.elapsed, branch.remaining, branch.reward, branch.arrived, branch.done, branch.hash)?;
    }
    write!(out, "]")
}

fn preview_request(episode: &Episode, mut args: std::str::SplitWhitespace<'_>, out: &mut impl Write, series: bool) -> io::Result<()> {
    let budget = args.next().ok_or_else(|| io::Error::other("LOOKAHEAD requires a tick budget"))?;
    let actions = args.map(str::parse::<usize>).collect::<Result<Vec<_>, _>>()
        .map_err(|_| io::Error::other("LOOKAHEAD actions must be integers"))?;
    let tick_error = |_| io::Error::other("LOOKAHEAD budgets must be integers");
    if series {
        let horizons = budget.split(',').map(str::parse::<u32>).collect::<Result<Vec<_>, _>>().map_err(tick_error)?;
        let profiles = episode.preview_series(&horizons, &actions)?;
        write!(out, "{{\"origin_tick\":{},\"origin_hash\":{},\"checkpoints\":[", episode.sim.tick, episode.sim.state_hash())?;
        for (index, ticks) in horizons.into_iter().enumerate() {
            if index != 0 {
                write!(out, ",")?;
            }
            write!(out, "{{\"ticks\":{ticks},\"branches\":")?;
            write_previews(out, profiles.iter().map(|branch| branch[index]))?;
            write!(out, "}}")?;
        }
        writeln!(out, "]}}")
    } else {
        let branches = episode.preview(budget.parse().map_err(tick_error)?, &actions)?;
        write!(out, "{{\"origin_tick\":{},\"origin_hash\":{},\"branches\":", episode.sim.tick, episode.sim.state_hash())?;
        write_previews(out, branches)?;
        writeln!(out, "}}")
    }
}

type FixtureKey = (String, String, Option<usize>, bool, Option<u64>, bool);

pub(super) fn serve() -> io::Result<()> {
    let mut fixtures = std::collections::BTreeMap::<FixtureKey, Arc<SurfaceWatch>>::new();
    let mut episode: Option<Episode> = None;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let mut args = line.trim().split_whitespace();
        let result = match args.next() {
            Some("HELLO") if args.next().is_none() => {
                writeln!(out, concat!(
                    "{{\"version\":3,\"live_commands\":true,\"lookahead\":true,\"lookahead_series\":true,\"truncate\":true,\"reflected_courses\":true,\"resolved_lost_leg\":true,\"terrain_profile\":true,\"missing_leg_without_debris\":true,\"start_wide\":true,\"actions\":{},\"ticks_per_action\":{},\"ticks_per_detour\":{},",
                    "\"start_route_pair\":true,\"debris_routes\":true,\"action_names\":[\"route\",\"forward_left\",\"forward_right\",\"reverse\",",
                    "\"turn_left\",\"turn_right\",\"detour_left\",\"detour_right\"],",
                    "\"observation_fields\":[\"heading_error\",\"progress\",\"distance\",\"floor_left\",",
                    "\"floor_forward\",\"floor_right\",\"previous_action\"],\"seeded_surfaces\":{:?}}}"
                ), ACTIONS, TICKS_PER_ACTION, TICKS_PER_DETOUR, EngineSurface::SEEDED_SURFACES.map(EngineSurface::slug))
            }
            Some("RESET") => reset(&mut fixtures, &mut episode, args, &mut out),
            Some("RESET_VARIANT") => (|| {
                let seed = args.next().and_then(|value| value.parse::<u64>().ok())
                    .ok_or_else(|| io::Error::other("RESET_VARIANT requires an unsigned 64-bit seed before the RESET arguments"))?;
                reset_with_seed(&mut fixtures, &mut episode, args, &mut out, Some(seed))
            })(),
            Some("STEP") => (|| {
                let action = args.next().and_then(|value| value.parse::<usize>().ok())
                    .filter(|_| args.next().is_none()).ok_or_else(|| io::Error::other("STEP requires an action"))?;
                let episode = episode.as_mut().ok_or_else(|| io::Error::other("reset before stepping"))?;
                let reward = episode.step(action).map_err(io::Error::other)?;
                episode.reply(&mut out, reward)
            })(),
            Some("START_WIDE") if args.next().is_none() => (|| {
                let episode = episode.as_mut().ok_or_else(|| io::Error::other("reset before selecting a wide start"))?;
                episode.enable_wide_start().map_err(io::Error::other)?;
                writeln!(out, "{{\"wide_start\":true}}")
            })(),
            Some("START_BACK_SHORT") if args.next().is_none() => (|| {
                let episode = episode.as_mut().ok_or_else(|| io::Error::other("reset before selecting a short retreat"))?;
                episode.enable_back_short().map_err(io::Error::other)?;
                writeln!(out, "{{\"back_short\":true}}")
            })(),
            Some(request @ ("START_ROUTE_CONTEXT" | "START_DEBRIS_CONTEXT" | "COMPARE_START_ROUTES" | "COMPARE_DEBRIS_ROUTES"))
                if args.next().is_none() => {
                episode.as_ref().ok_or_else(|| io::Error::other("reset before comparing start routes"))
                    .and_then(|episode| if request.ends_with("CONTEXT") {
                        episode.start_route_context(&mut out, request == "START_DEBRIS_CONTEXT")
                    } else {
                        episode.compare_start_routes(&mut out, request == "COMPARE_DEBRIS_ROUTES")
                    })
            }
            Some("TRUNCATE") if args.next().is_none() => (|| {
                let episode = episode.as_mut().ok_or_else(|| io::Error::other("reset before truncating"))?;
                episode.truncate();
                episode.reply(&mut out, 0.0)
            })(),
            Some(request @ ("LOOKAHEAD" | "LOOKAHEAD_SERIES")) => episode.as_ref()
                .ok_or_else(|| io::Error::other("reset before previewing"))
                .and_then(|episode| preview_request(episode, args, &mut out, request == "LOOKAHEAD_SERIES")),
            Some("TERRAIN") if args.next().is_none() => episode.as_ref()
                .ok_or_else(|| io::Error::other("reset before reading the terrain"))
                .and_then(|episode| episode.terrain_profile(&mut out)),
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
    fixtures: &mut std::collections::BTreeMap<FixtureKey, Arc<SurfaceWatch>>,
    episode: &mut Option<Episode>,
    args: std::str::SplitWhitespace<'_>,
    out: &mut impl Write,
) -> io::Result<()> {
    reset_with_seed(fixtures, episode, args, out, None)
}

fn reset_with_seed(
    fixtures: &mut std::collections::BTreeMap<FixtureKey, Arc<SurfaceWatch>>,
    episode: &mut Option<Episode>,
    args: std::str::SplitWhitespace<'_>,
    out: &mut impl Write,
    variant: Option<u64>,
) -> io::Result<()> {
    let err = |message| io::Error::other(message);
    let fields = args.collect::<Vec<_>>();
    let (fields, reflected) = match fields.as_slice() {
        [plain @ .., "mirror"] => (plain, true),
        plain => (plain, false),
    };
    let (fields, without_debris) = match fields {
        [plain @ .., "no-debris"] => (plain, true),
        plain => (plain, false),
    };
    let &[surface, walker, leg, offset, record] = fields else {
        return Err(err("RESET requires terrain, walker, lost leg or -, offset, recording 0 or 1, and optional no-debris and mirror"));
    };
    let surface = EngineSurface::from_token(surface).ok_or_else(|| err("unknown terrain"))?;
    let walker = parse_walker_token(walker).ok_or_else(|| err("unknown walker"))?;
    let leg = if leg == "-" { None } else {
        Some(leg.parse::<usize>().map_err(|_| err("invalid lost leg"))?)
    };
    if without_debris && leg.is_none() {
        return Err(err("no-debris requires a lost leg"));
    }
    let offset = offset.parse::<i32>().map_err(|_| err("invalid offset"))?;
    let offset = if reflected { offset.checked_neg().ok_or_else(|| err("invalid reflected offset"))? } else { offset };
    let record = match record { "0" => false, "1" => true, _ => return Err(err("recording must be 0 or 1")) };
    let key = (surface.slug().to_owned(), sim_core::blast::walking_arenas::walker_slug(walker).to_owned(),
        leg, reflected, variant, without_debris);
    if !fixtures.contains_key(&key) {
        let (mut sim, goal) = if let Some(seed) = variant {
            sim_core::blast::walking_arenas::setup_seeded_surface_case_unissued(surface, walker, seed, reflected)
                .ok_or_else(|| err("this terrain has no seeded obstacle variants"))?
        } else if reflected {
            sim_core::blast::walking_arenas::setup_reflected_surface_case_unissued(surface, walker)
                .ok_or_else(|| err("this terrain seeds dynamic effects and has no reflected fixture"))?
        } else {
            setup_surface_case_unissued(surface, walker)
        };
        if let Some(leg) = leg {
            let leg = if reflected {
                reflected_leg(&sim, leg).ok_or_else(|| err("walker has no reflected partner for that leg"))?
            } else {
                leg
            };
            let removed = if without_debris {
                sim_core::blast::walking_arenas::remove_fixture_leg_without_debris(&mut sim, 0, leg)
            } else {
                remove_fixture_leg(&mut sim, 0, leg)
            };
            if !removed {
                return Err(err("walker has no such removable leg"));
            }
        }
        materialize_arena_for_snapshot(&mut sim, surface);
        if fixtures.len() == 8 {
            fixtures.pop_first();
        }
        let ticks = if surface == EngineSurface::RockyBoulders && leg.is_some() {
            surface.default_ticks().max(480)
        } else {
            surface.default_ticks()
        };
        fixtures.insert(key.clone(), Arc::new(SurfaceWatch {
            snapshot: sim.snapshot(), config: sim.config, goal, ticks,
        }));
    }
    let mut next = Episode::new(Arc::clone(&fixtures[&key]), offset, record).map_err(io::Error::other)?;
    next.course_seed = variant;
    next.back_short_allowed = variant.is_some() && surface == EngineSurface::RockyBoulders
        && key.1 == "spider" && !without_debris
        && (leg == Some(6) || leg.is_some_and(|leg| reflected_leg(&next.sim, 6) == Some(leg)));
    next.reply(out, 0.0)?;
    *episode = Some(next);
    Ok(())
}

fn reflected_leg(sim: &BlastRange, leg: usize) -> Option<usize> {
    let rigs = sim.units.first()?.motion.rigs();
    let hip = rigs.get(leg)?.hip;
    rigs.iter().position(|rig| rig.hip.x == hip.x && rig.hip.y == hip.y && rig.hip.z == Fx::ZERO.sub(hip.z))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::range_replay::decode_live_commands;

    #[test]
    fn wide_start_returns_to_the_goal_with_an_exact_replay() {
        let mut fixtures = std::collections::BTreeMap::new();
        let mut episode = None;
        reset_with_seed(&mut fixtures, &mut episode,
            "split-stair spider 5 -58 1".split_whitespace(), &mut Vec::new(), Some(9519039671)).unwrap();
        let mut episode = episode.unwrap();
        episode.sim.set_physics_workers(1);
        episode.sim.set_navigation_workers(1);
        let start = episode.started;
        let origin = episode.sim.state_hash();
        let mut context = Vec::new();
        episode.start_route_context(&mut context, false).unwrap();
        assert_eq!(context, b"{\"forward\":416,\"lateral\":58}\n");
        let mut comparison = Vec::new();
        episode.compare_start_routes(&mut comparison, false).unwrap();
        assert_eq!(episode.sim.state_hash(), origin);
        assert_eq!(episode.sim.tick, start);
        episode.enable_wide_start().unwrap();
        assert!(episode.enable_wide_start().is_err());
        episode.step(0).unwrap();
        assert_eq!(episode.sim.tick, start + TICKS_PER_ACTION);
        let forecast = episode.preview(MAX_LOOKAHEAD_TICKS, &[0]).unwrap()[0];
        while !episode.terminated && !episode.truncated {
            episode.step(0).unwrap();
        }
        let tape = episode.tape.as_ref().unwrap();
        assert!(forecast.arrived && episode.terminated);
        assert_eq!(tape.end_hash, forecast.hash);
        assert!(std::str::from_utf8(&comparison).unwrap().contains(&format!("\"hash\":{}", tape.end_hash)));
        assert_eq!(tape.end - start, 369);
        assert_eq!(tape.records.len(), 2);
        let Command::Order { destination, .. } = tape.records[1].command else { panic!("expected the final move") };
        assert_eq!(destination, Some(episode.goal));
        verify_tape(tape).unwrap();
    }

    #[test]
    fn debris_route_matches_the_measured_retreat_and_recording() {
        let mut fixtures = std::collections::BTreeMap::new();
        let mut episode = None;
        let mut load = |args: &str| {
            reset_with_seed(&mut fixtures, &mut episode, args.split_whitespace(),
                &mut Vec::new(), Some(9530245300)).unwrap();
            episode.take().unwrap()
        };
        let mut detached = load("boulders spider 6 -72 1");
        let mut context = Vec::new();
        detached.start_route_context(&mut context, true).unwrap();
        assert!(std::str::from_utf8(&context).unwrap().contains("\"back_short_side\":-1"));
        let mut mirrored = Vec::new();
        load("boulders spider 6 -72 0 mirror").start_route_context(&mut mirrored, true).unwrap();
        assert!(std::str::from_utf8(&mirrored).unwrap().contains("\"back_short_side\":1"));
        assert!(load("boulders spider 6 -72 0 no-debris").enable_back_short().is_err());
        assert!(load("boulders spider 5 -72 0").enable_back_short().is_err());
        assert!(load("split-stair spider 6 -72 0").enable_back_short().is_err());

        detached.sim.set_physics_workers(1);
        detached.sim.set_navigation_workers(1);
        let start = detached.started;
        let mut branches = Vec::new();
        let before = detached.sim.state_hash();
        detached.compare_start_routes(&mut branches, true).unwrap();
        assert_eq!(detached.sim.state_hash(), before);
        let branches = std::str::from_utf8(&branches).unwrap();
        detached.enable_back_short().unwrap();
        assert!(detached.enable_wide_start().is_err());
        while !detached.terminated && !detached.truncated {
            detached.step(0).unwrap();
        }
        assert!(detached.terminated);
        let tape = detached.tape.as_ref().unwrap();
        let elapsed = tape.end - start;
        assert!(elapsed < 480, "debris back_short retreat took too long: {elapsed}");
        assert!(
            branches.contains(&format!("\"action\":2,\"elapsed\":{elapsed}")),
            "branches did not report action 2 elapsed {elapsed}: {branches}"
        );
        assert!(
            branches.contains(&format!("\"hash\":{}", tape.end_hash)),
            "branches did not report action 2 hash {}: {branches}",
            tape.end_hash
        );
        assert_eq!(tape.records.len(), 2);
        verify_tape(tape).unwrap();
    }

    #[test]
    fn prepared_leg_loss_is_distinct_from_detaching_on_the_course() {
        let mut fixtures = std::collections::BTreeMap::new();
        let mut episode = None;
        let mut load = |args: &str| {
            reset_with_seed(&mut fixtures, &mut episode, args.split_whitespace(),
                &mut Vec::new(), Some(8425077600)).unwrap();
            episode.take().unwrap()
        };
        let mut detached = load("forest-hills spider 5 -58 1 mirror");
        let mut prepared = load("forest-hills spider 5 -58 1 no-debris mirror");
        let prepared_again = load("forest-hills spider 5 -58 1 no-debris mirror");
        assert_eq!(fixtures.len(), 2);
        assert_eq!(detached.goal, prepared.goal);
        assert_eq!(detached.sim.units[0].motion.pos, prepared.sim.units[0].motion.pos);
        assert_eq!(detached.sim.units[0].motion.legs_lost, prepared.sim.units[0].motion.legs_lost);
        assert_eq!(prepared.sim.state_hash(), prepared_again.sim.state_hash());
        assert!(!detached.sim.units[0].segment_shed_pending().is_empty());
        assert!(prepared.sim.units[0].segment_shed_pending().is_empty());
        for _ in 0..3 {
            detached.step(0).unwrap();
            prepared.step(0).unwrap();
        }
        let has_chunks = |episode: &Episode| {
            let mut chunks = false;
            episode.sim.matter.debris.for_each_chunk_fragment(|_, _| chunks = true);
            chunks
        };
        assert!(has_chunks(&detached));
        assert!(!has_chunks(&prepared));
        prepared.truncate();
        let tape = prepared.tape.as_ref().unwrap();
        assert_eq!(tape.end_hash, prepared.sim.state_hash());
        verify_tape(tape).unwrap();
    }

    #[test]
    fn reflected_reset_pairs_the_terrain_goal_and_lost_leg() {
        let mut fixtures = std::collections::BTreeMap::new();
        let mut episode = None;
        reset(&mut fixtures, &mut episode, "boulders spider 7 96 0".split_whitespace(), &mut Vec::new()).unwrap();
        let original = episode.take().unwrap();
        let mut reply = Vec::new();
        reset(&mut fixtures, &mut episode, "boulders spider 7 96 0 mirror".split_whitespace(), &mut reply).unwrap();
        let reflected = episode.take().unwrap();
        assert_eq!(fixtures.len(), 2);
        let reflected_z = original.sim.world.nz - 1;
        assert_eq!(original.goal[0], reflected.goal[0]);
        assert_eq!(original.goal[1] + reflected.goal[1], reflected_z as i32);
        let original_motion = &original.sim.units[0].motion;
        let reflected_motion = &reflected.sim.units[0].motion;
        assert!(original_motion.legs_lost[7]);
        let reflected_leg = reflected_leg(&original.sim, 7).unwrap();
        assert_ne!(reflected_leg, 7);
        assert!(reflected_motion.legs_lost[reflected_leg]);
        assert!(std::str::from_utf8(&reply).unwrap().contains(&format!("\"lost_leg\":{reflected_leg}")));
        for x in [220, 352, 440] {
            for z in [260, 302, 352, 408, 532] {
                for y in [12, 21, 33] {
                    assert_eq!(original.sim.world.material(x, y, z),
                        reflected.sim.world.material(x, y, reflected_z - z));
                }
            }
        }
        assert!(reset(&mut fixtures, &mut episode, "rubble spider 7 96 0 mirror".split_whitespace(), &mut Vec::new()).is_err());
    }

    #[test]
    fn a_seed_changes_the_terrain_and_its_mirror_reuses_the_same_columns() {
        let mut fixtures = std::collections::BTreeMap::new();
        let mut episode = None;
        let mut read = |args: &str, seed| {
            let mut reply = Vec::new();
            reset_with_seed(&mut fixtures, &mut episode, args.split_whitespace(), &mut reply, Some(seed)).unwrap();
            assert!(std::str::from_utf8(&reply).unwrap().contains(&format!("\"course_seed\":{seed}")));
            episode.take().unwrap()
        };
        let first = read("stairs spider 7 28 0", 11);
        let again = read("stairs spider 7 28 0", 11);
        let other = read("stairs spider 7 28 0", 13);
        let reflected = read("stairs spider 7 28 0 mirror", 11);
        assert_eq!(fixtures.len(), 3);
        assert_eq!(first.sim.state_hash(), again.sim.state_hash());
        assert_eq!(first.goal, other.goal);
        let reflection_end = first.sim.world.nz - 1;
        assert_eq!(first.goal[1] + reflected.goal[1], reflection_end as i32);
        let mut real_change = false;
        for x in (350..560).step_by(7) {
            for z in (330..470).step_by(7) {
                for y in [28, 36, 44] {
                    let a = first.sim.world.material(x, y, z);
                    real_change |= a != other.sim.world.material(x, y, z);
                    assert_eq!(a, reflected.sim.world.material(x, y, reflection_end - z));
                }
            }
        }
        assert!(real_change);
    }

    #[test]
    fn terrain_profile_is_read_only_and_reflects_the_damaged_side() {
        let mut fixtures = std::collections::BTreeMap::new();
        let mut episode = None;
        let mut hips = Vec::new();
        for request in ["boulders spider 7 96 0", "boulders spider 7 96 0 mirror"] {
            reset(&mut fixtures, &mut episode, request.split_whitespace(), &mut Vec::new()).unwrap();
            let episode = episode.take().unwrap();
            let before = episode.sim.state_hash();
            let mut profile = Vec::new();
            episode.terrain_profile(&mut profile).unwrap();
            assert_eq!(episode.sim.state_hash(), before);
            let motion = &episode.sim.units[0].motion;
            let leg = motion.legs_lost.iter().position(|&lost| lost).unwrap();
            let hip = motion.rigs()[leg].hip;
            let reply = std::str::from_utf8(&profile).unwrap();
            assert!(reply.starts_with("{\"ground\":[["));
            assert!(reply.ends_with(&format!("\"missing_hip\":[{},{}]}}\n", hip.x.to_int_trunc(), hip.z.to_int_trunc())));
            hips.push(hip);
        }
        assert_eq!(hips[0].x, hips[1].x);
        assert_eq!(hips[0].z, Fx::ZERO.sub(hips[1].z));
    }

    #[test]
    fn lookahead_matches_the_real_next_steps_without_editing_the_live_episode() {
        let fixture = Arc::new(SurfaceWatch::with_walker(
            EngineSurface::ConcreteSteelStairs, RangeUnitKind::Spider, Some(5),
        ));
        let mut episode = Episode::new(fixture, -58, true).unwrap();
        for _ in 0..5 {
            episode.step(0).unwrap();
        }
        let before = episode.sim.state_hash();
        let original_tick = episode.sim.tick;
        let commands = episode.sim.captured_commands().unwrap().to_vec();
        assert!(episode.preview(0, &[0]).is_err());
        assert!(episode.preview(48, &[0, 0]).is_err());
        let branches = episode.preview(48, &[0, FIRST_DETOUR]).unwrap();
        assert_eq!(branches.len(), 2);
        assert_eq!(episode.sim.state_hash(), before);
        assert_eq!(episode.sim.captured_commands().unwrap(), commands);
        let branch = &branches[1];
        let reward = episode.step(FIRST_DETOUR).unwrap() + episode.step(0).unwrap();
        assert_eq!(branch.elapsed, episode.sim.tick - original_tick);
        assert_eq!(branch.hash, episode.sim.state_hash());
        assert_eq!(branch.remaining, episode.distance);
        assert_eq!(branch.reward, reward);
    }

    #[test]
    fn preview_series_matches_separate_previews_after_a_replayed_prefix() {
        let fixture = Arc::new(SurfaceWatch::with_walker(
            EngineSurface::ConcreteSteelStairs, RangeUnitKind::Spider, Some(5),
        ));
        let mut episode = Episode::new(fixture, -58, true).unwrap();
        episode.step(FIRST_DETOUR).unwrap();
        episode.step(0).unwrap();
        let before = episode.sim.state_hash();
        let commands = episode.sim.captured_commands().unwrap().to_vec();
        let actions = [0, FIRST_DETOUR, FIRST_DETOUR + 1];
        let checkpoints = [36, 96, 720];
        let series = episode.preview_series(&checkpoints, &actions).unwrap();
        for (index, ticks) in checkpoints.into_iter().enumerate() {
            let separate = episode.preview(ticks, &actions).unwrap();
            assert_eq!(series.iter().map(|branch| branch[index]).collect::<Vec<_>>(), separate);
        }
        assert_eq!(episode.sim.state_hash(), before);
        assert_eq!(episode.sim.captured_commands().unwrap(), commands);
        assert!(episode.preview_series(&[12, 96], &actions).is_err());
        assert!(episode.preview_series(&[36, 95], &actions).is_err());
        assert!(episode.preview_series(&[96, 36], &actions).is_err());
        assert!(episode.preview_series(&[36, 36], &actions).is_err());
    }

    #[test]
    fn experimental_recovery_actions_replay_to_the_terminal_state() {
        let mut fixture = SurfaceWatch::new(EngineSurface::RockyBoulders);
        fixture.ticks = 30;
        let mut episode = Episode::new(Arc::new(fixture), 36, true).unwrap();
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

    #[test]
    fn interruption_seals_the_exact_command_prefix() {
        let fixture = Arc::new(SurfaceWatch::new(EngineSurface::RockyBoulders));
        for actions in [&[][..], &[0, FIRST_DETOUR][..]] {
            let mut episode = Episode::new(Arc::clone(&fixture), 36, true).unwrap();
            for &action in actions {
                episode.step(action).unwrap();
            }
            let tick = episode.sim.tick;
            let hash = episode.sim.state_hash();
            let commands = episode.sim.captured_commands().unwrap().to_vec();
            episode.truncate();
            episode.truncate();
            assert!(episode.truncated && !episode.terminated);
            assert!(episode.step(0).is_err());
            let tape = episode.tape.as_ref().unwrap();
            assert_eq!(tape.end, tick);
            assert_eq!(tape.end_hash, hash);
            assert_eq!(tape.records, commands);
            verify_tape(tape).unwrap();
        }
    }
}
