//! Optional mineral contest. Factions are independent of the local player's
//! colour. Changing a seat never changes a position, a voxel or a body slot.
use crate::range::{RangeLayout, RangeUnitKind};
use crate::range_economy::RangeEconomy;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Faction {
    Terrans,
    Cybers,
    Aliens,
    Mycelium,
}

impl Faction {
    pub const ALL: [Self; 4] = [Self::Terrans, Self::Cybers, Self::Aliens, Self::Mycelium];

    pub const fn replicates(self) -> bool {
        matches!(self, Self::Terrans | Self::Cybers)
    }

    pub const fn objective_unit(self) -> RangeUnitKind {
        match self {
            Self::Mycelium => RangeUnitKind::Base,
            _ => RangeUnitKind::Commander,
        }
    }
}

/// Production targets are upper limits, not an initial grant of machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Industry {
    pub crawlers: u8,
    pub hubs: u8,
    pub growth_percent: u8,
}

/// The local electrical grid powers the coupler. The other input is the
/// energy available through this coupler from subspace per game second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fabricator {
    pub grid_power: u64,
    pub flux_per_second: u64,
    pub energy_per_mass: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Contest {
    pub player: Faction,
    pub rival: Faction,
    pub machine_quota: u64,
    pub colony_quota: u64,
    pub seconds: u32,
    /// Per-tool solid cutting capacity in thousandths. No limit in legacy layouts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_permille: Option<u16>,
    pub terrans: Industry,
    pub cybers: Industry,
    pub fabricator: Fabricator,
}

impl Contest {
    pub fn stock() -> Self {
        ron::from_str(include_str!("../../../data/mineral-frontier.ron"))
            .expect("bundled mineral competition rules")
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    /// Fractional edits use the absolute tick, with no credit bank or slot priority.
    /// Never return a spurious empty face for a working tool (rail borers go idle).
    pub fn drill_limit(&self, nominal: u32, tick: u32) -> u32 {
        let Some(factor) = self.drill_permille else {
            return nominal;
        };
        let scaled = u64::from(nominal) * u64::from(factor);
        let remainder = scaled % 1000;
        let carry = (u64::from(tick) * remainder % 1000 + remainder) / 1000;
        (scaled / 1000 + carry).max(1).min(u64::from(nominal)) as u32
    }

    pub fn faction(self, allied: bool) -> Faction {
        if allied {
            self.player
        } else {
            self.rival
        }
    }

    pub fn quota(self, allied: bool) -> u64 {
        if self.faction(allied) == Faction::Mycelium {
            self.colony_quota
        } else {
            self.machine_quota
        }
    }

    pub fn industry(self, allied: bool) -> Option<Industry> {
        match self.faction(allied) {
            Faction::Terrans => Some(self.terrans),
            Faction::Cybers => Some(self.cybers),
            _ => None,
        }
    }

    pub fn ticks(self) -> u32 {
        self.seconds.saturating_mul(crate::clock::HZ)
    }

    pub fn validate(self, map: &RangeLayout) -> Result<(), String> {
        if !map.battle || map.endless_battle || map.expedition.is_some() {
            return Err("a mineral contest needs its own battle objective".into());
        }
        if self.player == self.rival
            || map
                .economy
                .as_ref()
                .is_none_or(|e| e.bank.is_none() || e.production.is_none() || e.balance.is_none())
        {
            return Err(
                "a mineral contest needs two different factions and a production economy".into(),
            );
        }
        for side in [true, false] {
            let faction = self.faction(side);
            if map.colony.is_some_and(|seed| seed.allied == side) != (faction == Faction::Mycelium)
            {
                return Err("the local faction needs the colony on its own side".into());
            }
            if !map
                .units
                .iter()
                .any(|unit| unit.allied == side && unit.kind == faction.objective_unit())
            {
                return Err(
                    "each expedition needs its commander and the colony needs a base".into(),
                );
            }
        }
        let fab = self.fabricator;
        if self
            .drill_permille
            .is_some_and(|n| !(1..=1000).contains(&n))
        {
            return Err("drill_permille must be in 1..=1000".into());
        }
        if !(1..=86_400).contains(&self.seconds)
            || self.seconds.checked_mul(crate::clock::HZ).is_none()
            || [self.machine_quota, self.colony_quota]
                .iter()
                .any(|n| !(1..=1_u64 << 48).contains(n))
            || [self.terrans, self.cybers].iter().any(|r| {
                !(1..=32).contains(&r.crawlers)
                    || !(1..=32).contains(&r.hubs)
                    || r.growth_percent > 100
            })
            || !(1..=1_000_000_000).contains(&fab.grid_power)
            || !(1..=1_000_000).contains(&fab.energy_per_mass)
            || !(fab.energy_per_mass..=1_000_000_000_000).contains(&fab.flux_per_second)
        {
            return Err("mineral contest parameters outside supported bounds".into());
        }
        Ok(())
    }

    /// Bind the requested seats to an existing field. If the fungus is on
    /// the far side, swap ownership in place. Keep implicit chassis facings.
    /// Existing maps with side-specific economies can set frontier directly.
    pub fn deploy(self, mut map: RangeLayout) -> Result<RangeLayout, String> {
        if let Some(seed) = map.colony.as_ref() {
            if seed.allied != (self.player == Faction::Mycelium) {
                if map.ready.as_ref().is_some_and(|s| {
                    s.store != 0 || !s.construction.is_empty() || !s.production.is_empty()
                }) || !map.rails.is_empty()
                    || !map.rail_trains.is_empty()
                {
                    return Err(
                        "use explicit faction seats for a map with side-specific assets".into(),
                    );
                }
                let yaws = (0..map.units.len()).map(|i| map.unit_yaw(i)).collect();
                map.unit_yaws = yaws;
                for unit in &mut map.units {
                    unit.allied = !unit.allied;
                }
                if let Some(ready) = &mut map.ready {
                    if let Some(enemy) = &mut ready.enemy_commander_stock {
                        std::mem::swap(&mut ready.commander_stock, enemy);
                    }
                }
                if let Some(seed) = &mut map.colony {
                    seed.allied = !seed.allied;
                }
            }
        }
        map.economy.get_or_insert_with(RangeEconomy::stock);
        map.frontier = Some(self);
        map.validate()?;
        Ok(map)
    }

    /// The client, geological audit and saved-match runner must activate the
    /// same seats and opening stock on authored colony maps.
    pub fn colony_field(self, raw: RangeLayout) -> Result<RangeLayout, String> {
        if raw.colony.is_none() {
            return Err("a colony encounter needs a root".into());
        }
        let mut map = self.deploy(raw)?;
        let stock = map
            .economy
            .as_ref()
            .and_then(|e| e.balance.as_ref())
            .ok_or("missing starting balance")?
            .initial_matter;
        map.ready
            .get_or_insert_with(Default::default)
            .commander_stock = stock;
        map.validate()?;
        Ok(map)
    }
}

/// Bundled encounter. The geological and mechanical layout is shared by
/// every seat. A separate rules file can rebalance it without rebaking art.
pub fn living_veins(player: Faction, rival: Faction) -> Result<RangeLayout, String> {
    let raw = RangeLayout::from_ron(include_str!("../../../data/range-living-veins.ron"))?;
    let rules = Contest {
        player,
        rival,
        ..Contest::stock()
    };
    rules.colony_field(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontier_pace_is_optional_and_preserves_legacy_ron() {
        let old = Contest::stock();
        assert_eq!(old.drill_permille, None);
        let text = ron::to_string(&old).unwrap();
        assert!(!text.contains("drill_permille"));
        assert_eq!(Contest::from_ron(&text), Ok(old));
        let new = Contest {
            drill_permille: Some(40),
            ..old
        };
        assert_eq!(Contest::from_ron(&ron::to_string(&new).unwrap()), Ok(new));
    }

    #[test]
    fn frontier_pace_gives_each_tool_its_own_rate_at_any_tick() {
        let mut rules = Contest::stock();
        for full in [None, Some(1000)] {
            rules.drill_permille = full;
            assert_eq!(rules.drill_limit(u32::MAX, u32::MAX), u32::MAX);
        }
        for factor in [40, 65, 120, 200] {
            rules.drill_permille = Some(factor);
            assert_eq!(rules.drill_limit(0, u32::MAX), 0);
            assert_eq!(rules.drill_limit(1, u32::MAX), 1);
            for nominal in [768, 2048] {
                let sum: u32 = (9999..10999).map(|t| rules.drill_limit(nominal, t)).sum();
                assert_eq!(sum, nominal * u32::from(factor));
            }
        }
    }

    #[test]
    fn living_seats_keep_body_indices_and_facing() {
        for visitor in [Faction::Terrans, Faction::Cybers, Faction::Aliens] {
            let a = living_veins(visitor, Faction::Mycelium).unwrap();
            let b = living_veins(Faction::Mycelium, visitor).unwrap();
            assert_eq!(a.unit_bodies, b.unit_bodies);
            assert_eq!(a.blocks, b.blocks);
            assert!(!a.colony.unwrap().allied);
            assert!(b.colony.unwrap().allied);
            assert_eq!(a.units.len(), b.units.len());
            for (i, (u, v)) in a.units.iter().zip(&b.units).enumerate() {
                assert_ne!(u.allied, v.allied);
                assert_eq!((u.kind, u.at, a.unit_yaw(i)), (v.kind, v.at, b.unit_yaw(i)));
            }
            assert_eq!(RangeLayout::from_ron(&a.to_ron().unwrap()).unwrap(), a);
        }
    }

    #[test]
    fn reject_mismatched_colony_and_degenerate_rules() {
        use Faction::*;
        assert!(living_veins(Terrans, Cybers).is_err());
        assert!(living_veins(Mycelium, Mycelium).is_err());
        let mut map = living_veins(Aliens, Mycelium).unwrap();
        let mut r = map.frontier.unwrap();
        for bad in [0, 1001] {
            r.drill_permille = Some(bad);
            assert!(r.validate(&map).is_err());
        }
        r = map.frontier.unwrap();
        r.fabricator.energy_per_mass = 0;
        assert!(r.validate(&map).is_err());
        r = map.frontier.unwrap();
        r.terrans.growth_percent = 101;
        assert!(r.validate(&map).is_err());
        r = map.frontier.unwrap();
        r.cybers.crawlers = 0;
        assert!(r.validate(&map).is_err());
        r = map.frontier.unwrap();
        r.colony_quota = 0;
        assert!(r.validate(&map).is_err());
        map.endless_battle = true;
        assert!(map.validate().is_err());
    }

    #[test]
    fn older_layouts_do_not_opt_in_or_gain_a_new_field() {
        let mut map = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        assert!(map.frontier.is_none());
        assert!(!map.to_ron().unwrap().contains("frontier"));
        map.frontier = Some(Contest::stock());
        assert!(map.validate().is_err());
    }
}
