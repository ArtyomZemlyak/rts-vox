//! A colony Base can direct one ordinary branch toward a chosen sector.
//! The only persistent input is the existing battle order. The marker
//! never creates a target, a new root, a source of matter or a terrain probe.
use super::{BlastRange, Network, Seed};
use crate::blast::{battle::Order, RangeUnitKind};
use modding::range_frontier::Faction;

impl BlastRange {
    fn guide_seed(&self, id: usize) -> Option<Seed> {
        if self.units.get(id)?.kind != RangeUnitKind::Base {
            return None;
        }
        let map = self.layout.as_ref()?;
        let seed = map.colony?;
        (!seed.surveyed
            && self.allied(id) == seed.allied
            && map.frontier?.faction(seed.allied) == Faction::Mycelium)
            .then_some(seed)
    }

    fn marker_in_reach(&self, id: usize, [x, z]: [i32; 2]) -> bool {
        let Some(seed) = self.guide_seed(id) else {
            return false;
        };
        let dx = i64::from(x) - i64::from(seed.root[0]);
        let dz = i64::from(z) - i64::from(seed.root[2]);
        let r = i64::from(seed.reach);
        dx.abs() <= r && dz.abs() <= r && dx * dx + dz * dz <= r * r
    }

    fn live_guide(&self, id: usize) -> bool {
        self.guide_seed(id).is_some()
            && self.units[id].status.alive
            && !self.unit_under_construction(id)
    }

    // A render replica has its own initial skeleton. Only the published
    // projection is refreshed there. Gameplay must use the authoritative net.
    fn guide_root_live(&self) -> bool {
        if self.replica_mode {
            self.colony_view()
                .and_then(|v| v.nodes.first())
                .is_some_and(|n| n.live)
        } else {
            self.colony.as_ref().is_some_and(|c| c.net.nodes()[0].live)
        }
    }

    pub(in crate::blast) fn can_direct_colony(&self, id: usize, point: [i32; 2]) -> bool {
        self.live_guide(id) && self.marker_in_reach(id, point) && self.guide_root_live()
    }

    /// Only the owner gets a control and a marker, even when inspecting an enemy Base.
    pub fn local_colony_base(&self, id: usize) -> bool {
        self.live_guide(id) && self.allied(id)
    }

    pub fn local_colony_marker(&self, id: usize) -> Option<[i32; 2]> {
        if !self.local_colony_base(id) {
            return None;
        }
        match self.battle.actors.get(id)?.order {
            Order::Rally(at) => Some(at),
            _ => None,
        }
    }

    pub fn local_colony_root_lost(&self) -> bool {
        self.faction(true) == Some(Faction::Mycelium) && !self.guide_root_live()
    }

    pub(super) fn valid_colony_orders(&self) -> bool {
        self.battle.actors.iter().enumerate().all(|(id, actor)| {
            let Order::Rally(p) = actor.order else {
                return true;
            };
            self.units[id].kind != RangeUnitKind::Base || self.marker_in_reach(id, p)
        })
    }

    pub(super) fn colony_focus(&self, net: &Network) -> Option<[i32; 2]> {
        if !net.focus_due() || !net.nodes()[0].live {
            return None;
        }
        // Stable actor order on maps with several Bases. No pass over the
        // colony, and no roster scan between scheduled branching opportunities.
        self.battle
            .actors
            .iter()
            .enumerate()
            .find_map(|(id, actor)| match actor.order {
                Order::Rally(at) if self.live_guide(id) && self.marker_in_reach(id, at) => Some(at),
                _ => None,
            })
    }
}

#[cfg(test)]
#[path = "range_colony_guidance_tests.rs"]
mod tests;
