use super::*;

pub(super) const COUNT: usize = 23;
pub(super) const INTERACTION_COUNT: usize = 18;
pub(super) type Inputs = [i64; COUNT];
pub(super) type ByAction = BTreeMap<[usize; 3], Inputs>;

pub(super) fn interactions(base: &[i64; FEATURE_COUNT], inputs: &Inputs) -> [i64; INTERACTION_COUNT] {
    let change_cover = inputs[16] - inputs[15];
    let change_target_lane = inputs[11] - inputs[10];
    let route_reload = base[6];
    let [_, enemy_ready, _, _, own_damage, enemy_damage, gap, shields, target_reload, aim_change,
         _, _, target_protected, target_ready, allies_aiming, _, _, _, outgoing, incoming,
         _, travel, progress] = *inputs;
    [
        (change_cover, incoming), (change_cover, enemy_damage), (change_cover, own_damage),
        (change_cover, route_reload), (outgoing, route_reload), (incoming, own_damage),
        (incoming, enemy_ready), (outgoing, travel), (travel, route_reload), (progress, own_damage),
        (change_target_lane, target_reload), (change_target_lane, aim_change),
        (target_protected, target_reload), (target_ready, own_damage), (allies_aiming, target_reload),
        (outgoing, allies_aiming), (incoming, shields), (gap, outgoing),
    ].map(|(a, b)| a * b / CONTACT_FEATURE_SCALE)
}

fn shielded(world: &BlastRange, [x, z]: [i32; 2]) -> bool {
    world.shields.iter().any(|shield| {
        shield.standing() && dist_euclid([x, z], [shield.at[0], shield.at[2]]) <= i64::from(shield.radius)
    })
}

fn height(world: &BlastRange, unit: &UnitObservation) -> i32 {
    world.units[unit.id].motion.pos[1].to_int_trunc()
}

fn reload(world: &BlastRange, unit: &UnitObservation) -> u32 {
    world.battle_reload_until(unit.id).unwrap_or(world.tick).saturating_sub(world.tick)
}

fn clear(world: &BlastRange, actor: &UnitObservation, y: i32, target: &UnitObservation, target_y: i32) -> bool {
    formation::firing_terrain(world, actor, y, target, target_y, true).is_some()
}

fn count(value: usize) -> i64 {
    value.min(4) as i64 * (CONTACT_FEATURE_SCALE / 4)
}

fn flag(value: bool) -> i64 {
    i64::from(value) * CONTACT_FEATURE_SCALE
}

fn signed(value: i64, saturated_at: i64) -> i64 {
    value.clamp(-saturated_at, saturated_at) * CONTACT_FEATURE_SCALE / saturated_at
}

struct Contact<'a> {
    world: &'a BlastRange,
    units: &'a [UnitObservation],
    own: Vec<&'a UnitObservation>,
    opponents: Vec<&'a UnitObservation>,
    interval: u32,
}

impl Contact<'_> {
    fn ready(&self, unit: &UnitObservation) -> bool {
        reload(self.world, unit) <= self.interval
    }

    fn mean_damage(&self, side: &[&UnitObservation]) -> i64 {
        side.iter().map(|unit| {
            let unit = &self.world.units[unit.id];
            let removed = unit.removed.len();
            let initial = sim_core::battle_ai_ml::unit_solid_voxels(unit).saturating_add(removed).max(1);
            (removed as i64 * CONTACT_FEATURE_SCALE) / initial as i64
        }).sum::<i64>() / side.len().max(1) as i64
    }

    fn state(&self) -> [i64; 8] {
        let closest = self.own.iter().flat_map(|x| self.opponents.iter().map(move |y| {
            dist_euclid(x.position, y.position)
        })).min().unwrap_or(1024);
        [
            count(self.own.iter().filter(|unit| self.ready(unit)).count()),
            count(self.opponents.iter().filter(|unit| self.ready(unit)).count()),
            count(self.own.iter().filter(|unit| shielded(self.world, unit.position)).count()),
            count(self.opponents.iter().filter(|unit| shielded(self.world, unit.position)).count()),
            self.mean_damage(&self.own), self.mean_damage(&self.opponents),
            signed(closest, 1024), count(self.world.shields.iter().filter(|shield| shield.standing()).count()),
        ]
    }

    fn target(&self, option: &Retarget) -> [i64; 7] {
        let world = self.world;
        let actor = &self.units[option.action.actor];
        let previous = &self.units[option.action.previous];
        let target = &self.units[option.destination];
        let aim = |unit: &UnitObservation| {
            i64::from(world.tactical_aim_wait(&world.battle, actor.id, actor.position, unit.position, world.tick))
        };
        let other_lanes = |unit: &UnitObservation| {
            count(self.own.iter().filter(|other| other.id != actor.id && self.ready(other)
                && clear(world, other, height(world, other), unit, height(world, unit))).count())
        };
        [
            signed(i64::from(reload(world, actor)), 80), signed(aim(target) - aim(previous), 80),
            flag(clear(world, actor, height(world, actor), previous, height(world, previous))),
            flag(clear(world, actor, height(world, actor), target, height(world, target))),
            flag(shielded(world, target.position)), flag(self.ready(target)) - flag(self.ready(previous)),
            other_lanes(target) - other_lanes(previous),
        ]
    }

    fn route(&self, option: &ContactWaypoint) -> [i64; 8] {
        let world = self.world;
        let actor = &self.units[option.actor];
        let target = &self.units[option.target];
        let at = UnitObservation { position: option.point, ..*actor };
        let source_y = height(world, actor);
        let goal_y = ground_top_near(&world.world, option.point[0], option.point[1], source_y);
        let middle = std::array::from_fn(|i| (actor.position[i] + option.point[i]) / 2);
        let lanes = |unit: &UnitObservation, y| {
            count(self.opponents.iter().filter(|enemy| self.ready(enemy)
                && clear(world, enemy, height(world, enemy), unit, y)).count())
        };
        let motion = &world.units[actor.id].motion;
        let movement = motion.destination.map_or(0, |goal| {
            dist_euclid(actor.position, goal) - dist_euclid(option.point, goal)
        });
        let travel = dist_euclid(actor.position, option.point) * i64::from(sim_core::TICKS_PER_SECOND)
            / i64::from(motion.speed.max(1));
        [
            flag(shielded(world, actor.position)), flag(shielded(world, at.position)), flag(shielded(world, middle)),
            flag(clear(world, &at, goal_y, target, height(world, target)))
                - flag(clear(world, actor, source_y, target, height(world, target))),
            lanes(&at, goal_y) - lanes(actor, source_y), signed(i64::from(goal_y - source_y), 16),
            signed(travel, 100), signed(movement, 128),
        ]
    }
}

pub(super) fn context(world: &BlastRange, state: &RecordedDecision) -> ByAction {
    for_plans(world, state, state.contact_options())
}

pub(super) fn for_plans(world: &BlastRange, state: &RecordedDecision, plans: Vec<Plan>) -> ByAction {
    let observation = world.enemy_ai_observation().expect("context observation");
    let (own, opponents) = observation.units.iter().filter(|unit| unit.alive && unit.armed)
        .partition(|unit| unit.allied == state.allied);
    let contact = Contact { world, units: &observation.units, own, opponents,
                            interval: world.enemy_ai_tuning().decision_ticks };
    let context = contact.state();
    plans.into_iter().map(|plan| {
        let (target, route) = state.options(plan);
        let aim = target.map_or([0; 7], |target| contact.target(target));
        let movement = route.map_or([0; 8], |route| contact.route(route));
        let mut inputs = [0; COUNT];
        inputs[..8].copy_from_slice(&context);
        inputs[8..15].copy_from_slice(&aim);
        inputs[15..].copy_from_slice(&movement);
        (contact_key(plan), inputs)
    }).collect()
}
