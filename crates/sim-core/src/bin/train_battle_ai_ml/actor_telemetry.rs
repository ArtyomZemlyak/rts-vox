use super::*;

pub(super) type ActorFrame = [i64; 16];

pub(super) fn frame(world: &BlastRange, allied: bool) -> Vec<ActorFrame> {
    let position = |id: usize| world.units[id].motion.pos.map(|component| component.to_int_trunc());
    world.units.iter().enumerate().filter(|(id, _)| world.allied(*id) == allied).map(|(id, unit)| {
        let motion = &unit.motion;
        let actor = &world.battle.actors[id];
        let [x, y, z] = position(id);
        let [goal_x, goal_z] = motion.destination.unwrap_or([x, z]);
        let target = actor.target.filter(|&target| world.units.get(target).is_some_and(|other| other.status.alive));
        let [tx, ty, tz] = target.map_or([x, y, z], position);
        [
            id as i64, i64::from(unit.status.alive), i64::from(unit.status.weapon),
            i64::from(x), i64::from(y), i64::from(z), i64::from(motion.destination.is_some()),
            i64::from(x.abs_diff(goal_x)) + i64::from(z.abs_diff(goal_z)), i64::from(motion.blocked),
            i64::from(motion.partial_path), i64::from(actor.fired),
            world.battle_reload_until(id).map_or(-1, |tick| i64::from(tick.saturating_sub(world.tick))),
            target.map_or(-1, |id| id as i64),
            i64::from(x.abs_diff(tx)) + i64::from(y.abs_diff(ty)) + i64::from(z.abs_diff(tz)),
            world.battle.fire_gate(id).map_or(-1, |gate| gate as i64),
            i64::from(motion.enabled),
        ]
    }).collect()
}
