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
    ready_shooters_with_cover(world, observation, allied, target_id, false)
}

pub(super) fn ready_shooters_with_cover(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    target_id: Option<usize>,
    screened: bool,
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
                        && firing_lane(
                            world,
                            actor,
                            height(world, actor),
                            target,
                            height(world, target),
                            screened,
                        )
                })
        })
        .map(|actor| actor.id)
        .collect()
}

pub(super) fn routes_for(
    world: &BlastRange,
    observation: &Observation,
    actor: &UnitObservation,
    profile: PositionProfile,
    target_id: Option<usize>,
) -> Vec<Route> {
    firing_routes(world, observation, actor, profile, target_id, false)
}

pub(super) fn firing_routes(
    world: &BlastRange,
    observation: &Observation,
    actor: &UnitObservation,
    profile: PositionProfile,
    target_id: Option<usize>,
    screened: bool,
) -> Vec<Route> {
    route_choices(world, observation, actor, profile, target_id, screened)
        .into_iter()
        .map(|choice| choice.route)
        .collect()
}

#[derive(Clone, Copy)]
struct RouteChoice {
    route: Route,
    cost: i64,
}

fn route_choices(
    world: &BlastRange,
    observation: &Observation,
    actor: &UnitObservation,
    profile: PositionProfile,
    target_id: Option<usize>,
    screened: bool,
) -> Vec<RouteChoice> {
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
                let at = |part| {
                    std::array::from_fn::<_, 2, _>(|axis| {
                        actor.position[axis] + (point[axis] - actor.position[axis]) * part / 5
                    })
                };
                let floor = |[x, z]: [i32; 2]| ground_top_near(&world.world, x, z, y);
                if (1..=5).any(|part| (floor(at(part)) - y).abs() > 16) {
                    continue;
                }
                let destination = UnitObservation {
                    position: point,
                    ..*actor
                };
                let floor_y = floor(point);
                if !firing_lane(
                    world,
                    &destination,
                    floor_y,
                    target,
                    height(world, target),
                    screened,
                ) {
                    continue;
                }
                let exposure = |unit: &UnitObservation, floor| {
                    enemies
                        .iter()
                        .filter(|enemy| {
                            firing_lane(world, enemy, height(world, enemy), unit, floor, screened)
                        })
                        .count()
                };
                let exposed = exposure(&destination, floor_y);
                let transit = if screened {
                    (1..5)
                        .map(|part| {
                            let position = at(part);
                            let passing = UnitObservation { position, ..*actor };
                            exposure(&passing, floor(position)) as i64
                        })
                        .sum()
                } else {
                    0
                };
                let route = Route {
                    actor: actor.id,
                    point,
                    exposed,
                    travel,
                    shot: true,
                };
                routes.push(RouteChoice {
                    route,
                    cost: travel + exposed as i64 * profile.exposure_cost + transit * 36,
                });
            }
        }
    }
    routes.sort_by_key(|choice| (choice.cost, choice.route.point));
    let mut points = BTreeSet::new();
    routes.retain(|choice| points.insert(choice.route.point));
    routes.truncate(ROUTES_PER_ACTOR);
    routes
}

fn shield_crossing(from: [i64; 3], to: [i64; 3], radius: i64, arc: bool) -> bool {
    let dot = |a: [i64; 3], b: [i64; 3]| {
        a.into_iter()
            .zip(b)
            .map(|(a, b)| a as i128 * b as i128)
            .sum::<i128>()
    };
    let radius_sq = i128::from(radius).pow(2);
    let start_sq = dot(from, from);
    let inside_start = start_sq <= radius_sq;
    let inside_end = dot(to, to) <= radius_sq;
    if inside_start || inside_end {
        return inside_start != inside_end;
    }
    if arc {
        return false;
    }
    let direction = std::array::from_fn(|axis| to[axis] - from[axis]);
    let length_sq = dot(direction, direction);
    let projection = -dot(from, direction);
    projection > 0
        && projection < length_sq
        && (start_sq - radius_sq) * length_sq <= projection * projection
}

pub(super) fn firing_lane(
    world: &BlastRange,
    actor: &UnitObservation,
    y: i32,
    target: &UnitObservation,
    target_y: i32,
    screened: bool,
) -> bool {
    firing_terrain(world, actor, y, target, target_y, screened).is_some()
}

pub(in super::super) fn firing_terrain(
    world: &BlastRange,
    actor: &UnitObservation,
    y: i32,
    target: &UnitObservation,
    target_y: i32,
    screened: bool,
) -> Option<sim_core::battle_ai_ml::TerrainLos> {
    if !actor.in_weapon_reach(target) {
        return None;
    }
    let arc = actor.kind.artillery();
    if screened
        && world.shields.iter().any(|shield| {
            let relative = |[x, z]: [i32; 2], y: i32| {
                std::array::from_fn(|axis| i64::from([x, y, z][axis]) - i64::from(shield.at[axis]))
            };
            shield.standing()
                && shield_crossing(
                    relative(actor.position, y + 12),
                    relative(target.position, target_y + 10),
                    i64::from(shield.radius),
                    arc,
                )
        })
    {
        return None;
    }
    let los = terrain_los_features(&world.world, actor.position, y, target.position, target_y);
    (los.los_clear || (arc && los.arc_clear)).then_some(los)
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

pub(super) fn split_approaches(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    target_limit: usize,
) -> Vec<Option<(usize, [Route; 2])>> {
    let own: Vec<_> = observation
        .units
        .iter()
        .filter(|unit| unit.allied == allied && unit.alive && unit.armed)
        .collect();
    let enemies: Vec<_> = observation
        .units
        .iter()
        .filter(|unit| unit.allied != allied && unit.alive && unit.armed)
        .collect();
    if own.iter().filter(|unit| unit.can_reposition).count() < 2
        || own
            .iter()
            .any(|unit| enemies.iter().any(|enemy| unit.in_weapon_reach(enemy)))
    {
        return Vec::new();
    }

    let mut threats: Vec<_> = enemies
        .into_iter()
        .map(|enemy| {
            let threatened = own
                .iter()
                .filter(|ally| enemy.in_weapon_reach(ally))
                .count();
            (enemy, threatened)
        })
        .filter(|(_, threatened)| *threatened > 0)
        .collect();
    threats.sort_by_key(|(enemy, threatened)| {
        (Reverse(enemy.kind.artillery()), Reverse(*threatened), enemy.id)
    });
    let center = std::array::from_fn::<_, 2, _>(|axis| {
        own.iter()
            .map(|unit| i64::from(unit.position[axis]))
            .sum::<i64>()
            / own.len() as i64
    });
    threats
        .into_iter()
        .take(target_limit)
        .map(|(target, _)| {
            split_routes(world, observation, &own, target, center).map(|routes| (target.id, routes))
        })
        .collect()
}

fn split_routes(
    world: &BlastRange,
    observation: &Observation,
    own: &[&UnitObservation],
    target: &UnitObservation,
    center: [i64; 2],
) -> Option<[Route; 2]> {
    let target_point = target.position.map(i64::from);
    let [dx, dz] = std::array::from_fn(|axis| target_point[axis] - center[axis]);
    let lateral_min = PATH_GAP * (dx * dx + dz * dz).isqrt().max(1);
    let profile = PositionProfile {
        standoffs: [78, 60],
        lateral: 152,
        exposure_cost: 144,
    };
    let mut left = Vec::new();
    let mut right = Vec::new();
    for actor in own.iter().filter(|actor| actor.can_reposition) {
        for route in firing_routes(world, observation, actor, profile, Some(target.id), true) {
            let lateral = dx * (i64::from(route.point[1]) - center[1])
                - dz * (i64::from(route.point[0]) - center[0]);
            if lateral <= -lateral_min {
                left.push(route);
            } else if lateral >= lateral_min {
                right.push(route);
            }
        }
    }
    left.iter()
        .flat_map(|a| right.iter().map(move |b| (a, b)))
        .filter(|(a, b)| a.actor != b.actor && compatible(observation, a, b))
        .min_by_key(|(a, b)| {
            (
                a.exposed + b.exposed,
                a.travel.max(b.travel),
                a.travel.abs_diff(b.travel),
                a.actor,
                b.actor,
                a.point,
                b.point,
            )
        })
        .map(|(a, b)| [*a, *b])
}

fn assign(
    observation: &Observation,
    candidates: &[Vec<RouteChoice>],
    current: &mut Vec<RouteChoice>,
    best: &mut Vec<RouteChoice>,
    best_cost: &mut i64,
) {
    let Some((next, remainder)) = candidates.split_first() else {
        let lo = current
            .iter()
            .map(|choice| choice.route.travel)
            .min()
            .unwrap_or(0);
        let hi = current
            .iter()
            .map(|choice| choice.route.travel)
            .max()
            .unwrap_or(0);
        let cost = current.iter().map(|choice| choice.cost).sum::<i64>() + (hi - lo);
        if (current.len(), Reverse(cost)) > (best.len(), Reverse(*best_cost)) {
            *best_cost = cost;
            best.clone_from(current);
        }
        return;
    };
    if current.len() + candidates.len() < best.len() {
        return;
    }
    for &choice in next {
        if current
            .iter()
            .all(|other| compatible(observation, &choice.route, &other.route))
        {
            current.push(choice);
            assign(observation, remainder, current, best, best_cost);
            current.pop();
        }
    }
    assign(observation, remainder, current, best, best_cost);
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
    position_routes_with_cover(world, observation, allied, ready, profile, target_id, false)
}

pub(super) fn position_routes_with_cover(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    ready: &[usize],
    profile: PositionProfile,
    target_id: Option<usize>,
    screened: bool,
) -> Vec<Route> {
    let candidates: Vec<_> = observation
        .units
        .iter()
        .filter(|actor| {
            actor.allied == allied && actor.armed && actor.alive && actor.can_reposition
        })
        .filter(|actor| !ready.contains(&actor.id))
        .map(|actor| route_choices(world, observation, actor, profile, target_id, screened))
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
    );
    chosen.into_iter().map(|choice| choice.route).collect()
}

pub(super) fn suppression_routes(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
) -> Vec<Route> {
    let active = observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.armed);
    let (own, foes): (Vec<&UnitObservation>, Vec<&UnitObservation>) =
        active.partition(|unit| unit.allied == allied);
    let mut candidates = Vec::new();
    for actor in own.into_iter().filter(|actor| actor.can_reposition) {
        let y = height(world, actor);
        if foes
            .iter()
            .any(|foe| firing_lane(world, actor, y, foe, height(world, foe), true))
        {
            continue;
        }
        let threat = |foe: &UnitObservation, defender: &UnitObservation, ground| {
            // The Spider's beam breaks a stock dome in one sample.
            let screen = foe.kind != RangeUnitKind::Spider;
            firing_lane(world, foe, height(world, foe), defender, ground, screen)
        };
        let Some(source) = foes
            .iter()
            .copied()
            .filter(|foe| threat(foe, actor, y))
            .max_by_key(|foe| {
                (
                    i64::from(foe.attack_ranges[actor.kind.index()])
                        - dist_euclid(foe.position, actor.position),
                    Reverse(foe.id),
                )
            })
        else {
            continue;
        };
        let exposure = |unit: &UnitObservation, ground| {
            usize::from(threat(source, unit, ground))
                + foes.iter().filter(|foe| threat(foe, unit, ground)).count()
        };
        let before = exposure(actor, y);
        let dx = i64::from(actor.position[0]) - i64::from(source.position[0]);
        let dz = i64::from(actor.position[1]) - i64::from(source.position[1]);
        let span = (dx * dx + dz * dz).isqrt().max(1);
        let headings = [
            [dx, dz],
            [(dx - dz) * 181 / 256, (dz + dx) * 181 / 256],
            [(dx + dz) * 181 / 256, (dz - dx) * 181 / 256],
            [-dz, dx],
            [dz, -dx],
        ];
        let mut routes = Vec::new();
        for heading in headings {
            for step in [96, 192, 320, 480, 640] {
                let point = std::array::from_fn(|axis| {
                    actor.position[axis] + (heading[axis] * step / span) as i32
                });
                if !(64..observation.size[0] as i32 - 64).contains(&point[0])
                    || !(64..observation.size[2] as i32 - 64).contains(&point[1])
                    || observation.units.iter().any(|unit| {
                        unit.id != actor.id && unit.alive && dist_euclid(point, unit.position) < 80
                    })
                {
                    continue;
                }
                let mut risk = [0; 3];
                for (index, risk) in risk.iter_mut().enumerate() {
                    let position = std::array::from_fn(|axis| {
                        actor.position[axis]
                            + (point[axis] - actor.position[axis]) * (index as i32 + 1) / 3
                    });
                    let ground = ground_top_near(&world.world, position[0], position[1], y);
                    if (ground - y).abs() > 16 {
                        *risk = before + 1;
                        break;
                    }
                    *risk = exposure(&UnitObservation { position, ..*actor }, ground);
                }
                if risk.iter().any(|&count| count > before) || risk[2] >= before {
                    continue;
                }
                let route = Route {
                    actor: actor.id,
                    point,
                    exposed: risk[2],
                    travel: dist_euclid(actor.position, point),
                    shot: false,
                };
                let cost = route.travel + (risk[0] * 168 + risk[1] * 112 + risk[2] * 224) as i64;
                routes.push(RouteChoice { route, cost });
            }
        }
        routes.sort_by_key(|choice| (choice.cost, choice.route.point));
        routes.truncate(ROUTES_PER_ACTOR);
        if !routes.is_empty() {
            candidates.push(routes);
        }
        if candidates.len() == 4 {
            break;
        }
    }
    let mut chosen = Vec::new();
    let mut best_cost = i64::MAX;
    assign(
        observation,
        &candidates,
        &mut Vec::new(),
        &mut chosen,
        &mut best_cost,
    );
    chosen.into_iter().map(|choice| choice.route).collect()
}

#[cfg(test)]
mod tests {
    use super::shield_crossing;

    #[test]
    fn direct_lane_detects_crossings_between_outside_endpoints() {
        assert!(shield_crossing([-30, 0, 0], [30, 0, 0], 20, false));
        assert!(!shield_crossing([-30, 21, 0], [30, 21, 0], 20, false));
        assert!(!shield_crossing([21, 0, 0], [30, 0, 0], 20, false));
        assert!(!shield_crossing([-10, 0, 0], [10, 0, 0], 20, false));
        for arc in [false, true] {
            assert!(shield_crossing([10, 0, 0], [30, 0, 0], 20, arc));
            assert!(shield_crossing([30, 0, 0], [10, 0, 0], 20, arc));
        }
    }
}
