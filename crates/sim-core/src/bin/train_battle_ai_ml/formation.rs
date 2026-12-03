use super::*;
use std::cmp::Reverse;

#[path = "formation_evasion.rs"]
mod evasion;
#[path = "formation_positions.rs"]
mod positions;
#[path = "formation_plan_search.rs"]
mod search;
pub(super) use positions::firing_terrain;
pub(super) use search::{benchmark_search, probe_replan, probe_search};
pub(super) use search::{
    OpeningOrderPolicy, META_COMBINED_ROUTES, META_ORDER_ACTIONS, META_PAIRED_ORDERS, META_REACTIVE_ORDERS,
    META_FORMATION_ORDERS, META_ROLE_ORDERS,
};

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
    Brief,
    AfterVolley,
    OneDeadline,
    UntilEditedShot,
    ReleaseActorsAfterShot,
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
        [
            "base",
            "focus",
            "left",
            "right",
            "position",
            "quorum",
            "brief",
            "after-volley",
            "one-deadline",
            "until-edited-shot",
            "release-actors-after-shot",
        ][self as usize]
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct Route {
    actor: usize,
    point: [i32; 2],
    exposed: usize,
    travel: i64,
    shot: bool,
}

#[derive(Clone, PartialEq, Eq)]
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
    CommittedPair { actors: [usize; 2], target: usize },
    CommittedSalvo([Option<(usize, usize)>; 4]),
    ScreenedSalvo([Option<(usize, usize)>; 4]),
    SustainedSalvo([Option<(usize, usize)>; 4]),
    CooperativeSalvo {
        initial: [Option<(usize, usize)>; 4],
    },
    ReloadCover { paired: bool, alternate: bool },
    EvadeRound { reloading_only: bool },
    Focus,
    Spread,
    AimSpread,
    CounterBattery,
    Exposed,
    FinishDamaged,
    Coordinated(usize),
    Screened(usize),
}

impl Targeting {
    fn shared_target(self) -> Option<usize> {
        match self {
            Self::FirstVolley { target, .. }
            | Self::VolleyPair { target, .. }
            | Self::CommittedPair { target, .. }
            | Self::Coordinated(target)
            | Self::Screened(target) => Some(target),
            Self::CommittedSalvo(assignments)
            | Self::ScreenedSalvo(assignments)
            | Self::SustainedSalvo(assignments) => {
                let mut targets = assignments.into_iter().flatten().map(|(_, target)| target);
                targets
                    .next()
                    .filter(|&first| targets.all(|target| target == first))
            }
            _ => None,
        }
    }
}

pub(super) fn under_shield(world: &BlastRange, unit: &UnitObservation) -> bool {
    world.shields.iter().any(|shield| {
        shield.standing()
            && dist_euclid(unit.position, [shield.at[0], shield.at[2]]) <= i64::from(shield.radius)
    })
}

fn damage_percent(world: &BlastRange, id: usize) -> usize {
    let unit = &world.units[id];
    let removed = unit.removed.len();
    removed * 100 / (sim_core::battle_ai_ml::unit_solid_voxels(unit) + removed).max(1)
}

fn turret_turn(world: &BlastRange, actor: &UnitObservation, target: &UnitObservation) -> u32 {
    let dx = i64::from(target.position[0]) - i64::from(actor.position[0]);
    let dz = i64::from(target.position[1]) - i64::from(actor.position[1]);
    let turret = world.battle.actors[actor.id].turret.angle;
    fx::angle::diff(fx::angle::atan2(dz, dx), turret).unsigned_abs()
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
    positions::firing_lane(range, actor, y, target, height(range, target), false)
}

pub(super) fn opening_role_features(world: &BlastRange, observation: &Observation, proposals: &[Decision]) -> [i32; 10] {
    let mut features = [0; 10];
    for decision in proposals {
        let actor = &observation.units[decision.actor];
        match decision.order {
            AiOrder::Move(_) => {
                let enemies = observation.units.iter().filter(|unit| unit.allied != actor.allied && unit.alive && unit.armed);
                features[0] += world.battle_reload_until(actor.id)
                    .map_or(0, |tick| tick.saturating_sub(observation.decision_tick).min(600)) as i32;
                features[1] += enemies.clone().filter(|enemy| fire_line(world, actor, height(world, actor), enemy)).count() as i32;
                features[2] += enemies.map(|enemy| dist_euclid(actor.position, enemy.position)).min().unwrap_or(0) as i32;
                features[3] += i32::from(under_shield(world, actor));
                features[4] += i32::from(actor.mobile);
            }
            AiOrder::Attack(target) => {
                let target = &observation.units[target];
                features[5] += i32::from(under_shield(world, target));
                features[6] += damage_percent(world, target.id) as i32;
                features[7] += i32::from(target.kind.artillery());
                features[8] += dist_euclid(actor.position, target.position) as i32;
                features[9] += i32::from(actor.ordered_target == Some(target.id));
            }
            AiOrder::Hold | AiOrder::Auto => {}
        }
    }
    features
}

fn flank_route(
    range: &BlastRange,
    observation: &Observation,
    allied: bool,
    side: i64,
) -> Option<Route> {
    flank_routes(range, observation, allied, side).into_iter().min_by_key(flank_rank)
}

fn flank_rank(route: &Route) -> (Reverse<bool>, usize, i64, usize, [i32; 2]) {
    (Reverse(route.shot), route.exposed, route.travel, route.actor, route.point)
}

fn can_flank(unit: &UnitObservation, allied: bool) -> bool {
    unit.allied == allied && unit.alive && unit.armed && unit.can_reposition && !unit.kind.artillery()
}

fn flank_route_to(
    range: &BlastRange,
    observation: &Observation,
    actor: &UnitObservation,
    point: [i32; 2],
) -> Option<Route> {
    let interior = (64..observation.size[0] as i32 - 64).contains(&point[0])
        && (64..observation.size[2] as i32 - 64).contains(&point[1]);
    if !interior || observation.units.iter().any(|unit| {
        unit.alive && unit.id != actor.id && dist_euclid(point, unit.position) < 90
    }) {
        return None;
    }
    let origin_y = height(range, actor);
    let path_height = |part| {
        let at = std::array::from_fn::<_, 2, _>(|axis| {
            actor.position[axis] + (point[axis] - actor.position[axis]) * part / 3
        });
        ground_top_near(&range.world, at[0], at[1], origin_y)
    };
    let end_y = path_height(3);
    if [path_height(1), path_height(2), end_y].into_iter().any(|y| (y - origin_y).abs() > 16) {
        return None;
    }
    let at = UnitObservation { position: point, ..*actor };
    let enemies = observation.units.iter().filter(|unit| unit.allied != actor.allied && unit.alive && unit.armed);
    let shot = enemies.clone().any(|enemy| fire_line(range, &at, end_y, enemy));
    let exposed = enemies.filter(|enemy| {
        if !enemy.in_weapon_reach(&at) {
            return false;
        }
        let los = terrain_los_features(&range.world, enemy.position, height(range, enemy), point, end_y);
        los.los_clear || (enemy.kind.artillery() && los.arc_clear)
    }).count();
    Some(Route { actor: actor.id, point, exposed, travel: dist_euclid(actor.position, point), shot })
}

fn flank_routes(
    range: &BlastRange,
    observation: &Observation,
    allied: bool,
    side: i64,
) -> Vec<Route> {
    let mut routes = Vec::new();
    for actor in observation.units.iter().filter(|unit| can_flank(unit, allied)) {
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
        for offset in [144, 216] {
            let point = [
                (i64::from(actor.position[0]) + (dx * forward - dz * offset * side) / distance)
                    as i32,
                (i64::from(actor.position[1]) + (dz * forward + dx * offset * side) / distance)
                    as i32,
            ];
            routes.extend(flank_route_to(range, observation, actor, point));
        }
    }
    routes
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

#[derive(Clone, Default)]
struct Effects {
    ticks: usize,
    attacks: usize,
    moves: usize,
    multi_move_ticks: usize,
    releases: usize,
    orders: Option<AcceptedOrders>,
    first_fire: Option<OpeningFireTrace>,
}

type AcceptedOrders = Vec<(u32, Decision)>;

#[derive(Clone, Copy, Default)]
struct OpeningTrace {
    orders: bool,
    first_fire: Option<OpeningFire>,
}

#[derive(Clone, Copy)]
enum OpeningFire {
    EitherSide,
    OwnSide,
}

impl OpeningFire {
    fn detected(self, world: &BlastRange, allied: bool) -> bool {
        match self {
            Self::EitherSide => shots_fired(world),
            Self::OwnSide => world
                .battle
                .actors
                .iter()
                .enumerate()
                .any(|(id, actor)| actor.fired > 0 && world.allied(id) == allied),
        }
    }
}

#[derive(Clone, Copy)]
struct OpeningFireTrace {
    first_deadline: u32,
    interval: u32,
    observed_at: Option<u32>,
}

enum OpeningStop<'a> {
    Never,
    FirstFire,
    Condition(&'a mut dyn FnMut(&BlastRange) -> bool),
}

impl OpeningStop<'_> {
    fn for_fire(enabled: bool) -> Self {
        if enabled {
            Self::FirstFire
        } else {
            Self::Never
        }
    }

    fn should_stop(&mut self, world: &BlastRange) -> bool {
        match self {
            Self::Never => false,
            Self::FirstFire => shots_fired(world),
            Self::Condition(condition) => condition(world),
        }
    }
}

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
            | Targeting::CommittedPair { .. }
            | Targeting::CommittedSalvo(_)
            | Targeting::ScreenedSalvo(_)
            | Targeting::SustainedSalvo(_)
            | Targeting::CooperativeSalvo { .. }
            | Targeting::ReloadCover { .. }
            | Targeting::EvadeRound { .. }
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
    if targeting == Targeting::AimSpread {
        let mut shooters: Vec<_> = attackers
            .map(|actor| {
                let targets: Vec<_> = enemies
                    .clone()
                    .filter(|target| fire_line(world, actor, height(world, actor), target))
                    .collect();
                (actor, targets)
            })
            .filter(|(_, targets)| !targets.is_empty())
            .collect();
        shooters.sort_by_key(|(actor, targets)| (targets.len(), actor.id));
        let mut assigned = vec![0; observation.units.len()];
        for (actor, targets) in shooters {
            let target = targets
                .into_iter()
                .min_by_key(|target| {
                    (
                        under_shield(world, target),
                        assigned[target.id],
                        turret_turn(world, actor, target),
                        actor.ordered_target != Some(target.id),
                        target.id,
                    )
                })
                .expect("at least one available target");
            assigned[target.id] += 1;
            proposals.push(Decision {
                actor: actor.id,
                order: AiOrder::Attack(target.id),
            });
        }
        return proposals;
    }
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
    let screened = matches!(targeting, Targeting::Screened(_));
    let clear = |actor: &UnitObservation, target: &UnitObservation| {
        positions::firing_lane(
            world,
            actor,
            height(world, actor),
            target,
            height(world, target),
            screened,
        )
    };
    let shooters = |target: &UnitObservation| {
        attackers
            .clone()
            .filter(|actor| clear(actor, target))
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
                Targeting::Coordinated(id) | Targeting::Screened(id) => enemy.id == id,
                _ => false,
            };
            let damaged = if targeting == Targeting::FinishDamaged {
                damage_percent(world, enemy.id)
            } else {
                0
            };
            (
                priority,
                damaged,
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
            .filter(|actor| clear(actor, target))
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
    mut tracked_shots: Option<&mut [Option<u32>]>,
) -> BlastRange {
    if proposals.is_empty() {
        world.step();
        return world;
    }
    let tick = world.tick;
    let fired_before = tracked_shots.as_ref().map(|_| {
        world
            .battle
            .actors
            .iter()
            .map(|actor| actor.fired)
            .collect::<Vec<_>>()
    });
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
        if let Some((tracked, before)) = tracked_shots.as_deref_mut().zip(fired_before.as_deref()) {
            tracked[edit.actor].get_or_insert(before[edit.actor]);
        }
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct ShotCommitment {
    actor: usize,
    target: usize,
    release_after: u64,
}

fn continue_salvo(
    world: &BlastRange,
    observation: &Observation,
    assignments: &mut [Option<ShotCommitment>],
    proposals: &mut Vec<Decision>,
    screened_routes: Option<&mut Vec<Route>>,
) {
    let mut screened_routes = screened_routes;
    for assignment in assignments {
        let Some(ShotCommitment {
            actor,
            target,
            release_after,
        }) = *assignment
        else {
            continue;
        };
        let actor = &observation.units[actor];
        let target = &observation.units[target];
        let active = actor.alive
            && actor.armed
            && target.alive
            && target.armed
            && u64::from(world.battle.actors[actor.id].fired) < release_after;
        if active
            && positions::firing_lane(
                world,
                actor,
                height(world, actor),
                target,
                height(world, target),
                screened_routes.is_some(),
            )
        {
            if let Some(routes) = screened_routes.as_mut() {
                routes.retain(|route| route.actor != actor.id);
                proposals.retain(|proposal| proposal.actor != actor.id);
            }
            proposals.push(Decision {
                actor: actor.id,
                order: AiOrder::Attack(target.id),
            });
        } else if !active
            || !screened_routes
                .as_ref()
                .is_some_and(|routes| routes.iter().any(|route| route.actor == actor.id))
        {
            if let Some(routes) = screened_routes.as_mut() {
                routes.retain(|route| route.actor != actor.id);
                proposals.retain(|proposal| proposal.actor != actor.id);
            }
            *assignment = None;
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
    world: BlastRange,
    plan: &Plan,
    allied: bool,
    cutoff: u32,
    stop_on_fire: bool,
    record_orders: bool,
) -> (BlastRange, Effects) {
    run_opening_traced(
        world,
        plan,
        allied,
        cutoff,
        OpeningStop::for_fire(stop_on_fire),
        OpeningTrace {
            orders: record_orders,
            first_fire: None,
        },
    )
}

fn run_opening_traced(
    mut world: BlastRange,
    plan: &Plan,
    allied: bool,
    cutoff: u32,
    mut stop: OpeningStop<'_>,
    trace: OpeningTrace,
) -> (BlastRange, Effects) {
    let mut effects = Effects {
        orders: trace.orders.then(Vec::new),
        ..Effects::default()
    };
    if plan.strategy == Strategy::Base
        && matches!(stop, OpeningStop::Never)
        && trace.first_fire.is_none()
    {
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
    effects.first_fire = trace.first_fire.map(|_| OpeningFireTrace {
        first_deadline: decision,
        interval,
        observed_at: None,
    });
    let active_deadlines = match plan.strategy {
        Strategy::OneDeadline => Some(1),
        Strategy::UntilEditedShot | Strategy::ReleaseActorsAfterShot => Some(3),
        _ => None,
    };
    let mut release_at = (plan.strategy == Strategy::Brief)
        .then(|| decision.saturating_add(interval.saturating_mul(2)));
    let mut edited_shots = matches!(
        plan.strategy,
        Strategy::UntilEditedShot | Strategy::ReleaseActorsAfterShot
    )
    .then(|| vec![None; world.battle.actors.len()]);
    let mut released = (plan.strategy == Strategy::ReleaseActorsAfterShot)
        .then(|| vec![false; world.battle.actors.len()]);
    let mut routes = plan.routes.clone();
    let wait_for_shot = plan
        .routes
        .first()
        .filter(|_| plan.strategy == Strategy::AfterVolley)
        .map(|route| (route.actor, world.battle.actors[route.actor].fired));
    let mut prior_shots = (plan.targeting == Targeting::AimCommit).then(|| {
        world
            .battle
            .actors
            .iter()
            .map(|actor| actor.fired)
            .collect::<Vec<_>>()
    });
    let mut reload_cover = matches!(plan.targeting, Targeting::ReloadCover { .. }).then(|| {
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
    let commitments = |orders: [Option<(usize, usize)>; 4], world: &BlastRange| {
        let shots = if matches!(plan.targeting, Targeting::SustainedSalvo(_)) {
            2
        } else {
            1
        };
        orders.map(|entry| {
            entry.map(|(actor, target)| ShotCommitment {
                actor,
                target,
                release_after: u64::from(world.battle.actors[actor].fired) + shots,
            })
        })
    };
    let mut committed = match plan.targeting {
        Targeting::CommittedPair {
            actors: [a, b],
            target,
        } => Some([Some((a, target)), Some((b, target)), None, None]),
        Targeting::CommittedSalvo(orders)
        | Targeting::ScreenedSalvo(orders)
        | Targeting::SustainedSalvo(orders) => Some(orders),
        _ => None,
    }
    .map(|orders| commitments(orders, &world));
    let mut evasions = matches!(plan.targeting, Targeting::EvadeRound { .. })
        .then(|| vec![false; world.units.len()]);
    while decision < cutoff && both_sides_armed(&world) {
        while world.tick < decision && both_sides_armed(&world) {
            world.step();
        }
        if !both_sides_armed(&world) {
            break;
        }
        if stop.should_stop(&world) {
            return (world, effects);
        }
        let unseen = effects
            .first_fire
            .as_mut()
            .filter(|fire| fire.observed_at.is_none());
        if let Some(fire) =
            unseen.filter(|_| trace.first_fire.is_some_and(|fire| fire.detected(&world, allied)))
        {
            fire.observed_at = Some(world.tick);
        }
        if release_at.is_some_and(|release| decision >= release) {
            edited_shots = None;
        }
        if let Some((released, tracked)) = released.as_mut().zip(edited_shots.as_mut()) {
            for (id, (before, actor)) in tracked.iter_mut().zip(&world.battle.actors).enumerate() {
                if before.is_some_and(|fired| actor.fired > fired) {
                    released[id] = true;
                    *before = None;
                    effects.releases += 1;
                }
            }
        } else if edited_shots.as_ref().is_some_and(|tracked| {
            tracked
                .iter()
                .zip(&world.battle.actors)
                .any(|(before, actor)| before.is_some_and(|fired| actor.fired > fired))
        }) {
            release_at = Some(decision);
            edited_shots = None;
            effects.releases += 1;
        }
        if plan.strategy == Strategy::Base || release_at.is_some_and(|release| decision >= release)
        {
            world.step();
            decision = decision.saturating_add(interval);
            continue;
        }
        let observation = world.enemy_ai_observation().expect("formation decision");
        if let (Targeting::ReloadCover { paired, alternate }, Some(fired)) =
            (plan.targeting, &reload_cover)
        {
            if let Some((new_routes, cover)) = search::targeting::reload_cover(
                &world,
                &observation,
                allied,
                paired,
                alternate,
                fired,
            ) {
                routes = new_routes;
                committed = Some(commitments(cover, &world));
                reload_cover = None;
            }
        }
        if plan.move_while_reloading && reload_cover.is_none() {
            routes.retain(|route| {
                world.battle_reload_until(route.actor).unwrap_or(decision) > decision
            });
        }
        if plan.strategy.assigns_positions() && !routes.is_empty() {
            let target = match plan.targeting.shared_target() {
                Some(id) => {
                    if observation.units[id].alive && observation.units[id].armed {
                        Some(id)
                    } else {
                        routes.clear();
                        None
                    }
                }
                None => None,
            };
            let ready = positions::ready_shooters_with_cover(
                &world,
                &observation,
                allied,
                target,
                matches!(plan.targeting, Targeting::Screened(_)),
            );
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
        let active_routes = if wait_for_shot
            .is_some_and(|(actor, fired)| world.battle.actors[actor].fired == fired)
        {
            &[]
        } else {
            routes.as_slice()
        };
        let targeting = if reload_cover.is_some() && plan.strategy.side().is_some() {
            Targeting::Focus
        } else {
            plan.targeting
        };
        let mut proposals = proposed_orders(
            &world,
            &observation,
            allied,
            active_routes,
            &mut previous_target,
            targeting,
        );
        if matches!(plan.targeting, Targeting::CooperativeSalvo { .. }) {
            search::targeting::update_salvo(&world, &observation, allied, &mut proposals);
        }
        proposals.extend(first_volley.iter_mut().filter_map(Option::take));
        if let Some(assignments) = &mut committed {
            continue_salvo(
                &world,
                &observation,
                assignments,
                &mut proposals,
                matches!(
                    plan.targeting,
                    Targeting::ScreenedSalvo(_)
                        | Targeting::SustainedSalvo(_)
                        | Targeting::ReloadCover { .. }
                )
                .then_some(&mut routes),
            );
        }
        if let (Targeting::EvadeRound { reloading_only }, Some(used)) =
            (plan.targeting, &mut evasions)
        {
            if let Some(order) =
                evasion::proposals(&world, &observation, allied, reloading_only, used)
            {
                used[order.actor] = true;
                proposals.push(order);
            }
        }
        if let Some(ref mut prior) = prior_shots {
            continue_aim(&world, &observation, allied, prior, &mut proposals);
        }
        if let Some(released) = &released {
            proposals.retain(|order| !released[order.actor]);
        }
        let edited_ticks = effects.ticks;
        world = apply_phase(
            world,
            allied,
            proposals,
            &mut effects,
            edited_shots.as_deref_mut(),
        );
        if release_at.is_none() && effects.ticks > edited_ticks {
            release_at = active_deadlines
                .map(|count| decision.saturating_add(interval.saturating_mul(count)));
        }
        decision = decision.saturating_add(interval);
    }
    while world.tick < cutoff && both_sides_armed(&world) {
        world.step();
    }
    if let Some(fire) = effects
        .first_fire
        .as_mut()
        .filter(|fire| fire.observed_at.is_none())
    {
        if trace.first_fire.is_some_and(|fire| fire.detected(&world, allied)) {
            fire.observed_at = Some(world.tick);
        }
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

pub(super) fn opponent_model(flags: &[String]) -> Arc<Tuning> {
    let Some(index) = flags.iter().position(|arg| arg == "--opponent-model") else {
        return Arc::new(Tuning::disabled_zero());
    };
    let path = flags.get(index + 1).expect("opponent model path");
    let contents = fs::read_to_string(path).expect("read opponent model");
    Arc::new(Tuning::from_ron(&contents).expect("parse opponent model"))
}

pub(super) fn probe(args: &[String]) {
    let output = args.get(3).expect("formation trials TSV");
    let (arenas, model, duration) = arenas_and_model(args, 0, Split::Train);
    let position_plans = args.iter().skip(8).any(|arg| arg == "--position-plans");
    assert!(model.is_active(), "active ML required for formation trials");
    let rules = opponent_model(&args[8..]);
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
    let rules = opponent_model(&args[9..]);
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
    fn covering_pair_releases_each_shooter_after_firing_or_losing_its_target() {
        let units = [
            ([420, FLOOR, 420], true),
            ([430, FLOOR, 580], true),
            ([680, FLOOR, 490], false),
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
        let arena = snapshot_arena("covering-pair-test".into(), Split::Holdout, layout, 40);
        let rules = Arc::new(Tuning::disabled_zero());
        let mut world = restore_match(&arena, Arc::clone(&rules), rules, true);
        let mut observation = world.enemy_ai_observation().unwrap();
        let mut pair = [0, 1].map(|actor| {
            Some(ShotCommitment {
                actor,
                target: 2,
                release_after: 1,
            })
        });
        let mut orders = Vec::new();
        continue_salvo(&world, &observation, &mut pair, &mut orders, None);
        assert_eq!(orders.len(), 2);
        assert!(orders.iter().all(|order| order.order == AiOrder::Attack(2)));

        world.battle.actors[0].fired += 1;
        orders.clear();
        continue_salvo(&world, &observation, &mut pair, &mut orders, None);
        assert_eq!(
            orders,
            [Decision {
                actor: 1,
                order: AiOrder::Attack(2)
            }]
        );
        assert!(pair[0].is_none() && pair[1].is_some());

        observation.units[2].position = [u16::MAX as i32; 2];
        orders.clear();
        continue_salvo(&world, &observation, &mut pair, &mut orders, None);
        assert!(orders.is_empty());
        assert!(pair.iter().all(Option::is_none));
    }

    #[test]
    fn screened_salvo_moves_reserve_into_range_before_committing_its_shot() {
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
        let arena = snapshot_arena("screened-salvo-test".into(), Split::Holdout, layout, 40);
        let rules = Arc::new(Tuning::disabled_zero());
        let mut world = restore_match(&arena, Arc::clone(&rules), rules, true);
        let mut observation = world.enemy_ai_observation().unwrap();
        let attack_ranges = observation.units[0].attack_ranges;
        observation.units[0].attack_ranges.fill(0);
        let point = [540, 500];
        let mut routes = vec![Route {
            actor: 0,
            point,
            exposed: 0,
            travel: 120,
            shot: true,
        }];
        let mut orders = vec![Decision {
            actor: 0,
            order: AiOrder::Move(point),
        }];
        let mut shots = [Some(ShotCommitment {
            actor: 0,
            target: 1,
            release_after: 2,
        })];

        continue_salvo(
            &world,
            &observation,
            &mut shots,
            &mut orders,
            Some(&mut routes),
        );
        assert!(shots[0].is_some());
        assert_eq!(routes.len(), 1);
        assert_eq!(orders[0].order, AiOrder::Move(point));

        observation.units[0].attack_ranges = attack_ranges;
        continue_salvo(
            &world,
            &observation,
            &mut shots,
            &mut orders,
            Some(&mut routes),
        );
        assert!(routes.is_empty());
        assert_eq!(
            orders,
            [Decision {
                actor: 0,
                order: AiOrder::Attack(1)
            }]
        );

        world.battle.actors[0].fired += 1;
        orders.clear();
        continue_salvo(
            &world,
            &observation,
            &mut shots,
            &mut orders,
            Some(&mut routes),
        );
        assert!(shots[0].is_some());
        assert_eq!(orders[0].order, AiOrder::Attack(1));

        world.battle.actors[0].fired += 1;
        orders.clear();
        continue_salvo(
            &world,
            &observation,
            &mut shots,
            &mut orders,
            Some(&mut routes),
        );
        assert!(shots[0].is_none());
        assert!(orders.is_empty());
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
    fn fixed_duration_plans_stop_overriding_orders_at_the_requested_deadline() {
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
        let arena = snapshot_arena("brief-formation-test".into(), Split::Holdout, layout, 100);
        let rules = Arc::new(Tuning::disabled_zero());
        let model = Arc::new(Tuning::disabled_zero().with_mode(BattleAiMode::Hybrid));
        let origin = || restore_match(&arena, Arc::clone(&model), Arc::clone(&rules), true);
        let start = origin();
        let observation = start.enemy_ai_observation().unwrap();
        let interval = start.enemy_ai_tuning().decision_ticks;
        let plan = plans(&start, &observation, true, arena.ticks, false)
            .into_iter()
            .find(|plan| plan.strategy == Strategy::Left)
            .unwrap();
        for (strategy, deadlines) in [(Strategy::OneDeadline, 1), (Strategy::Brief, 2)] {
            let release = observation.decision_tick + deadlines * interval;
            let (mut reference, prefix) =
                run_opening_recording(origin(), &plan, true, release, false, true);
            while reference.tick < 100 && both_sides_armed(&reference) {
                reference.step();
            }
            let timed = Plan {
                strategy,
                ..plan.clone()
            };
            let (actual, effects) = run_opening_recording(origin(), &timed, true, 100, false, true);
            assert!(prefix.moves > 0);
            assert_eq!(prefix.orders, effects.orders);
            assert!(reference.snapshot() == actual.snapshot());
        }
    }

    #[test]
    fn after_volley_plan_moves_only_after_the_assigned_actor_fires() {
        let units = [true, false]
            .into_iter()
            .map(|allied| RangeUnitDef {
                kind: RangeUnitKind::Tank,
                at: [if allied { 420 } else { 680 }, FLOOR, 392],
                allied,
                weapon: None,
            })
            .collect();
        let layout = base_skirmish_layout([1152, 144, 1024], units, vec![], vec![], vec![]);
        let arena = snapshot_arena(
            "screen-after-volley-test".into(),
            Split::Holdout,
            layout,
            100,
        );
        let rules = Arc::new(Tuning::disabled_zero());
        let origin = || restore_match(&arena, Arc::clone(&rules), Arc::clone(&rules), true);
        let mut ordinary = origin();
        while ordinary.tick < 80 && ordinary.battle.actors[0].fired == 0 {
            ordinary.step();
        }
        assert!(ordinary.battle.actors[0].fired > 0);
        let first = ordinary.enemy_ai_observation().unwrap().decision_tick;
        let plan = Plan {
            strategy: Strategy::AfterVolley,
            routes: vec![Route {
                actor: 0,
                point: [420, 562],
                exposed: 1,
                travel: 170,
                shot: false,
            }],
            features: [0; INPUTS],
            targeting: Targeting::Autonomous,
            move_while_reloading: false,
        };
        let (_, effects) = run_opening_recording(origin(), &plan, true, 100, false, true);
        let accepted = effects.orders.unwrap();
        assert_eq!(accepted.first().map(|(tick, _)| *tick), Some(first));
        assert!(accepted
            .iter()
            .all(|(_, order)| order.actor == 0 && matches!(order.order, AiOrder::Move(_))));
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
