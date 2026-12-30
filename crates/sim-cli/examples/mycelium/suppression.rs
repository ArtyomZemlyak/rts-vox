//! A reproducible manual raid. Only confirmed transfers in the colony's public
//! view give us control. The planner sees unit silhouettes, friendly readiness,
//! coarse reach and positions, never ore, mining activity or the opponent's orders.
use super::{BlastRange, Kind, Order, HZ};
use sim_core::blast::ai::UnitObservation as Unit;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Raid {
    hulls: BTreeMap<usize, Trophy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Unarmed,
    NoTarget,
    InRange,
    Approaching,
    Lost,
}

#[derive(Default)]
struct Trophy {
    captured: u32,
    state: Option<State>,
    previous_fire: u32,
    shots: u64,
    target: Option<usize>,
    stalled: Option<(usize, u32)>,
    advanced: u32,
    distance: u64,
    first: Option<u32>,
    first_order: Option<u32>,
    eligible: u32,
    issued: u32,
    retained: u32,
    reachable: u32,
    unarmed: u32,
    no_target: u32,
}

fn separation(a: &Unit, b: &Unit) -> u64 {
    let dx = i64::from(a.position[0]) - i64::from(b.position[0]);
    let dz = i64::from(a.position[1]) - i64::from(b.position[1]);
    (dx.unsigned_abs()
        .pow(2)
        .saturating_add(dz.unsigned_abs().pow(2)))
    .isqrt()
}

// Close industrial targets come first. A crawler that is out of reach
// should not tempt a disabled tank to drop an attack it can still make.
// Keep an equivalent target so the turret does not continually lose aim.
fn choose<'a>(u: &Unit, units: &'a [Unit], avoid: Option<usize>) -> Option<&'a Unit> {
    if !u.armed || !u.alive || !u.allied {
        return None;
    }
    units
        .iter()
        .filter(|v| v.alive && !v.allied && u.attack_ranges[v.kind.index()] > 0)
        .filter_map(|v| {
            let close = u.in_weapon_reach(v);
            if !close && !u.can_reposition && !u.mobile {
                return None;
            }
            let role = match v.kind {
                Kind::GrebenStorage => 0,
                Kind::Crawler => 1,
                Kind::Commander => 2,
                Kind::PowerPlantT1 | Kind::PowerPlantT2 | Kind::PowerPlantT3 => 3,
                _ => return None,
            };
            let distance = separation(u, v);
            let excess = distance.saturating_sub(u.attack_ranges[v.kind.index()] as u64);
            // A nearer economic target beats a long cross-country chase.
            let class = if close { role } else { 4 + u8::from(role >= 2) };
            let rank = (
                Some(v.id) == avoid,
                class,
                u.ordered_target != Some(v.id),
                excess,
                role,
                distance,
                v.position,
                v.id,
            );
            Some((rank, v))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, v)| v)
}

impl Trophy {
    fn state(&mut self, t: u32, id: usize, status: State) {
        if self.state != Some(status) {
            println!("FRONTIER_TROPHY_STATE tick={t} actor={id} state={status:?}");
            self.state = Some(status);
        }
    }
}

impl Raid {
    pub(super) fn owns(&self, id: usize) -> bool {
        self.hulls.contains_key(&id)
    }
    pub(super) fn observe(&mut self, r: &BlastRange) {
        let t = r.tick;
        if let Some(view) = r.colony_view() {
            for a in view.attacks.iter().filter(|a| a.captured) {
                let id = a.unit;
                if self.hulls.contains_key(&id) || !r.allied(id) {
                    continue;
                }
                let u = &r.units[id];
                println!(
                    "FRONTIER_TROPHY tick={t} actor={id} kind={:?} confirmed=true",
                    u.kind
                );
                self.hulls.insert(
                    id,
                    Trophy {
                        captured: t,
                        previous_fire: r.battle.actors[id].fired,
                        advanced: t,
                        ..Default::default()
                    },
                );
            }
        }
        for (&id, h) in &mut self.hulls {
            if h.state == Some(State::Lost) {
                continue;
            }
            let Some(actor) = r.battle.actors.get(id) else {
                h.state(t, id, State::Lost);
                continue;
            };
            let shots = actor.fired.wrapping_sub(h.previous_fire);
            if shots > 0 {
                h.shots += u64::from(shots);
                h.advanced = t;
                h.previous_fire = actor.fired;
            }
            if !r.allied(id) || !r.units[id].status.alive {
                h.state(t, id, State::Lost);
            }
        }
    }

    pub(super) fn issue(&mut self, r: &mut BlastRange) -> Result<Vec<(usize, Order)>, String> {
        let mut changes = Vec::new();
        if !self.hulls.values().any(|h| h.state != Some(State::Lost)) {
            return Ok(changes);
        }
        let view = r
            .enemy_ai_observation()
            .ok_or("missing tactical observation")?;
        let t = r.tick;
        for (&id, h) in &mut self.hulls {
            if h.state == Some(State::Lost) {
                continue;
            }
            let actor = view
                .units
                .get(id)
                .filter(|a| a.id == id && a.alive && a.allied)
                .ok_or_else(|| format!("trophy roster mismatch at tick={t} actor={id}"))?;
            if !actor.armed {
                h.unarmed += 1;
                h.state(t, id, State::Unarmed);
                continue;
            }
            if let Some(target) = h
                .target
                .and_then(|i| view.units.get(i))
                .filter(|u| u.alive && !u.allied)
            {
                let d = separation(actor, target);
                if d < h.distance {
                    h.distance = d;
                    h.advanced = t;
                }
                // Coarse range can be blocked by a ridge or a destroyed
                // engine. Allow pursuit and reload before trying a new aim.
                if t.saturating_sub(h.advanced) >= 3 * HZ
                    && r.battle_reload_until(id).is_none_or(|ready| t >= ready)
                    && r.battle_charge(id).is_none()
                {
                    h.stalled = Some((target.id, t.saturating_add(3 * HZ)));
                    h.advanced = t;
                }
            }
            let avoid = h.stalled.filter(|(_, until)| t < *until).map(|(i, _)| i);
            let Some(goal) = choose(actor, &view.units, avoid) else {
                h.no_target += 1;
                h.state(t, id, State::NoTarget);
                continue;
            };
            let close = actor.in_weapon_reach(goal);
            h.reachable += u32::from(close);
            h.eligible += 1;
            if h.first.is_none() {
                h.first = Some(t);
                println!(
                    "FRONTIER_TROPHY_READY tick={t} actor={id} target={} kind={:?} adopted={}",
                    goal.id,
                    goal.kind,
                    actor.ordered_target == Some(goal.id)
                );
            }
            h.state(
                t,
                id,
                if close {
                    State::InRange
                } else {
                    State::Approaching
                },
            );
            if h.target != Some(goal.id) {
                h.target = Some(goal.id);
                h.distance = separation(actor, goal);
                h.advanced = t;
            }
            if actor.ordered_target == Some(goal.id) {
                h.retained += 1;
                continue;
            }
            let order = Order::Attack(goal.id);
            if !r.battle_order(id, order, None) || r.battle.actors[id].order != order {
                return Err(format!("tick={t} trophy={id} rejected={order:?}"));
            }
            h.first_order.get_or_insert(t);
            h.issued += 1;
            println!("FRONTIER_ORDER tick={t} actor={id} order={order:?} trophy=true target_kind={:?} in_range={close} distance_dm={} prior_stalled={}",goal.kind,h.distance,avoid.is_some());
            changes.push((id, order));
        }
        Ok(changes)
    }

    // Verify the order again after every other controller has run. A
    // grouped player order must never overwrite an adopted hull's task.
    pub(super) fn verify_orders(&self, r: &BlastRange) -> Result<(), String> {
        for (&id, h) in &self.hulls {
            if matches!(h.state, Some(State::InRange | State::Approaching))
                && r.battle.actors[id].order != Order::Attack(h.target.ok_or("missing raid goal")?)
            {
                return Err(format!("tick={} actor={id} lost raid order", r.tick));
            }
        }
        Ok(())
    }

    pub(super) fn report(&self) -> Result<(), String> {
        let mut total = 0;
        let mut orders = 0;
        for (&id, h) in &self.hulls {
            if h.eligible != h.issued + h.retained {
                return Err(format!("uncovered opportunities actor={id}"));
            }
            total += u64::from(h.eligible);
            orders += u64::from(h.issued);
            println!("FRONTIER_TROPHY_END actor={id} captured={} first_ready={:?} first_order={:?} eligible_ticks={} issued={} maintained_ticks={} in_range_ticks={} unarmed_ticks={} unavailable_ticks={} fire_delta={} last_state={:?}",h.captured,h.first,h.first_order,h.eligible,h.issued,h.retained,h.reachable,h.unarmed,h.no_target,h.shots,h.state);
        }
        println!(
            "FRONTIER_RAID captures={} eligible_ticks={total} orders={orders} missed=0",
            self.hulls.len()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(id: usize, kind: Kind, x: i32) -> Unit {
        Unit {
            id,
            kind,
            allied: false,
            alive: true,
            armed: false,
            mobile: false,
            can_reposition: false,
            position: [x, 0],
            ordered_target: None,
            attack_ranges: [0; Kind::COUNT],
        }
    }
    #[test]
    fn frontier_suppression_prefers_live_reachable_mines_and_keeps_good_aim() {
        let mut u = actor(0, Kind::Tank, 0);
        u.allied = true;
        u.armed = true;
        u.mobile = true;
        u.attack_ranges.fill(100);
        let mut others = [
            actor(28, Kind::GrebenStorage, 300),
            actor(4, Kind::Crawler, 65),
            actor(23, Kind::Commander, 48),
            actor(11, Kind::GrebenStorage, 55),
        ];
        others[3].allied = true;
        assert_eq!(choose(&u, &others, None).unwrap().id, 4);
        others[0].position = [75, 0];
        assert_eq!(choose(&u, &others, None).unwrap().id, 28);
        assert_eq!(choose(&u, &others, Some(28)).unwrap().id, 4);
        others[3].allied = false;
        u.ordered_target = Some(28);
        assert_eq!(choose(&u, &others, None).unwrap().id, 28);
        others[0].alive = false;
        assert_eq!(choose(&u, &others, None).unwrap().id, 11);
        others.reverse();
        assert_eq!(choose(&u, &others, None).unwrap().id, 11);
    }

    #[test]
    fn frontier_suppression_requires_own_weapon_and_does_not_chase_without_an_engine() {
        let mut u = actor(0, Kind::Tank, 0);
        u.allied = true;
        u.attack_ranges.fill(100);
        let v = [actor(5, Kind::Crawler, 102)];
        assert!(choose(&u, &v, None).is_none());
        u.armed = true;
        assert!(choose(&u, &v, None).is_none());
        u.can_reposition = true;
        assert_eq!(choose(&u, &v, None).unwrap().id, 5);
        u.attack_ranges.fill(0);
        assert!(choose(&u, &v, None).is_none());
    }
}
