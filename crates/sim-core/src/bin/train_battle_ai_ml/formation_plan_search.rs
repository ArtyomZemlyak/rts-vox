use super::*;
use positions::PositionProfile;

const INPUTS: usize = 27;
const SHORT_MARGIN: f64 = 12.0;
const MODEL_MARGIN: i64 = 127 * 1000;
const OPENING_FEATURES: [usize; 5] = [0, 10, 11, 12, 15];
const APPROACH_SCORE_OFFSETS: [u32; 4] = [0, 40, 80, 160];
const APPROACH_INPUTS: usize = APPROACH_SCORE_OFFSETS.len() * 2 + INPUTS + 2;

struct Branch {
    name: &'static str,
    plan: Plan,
    opening_policy: Option<(Arc<Tuning>, Arc<Tuning>)>,
}

#[derive(Clone, Copy)]
struct OpeningAlternatives {
    priority_targets: bool,
    screen_plans: bool,
    volley_plans: bool,
    aim_commit: bool,
    opening_pairs: bool,
}

fn opening_branches(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    duration: u32,
    model: &Tuning,
    alternatives: OpeningAlternatives,
) -> Vec<Branch> {
    let mut choices = branches(world, observation, allied, duration);
    if alternatives.priority_targets {
        append_target_branches(&mut choices, world, observation, allied);
    }
    if alternatives.screen_plans {
        append_screen_branches(&mut choices, world, observation, allied);
    }
    if alternatives.volley_plans {
        append_volley_branches(&mut choices, world, observation, allied, model);
    }
    if alternatives.aim_commit {
        append_aim_commit(&mut choices, world, observation, allied);
    }
    if alternatives.opening_pairs {
        append_opening_pairs(&mut choices, world, observation, allied, model);
    }
    choices
}

const NAMES: [&str; 9] = [
    "base", "focus", "left", "right", "spread", "position", "quorum", "pressure", "cover",
];

fn branches(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    ticks: u32,
) -> Vec<Branch> {
    let standard = plans(world, observation, allied, ticks, false);
    let mut result: Vec<_> = standard
        .into_iter()
        .map(|plan| Branch {
            name: plan.strategy.name(),
            plan,
            opening_policy: None,
        })
        .collect();
    let context = result[0].plan.features;
    result.push(Branch {
        name: "spread",
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes: Vec::new(),
            features: context,
            targeting: Targeting::Spread,
            move_while_reloading: false,
        },
    });
    let position_plans = plans(world, observation, allied, ticks, true);
    result.extend(
        position_plans
            .into_iter()
            .filter(|plan| plan.strategy.assigns_positions())
            .map(|plan| Branch {
                name: plan.strategy.name(),
                plan,
                opening_policy: None,
            }),
    );
    let ready = positions::ready_shooters(world, observation, allied);
    for (name, profile, targeting) in [
        (
            "pressure",
            PositionProfile {
                standoffs: [65, 50],
                lateral: 84,
                exposure_cost: 48,
            },
            Targeting::Spread,
        ),
        (
            "cover",
            PositionProfile {
                standoffs: [94, 78],
                lateral: 148,
                exposure_cost: 192,
            },
            Targeting::Focus,
        ),
    ] {
        let routes =
            positions::position_routes_with_profile(world, observation, allied, &ready, profile);
        if routes.is_empty() || routes.len() + ready.len() < 2 {
            continue;
        }
        let repeated = result.iter().any(|branch| {
            branch.plan.strategy == Strategy::Position
                && branch.plan.targeting == targeting
                && branch
                    .plan
                    .routes
                    .iter()
                    .map(|r| (r.actor, r.point))
                    .eq(routes.iter().map(|r| (r.actor, r.point)))
        });
        if !repeated {
            result.push(Branch {
                name,
                opening_policy: None,
                plan: Plan {
                    strategy: Strategy::Position,
                    routes,
                    features: context,
                    targeting,
                    move_while_reloading: false,
                },
            });
        }
    }
    result
}

#[derive(Clone, Copy)]
struct ShortOutcome {
    outcome: MatchOutcome,
    shots: [i64; 2],
    in_sight: [i64; 2],
}

fn summarize(world: &BlastRange, allied: bool) -> ShortOutcome {
    let mut shots = [0; 2];
    for (actor, state) in world.battle.actors.iter().enumerate() {
        shots[usize::from(world.allied(actor) != allied)] += i64::from(state.fired);
    }
    let in_sight = world.enemy_ai_observation().map_or([0; 2], |observation| {
        [
            positions::ready_shooters(world, &observation, allied).len() as i64,
            positions::ready_shooters(world, &observation, !allied).len() as i64,
        ]
    });
    ShortOutcome {
        outcome: assess_match(world, allied),
        shots,
        in_sight,
    }
}

fn quantize(value: f64) -> i32 {
    value.round().clamp(-127.0, 127.0) as i32
}

fn opening_inputs(branch: &Branch) -> [i32; INPUTS] {
    let mut values = [0; INPUTS];
    values[0] = 127;
    values[10] = i32::from(branch.plan.features[10]);
    values[11] = i32::from(branch.plan.features[5]);
    values[12] = i32::from(branch.plan.features[6]);
    values[15] = (branch.plan.routes.len().min(4) * 31) as i32;
    if let Some(index) = NAMES.iter().position(|name| *name == branch.name) {
        values[18 + index] = 127;
    }
    values
}

fn features(
    branch: &Branch,
    short: ShortOutcome,
    control: ShortOutcome,
    effects: &Effects,
) -> [i32; INPUTS] {
    let own = short.outcome;
    let base = control.outcome;
    let mut values = opening_inputs(branch);
    let physical = [
        quantize((own.score - base.score) * 127.0 / 400.0),
        quantize(f64::from(own.own_armed - base.own_armed) * 31.0),
        quantize(f64::from(own.opp_armed - base.opp_armed) * 31.0),
        quantize((own.own_dmg_pct - base.own_dmg_pct) * 127.0),
        quantize((own.opp_dmg_pct - base.opp_dmg_pct) * 127.0),
        ((short.shots[0] - control.shots[0]) * 12).clamp(-127, 127) as i32,
        ((short.shots[1] - control.shots[1]) * 12).clamp(-127, 127) as i32,
        ((short.in_sight[0] - control.in_sight[0]) * 31).clamp(-127, 127) as i32,
        ((short.in_sight[1] - control.in_sight[1]) * 31).clamp(-127, 127) as i32,
    ];
    values[1..10].copy_from_slice(&physical);
    values[13] = (effects.moves.min(8) * 15) as i32;
    values[14] = (effects.attacks.min(8) * 15) as i32;
    values[16] = (effects.multi_move_ticks.min(8) * 15) as i32;
    values[17] = (effects.releases.min(4) * 31) as i32;
    values
}

fn write_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    allied: bool,
    horizon: u32,
    alternatives: OpeningAlternatives,
    score_ticks: &[u32],
) -> String {
    let opening = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let observation = opening
        .enemy_ai_observation()
        .expect("search opening observation");
    let choices = opening_branches(
        &opening,
        &observation,
        allied,
        arena.ticks,
        model,
        alternatives,
    );
    let start = opening.tick;
    let end = start.saturating_add(arena.ticks);
    let cutoff = start.saturating_add(horizon).min(end);
    let mut opening = Some(opening);
    let mut control = None;
    let side = if allied { "Allied" } else { "Enemy" };
    let mut text = String::new();
    for branch in choices {
        let world = opening
            .take()
            .unwrap_or_else(|| restore_match(arena, Arc::clone(model), Arc::clone(rules), allied));
        let (mut world, effects) = run_opening(world, &branch.plan, allied, cutoff);
        let short = summarize(&world, allied);
        let baseline = *control.get_or_insert(short);
        let features = features(&branch, short, baseline, &effects);
        let delta = short.outcome.score - baseline.outcome.score;
        let mut later_scores = Vec::new();
        for &offset in score_ticks {
            let tick = start.saturating_add(offset).min(end);
            advance_forecast(&mut world, tick);
            later_scores.push(assess_match(&world, allied).score);
        }
        let full = finish_contact_world(world, end, allied);
        write!(
            text,
            "{}\t{side}\t{}\t{:?}\t{:.6}\t{:.6}\t{}\t{:.6}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            arena.name,
            branch.name,
            features,
            short.outcome.score,
            delta,
            full.win,
            full.score,
            short.shots[0],
            short.shots[1],
            effects.ticks,
            effects.attacks,
            effects.moves,
            effects.multi_move_ticks,
            effects.releases,
        )
        .unwrap();
        for score in later_scores {
            write!(text, "\t{score:.6}").unwrap();
        }
        text.push('\n');
    }
    text
}

pub(in super::super) fn probe_search(args: &[String]) {
    let output = args.get(3).expect("plan search trials TSV");
    let (arenas, model, horizon) = if args.get(4).is_some_and(|arg| arg == "--lab") {
        let arenas = laboratory_arenas(Some(args.get(5).expect("laboratory scenario ID")));
        assert_eq!(arenas.len(), 1, "unknown AI comparison scenario");
        let model = Arc::new(
            Tuning::from_ron(&fs::read_to_string(&args[2]).expect("read model"))
                .expect("parse model"),
        );
        let horizon = args
            .get(6)
            .expect("forecast ticks")
            .parse()
            .expect("unsigned horizon");
        (arenas, model, horizon)
    } else {
        arenas_and_model(args, 0, Split::Train)
    };
    let alternatives = OpeningAlternatives {
        priority_targets: args[7..].iter().any(|arg| arg == "--priority-targets"),
        screen_plans: args[7..].iter().any(|arg| arg == "--screen-plans"),
        volley_plans: args[7..].iter().any(|arg| arg == "--volley-plans"),
        aim_commit: args[7..].iter().any(|arg| arg == "--aim-commit"),
        opening_pairs: args[7..].iter().any(|arg| arg == "--opening-pairs"),
    };
    let mut score_ticks = args[7..]
        .windows(2)
        .find(|pair| pair[0] == "--score-at")
        .map_or_else(Vec::new, |pair| {
            pair[1]
                .split(',')
                .map(|tick| tick.parse::<u32>().expect("unsigned score tick"))
                .collect()
        });
    score_ticks.sort_unstable();
    score_ticks.dedup();
    assert!(
        score_ticks.iter().all(|&tick| tick > horizon),
        "score ticks must follow the forecast horizon"
    );
    assert!(
        model.is_active() && horizon > 0,
        "plan search requires an active base model and positive horizon"
    );
    let rules = Arc::new(Tuning::disabled_zero());
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            write_trials(
                arena,
                &model,
                &rules,
                *allied,
                horizon,
                alternatives,
                &score_ticks,
            )
        })
        .collect();
    let mut text = String::from(concat!(
        "arena\tside\tplan\tfeatures\tshort_score\tshort_delta\twin\tscore\town_shots\topp_shots",
        "\tedited_ticks\tattacks\tmoves\tmulti_move_ticks\treleases",
    ));
    for tick in &score_ticks {
        write!(text, "\tscore_{tick}").unwrap();
    }
    text.push('\n');
    for row in rows {
        text.push_str(&row);
    }
    let count = text.lines().count() - 1;
    fs::write(output, text).expect("write plan search trials");
    println!("SEARCH_TRIALS {count} {}", jobs.len());
}

enum Ranking {
    Short,
    Model(Vec<i32>),
    Opening(Vec<i32>),
}

#[derive(Clone, Copy)]
struct SearchOptions {
    contact: Option<ContactOptions>,
    settle_blocked_ticks: u32,
    settle_fired_ticks: u32,
    settle_on_abstention: bool,
    rules_opening: bool,
    alternatives: OpeningAlternatives,
}

#[derive(Clone, Copy)]
struct ContactOptions {
    duration: u32,
    on_fire: bool,
    close_only: bool,
    approach_lead: Option<u32>,
    approach_focus: bool,
    approach_weights: Option<[i32; APPROACH_INPUTS]>,
    keep_late: bool,
    compare_opening: Option<u32>,
    joint: bool,
    aim_commit: bool,
}

fn scope_contact(
    mut options: ContactOptions,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) -> ContactOptions {
    if !options.close_only && options.approach_lead.is_none() {
        return options;
    }
    let short = short_opening(observation, allied);
    if short {
        options.approach_lead = None;
    }
    if options.close_only {
        let close = short && !blocked_fire(world, observation, allied);
        options.on_fire &= close;
        options.joint &= close || options.approach_lead.is_some();
    }
    options
}

impl Ranking {
    fn score(&self, delta: f64, inputs: &[i32; INPUTS]) -> Option<f64> {
        match self {
            Self::Short => (delta >= SHORT_MARGIN).then_some(delta),
            Self::Model(weights) | Self::Opening(weights) => {
                let score: i64 = inputs
                    .iter()
                    .zip(weights)
                    .map(|(&input, &weight)| i64::from(input) * i64::from(weight))
                    .sum();
                (score >= MODEL_MARGIN).then_some(score as f64)
            }
        }
    }
}

fn search_match(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    allied: bool,
    horizon: u32,
    ranking: &Ranking,
    options: SearchOptions,
) -> (MatchOutcome, &'static str, Replan) {
    let opening = restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let observation = opening
        .enemy_ai_observation()
        .expect("search opening observation");
    let contact = options
        .contact
        .map(|contact| scope_contact(contact, &opening, &observation, allied));
    let mut choices = opening_branches(
        &opening,
        &observation,
        allied,
        arena.ticks,
        model,
        options.alternatives,
    );
    if options.rules_opening {
        choices.push(Branch {
            name: "rules-opening",
            opening_policy: Some((Arc::clone(rules), Arc::clone(model))),
            plan: Plan {
                strategy: Strategy::Base,
                routes: Vec::new(),
                features: choices[0].plan.features,
                targeting: Targeting::Focus,
                move_while_reloading: false,
            },
        });
    }
    let end = opening.tick.saturating_add(arena.ticks);
    let cutoff = opening.tick.saturating_add(horizon).min(end);
    let score_tick =
        if options.settle_blocked_ticks > 0 && blocked_fire(&opening, &observation, allied) {
            cutoff.saturating_add(options.settle_blocked_ticks).min(end)
        } else {
            cutoff
        };
    let mut origin = || restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let conditional = (options.settle_on_abstention && score_tick > cutoff)
        || (score_tick == cutoff && options.settle_fired_ticks > 0);
    let (mut world, first, effects, score_tick) = if conditional {
        search_with_fallback(
            opening,
            choices,
            allied,
            cutoff,
            score_tick,
            cutoff.saturating_add(options.settle_fired_ticks).min(end),
            &mut origin,
        )
    } else {
        let (world, first, effects) = search_phase(
            opening,
            choices,
            allied,
            cutoff,
            score_tick,
            ranking,
            &mut origin,
        );
        (world, first, effects, score_tick)
    };
    let mut replanned = Replan::default();
    let mut opening_end = world.tick.min(cutoff);
    if let Some(contact) = contact {
        let opening;
        (world, opening) = prepare_replan(
            (world, effects),
            &first,
            allied,
            cutoff,
            contact,
            &mut origin,
        );
        opening_end = opening.executed;
        (world, replanned) = replan(
            world,
            &first,
            allied,
            opening,
            end,
            contact,
            &mut origin,
            model,
        );
        if (contact.keep_late || replanned.opening_decision == "continue")
            && opening_end < cutoff
            && replanned.contact
            && !replanned.changed
        {
            let early_attempt = replanned.tick;
            let decision = replanned.opening_decision;
            let decision_score_tick = replanned.decision_score_tick;
            let stop_gain = replanned.stop_gain;
            let before_fire = replanned.before_fire;
            let forecast_reuses = replanned.forecast_reuses;
            let forecast_ticks_saved = replanned.forecast_ticks_saved;
            (world, replanned, opening_end) = resume_late(
                world,
                &first,
                allied,
                cutoff,
                end,
                contact,
                &mut origin,
                model,
            );
            replanned.deferred_from = early_attempt;
            replanned.opening_decision = decision;
            replanned.decision_score_tick = decision_score_tick;
            replanned.stop_gain = stop_gain;
            replanned.before_fire = before_fire;
            replanned.forecast_reuses = forecast_reuses;
            replanned.forecast_ticks_saved = forecast_ticks_saved;
        }
    }
    replanned.score_tick = score_tick;
    replanned.opening_end = opening_end;
    (
        finish_contact_world(world, end, allied),
        first.name,
        replanned,
    )
}

fn blocked_fire(world: &BlastRange, observation: &Observation, allied: bool) -> bool {
    let mut ground_shooters = 0;
    let mut blocked = 0;
    for actor in observation.units.iter().filter(|actor| {
        actor.allied == allied
            && actor.armed
            && actor.alive
            && actor.can_reposition
            && !actor.kind.artillery()
    }) {
        ground_shooters += 1;
        let reachable = observation.units.iter().filter(|target| {
            target.allied != allied && target.armed && target.alive && actor.in_weapon_reach(target)
        });
        let mut in_range = false;
        let mut clear = false;
        for target in reachable {
            in_range = true;
            if fire_line(world, actor, height(world, actor), target) {
                clear = true;
                break;
            }
        }
        blocked += usize::from(in_range && !clear);
    }
    blocked > 0 && blocked * 2 >= ground_shooters
}

fn append_target_branches(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let foes: Vec<_> = observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.alive && target.armed)
        .collect();
    let batteries = foes.iter().filter(|target| target.kind.artillery()).count();
    let sheltered = foes
        .iter()
        .filter(|target| under_shield(world, target))
        .count();
    let features = choices[0].plan.features;
    for (name, targeting, count) in [
        ("counter-battery", Targeting::CounterBattery, batteries),
        ("exposed-targets", Targeting::Exposed, sheltered),
    ] {
        if count == 0 || count == foes.len() {
            continue;
        }
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features,
                targeting,
                move_while_reloading: false,
            },
        });
    }
}

fn append_screen_branches(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let attack = proposed_orders(
        world,
        observation,
        allied,
        &[],
        &mut None,
        Targeting::Spread,
    );
    if attack.len() < 2 {
        return;
    }
    let lateral = contact_waypoints(world, observation, &attack);
    let range_axis = contact_waypoints_on_axis(world, observation, &attack, true);
    let features = choices[0].plan.features;
    let route = |waypoint: &ContactWaypoint| Route {
        actor: waypoint.actor,
        point: waypoint.point,
        exposed: waypoint.incoming_after,
        travel: dist_euclid(observation.units[waypoint.actor].position, waypoint.point),
        shot: true,
    };
    let branch = |name, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes,
            features,
            targeting: Targeting::Autonomous,
            move_while_reloading: false,
        },
    };
    let shield_entry = |option: &ContactWaypoint| {
        let actor = &observation.units[option.actor];
        let destination = UnitObservation {
            position: option.point,
            ..*actor
        };
        (
            under_shield(world, actor),
            under_shield(world, &destination),
        )
    };
    let shelter = lateral
        .iter()
        .chain(&range_axis)
        .filter_map(|option| {
            let (covered, destination_covered) = shield_entry(option);
            let enters = !covered && destination_covered;
            let reduction = option.incoming.saturating_sub(option.incoming_after);
            let keeps_shelter = !covered || destination_covered;
            (keeps_shelter && option.incoming_after <= option.incoming && (enters || reduction > 0))
                .then_some((
                    (
                        enters,
                        reduction,
                        option.reload,
                        option.friendly_gap,
                        Reverse(option.actor),
                        Reverse(option.point),
                    ),
                    route(option),
                ))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, chosen)| chosen);
    if let Some(chosen) = shelter {
        choices.push(branch("screen-shelter", vec![chosen]));
    }
    let mut spread: Vec<_> = lateral
        .iter()
        .filter_map(|option| {
            let actor = &observation.units[option.actor];
            let gap = observation
                .units
                .iter()
                .filter(|unit| unit.allied == allied && unit.alive && unit.id != actor.id)
                .map(|unit| dist_euclid(actor.position, unit.position))
                .min()
                .unwrap_or(1024);
            let gain = option.friendly_gap - gap;
            let (covered, destination_covered) = shield_entry(option);
            (gain >= 24
                && option.friendly_gap >= 96
                && (!covered || destination_covered)
                && option.incoming_after <= option.incoming)
                .then_some((
                    (
                        gain,
                        option.reload,
                        option.friendly_gap,
                        Reverse(option.actor),
                        Reverse(option.point),
                    ),
                    route(option),
                ))
        })
        .collect();
    spread.sort_by_key(|(key, _)| Reverse(*key));
    if let Some((_, first)) = spread.first().copied() {
        let mut routes = vec![first];
        if attack.len() >= 3 {
            if let Some((_, second)) = spread.iter().find(|(_, other)| {
                other.actor != first.actor && positions::compatible(observation, &first, other)
            }) {
                routes.push(*second);
            }
        }
        if !shelter.is_some_and(|one| {
            routes.len() == 1 && one.actor == first.actor && one.point == first.point
        }) {
            choices.push(branch("screen-spread", routes));
        }
    }
}

fn append_volley_branches(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let standard = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let mut candidates = Vec::new();
    for decision in standard {
        let actor = &observation.units[decision.actor];
        let reload = world
            .battle_reload_until(actor.id)
            .unwrap_or(observation.decision_tick)
            .saturating_sub(observation.decision_tick);
        if !actor.alive || !actor.armed || reload > 40 {
            continue;
        }
        for target in observation
            .units
            .iter()
            .filter(|target| target.allied != allied && target.alive && target.armed)
        {
            if decision.order == AiOrder::Attack(target.id)
                || !fire_line(world, actor, height(world, actor), target)
            {
                continue;
            }
            let turn = turret_turn(world, actor, target);
            candidates.push((
                under_shield(world, target),
                reload,
                turn,
                dist_euclid(actor.position, target.position),
                actor.id,
                target.id,
            ));
        }
    }
    candidates.sort_unstable();
    let mut seen = BTreeSet::new();
    let first_per_actor = candidates
        .into_iter()
        .filter(|candidate| seen.insert(candidate.4));
    let features = choices[0].plan.features;
    for (name, (_, _, _, _, actor, target)) in ["volley-1", "volley-2", "volley-3"]
        .into_iter()
        .zip(first_per_actor)
    {
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features,
                targeting: Targeting::FirstVolley { actor, target },
                move_while_reloading: false,
            },
        });
    }
}

fn turret_turn(world: &BlastRange, actor: &UnitObservation, target: &UnitObservation) -> u32 {
    let dx = i64::from(target.position[0]) - i64::from(actor.position[0]);
    let dz = i64::from(target.position[1]) - i64::from(actor.position[1]);
    let turret = world.battle.actors[actor.id].turret.angle;
    fx::angle::diff(fx::angle::atan2(dz, dx), turret).unsigned_abs()
}

fn append_aim_commit(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let opportunity = observation.units.iter().any(|actor| {
        actor.allied == allied
            && actor.armed
            && actor.alive
            && observation
                .units
                .iter()
                .filter(|target| {
                    target.allied != allied
                        && target.armed
                        && target.alive
                        && fire_line(world, actor, height(world, actor), target)
                })
                .take(2)
                .count()
                == 2
    });
    if opportunity {
        choices.push(Branch {
            name: "aim-commit",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: Vec::new(),
                features: choices[0].plan.features,
                targeting: Targeting::AimCommit,
                move_while_reloading: false,
            },
        });
    }
}

fn run_branch(
    world: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
) -> (BlastRange, Effects) {
    run_branch_until(world, branch, allied, cutoff, false)
}

fn run_branch_until(
    mut world: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
    stop_on_fire: bool,
) -> (BlastRange, Effects) {
    let set_side = |world: &mut BlastRange, policy: &Arc<Tuning>| {
        let policy = Some(Arc::clone(policy));
        if allied {
            world.set_battle_ai_ml_overrides(policy, None);
        } else {
            world.set_battle_ai_ml_overrides(None, policy);
        }
    };
    if let Some((initial, resume)) = &branch.opening_policy {
        set_side(&mut world, initial);
        let (mut world, effects) =
            run_opening_until(world, &branch.plan, allied, cutoff, stop_on_fire);
        set_side(&mut world, resume);
        (world, effects)
    } else {
        run_opening_until(world, &branch.plan, allied, cutoff, stop_on_fire)
    }
}

fn finish_selected_opening(
    world: BlastRange,
    selected: &Branch,
    allied: bool,
    cutoff: u32,
    on_fire: bool,
    origin: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, u32) {
    let world = if on_fire || world.tick > cutoff {
        run_branch_until(origin(), selected, allied, cutoff, on_fire).0
    } else {
        world
    };
    let opening_end = world.tick;
    (world, opening_end)
}

fn search_phase(
    opening: BlastRange,
    choices: Vec<Branch>,
    allied: bool,
    cutoff: u32,
    score_tick: u32,
    ranking: &Ranking,
    fork: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, Branch, Effects) {
    let mut choices = choices.into_iter();
    let base = choices.next().expect("baseline search arm");
    if matches!(ranking, Ranking::Opening(_)) {
        let mut selected = base;
        let mut best_rank = 0.0;
        for branch in choices {
            let score = ranking.score(0.0, &opening_inputs(&branch));
            if let Some(rank) = score.filter(|&score| score > best_rank) {
                selected = branch;
                best_rank = rank;
            }
        }
        let (world, effects) = run_branch(opening, &selected, allied, cutoff);
        return (world, selected, effects);
    }
    let simulate = |world, branch: &Branch| {
        let (mut world, effects) = run_branch(world, branch, allied, cutoff);
        advance_forecast(&mut world, score_tick);
        (world, effects)
    };
    let (mut best, mut best_effects) = simulate(opening, &base);
    let mut best_branch = base;
    let mut best_rank = 0.0;
    let control_score = assess_match(&best, allied).score;
    let control = matches!(ranking, Ranking::Model(_)).then(|| summarize(&best, allied));
    for branch in choices {
        let (world, effects) = simulate(fork(), &branch);
        let delta = assess_match(&world, allied).score - control_score;
        let rank = if let Some(control) = control {
            ranking.score(
                delta,
                &features(&branch, summarize(&world, allied), control, &effects),
            )
        } else {
            ranking.score(delta, &[0; INPUTS])
        };
        if let Some(rank) = rank.filter(|&rank| rank > best_rank) {
            best_rank = rank;
            best_branch = branch;
            best = world;
            best_effects = effects;
        }
    }
    (best, best_branch, best_effects)
}

fn advance_forecast(world: &mut BlastRange, tick: u32) {
    while world.tick < tick && both_sides_armed(world) {
        world.step();
    }
}

fn search_with_fallback(
    opening: BlastRange,
    choices: Vec<Branch>,
    allied: bool,
    cutoff: u32,
    blocked_tick: u32,
    fired_tick: u32,
    fork: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, Branch, Effects, u32) {
    let mut choices = choices.into_iter();
    let base = choices.next().expect("baseline search arm");
    let (mut best, mut best_effects) = run_branch(opening, &base, allied, cutoff);
    let early_score = assess_match(&best, allied).score;
    let fired = fired_tick > cutoff
        && both_sides_armed(&best)
        && best.battle.actors.iter().any(|actor| actor.fired > 0);
    let score_tick = if fired {
        blocked_tick.max(fired_tick)
    } else {
        blocked_tick
    };
    advance_forecast(&mut best, score_tick);
    let later_score = if score_tick > cutoff {
        assess_match(&best, allied).score
    } else {
        early_score
    };
    let mut selected_early = false;
    let mut best_branch = base;
    let mut gain = 0.0;
    for branch in choices {
        let (mut world, effects) = run_branch(fork(), &branch, allied, cutoff);
        let early_gain = assess_match(&world, allied).score - early_score;
        if early_gain >= SHORT_MARGIN {
            if !selected_early || early_gain > gain {
                selected_early = true;
                best = world;
                best_branch = branch;
                best_effects = effects;
                gain = early_gain;
            }
        } else if !selected_early && score_tick > cutoff {
            advance_forecast(&mut world, score_tick);
            let later_gain = assess_match(&world, allied).score - later_score;
            if later_gain >= SHORT_MARGIN && later_gain > gain {
                best = world;
                best_branch = branch;
                best_effects = effects;
                gain = later_gain;
            }
        }
    }
    (
        best,
        best_branch,
        best_effects,
        if selected_early { cutoff } else { score_tick },
    )
}

#[derive(Default)]
struct Replan {
    contact: bool,
    changed: bool,
    rebuilt: bool,
    skipped: bool,
    before_fire: bool,
    forecast_reuses: usize,
    forecast_ticks_saved: u32,
    tick: u32,
    score_tick: u32,
    opening_end: u32,
    deferred_from: u32,
    opening_decision: &'static str,
    decision_score_tick: u32,
    stop_gain: f64,
    selected: &'static str,
    features: [i8; META_INPUTS],
}

fn advance_to_contact(world: &mut BlastRange, end: u32) -> Option<Observation> {
    let wait = world.tick.saturating_add(80).min(end);
    let mut deadline = world.enemy_ai_observation()?.decision_tick;
    while deadline < wait && both_sides_armed(world) {
        while world.tick < deadline && both_sides_armed(world) {
            world.step();
        }
        if both_sides_armed(world) && shots_fired(world) {
            return world.enemy_ai_observation();
        }
        deadline = deadline.saturating_add(world.enemy_ai_tuning().decision_ticks);
    }
    None
}

fn contact_choices(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
    duration: u32,
    contact: ContactOptions,
    before_fire: bool,
) -> Vec<Branch> {
    let mut choices = branches(world, observation, allied, duration);
    if !before_fire {
        choices.retain(|branch| !matches!(branch.plan.strategy, Strategy::Left | Strategy::Right));
    } else if contact.approach_focus {
        append_coordinated_approach(&mut choices, world, observation, allied);
    }
    let orders = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let options = contact_waypoints(world, observation, &orders);
    let dodge = options
        .iter()
        .filter(|route| route.reload >= 20 && route.incoming_after < route.incoming)
        .max_by_key(|route| {
            (
                route.incoming - route.incoming_after,
                route.reload,
                Reverse(route.actor),
                route.step,
            )
        });
    if let Some(option) = dodge {
        choices.push(Branch {
            name: "reload-move",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: vec![Route {
                    actor: option.actor,
                    point: option.point,
                    exposed: option.incoming_after,
                    travel: 96,
                    shot: true,
                }],
                features: [0; super::INPUTS],
                targeting: Targeting::Focus,
                move_while_reloading: true,
            },
        });
    }
    if contact.joint && (!contact.close_only || contact.on_fire || before_fire) {
        append_contact_joint(&mut choices, world, observation, allied, &orders, &options);
    }
    if contact.aim_commit {
        append_aim_commit(&mut choices, world, observation, allied);
    }
    choices
}

fn append_coordinated_approach(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) {
    let profile = PositionProfile {
        standoffs: [73, 56],
        lateral: 104,
        exposure_cost: 112,
    };
    let mut candidates = Vec::new();
    for enemy in observation
        .units
        .iter()
        .filter(|unit| unit.allied != allied && unit.alive && unit.armed)
        .take(4)
    {
        let target = Some(enemy.id);
        let ready = positions::ready_shooters_for(world, observation, allied, target);
        let routes =
            positions::position_routes_for(world, observation, allied, &ready, profile, target);
        let participants = ready.len() + routes.len();
        if routes.is_empty() || participants < 2 {
            continue;
        }
        let exposure = routes.iter().map(|route| route.exposed).sum::<usize>();
        let travel = routes.iter().map(|route| route.travel).max().unwrap_or(0);
        let key = (
            Reverse(participants),
            Reverse(ready.len()),
            exposure,
            travel,
            enemy.id,
        );
        candidates.push((key, enemy.id, routes));
    }
    candidates.sort_by_key(|(key, _, _)| *key);
    let features = choices[0].plan.features;
    for (name, (_, target, routes)) in ["coordinated-approach", "coordinated-approach-alt"]
        .into_iter()
        .zip(candidates)
    {
        choices.push(Branch {
            name,
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Position,
                routes,
                features,
                targeting: Targeting::Coordinated(target),
                move_while_reloading: false,
            },
        });
    }
}

fn append_contact_joint(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    orders: &[Decision],
    waypoints: &[ContactWaypoint],
) {
    let available = available_shooters(world, observation, orders);
    let targets = observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.alive && target.armed);
    let features = choices[0].plan.features;
    let branch = |name, targeting, routes, move_while_reloading| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes,
            features,
            targeting,
            move_while_reloading,
        },
    };

    if let Some((actors, target)) = choose_ready_pair(world, observation, allied, &available) {
        choices.push(branch(
            "paired-volley",
            Targeting::VolleyPair { actors, target },
            Vec::new(),
            false,
        ));
    }

    let shot = targets
        .flat_map(|target| {
            available.iter().filter_map(move |(actor, reload, order)| {
                (*order != AiOrder::Attack(target.id)
                    && fire_line(world, actor, height(world, actor), target))
                .then(|| {
                    (
                        under_shield(world, target),
                        *reload,
                        turret_turn(world, actor, target),
                        actor.id,
                        target.id,
                    )
                })
            })
        })
        .min();
    if let Some((_, _, _, actor, target)) = shot {
        let shelter = waypoints
            .iter()
            .filter(|option| {
                option.actor != actor
                    && option.reload >= 20
                    && option.incoming_after < option.incoming
                    && dist_euclid(option.point, observation.units[actor].position) >= 96
            })
            .max_by_key(|option| {
                (
                    option.incoming - option.incoming_after,
                    option.reload,
                    Reverse(option.actor),
                    Reverse(option.point),
                )
            });
        if let Some(option) = shelter {
            let route = Route {
                actor: option.actor,
                point: option.point,
                exposed: option.incoming_after,
                travel: dist_euclid(observation.units[option.actor].position, option.point),
                shot: true,
            };
            choices.push(branch(
                "cover-volley",
                Targeting::FirstVolley { actor, target },
                vec![route],
                true,
            ));
        }
    }
}

type AvailableShooter<'a> = (&'a UnitObservation, u32, AiOrder);

fn available_shooters<'a>(
    world: &BlastRange,
    observation: &'a Observation,
    orders: &[Decision],
) -> Vec<AvailableShooter<'a>> {
    orders
        .iter()
        .filter_map(|order| {
            let actor = &observation.units[order.actor];
            let reload = world
                .battle_reload_until(actor.id)
                .unwrap_or(observation.decision_tick)
                .saturating_sub(observation.decision_tick);
            (actor.alive && actor.armed && reload <= 20).then_some((actor, reload, order.order))
        })
        .collect()
}

fn choose_ready_pair(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    available: &[AvailableShooter<'_>],
) -> Option<([usize; 2], usize)> {
    observation
        .units
        .iter()
        .filter(|target| target.allied != allied && target.alive && target.armed)
        .filter_map(|target| {
            let mut shooters: Vec<_> = available
                .iter()
                .filter(|(actor, _, _)| fire_line(world, actor, height(world, actor), target))
                .map(|(actor, reload, order)| {
                    (*reload, turret_turn(world, actor, target), actor.id, *order)
                })
                .collect();
            shooters.sort_unstable_by_key(|&(reload, turn, actor, _)| (reload, turn, actor));
            let [a, b, ..] = shooters.as_slice() else {
                return None;
            };
            if [a.3, b.3] == [AiOrder::Attack(target.id); 2] {
                return None;
            }
            Some((
                (
                    under_shield(world, target),
                    a.0.max(b.0),
                    a.1 + b.1,
                    target.id,
                ),
                [a.2, b.2],
            ))
        })
        .min_by_key(|(key, _)| *key)
        .map(|((_, _, _, target), actors)| (actors, target))
}

fn append_opening_pairs(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let orders = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        world.enemy_ai_radii(),
        observation,
        allied,
        model,
    );
    let available = available_shooters(world, observation, &orders);
    let Some((actors, target)) = choose_ready_pair(world, observation, allied, &available) else {
        return;
    };
    let route = choices
        .iter()
        .filter(|branch| branch.plan.strategy.assigns_positions())
        .flat_map(|branch| branch.plan.routes.iter())
        .filter(|route| !actors.contains(&route.actor))
        .min_by_key(|route| (route.exposed, route.travel, route.actor, route.point))
        .copied();
    let features = choices[0].plan.features;
    let branch = |name, strategy, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy,
            routes,
            features,
            targeting: Targeting::VolleyPair { actors, target },
            move_while_reloading: false,
        },
    };
    choices.push(branch("opening-pair", Strategy::Focus, Vec::new()));
    if let Some(route) = route {
        choices.push(branch("opening-pair-move", Strategy::Position, vec![route]));
    } else if let Some(route) = protected_pair_move(world, observation, allied, &orders, actors) {
        choices.push(branch("opening-pair-move", Strategy::Focus, vec![route]));
    }
}

fn protected_pair_move(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    orders: &[Decision],
    shooters: [usize; 2],
) -> Option<Route> {
    contact_waypoints(world, observation, orders)
        .into_iter()
        .filter_map(|option| {
            if shooters.contains(&option.actor) || option.incoming_after > option.incoming {
                return None;
            }
            let unit = observation.units[option.actor];
            let destination = UnitObservation {
                position: option.point,
                ..unit
            };
            let sheltered = under_shield(world, &unit);
            let destination_sheltered = under_shield(world, &destination);
            if sheltered && !destination_sheltered {
                return None;
            }
            let gap = observation
                .units
                .iter()
                .filter(|other| other.alive && other.allied == allied && other.id != unit.id)
                .map(|other| dist_euclid(other.position, unit.position))
                .min()
                .unwrap_or(1024);
            let spacing = option.friendly_gap - gap;
            let cover_gain = !sheltered && destination_sheltered;
            let exposure_reduction = option.incoming - option.incoming_after;
            if !cover_gain && exposure_reduction == 0 && spacing < 24 {
                return None;
            }
            let route = Route {
                actor: option.actor,
                point: option.point,
                exposed: option.incoming_after,
                travel: dist_euclid(unit.position, option.point),
                shot: true,
            };
            Some((
                (
                    cover_gain,
                    exposure_reduction,
                    spacing,
                    Reverse(option.actor),
                    Reverse(option.point),
                ),
                route,
            ))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, chosen)| chosen)
}

struct OpeningWindow {
    executed: u32,
    planned: u32,
    continuation: Option<(BlastRange, Effects)>,
    before_fire: bool,
}

fn prepare_replan(
    (world, effects): (BlastRange, Effects),
    first: &Branch,
    allied: bool,
    cutoff: u32,
    contact: ContactOptions,
    origin: &mut impl FnMut() -> BlastRange,
) -> (BlastRange, OpeningWindow) {
    if let Some(lead) = contact.approach_lead {
        let start = origin();
        let first_deadline = start.enemy_ai_observation().unwrap().decision_tick;
        let interval = start.enemy_ai_tuning().decision_ticks;
        let preview = run_branch_until(start, first, allied, cutoff, true).0;
        if shots_fired(&preview) && preview.tick >= first_deadline {
            let elapsed_deadlines = (preview.tick - first_deadline) / interval;
            let tick = first_deadline + elapsed_deadlines.saturating_sub(lead) * interval;
            let early = run_branch(origin(), first, allied, tick).0;
            if tick < cutoff && both_sides_armed(&early) && !shots_fired(&early) {
                return (
                    early,
                    OpeningWindow {
                        executed: tick,
                        planned: cutoff,
                        continuation: Some((world, effects)),
                        before_fire: true,
                    },
                );
            }
        }
    }
    let (world, executed, continuation) = if contact.on_fire && contact.compare_opening.is_some() {
        let early = run_branch_until(origin(), first, allied, cutoff, true).0;
        let executed = early.tick;
        (early, executed, Some((world, effects)))
    } else {
        let (world, executed) =
            finish_selected_opening(world, first, allied, cutoff, contact.on_fire, origin);
        (world, executed, None)
    };
    (
        world,
        OpeningWindow {
            executed,
            planned: cutoff,
            continuation,
            before_fire: false,
        },
    )
}

fn replan_observation(world: &mut BlastRange, end: u32, before_fire: bool) -> Option<Observation> {
    if before_fire {
        world.enemy_ai_observation()
    } else {
        advance_to_contact(world, end)
    }
}

fn continuation_score_tick(
    tick: u32,
    cutoff: u32,
    planned: u32,
    end: u32,
    contact: ContactOptions,
    before_fire: bool,
) -> Option<u32> {
    contact
        .compare_opening
        .filter(|_| (contact.on_fire || before_fire) && tick < planned)
        .map(|extra| cutoff.max(planned).saturating_add(extra).min(end))
}

fn continued_opening(
    origin: &mut impl FnMut() -> BlastRange,
    first: &Branch,
    allied: bool,
    planned: u32,
    score_tick: u32,
) -> (BlastRange, Effects) {
    let (mut world, effects) = run_branch(origin(), first, allied, planned.min(score_tick));
    advance_forecast(&mut world, score_tick);
    (world, effects)
}

fn base_contact_branch(features: [i8; super::INPUTS]) -> Branch {
    Branch {
        name: "base",
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Base,
            routes: Vec::new(),
            features,
            targeting: Targeting::Focus,
            move_while_reloading: false,
        },
    }
}

struct ApproachTrace {
    scores: [f64; APPROACH_SCORE_OFFSETS.len()],
    fields: [i32; INPUTS],
}

#[derive(Clone, Copy)]
struct ContactForecast {
    short: Option<ShortOutcome>,
    scores: [f64; APPROACH_SCORE_OFFSETS.len()],
    final_score: f64,
    tick: u32,
}

fn approach_scores(
    world: &mut BlastRange,
    allied: bool,
    timing: (u32, u32),
    short_score: f64,
) -> [f64; APPROACH_SCORE_OFFSETS.len()] {
    let (score_tick, end) = timing;
    let mut scores = [short_score; APPROACH_SCORE_OFFSETS.len()];
    for (result, extra) in scores.iter_mut().zip(APPROACH_SCORE_OFFSETS).skip(1) {
        advance_forecast(world, score_tick.saturating_add(extra).min(end));
        *result = assess_match(world, allied).score;
    }
    scores
}

fn contact_forecast(
    world: &mut BlastRange,
    allied: bool,
    score_tick: u32,
    end: u32,
    learned: bool,
) -> ContactForecast {
    advance_forecast(world, score_tick);
    let short = learned.then(|| summarize(world, allied));
    let mut scores = [0.0; APPROACH_SCORE_OFFSETS.len()];
    let final_score = if let Some(short) = short {
        scores = approach_scores(world, allied, (score_tick, end), short.outcome.score);
        scores[scores.len() - 1]
    } else {
        assess_match(world, allied).score
    };
    ContactForecast {
        short,
        scores,
        final_score,
        tick: world.tick,
    }
}

fn contact_rollout(
    start: BlastRange,
    branch: &Branch,
    allied: bool,
    cutoff: u32,
    before_fire: bool,
) -> (BlastRange, Effects) {
    // Alternative branches from one checkpoint use the same autonomous AI.
    // If their accepted overrides match, their subsequent simulation matches.
    if before_fire && branch.opening_policy.is_none() {
        run_opening_recording(start, &branch.plan, allied, cutoff, false, true)
    } else {
        run_branch(start, branch, allied, cutoff)
    }
}

fn approach_rank(
    base: &ApproachTrace,
    candidate: &ApproachTrace,
    tick: u32,
    weights: &[i32; APPROACH_INPUTS],
) -> f64 {
    let deltas: [f64; APPROACH_SCORE_OFFSETS.len()] =
        std::array::from_fn(|i| candidate.scores[i] - base.scores[i]);
    deltas
        .iter()
        .map(|&delta| (delta / 400.0).clamp(-1.5, 1.5))
        .chain(
            deltas
                .iter()
                .map(|&delta| delta.signum() * (delta.abs() / 0.04).ln_1p() / 10.0),
        )
        .chain(
            candidate
                .fields
                .iter()
                .zip(base.fields)
                .map(|(&branch, base)| f64::from(branch - base) / 127.0),
        )
        .chain([1.0, f64::from(tick) / 100.0])
        .zip(weights)
        .map(|(value, &weight)| value * f64::from(weight))
        .sum()
}

fn replan(
    mut world: BlastRange,
    first: &Branch,
    allied: bool,
    opening: OpeningWindow,
    end: u32,
    contact: ContactOptions,
    origin: &mut impl FnMut() -> BlastRange,
    model: &Tuning,
) -> (BlastRange, Replan) {
    let mut stats = Replan::default();
    let Some(observation) = replan_observation(&mut world, end, opening.before_fire) else {
        return (world, stats);
    };
    stats.contact = true;
    stats.before_fire = opening.before_fire;
    let tick = world.tick;
    stats.tick = tick;
    stats.features = meta_features(&world, &observation, allied, end);
    let cutoff = tick.saturating_add(contact.duration).min(end);
    let score_tick = continuation_score_tick(
        tick,
        cutoff,
        opening.planned,
        end,
        contact,
        opening.before_fire,
    );
    let continued = score_tick.map(|score_tick| {
        stats.opening_decision = "continue";
        stats.decision_score_tick = score_tick;
        if let Some((mut preview, effects)) = opening
            .continuation
            .filter(|(preview, _)| preview.tick <= score_tick)
        {
            advance_forecast(&mut preview, score_tick);
            (preview, effects)
        } else {
            continued_opening(origin, first, allied, opening.planned, score_tick)
        }
    });
    let choices = contact_choices(
        &world,
        &observation,
        allied,
        model,
        end,
        contact,
        opening.before_fire,
    );
    let checkpoint = world.snapshot();
    let Some((mut forks, rebuilt)) = verified_contact_forks(&checkpoint, || {
        replay_prefix(origin(), first, allied, opening.executed, tick)
    }) else {
        stats.skipped = true;
        return (world, stats);
    };
    stats.rebuilt = rebuilt;
    if let Some(((mut best, base_effects), score_tick)) = continued.zip(score_tick) {
        let weights = contact
            .approach_weights
            .as_ref()
            .filter(|_| opening.before_fire);
        let control = weights.map(|_| summarize(&best, allied));
        let base_trace = control.map(|control| {
            let last_offset = APPROACH_SCORE_OFFSETS[APPROACH_SCORE_OFFSETS.len() - 1];
            stats.decision_score_tick = score_tick.saturating_add(last_offset).min(end);
            ApproachTrace {
                scores: approach_scores(
                    &mut best,
                    allied,
                    (score_tick, end),
                    control.outcome.score,
                ),
                fields: features(
                    &base_contact_branch(choices[0].plan.features),
                    control,
                    control,
                    &base_effects,
                ),
            }
        });
        let control_score = assess_match(&best, allied).score;
        let mut current = Some(world);
        let mut best_rank = 0.0;
        let mut selected = "continue-opening";
        let mut forecasts: Vec<(AcceptedOrders, ContactForecast)> = Vec::new();
        for mut branch in choices {
            let start = current.take().unwrap_or_else(&mut forks);
            if branch.name == "base" {
                branch.name = "stop-opening";
            }
            let (mut trial, mut effects) =
                contact_rollout(start, &branch, allied, cutoff, opening.before_fire);
            let cached = effects.orders.as_ref().and_then(|orders| {
                forecasts
                    .iter()
                    .find(|(history, _)| history == orders)
                    .map(|(_, forecast)| *forecast)
            });
            let forecast = cached.unwrap_or_else(|| {
                contact_forecast(&mut trial, allied, score_tick, end, weights.is_some())
            });
            if cached.is_none() {
                if let Some(orders) = effects.orders.take() {
                    forecasts.push((orders, forecast));
                }
            }
            let (rank, margin) = if let (Some(base), Some(control), Some(weights)) =
                (&base_trace, control, weights)
            {
                let short = forecast.short.expect("learned contact forecast");
                let trace = ApproachTrace {
                    scores: forecast.scores,
                    fields: features(&branch, short, control, &effects),
                };
                (approach_rank(base, &trace, tick, weights), 600.0)
            } else {
                (forecast.final_score - control_score, SHORT_MARGIN)
            };
            if branch.name == "stop-opening" {
                stats.stop_gain = forecast.final_score - control_score;
            }
            if rank >= margin && rank > best_rank {
                advance_forecast(&mut trial, forecast.tick);
                best_rank = rank;
                best = trial;
                selected = branch.name;
            } else if cached.is_some() && trial.tick < forecast.tick {
                stats.forecast_reuses += 1;
                stats.forecast_ticks_saved += forecast.tick - trial.tick;
            }
        }
        stats.selected = selected;
        stats.changed = selected != "continue-opening";
        stats.opening_decision = match selected {
            "continue-opening" => "continue",
            "stop-opening" => "stop",
            _ => "replace",
        };
        return (best, stats);
    }
    let (world, selected, _) = search_phase(
        world,
        choices,
        allied,
        cutoff,
        cutoff,
        &Ranking::Short,
        &mut forks,
    );
    stats.changed = selected.plan.strategy != Strategy::Base;
    stats.selected = selected.name;
    (world, stats)
}

fn replay_prefix(
    world: BlastRange,
    branch: &Branch,
    allied: bool,
    opening_end: u32,
    tick: u32,
) -> BlastRange {
    let (mut world, _) = run_branch(world, branch, allied, opening_end);
    while world.tick < tick && both_sides_armed(&world) {
        world.step();
    }
    world
}

fn resume_late(
    mut world: BlastRange,
    first: &Branch,
    allied: bool,
    cutoff: u32,
    end: u32,
    contact: ContactOptions,
    origin: &mut impl FnMut() -> BlastRange,
    model: &Tuning,
) -> (BlastRange, Replan, u32) {
    if first.plan.strategy == Strategy::Base
        && first.opening_policy.is_none()
        && world.tick <= cutoff
    {
        advance_forecast(&mut world, cutoff);
    } else {
        world = run_branch(origin(), first, allied, cutoff).0;
    }
    let opening_end = world.tick;
    let later = ContactOptions {
        joint: false,
        ..contact
    };
    let opening = OpeningWindow {
        executed: opening_end,
        planned: cutoff,
        continuation: None,
        before_fire: false,
    };
    let (world, stats) = replan(world, first, allied, opening, end, later, origin, model);
    (world, stats, opening_end)
}

fn verified_contact_forks<'a>(
    checkpoint: &'a [u8],
    mut rebuild: impl FnMut() -> BlastRange + 'a,
) -> Option<(impl FnMut() -> BlastRange + 'a, bool)> {
    let restore = move || {
        BlastRange::restore(config(), checkpoint).map(|mut restored| {
            restored.set_physics_workers(1);
            restored
        })
    };
    let restored = restore().filter(|world| world.snapshot() == checkpoint);
    let rebuilt = restored.is_none();
    let mut initial = Some(if let Some(world) = restored {
        world
    } else {
        let world = rebuild();
        if world.snapshot() != checkpoint {
            return None;
        }
        world
    });
    Some((
        move || {
            initial.take().unwrap_or_else(|| {
                if rebuilt {
                    rebuild()
                } else {
                    restore().expect("verified contact checkpoint")
                }
            })
        },
        rebuilt,
    ))
}

struct ContactTrial {
    short: ShortOutcome,
    later_scores: Vec<f64>,
    full: MatchOutcome,
}

fn write_contact_trials(
    arena: &SkirmishArena,
    model: &Arc<Tuning>,
    rules: &Arc<Tuning>,
    allied: bool,
    horizon: u32,
    contact: ContactOptions,
    score_after: &[u32],
) -> String {
    let mut origin = || restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
    let opening = origin();
    let observation = opening
        .enemy_ai_observation()
        .expect("contact trial opening");
    let contact = scope_contact(contact, &opening, &observation, allied);
    let mut choices = branches(&opening, &observation, allied, arena.ticks);
    if contact.aim_commit {
        append_aim_commit(&mut choices, &opening, &observation, allied);
    }
    let end = opening.tick.saturating_add(arena.ticks);
    let opening_cutoff = opening.tick.saturating_add(horizon).min(end);
    let (world, first, effects) = search_phase(
        opening,
        choices,
        allied,
        opening_cutoff,
        opening_cutoff,
        &Ranking::Short,
        &mut origin,
    );
    let (mut world, mut opening) = prepare_replan(
        (world, effects),
        &first,
        allied,
        opening_cutoff,
        contact,
        &mut origin,
    );
    let opening_end = opening.executed;
    let observation = replan_observation(&mut world, end, opening.before_fire);
    let side = if allied { "Allied" } else { "Enemy" };
    let mut text = String::new();
    let mut branch_set = observation
        .as_ref()
        .map(|obs| {
            contact_choices(
                &world,
                obs,
                allied,
                model,
                end,
                contact,
                opening.before_fire,
            )
        })
        .unwrap_or_else(|| vec![base_contact_branch([0; super::INPUTS])]);
    let tick = world.tick;
    let cutoff = tick.saturating_add(contact.duration).min(end);
    let compared = observation
        .is_some()
        .then(|| {
            continuation_score_tick(
                tick,
                cutoff,
                opening_cutoff,
                end,
                contact,
                opening.before_fire,
            )
        })
        .flatten();
    let score_tick = compared.unwrap_or(cutoff);
    if compared.is_some() {
        branch_set[0].name = "stop-opening";
        branch_set.insert(0, base_contact_branch(branch_set[0].plan.features));
    }
    let checkpoint = world.snapshot();
    let mut forks = (branch_set.len() > 1)
        .then(|| {
            verified_contact_forks(&checkpoint, || {
                replay_prefix(origin(), &first, allied, opening_end, tick)
            })
        })
        .flatten();
    let mut world = Some(world);
    let mut baseline = None;
    let mut trials: Vec<(AcceptedOrders, ContactTrial)> = Vec::new();
    for branch in branch_set {
        let continued = compared.is_some() && branch.name == "base";
        let (mut state, mut effects) = if continued {
            opening
                .continuation
                .take()
                .filter(|(state, _)| state.tick <= score_tick)
                .unwrap_or_else(|| {
                    let mut reference_origin =
                        || restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
                    continued_opening(
                        &mut reference_origin,
                        &first,
                        allied,
                        opening_cutoff,
                        score_tick,
                    )
                })
        } else {
            let state = match world.take() {
                Some(world) => world,
                None => {
                    let Some((fork, _)) = forks.as_mut() else {
                        break;
                    };
                    fork()
                }
            };
            contact_rollout(state, &branch, allied, cutoff, opening.before_fire)
        };
        let saved = effects
            .orders
            .as_ref()
            .and_then(|orders| trials.iter().position(|(history, _)| history == orders));
        let measured = saved.is_none().then(|| {
            advance_forecast(&mut state, score_tick);
            let short = summarize(&state, allied);
            let later_scores = score_after
                .iter()
                .map(|&extra| {
                    advance_forecast(&mut state, score_tick.saturating_add(extra).min(end));
                    assess_match(&state, allied).score
                })
                .collect();
            let terminal = if (contact.keep_late || continued)
                && opening_end < opening_cutoff
                && observation.is_some()
                && branch.name == "base"
            {
                let mut later_origin =
                    || restore_match(arena, Arc::clone(model), Arc::clone(rules), allied);
                resume_late(
                    state,
                    &first,
                    allied,
                    opening_cutoff,
                    end,
                    contact,
                    &mut later_origin,
                    model,
                )
                .0
            } else {
                state
            };
            ContactTrial {
                short,
                later_scores,
                full: finish_contact_world(terminal, end, allied),
            }
        });
        let result = saved.map_or_else(|| measured.as_ref().unwrap(), |index| &trials[index].1);
        let short = result.short;
        let full = result.full;
        let baseline = *baseline.get_or_insert(short);
        let delta = short.outcome.score - baseline.outcome.score;
        let features = features(&branch, short, baseline, &effects);
        write!(
            text,
            "{}\t{side}\t{}\t{:?}\t{:.6}\t{:.6}\t{}\t{:.6}\t{}\t{}\t{tick}\t{}\t{opening_end}\t{}\t{}\t{score_tick}",
            arena.name,
            branch.name,
            features,
            short.outcome.score,
            delta,
            full.win,
            full.score,
            first.name,
            u8::from(observation.is_some()),
            effects.ticks,
            effects.attacks,
            effects.moves,
        )
        .unwrap();
        for later in &result.later_scores {
            write!(text, "\t{later:.6}").unwrap();
        }
        text.push('\n');
        if let (Some(orders), Some(measured)) = (effects.orders.take(), measured) {
            trials.push((orders, measured));
        }
    }
    text
}

pub(in super::super) fn probe_replan(args: &[String]) {
    let output = args.get(3).expect("contact search trials TSV");
    let (arenas, model, horizon) = arenas_and_model(args, 0, Split::Train);
    let flags = args.get(8..).unwrap_or_default();
    let contact = parse_contact_options(flags).expect("contact trial horizon --replan");
    let mut score_after: Vec<u32> = flags
        .windows(2)
        .find(|pair| pair[0] == "--score-after")
        .map_or_else(Vec::new, |pair| {
            pair[1]
                .split(',')
                .map(|value| value.parse().expect("score offsets"))
                .collect()
        });
    score_after.sort_unstable();
    score_after.dedup();
    assert!(model.is_active() && horizon > 0);
    let rules = Arc::new(Tuning::disabled_zero());
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            write_contact_trials(
                arena,
                &model,
                &rules,
                *allied,
                horizon,
                contact,
                &score_after,
            )
        })
        .collect();
    let mut report = String::from("arena\tside\tplan\tfeatures\tshort_score\tshort_delta\twin\tscore\topening\tcontact\tphase_tick\tedited_ticks\topening_end\tattacks\tmoves\tscore_at");
    for offset in score_after {
        write!(report, "\tscore_after_{offset}").unwrap();
    }
    report.push('\n');
    for row in rows {
        report.push_str(&row);
    }
    let count = report.lines().count() - 1;
    fs::write(output, report).expect("write contact trial report");
    println!("CONTACT_TRIALS {count} {}", jobs.len());
}

fn parse_contact_options(flags: &[String]) -> Option<ContactOptions> {
    let duration = flags
        .windows(2)
        .find(|pair| pair[0] == "--replan")
        .map(|pair| pair[1].parse::<u32>().expect("second forecast ticks"));
    let close_only = flags.iter().any(|arg| arg == "--replan-close-fire");
    let on_fire = close_only || flags.iter().any(|arg| arg == "--replan-on-fire");
    let approach_lead: Option<u32> = flags
        .windows(2)
        .find(|pair| pair[0] == "--replan-lead")
        .map(|pair| pair[1].parse().expect("lead in decision intervals"));
    let approach_focus = flags.iter().any(|arg| arg == "--approach-focus");
    let approach_weights = flags
        .windows(2)
        .find(|pair| pair[0] == "--approach-weights")
        .map(|pair| {
            let text = fs::read_to_string(&pair[1]).expect("read approach weights");
            let weights = parse_vec(text.trim());
            assert!(weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w)));
            <[i32; APPROACH_INPUTS]>::try_from(weights).expect("37 approach coefficients")
        });
    let keep_late = flags.iter().any(|arg| arg == "--keep-late-on-abstention");
    let compare_opening = flags
        .windows(2)
        .find(|pair| pair[0] == "--compare-opening")
        .map(|pair| pair[1].parse::<u32>().expect("comparison forecast ticks"));
    let joint = flags.iter().any(|arg| arg == "--contact-joint");
    let aim_commit = flags.iter().any(|arg| arg == "--aim-commit");
    assert!(
        duration.is_none_or(|ticks| ticks > 0),
        "positive second forecast ticks required"
    );
    assert!(
        duration.is_some() || !(on_fire || joint || approach_lead.is_some()),
        "additional contact modes require --replan"
    );
    assert!(
        !(keep_late || compare_opening.is_some()) || on_fire || approach_lead.is_some(),
        "opening continuation requires a first-fire mode"
    );
    assert!(
        approach_lead.is_none_or(|lead| lead > 0)
            && (approach_lead.is_none() || compare_opening.is_some()),
        "positive --replan-lead and --compare-opening required for planning before first fire"
    );
    assert!(
        !approach_focus || approach_lead.is_some(),
        "--approach-focus requires --replan-lead"
    );
    assert!(
        approach_weights.is_none() || (approach_lead.is_some() && compare_opening == Some(0)),
        "--approach-weights requires --replan-lead and --compare-opening 0"
    );
    duration.map(|duration| ContactOptions {
        duration,
        on_fire,
        close_only,
        approach_lead,
        approach_focus,
        approach_weights,
        keep_late,
        compare_opening,
        joint,
        aim_commit,
    })
}

pub(in super::super) fn benchmark_search(args: &[String]) {
    let policy = args.get(3).expect("short or plan search coefficients");
    let output = args.get(4).expect("plan search CSV");
    let (arenas, model, horizon, start_flags) = if matches!(
        args.get(5).map(String::as_str),
        Some("--laboratory" | "--arc-variants")
    ) {
        let path = args.get(2).expect("laboratory model RON");
        let (arenas, horizon_arg) = if args[5] == "--arc-variants" {
            let (seed, variants) = procedural_budget(args, 6);
            (arc_variants(seed, variants), 8)
        } else {
            (laboratory_arenas(None), 6)
        };
        let horizon = args
            .get(horizon_arg)
            .expect("laboratory forecast ticks")
            .parse()
            .expect("unsigned horizon");
        let model = Arc::new(
            Tuning::from_ron(&fs::read_to_string(path).expect("read model")).expect("parse model"),
        );
        (arenas, model, horizon, horizon_arg + 1)
    } else {
        let (arenas, model, horizon) = arenas_and_model(args, 1, Split::Holdout);
        (arenas, model, horizon, 9)
    };
    assert!(model.is_active() && horizon > 0);
    let flags = args.get(start_flags..).unwrap_or_default();
    let opening_only = flags.iter().any(|arg| arg == "--opening-only");
    let contact = parse_contact_options(flags);
    let options = SearchOptions {
        contact,
        settle_blocked_ticks: flags
            .windows(2)
            .find(|pair| pair[0] == "--settle-blocked")
            .map_or(0, |pair| pair[1].parse().expect("blocked forecast ticks")),
        settle_fired_ticks: flags
            .windows(2)
            .find(|pair| pair[0] == "--settle-fired")
            .map_or(0, |pair| pair[1].parse().expect("contact forecast ticks")),
        settle_on_abstention: flags.iter().any(|arg| arg == "--settle-on-abstention"),
        rules_opening: flags.iter().any(|arg| arg == "--rules-opening"),
        alternatives: OpeningAlternatives {
            priority_targets: flags.iter().any(|arg| arg == "--priority-targets"),
            screen_plans: flags.iter().any(|arg| arg == "--screen-plans"),
            volley_plans: flags.iter().any(|arg| arg == "--volley-plans"),
            aim_commit: flags.iter().any(|arg| arg == "--aim-commit"),
            opening_pairs: flags.iter().any(|arg| arg == "--opening-pairs"),
        },
    };
    let phase_report = flags
        .windows(2)
        .find(|pair| pair[0] == "--phase-report")
        .map(|pair| &pair[1]);
    assert!(
        policy == "short"
            || (contact.is_none()
                && options.settle_blocked_ticks == 0
                && options.settle_fired_ticks == 0
                && !options.rules_opening
                && !options.alternatives.priority_targets
                && !options.alternatives.screen_plans
                && !options.alternatives.volley_plans
                && !options.alternatives.aim_commit
                && !options.alternatives.opening_pairs),
        "additional searches require short ranking"
    );
    assert!(
        !options.settle_on_abstention || options.settle_blocked_ticks > 0,
        "settling after abstention requires --settle-blocked"
    );
    let ranking = if policy == "short" {
        assert!(!opening_only, "opening-only ranking requires coefficients");
        Ranking::Short
    } else {
        let weights = parse_vec(
            fs::read_to_string(policy)
                .expect("read plan search weights")
                .trim(),
        );
        assert!(
            weights.len() == INPUTS && weights.iter().all(|w| (-1_000_000..=1_000_000).contains(w))
        );
        if opening_only {
            assert!(
                weights.iter().enumerate().all(|(i, &weight)| {
                    weight == 0 || i >= 18 || OPENING_FEATURES.contains(&i)
                }),
                "opening-only coefficients require observable inputs"
            );
            Ranking::Opening(weights)
        } else {
            Ranking::Model(weights)
        }
    };
    let rules = Arc::new(Tuning::disabled_zero());
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let results: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            search_match(arena, &model, &rules, *allied, horizon, &ranking, options)
        })
        .collect();
    let mut text = String::from(BATTLE_RESULT_HEADER);
    let mut selected = BTreeMap::<&str, usize>::new();
    let mut replans = [0; 4];
    let mut phases = String::new();
    let report_lead = contact.is_some_and(|options| options.approach_lead.is_some());
    if phase_report.is_some() {
        phases.push_str(
            "arena\tside\topening\tcontact\tphase_tick\tphase_plan\tfeatures\trebuilt\tskipped\tscore_tick\topening_end\tdeferred_from\topening_decision\tdecision_score_tick\tstop_gain",
        );
        if report_lead {
            phases.push_str("\tbefore_fire\tforecast_reuses\tforecast_ticks_saved");
        }
        phases.push('\n');
    }
    for ((arena, allied), (result, branch, replan)) in jobs.iter().zip(results) {
        *selected.entry(branch).or_default() += 1;
        replans[0] += usize::from(replan.contact);
        replans[1] += usize::from(replan.changed);
        replans[2] += usize::from(replan.rebuilt);
        replans[3] += usize::from(replan.skipped);
        let side = if *allied { "Allied" } else { "Enemy" };
        if phase_report.is_some() {
            write!(
                phases,
                "{}\t{side}\t{branch}\t{}\t{}\t{}\t{:?}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.6}",
                arena.name,
                u8::from(replan.contact),
                replan.tick,
                replan.selected,
                replan.features,
                u8::from(replan.rebuilt),
                u8::from(replan.skipped),
                replan.score_tick,
                replan.opening_end,
                replan.deferred_from,
                replan.opening_decision,
                replan.decision_score_tick,
                replan.stop_gain,
            )
            .unwrap();
            if report_lead {
                write!(
                    phases,
                    "\t{}\t{}\t{}",
                    u8::from(replan.before_fire),
                    replan.forecast_reuses,
                    replan.forecast_ticks_saved
                )
                .unwrap();
            }
            phases.push('\n');
        }
        append_match_result(&mut text, &arena.name, "HOLDOUT", side, &result);
    }
    fs::write(output, text).expect("write plan search CSV");
    if let Some(path) = phase_report {
        fs::write(path, phases).expect("write plan search phases");
    }
    print!("SEARCH_MATCHES {}", jobs.len());
    for (name, count) in selected {
        print!(" {name}:{count}");
    }
    println!();
    if contact.is_some() {
        println!(
            "SEARCH_REPLAN {} {} {} {}",
            replans[0], replans[1], replans[2], replans[3]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_fire_stops_before_orders_and_replays_the_same_checkpoint() {
        let units = [true, false]
            .into_iter()
            .flat_map(|allied| {
                [370, 625].map(move |z| RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [if allied { 420 } else { 720 }, FLOOR, z],
                    allied,
                    weapon: None,
                })
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("first-fire-test".into(), Split::Holdout, layout, 160);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let origin = || restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), true);
        let start = origin();
        let observation = start.enemy_ai_observation().unwrap();
        let close_mode = ContactOptions {
            duration: 100,
            on_fire: true,
            close_only: true,
            approach_lead: None,
            approach_focus: false,
            approach_weights: None,
            keep_late: false,
            compare_opening: None,
            joint: true,
            aim_commit: false,
        };
        let near = scope_contact(close_mode, &start, &observation, true);
        assert!(near.on_fire && near.joint);
        let mut distant = observation.clone();
        for unit in distant.units.iter_mut().filter(|unit| !unit.allied) {
            unit.position[0] += 2048;
        }
        let distant = scope_contact(close_mode, &start, &distant, true);
        assert!(!distant.on_fire && !distant.joint);
        let choices = branches(&start, &observation, true, arena.ticks);
        for name in ["base", "focus"] {
            let branch = choices.iter().find(|branch| branch.name == name).unwrap();
            let (mut preview, _) = run_branch_until(origin(), branch, true, 120, true);
            let tick = preview.tick;
            assert!(tick < 120 && tick > start.tick && shots_fired(&preview));
            assert_eq!(
                advance_to_contact(&mut preview, 160).unwrap().decision_tick,
                tick
            );
            let previous = tick.saturating_sub(preview.enemy_ai_tuning().decision_ticks);
            assert!(!shots_fired(
                &run_branch(origin(), branch, true, previous).0
            ));
            assert!(
                replay_prefix(origin(), branch, true, tick, tick).snapshot() == preview.snapshot()
            );
            let contact = ContactOptions {
                approach_lead: Some(1),
                compare_opening: Some(80),
                ..distant
            };
            let full = run_branch(origin(), branch, true, 120);
            let mut clone_origin = origin;
            let (mut early, opening) =
                prepare_replan(full, branch, true, 120, contact, &mut clone_origin);
            assert!(opening.before_fire);
            assert!(opening.continuation.is_some());
            assert_eq!(opening.executed, previous);
            assert_eq!(
                replan_observation(&mut early, 160, opening.before_fire)
                    .unwrap()
                    .decision_tick,
                previous
            );
            assert!(early.snapshot() == run_branch(origin(), branch, true, previous).0.snapshot());
        }
    }

    #[test]
    fn volley_alternative_changes_only_the_first_deadline() {
        let units = [
            ([420, FLOOR, 420], true),
            ([685, FLOOR, 410], false),
            ([680, FLOOR, 570], false),
        ]
        .into_iter()
        .map(|(at, allied)| RangeUnitDef {
            kind: RangeUnitKind::Tank,
            at,
            allied,
            weapon: None,
        })
        .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("volley-opening-test".into(), Split::Holdout, layout, 80);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let world = restore_match(&arena, Arc::clone(&model), rules, true);
        let observation = world.enemy_ai_observation().unwrap();
        let mut choices = branches(&world, &observation, true, arena.ticks);
        append_volley_branches(&mut choices, &world, &observation, true, &model);
        let candidate = choices
            .iter()
            .find(|branch| branch.name == "volley-1")
            .unwrap();
        let (_, effects) = run_branch(world, candidate, true, 60);
        assert_eq!((effects.ticks, effects.attacks, effects.moves), (1, 1, 0));
    }

    #[test]
    fn rules_opening_restores_the_model_and_can_be_replayed() {
        let units = [true, false]
            .into_iter()
            .map(|allied| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [if allied { 420 } else { 680 }, FLOOR, 490],
                allied,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("rules-opening-test".into(), Split::Holdout, layout, 60);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let branch = Branch {
            name: "rules-opening",
            opening_policy: Some((Arc::clone(&rules), Arc::clone(&model))),
            plan: Plan {
                strategy: Strategy::Base,
                routes: Vec::new(),
                features: [0; super::super::INPUTS],
                targeting: Targeting::Focus,
                move_while_reloading: false,
            },
        };
        for allied in [true, false] {
            let origin = || restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), allied);
            let mut reference =
                restore_match(&arena, Arc::clone(&rules), Arc::clone(&rules), allied);
            let cutoff = reference.tick + 40;
            while reference.tick < cutoff && both_sides_armed(&reference) {
                reference.step();
            }
            if allied {
                reference.set_battle_ai_ml_overrides(Some(Arc::clone(&model)), None);
            } else {
                reference.set_battle_ai_ml_overrides(None, Some(Arc::clone(&model)));
            }
            let (mut preview, _) = run_branch(origin(), &branch, allied, cutoff);
            assert!(reference.snapshot() == preview.snapshot());
            reference.step();
            preview.step();
            assert!(reference.snapshot() == preview.snapshot());
            let checkpoint = preview.snapshot();
            let (mut forks, rebuilt) = verified_contact_forks(&checkpoint, || {
                replay_prefix(origin(), &branch, allied, cutoff, preview.tick)
            })
            .expect("branch checkpoint");
            assert!(!rebuilt);
            assert!(forks().snapshot() == checkpoint);
            assert!(forks().snapshot() == checkpoint);
        }
    }
}
