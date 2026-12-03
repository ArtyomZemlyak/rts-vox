use super::*;
use sim_core::battle_ai_ml::build_target_features;
use sim_core::blast::battle::Weapon;

struct Shot {
    target: usize,
    utility: [i64; 4],
    impact: i64,
}

struct Shooter {
    actor: usize,
    ordinary: AiOrder,
    shots: Vec<Shot>,
}

struct Enemy<'a> {
    unit: &'a UnitObservation,
    urgency: i64,
    capacity: i64,
}

fn clear(world: &BlastRange, actor: &UnitObservation, target: &UnitObservation) -> bool {
    positions::firing_lane(
        world,
        actor,
        height(world, actor),
        target,
        height(world, target),
        true,
    )
}

fn projectile_impact(world: &BlastRange, actor: usize) -> i64 {
    match world.battle_weapon(actor) {
        Some(Weapon::MachineGun) => 1,
        Some(Weapon::Laser | Weapon::Lightning | Weapon::Siege | Weapon::Nuclear) => 3,
        _ => 2,
    }
}

type Salvo = [Option<(usize, usize)>; 4];

fn rank_assignment(
    shooters: &[Shooter],
    enemies: &[Enemy<'_>],
    chosen: &[usize],
) -> ((i64, usize), Salvo) {
    let mut assignments = [None; 4];
    let mut score = 0;
    let mut retained = 0;
    let selected = |index: usize| &shooters[index].shots[chosen[index]];
    for (index, shooter) in shooters.iter().enumerate() {
        let shot = selected(index);
        let enemy = &enemies[shot.target];
        let same_target = |&other: &usize| selected(other).target == shot.target;
        let peers = (0..shooters.len()).filter(same_target).count() - 1;
        if !(0..index).any(|other| same_target(&other)) {
            let impact = (0..shooters.len())
                .filter(same_target)
                .map(|other| selected(other).impact)
                .sum::<i64>();
            score += enemy.urgency * impact.min(enemy.capacity);
        }
        assignments[index] = Some((shooter.actor, enemy.unit.id));
        score += shot.utility[peers];
        retained += usize::from(shooter.ordinary == AiOrder::Attack(enemy.unit.id));
    }
    ((score, retained), assignments)
}

fn best_assignment(shooters: &[Shooter], enemies: &[Enemy<'_>]) -> Salvo {
    fn visit(
        shooters: &[Shooter],
        enemies: &[Enemy<'_>],
        chosen: &mut Vec<usize>,
        best: &mut Option<((i64, usize), Salvo)>,
    ) {
        if let Some(shooter) = shooters.get(chosen.len()) {
            for index in 0..shooter.shots.len() {
                chosen.push(index);
                visit(shooters, enemies, chosen, best);
                chosen.pop();
            }
            return;
        }
        let (rank, assignments) = rank_assignment(shooters, enemies, chosen);
        if best.as_ref().is_none_or(|(key, _)| rank > *key) {
            *best = Some((rank, assignments));
        }
    }

    let mut best = None;
    visit(
        shooters,
        enemies,
        &mut Vec::with_capacity(shooters.len()),
        &mut best,
    );
    best.expect("salvo assignment").1
}

pub(super) fn append_assignment_sweep(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let Some(PreparedSalvo {
        own,
        enemies,
        shooters,
    }) = prepare(world, observation, allied, model, &[])
    else {
        return;
    };
    if shooters.is_empty() {
        return;
    }
    let mut ranked = Vec::new();
    let pair = &shooters[shooters.len().saturating_sub(2)..];
    if let [first, second] = pair {
        for a in 0..first.shots.len() {
            for b in 0..second.shots.len() {
                let (rank, assignment) = rank_assignment(pair, &enemies, &[a, b]);
                if rank.1 < pair.len() {
                    ranked.push((Reverse(rank), a, b, assignment));
                }
            }
        }
    }
    ranked.sort_unstable();
    let features = choices[0].plan.features;
    let branch = |name, strategy, assignment, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy,
            routes,
            features,
            targeting: Targeting::ScreenedSalvo(assignment),
            move_while_reloading: false,
        },
    };
    for (name, (_, _, _, assignment)) in context::ASSIGNMENT_NAMES
        .iter()
        .copied()
        .zip(ranked.iter().copied())
    {
        choices.push(branch(name, Strategy::Focus, assignment, Vec::new()));
    }
    for (name, (_, _, _, assignment)) in context::SUSTAIN_NAMES.iter().copied().zip(ranked) {
        let mut plan = branch(name, Strategy::Focus, assignment, Vec::new());
        plan.plan.targeting = Targeting::SustainedSalvo(assignment);
        choices.push(plan);
    }

    let ordinary = shooters
        .iter()
        .map(|shooter| Decision {
            actor: shooter.actor,
            order: shooter.ordinary,
        })
        .collect::<Vec<_>>();
    let waypoints = contact_waypoints(world, observation, &ordinary);
    let mut maneuvers = Vec::new();
    for mover in own.into_iter().filter(|unit| unit.can_reposition) {
        let routes = choices
            .iter()
            .filter(|branch| {
                matches!(
                    branch.name,
                    "left" | "right" | "cover" | "pressure" | "position"
                )
            })
            .flat_map(|branch| branch.plan.routes.iter().copied())
            .filter(|route| route.actor == mover.id);
        let lateral = waypoints
            .iter()
            .filter(|waypoint| {
                waypoint.actor == mover.id && waypoint.incoming_after <= waypoint.incoming
            })
            .map(|waypoint| Route {
                actor: waypoint.actor,
                point: waypoint.point,
                exposed: waypoint.incoming_after,
                travel: dist_euclid(observation.units[waypoint.actor].position, waypoint.point),
                shot: false,
            });
        let mut routes = routes.chain(lateral).collect::<Vec<_>>();
        routes.sort_unstable_by_key(|route| (route.point, route.exposed, route.travel));
        routes.dedup_by_key(|route| route.point);
        routes.sort_unstable_by_key(|route| (route.exposed, route.travel, route.point));
        if routes.is_empty() {
            continue;
        }
        let mut cover_shots = shooters
            .iter()
            .filter(|shooter| shooter.actor != mover.id)
            .flat_map(|shooter| {
                shooter.shots.iter().map(|shot| {
                    let enemy = &enemies[shot.target];
                    let confidence = shot.utility[0] + enemy.urgency * shot.impact;
                    (Reverse(confidence), shooter.actor, enemy.unit.id)
                })
            })
            .collect::<Vec<_>>();
        cover_shots.sort_unstable();
        for route in routes.into_iter().take(2) {
            for &(confidence, covering, target) in cover_shots.iter().take(2) {
                let key = (
                    route.exposed,
                    confidence,
                    route.travel,
                    mover.id,
                    covering,
                    target,
                    route.point,
                );
                maneuvers.push((key, route, [Some((covering, target)), None, None, None]));
            }
        }
    }
    maneuvers.sort_unstable_by_key(|(key, _, _)| *key);
    for (name, (_, route, assignment)) in context::MANEUVER_NAMES.iter().copied().zip(maneuvers) {
        choices.push(branch(name, Strategy::Brief, assignment, vec![route]));
    }
}

struct PreparedSalvo<'a> {
    own: Vec<&'a UnitObservation>,
    enemies: Vec<Enemy<'a>>,
    shooters: Vec<Shooter>,
}

fn prepare<'a>(
    world: &BlastRange,
    observation: &'a Observation,
    allied: bool,
    model: &Tuning,
    moving: &[Decision],
) -> Option<PreparedSalvo<'a>> {
    let (own, foes): (Vec<_>, Vec<_>) = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == allied);
    if own.len() < 2 || foes.len() < 2 {
        return None;
    }
    let radii = world.enemy_ai_radii();
    let orders = decide_tactical_ml(
        world,
        world.enemy_ai_tuning(),
        radii,
        observation,
        allied,
        model,
    );
    let available = available_shooters(world, observation, &orders);
    let enemies: Vec<_> = foes
        .iter()
        .map(|&unit| {
            let threatened = own.iter().filter(|actor| clear(world, unit, actor)).count();
            let loaded = world
                .battle_reload_until(unit.id)
                .is_some_and(|until| until <= observation.decision_tick);
            Enemy {
                unit,
                urgency: 16 * (1 + threatened.min(4) as i64) + 8 * i64::from(loaded),
                capacity: if damage_percent(world, unit.id) >= 12 {
                    2
                } else {
                    4
                },
            }
        })
        .collect();
    let mut shooters = Vec::new();
    for (actor, reload, ordinary) in available {
        if moving.iter().any(|proposal| proposal.actor == actor.id) {
            continue;
        }
        let nearby = |units: &[&UnitObservation]| {
            units
                .iter()
                .filter(|unit| dist_euclid(actor.position, unit.position) <= 900)
                .count()
        };
        let allies = nearby(&own);
        let opponents = nearby(&foes);
        let locked = actor.ordered_target.filter(|&target| {
            world.battle_charge(actor.id).is_some()
                && enemies
                    .iter()
                    .any(|enemy| enemy.unit.id == target && clear(world, actor, enemy.unit))
        });
        let mut shots = Vec::new();
        for (target, enemy) in enemies.iter().enumerate() {
            if locked.is_some_and(|id| id != enemy.unit.id) {
                continue;
            }
            let Some(los) = positions::firing_terrain(
                world,
                actor,
                height(world, actor),
                enemy.unit,
                height(world, enemy.unit),
                true,
            ) else {
                continue;
            };
            let mut features = build_target_features(
                world,
                actor,
                enemy.unit,
                los,
                0,
                allies,
                opponents,
                None,
                radii.defend,
            );
            let aim_wait = world.tactical_aim_wait(
                &world.battle,
                actor.id,
                actor.position,
                enemy.unit.position,
                observation.decision_tick,
            );
            let utility = std::array::from_fn(|peers| {
                features[6] = (peers * 127 / 4) as i8;
                2 * i64::from(model.eval_target(&features)[0])
                    - i64::from(aim_wait)
                    - i64::from(reload)
            });
            shots.push(Shot {
                target,
                utility,
                impact: projectile_impact(world, actor.id),
            });
        }
        shots.sort_unstable_by_key(|shot| {
            (
                Reverse(shot.utility[0] + enemies[shot.target].urgency * shot.impact),
                shot.target,
            )
        });
        shots.truncate(4);
        if !shots.is_empty() {
            shooters.push(Shooter {
                actor: actor.id,
                ordinary,
                shots,
            });
        }
    }
    shooters.sort_unstable_by_key(|shooter| (shooter.shots.len(), shooter.actor));
    shooters.truncate(4);
    Some(PreparedSalvo {
        own,
        enemies,
        shooters,
    })
}

pub(in super::super) fn update_salvo(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    proposals: &mut Vec<Decision>,
) {
    update_salvo_plan(world, observation, allied, proposals, false);
}

pub(super) fn update_salvo_with_moves(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    proposals: &mut Vec<Decision>,
) {
    update_salvo_plan(world, observation, allied, proposals, true);
}

pub(super) fn alternate_opening_shot(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    proposals: &[Decision],
) -> Option<(usize, usize)> {
    let moves: Vec<_> = proposals.iter().copied()
        .filter(|decision| matches!(decision.order, AiOrder::Move(_))).collect();
    let PreparedSalvo { shooters, enemies, .. } =
        prepare(world, observation, allied, world.battle_ai_ml_tuning(allied), &moves)?;
    shooters.iter().filter_map(|shooter| {
        let AiOrder::Attack(preferred) = proposals.iter().find(|decision| decision.actor == shooter.actor)
            .map_or(shooter.ordinary, |decision| decision.order) else { return None };
        let value = |shot: &Shot| shot.utility[0] + enemies[shot.target].urgency * shot.impact;
        let initial = shooter.shots.iter().find(|shot| enemies[shot.target].unit.id == preferred)?;
        let alternate = shooter.shots.iter().filter(|shot| enemies[shot.target].unit.id != preferred)
            .min_by_key(|shot| (Reverse(value(shot)), enemies[shot.target].unit.id))?;
        Some((value(initial) - value(alternate), shooter.actor, enemies[alternate.target].unit.id))
    }).min().map(|(_, actor, target)| (actor, target))
}

fn update_salvo_plan(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    proposals: &mut Vec<Decision>,
    keep_moves: bool,
) {
    let Some(PreparedSalvo {
        shooters, enemies, ..
    }) = prepare(
        world,
        observation,
        allied,
        world.battle_ai_ml_tuning(allied),
        if keep_moves { proposals.as_slice() } else { &[] },
    )
    else {
        return;
    };
    if shooters.len() < 2 {
        return;
    }
    for ((actor, target), shooter) in best_assignment(&shooters, &enemies)
        .into_iter()
        .flatten()
        .zip(&shooters)
    {
        if shooter.ordinary != AiOrder::Attack(target) {
            proposals.push(Decision {
                actor,
                order: AiOrder::Attack(target),
            });
        }
    }
}

pub(super) fn append_joint_targets(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
) {
    let Some(PreparedSalvo {
        own,
        enemies,
        shooters,
    }) = prepare(world, observation, allied, model, &[])
    else {
        return;
    };
    let mut assignments = best_assignment(&shooters, &enemies);
    let features = choices[0].plan.features;
    choices.push(Branch {
        name: "joint-salvo-live",
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes: Vec::new(),
            features,
            targeting: Targeting::CooperativeSalvo { initial: assignments },
            move_while_reloading: false,
        },
    });
    let branch = |name, assignments, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy: Strategy::Focus,
            routes,
            features,
            targeting: Targeting::ScreenedSalvo(assignments),
            move_while_reloading: false,
        },
    };
    if shooters.len() >= 2
        && assignments
            .iter()
            .flatten()
            .zip(&shooters)
            .any(|((_, target), shooter)| shooter.ordinary != AiOrder::Attack(*target))
    {
        choices.push(branch("joint-salvo", assignments, Vec::new()));
    }
    let Some(slot) = assignments.iter().position(Option::is_none) else {
        return;
    };
    let profile = PositionProfile {
        standoffs: [88, 72],
        lateral: 120,
        exposure_cost: 192,
    };
    let mut advances = Vec::new();
    for actor in own.iter().copied().filter(|actor| actor.can_reposition) {
        if enemies.iter().any(|enemy| clear(world, actor, enemy.unit)) {
            continue;
        }
        for enemy in &enemies {
            let target = enemy.unit.id;
            for route in
                positions::firing_routes(world, observation, actor, profile, Some(target), true)
                    .into_iter()
                    .take(3)
            {
                if route.travel > 480 {
                    continue;
                }
                let already_targeted = assignments.iter().flatten().any(|(_, id)| *id == target);
                let key = (
                    already_targeted,
                    route.exposed,
                    Reverse(enemy.urgency),
                    route.travel,
                    actor.id,
                    target,
                    route.point,
                );
                advances.push((key, target, route));
            }
        }
    }
    advances.sort_unstable_by_key(|(key, _, _)| *key);
    if shooters.is_empty() {
        let pair = advances
            .iter()
            .enumerate()
            .find_map(|(index, &(_, target, route))| {
                advances[index + 1..]
                    .iter()
                    .find_map(|&(_, other_target, other)| {
                        (route.actor != other.actor
                            && target != other_target
                            && positions::compatible(observation, &route, &other))
                        .then_some((target, route, other_target, other))
                    })
            });
        if let Some((target, route, other_target, other)) = pair {
            assignments[0] = Some((route.actor, target));
            assignments[1] = Some((other.actor, other_target));
            choices.push(branch("joint-salvo-move", assignments, vec![route, other]));
        }
    } else if let Some((_, target, route)) = advances.first().copied() {
        assignments[slot] = Some((route.actor, target));
        choices.push(branch("joint-salvo-move", assignments, vec![route]));
    }
}

struct IncomingShot<'a> {
    source: &'a UnitObservation,
    defender: &'a UnitObservation,
    impact: i64,
    ready_at: u32,
    aim_wait: u32,
}

struct ReloadScreen<'a> {
    eligible: &'a [bool],
    paired: bool,
    alternate: bool,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ResponseOptions {
    pub(super) alternate: bool,
    pub(super) model_threat: bool,
    pub(super) early_escape: bool,
}

pub(super) fn append_opening_response(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
    options: ResponseOptions,
) {
    append_response(choices, world, observation, allied, model, None, options);
}

pub(in super::super) fn reload_cover(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    paired: bool,
    alternate: bool,
    fired_before: &[u32],
) -> Option<(Vec<Route>, [Option<(usize, usize)>; 4])> {
    let tick = observation.decision_tick;
    let until = tick.saturating_add(world.enemy_ai_tuning().decision_ticks);
    let mut cooling = vec![false; observation.units.len()];
    for actor in observation.units.iter().filter(|actor| {
        actor.allied == allied && actor.alive && actor.armed && actor.can_reposition
    }) {
        cooling[actor.id] = world.battle.actors[actor.id].fired > fired_before[actor.id]
            && world
                .battle_reload_until(actor.id)
                .is_some_and(|ready| ready >= until);
    }
    if cooling.iter().filter(|&&ready| ready).count() < 1 + usize::from(paired) {
        return None;
    }
    let mut choices = vec![base_contact_branch([0; super::super::INPUTS])];
    append_response(
        &mut choices,
        world,
        observation,
        allied,
        world.battle_ai_ml_tuning(allied),
        Some(ReloadScreen {
            eligible: &cooling,
            paired,
            alternate,
        }),
        ResponseOptions::default(),
    );
    let name = if paired {
        "opening-screen-pair"
    } else {
        "opening-screen"
    };
    let branch = choices.into_iter().find(|branch| branch.name == name)?;
    let Targeting::ScreenedSalvo(assignments) = branch.plan.targeting else {
        unreachable!("screen composition uses a screened salvo");
    };
    Some((branch.plan.routes, assignments))
}

fn append_response(
    choices: &mut Vec<Branch>,
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    model: &Tuning,
    cooling: Option<ReloadScreen<'_>>,
    options: ResponseOptions,
) {
    use sim_core::blast::ai::{Policy as _, Rules};

    let tick = observation.decision_tick;
    let horizon = world.enemy_ai_tuning().decision_ticks.saturating_mul(2);
    let opponent = Rules {
        tuning: world.enemy_ai_tuning(),
        radii: world.enemy_ai_radii(),
        controlled_allied: !allied,
    };
    // Predict the enemy from observable state and our own weights. The
    // scenario's hidden opponent configuration is only used by the rollout.
    let predicted_orders = options.model_threat.then(|| {
        decide_tactical_ml(
            world,
            world.enemy_ai_tuning(),
            world.enemy_ai_radii(),
            observation,
            !allied,
            model,
        )
    });
    let incoming: Vec<_> = opponent
        .decide(observation)
        .into_iter()
        .filter_map(|decision| {
            let source = &observation.units[decision.actor];
            let attack_target = |order| match order {
                AiOrder::Attack(target) => Some(target),
                _ => None,
            };
            let target = |id| {
                let unit: &UnitObservation = &observation.units[id];
                (unit.alive && unit.armed && unit.allied == allied).then_some(unit)
            };
            let reload = world.battle_reload_until(source.id)?.saturating_sub(tick);
            let shot = |target_id| {
                let defender = target(target_id)?;
                let aim_wait = world.tactical_aim_wait(
                    &world.battle,
                    source.id,
                    source.position,
                    defender.position,
                    tick,
                );
                let ready_at = reload.saturating_add(aim_wait);
                if ready_at > horizon {
                    return None;
                }
                let exposed = clear(world, source, defender)
                    || cooling
                        .as_ref()
                        .is_some_and(|screen| screen.eligible[defender.id])
                        && !under_shield(world, defender)
                        && approaching_fire_line(
                            world,
                            source,
                            defender,
                            height(world, defender),
                            false,
                        );
                exposed.then(|| IncomingShot {
                    source,
                    defender,
                    impact: projectile_impact(world, source.id),
                    ready_at,
                    aim_wait,
                })
            };
            if let Some(id) = source.ordered_target.filter(|&id| target(id).is_some()) {
                return shot(id);
            }
            let rules_target = attack_target(decision.order);
            predicted_orders
                .as_ref()
                .and_then(|orders| orders.iter().find(|order| order.actor == source.id))
                .and_then(|order| attack_target(order.order))
                .filter(|&id| Some(id) != rules_target)
                .and_then(shot)
                .or_else(|| rules_target.and_then(shot))
        })
        .collect();
    if incoming.is_empty() {
        return;
    }
    let prepared = prepare(world, observation, allied, model, &[]);
    let early_escape = options.early_escape
        && cooling.is_none()
        && prepared.as_ref().is_none_or(|salvo| salvo.shooters.is_empty());
    if prepared.is_none() && cooling.is_none() && !early_escape {
        return;
    }
    let (enemies, shooters) = prepared.as_ref().map_or((&[][..], &[][..]), |salvo| {
        (salvo.enemies.as_slice(), salvo.shooters.as_slice())
    });
    let features = choices[0].plan.features;
    let branch = |name, strategy, assignments, routes| Branch {
        name,
        opening_policy: None,
        plan: Plan {
            strategy,
            routes,
            features,
            targeting: Targeting::ScreenedSalvo(assignments),
            move_while_reloading: false,
        },
    };
    let counterfire = |moving: &[Route], attacks: &[IncomingShot<'_>]| {
        let mut assignments = [None; 4];
        let mut count_by_target = vec![0_i64; enemies.len()];
        for (slot, shooter) in assignments.iter_mut().zip(shooters) {
            if moving.iter().any(|route| route.actor == shooter.actor) {
                continue;
            }
            let chosen = shooter
                .shots
                .iter()
                .filter_map(|shot| {
                    let enemy = enemies[shot.target].unit.id;
                    let attack = attacks.iter().find(|attack| attack.source.id == enemy)?;
                    let paired = attacks
                        .iter()
                        .filter(|other| other.defender.id == attack.defender.id)
                        .count();
                    let score = shot.utility[0] + 24 * attack.impact + 12 * paired.min(4) as i64
                        - i64::from(attack.ready_at)
                        - 32 * count_by_target[shot.target];
                    Some(((score, Reverse(enemy)), shot.target, enemy))
                })
                .max_by_key(|(key, _, _)| *key);
            if let Some((_, target, enemy)) = chosen {
                *slot = Some((shooter.actor, enemy));
                count_by_target[target] += 1;
            }
        }
        assignments
    };
    if cooling.is_none() {
        let assignments = counterfire(&[], &incoming);
        if assignments
            .iter()
            .zip(shooters)
            .any(|(assignment, shooter)| {
                assignment.is_some_and(|(_, target)| shooter.ordinary != AiOrder::Attack(target))
            })
        {
            choices.push(branch(
                "opening-counterfire",
                Strategy::Brief,
                assignments,
                Vec::new(),
            ));
        }
    }

    let attacks: Vec<_> = incoming
        .iter()
        .filter(|attack| {
            cooling
                .as_ref()
                .is_none_or(|screen| screen.eligible[attack.defender.id])
        })
        .map(|attack| Decision {
            actor: attack.defender.id,
            order: AiOrder::Attack(attack.source.id),
        })
        .collect();
    let mut best_by_actor = std::collections::BTreeMap::new();
    let mut escape = None;
    for pattern in [WaypointPattern::Across, WaypointPattern::Disengage, WaypointPattern::Evade] {
        let evading = pattern == WaypointPattern::Evade;
        if evading && !early_escape {
            continue;
        }
        for waypoint in contact_waypoints_with_pattern(world, observation, &attacks, pattern) {
            let actor = &observation.units[waypoint.actor];
            if waypoint.incoming_after > waypoint.incoming {
                continue;
            }
            let travel = dist_euclid(actor.position, waypoint.point);
            let speed = i64::from(world.units[actor.id].motion.speed.max(0));
            let projected = |ticks| {
                let advance =
                    (speed * i64::from(ticks) / i64::from(sim_core::TICKS_PER_SECOND)).min(travel);
                UnitObservation {
                    position: std::array::from_fn(|axis| {
                        actor.position[axis]
                            + (i64::from(waypoint.point[axis] - actor.position[axis]) * advance
                                / travel.max(1)) as i32
                    }),
                    ..*actor
                }
            };
            let at_deadline = projected(horizon);
            let destination = UnitObservation {
                position: waypoint.point,
                ..*actor
            };
            let mut avoided = 0;
            let mut delayed = 0;
            for attack in incoming
                .iter()
                .filter(|attack| attack.defender.id == actor.id)
            {
                let can_fire = |target: &UnitObservation| {
                    let [x, z] = target.position;
                    let ground = height(world, actor);
                    positions::firing_lane(
                        world,
                        attack.source,
                        height(world, attack.source),
                        target,
                        ground_top_near(&world.world, x, z, ground),
                        true,
                    )
                };
                let first_shot = projected(attack.ready_at.max(1));
                if !can_fire(&first_shot) {
                    avoided += 3 * attack.impact;
                } else if !can_fire(&at_deadline) {
                    avoided += 2 * attack.impact;
                } else if !can_fire(&destination) {
                    avoided += attack.impact;
                }
                let aim = world.tactical_aim_wait(
                    &world.battle,
                    attack.source.id,
                    attack.source.position,
                    at_deadline.position,
                    tick,
                );
                delayed += attack.impact * i64::from(aim.saturating_sub(attack.aim_wait));
            }
            let lateral_relocation = cooling.is_some()
                && pattern == WaypointPattern::Across
                && dist_euclid(actor.position, at_deadline.position) >= 48;
            let separation = if evading {
                waypoint.after_distance.saturating_sub(waypoint.distance).max(0)
            } else {
                0
            };
            if avoided == 0 && delayed == 0 && !lateral_relocation && separation < 64 {
                continue;
            }
            let key = (
                avoided,
                delayed,
                separation,
                waypoint.friendly_gap,
                Reverse(travel),
                Reverse(actor.id),
                waypoint.point,
            );
            let candidate = (
                key,
                Route {
                    actor: actor.id,
                    point: waypoint.point,
                    exposed: waypoint.incoming_after,
                    travel,
                    shot: false,
                },
            );
            if evading {
                if escape.as_ref().is_none_or(|(best, _)| key > *best) {
                    escape = Some(candidate);
                }
                continue;
            }
            let stored: &mut Vec<(_, Route)> = best_by_actor.entry(actor.id).or_default();
            if let Some(existing) = stored
                .iter_mut()
                .find(|(_, route)| route.point == waypoint.point)
            {
                if key > existing.0 {
                    *existing = candidate;
                }
            } else {
                stored.push(candidate);
            }
            stored.sort_unstable_by_key(|(key, _)| Reverse(*key));
            stored.truncate(if cooling.is_some() { 2 } else { 1 });
        }
    }
    let mut ranked: Vec<_> = best_by_actor.into_values().flatten().collect();
    ranked.sort_unstable_by_key(|(key, _)| Reverse(*key));
    if let Some((_, route)) = escape {
        choices.push(Branch {
            name: "opening-escape",
            opening_policy: None,
            plan: Plan {
                strategy: Strategy::Focus,
                routes: vec![route],
                features,
                targeting: Targeting::Autonomous,
                move_while_reloading: false,
            },
        });
    }
    if prepared.is_none() && cooling.is_none() {
        return;
    }
    if let Some(screen) = cooling {
        let index = usize::from(screen.alternate);
        let paths: Vec<_> = ranked.into_iter().take(8).map(|(_, route)| route).collect();
        let proposal = if screen.paired {
            reload_pair(&paths, observation, index)
                .map(|pair| ("opening-screen-pair", pair.to_vec()))
        } else {
            paths
                .get(index)
                .map(|&route| ("opening-screen", vec![route]))
        };
        if let Some((name, routes)) = proposal {
            let assignments = counterfire(&routes, &incoming);
            choices.push(branch(name, Strategy::Brief, assignments, routes));
        }
        return;
    }
    if let Some(&(_, route)) = ranked.first() {
        let assignments = counterfire(&[route], &incoming);
        choices.push(branch(
            "opening-screen",
            Strategy::Brief,
            assignments,
            vec![route],
        ));
        choices.push(branch(
            "opening-screen-extended",
            Strategy::Focus,
            assignments,
            vec![route],
        ));
        choices.push(branch(
            "opening-screen-after-volley",
            Strategy::AfterVolley,
            assignments,
            vec![route],
        ));
        if let Some((_, second)) = ranked
            .iter()
            .skip(1)
            .find(|(_, other)| positions::compatible(observation, &route, other))
        {
            let routes = vec![route, *second];
            let assignments = counterfire(&routes, &incoming);
            choices.push(branch(
                "opening-screen-pair",
                Strategy::Brief,
                assignments,
                routes,
            ));
        }
        if options.alternate {
            if let Some(&(_, other)) = ranked.iter().find(|(_, other)| other.actor != route.actor) {
                let assignments = counterfire(&[other], &incoming);
                choices.push(branch(
                    "opening-screen-alt",
                    Strategy::Brief,
                    assignments,
                    vec![other],
                ));
            }
        }
    }
}

fn reload_pair(routes: &[Route], observation: &Observation, index: usize) -> Option<[Route; 2]> {
    let mut compatible = Vec::new();
    for (first, a) in routes.iter().enumerate() {
        for (second, b) in routes.iter().enumerate().skip(first + 1) {
            if a.actor != b.actor && positions::compatible(observation, a, b) {
                compatible.push((first + second, first, second));
            }
        }
    }
    compatible.sort_unstable();
    let &(_, first, second) = compatible.get(index)?;
    Some([routes[first], routes[second]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tank(id: usize, position: [i32; 2], allied: bool) -> UnitObservation {
        UnitObservation {
            id,
            allied,
            alive: true,
            armed: true,
            mobile: true,
            can_reposition: true,
            kind: RangeUnitKind::Tank,
            position,
            ordered_target: None,
            attack_ranges: [0; RangeUnitKind::COUNT],
        }
    }

    #[test]
    fn constrained_shooter_keeps_its_lane_while_peer_takes_second_target() {
        let targets = [tank(2, [0; 2], false), tank(3, [0; 2], false)];
        let enemies = targets.each_ref().map(|unit| Enemy {
            unit,
            urgency: 24,
            capacity: 2,
        });
        let shot = |target, utility| Shot {
            target,
            utility: [utility; 4],
            impact: 2,
        };
        let shooters = [
            Shooter {
                actor: 0,
                ordinary: AiOrder::Attack(2),
                shots: vec![shot(0, 0)],
            },
            Shooter {
                actor: 1,
                ordinary: AiOrder::Attack(2),
                shots: vec![shot(0, 12), shot(1, 0)],
            },
        ];
        assert_eq!(
            best_assignment(&shooters, &enemies),
            [Some((0, 2)), Some((1, 3)), None, None]
        );
    }

    #[test]
    fn reload_paths_find_two_compatible_pairs_after_rejecting_the_conflict() {
        let observation = Observation {
            version: 1,
            observed_tick: 40,
            decision_tick: 40,
            size: [512, 96, 512],
            units: vec![tank(0, [100, 100], true), tank(1, [100, 260], true)],
        };
        let route = |actor, point| Route {
            actor,
            point,
            exposed: 1,
            travel: 200,
            shot: false,
        };
        let routes = [
            route(0, [300, 100]),
            route(0, [300, 220]),
            route(1, [300, 120]),
            route(1, [300, 420]),
        ];
        let selected = |index| {
            reload_pair(&routes, &observation, index)
                .map(|pair| pair.map(|route| (route.actor, route.point)))
        };
        assert_eq!(selected(0), Some([(0, [300, 100]), (1, [300, 420])]));
        assert_eq!(selected(1), Some([(0, [300, 220]), (1, [300, 420])]));
        assert_eq!(selected(2), None);
    }
}
