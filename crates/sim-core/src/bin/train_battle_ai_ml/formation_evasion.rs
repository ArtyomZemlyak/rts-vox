use super::*;
use fx::Fx;
use sim_core::blast::battle::Weapon;

struct Approach {
    time: Fx,
    point: [Fx; 2],
    normal: [Fx; 2],
}

fn length(x: Fx, z: Fx) -> Fx {
    let scale = x.abs().max(z.abs());
    if scale == Fx::ZERO {
        return scale;
    }
    let x = x.div(scale);
    let z = z.div(scale);
    x.mul(x).add(z.mul(z)).sqrt().mul(scale)
}

fn round_to_int(value: Fx) -> i32 {
    let half = Fx::from_ratio(1, 2);
    if value < Fx::ZERO {
        value.sub(half).to_int_trunc()
    } else {
        value.add(half).to_int_trunc()
    }
}

fn approach(
    position: [Fx; 3],
    step: [Fx; 3],
    center: [i32; 2],
    bounds: ([i32; 3], [i32; 3]),
    span: u32,
) -> Option<Approach> {
    let speed = length(step[0], step[2]);
    if speed < Fx::from_ratio(1, 10) {
        return None;
    }
    let direction = [step[0].div(speed), step[2].div(speed)];
    let center = center.map(Fx::from_int);
    let dx = center[0].sub(position[0]);
    let dz = center[1].sub(position[2]);
    let time = dx.mul(direction[0]).add(dz.mul(direction[1])).div(speed);
    if !(Fx::from_int(4)..=Fx::from_int(span.min(i32::MAX as u32) as i32)).contains(&time) {
        return None;
    }
    let y = position[1].add(step[1].mul(time));
    if !(Fx::from_int(bounds.0[1] - 12)..=Fx::from_int(bounds.1[1] + 12)).contains(&y) {
        return None;
    }
    let point = [
        position[0].add(step[0].mul(time)),
        position[2].add(step[2].mul(time)),
    ];
    let width = (bounds.1[0] - bounds.0[0]).max(bounds.1[2] - bounds.0[2]);
    if length(center[0].sub(point[0]), center[1].sub(point[1]))
        > Fx::from_ratio(width, 2).add(Fx::from_int(12))
    {
        return None;
    }
    Some(Approach {
        time,
        point,
        normal: [direction[1].neg(), direction[0]],
    })
}

pub(super) fn proposals(
    world: &BlastRange,
    observation: &Observation,
    allied: bool,
    reloading_only: bool,
    used: &[bool],
) -> Option<Decision> {
    let span = world.enemy_ai_tuning().decision_ticks;
    let mut best: Option<(Fx, i32, Decision)> = None;
    for actor in observation.units.iter().filter(|actor| {
        actor.allied == allied
            && actor.alive
            && actor.armed
            && actor.can_reposition
            && !used[actor.id]
    }) {
        if under_shield(world, actor)
            || (reloading_only
                && world
                    .battle_reload_until(actor.id)
                    .unwrap_or(observation.decision_tick)
                    <= observation.decision_tick)
        {
            continue;
        }
        let body = &world.units[actor.id];
        let bounds = body.bounds();
        let ground = height(world, actor);
        for round in world.battle.rounds.iter().filter(|round| {
            round.fired_by_allied(world) != allied && round.weapon != Weapon::MachineGun
        }) {
            let step = std::array::from_fn(|i| round.pos[i].sub(round.previous[i]));
            let Some(incoming) = approach(round.pos, step, actor.position, bounds, span) else {
                continue;
            };
            for direction in [-96, 96].map(Fx::from_int) {
                let point = std::array::from_fn(|i| {
                    actor.position[i] + round_to_int(direction.mul(incoming.normal[i]))
                });
                if !(48..observation.size[0] as i32 - 48).contains(&point[0])
                    || !(48..observation.size[2] as i32 - 48).contains(&point[1])
                    || (ground_top_near(&world.world, point[0], point[1], ground) - ground).abs()
                        > 12
                {
                    continue;
                }
                let clearance = observation
                    .units
                    .iter()
                    .filter(|other| other.alive && other.id != actor.id)
                    .map(|other| dist_euclid(other.position, point))
                    .min()
                    .unwrap_or(1024);
                if clearance < 70 {
                    continue;
                }
                let separation = round_to_int(
                    Fx::from_int(point[0])
                        .sub(incoming.point[0])
                        .mul(incoming.normal[0])
                        .add(
                            Fx::from_int(point[1])
                                .sub(incoming.point[1])
                                .mul(incoming.normal[1]),
                        )
                        .abs(),
                );
                if best.is_none_or(|(time, gap, _)| {
                    incoming.time < time || (incoming.time == time && separation > gap)
                }) {
                    best = Some((
                        incoming.time,
                        separation,
                        Decision {
                            actor: actor.id,
                            order: AiOrder::Move(point),
                        },
                    ));
                }
            }
        }
    }
    best.map(|(_, _, decision)| decision)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approach_requires_a_forward_intersection_near_the_unit() {
        let body = ([80, 8, 80], [120, 26, 120]);
        let project = |position: [i32; 3], step: [i32; 3]| {
            approach(
                position.map(Fx::from_int),
                step.map(Fx::from_int),
                [100, 100],
                body,
                20,
            )
        };
        let hit = project([20, 20, 100], [8, 0, 0]).unwrap();
        assert_eq!(
            (hit.time, hit.normal),
            (Fx::from_int(10), [Fx::ZERO, Fx::from_int(1)])
        );
        assert!(project([20, 20, 100], [-8, 0, 0]).is_none());
        assert!(project([20, 20, 145], [8, 0, 0]).is_none());
        assert!(project([20, 70, 100], [8, 0, 0]).is_none());
    }
}
