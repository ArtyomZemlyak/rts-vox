//! Fixed-roster expedition on the original Proving Ground v2 survey.
//! Slots are permanent. A reserve may be destroyed before its activation tick.
use crate::range::{RangeLayout, RangeStrata, RangeUnitDef, RangeUnitKind};
use crate::range_economy::RangeEconomy;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Wave {
    pub first: usize,
    pub seconds: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Objective {
    pub base: usize,
    pub carrier: usize,
    pub first_guard: usize,
    pub waves: Vec<Wave>,
    pub site: [i32; 2],
    pub dock: [i32; 2],
    pub home_radius: i32,
    pub contest_radius: i32,
    pub hold_seconds: u32,
}

impl Objective {
    pub fn ticks(&self) -> u32 {
        self.hold_seconds * crate::clock::HZ
    }

    pub fn guards(&self) -> std::ops::Range<usize> {
        self.first_guard..self.waves[0].first
    }

    pub fn reserve(&self, slot: usize, ticks: u32) -> bool {
        self.waves
            .iter()
            .rev()
            .find(|w| slot >= w.first)
            .is_some_and(|wave| ticks < wave.seconds * crate::clock::HZ)
    }

    pub fn face(&self, layout: &RangeLayout) -> [i32; 3] {
        [self.site[0], layout.ground_level - 1, self.site[1]]
    }

    pub fn validate(&self, map: &RangeLayout) -> Result<(), String> {
        let inside =
            |[x, z]: [i32; 2]| x > 0 && z > 0 && x < map.size[0] as i32 && z < map.size[2] as i32;
        let roster = &map.units;
        if !map.battle
            || map.idle_enemies
            || map.endless_battle
            || map.ready.is_some()
            || map.strata.is_none()
            || !inside(self.dock)
            || !inside(self.site)
            || !(1..=16384).contains(&self.home_radius)
            || !(1..=16384).contains(&self.contest_radius)
            || !(1..=3600).contains(&self.hold_seconds)
            || self.first_guard >= roster.len()
            || self.waves.is_empty()
            || self.waves[0].first <= self.first_guard
            || self
                .waves
                .iter()
                .any(|w| w.first >= roster.len() || w.seconds >= self.hold_seconds)
            || self
                .waves
                .windows(2)
                .any(|w| w[0].first >= w[1].first || w[0].seconds >= w[1].seconds)
            || roster
                .iter()
                .enumerate()
                .any(|(i, u)| u.allied != (i < self.first_guard))
            || !roster
                .get(self.base)
                .is_some_and(|u| u.allied && u.kind == RangeUnitKind::Base)
            || !roster
                .get(self.carrier)
                .is_some_and(|u| u.allied && u.kind == RangeUnitKind::Crawler)
            || !map.economy.as_ref().is_some_and(|e| {
                e.bank.is_none()
                    && e.mining_regions.is_none()
                    && e.kind(RangeUnitKind::Crawler).is_some_and(|k| k.tank > 0)
            })
        {
            return Err("invalid expedition objectives, roster or drilling equipment".into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    objective: Objective,
    units: Vec<RangeUnitDef>,
    acquisition: i32,
    economy: RangeEconomy,
    strata: RangeStrata,
}

pub fn layout() -> Result<RangeLayout, String> {
    let mut map = RangeLayout::from_ron(include_str!("../../../data/range-proving-ground-v2.ron"))?;
    let preset: Preset =
        ron::from_str(include_str!("../../../data/expedition.ron")).map_err(|e| e.to_string())?;
    map.units = preset.units;
    map.clear_unit_bodies();
    map.unit_yaws.clear();
    map.auto_attack_range = preset.acquisition;
    map.economy = Some(preset.economy);
    map.strata = Some(preset.strata);
    map.ready = None;
    map.expedition = Some(preset.objective);
    map.validate()?;
    Ok(map)
}
