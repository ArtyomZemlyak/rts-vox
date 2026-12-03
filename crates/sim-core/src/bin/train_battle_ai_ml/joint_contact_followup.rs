use super::*;

pub(super) const HEADER: &str = concat!(
    "arena\tside\tfirst_tick\tfirst_action\tfirst_work\ttick\taction\tfeatures\tcontext",
    "\tpreview_ticks\tpreview_score\twin\tscore\n",
);
pub(super) const FEATURE_HEADER: &str = "arena\tside\tfirst_tick\tfirst_action\ttick\taction\tfeatures\tcontext\n";
pub(super) const PHASE_HEADER: &str = concat!(
    "arena\tside\tfirst_tick\tfirst_action\ttick\taction\tfeatures\tcontext",
    "\tpreview_trace\texchange\tmaneuver\n",
);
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
) {
    let Some(first_end) = first_end else {
        output.push_str("\t[]\t[]\t[]\n");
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
    for (index, deadline) in deadlines.enumerate() {
        let outcome = advance_contact_preview(world, deadline, allied);
        if index != 0 {
            trace.push(',');
        }
        write_checkpoint(&mut trace, world.tick - start, outcome);
        exchange.push(exchange_inputs(world, allied));
        maneuver.push(maneuver_inputs(world, allied));
    }
    writeln!(output, "\t[{trace}]\t{exchange:?}\t{maneuver:?}").unwrap();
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
                         mut world: BlastRange, forecast_end: Option<u32>| {
        if options.features_only || options.phases_only {
            write!(output, "{}\t{side}\t{first_tick}\t{first_key:?}\t{tick}\t{action:?}\t{features:?}\t{inputs:?}", arena.name).unwrap();
            if options.phases_only {
                write_phases(&mut output, &mut world, forecast_end, options.checkpoints, end, allied);
            } else {
                output.push('\n');
            }
        } else {
            let start = world.tick;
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
            let outcome = finish_trial(world, end, allied);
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
            write_row(tick, CONTINUE, [0; FEATURE_COUNT], [0; context::COUNT], second_world, forecast_end);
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
                    write_row(tick, action, second.features(candidate, deadline), contexts[&action], world, forecast_end);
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
                    write_row(tick, action, [0; FEATURE_COUNT], [0; context::COUNT], world, forecast_end);
                }
            }
            return output;
        }
    }
    write_row(-1, CONTINUE, [0; FEATURE_COUNT], [0; context::COUNT], original, None);
    output
}
