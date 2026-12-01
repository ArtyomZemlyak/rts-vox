use super::*;

const POSITION_GAP: i64 = 126;
const PATH_GAP: i64 = 72;
const ROUTES_PER_ACTOR: usize = 6;

#[derive(Clone, Copy)]
pub(super) struct PositionProfile {
    pub standoffs: [i64; 2],
    pub lateral: i64,
    pub exposure_cost: i64,
}

const STANDARD: PositionProfile = PositionProfile {
    standoffs: [82, 65],
    lateral: 104,
    exposure_cost: 112,
};

pub(super) fn ready_shooters(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) -> Vec<usize> {
    ready_shooters_for(world, observation, allied, None)
}

pub(super) fn ready_shooters_for(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    target_id: Option<usize>,
) -> Vec<usize> {
    observation
        .units
        .iter()
        .filter(|actor| {
            actor.alive
                && actor.armed
                && actor.allied == allied
                && observation.units.iter().any(|target| {
                    target.alive
                        && target.armed
                        && target.allied != allied
                        && target_id.is_none_or(|id| id == target.id)
                        && fire_line(world, actor, height(world, actor), target)
                })
        })
        .map(|actor| actor.id)
        .collect()
}

fn routes_for(
    world: &BlastRange,
    observation: &Observation,
    actor: &UnitObservation,
    profile: PositionProfile,
    target_id: Option<usize>,
) -> Vec<Route> {
    let enemies: Vec<_> = observation
        .units
        .iter()
        .filter(|target| target.alive && target.armed && target.allied != actor.allied)
        .collect();
    let mut routes = Vec::new();
    let y = height(world, actor);
    for target in enemies
        .iter()
        .filter(|target| target_id.is_none_or(|id| id == target.id))
    {
        let reach = i64::from(actor.attack_ranges[target.kind.index()]);
        if reach <= 0 {
            continue;
        }
        let dx = i64::from(actor.position[0]) - i64::from(target.position[0]);
        let dz = i64::from(actor.position[1]) - i64::from(target.position[1]);
        let current = (dx * dx + dz * dz).isqrt().max(1);
        for reach_pct in profile.standoffs {
            let distance = reach * reach_pct / 100;
            let lane = profile.lateral;
            for lateral in [0, -lane, lane, -2 * lane, 2 * lane] {
                let point = [
                    (i64::from(target.position[0]) + (dx * distance - dz * lateral) / current)
                        as i32,
                    (i64::from(target.position[1]) + (dz * distance + dx * lateral) / current)
                        as i32,
                ];
                let inside = (64..observation.size[0] as i32 - 64).contains(&point[0])
                    && (64..observation.size[2] as i32 - 64).contains(&point[1]);
                let travel = dist_euclid(actor.position, point);
                if !inside
                    || !(64..=960).contains(&travel)
                    || observation.units.iter().any(|unit| {
                        unit.id != actor.id && unit.alive && dist_euclid(point, unit.position) < 80
                    })
                {
                    continue;
                }
                let floor = |part| {
                    let at = std::array::from_fn::<_, 2, _>(|axis| {
                        actor.position[axis] + (point[axis] - actor.position[axis]) * part / 5
                    });
                    ground_top_near(&world.world, at[0], at[1], y)
                };
                if (1..=5).any(|part| (floor(part) - y).abs() > 16) {
                    continue;
                }
                let destination = UnitObservation {
                    position: point,
                    ..*actor
                };
                let floor_y = floor(5);
                if !fire_line(world, &destination, floor_y, target) {
                    continue;
                }
                let exposed = enemies
                    .iter()
                    .filter(|enemy| {
                        if !enemy.in_weapon_reach(&destination) {
                            return false;
                        }
                        let los = terrain_los_features(
                            &world.world,
                            enemy.position,
                            height(world, enemy),
                            point,
                            floor_y,
                        );
                        los.los_clear || (enemy.kind.artillery() && los.arc_clear)
                    })
                    .count();
                routes.push(Route {
                    actor: actor.id,
                    point,
                    exposed,
                    travel,
                    shot: true,
                });
            }
        }
    }
    routes.sort_by_key(|route| (route_cost(route, profile), route.point));
    let mut points = BTreeSet::new();
    routes.retain(|route| points.insert(route.point));
    routes.truncate(ROUTES_PER_ACTOR);
    routes
}

fn route_cost(route: &Route, profile: PositionProfile) -> i64 {
    route.travel + route.exposed as i64 * profile.exposure_cost
}

pub(super) fn compatible(observation: &Observation, a: &Route, b: &Route) -> bool {
    if dist_euclid(a.point, b.point) < POSITION_GAP {
        return false;
    }
    let midpoint = |route: &Route| {
        let start = observation.units[route.actor].position;
        [
            (start[0] + route.point[0]) / 2,
            (start[1] + route.point[1]) / 2,
        ]
    };
    dist_euclid(midpoint(a), midpoint(b)) >= PATH_GAP
}

fn assign(
    observation: &Observation,
    candidates: &[Vec<Route>],
    current: &mut Vec<Route>,
    best: &mut Vec<Route>,
    best_cost: &mut i64,
    profile: PositionProfile,
) {
    let Some((next, remainder)) = candidates.split_first() else {
        let lo = current.iter().map(|route| route.travel).min().unwrap_or(0);
        let hi = current.iter().map(|route| route.travel).max().unwrap_or(0);
        let cost = current
            .iter()
            .map(|route| route_cost(route, profile))
            .sum::<i64>()
            + (hi - lo);
        if (current.len(), Reverse(cost)) > (best.len(), Reverse(*best_cost)) {
            *best_cost = cost;
            best.clone_from(current);
        }
        return;
    };
    if current.len() + candidates.len() < best.len() {
        return;
    }
    for &route in next {
        if current
            .iter()
            .all(|other| compatible(observation, &route, other))
        {
            current.push(route);
            assign(observation, remainder, current, best, best_cost, profile);
            current.pop();
        }
    }
    assign(observation, remainder, current, best, best_cost, profile);
}

pub(super) fn position_routes(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    ready: &[usize],
) -> Vec<Route> {
    position_routes_with_profile(world, observation, allied, ready, STANDARD)
}

pub(super) fn position_routes_with_profile(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    ready: &[usize],
    profile: PositionProfile,
) -> Vec<Route> {
    position_routes_for(world, observation, allied, ready, profile, None)
}

pub(super) fn position_routes_for(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    ready: &[usize],
    profile: PositionProfile,
    target_id: Option<usize>,
) -> Vec<Route> {
    let candidates: Vec<_> = observation
        .units
        .iter()
        .filter(|actor| {
            actor.allied == allied && actor.armed && actor.alive && actor.can_reposition
        })
        .filter(|actor| !ready.contains(&actor.id))
        .map(|actor| routes_for(world, observation, actor, profile, target_id))
        .filter(|options| !options.is_empty())
        .take(4)
        .collect();
    let mut chosen = Vec::new();
    let mut best_cost = i64::MAX;
    assign(
        observation,
        &candidates,
        &mut Vec::new(),
        &mut chosen,
        &mut best_cost,
        profile,
    );
    chosen
}
