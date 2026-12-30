use super::*;
use std::cmp::Reverse;

#[path = "joint_contact_context.rs"]
mod context;
#[path = "joint_contact_forecast.rs"]
mod forecast;
#[path = "joint_contact_followup.rs"]
mod followup;
#[path = "joint_contact_watch.rs"]
mod watch;
#[path = "meta_contact_trials.rs"]
mod meta_contact_trials;
pub(super) use meta_contact_trials::write_meta_contact_trials;

const PAIRS_PER_STATE: usize = 4;
const FEATURE_COUNT: usize = 4 + CONTACT_LINEAR_FEATURES + TGT_IN + 6;
const CONTACT_ACTION_KINDS: usize = 3;
const STANDARD_CONTACT_LIMIT: usize = 2;
const CONTEXT_FEATURE_COUNT: usize = FEATURE_COUNT + context::COUNT;
const INTERACTION_FEATURE_COUNT: usize = CONTEXT_FEATURE_COUNT + context::INTERACTION_COUNT;
const PAIR_GEOMETRY_FEATURE_COUNT: usize = 12;
const SCORE_THRESHOLD: i64 = CONTACT_FEATURE_SCALE * 1000;

#[derive(Clone, Copy)]
struct Replacement {
    actor: usize,
    previous: usize,
    order: AiOrder,
}

impl Replacement {
    fn accepted(self, world: &BlastRange) -> bool {
        let current = world.battle.actors[self.actor].order;
        match self.order {
            AiOrder::Attack(target) => current == Order::Attack(target),
            AiOrder::Move(point) => {
                current == Order::Move && world.units[self.actor].motion.destination == Some(point)
            }
            _ => unreachable!("joint trials only replace attacks with attacks or moves"),
        }
    }
}

impl From<&ContactWaypoint> for Replacement {
    fn from(option: &ContactWaypoint) -> Self {
        Self {
            actor: option.actor,
            previous: option.target,
            order: AiOrder::Move(option.point),
        }
    }
}

struct Retarget {
    action: Replacement,
    destination: usize,
    cost_delta: i64,
    input_delta: [i16; TGT_IN],
    assigned: i32,
}

struct RecordedDecision {
    before: Option<Vec<u8>>,
    frame: AiFrame,
    moves: Vec<ContactWaypoint>,
    evasive_start: Option<usize>,
    targets: Vec<Retarget>,
    own_armed: usize,
    other_armed: usize,
    end: u32,
    allied: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecisionMode {
    Joint,
    Contact,
    ExpandedContact,
    PairedMoveLabels,
    TargetMoveLabels(usize),
}

impl DecisionMode {
    fn expanded(self) -> bool {
        matches!(self, Self::ExpandedContact | Self::PairedMoveLabels | Self::TargetMoveLabels(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Plan {
    Retarget(usize),
    Move(usize),
    Together(usize, usize),
    MovePair(usize, usize),
}

impl Plan {
    fn indices(self) -> (Option<usize>, Option<usize>) {
        match self {
            Self::Retarget(index) => (Some(index), None),
            Self::Move(index) => (None, Some(index)),
            Self::Together(target, route) => (Some(target), Some(route)),
            Self::MovePair(..) => (None, None),
        }
    }

    fn count_index(self) -> usize {
        match self {
            Self::Retarget(_) => 0,
            Self::Move(_) => 1,
            Self::Together(_, _) => 2,
            Self::MovePair(..) => 4,
        }
    }
}

impl RecordedDecision {
    fn record(
        mut range: BlastRange,
        model: &Tuning,
        tick: u32,
        end: u32,
        allied: bool,
        mode: DecisionMode,
    ) -> (Option<Self>, BlastRange) {
        assert!(tick >= range.tick && tick < end);
        while range.tick < tick && both_sides_armed(&range) {
            range.step();
        }
        if !both_sides_armed(&range) {
            return (None, range);
        }
        let observation = range
            .enemy_ai_observation()
            .expect("joint decision observation");
        assert_eq!(
            observation.decision_tick, tick,
            "joint actions require an AI deadline"
        );
        let orders = decide_tactical_ml(
            &range,
            range.enemy_ai_tuning(),
            range.enemy_ai_radii(),
            &observation,
            allied,
            model,
        );
        let adaptive = mode != DecisionMode::Joint;
        let mut moves = contact_waypoints(&range, &observation, &orders);
        if adaptive {
            moves.extend(contact_waypoints_on_axis(&range, &observation, &orders, true));
        } else if moves.is_empty() {
            return (None, range);
        }
        let mut evasive = if mode.expanded() {
            contact_waypoints_with_pattern(&range, &observation, &orders, WaypointPattern::Evade)
        } else {
            Vec::new()
        };
        let count = |side| {
            observation
                .units
                .iter()
                .filter(|unit| unit.alive && unit.armed && unit.allied == side)
                .count()
        };
        let (own_armed, other_armed) = (count(allied), count(!allied));
        let before = (!adaptive).then(|| range.snapshot());
        range.enable_battle_ai_trace();
        let mut runtime = CommandRuntime::new(range, 1, CONTACT_LIMITS).expect("record joint step");
        let frame = runtime
            .step_record_ai()
            .expect("record joint AI")
            .expect("joint deadline");
        let world = runtime.world();
        let trace = world.battle_ai_trace().expect("joint decision trace");
        let trace = if allied { &trace.allied } else { &trace.enemy };
        let mut targets = Vec::new();
        let armed = |target: usize| {
            if adaptive { observation.units[target].armed } else { world.units[target].status.weapon }
        };
        for actor in &trace.actors {
            for (chosen, alternative) in target_alternatives(actor, armed) {
                let action = Replacement {
                    actor: actor.actor,
                    previous: chosen.target,
                    order: AiOrder::Attack(alternative.target),
                };
                let before_inputs = chosen.model.expect("chosen target trace").inputs;
                let after_inputs = alternative.model.expect("alternate target trace").inputs;
                let assigned = |target| {
                    trace
                        .actors
                        .iter()
                        .filter(|other| {
                            other.actor != actor.actor
                                && other.accepted_order() == Some(AiOrder::Attack(target))
                        })
                        .count() as i32
                };
                targets.push(Retarget {
                    action,
                    destination: alternative.target,
                    cost_delta: alternative.cost - chosen.cost,
                    input_delta: std::array::from_fn(|i| {
                        i16::from(after_inputs[i]) - i16::from(before_inputs[i])
                    }),
                    assigned: assigned(alternative.target) - assigned(chosen.target),
                });
            }
        }
        let attack_accepted = |option: &ContactWaypoint| {
            trace.actors.iter().any(|actor| {
                actor.actor == option.actor
                    && actor.accepted_order() == Some(AiOrder::Attack(option.target))
            })
        };
        moves.retain(attack_accepted);
        moves.sort_by_key(|option| {
            (
                option.incoming_after,
                Reverse(option.incoming),
                option.auto_switch,
                option.actor,
                Reverse(option.step),
            )
        });
        let evasive_start = if adaptive {
            let mut distinct = BTreeSet::new();
            moves.retain(|option| distinct.insert((option.actor, option.point)));
            if mode.expanded() {
                let start = moves.len();
                evasive.retain(attack_accepted);
                evasive.sort_by_key(|option| (option.incoming_after, Reverse(option.incoming),
                    option.auto_switch, option.step.unsigned_abs(), option.actor, option.point));
                moves.extend(evasive.into_iter().filter(|option| distinct.insert((option.actor, option.point))));
                Some(start)
            } else {
                None
            }
        } else {
            None
        };
        targets.sort_by_key(|option| (option.cost_delta, option.action.actor, option.destination));
        let mut distinct = BTreeSet::new();
        targets.retain(|option| distinct.insert((option.action.actor, option.destination)));
        let state = Self {
            before,
            frame,
            moves,
            evasive_start,
            targets,
            own_armed,
            other_armed,
            end,
            allied,
        };
        let mut original = into_trial_world(runtime);
        original.disable_battle_ai_trace();
        (Some(state), original)
    }

    fn replay(&self, replacements: &[Replacement]) -> Option<MatchOutcome> {
        let world = self.apply(replacements)?;
        Some(finish_trial(world, self.end, self.allied))
    }

    fn apply(&self, replacements: &[Replacement]) -> Option<BlastRange> {
        let mut frame = self.frame.clone();
        if !replacements
            .iter()
            .all(|edit| frame.substitute_attack(self.allied, edit.actor, edit.previous, edit.order))
        {
            return None;
        }
        let before = self.before.as_deref().expect("joint trials record a replay snapshot");
        let runtime = replay_recorded_step(before, frame);
        replacements
            .iter()
            .all(|edit| edit.accepted(runtime.world()))
            .then(|| into_trial_world(runtime))
    }

    fn options(&self, plan: Plan) -> (Option<&Retarget>, Option<&ContactWaypoint>) {
        let (target, route) = plan.indices();
        (
            target.map(|index| &self.targets[index]),
            route.map(|index| &self.moves[index]),
        )
    }

    fn apply_plan(&self, plan: Plan) -> Option<BlastRange> {
        let (target, route) = self.options(plan);
        match (target, route) {
            (Some(target), Some(route)) => self.apply(&[target.action, Replacement::from(route)]),
            (Some(target), None) => self.apply(&[target.action]),
            (None, Some(route)) => self.apply(&[Replacement::from(route)]),
            (None, None) => unreachable!("joint plans always change an order"),
        }
    }

    fn plan_key(&self, plan: Plan) -> (usize, usize, usize, usize, i32) {
        let (target, route) = self.options(plan);
        (
            plan.count_index(),
            target.map_or(0, |target| target.action.actor),
            target.map_or(0, |target| target.destination),
            route.map_or(0, |route| route.actor),
            route.map_or(0, |route| route.step),
        )
    }

    fn features(&self, plan: Plan, tick: u32) -> [i64; FEATURE_COUNT] {
        if matches!(plan, Plan::MovePair(..)) {
            // A pair's inputs come from its two referenced move rows.
            return [0; FEATURE_COUNT];
        }
        let (target, route) = self.options(plan);
        let scale = CONTACT_FEATURE_SCALE;
        let context = [
            scale,
            self.own_armed.min(4) as i64 * (scale / 4),
            self.other_armed.min(4) as i64 * (scale / 4),
            i64::from(tick.min(200)) * (scale / 200),
        ];
        let motion = route.map_or([0; CONTACT_LINEAR_FEATURES], |route| route.features(tick));
        let aim = target.map_or([0; TGT_IN], |target| {
            target.input_delta.map(|v| i64::from(v) * scale / 254)
        });
        let (focus, coverage) = target.zip(route).map_or((0, 0), |(target, route)| {
            let focus = i64::from(target.destination == route.target)
                - i64::from(target.action.previous == route.target);
            (focus * scale, motion[4] - motion[5])
        });
        let tail = [
            target.map_or(0, |target| {
                target.cost_delta.clamp(-4000, 4000) * (scale / 4000)
            }),
            target.map_or(0, |target| {
                i64::from(target.assigned.clamp(-4, 4)) * (scale / 4)
            }),
            i64::from(target.is_some()) * scale,
            i64::from(target.is_some() && route.is_some()) * scale,
            focus,
            coverage,
        ];
        let mut features = [0; FEATURE_COUNT];
        for (output, input) in features
            .iter_mut()
            .zip(context.into_iter().chain(motion).chain(aim).chain(tail))
        {
            *output = input;
        }
        features
    }

    fn pairs(&self) -> Vec<(usize, usize)> {
        let mut pairs = Vec::new();
        for (target_index, target) in self.targets.iter().enumerate() {
            for (move_index, route) in self.moves.iter().enumerate() {
                if target.action.actor != route.actor {
                    pairs.push((target_index, move_index));
                }
            }
        }
        pairs.sort_by_key(|&(target, route)| (target + route, target, route));
        pairs
    }

    fn standard_contact_options(&self) -> Vec<Plan> {
        let targets = self.targets.len().min(STANDARD_CONTACT_LIMIT);
        let moves = self.evasive_start.unwrap_or(self.moves.len()).min(STANDARD_CONTACT_LIMIT);
        let mut choices: Vec<_> = (0..targets).map(Plan::Retarget)
            .chain((0..moves).map(Plan::Move)).collect();
        if let Some((target, route)) = self.pairs().into_iter()
            .find(|&(target, route)| target < targets && route < moves)
        {
            choices.push(Plan::Together(target, route));
        }
        choices
    }

    fn contact_options(&self) -> Vec<Plan> {
        let mut choices = self.standard_contact_options();
        let Some(evasive_start) = self.evasive_start else { return choices; };
        let base_routes = evasive_start.min(STANDARD_CONTACT_LIMIT);
        let mut target_indices: Vec<_> = (0..self.targets.len().min(STANDARD_CONTACT_LIMIT)).collect();
        let mut target_actors: BTreeSet<_> = target_indices.iter()
            .map(|&index| self.targets[index].action.actor).collect();
        for _ in 0..2 {
            let Some(index) = (STANDARD_CONTACT_LIMIT..self.targets.len()).filter(|index| !target_indices.contains(index))
                .min_by_key(|&index| (target_actors.contains(&self.targets[index].action.actor), index)) else { break; };
            target_actors.insert(self.targets[index].action.actor);
            target_indices.push(index);
            choices.push(Plan::Retarget(index));
        }

        let mut route_indices: Vec<_> = (0..base_routes).collect();
        let mut route_actors: BTreeSet<_> = route_indices.iter().map(|&index| self.moves[index].actor).collect();
        for range in [base_routes..evasive_start, evasive_start..self.moves.len(), evasive_start..self.moves.len()] {
            if let Some(index) = range.filter(|index| !route_indices.contains(index))
                .min_by_key(|&index| (route_actors.contains(&self.moves[index].actor), index))
            {
                route_actors.insert(self.moves[index].actor);
                route_indices.push(index);
                choices.push(Plan::Move(index));
            }
        }
        let expanded_pair = route_indices[base_routes..].iter().chain(&route_indices[..base_routes]).find_map(|&route| {
            target_indices.iter().find(|&&target| {
                (target >= STANDARD_CONTACT_LIMIT || route >= base_routes)
                    && self.targets[target].action.actor != self.moves[route].actor
            }).map(|&target| Plan::Together(target, route))
        });
        choices.extend(expanded_pair);
        choices
    }

    fn label_options(&self, mode: DecisionMode) -> Vec<Plan> {
        let mut choices = self.contact_options();
        let DecisionMode::TargetMoveLabels(extra) = mode else { return choices; };
        let targets: BTreeSet<_> = choices.iter().filter_map(|&plan| match plan {
            Plan::Retarget(index) => Some(index),
            _ => None,
        }).collect();
        let routes: BTreeSet<_> = choices.iter().filter_map(|&plan| match plan {
            Plan::Move(index) => Some(index),
            _ => None,
        }).collect();
        let additions: Vec<_> = self.pairs().into_iter()
            .filter(|(target, route)| targets.contains(target) && routes.contains(route))
            .map(|(target, route)| Plan::Together(target, route))
            .filter(|plan| !choices.contains(plan))
            .take(extra).collect();
        choices.extend(additions);
        choices
    }

    fn paired_moves(&self, moves: &[usize]) -> Vec<Plan> {
        let mut pairs = Vec::new();
        for (position, &first) in moves.iter().enumerate() {
            let left = &self.moves[first];
            for &second in &moves[position + 1..] {
                let right = &self.moves[second];
                if left.actor != right.actor && left.point != right.point {
                    pairs.push(Plan::MovePair(first.min(second), first.max(second)));
                }
            }
        }
        pairs
    }
}

fn benchmark_match(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    weights: &[i32],
    ticks: &[u32],
    allied: bool,
    singles_only: bool,
) -> (MatchOutcome, Option<(u32, Plan)>) {
    if weights.iter().all(|&weight| weight == 0) {
        return (
            eval_match(arena, Arc::clone(model), Arc::clone(rules), allied),
            None,
        );
    }
    let mut world = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let end = world.tick.saturating_add(arena.ticks);
    for &tick in ticks {
        let (state, original) = RecordedDecision::record(world, model, tick, end, allied, DecisionMode::Joint);
        if let Some((world, plan)) =
            state.and_then(|state| select_plan(&state, weights, tick, singles_only))
        {
            return (finish_trial(world, end, allied), Some((tick, plan)));
        }
        world = original;
        if !both_sides_armed(&world) {
            break;
        }
    }
    (finish_trial(world, end, allied), None)
}

fn select_plan(
    state: &RecordedDecision,
    weights: &[i32],
    tick: u32,
    singles_only: bool,
) -> Option<(BlastRange, Plan)> {
    let plans: BTreeSet<_> = state
        .pairs()
        .into_iter()
        .take(PAIRS_PER_STATE)
        .flat_map(|(target, route)| {
            [
                Plan::Retarget(target),
                Plan::Move(route),
                Plan::Together(target, route),
            ]
        })
        .collect();
    let mut ranked: Vec<_> = plans
        .into_iter()
        .filter_map(|plan| {
            if singles_only && matches!(plan, Plan::Together(..)) {
                return None;
            }
            let score = state
                .features(plan, tick)
                .into_iter()
                .zip(weights)
                .map(|(input, &weight)| input * i64::from(weight))
                .sum::<i64>();
            (score >= SCORE_THRESHOLD).then_some((Reverse(score), state.plan_key(plan), plan))
        })
        .collect();
    ranked.sort_unstable();
    ranked
        .into_iter()
        .find_map(|(_, _, plan)| state.apply_plan(plan).map(|world| (world, plan)))
}

fn into_trial_world(runtime: CommandRuntime) -> BlastRange {
    runtime
        .try_into_world()
        .unwrap_or_else(|_| panic!("joint trial retained commands"))
}

fn finish_trial(world: BlastRange, end: u32, allied: bool) -> MatchOutcome {
    assess_match(&finish_trial_world(world, end), allied)
}

fn finish_trial_world(world: BlastRange, end: u32) -> BlastRange {
    let remaining = if both_sides_armed(&world) {
        end - world.tick
    } else {
        0
    };
    simulate_controlled_world(world, remaining, None, None, None)
}

const HEADER: &str = concat!(
    "arena\tside\ttick\ttarget_actor\told_target\tnew_target\tmove_actor\tmove_target\tmove_step",
    "\tx\tz\town_armed\tother_armed\ttarget_cost_delta\ttarget_assignments\ttarget_deltas\tmove_features",
    "\tbaseline_win\ttarget_win\tmove_win\tjoint_win\tbaseline_score\ttarget_score\tmove_score\tjoint_score\n",
);

fn trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    ticks: &[u32],
    allied: bool,
) -> String {
    let mut output = String::new();
    let mut world = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let end = world.tick.saturating_add(arena.ticks);
    let mut baseline = None;
    for &tick in ticks {
        let (state, original) = RecordedDecision::record(world, model, tick, end, allied, DecisionMode::Joint);
        if let Some(state) = state {
            write_trials(&mut output, &arena.name, &state, tick, || {
                *baseline.get_or_insert_with(|| {
                    eval_match(arena, Arc::clone(model), Arc::clone(rules), allied)
                })
            });
        }
        world = original;
        if !both_sides_armed(&world) {
            break;
        }
    }
    output
}

fn write_trials(
    output: &mut String,
    arena: &str,
    state: &RecordedDecision,
    tick: u32,
    baseline: impl FnOnce() -> MatchOutcome,
) {
    let mut target_cache = BTreeMap::new();
    let mut move_cache = BTreeMap::new();
    let mut outcome = None;
    let mut baseline = Some(baseline);
    let side = if state.allied { "Allied" } else { "Enemy" };
    let mut count = 0;
    for (target_index, move_index) in state.pairs() {
        let target = &state.targets[target_index];
        let route = &state.moves[move_index];
        let target_order = target.action;
        let move_order = Replacement::from(route);
        let Some(target_result) = *target_cache
            .entry(target_index)
            .or_insert_with(|| state.replay(&[target_order]))
        else {
            continue;
        };
        let Some(move_result) = *move_cache
            .entry(move_index)
            .or_insert_with(|| state.replay(&[move_order]))
        else {
            continue;
        };
        let Some(joint) = state.replay(&[target_order, move_order]) else {
            continue;
        };
        let baseline = outcome.get_or_insert_with(|| baseline.take().expect("baseline outcome")());
        writeln!(
            output,
            "{}\t{side}\t{tick}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:?}\t{:?}\t{}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
            arena, target_order.actor, target_order.previous, target.destination, route.actor,
            route.target, route.step, route.point[0], route.point[1], state.own_armed, state.other_armed,
            target.cost_delta, target.assigned, target.input_delta, route.features(tick),
            baseline.win, target_result.win, move_result.win, joint.win,
            baseline.score, target_result.score, move_result.score, joint.score,
        ).unwrap();
        count += 1;
        if count == PAIRS_PER_STATE {
            break;
        }
    }
}

fn decision_ticks(argument: Option<&String>) -> Vec<u32> {
    let ticks: Vec<_> = argument
        .expect("decision ticks")
        .split(',')
        .map(|tick| tick.parse().expect("integer decision tick"))
        .collect();
    assert!(
        ticks.windows(2).all(|pair| pair[0] < pair[1]),
        "decision ticks must increase"
    );
    ticks
}

pub(super) fn probe(args: &[String]) {
    let model_path = args.get(2).expect("joint model RON");
    let output_path = args.get(3).expect("joint trials TSV");
    let (seed, variants) = procedural_budget(args, 4);
    let ticks = decision_ticks(args.get(6));
    let deployment = contact_deployment(args.get(7));
    let (mixed, family) = arena_options(args.iter().skip(8));
    let model = Arc::new(
        Tuning::from_ron(&fs::read_to_string(model_path).expect("read joint model"))
            .expect("parse joint model"),
    );
    assert!(model.is_active(), "active ML required for joint trials");
    let rules = Arc::new(Tuning::disabled_zero());
    let arenas =
        procedural_arenas_with_rosters(seed, variants, Split::Train, deployment, family, mixed);
    assert!(!arenas.is_empty(), "unknown joint family");
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| trials(arena, &model, &rules, &ticks, *allied))
        .collect();
    let count = rows.iter().map(|row| row.lines().count()).sum::<usize>();
    let mut output = String::from(HEADER);
    for row in rows {
        output.push_str(&row);
    }
    fs::write(output_path, output).expect("write joint trials");
    println!(
        "Compared {count} accepted joint actions on {} maps at ticks {ticks:?}",
        arenas.len()
    );
}

fn arena_options<'a>(mut flags: impl Iterator<Item = &'a String>) -> (bool, Option<&'a str>) {
    let mut mixed = false;
    let mut family = None;
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--mixed-armies" => mixed = true,
            "--family" => family = Some(flags.next().expect("joint family name").as_str()),
            _ => panic!("unknown joint option {flag}"),
        }
    }
    (mixed, family)
}

fn clear_contact(world: &BlastRange, observation: &Observation, allied: bool) -> bool {
    let active = observation.units.iter().filter(|unit| unit.alive && unit.armed);
    active.clone().filter(|actor| actor.allied == allied).any(|actor| {
        let height = world.units[actor.id].motion.pos[1].to_int_trunc();
        active.clone().filter(|target| target.allied != allied && actor.in_weapon_reach(target))
            .any(|target| {
                let target_height = world.units[target.id].motion.pos[1].to_int_trunc();
                let los = terrain_los_features(&world.world, actor.position, height, target.position, target_height);
                los.los_clear || (actor.kind.artillery() && los.arc_clear)
            })
    })
}

fn adaptive_contact(
    world: &mut BlastRange,
    end: u32,
    allied: bool,
    after_shot: bool,
    delay: u32,
) -> Option<u32> {
    let opening = world.enemy_ai_observation()?;
    let mut deadline = opening.decision_tick;
    let interval = world.enemy_ai_tuning().decision_ticks;
    let mut earliest = None;
    while deadline < end && both_sides_armed(world) {
        while world.tick < deadline && both_sides_armed(world) {
            world.step();
        }
        if !both_sides_armed(world) {
            break;
        }
        let Some(observation) = world.enemy_ai_observation() else { break; };
        let contact_ready = !after_shot || world.battle.actors.iter().any(|actor| actor.fired > 0);
        if contact_ready && earliest.is_none_or(|tick| deadline >= tick)
            && clear_contact(world, &observation, allied)
        {
            let earliest = *earliest.get_or_insert(deadline.saturating_add(delay));
            if deadline >= earliest {
                return Some(deadline);
            }
        }
        deadline = deadline.saturating_add(interval);
    }
    None
}

fn contact_key(plan: Plan) -> [usize; 3] {
    if let Plan::MovePair(first, second) = plan {
        return [4, first, second];
    }
    let (target, route) = plan.indices();
    [plan.count_index(), target.unwrap_or(0), route.unwrap_or(0)]
}

fn adaptive_contact_score(features: &[i64; FEATURE_COUNT], context: &context::Inputs, weights: &[i32], plan: Plan) -> i64 {
    let width = match weights.len() {
        FEATURE_COUNT | CONTEXT_FEATURE_COUNT | INTERACTION_FEATURE_COUNT => weights.len(),
        n => n / CONTACT_ACTION_KINDS,
    };
    let start = if weights.len() == width { 0 } else { width * plan.count_index() };
    let weights = &weights[start..start + width];
    let score: i64 = features.iter().chain(context).zip(weights)
        .map(|(&input, &weight)| input * i64::from(weight)).sum();
    if width == INTERACTION_FEATURE_COUNT {
        return score + context::interactions(features, context).into_iter().zip(&weights[CONTEXT_FEATURE_COUNT..])
            .map(|(input, &weight)| input * i64::from(weight)).sum::<i64>();
    }
    score
}

fn validate_adaptive_weights(weights: &[i32]) {
    assert!([FEATURE_COUNT, CONTEXT_FEATURE_COUNT, INTERACTION_FEATURE_COUNT].into_iter()
                .any(|width| weights.len() == width || weights.len() == width * CONTACT_ACTION_KINDS),
            "adaptive contact weights need one shared model or one per action kind");
    assert!(weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)),
            "adaptive contact weights must be bounded");
}

fn apply_contact_orders(
    mut world: BlastRange,
    state: &RecordedDecision,
    replacements: &[Replacement],
) -> Option<BlastRange> {
    // Recreate the live prefix so every arm preserves derived physics state.
    let tick = state.frame.tick();
    while world.tick < tick {
        world.step();
    }
    let proposals: Vec<_> = replacements.iter().map(|edit| Decision { actor: edit.actor, order: edit.order }).collect();
    let mut runtime = CommandRuntime::new(world, 1, CONTACT_LIMITS).expect("adaptive contact runtime");
    let accepted = runtime.step_with_tactical_orders(state.allied, proposals)
        .expect("adaptive contact order deadline");
    (accepted.len() == replacements.len()).then(|| into_trial_world(runtime))
}

fn apply_contact_plan(world: BlastRange, state: &RecordedDecision, plan: Plan) -> Option<BlastRange> {
    if let Plan::MovePair(first, second) = plan {
        let orders = [Replacement::from(&state.moves[first]), Replacement::from(&state.moves[second])];
        return apply_contact_orders(world, state, &orders);
    }
    let (target, route) = state.options(plan);
    let edits = match (target, route) {
        (Some(target), Some(route)) => [Some(target.action), Some(Replacement::from(route))],
        (Some(target), None) => [Some(target.action), None],
        (None, Some(route)) => [Some(Replacement::from(route)), None],
        (None, None) => unreachable!("contact edits change at least one order"),
    };
    let edits: Vec<_> = edits.into_iter().flatten().collect();
    apply_contact_orders(world, state, &edits)
}

fn pair_geometry(world: &BlastRange, left: &ContactWaypoint, right: &ContactWaypoint) -> [i64; PAIR_GEOMETRY_FEATURE_COUNT] {
    let position = |actor: usize| {
        let pos = world.units[actor].motion.pos;
        [i64::from(pos[0].to_int_trunc()), i64::from(pos[2].to_int_trunc())]
    };
    let distance = |a: [i64; 2], b: [i64; 2]| (a[0] - b[0]).abs() + (a[1] - b[1]).abs();
    let scale = |value: i64, limit: i64| value.clamp(-limit, limit) * CONTACT_FEATURE_SCALE / limit;
    let [a, b] = [position(left.actor), position(right.actor)];
    let [end_a, end_b] = [left.point.map(i64::from), right.point.map(i64::from)];
    let ab = |a: [i64; 2], b: [i64; 2]| [b[0] - a[0], b[1] - a[1]];
    let motion_a = ab(a, end_a);
    let motion_b = ab(b, end_b);
    let start_gap = distance(a, b);
    let end_gap = distance(end_a, end_b);
    let cross_a = distance(a, end_b);
    let cross_b = distance(b, end_a);
    let minimum_gap = (0..=4).map(|step| {
        let along = |start: [i64; 2], motion: [i64; 2]| std::array::from_fn(|axis| start[axis] + step * motion[axis] / 4);
        distance(along(a, motion_a), along(b, motion_b))
    }).min().expect("paired path samples");
    let stride_a = distance(a, end_a);
    let stride_b = distance(b, end_b);
    let product = (stride_a * stride_b).max(1);
    let dot = motion_a[0] * motion_b[0] + motion_a[1] * motion_b[1];
    let cross = motion_a[0] * motion_b[1] - motion_a[1] * motion_b[0];
    [
        scale(start_gap, 256), scale(end_gap, 256), scale(end_gap - start_gap, 160),
        scale(cross_a.min(cross_b), 256), scale(cross_a.max(cross_b), 256), scale(minimum_gap, 256),
        scale(stride_a.min(stride_b), 160), scale(stride_a.max(stride_b), 160),
        scale(dot, product), scale(cross.abs(), product), i64::from(left.target == right.target) * CONTACT_FEATURE_SCALE,
        scale(distance(position(left.target), position(right.target)), 512),
    ]
}

fn contact_pair_geometry(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    after_shot: bool,
    contact_delay: u32,
) -> String {
    let origin = || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let mut original = origin();
    let end = original.tick.saturating_add(arena.ticks);
    let Some(tick) = adaptive_contact(&mut original, end, allied, after_shot, contact_delay) else { return String::new(); };
    let Some(state) = RecordedDecision::record(origin(), model, tick, end, allied, DecisionMode::ExpandedContact).0 else {
        return String::new();
    };
    let contexts = context::context(&original, &state);
    let moves: Vec<_> = state.contact_options().into_iter().filter_map(|plan| match plan {
        Plan::Move(id) => Some(id),
        _ => None,
    }).collect();
    let side = if allied { "Allied" } else { "Enemy" };
    let mut rows = String::new();
    for &id in &moves {
        let plan = Plan::Move(id);
        let key = contact_key(plan);
        write!(rows, "{}\t{side}\t{tick}\t{key:?}\t{:?}\t{:?}\t[]\n",
               arena.name, state.features(plan, tick), contexts[&key]).unwrap();
    }
    for plan in state.paired_moves(&moves) {
        let key = contact_key(plan);
        let geometry = pair_geometry(&original, &state.moves[key[1]], &state.moves[key[2]]);
        write!(rows, "{}\t{side}\t{tick}\t{key:?}\t[]\t[]\t{geometry:?}\n", arena.name).unwrap();
    }
    rows
}

fn advance_contact_preview(world: &mut BlastRange, end: u32, allied: bool) -> MatchOutcome {
    while world.tick < end && both_sides_armed(world) {
        world.step();
    }
    assess_match(world, allied)
}

fn exchange_inputs(world: &BlastRange, allied: bool) -> [u32; 12] {
    const RELOAD_LIMIT: u32 = 80;
    const DISTANCE_LIMIT: u32 = 1024;
    let relative_side = |owner| usize::from(world.allied(owner) != allied);
    let mut ready = [0; 2];
    let mut next = [RELOAD_LIMIT; 2];
    let mut live_positions = [Vec::new(), Vec::new()];
    for (id, unit) in world.units.iter().enumerate().filter(|(_, unit)| unit.status.alive) {
        let side = relative_side(id);
        live_positions[side].push(unit.motion.pos.map(|component| component.to_int_trunc()));
        if unit.status.weapon {
            if let Some(deadline) = world.battle_reload_until(id) {
                let wait = deadline.saturating_sub(world.tick);
                next[side] = next[side].min(wait);
                ready[side] += u32::from(wait <= 20);
            }
        }
    }

    let mut rounds = [0; 2];
    let mut explosive = [0; 2];
    let mut nearest = [DISTANCE_LIMIT; 2];
    for round in world.battle.rounds.iter().filter(|round| round.owner < world.units.len()) {
        let side = usize::from(round.fired_by_allied(world) != allied);
        rounds[side] += 1;
        explosive[side] += u32::from(round.weapon.bursts());
        let at = round.pos.map(|component| component.to_int_trunc());
        for target in &live_positions[1 - side] {
            let distance = at.iter().zip(target).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>();
            nearest[side] = nearest[side].min(distance.min(u64::from(DISTANCE_LIMIT)) as u32);
        }
    }
    [
        ready[0], ready[1], next[0], next[1], rounds[0], rounds[1],
        explosive[0], explosive[1], nearest[0], nearest[1],
        world.battle.wave_progress().count() as u32, world.pending_kinetic_impacts() as u32,
    ]
}

#[derive(Clone, Copy)]
struct PreviewTelemetry {
    exchange: bool,
    maneuver: bool,
}

fn maneuver_inputs(world: &BlastRange, allied: bool) -> [u32; 16] {
    let position = |id: usize| {
        let pos = world.units[id].motion.pos;
        [pos[0].to_int_trunc(), pos[2].to_int_trunc()]
    };
    let distance = |a: [i32; 2], b: [i32; 2]| {
        a[0].abs_diff(b[0]).saturating_add(a[1].abs_diff(b[1])).min(2048)
    };
    let mut values = [[0u32; 8]; 2];
    let mut targets = [BTreeSet::new(), BTreeSet::new()];
    for (id, unit) in world.units.iter().enumerate().filter(|(_, unit)| unit.status.alive) {
        let side = usize::from(world.allied(id) != allied);
        let stats = &mut values[side];
        if let Some(goal) = unit.motion.destination {
            stats[0] += 1;
            stats[1] += u32::from(unit.motion.blocked);
            stats[2] += distance(position(id), goal);
        }
        let Some(actor) = world.battle.actors.get(id) else { continue; };
        if !unit.status.weapon {
            continue;
        }
        if let Some(target) = actor.target.filter(|&target| {
            world.units.get(target).is_some_and(|other| other.status.alive)
                && world.allied(target) != world.allied(id)
        }) {
            stats[3] += 1;
            stats[5] += distance(position(id), position(target));
            targets[side].insert(target);
        }
        stats[6] = stats[6].saturating_add(actor.fired);
        stats[7] += u32::from(world.battle.fire_gate(id) == Some(FireGate::Approach));
    }
    for (stats, targets) in values.iter_mut().zip(targets) {
        stats[2] = stats[2].checked_div(stats[0]).unwrap_or(0);
        stats[4] = targets.len() as u32;
        stats[5] = stats[5].checked_div(stats[3]).unwrap_or(0);
    }
    let [own, enemy] = values;
    std::array::from_fn(|i| if i < own.len() { own[i] } else { enemy[i - own.len()] })
}

fn contact_checkpoints(
    mut world: BlastRange,
    tick: u32,
    end: u32,
    allied: bool,
    checkpoints: &[u32],
    telemetry: PreviewTelemetry,
) -> (MatchOutcome, String) {
    if checkpoints.is_empty() {
        return (finish_trial(world, end, allied), String::new());
    }
    let mut measurements = String::from("\t[");
    let mut exchanges = Vec::new();
    let mut maneuvers = Vec::new();
    if telemetry.maneuver {
        world.battle.trace_fire(true);
    }
    let mut outcome = None;
    for (index, &offset) in checkpoints.iter().enumerate() {
        let next = advance_contact_preview(&mut world, tick.saturating_add(offset).min(end), allied);
        let separator = if index == 0 { "" } else { "," };
        write!(&mut measurements, "{separator}[{},{},{},{},{},{:.6},{:.6},{:.6}]",
               next.win, next.own_alive, next.opp_alive, next.own_armed, next.opp_armed,
               next.own_dmg_pct, next.opp_dmg_pct, next.score).unwrap();
        if telemetry.exchange {
            exchanges.push(exchange_inputs(&world, allied));
        }
        if telemetry.maneuver {
            maneuvers.push(maneuver_inputs(&world, allied));
        }
        outcome = Some(next);
    }
    measurements.push(']');
    if telemetry.exchange {
        write!(&mut measurements, "\t{exchanges:?}").unwrap();
    }
    if telemetry.maneuver {
        write!(&mut measurements, "\t{maneuvers:?}").unwrap();
    }
    (outcome.expect("nonempty preview checkpoints"), measurements)
}

type ContactChoice = ([usize; 3], [i64; FEATURE_COUNT], context::Inputs, bool, BlastRange);

fn select_staged_contact(
    original: &BlastRange,
    origin: &impl Fn() -> BlastRange,
    model: &Tuning,
    end: u32,
    allied: bool,
    weights: &[i32],
    mode: DecisionMode,
) -> Option<ContactChoice> {
    if weights.iter().all(|&weight| weight == 0) {
        return None;
    }
    let tick = original.tick;
    let state = RecordedDecision::record(origin(), model, tick, end, allied, mode).0?;
    let contexts = context::context(original, &state);
    let mut ranked: Vec<_> = state.contact_options().into_iter().filter_map(|plan| {
        let key = contact_key(plan);
        let features = state.features(plan, tick);
        let inputs = contexts[&key];
        let score = adaptive_contact_score(&features, &inputs, weights, plan);
        (score >= SCORE_THRESHOLD).then_some((Reverse(score), key, plan, features, inputs))
    }).collect();
    ranked.sort_unstable();
    ranked.into_iter().find_map(|(_, key, plan, features, inputs)| {
        apply_contact_plan(origin(), &state, plan).map(|world| {
            let extra = mode.expanded() && !state.standard_contact_options().contains(&plan);
            (key, features, inputs, extra, world)
        })
    })
}

fn staged_contact_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    early_weights: &[i32],
    late_weights: &[i32],
    mode: DecisionMode,
) -> String {
    const DELAY: u32 = 40;
    let origin = || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let mut original = origin();
    let end = original.tick.saturating_add(arena.ticks);
    let first = adaptive_contact(&mut original, end, allied, true, 0);
    let mut selected = first.and_then(|tick| {
        select_staged_contact(&original, &origin, model, end, allied, early_weights, mode).map(|choice| (tick, choice))
    });
    if selected.is_none() && first.is_some() && late_weights.iter().any(|&weight| weight != 0) {
        selected = adaptive_contact(&mut original, end, allied, true, DELAY).and_then(|tick| {
            select_staged_contact(&original, &origin, model, end, allied, late_weights, mode).map(|choice| (tick, choice))
        });
    }
    let (tick, (key, features, inputs, extra, world)) = match selected {
        Some((tick, choice)) => (i64::from(tick), choice),
        None => (first.map_or(-1, i64::from), ([3, 0, 0], [0; FEATURE_COUNT], [0; context::COUNT], false, original)),
    };
    let outcome = finish_trial(world, end, allied);
    let side = if allied { "Allied" } else { "Enemy" };
    let menu = if mode.expanded() { if extra { "\texpanded" } else { "\tstandard" } } else { "" };
    format!("{}\t{side}\t{tick}\t{key:?}\t{features:?}\t{}\t{:.6}\t{inputs:?}{menu}\n",
            arena.name, outcome.win, outcome.score)
}

fn record_contact_trial(
    world: BlastRange,
    end: u32,
    allied: bool,
    dir: &Path,
    side: &str,
    action: [usize; 3],
) -> MatchOutcome {
    let (start, config, snapshot) = (world.tick, world.config, world.snapshot());
    let finished = finish_trial_world(world, end);
    followup::save_replay(dir, side, action, Tape {
        start,
        end: finished.tick,
        tactics: None, end_hash: finished.state_hash(),
        config,
        snapshot,
        records: Vec::new(),
    });
    assess_match(&finished, allied)
}

fn contact_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    after_shot: bool,
    contact_delay: u32,
    policies: &[Vec<i32>],
    preview_ticks: Option<u32>,
    preview_limit: Option<usize>,
    checkpoints: &[u32],
    forecast: Option<forecast::Settings<'_>>,
    forecast_stats: bool,
    forecast_watch: Option<watch::Options<'_>>,
    batch_slots: Option<&[Option<forecast::PairSlot<'_>>]>,
    include_context: bool,
    telemetry: PreviewTelemetry,
    mode: DecisionMode,
    label_orders: Option<&BTreeSet<[usize; 3]>>,
    replay_dir: Option<&Path>,
) -> String {
    let origin = || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let mut original = origin();
    let match_end = original.tick.saturating_add(arena.ticks);
    let recorded = adaptive_contact(&mut original, match_end, allied, after_shot, contact_delay).and_then(|tick| {
        RecordedDecision::record(origin(), model, tick, match_end, allied, mode).0
    });
    let end = match (recorded.as_ref(), preview_ticks) {
        (Some(state), Some(ticks)) => state.frame.tick().saturating_add(ticks).min(match_end),
        _ => match_end,
    };
    let tick = recorded.as_ref().map_or(-1, |state| i64::from(state.frame.tick()));
    let contexts = recorded.as_ref().filter(|_| include_context)
        .map_or_else(BTreeMap::new, |state| context::for_plans(&original, state, state.label_options(mode)));
    let inputs = |key| contexts.get(&key).unwrap_or(&[0; context::COUNT]);
    let standard_keys: BTreeSet<_> = recorded.as_ref().filter(|_| mode.expanded())
        .into_iter().flat_map(|state| state.standard_contact_options().into_iter().map(contact_key)).collect();
    let side = if allied { "Allied" } else { "Enemy" };
    let mut text = String::new();
    let mut write_row = |policy: usize, key: [usize; 3], features: [i64; FEATURE_COUNT], outcome: MatchOutcome, trajectory: &str| {
        write!(text, "{}\t{side}\t{tick}\t{key:?}\t{features:?}\t{}\t{:.6}",
                 arena.name, outcome.win, outcome.score).unwrap();
        if policies.len() > 1 {
            write!(text, "\t{policy}").unwrap();
        }
        if include_context {
            write!(text, "\t{:?}", inputs(key)).unwrap();
        }
        if mode.expanded() {
            text.push_str(if key == [3, 0, 0] || standard_keys.contains(&key) { "\tstandard" } else { "\texpanded" });
        }
        text.push_str(trajectory);
        text.push('\n');
    };
    if let Some(settings) = forecast {
        if settings.batches_breadth() {
            let capture = forecast_watch.map(|options| watch::Capture::new(options, allied));
            let (results, work) = forecast::select_breadth_batch(original, &origin, recorded.as_ref(),
                                                               end, allied, settings, &contexts, capture.as_ref());
            for result in results {
                let (key, features) = result.plan.zip(recorded.as_ref()).map_or(([3, 0, 0], [0; FEATURE_COUNT]),
                    |(plan, state)| (contact_key(plan), state.features(plan, state.frame.tick())));
                let mut measures = result.work.measurements(settings, false);
                write!(measures, "\t{}\t{work:?}", result.mode).unwrap();
                write_row(0, key, features, result.outcome, &measures);
            }
            return text;
        }
        if let Some(options) = forecast_watch {
            let mut capture = watch::Capture::new(options, allied);
            let (choice, work) = recorded.as_ref().map_or_else(Default::default, |state| {
                forecast::select_watched_gain(&mut original, &origin, state, settings, &contexts, &mut capture)
            });
            let (key, features, outcome, control) = if let Some((plan, world)) = choice {
                let key = contact_key(plan);
                let state = recorded.as_ref().expect("selected contact");
                let features = state.features(plan, state.frame.tick());
                let outcome = capture.finish_candidate(world, end, allied, side, key);
                let control = capture.finish_control(original, end, allied);
                (key, features, outcome, control)
            } else {
                let key = [3, 0, 0];
                let outcome = capture.finish_candidate(original, end, allied, side, key);
                (key, [0; FEATURE_COUNT], outcome, outcome)
            };
            let mut measures = format!("\t{}\t{:.6}", control.win, control.score);
            if forecast_stats {
                measures.push_str(&work.measurements(settings, false));
            }
            write_row(0, key, features, outcome, &measures);
            return text;
        }
        if let Some(slots) = batch_slots {
            let show_paired_slot = slots.iter().any(Option::is_some);
            let results = match recorded.as_ref() {
                Some(state) => forecast::select_batch(original, &origin, state, settings, policies, slots, &contexts),
                None => {
                    let outcome = finish_trial(original, end, allied);
                    policies.iter().map(|_| (None, outcome, forecast::Work::default())).collect()
                }
            };
            for (policy, (plan, outcome, work)) in results.into_iter().enumerate() {
                let (key, features) = plan.zip(recorded.as_ref()).map_or(([3, 0, 0], [0; FEATURE_COUNT]),
                    |(plan, state)| (contact_key(plan), state.features(plan, state.frame.tick())));
                let measures = if forecast_stats { work.measurements(settings, show_paired_slot) } else { String::new() };
                write_row(policy, key, features, outcome, &measures);
            }
            return text;
        }
        let (choice, work) = recorded.as_ref().map_or_else(Default::default, |state| {
            let (selected, work) = forecast::select(&mut original, &origin, state, settings, &contexts);
            let choice = selected.map(|(plan, world)| (contact_key(plan), state.features(plan, state.frame.tick()), world));
            (choice, work)
        });
        let (key, features, world) = choice.unwrap_or(([3, 0, 0], [0; FEATURE_COUNT], original));
        let measurements = if forecast_stats { work.measurements(settings, settings.uses_paired_slot()) } else { String::new() };
        write_row(0, key, features, finish_trial(world, end, allied), &measurements);
        return text;
    }
    if !policies.is_empty() {
        let mut original = Some(original);
        let mut baseline = None;
        let mut played = BTreeMap::new();
        for (policy, weights) in policies.iter().enumerate() {
            let selected = recorded.as_ref().and_then(|state| {
                let mut ranked: Vec<_> = state.contact_options().into_iter().filter_map(|plan| {
                    let features = state.features(plan, state.frame.tick());
                    let key = contact_key(plan);
                    let score = adaptive_contact_score(&features, inputs(key), weights, plan);
                    (score >= SCORE_THRESHOLD).then_some((Reverse(score), key, plan, features))
                }).collect();
                ranked.sort_unstable();
                ranked.into_iter().find_map(|(_, key, plan, features)| {
                    let result = *played.entry(plan).or_insert_with(|| {
                        apply_contact_plan(origin(), state, plan).map(|world| finish_trial(world, end, allied))
                    });
                    result.map(|outcome| (key, features, outcome))
                })
            });
            let (key, features, outcome) = selected.unwrap_or_else(|| {
                let outcome = *baseline.get_or_insert_with(|| {
                    finish_trial(original.take().expect("unused control"), end, allied)
                });
                ([3, 0, 0], [0; FEATURE_COUNT], outcome)
            });
            write_row(policy, key, features, outcome, "");
        }
        return text;
    }
    if let Some((dir, &key)) = replay_dir.zip(label_orders.and_then(|orders| orders.first())) {
        let state = recorded.as_ref().expect("observed first-shot replay decision");
        let plan = state.label_options(mode).into_iter().find(|&plan| contact_key(plan) == key)
            .expect("contact replay action available at the observed decision");
        let branch = apply_contact_plan(origin(), state, plan).expect("accept contact replay action");
        // Both tapes start after the same tactical tick. Only the branch applies the replacement.
        assert_eq!(branch.tick, original.tick + 1);
        assert!(both_sides_armed(&original));
        original.step();
        let baseline = record_contact_trial(original, end, allied, dir, side, [3, 0, 0]);
        write_row(0, [3, 0, 0], [0; FEATURE_COUNT], baseline, "");
        let outcome = record_contact_trial(branch, end, allied, dir, side, key);
        write_row(0, key, state.features(plan, state.frame.tick()), outcome, "");
        return text;
    }
    let start = recorded.as_ref().map_or_else(|| original.tick, |state| state.frame.tick());
    let (outcome, trajectory) = contact_checkpoints(original, start, end, allied, checkpoints, telemetry);
    write_row(0, [3, 0, 0], [0; FEATURE_COUNT], outcome, &trajectory);
    if let Some(state) = recorded {
        if let Some(limit) = preview_limit {
            let branches = forecast::fixed_contact_order(&state, &contexts).into_iter()
                .filter_map(|plan| apply_contact_plan(origin(), &state, plan).map(|world| (plan, world)))
                .take(limit);
            for (plan, world) in branches {
                let (outcome, trajectory) = contact_checkpoints(world, start, end, allied, checkpoints, telemetry);
                write_row(0, contact_key(plan), state.features(plan, start), outcome, &trajectory);
            }
            return text;
        }
        let requested = |plan| label_orders.is_none_or(|orders| orders.contains(&contact_key(plan)));
        let mut accepted_moves = Vec::new();
        for plan in state.label_options(mode) {
            let pair_parent = match plan {
                Plan::Move(id) => label_orders.is_some_and(|orders| orders.iter()
                    .any(|&[kind, first, second]| kind == 4 && (first == id || second == id))),
                _ => false,
            };
            if !requested(plan) && !pair_parent {
                continue;
            }
            if let Some(world) = apply_contact_plan(origin(), &state, plan) {
                if requested(plan) {
                    let (outcome, trajectory) = contact_checkpoints(world, start, end, allied, checkpoints, telemetry);
                    write_row(0, contact_key(plan), state.features(plan, state.frame.tick()), outcome, &trajectory);
                }
                if mode == DecisionMode::PairedMoveLabels {
                    if let Plan::Move(index) = plan {
                        accepted_moves.push(index);
                    }
                }
            }
        }
        for plan in state.paired_moves(&accepted_moves).into_iter().filter(|&plan| requested(plan)) {
            if let Some(world) = apply_contact_plan(origin(), &state, plan) {
                let (outcome, trajectory) = contact_checkpoints(world, start, end, allied, checkpoints, telemetry);
                write_row(0, contact_key(plan), state.features(plan, start), outcome, &trajectory);
            }
        }
    }
    text
}

fn requested_contact_orders(specification: &str) -> [BTreeSet<[usize; 3]>; 2] {
    let (allied, enemy) = specification.split_once(':').expect("separate Allied and Enemy label orders with ':'");
    [allied, enemy].map(|side| {
        let mut orders = BTreeSet::new();
        if !side.is_empty() {
            for value in side.split(';') {
                let key: [usize; 3] = value.split(',').map(|part| part.parse().expect("unsigned label order key"))
                    .collect::<Vec<_>>().try_into().expect("label order key needs three integers");
                assert!(matches!(key, [0, _, 0] | [1, 0, _] | [2, _, _]) || (key[0] == 4 && key[1] < key[2]),
                        "label order needs a canonical target, route, joint order or paired route");
                assert!(orders.insert(key), "duplicate label order");
            }
        }
        orders
    })
}

pub(super) fn probe_adaptive(args: &[String]) {
    let model_path = args.get(2).expect("adaptive contact model RON");
    let output_path = args.get(3).expect("adaptive contact TSV");
    let (seed, variants) = procedural_budget(args, 4);
    let deployment = contact_deployment(args.get(6));
    let flags = args.iter().skip(7);
    let self_play = flags.clone().any(|arg| arg == "--self-play");
    let after_shot = flags.clone().any(|arg| arg == "--after-first-shot");
    let replay_dir = flags.clone().find_map(|arg| arg.strip_prefix("--contact-replay-dir=")).map(Path::new);
    let followup_delay = flags.clone().find_map(|arg| arg.strip_prefix("--followup-after-order="))
        .map(|value| value.parse::<u32>().expect("unsigned follow-up delay"));
    let followup_first = flags.clone().find_map(|arg| arg.strip_prefix("--followup-first-orders="))
        .map(followup::recorded_orders);
    let followup_after_continue = flags.clone().any(|arg| arg == "--followup-after-continue");
    let followup_features = flags.clone().any(|arg| arg == "--followup-features-only");
    let followup_phases = flags.clone().any(|arg| arg == "--followup-phases-only");
    let followup_replay_dir = flags
        .clone()
        .find_map(|arg| arg.strip_prefix("--followup-replay-dir="))
        .map(Path::new);
    let followup_actors = flags.clone().any(|arg| arg == "--followup-actors");
    let followup_fixed_routes = flags.clone().find_map(|arg| arg.strip_prefix("--followup-fixed-routes="))
        .map(|value| value.parse::<usize>().expect("positive follow-up route limit"));
    let followup_checkpoints: Vec<u32> = flags.clone().find_map(|arg| arg.strip_prefix("--followup-checkpoints="))
        .map_or_else(Vec::new, |value| value.split(',').map(|tick| tick.parse().expect("unsigned follow-up checkpoint")).collect());
    let pair_geometry_only = flags.clone().any(|arg| arg == "--pair-geometry-only");
    let label_orders = flags.clone().find_map(|arg| arg.strip_prefix("--label-contact-orders="))
        .map(requested_contact_orders);
    let fixed_swap = flags.clone().any(|arg| arg == "--forecast-fixed-swap");
    let slate_prior = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-slate-prior="))
        .map(|path| parse_vec(fs::read_to_string(path).expect("read forecast slate prior").trim()));
    let anchored_slate = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-slate-anchor="))
        .map(|value| value.parse::<usize>().expect("zero-based anchored slate policy index"));
    let fill_slate_pair = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-slate-fill-pair="))
        .map(|value| value.parse::<usize>().expect("zero-based pair fill policy index"));
    let mut slate_repairs = BTreeMap::new();
    for spec in flags.clone().filter_map(|arg| arg.strip_prefix("--forecast-slate-repair=")) {
        let (index, path) = spec.split_once(',').expect("separate repair policy index and weights with ','");
        let index = index.parse::<usize>().expect("zero-based slate repair policy index");
        let weights = parse_vec(fs::read_to_string(path).expect("read slate repair weights").trim());
        assert!(slate_repairs.insert(index, weights).is_none(), "duplicate slate repair policy");
    }
    let pair_specs: Vec<_> = flags.clone().filter_map(|arg| arg.strip_prefix("--forecast-paired-slot=")).collect();
    let target_move_limit = flags.clone().find_map(|arg| arg.strip_prefix("--label-target-move-pairs="))
        .map(|value| value.parse::<usize>().ok().filter(|&count| count > 0)
            .expect("positive number of extra target and move orders"));
    let paired_move_labels = flags.clone().any(|arg| arg == "--label-paired-moves");
    assert!(!(paired_move_labels && target_move_limit.is_some()), "select one expanded labelling mode");
    let mode = if let Some(extra) = target_move_limit {
        DecisionMode::TargetMoveLabels(extra)
    } else if paired_move_labels {
        DecisionMode::PairedMoveLabels
    } else if fixed_swap || slate_prior.is_some() || !pair_specs.is_empty()
        || flags.clone().any(|arg| arg == "--expanded-menu") {
        DecisionMode::ExpandedContact
    } else {
        DecisionMode::Contact
    };
    let contact_delay = flags.clone().find_map(|arg| arg.strip_prefix("--contact-delay="))
        .map_or(0, |value| value.parse::<u32>().expect("unsigned contact delay"));
    let policies: Vec<_> = flags.clone().filter_map(|arg| arg.strip_prefix("--weights="))
        .map(|path| parse_vec(fs::read_to_string(path).expect("read adaptive contact weights").trim())).collect();
    let late_weights = flags.clone().find_map(|arg| arg.strip_prefix("--late-weights="))
        .map(|path| parse_vec(fs::read_to_string(path).expect("read late contact weights").trim()));
    let preview_ticks = flags.clone().find_map(|arg| arg.strip_prefix("--preview-ticks="))
        .map(|value| value.parse::<u32>().expect("unsigned contact preview tick count"));
    let preview_limit = flags.clone().find_map(|arg| arg.strip_prefix("--preview-limit="))
        .map(|value| value.parse::<usize>().expect("unsigned contact preview candidate count"));
    let checkpoints: Vec<u32> = flags.clone().find_map(|arg| arg.strip_prefix("--preview-checkpoints="))
        .map_or_else(Vec::new, |value| value.split(',').map(|tick| tick.parse().expect("unsigned contact preview checkpoint")).collect());
    let telemetry = PreviewTelemetry {
        exchange: flags.clone().any(|arg| arg == "--preview-exchange"),
        maneuver: flags.clone().any(|arg| arg == "--preview-maneuver"),
    };
    let forecast_ticks = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-ticks="))
        .map(|value| value.parse::<u32>().expect("unsigned contact forecast tick count"));
    let forecast_limit = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-limit="))
        .map(|value| if value == "all" { usize::MAX } else { value.parse().expect("unsigned forecast candidate count") });
    let screen = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-screen-ticks="))
        .map(|value| value.parse::<u32>().expect("unsigned forecast screening tick count"));
    let screen_weights = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-screen-weights="))
        .map(|path| parse_vec(fs::read_to_string(path).expect("read forecast screen weights").trim()));
    let stop_gain = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-stop-gain="))
        .map(|value| value.parse::<u32>().expect("unsigned forecast stop gain"));
    let min_finalists = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-stop-min-finalists="))
        .map(|value| value.parse::<usize>().expect("unsigned minimum forecast candidate count"));
    let require_armed_lead = flags.clone().any(|arg| arg == "--forecast-stop-armed-lead");
    assert!(!(require_armed_lead || min_finalists.is_some()) || stop_gain.is_some(),
            "forecast stop constraints need --forecast-stop-gain");
    let early_stop = stop_gain.map(|min_gain| forecast::EarlyStop {
        min_gain, require_armed_lead, min_finalists: min_finalists.unwrap_or(1),
    });
    let diversity = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-diversity="))
        .map(|value| value.parse::<u32>().expect("unsigned forecast diversity percent"));
    let calibration = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-calibration="))
        .map(|path| parse_vec(fs::read_to_string(path).expect("read forecast calibration weights").trim()));
    let learned_gain = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-learned-gain="))
        .map(|path| parse_vec(fs::read_to_string(path).expect("read learned forecast gain weights").trim()));
    let breadth_trace = flags.clone().any(|arg| arg == "--forecast-breadth-trace");
    let breadth_confidence = flags.clone().any(|arg| arg == "--forecast-confidence-breadth");
    let breadth_batch = flags.clone().any(|arg| arg == "--forecast-breadth-batch");
    let breadth_weights = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-learned-breadth="))
        .map(|path| parse_vec(fs::read_to_string(path).expect("read learned forecast breadth weights").trim()));
    assert!(u8::from(breadth_trace) + u8::from(breadth_confidence) + u8::from(breadth_weights.is_some()) <= 1,
            "select one forecast breadth mode");
    let breadth = breadth_weights.as_deref().map(forecast::Breadth::Learned)
        .or(breadth_confidence.then_some(forecast::Breadth::Confidence))
        .or((breadth_trace || breadth_batch).then_some(forecast::Breadth::Trace));
    let watch_path = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-watch=")).map(Path::new);
    let watch_side = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-watch-side="));
    assert!(watch_side.is_none() || watch_path.is_some(), "forecast watch side needs a tape path");
    let forecast_watch = watch_path.map(|path| watch::Options::new(path, watch_side));
    let extension = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-ambiguous-extension="))
        .map(|value| value.parse::<u32>().expect("unsigned extended forecast horizon"));
    let near_tie: Vec<usize> = flags.clone().find_map(|arg| arg.strip_prefix("--forecast-near-tie="))
        .map_or_else(Vec::new, |value| value.split(',').map(|index| index.parse().expect("zero-based forecast policy index")).collect());
    let mut long_confirms = BTreeMap::new();
    for spec in flags.clone().filter_map(|arg| arg.strip_prefix("--forecast-long-confirm=")) {
        let (index, weights) = spec.split_once(',').map_or((spec, Vec::new()), |(index, path)| {
            (index, parse_vec(fs::read_to_string(path).expect("read long confirmation weights").trim()))
        });
        let index = index.parse::<usize>().expect("zero-based long confirmation policy index");
        assert!(long_confirms.insert(index, weights).is_none(), "duplicate long confirmation policy");
    }
    let forecast_stats = flags.clone().any(|arg| arg == "--forecast-stats");
    assert!(breadth.is_none() || (forecast_ticks.is_some() && forecast_stats),
            "forecast breadth needs --forecast-ticks and --forecast-stats");
    assert!(!breadth_batch || forecast_watch.is_none() || breadth_weights.is_some(),
            "watching a breadth batch needs a fitted breadth model");
    let forecast_batch = flags.clone().any(|arg| arg == "--forecast-batch");
    assert!(near_tie.is_empty() || (forecast_ticks.is_some()
        && near_tie.iter().all(|&index| if forecast_batch { index < policies.len() } else { index == 0 })),
        "near-tie rechecks need a configured forecast policy index");
    assert!(long_confirms.iter().all(|(&index, w)| (if forecast_batch { index < policies.len() } else { index == 0 })
        && (w.is_empty() || w.len() == 2 * forecast::CONFIRM_WIDTH && w.iter().all(|v| (-1_000_000..=1_000_000).contains(v))))
        && (long_confirms.is_empty() || forecast_ticks.is_some()), "long confirmations need a configured forecast and two bounded model heads");
    assert!(pair_specs.is_empty() || (forecast_ticks.is_some() && pair_specs.len() == if forecast_batch { policies.len() } else { 1 }),
            "paired slots need one entry per forecast policy");
    let pair_weights: Vec<_> = pair_specs.iter().map(|&spec| match spec {
        "off" | "fixed" => None,
        path => Some(parse_vec(fs::read_to_string(path).expect("read paired-slot weights").trim())),
    }).collect();
    let pair_slots: Vec<_> = pair_specs.iter().zip(&pair_weights).map(|(&spec, weights)| match spec {
        "off" => None,
        "fixed" => Some(forecast::PairSlot::Fixed),
        _ => Some(forecast::PairSlot::Learned(weights.as_deref().expect("paired-slot coefficients"))),
    }).collect();
    let batch_slots = forecast_batch.then_some(pair_slots.as_slice());
    let pair_slot = if forecast_batch { None } else { pair_slots.first().copied().flatten() };
    let expanded_labels = matches!(mode, DecisionMode::PairedMoveLabels | DecisionMode::TargetMoveLabels(_));
    assert!(!expanded_labels || (policies.is_empty() && late_weights.is_none() && forecast_ticks.is_none()),
            "extra paired orders are available for unweighted labels only");
    assert!(label_orders.is_none() || (expanded_labels && followup_delay.is_none())
            || followup_first.is_some() || replay_dir.is_some(),
            "selected contact labels need paired-move labels, recorded first orders or a contact replay");
    let include_context = fixed_swap || slate_prior.is_some() || late_weights.is_some()
        || screen_weights.is_some() || flags.clone().any(|arg| arg == "--contact-context")
        || policies.iter().any(|weights| [CONTEXT_FEATURE_COUNT, INTERACTION_FEATURE_COUNT].into_iter()
            .any(|width| weights.len() == width || weights.len() == width * CONTACT_ACTION_KINDS));
    assert!(preview_ticks.is_none_or(|ticks| ticks > 0 && policies.is_empty()),
            "contact previews need a positive tick count and an unweighted action table");
    assert!(checkpoints.is_empty() || (policies.is_empty() && preview_ticks.is_none()
            && checkpoints[0] > 0 && checkpoints.windows(2).all(|pair| pair[0] < pair[1])),
            "contact checkpoints need increasing positive offsets and an unweighted action table");
    assert!(preview_limit.is_none_or(|limit| limit > 0 && !checkpoints.is_empty()
            && after_shot && mode == DecisionMode::ExpandedContact && label_orders.is_none()
            && followup_delay.is_none()),
            "preview limits need first-shot checkpoints and the expanded menu without explicit orders");
    assert!(!telemetry.exchange || !checkpoints.is_empty(), "exchange observations need --preview-checkpoints");
    assert!(!telemetry.maneuver || (!checkpoints.is_empty() && followup_delay.is_none()),
            "maneuver observations need --preview-checkpoints without follow-up options");
    assert!(!forecast_batch || (forecast_ticks.is_some() && policies.len() >= 2 && screen.is_none()
            && screen_weights.is_none()),
            "forecast batch needs at least two static weights and a shared horizon");
    assert!(diversity.is_none() || policies.iter().all(|weights| weights.len() == INTERACTION_FEATURE_COUNT),
            "forecast diversity needs a shared 90-feature ranker for each policy");
    let first_policy = if forecast_batch { &policies[..1] } else { &policies };
    assert!(!fixed_swap || (forecast_ticks.is_some() && pair_specs.is_empty()
        && policies.iter().any(|weights| weights.len() == forecast::FIXED_SWAP_WIDTH)),
        "fixed-swap forecasts need a 193-coefficient model and no paired-slot overrides");
    assert!(slate_prior.is_none() || (forecast_ticks.is_some() && pair_specs.is_empty()
        && policies.iter().any(|weights| weights.len() == forecast::SLATE_WIDTH)),
        "slate forecasts need a 186-coefficient model and no paired-slot overrides");
    for index in [anchored_slate, fill_slate_pair].into_iter().flatten() {
        assert!(slate_prior.is_some() && (forecast_batch || index == 0)
            && policies.get(index).is_some_and(|weights| weights.len() == forecast::SLATE_WIDTH),
            "slate overrides need the index of a configured slate policy");
    }
    for (&index, weights) in &slate_repairs {
        assert!(slate_prior.is_some() && (forecast_batch || index == 0)
            && anchored_slate != Some(index) && fill_slate_pair != Some(index)
            && policies.get(index).is_some_and(|slate| slate.len() == forecast::SLATE_WIDTH
                && slate.iter().any(|&value| value != 0))
            && [forecast::REPAIR_WIDTH, 2 * forecast::REPAIR_WIDTH].contains(&weights.len())
            && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)),
            "slate repairs need one trained slate and one or two bounded repair heads");
    }
    assert!(learned_gain.is_none() || (after_shot && mode == DecisionMode::ExpandedContact
            && matches!(forecast_ticks, Some(160 | 240 | 320)) && forecast_limit.is_some()
            && policies.len() <= 1 && screen.is_none() && calibration.is_none()
            && policies.first().is_none_or(|weights| weights.iter().any(|&value| value != 0))
            && early_stop.is_none() && diversity.is_none()
            && !forecast_batch && pair_slots.is_empty() && !fixed_swap && slate_prior.is_none()
            && near_tie.is_empty() && long_confirms.is_empty()),
            "learned gain needs an expanded first-shot menu, a 160-, 240- or 320-tick forecast and an explicit candidate limit");
    assert!(learned_gain.is_none() || extension.is_none()
            || (forecast_ticks == Some(160) && extension == Some(240) && forecast_limit == Some(2)),
            "learned gain extends two finalists from 160 to 240 ticks");
    let forecast = forecast::settings(forecast_ticks, forecast_limit, screen, first_policy, screen_weights.as_deref(),
                                      early_stop, extension, diversity, calibration.as_deref(), pair_slot)
        .map(|settings| settings.with_fixed_swap(fixed_swap)
            .with_slate_prior(slate_prior.as_deref(), anchored_slate, fill_slate_pair)
            .with_slate_repairs(&slate_repairs)
            .with_long_confirms(&long_confirms)
            .with_near_tie(&near_tie)
            .with_learned_gain(learned_gain.as_deref())
            .with_breadth(breadth)
            .with_breadth_batch(breadth_batch));
    if let (Some(settings), Some(slots)) = (forecast, batch_slots) {
        settings.validate_batch_slots(&policies, slots);
    }
    assert!(followup_first.is_none() || followup_delay.is_some(), "recorded first orders need --followup-after-order");
    assert!(!followup_after_continue || followup_first.is_some(), "follow-up after continuing needs recorded first orders");
    assert!(!followup_features || (followup_first.is_some() && label_orders.is_none()),
            "follow-up features need recorded first orders and no selected label orders");
    assert!(!followup_phases || (followup_first.is_some() && !followup_features),
            "follow-up phases need recorded first orders and an active preview");
    assert!(!followup_actors || followup_phases, "follow-up actors need --followup-phases-only");
    assert!(followup_fixed_routes.is_none_or(|limit| limit > 0 && followup_first.is_some() && label_orders.is_none()),
            "fixed follow-up routes need recorded first orders and no explicit label orders");
    assert!(followup_checkpoints.is_empty() || (followup_first.is_some() && !followup_features
        && followup_checkpoints[0] > followup::LABEL_HORIZON
        && followup_checkpoints.windows(2).all(|pair| pair[0] < pair[1])),
        "follow-up checkpoints need recorded first orders and increasing offsets after 80 ticks");
    if let Some(dir) = followup_replay_dir {
        assert!(!dir.as_os_str().is_empty() && variants == 1 && followup_delay.is_some()
            && followup_first.is_some() && !followup_features && !followup_phases
            && label_orders.as_ref().is_some_and(|orders| orders.iter().all(|side| side.len() <= 1)
                && orders.iter().any(|side| !side.is_empty())),
            "follow-up replay export needs one arena, recorded first orders and at most one explicit branch per side");
    }
    if let Some(delay) = followup_delay {
        assert!(delay > 0 && !forecast_batch && !forecast_stats && !after_shot && !pair_geometry_only
            && contact_delay == 0 && late_weights.is_none()
            && mode == DecisionMode::ExpandedContact && pair_specs.is_empty(),
            "follow-up labels need a positive delay and an expanded menu at first sight");
        if followup_first.is_some() {
            assert!(forecast.is_none() && policies.is_empty() && preview_ticks.is_none() && checkpoints.is_empty(),
                "recorded follow-up labels use the supplied first orders and their own preview");
        } else {
            forecast.expect("follow-up labels need --forecast-ticks").followup_horizon();
        }
    }
    assert!(!forecast_stats || forecast.is_some(), "forecast statistics need --forecast-ticks");
    assert!(forecast.is_none() || (preview_ticks.is_none() && checkpoints.is_empty()),
            "choose either a forecast policy or an unweighted preview table");
    assert!(!pair_geometry_only || (!expanded_labels && forecast.is_none()
        && policies.is_empty() && late_weights.is_none() && preview_ticks.is_none() && checkpoints.is_empty()),
        "pair geometry exports the observation without forecast or outcome labels");
    for weights in &policies {
        if (fixed_swap && weights.len() == forecast::FIXED_SWAP_WIDTH)
            || (slate_prior.is_some() && weights.len() == forecast::SLATE_WIDTH)
        {
            assert!(weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)),
                    "forecast list weights must be bounded");
        } else {
            validate_adaptive_weights(weights);
        }
    }
    if let Some(weights) = &late_weights {
        validate_adaptive_weights(weights);
        assert!(after_shot && policies.len() == 1 && contact_delay == 0 && forecast_ticks.is_none(),
                "two contact stages need --after-first-shot and one initial and one late weight file");
    }
    let (mixed, family) = arena_options(flags.filter(|arg| {
        !matches!(arg.as_str(), "--self-play" | "--after-first-shot" | "--contact-context" | "--expanded-menu"
            | "--forecast-stats" | "--forecast-batch" | "--forecast-stop-armed-lead" | "--preview-exchange"
            | "--forecast-breadth-trace" | "--forecast-confidence-breadth"
            | "--forecast-breadth-batch"
            | "--preview-maneuver" | "--label-paired-moves"
            | "--forecast-fixed-swap" | "--followup-after-continue" | "--followup-features-only" | "--followup-phases-only"
            | "--followup-actors")
            && !arg.starts_with("--weights=") && !arg.starts_with("--preview-ticks=")
            && !arg.starts_with("--preview-checkpoints=")
            && !arg.starts_with("--preview-limit=")
            && !arg.starts_with("--forecast-ticks=") && !arg.starts_with("--contact-delay=")
            && !arg.starts_with("--forecast-limit=") && !arg.starts_with("--forecast-screen-ticks=")
            && !arg.starts_with("--forecast-screen-weights=")
            && !arg.starts_with("--forecast-stop-gain=")
            && !arg.starts_with("--forecast-stop-min-finalists=") && !arg.starts_with("--forecast-diversity=")
            && !arg.starts_with("--forecast-calibration=")
            && !arg.starts_with("--forecast-learned-gain=")
            && !arg.starts_with("--forecast-learned-breadth=")
            && !arg.starts_with("--forecast-watch=")
            && !arg.starts_with("--forecast-watch-side=")
            && !arg.starts_with("--forecast-ambiguous-extension=")
            && !arg.starts_with("--forecast-near-tie=")
            && !arg.starts_with("--forecast-long-confirm=")
            && !arg.starts_with("--forecast-paired-slot=")
            && !arg.starts_with("--forecast-slate-prior=")
            && !arg.starts_with("--forecast-slate-anchor=")
            && !arg.starts_with("--forecast-slate-fill-pair=")
            && !arg.starts_with("--forecast-slate-repair=")
            && !arg.starts_with("--label-contact-orders=")
            && !arg.starts_with("--label-target-move-pairs=")
            && !arg.starts_with("--followup-after-order=")
            && !arg.starts_with("--followup-first-orders=")
            && !arg.starts_with("--followup-replay-dir=")
            && !arg.starts_with("--contact-replay-dir=")
            && !arg.starts_with("--followup-checkpoints=")
            && !arg.starts_with("--followup-fixed-routes=")
            && arg.as_str() != "--pair-geometry-only"
            && !arg.starts_with("--late-weights=")
    }));
    let model = Arc::new(Tuning::from_ron(&fs::read_to_string(model_path).expect("read adaptive contact model"))
        .expect("parse adaptive contact model"));
    assert!(model.is_active(), "active ML required for contact trials");
    let opponent = if self_play { Arc::clone(&model) } else { Arc::new(Tuning::disabled_zero()) };
    let arenas = procedural_arenas_with_rosters(seed, variants, Split::Train, deployment, family, mixed);
    assert!(!arenas.is_empty(), "unknown adaptive contact family");
    assert!(forecast_watch.is_none() || (learned_gain.is_some() && arenas.len() == 1
            && followup_delay.is_none() && replay_dir.is_none()),
            "forecast watch needs one arena and the learned-gain forecast");
    if let Some(dir) = replay_dir {
        assert!(arenas.len() == 1 && after_shot && !dir.as_os_str().is_empty()
            && followup_delay.is_none() && !pair_geometry_only && late_weights.is_none()
            && policies.is_empty() && forecast.is_none() && preview_ticks.is_none() && checkpoints.is_empty()
            && label_orders.as_ref().is_some_and(|sides| sides.iter().map(BTreeSet::len).sum::<usize>() == 1
                && sides.iter().flatten().all(|key| key[0] < CONTACT_ACTION_KINDS)),
            "contact replay export needs one arena, the first-shot deadline and one accepted replacement");
        fs::create_dir(dir).expect("create fresh contact replay directory");
    }
    let jobs: Vec<_> = arenas.iter().flat_map(|arena| [(arena, true), (arena, false)]).collect();
    if let Some(delay) = followup_delay {
        if let Some(dir) = followup_replay_dir {
            fs::create_dir(dir).expect("create fresh follow-up replay directory");
        }
        let rows: Vec<_> = jobs.par_iter().map(|&(arena, allied)| {
            let first = match followup_first {
                Some(orders) => followup::FirstOrder::Recorded(orders[usize::from(!allied)]),
                None => followup::FirstOrder::Forecast(forecast.expect("validated follow-up settings")),
            };
            let selected_labels = label_orders.as_ref().map(|orders| &orders[usize::from(!allied)]);
            let replay_dir = followup_replay_dir
                .filter(|_| selected_labels.is_some_and(|orders| !orders.is_empty()));
            let options = followup::Options { first, delay, after_continue: followup_after_continue,
                                               features_only: followup_features, phases_only: followup_phases, selected_labels,
                                               fixed_routes: followup_fixed_routes, checkpoints: &followup_checkpoints,
                                               actor_traces: followup_actors, replay_dir };
            followup::trials(arena, &model, &opponent, allied, options)
        }).collect();
        let count = rows.iter().map(|row| row.lines().count()).sum::<usize>();
        let mut output = if followup_phases {
            followup::phase_header(followup_actors)
        } else if followup_checkpoints.is_empty() {
            String::from(if followup_features { followup::FEATURE_HEADER } else { followup::HEADER })
        } else {
            format!("{}\tpreview_trace\n", followup::HEADER.trim_end())
        };
        for row in rows {
            output.push_str(&row);
        }
        fs::write(output_path, output).expect("write contact follow-up labels");
        println!("ADAPTIVE_CONTACT {} {count}", jobs.len());
        return;
    }
    if pair_geometry_only {
        let rows: Vec<_> = jobs.par_iter().map(|&(arena, allied)| {
            contact_pair_geometry(arena, &model, &opponent, allied, after_shot, contact_delay)
        }).collect();
        let count = rows.iter().map(|row| row.lines().count()).sum::<usize>();
        let mut output = String::from("arena\tside\ttick\taction\tfeatures\tcontext\tgeometry\n");
        for row in rows {
            output.push_str(&row);
        }
        fs::write(output_path, output).expect("write paired move geometry");
        println!("ADAPTIVE_CONTACT {} {count}", jobs.len());
        return;
    }
    let rows: Vec<_> = jobs.par_iter().map(|&(arena, allied)| {
        if let Some(late) = &late_weights {
            return staged_contact_trials(arena, &model, &opponent, allied, &policies[0], late, mode);
        }
        contact_trials(arena, &model, &opponent, allied, after_shot, contact_delay,
                       &policies, preview_ticks, preview_limit, &checkpoints, forecast, forecast_stats, forecast_watch, batch_slots,
                       include_context, telemetry, mode,
                       label_orders.as_ref().map(|orders| &orders[usize::from(!allied)]), replay_dir)
    }).collect();
    let count = rows.iter().map(|row| row.lines().count()).sum::<usize>();
    let mut text = String::from("arena\tside\ttick\taction\tfeatures\twin\tscore");
    if policies.len() > 1 {
        text.push_str("\tpolicy");
    }
    if include_context {
        text.push_str("\tcontext");
    }
    if mode.expanded() {
        text.push_str("\tmenu");
    }
    if !checkpoints.is_empty() {
        text.push_str("\ttrajectory");
    }
    if telemetry.exchange {
        text.push_str("\texchange");
    }
    if telemetry.maneuver {
        text.push_str("\tmaneuver");
    }
    if forecast_watch.is_some() && !breadth_batch {
        text.push_str("\tcontrol_win\tcontrol_score");
    }
    if forecast_stats {
        text.push_str("\tforecast_work");
        if forecast.is_some_and(|settings| settings.extends()) {
            text.push_str("\tforecast_extended");
        }
        if forecast.is_some_and(|settings| settings.reports_near_tie()) {
            text.push_str("\tforecast_recheck_ticks");
        }
        if forecast.is_some_and(|settings| settings.reports_long_confirm()) {
            text.push_str("\tforecast_confirm_ticks");
        }
        if pair_slots.iter().any(Option::is_some) {
            text.push_str("\tforecast_paired_slot");
        }
        if fixed_swap {
            text.push_str("\tforecast_swap");
        }
        if slate_prior.is_some() {
            text.push_str("\tforecast_slate");
        }
        if breadth.is_some() {
            text.push_str("\tforecast_breadth");
        }
        if breadth_batch {
            text.push_str("\tforecast_mode\tforecast_batch_work");
        }
    }
    text.push('\n');
    for row in rows {
        text.push_str(&row);
    }
    fs::write(output_path, text).expect("write adaptive contact trials");
    println!("ADAPTIVE_CONTACT {} {count}", jobs.len());
}

pub(super) fn benchmark(args: &[String]) {
    let model_path = args.get(2).expect("joint model RON");
    let weights_path = args.get(3).expect("joint model coefficients");
    let report_path = args.get(4).expect("joint benchmark CSV");
    let (seed, variants) = procedural_budget(args, 5);
    let ticks = decision_ticks(args.get(7));
    let deployment = contact_deployment(args.get(8));
    let flags = args.iter().skip(9);
    let singles_only = flags.clone().any(|arg| arg == "--singles-only");
    let (mixed, family) = arena_options(flags.filter(|arg| arg.as_str() != "--singles-only"));
    let model = Arc::new(
        Tuning::from_ron(&fs::read_to_string(model_path).expect("read joint model"))
            .expect("parse joint model"),
    );
    let weights = parse_vec(
        fs::read_to_string(weights_path)
            .expect("read joint weights")
            .trim(),
    );
    assert!(
        weights.len() == FEATURE_COUNT
            && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w))
    );
    let rules = Arc::new(Tuning::disabled_zero());
    let arenas =
        procedural_arenas_with_rosters(seed, variants, Split::Holdout, deployment, family, mixed);
    assert!(!arenas.is_empty(), "unknown joint family");
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let results: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            benchmark_match(
                arena,
                &model,
                &rules,
                &weights,
                &ticks,
                *allied,
                singles_only,
            )
        })
        .collect();
    let mut report = String::from(BATTLE_RESULT_HEADER);
    let mut applied = [0; 3];
    let mut times = BTreeMap::new();
    for ((arena, allied), (result, plan)) in jobs.iter().zip(results) {
        let side = if *allied { "Allied" } else { "Enemy" };
        if let Some((tick, plan)) = plan {
            applied[plan.count_index()] += 1;
            *times.entry(tick).or_insert(0) += 1;
        }
        append_match_result(&mut report, &arena.name, "HOLDOUT", side, &result);
    }
    fs::write(report_path, report).expect("write joint benchmark");
    println!(
        "JOINT_ACTIONS {} {} {} {}",
        applied[0],
        applied[1],
        applied[2],
        jobs.len()
    );
    if ticks.len() > 1 {
        print!("JOINT_TICKS");
        for (tick, count) in times {
            print!(" {tick}:{count}");
        }
        println!();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_contact_control_keeps_ordinary_battle_outcome() {
        let arenas = procedural_arenas_with_rosters(
            20262522, 1, Split::Train, Deployment::Approach, Some("crossing"), true,
        );
        let arena = &arenas[0];
        let model = Arc::new(Tuning::from_ron(include_str!("../../../../../data/battle-ai-ml.ron")).unwrap());
        let ordinary = eval_match(arena, Arc::clone(&model), Arc::clone(&model), true);
        let mut first_after_shot = None;
        for (after_shot, delay) in [(false, 0), (true, 0), (true, 40)] {
            let origin = || restore_match(arena, Arc::clone(&model), Arc::clone(&model), true);
            let mut world = origin();
            let end = world.tick + arena.ticks;
            let tick = adaptive_contact(&mut world, end, true, after_shot, delay).expect("observed contact");
            if after_shot {
                let first = *first_after_shot.get_or_insert(tick);
                assert!(tick >= first + delay);
            }
            let control = finish_trial(world, end, true);
            assert_eq!(control.score_parts, ordinary.score_parts);
            assert_eq!(control.win, ordinary.win);
            let state = RecordedDecision::record(origin(), &model, tick, end, true, DecisionMode::Contact).0.expect("contact decision");
            let replay = finish_trial(apply_contact_orders(origin(), &state, &[]).expect("empty contact orders"), end, true);
            assert_eq!(replay.score_parts, ordinary.score_parts);
            assert_eq!(replay.win, ordinary.win);
        }
    }

    #[test]
    fn simultaneous_target_and_route_are_applied_on_both_sides() {
        let units = [true, false]
            .into_iter()
            .flat_map(|allied| {
                [392, 552].map(|z| RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [if allied { 420 } else { 680 }, FLOOR, z],
                    allied,
                    weapon: None,
                })
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("joint-test".to_string(), Split::Holdout, layout, 80);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let mut weights = [0; FEATURE_COUNT];
        weights[FEATURE_COUNT - 3] = 2000;
        for allied in [true, false] {
            let origin = || restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), allied);
            let state = RecordedDecision::record(origin(), &model, 0, 80, allied,
                                                 DecisionMode::TargetMoveLabels(1)).0.unwrap();
            let old = state.contact_options();
            let expanded = state.label_options(DecisionMode::TargetMoveLabels(1));
            assert!(expanded.starts_with(&old));
            assert_eq!(expanded.len(), old.len() + 1);
            let &Plan::Together(target, route) = expanded.last().unwrap() else { panic!("extra joint order"); };
            assert!(old.contains(&Plan::Retarget(target)) && old.contains(&Plan::Move(route)));
            assert_ne!(state.targets[target].action.actor, state.moves[route].actor);
            let applied = apply_contact_plan(origin(), &state, Plan::Together(target, route)).unwrap();
            assert!(state.targets[target].action.accepted(&applied));
            assert!(Replacement::from(&state.moves[route]).accepted(&applied));
            let inputs = context::for_plans(&origin(), &state, expanded);
            assert!(inputs.contains_key(&[2, target, route]));
            let (_, selected) =
                benchmark_match(&arena, &model, &rules, &weights, &[0], allied, false);
            assert!(matches!(selected, Some((0, Plan::Together(..)))));
            let (baseline, selected) =
                benchmark_match(&arena, &model, &rules, &weights, &[0, 20, 40], allied, true);
            assert!(selected.is_none());
            let ordinary = eval_match(&arena, Arc::clone(&model), Arc::clone(&rules), allied);
            assert_eq!(baseline.score_parts, ordinary.score_parts);
            assert_eq!(baseline.win, ordinary.win);
            let mut late = weights;
            late[0] = -2000;
            late[3] = 10000;
            let (_, selected) =
                benchmark_match(&arena, &model, &rules, &late, &[0, 20, 40], allied, false);
            assert!(matches!(selected, Some((20, Plan::Together(..)))));
        }
    }
}
