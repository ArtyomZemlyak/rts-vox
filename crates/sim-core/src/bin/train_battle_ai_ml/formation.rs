use super::*;
use std::cmp::Reverse;

#[path = "formation_positions.rs"]
mod positions;
#[path = "formation_plan_search.rs"]
mod search;
pub(super) use search::{benchmark_search, probe_replan, probe_search};

const INPUTS: usize = META_INPUTS + 6;
const FEATURE_SCALE: i64 = 127;
const THRESHOLD: i64 = FEATURE_SCALE * 1000;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Strategy {
    Base,
    Focus,
    Left,
    Right,
    Position,
    Quorum,
}

const STRATEGIES: [Strategy; 6] = [
    Strategy::Base,
    Strategy::Focus,
    Strategy::Left,
    Strategy::Right,
    Strategy::Position,
    Strategy::Quorum,
];

impl Strategy {
    fn name(self) -> &'static str {
        ["base", "focus", "left", "right", "position", "quorum"][self as usize]
    }

    fn assigns_positions(self) -> bool {
        matches!(self, Self::Position | Self::Quorum)
    }

    fn side(self) -> Option<i64> {
        match self {
            Self::Left => Some(-1),
            Self::Right => Some(1),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Route {
    actor: usize,
    point: [i32; 2],
    exposed: usize,
    travel: i64,
    shot: bool,
}

struct Plan {
    strategy: Strategy,
    routes: Vec<Route>,
    features: [i8; INPUTS],
    targeting: Targeting,
    move_while_reloading: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Targeting {
    Autonomous,
    AimCommit,
    FirstVolley { actor: usize, target: usize },
    VolleyPair { actors: [usize; 2], target: usize },
    Focus,
    Spread,
    CounterBattery,
    Exposed,
    Coordinated(usize),
}

fn under_shield(world: &BlastRange, unit: &UnitObservation) -> bool {
    world.shields.iter().any(|shield| {
        shield.standing()
            && dist_euclid(unit.position, [shield.at[0], shield.at[2]]) <= i64::from(shield.radius)
    })
}

fn height(range: &BlastRange, unit: &UnitObservation) -> i32 {
    range.units[unit.id].motion.pos[1].to_int_trunc()
}

fn fire_line(
    range: &BlastRange,
    actor: &UnitObservation,
    y: i32,
    target: &UnitObservation,
) -> bool {
    if !actor.in_weapon_reach(target) {
        return false;
    }
    let los = terrain_los_features(
        &range.world,
        actor.position,
        y,
        target.position,
        height(range, target),
    );
    los.los_clear || (actor.kind.artillery() && los.arc_clear)
}

fn flank_route(
    range: &BlastRange,
    observation: &Observation,
    allied: bool,
    side: i64,
) -> Option<Route> {
    let mut routes = Vec::new();
    for actor in observation.units.iter().filter(|unit| {
        unit.allied == allied
            && unit.alive
            && unit.armed
            && unit.can_reposition
            && !unit.kind.artillery()
    }) {
        let enemies = observation
            .units
            .iter()
            .filter(|unit| unit.allied != allied && unit.alive && unit.armed);
        let Some(target) = enemies
            .clone()
            .min_by_key(|unit| (dist_euclid(actor.position, unit.position), unit.id))
        else {
            continue;
        };
        let dx = i64::from(target.position[0]) - i64::from(actor.position[0]);
        let dz = i64::from(target.position[1]) - i64::from(actor.position[1]);
        let distance = (dx * dx + dz * dz).isqrt().max(1);
        let forward = (distance / 4).clamp(48, 260);
        let origin_y = height(range, actor);
        for offset in [144, 216] {
            let point = [
                (i64::from(actor.position[0]) + (dx * forward - dz * offset * side) / distance)
                    as i32,
                (i64::from(actor.position[1]) + (dz * forward + dx * offset * side) / distance)
                    as i32,
            ];
            let interior = (64..observation.size[0] as i32 - 64).contains(&point[0])
                && (64..observation.size[2] as i32 - 64).contains(&point[1]);
            if !interior
                || observation.units.iter().any(|unit| {
                    unit.alive && unit.id != actor.id && dist_euclid(point, unit.position) < 90
                })
            {
                continue;
            }
            let path_height = |part| {
                let at = std::array::from_fn::<_, 2, _>(|axis| {
                    actor.position[axis] + (point[axis] - actor.position[axis]) * part / 3
                });
                ground_top_near(&range.world, at[0], at[1], origin_y)
            };
            if (1..=3).any(|part| (path_height(part) - origin_y).abs() > 16) {
                continue;
            }
            let at = UnitObservation {
                position: point,
                ..*actor
            };
            let shot = enemies
                .clone()
                .any(|enemy| fire_line(range, &at, path_height(3), enemy));
            let exposed = enemies
                .clone()
                .filter(|enemy| {
                    if !enemy.in_weapon_reach(&at) {
                        return false;
                    }
                    let los = terrain_los_features(
                        &range.world,
                        enemy.position,
                        height(range, enemy),
                        point,
                        path_height(3),
                    );
                    los.los_clear || (enemy.kind.artillery() && los.arc_clear)
                })
                .count();
            routes.push(Route {
                actor: actor.id,
                point,
                exposed,
                travel: dist_euclid(actor.position, point),
                shot,
            });
        }
    }
    routes.into_iter().min_by_key(|route| {
        (
            Reverse(route.shot),
            route.exposed,
            route.travel,
            route.actor,
            route.point,
        )
    })
}

fn plans(
    range: &BlastRange,
    observation: &Observation,
    allied: bool,
    ticks: u32,
    position_plans: bool,
) -> Vec<Plan> {
    let contexts = meta_features(range, observation, allied, ticks);
    let ready = positions::ready_shooters(range, observation, allied);
    let enemy_ready = positions::ready_shooters(range, observation, !allied);
    let position_routes = if position_plans {
        positions::position_routes(range, observation, allied, &ready)
    } else {
        Vec::new()
    };
    let own_fire = ready.len().min(4) as i8 * 31;
    let enemy_fire = enemy_ready.len().min(4) as i8 * 31;
    STRATEGIES
        .into_iter()
        .filter_map(|strategy| {
            let routes = if strategy.assigns_positions() {
                if position_routes.is_empty() || position_routes.len() + ready.len() < 2 {
                    return None;
                }
                position_routes.clone()
            } else if let Some(side) = strategy.side() {
                if position_plans {
                    return None;
                }
                vec![flank_route(range, observation, allied, side)?]
            } else {
                Vec::new()
            };
            let count = routes.len().max(1);
            let exposed = (routes.iter().map(|route| route.exposed).sum::<usize>() / count).min(4);
            let travel = routes.iter().map(|route| route.travel).sum::<i64>() / count as i64;
            let coverage = if strategy.assigns_positions() {
                routes.len() as i8 * 31
            } else {
                i8::from(routes.iter().any(|route| route.shot)) * 127
            };
            let mut features = [0; INPUTS];
            features[..META_INPUTS].copy_from_slice(&contexts);
            features[META_INPUTS..].copy_from_slice(&[
                own_fire,
                enemy_fire,
                exposed as i8 * 31,
                (travel / 3).min(127) as i8,
                coverage,
                127,
            ]);
            Some(Plan {
                strategy,
                routes,
                features,
                targeting: Targeting::Focus,
                move_while_reloading: false,
            })
        })
        .collect()
}

#[derive(Default)]
struct Effects {
    ticks: usize,
    attacks: usize,
    moves: usize,
    multi_move_ticks: usize,
    releases: usize,
    orders: Option<AcceptedOrders>,
}

type AcceptedOrders = Vec<(u32, Decision)>;

fn proposed_orders(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    routes: &[Route],
    previous_target: &mut Option<usize>,
    targeting: Targeting,
) -> Vec<Decision> {
    let mut proposals = Vec::new();
    let active = routes.iter().filter(|route| {
        let actor = &observation.units[route.actor];
        actor.alive
            && actor.armed
            && actor.can_reposition
            && dist_euclid(actor.position, route.point) > 40
    });
    for route in active {
        proposals.push(Decision {
            actor: route.actor,
            order: AiOrder::Move(route.point),
        });
    }
    if matches!(
        targeting,
        Targeting::Autonomous
            | Targeting::AimCommit
            | Targeting::FirstVolley { .. }
            | Targeting::VolleyPair { .. }
    ) {
        return proposals;
    }
    let attackers = observation.units.iter().filter(|actor| {
        actor.allied == allied
            && actor.armed
            && actor.alive
            && !proposals.iter().any(|proposal| proposal.actor == actor.id)
    });
    let enemies = observation
        .units
        .iter()
        .filter(|enemy| enemy.allied != allied && enemy.armed && enemy.alive);
    if targeting == Targeting::Spread {
        let mut assigned = BTreeMap::<usize, usize>::new();
        let mut attacks = Vec::new();
        for actor in attackers {
            let target = enemies
                .clone()
                .filter(|target| fire_line(world, actor, height(world, actor), target))
                .min_by_key(|target| {
                    (
                        assigned.get(&target.id).copied().unwrap_or(0),
                        actor.ordered_target != Some(target.id),
                        dist_euclid(actor.position, target.position),
                        target.id,
                    )
                });
            if let Some(target) = target {
                *assigned.entry(target.id).or_default() += 1;
                attacks.push(Decision {
                    actor: actor.id,
                    order: AiOrder::Attack(target.id),
                });
            }
        }
        proposals.extend(attacks);
        return proposals;
    }
    let shooters = |target: &UnitObservation| {
        attackers
            .clone()
            .filter(|actor| fire_line(world, actor, height(world, actor), target))
            .count()
    };
    let focused = enemies
        .map(|enemy| (shooters(enemy), enemy))
        .filter(|(count, _)| *count != 0)
        .max_by_key(|(count, enemy)| {
            let partial = world.units[enemy.id].removed.len();
            let priority = match targeting {
                Targeting::CounterBattery => enemy.kind.artillery(),
                Targeting::Exposed => !under_shield(world, enemy),
                Targeting::Coordinated(id) => enemy.id == id,
                _ => false,
            };
            (
                priority,
                *count,
                *previous_target == Some(enemy.id),
                partial,
                Reverse(enemy.id),
            )
        })
        .map(|(_, enemy)| enemy);
    *previous_target = focused.map(|enemy| enemy.id);
    if let Some(target) = focused {
        let attacks: Vec<_> = attackers
            .filter(|actor| fire_line(world, actor, height(world, actor), target))
            .map(|actor| Decision {
                actor: actor.id,
                order: AiOrder::Attack(target.id),
            })
            .collect();
        proposals.extend(attacks);
    }
    proposals
}

fn apply_phase(
    mut world: BlastRange,
    allied: bool,
    proposals: Vec<Decision>,
    effects: &mut Effects,
) -> BlastRange {
    if proposals.is_empty() {
        world.step();
        return world;
    }
    let tick = world.tick;
    let mut runtime =
        CommandRuntime::new(world, 1, CONTACT_LIMITS).expect("formation command runtime");
    let changes = runtime
        .step_with_tactical_orders(allied, proposals)
        .expect("formation deadline");
    if let Some(orders) = &mut effects.orders {
        orders.extend(changes.iter().map(|&order| (tick, order)));
    }
    effects.ticks += usize::from(!changes.is_empty());
    effects.multi_move_ticks += usize::from(
        changes
            .iter()
            .filter(|edit| matches!(edit.order, AiOrder::Move(_)))
            .count()
            >= 2,
    );
    for edit in changes {
        match edit.order {
            AiOrder::Attack(_) => effects.attacks += 1,
            AiOrder::Move(_) => effects.moves += 1,
            _ => unreachable!("formation orders are tactical"),
        }
    }
    contact_world(runtime)
}

fn continue_aim(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    prior_shots: &mut [u32],
    proposals: &mut Vec<Decision>,
) {
    for actor in observation
        .units
        .iter()
        .filter(|unit| unit.allied == allied && unit.alive && unit.armed)
    {
        let shots = world.battle.actors[actor.id].fired;
        let previous = std::mem::replace(&mut prior_shots[actor.id], shots);
        if shots != previous {
            continue;
        }
        let Some(target) = actor
            .ordered_target
            .and_then(|id| observation.units.get(id))
        else {
            continue;
        };
        let loaded = world
            .battle_reload_until(actor.id)
            .unwrap_or(observation.decision_tick)
            <= observation.decision_tick;
        if target.alive
            && target.armed
            && target.allied != allied
            && (loaded || world.battle_charge(actor.id).is_some())
            && fire_line(world, actor, height(world, actor), target)
        {
            proposals.push(Decision {
                actor: actor.id,
                order: AiOrder::Attack(target.id),
            });
        }
    }
}

fn run_plan(
    world: BlastRange,
    plan: &Plan,
    allied: bool,
    ticks: u32,
    duration: u32,
) -> (MatchOutcome, Effects) {
    let end = world.tick.saturating_add(ticks);
    let cutoff = world.tick.saturating_add(duration).min(end);
    let (world, effects) = run_opening(world, plan, allied, cutoff);
    (finish_contact_world(world, end, allied), effects)
}

fn run_opening(world: BlastRange, plan: &Plan, allied: bool, cutoff: u32) -> (BlastRange, Effects) {
    run_opening_until(world, plan, allied, cutoff, false)
}

fn run_opening_until(
    world: BlastRange,
    plan: &Plan,
    allied: bool,
    cutoff: u32,
    stop_on_fire: bool,
) -> (BlastRange, Effects) {
    run_opening_recording(world, plan, allied, cutoff, stop_on_fire, false)
}

fn run_opening_recording(
    mut world: BlastRange,
    plan: &Plan,
    allied: bool,
    cutoff: u32,
    stop_on_fire: bool,
    record_orders: bool,
) -> (BlastRange, Effects) {
    let mut effects = Effects {
        orders: record_orders.then(Vec::new),
        ..Effects::default()
    };
    if plan.strategy == Strategy::Base && !stop_on_fire {
        while world.tick < cutoff && both_sides_armed(&world) {
            world.step();
        }
        return (world, effects);
    }
    let interval = world.enemy_ai_tuning().decision_ticks;
    let mut previous_target = None;
    let mut decision = world
        .enemy_ai_observation()
        .expect("formation opening")
        .decision_tick;
    let mut routes = plan.routes.clone();
    let mut prior_shots = (plan.targeting == Targeting::AimCommit).then(|| {
        world
            .battle
            .actors
            .iter()
            .map(|actor| actor.fired)
            .collect::<Vec<_>>()
    });
    let attack = |actor, target| {
        Some(Decision {
            actor,
            order: AiOrder::Attack(target),
        })
    };
    let mut first_volley = match plan.targeting {
        Targeting::FirstVolley { actor, target } => [attack(actor, target), None],
        Targeting::VolleyPair { actors, target } => actors.map(|actor| attack(actor, target)),
        _ => [None; 2],
    };
    while decision < cutoff && both_sides_armed(&world) {
        while world.tick < decision && both_sides_armed(&world) {
            world.step();
        }
        if !both_sides_armed(&world) {
            break;
        }
        if stop_on_fire && shots_fired(&world) {
            return (world, effects);
        }
        if plan.strategy == Strategy::Base {
            world.step();
            decision = decision.saturating_add(interval);
            continue;
        }
        let observation = world.enemy_ai_observation().expect("formation decision");
        if plan.move_while_reloading {
            routes.retain(|route| {
                world.battle_reload_until(route.actor).unwrap_or(decision) > decision
            });
        }
        if plan.strategy.assigns_positions() && !routes.is_empty() {
            let target = match plan.targeting {
                Targeting::Coordinated(id) => {
                    if observation.units[id].alive && observation.units[id].armed {
                        Some(id)
                    } else {
                        routes.clear();
                        None
                    }
                }
                _ => None,
            };
            let ready = positions::ready_shooters_for(&world, &observation, allied, target);
            let loaded = ready
                .iter()
                .filter(|&&id| world.battle_reload_until(id).unwrap_or(decision) <= decision)
                .count();
            let armed = observation
                .units
                .iter()
                .filter(|unit| unit.allied == allied && unit.alive && unit.armed)
                .count();
            if plan.strategy == Strategy::Quorum && loaded >= 2 && loaded * 2 >= armed {
                routes.clear();
                effects.releases += 1;
            } else {
                routes.retain(|route| !ready.contains(&route.actor));
            }
        }
        routes
            .retain(|route| dist_euclid(observation.units[route.actor].position, route.point) > 40);
        let mut proposals = proposed_orders(
            &world,
            &observation,
            allied,
            &routes,
            &mut previous_target,
            plan.targeting,
        );
        proposals.extend(first_volley.iter_mut().filter_map(Option::take));
        if let Some(ref mut prior) = prior_shots {
            continue_aim(&world, &observation, allied, prior, &mut proposals);
        }
        world = apply_phase(world, allied, proposals, &mut effects);
        decision = decision.saturating_add(interval);
    }
    while world.tick < cutoff && both_sides_armed(&world) {
        world.step();
    }
    (world, effects)
}

fn shots_fired(world: &BlastRange) -> bool {
    world.battle.actors.iter().any(|actor| actor.fired > 0)
}

fn arenas_and_model(
    args: &[String],
    shift: usize,
    split: Split,
) -> (Vec<SkirmishArena>, Arc<Tuning>, u32) {
    let model_path = args.get(2).expect("formation model RON");
    let (seed, variants) = procedural_budget(args, 4 + shift);
    let duration = args
        .get(6 + shift)
        .expect("formation ticks")
        .parse()
        .expect("unsigned duration");
    let deployment = contact_deployment(args.get(7 + shift));
    let flags = args.get(8 + shift..).unwrap_or_default();
    let mixed = flags.iter().any(|arg| arg == "--mixed-armies");
    let family = flags
        .windows(2)
        .find(|pair| pair[0] == "--family")
        .map(|pair| pair[1].as_str());
    let model = Arc::new(
        Tuning::from_ron(&fs::read_to_string(model_path).expect("read model"))
            .expect("parse model"),
    );
    (
        procedural_arenas_with_rosters(seed, variants, split, deployment, family, mixed),
        model,
        duration,
    )
}

pub(super) fn probe(args: &[String]) {
    let output = args.get(3).expect("formation trials TSV");
    let (arenas, model, duration) = arenas_and_model(args, 0, Split::Train);
    let position_plans = args.iter().skip(8).any(|arg| arg == "--position-plans");
    assert!(model.is_active(), "active ML required for formation trials");
    let rules = Arc::new(Tuning::disabled_zero());
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let rows: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            let opening = restore_match(arena, Arc::clone(&model), Arc::clone(&rules), *allied);
            let observation = opening
                .enemy_ai_observation()
                .expect("formation observation");
            let plans = plans(&opening, &observation, *allied, arena.ticks, position_plans);
            let side = if *allied { "Allied" } else { "Enemy" };
            let mut rows = String::new();
            let mut opening = Some(opening);
            for plan in plans {
                let world = opening.take().unwrap_or_else(|| {
                    restore_match(arena, Arc::clone(&model), Arc::clone(&rules), *allied)
                });
                let (outcome, effects) = run_plan(world, &plan, *allied, arena.ticks, duration);
                write!(
                    rows,
                    "{}\t{side}\t{}\t{:?}\t{}\t{:.3}\t{}\t{}\t{}",
                    arena.name,
                    plan.strategy.name(),
                    plan.features,
                    outcome.win,
                    outcome.score,
                    effects.ticks,
                    effects.attacks,
                    effects.moves,
                )
                .unwrap();
                if position_plans {
                    write!(rows, "\t{}\t{}", effects.multi_move_ticks, effects.releases).unwrap();
                }
                rows.push('\n');
            }
            rows
        })
        .collect();
    let mut report =
        String::from("arena\tside\tstrategy\tfeatures\twin\tscore\tedited_ticks\tattacks\tmoves");
    if position_plans {
        report.push_str("\tmulti_move_ticks\treleases");
    }
    report.push('\n');
    for row in rows {
        report.push_str(&row);
    }
    let count = report.lines().count() - 1;
    fs::write(output, report).expect("write formation trials");
    println!("FORMATION_TRIALS {count} {}", jobs.len());
}

fn choose<'a>(plans: &'a [Plan], fixed: Option<Strategy>, coefficients: &[i32]) -> &'a Plan {
    if let Some(strategy) = fixed {
        return plans
            .iter()
            .find(|plan| plan.strategy == strategy)
            .unwrap_or(&plans[0]);
    }
    plans
        .iter()
        .skip(1)
        .filter_map(|plan| {
            let offset = plan.strategy as usize * INPUTS;
            let score = plan
                .features
                .iter()
                .zip(&coefficients[offset..offset + INPUTS])
                .map(|(&input, &weight)| i64::from(input) * i64::from(weight))
                .sum::<i64>();
            (score >= THRESHOLD).then_some((score, plan))
        })
        .max_by_key(|(score, plan)| (*score, Reverse(plan.strategy)))
        .map_or(&plans[0], |(_, plan)| plan)
}

pub(super) fn benchmark(args: &[String]) {
    let policy = args.get(3).expect("formation strategy or coefficient file");
    let output = args.get(4).expect("formation matches CSV");
    let (arenas, model, duration) = arenas_and_model(args, 1, Split::Holdout);
    let position_plans = args.iter().skip(9).any(|arg| arg == "--position-plans");
    let opening_moves = args
        .iter()
        .skip(9)
        .position(|arg| arg == "--opening-moves")
        .map(|index| {
            let path = args.get(index + 10).expect("opening movement coefficients");
            let coefficients = parse_vec(
                fs::read_to_string(path)
                    .expect("read opening movement coefficients")
                    .trim(),
            );
            assert_eq!(coefficients.len(), CONTACT_LINEAR_FEATURES);
            assert!(coefficients
                .iter()
                .all(|value| (-1_000_000..=1_000_000).contains(value)));
            coefficients
        });
    let opening_rules = args.iter().skip(9).any(|arg| arg == "--opening-rules");
    let rules = Arc::new(Tuning::disabled_zero());
    let fixed = STRATEGIES
        .into_iter()
        .find(|strategy| strategy.name() == policy);
    if let Some(strategy) = fixed {
        assert!(
            strategy == Strategy::Base
                || strategy == Strategy::Focus
                || strategy.assigns_positions() == position_plans,
            "strategy requires the matching formation mode"
        );
    }
    let weights = if fixed.is_none() {
        let weights = parse_vec(
            fs::read_to_string(policy)
                .expect("read formation coefficients")
                .trim(),
        );
        assert_eq!(
            weights.len(),
            INPUTS * if position_plans { STRATEGIES.len() } else { 4 }
        );
        assert!(weights
            .iter()
            .all(|value| (-1_000_000..=1_000_000).contains(value)));
        weights
    } else {
        Vec::new()
    };
    let jobs: Vec<_> = arenas
        .iter()
        .flat_map(|arena| [(arena, true), (arena, false)])
        .collect();
    let results: Vec<_> = jobs
        .par_iter()
        .map(|(arena, allied)| {
            if fixed == Some(Strategy::Base) && opening_moves.is_none() {
                return (
                    eval_match(arena, Arc::clone(&model), Arc::clone(&rules), *allied),
                    Effects::default(),
                    Strategy::Base,
                    false,
                );
            }
            let mut world = restore_match(arena, Arc::clone(&model), Arc::clone(&rules), *allied);
            let observation = world.enemy_ai_observation().expect("formation opening");
            if let Some(coefficients) = opening_moves
                .as_ref()
                .filter(|_| short_opening(&observation, *allied))
            {
                let opening_model = if opening_rules {
                    world.set_battle_ai_ml_overrides(
                        Some(Arc::clone(&rules)),
                        Some(Arc::clone(&rules)),
                    );
                    &rules
                } else {
                    &model
                };
                let (outcome, applied) = contact_policy_world(
                    world,
                    opening_model,
                    coefficients,
                    *allied,
                    60,
                    false,
                    arena.ticks,
                );
                let effects = Effects {
                    ticks: usize::from(applied),
                    moves: usize::from(applied),
                    ..Effects::default()
                };
                return (outcome, effects, Strategy::Base, true);
            }
            let plans = plans(&world, &observation, *allied, arena.ticks, position_plans);
            let plan = choose(&plans, fixed, &weights);
            let (outcome, effects) = run_plan(world, plan, *allied, arena.ticks, duration);
            (outcome, effects, plan.strategy, false)
        })
        .collect();
    let mut counts = [0; STRATEGIES.len()];
    let mut effects = Effects::default();
    let mut opening_counts = [0; 2];
    let mut report = String::from(BATTLE_RESULT_HEADER);
    for ((arena, allied), (outcome, actual, strategy, opening)) in jobs.iter().zip(results) {
        counts[strategy as usize] += 1;
        effects.ticks += actual.ticks;
        effects.attacks += actual.attacks;
        effects.moves += actual.moves;
        effects.multi_move_ticks += actual.multi_move_ticks;
        effects.releases += actual.releases;
        if opening {
            opening_counts[0] += 1;
            opening_counts[1] += actual.moves;
        }
        let side = if *allied { "Allied" } else { "Enemy" };
        append_match_result(&mut report, &arena.name, "HOLDOUT", side, &outcome);
    }
    fs::write(output, report).expect("write formation benchmark");
    println!(
        "FORMATION {} {} {} {} {} {} {}",
        counts[0], counts[1], counts[2], counts[3], effects.ticks, effects.attacks, effects.moves
    );
    if position_plans {
        println!(
            "POSITION_PLANS {} {} {} {}",
            counts[4], counts[5], effects.multi_move_ticks, effects.releases
        );
    }
    if opening_moves.is_some() {
        println!("OPENING_MOVES {} {}", opening_counts[0], opening_counts[1]);
    }
}

fn short_opening(observation: &Observation, allied: bool) -> bool {
    observation.units.iter().any(|actor| {
        actor.alive
            && actor.armed
            && actor.allied == allied
            && observation.units.iter().any(|target| {
                target.alive
                    && target.armed
                    && target.allied != allied
                    && dist_euclid(actor.position, target.position) <= 720
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aim_commit_releases_after_a_shot_or_loss_of_reach() {
        let units = [([420, FLOOR, 490], true), ([690, FLOOR, 490], false)]
            .into_iter()
            .map(|(at, allied)| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at,
                allied,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("aim-commit-test".into(), Split::Holdout, layout, 40);
        let rules = Arc::new(Tuning::disabled_zero());
        let mut world = restore_match(&arena, Arc::clone(&rules), rules, true);
        let mut observation = world.enemy_ai_observation().unwrap();
        observation.units[0].ordered_target = Some(1);
        let mut shots = [0; 2];
        let mut proposals = Vec::new();
        continue_aim(&world, &observation, true, &mut shots, &mut proposals);
        assert_eq!(
            proposals,
            vec![Decision {
                actor: 0,
                order: AiOrder::Attack(1)
            }]
        );

        proposals.clear();
        world.battle.actors[0].fired += 1;
        continue_aim(&world, &observation, true, &mut shots, &mut proposals);
        assert!(proposals.is_empty());
        assert_eq!(shots[0], 1);

        observation.units[1].position = [u16::MAX as i32; 2];
        continue_aim(&world, &observation, true, &mut shots, &mut proposals);
        assert!(proposals.is_empty());
    }

    #[test]
    fn focus_variants_prioritize_reachable_artillery_and_open_targets() {
        let units = [
            (RangeUnitKind::Tank, [420, FLOOR, 490], true),
            (RangeUnitKind::Tank, [680, FLOOR, 350], false),
            (RangeUnitKind::Artillery, [690, FLOOR, 490], false),
            (RangeUnitKind::Tank, [660, FLOOR, 640], false),
        ]
        .into_iter()
        .map(|(kind, at, allied)| RangeUnitDef {
            kind,
            at,
            allied,
            weapon: None,
        })
        .collect();
        let shield = RangeShieldDef {
            at: [680, FLOOR, 350],
            radius: 64,
        };
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![shield]);
        let arena = snapshot_arena("target-focus-test".into(), Split::Holdout, layout, 40);
        let rules = Arc::new(Tuning::disabled_zero());
        let world = restore_match(&arena, Arc::clone(&rules), rules, true);
        let observation = world.enemy_ai_observation().unwrap();
        let target = |mode| {
            let mut last = Some(1);
            let decisions = proposed_orders(&world, &observation, true, &[], &mut last, mode);
            assert_eq!(decisions.len(), 1);
            decisions[0].order
        };
        assert_eq!(target(Targeting::Focus), AiOrder::Attack(1));
        assert_eq!(target(Targeting::CounterBattery), AiOrder::Attack(2));
        assert_eq!(target(Targeting::Exposed), AiOrder::Attack(2));
        assert_eq!(target(Targeting::Coordinated(3)), AiOrder::Attack(3));
    }

    #[test]
    fn flank_role_changes_multiple_deadlines_on_both_sides() {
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
        let arena = snapshot_arena("formation-test".into(), Split::Holdout, layout, 80);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        for allied in [true, false] {
            let world = restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), allied);
            let observation = world.enemy_ai_observation().unwrap();
            let alternatives = plans(&world, &observation, allied, arena.ticks, false);
            let choice = choose(&alternatives, Some(Strategy::Left), &[]);
            assert!(!choice.routes.is_empty());
            let (_, effects) = run_plan(world, choice, allied, arena.ticks, 60);
            assert!(effects.moves >= 2 && effects.ticks >= 2);
        }
    }

    #[test]
    fn positions_preserve_opening_shooters_and_move_two_fighters() {
        let units = [true, false]
            .into_iter()
            .flat_map(|allied| {
                [(1900, 380), (1900, 880), (620, 400), (620, 910)].map(|(x, z)| RangeUnitDef {
                    kind: RangeUnitKind::Tank,
                    at: [if allied { x } else { 4096 - x }, FLOOR, z],
                    allied,
                    weapon: None,
                })
            })
            .collect();
        let layout = base_skirmish_layout([4096, 144, 1280], units, vec![], vec![], vec![]);
        let arena = snapshot_arena("positions-test".into(), Split::Holdout, layout, 60);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        for allied in [true, false] {
            let make_world =
                || restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), allied);
            let world = make_world();
            let observation = world.enemy_ai_observation().unwrap();
            let available = plans(&world, &observation, allied, arena.ticks, true);
            let choice = choose(&available, Some(Strategy::Position), &[]);
            let ready = positions::ready_shooters(&world, &observation, allied);
            assert_eq!(ready.len(), 2);
            let target = observation
                .units
                .iter()
                .rfind(|unit| unit.allied != allied)
                .unwrap();
            let ready_for_target =
                positions::ready_shooters_for(&world, &observation, allied, Some(target.id));
            assert!(ready_for_target.is_empty());
            assert_eq!(choice.routes.len(), 2);
            assert!(choice
                .routes
                .iter()
                .all(|route| !ready.contains(&route.actor)));
            let (_, effects) = run_plan(world, choice, allied, arena.ticks, 40);
            assert!(effects.multi_move_ticks >= 1);
            let choice = choose(&available, Some(Strategy::Quorum), &[]);
            let (_, effects) = run_plan(make_world(), choice, allied, arena.ticks, 40);
            assert_eq!(effects.releases, 1);
            assert_eq!(effects.moves, 0);
        }
    }
}
