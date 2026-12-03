use super::*;

const HEADER: &str = concat!(
    "arena\tside\topening\tfirst_fire\tdecision\tarm\tfeatures\t",
    "initial_exchange\tpreview\twin\tend_hash\n"
);
const HORIZONS: [u32; 2] = [80, 160];

fn note_fire(world: &BlastRange, fire: &mut Option<u32>) {
    if fire.is_none() && world.battle.actors.iter().any(|a| a.fired != 0) {
        *fire = Some(world.tick);
    }
}

fn opening_prefix(
    league: &MetaLeague,
    arena: &SkirmishArena,
    allied: bool,
    index: usize,
    action: usize,
) -> (BlastRange, u32, Option<u32>, Option<u32>) {
    let stock = &league.packs[0];
    let mut world = restore_match(arena, Arc::clone(stock), Arc::clone(stock), allied);
    let mut rng = Rng::new(league.seed, index as u64);
    let (orders, mut sample) = league.prepare_opening_orders(
        &mut world, arena.ticks, allied, &mut rng, Some(action),
    );
    let end = sample.tick.saturating_add(arena.ticks);
    let mut fire = None;
    world = finish_meta_opening_orders(
        world, league.order_ticks.min(arena.ticks), league.order_ticks, orders, &mut sample,
        Some(&mut |world| note_fire(world, &mut fire)),
    );
    while world.tick < end && both_sides_armed(&world) {
        note_fire(&world, &mut fire);
        if fire.is_some() && world.enemy_ai_observation().is_some_and(|o| o.decision_tick == world.tick) {
            let tick = world.tick;
            return (world, end, fire, Some(tick));
        }
        world.step();
    }
    note_fire(&world, &mut fire);
    (world, end, fire, None)
}

fn trials(league: &MetaLeague, arena: &SkirmishArena, allied: bool, index: usize, action: usize) -> String {
    let (world, end, fire, decision) = opening_prefix(league, arena, allied, index, action);
    let initial_exchange = exchange_inputs(&world, allied);
    let side = if allied { "Allied" } else { "Enemy" };
    let fire = fire.map_or(-1, i64::from);
    let mut output = String::new();
    let mut write_arm = |arm: [usize; 3], features: [i64; FEATURE_COUNT], mut world: BlastRange| {
        let mut preview = Vec::new();
        if let Some(tick) = decision {
            for horizon in HORIZONS {
                let result = advance_contact_preview(&mut world, tick.saturating_add(horizon).min(end), allied);
                preview.push((
                    world.tick - tick, result.win, result.own_armed, result.opp_armed,
                    result.score, exchange_inputs(&world, allied),
                ));
            }
        }
        let world = finish_trial_world(world, end);
        let outcome = assess_match(&world, allied);
        let tick = decision.map_or(-1, i64::from);
        writeln!(
            output, "{}\t{side}\t{action}\t{fire}\t{tick}\t{arm:?}\t{features:?}\t{initial_exchange:?}\t{preview:?}\t{}\t{:016x}",
            arena.name, outcome.win, world.state_hash()
        ).unwrap();
    };
    const CONTINUE: [usize; 3] = [3, 0, 0];
    let Some(tick) = decision else {
        write_arm(CONTINUE, [0; FEATURE_COUNT], world);
        return output;
    };
    let prefix_hash = world.state_hash();
    write_arm(CONTINUE, [0; FEATURE_COUNT], world);
    // Recording a decision uses a diagnostic command runtime. Keep that
    // separate from the uninterrupted control used for the outcome label.
    let replay_prefix = || {
        let (prefix, _, _, replay_tick) = opening_prefix(league, arena, allied, index, action);
        assert_eq!(replay_tick, Some(tick));
        assert_eq!(prefix.state_hash(), prefix_hash, "replay contact prefix");
        prefix
    };
    let action_pack = if action < league.packs.len() { action } else { 1 };
    let (state, _) = RecordedDecision::record(
        replay_prefix(), &league.packs[action_pack], tick, end, allied, DecisionMode::Contact,
    );
    let state = state.expect("contact decision started with both sides armed");
    for candidate in state.standard_contact_options() {
        if !matches!(candidate, Plan::Retarget(_) | Plan::Move(_)) {
            continue;
        }
        // Restoring a mid-fight snapshot can discard derived physics state.
        if let Some(branch) = apply_contact_plan(replay_prefix(), &state, candidate) {
            write_arm(contact_key(candidate), state.features(candidate, tick), branch);
        }
    }
    output
}

pub(in super::super) fn write_meta_contact_trials(
    league: &MetaLeague,
    jobs: &[(&SkirmishArena, bool)],
    path: &str,
    plan: &[Vec<usize>],
) {
    let rows: Vec<_> = jobs.par_iter().zip(plan).enumerate().map(|(index, (&(arena, allied), actions))| {
        assert!(actions.len() <= 1, "contact trials require one forced opening per arena side");
        actions.first().map_or_else(String::new, |&action| trials(league, arena, allied, index, action))
    }).collect();
    let mut output = String::from(HEADER);
    for row in rows {
        output.push_str(&row);
    }
    fs::write(path, output).expect("write contact trial table");
}
