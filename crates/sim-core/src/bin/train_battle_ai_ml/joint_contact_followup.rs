use super::*;

pub(super) const HEADER: &str = concat!(
    "arena\tside\tfirst_tick\tfirst_action\tfirst_work\ttick\taction\tfeatures\tcontext",
    "\tpreview_ticks\tpreview_score\twin\tscore\n",
);
const CONTINUE: [usize; 3] = [3, 0, 0];

pub(super) fn trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    opponent: &Arc<Tuning>,
    allied: bool,
    settings: forecast::Settings<'_>,
    delay: u32,
) -> String {
    let horizon = settings.followup_horizon();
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
    if let Some(state) = &first {
        let contexts = context::context(&original, state);
        let (choice, work) = forecast::select(&mut original, &origin, state, settings, &contexts);
        first_work = work.as_array();
        if let Some((plan, world)) = choice {
            first_key = contact_key(plan);
            original = world;
            selected = Some((state, plan));
        }
    }
    let first_tick = first_tick.map_or(-1, i64::from);
    let mut write_row = |tick, action, features: [i64; FEATURE_COUNT], inputs: context::Inputs,
                         elapsed, score: f64, outcome: MatchOutcome| {
        writeln!(output, "{}\t{side}\t{first_tick}\t{first_key:?}\t{first_work:?}\t{tick}\t{action:?}\t{features:?}\t{inputs:?}\t{elapsed}\t{score:.6}\t{}\t{:.6}",
                 arena.name, outcome.win, outcome.score).unwrap();
    };
    if let Some((state, plan)) = selected {
        let after_first = || apply_contact_plan(origin(), state, plan).expect("replay accepted first contact order");
        let earliest = state.frame.tick().saturating_add(delay).min(end);
        let mut second_world = after_first();
        advance_contact_preview(&mut second_world, earliest, allied);
        let second = adaptive_contact(&mut second_world, end, allied, false, 0).and_then(|next_tick| {
            RecordedDecision::record(after_first(), model, next_tick, end, allied, mode).0
        });
        if let Some(second) = second {
            let deadline = second.frame.tick();
            let tick = i64::from(deadline);
            let forecast_end = deadline.saturating_add(horizon).min(end);
            let contexts = context::context(&second_world, &second);
            let mut measure = |action, features, inputs, mut world: BlastRange| {
                let start = world.tick;
                let preview = advance_contact_preview(&mut world, forecast_end, allied);
                let elapsed = world.tick - start;
                write_row(tick, action, features, inputs, elapsed, preview.score, finish_trial(world, end, allied));
            };
            measure(CONTINUE, [0; FEATURE_COUNT], [0; context::COUNT], second_world);
            let mut moves = Vec::new();
            for candidate in second.contact_options() {
                if let Some(world) = apply_contact_plan(after_first(), &second, candidate) {
                    if let Plan::Move(id) = candidate {
                        moves.push(id);
                    }
                    let action = contact_key(candidate);
                    measure(action, second.features(candidate, deadline), contexts[&action], world);
                }
            }
            for candidate in second.paired_moves(&moves) {
                if let Some(world) = apply_contact_plan(after_first(), &second, candidate) {
                    measure(contact_key(candidate), [0; FEATURE_COUNT], [0; context::COUNT], world);
                }
            }
            return output;
        }
    }
    write_row(-1, CONTINUE, [0; FEATURE_COUNT], [0; context::COUNT], 0, 0.0, finish_trial(original, end, allied));
    output
}
