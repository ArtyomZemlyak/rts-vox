use super::*;

pub(super) const HEADER: &str = concat!(
    "arena\tside\tfirst_tick\tfirst_action\tfirst_work\ttick\taction\tfeatures\tcontext",
    "\tpreview_ticks\tpreview_score\twin\tscore\n",
);
pub(super) const FEATURE_HEADER: &str = "arena\tside\tfirst_tick\tfirst_action\ttick\taction\tfeatures\tcontext\n";
pub(super) fn phase_header(actor_traces: bool) -> String {
    let mut header = String::from(FEATURE_HEADER.trim_end());
    header.push_str("\tpreview_trace\texchange\tmaneuver");
    if actor_traces {
        header.push_str("\torder_actors\tactor_frames");
    }
    header.push('\n');
    header
}
const CONTINUE: [usize; 3] = [3, 0, 0];
pub(super) const LABEL_HORIZON: u32 = 80;

#[derive(Clone, Copy)]
pub(super) enum FirstOrder<'a> {
    Forecast(forecast::Settings<'a>),
    Recorded([usize; 3]),
}

pub(super) struct Options<'a> {
    pub(super) first: FirstOrder<'a>,
    pub(super) delay: u32,
    pub(super) after_continue: bool,
    pub(super) features_only: bool,
    pub(super) phases_only: bool,
    pub(super) selected_labels: Option<&'a BTreeSet<[usize; 3]>>,
    pub(super) fixed_routes: Option<usize>,
    pub(super) checkpoints: &'a [u32],
    pub(super) actor_traces: bool,
    pub(super) replay_dir: Option<&'a Path>,
}

// Attack actor followed by up to two movement actors. Unit IDs are stable
// within a replay and let the offline scorer match a branch with continuation.
type OrderActors = [Option<usize>; 3];
const NO_ACTORS: OrderActors = [None; 3];

fn order_actors(state: &RecordedDecision, plan: Plan) -> OrderActors {
    let (attack, movement) = plan.indices();
    let shooter = attack.map(|index| state.targets[index].action.actor);
    let mover = |index: usize| Some(state.moves[index].actor);
    match plan {
        Plan::MovePair(left, right) => [None, mover(left), mover(right)],
        _ => [shooter, movement.and_then(mover), None],
    }
}

fn actor_frame(world: &BlastRange, allied: bool) -> Vec<[i64; 16]> {
    let position = |id: usize| world.units[id].motion.pos.map(|component| component.to_int_trunc());
    world.units.iter().enumerate().filter(|(id, _)| world.allied(*id) == allied).map(|(id, unit)| {
        let motion = &unit.motion;
        let actor = &world.battle.actors[id];
        let [x, y, z] = position(id);
        let [goal_x, goal_z] = motion.destination.unwrap_or([x, z]);
        let target = actor.target.filter(|&target| world.units.get(target).is_some_and(|other| other.status.alive));
        let [tx, ty, tz] = target.map_or([x, y, z], position);
        [
            id as i64, i64::from(unit.status.alive), i64::from(unit.status.weapon),
            i64::from(x), i64::from(y), i64::from(z), i64::from(motion.destination.is_some()),
            i64::from(x.abs_diff(goal_x)) + i64::from(z.abs_diff(goal_z)), i64::from(motion.blocked),
            i64::from(motion.partial_path), i64::from(actor.fired),
            world.battle_reload_until(id).map_or(-1, |tick| i64::from(tick.saturating_sub(world.tick))),
            target.map_or(-1, |id| id as i64),
            i64::from(x.abs_diff(tx)) + i64::from(y.abs_diff(ty)) + i64::from(z.abs_diff(tz)),
            world.battle.fire_gate(id).map_or(-1, |gate| gate as i64),
            i64::from(motion.enabled),
        ]
    }).collect()
}

fn write_checkpoint(output: &mut String, elapsed: u32, outcome: MatchOutcome) {
    write!(output, "[{elapsed},{},{},{},{},{},{:.6},{:.6},{:.6}]", outcome.win,
           outcome.own_alive, outcome.opp_alive, outcome.own_armed, outcome.opp_armed,
           outcome.own_dmg_pct, outcome.opp_dmg_pct, outcome.score).unwrap();
}

fn write_phases(
    output: &mut String,
    world: &mut BlastRange,
    first_end: Option<u32>,
    checkpoints: &[u32],
    match_end: u32,
    allied: bool,
    actors: Option<OrderActors>,
) {
    let Some(first_end) = first_end else {
        output.push_str("\t[]\t[]\t[]");
        if actors.is_some() {
            output.push_str("\t[-1, -1, -1]\t[]");
        }
        output.push('\n');
        return;
    };
    world.battle.trace_fire(true);
    let start = world.tick;
    let early = start.saturating_add(LABEL_HORIZON / 2).min(first_end);
    let deadlines = [early, first_end].into_iter()
        .chain(checkpoints.iter().map(|&offset| first_end.saturating_add(offset - LABEL_HORIZON).min(match_end)));
    let mut trace = String::new();
    let mut exchange = Vec::with_capacity(2 + checkpoints.len());
    let mut maneuver = Vec::with_capacity(2 + checkpoints.len());
    let mut actor_frames = Vec::new();
    for (index, deadline) in deadlines.enumerate() {
        let outcome = advance_contact_preview(world, deadline, allied);
        if index != 0 {
            trace.push(',');
        }
        write_checkpoint(&mut trace, world.tick - start, outcome);
        exchange.push(exchange_inputs(world, allied));
        maneuver.push(maneuver_inputs(world, allied));
        if actors.is_some() {
            actor_frames.push(actor_frame(world, allied));
        }
    }
    write!(output, "\t[{trace}]\t{exchange:?}\t{maneuver:?}").unwrap();
    if let Some(actors) = actors {
        let ids = actors.map(|id| id.map_or(-1, |value| value as i64));
        write!(output, "\t{ids:?}\t{actor_frames:?}").unwrap();
    }
    output.push('\n');
}

pub(super) fn recorded_orders(specification: &str) -> [[usize; 3]; 2] {
    let (allied, enemy) = specification.split_once(':').expect("separate Allied and Enemy first orders with ':'");
    [allied, enemy].map(|side| {
        let order: [usize; 3] = side.split(',').map(|value| value.parse().expect("unsigned first-order key"))
            .collect::<Vec<_>>().try_into().expect("first-order key needs three integers");
        assert!(matches!(order, [0, _, 0] | [1, 0, _] | [2, _, _] | CONTINUE)
            || (order[0] == 4 && order[1] < order[2]),
            "recorded first order needs a target, route, joint order, paired route or continue");
        order
    })
}

// Snapshot the measured branch after the tactical order has passed through the
// normal AI phase. The tape then follows the same autonomous continuation.
fn save_replay(dir: &Path, side: &str, action: [usize; 3], tape: Tape) {
    let mut restored = BlastRange::restore(tape.config, &tape.snapshot)
        .expect("restore follow-up replay snapshot");
    restored.set_physics_workers(1);
    restored.set_navigation_workers(1);
    while restored.tick < tape.end {
        restored.step();
    }
    assert_eq!(
        restored.state_hash(), tape.end_hash,
        "{side} {action:?} follow-up replay diverged at tick {}", tape.end,
    );
    let [kind, target, route] = action;
    let path = dir.join(format!("{side}-{kind}-{target}-{route}.rtsr"));
    save_replay_tape(&path, &tape).expect("write verified follow-up replay");
}

pub(super) fn trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    options: Options<'_>,
) -> String {
    let horizon = match options.first {
        FirstOrder::Forecast(settings) => settings.followup_horizon(),
        FirstOrder::Recorded(_) => LABEL_HORIZON,
    };
    let mode = DecisionMode::ExpandedContact;
    let origin = || restore_match(arena, Arc::clone(model), Arc::clone(opponent), allied);
    let mut original = origin();
    let end = original.tick.saturating_add(arena.ticks);
    let first_tick = adaptive_contact(&mut original, end, allied, false, 0);
    let first = first_tick.and_then(|tick| RecordedDecision::record(origin(), model, tick, end, allied, mode).0);
    let side = if allied { "Allied" } else { "Enemy" };
    let mut output = String::new();
    let mut first_key = CONTINUE;
    let mut first_work = [0; 5];
    let mut selected = None;
    match options.first {
        FirstOrder::Forecast(settings) => {
            if let Some(state) = &first {
                let contexts = context::context(&original, state);
                let (choice, work) = forecast::select(&mut original, &origin, state, settings, &contexts);
                first_work = work.as_array();
                if let Some((plan, world)) = choice {
                    first_key = contact_key(plan);
                    original = world;
                    selected = Some(plan);
                }
            }
        }
        FirstOrder::Recorded(key) if key != CONTINUE => {
            let state = first.as_ref().expect("recorded order needs a live first contact");
            let plans = state.contact_options();
            let plan = match key {
                [4, left, right] if plans.contains(&Plan::Move(left)) && plans.contains(&Plan::Move(right)) => {
                    state.paired_moves(&[left, right]).into_iter().next()
                }
                _ => plans.into_iter().find(|&plan| contact_key(plan) == key),
            }.expect("recorded order is missing from this first contact");
            original = apply_contact_plan(origin(), state, plan).expect("recorded first order was rejected");
            first_key = key;
            selected = Some(plan);
        }
        FirstOrder::Recorded(_) => {}
    }
    let first_tick = first_tick.map_or(-1, i64::from);
    let wants_label = |key| options.selected_labels.is_none_or(|selected| selected.contains(&key));
    let needed_parent = |plan| matches!(plan, Plan::Move(id) if options.selected_labels.is_some_and(|selected|
        selected.iter().any(|&[kind, left, right]| kind == 4 && (left == id || right == id))));
    let mut write_row = |tick, action, features: [i64; FEATURE_COUNT], inputs: context::Inputs,
                         mut world: BlastRange, forecast_end: Option<u32>, actors: Option<OrderActors>| {
        if options.features_only || options.phases_only {
            write!(output, "{}\t{side}\t{first_tick}\t{first_key:?}\t{tick}\t{action:?}\t{features:?}\t{inputs:?}", arena.name).unwrap();
            if options.phases_only {
                write_phases(&mut output, &mut world, forecast_end, options.checkpoints, end, allied, actors);
            } else {
                output.push('\n');
            }
        } else {
            let start = world.tick;
            let replay = options.replay_dir.filter(|_| forecast_end.is_some())
                .map(|dir| (dir, world.snapshot(), world.config));
            let early = forecast_end.map(|deadline| advance_contact_preview(&mut world, deadline, allied));
            let score = early.map_or(0.0, |outcome| outcome.score);
            let elapsed = world.tick - start;
            let mut trace = String::new();
            if !options.checkpoints.is_empty() {
                trace.push_str("\t[");
                if let Some(early) = early {
                    write_checkpoint(&mut trace, elapsed, early);
                    for &offset in options.checkpoints {
                        let deadline = (tick as u32).saturating_add(offset).min(end);
                        let later = advance_contact_preview(&mut world, deadline, allied);
                        trace.push(',');
                        write_checkpoint(&mut trace, world.tick - start, later);
                    }
                }
                trace.push(']');
            }
            let world = finish_trial_world(world, end);
            if let Some((dir, snapshot, config)) = replay {
                save_replay(dir, side, action, Tape {
                    snapshot,
                    config,
                    start,
                    end: world.tick,
                    records: Vec::new(),
                    end_hash: world.state_hash(),
                });
            }
            let outcome = assess_match(&world, allied);
            writeln!(output, "{}\t{side}\t{first_tick}\t{first_key:?}\t{first_work:?}\t{tick}\t{action:?}\t{features:?}\t{inputs:?}\t{elapsed}\t{score:.6}\t{}\t{:.6}{trace}",
                     arena.name, outcome.win, outcome.score).unwrap();
        }
    };
    if let Some(state) = first.as_ref().filter(|_| selected.is_some() || options.after_continue) {
        let after_first = || match selected {
            Some(plan) => apply_contact_plan(origin(), state, plan).expect("replay accepted first contact order"),
            None => origin(),
        };
        let earliest = state.frame.tick().saturating_add(options.delay).min(end);
        let mut second_world = after_first();
        advance_contact_preview(&mut second_world, earliest, allied);
        let second = adaptive_contact(&mut second_world, end, allied, false, 0).and_then(|next_tick| {
            RecordedDecision::record(after_first(), model, next_tick, end, allied, mode).0
        });
        if let Some(second) = second {
            let deadline = second.frame.tick();
            let tick = i64::from(deadline);
            let forecast_end = Some(deadline.saturating_add(horizon).min(end));
            let contexts = context::context(&second_world, &second);
            let baseline_actors = options.actor_traces.then_some(NO_ACTORS);
            write_row(tick, CONTINUE, [0; FEATURE_COUNT], [0; context::COUNT], second_world, forecast_end, baseline_actors);
            let mut moves = Vec::new();
            let mut candidates = second.contact_options();
            if options.fixed_routes.is_some() {
                candidates.retain(|plan| matches!(plan, Plan::Move(_)));
                candidates.sort_unstable();
            }
            for candidate in candidates {
                if options.fixed_routes.is_some_and(|limit| moves.len() >= limit) {
                    break;
                }
                let action = contact_key(candidate);
                let requested = wants_label(action);
                if !requested && !needed_parent(candidate) {
                    continue;
                }
                let Some(world) = apply_contact_plan(after_first(), &second, candidate) else { continue; };
                if let Plan::Move(id) = candidate {
                    moves.push(id);
                }
                if requested {
                    let actors = options.actor_traces.then(|| order_actors(&second, candidate));
                    write_row(tick, action, second.features(candidate, deadline), contexts[&action], world, forecast_end, actors);
                }
            }
            if options.fixed_routes.is_some() {
                return output;
            }
            for candidate in second.paired_moves(&moves) {
                let action = contact_key(candidate);
                if !wants_label(action) {
                    continue;
                }
                if let Some(world) = apply_contact_plan(after_first(), &second, candidate) {
                    let actors = options.actor_traces.then(|| order_actors(&second, candidate));
                    write_row(tick, action, [0; FEATURE_COUNT], [0; context::COUNT], world, forecast_end, actors);
                }
            }
            return output;
        }
    }
    write_row(-1, CONTINUE, [0; FEATURE_COUNT], [0; context::COUNT], original, None,
              options.actor_traces.then_some(NO_ACTORS));
    output
}
