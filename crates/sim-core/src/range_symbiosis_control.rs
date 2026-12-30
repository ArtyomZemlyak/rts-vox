//! Compiled as a child of battle so firing state stays private to this module.
use super::{ai, stop_active_beam, BlastRange, Order};

impl BlastRange {
    pub(in crate::blast) fn transfer_colony_control(&mut self, id: usize, side: bool) -> bool {
        if id >= self.units.len() || id >= self.battle.actors.len() || self.allied(id) == side {
            return false;
        }
        let placed = self.layout.as_ref().map_or(0, |r| r.units.len());
        let def = match id.checked_sub(placed) {
            None => self.layout.as_mut().and_then(|layout| {
                // An omitted authored yaw depends on the starting team.
                // Freeze only the necessary prefix before changing that team.
                while layout.unit_yaws.len() <= id {
                    let yaw = layout.unit_yaw(layout.unit_yaws.len());
                    layout.unit_yaws.push(yaw);
                }
                layout.units.get_mut(id)
            }),
            Some(index) => self.spawned.get_mut(index).map(|s| &mut s.def),
        };
        let Some(def) = def else { return false };
        def.allied = side;
        // A command plan belongs to its issuer. Revoke it before any
        // continuation can run, even if the hull is later taken back.
        self.clear_order_queue(id);
        // Old shots keep the faction of their launch. A later capture
        // toggles only rounds still in flight, including the newer salvo.
        for round in &mut self.battle.rounds {
            if round.owner == id {
                round.switched = !round.switched;
            }
        }
        // A mobile dome belongs to the captured hull now. Damage, charge,
        // position, overload and static shields are unaffected.
        for shield in &mut self.shields {
            if shield.owner_unit == Some(id) {
                shield.allied = Some(side);
            }
        }
        // Published frames already carry both rosters. Revision invalidates
        // the renderer's team-dependent mesh while preserving the slot and COW body.
        self.units[id].revision = self.units[id].revision.wrapping_add(1);
        for (i, actor) in self.battle.actors.iter_mut().enumerate() {
            let command = matches!(actor.order,
                Order::Attack(t) | Order::Repair(t) | Order::Support(t) if t == id);
            // A pre-existing manual ground shot can carry a cached target
            // from an older save. Its aim and charge do not belong to it.
            if actor.order.point().is_some() && actor.target == Some(id) {
                actor.target = None;
            }
            if i == id || command || actor.target == Some(id) {
                stop_active_beam(actor, self.units[i].kind, self.tick);
                actor.target = None;
                actor.charge = None;
                actor.burst = 0;
                actor.pursuit = 0;
                if i == id || command {
                    // The new owner chooses when to engage former allies.
                    actor.order = if i == id { Order::Hold } else { Order::Auto };
                    self.units[i].motion.stop();
                }
            }
        }
        if let Some(plan) = self.battle.ai.pending.as_mut() {
            plan.retain(|d| d.actor != id && !matches!(d.order, ai::AiOrder::Attack(t) if t == id));
        }
        true
    }
}
