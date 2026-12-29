//! Authored settings for one emergent colony. Coordinates and reach are
//! integer world cells. A map without a colony keeps its existing RON bytes.
use crate::range::RangeLayout;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Attack {
    #[default]
    Off,
    Bind,
    Bore,
    Seize,
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    /// First free cell above a solid surface.
    pub root: [i32; 3],
    pub reach: u32,
    pub allied: bool,
    pub max_nodes: u32,
    pub search_budget: u32,
    pub growth_budget: u32,
    pub packet_limit: u32,
    pub hops_per_tick: u32,
    pub reinforcement: u16,
    pub decay: u16,
    #[serde(default)]
    pub attack: Attack,
    pub step_ticks: u16,
    pub seize_ticks: u16,
}

impl Seed {
    pub fn validate(&self, map: &RangeLayout) -> Result<(), String> {
        if self
            .root
            .iter()
            .zip(map.size)
            .any(|(&p, side)| p <= 0 || p as u32 >= side.saturating_sub(1))
            || self.root[1] < 2
            || !(4..=1024).contains(&self.reach)
            || !(1..=8192).contains(&self.max_nodes)
            || !(1..=4096).contains(&self.search_budget)
            || !(1..=512).contains(&self.growth_budget)
            || !(1..=1024).contains(&self.packet_limit)
            || !(1..=128).contains(&self.hops_per_tick)
            || self.reinforcement == 0
            || self.decay == 0
            || !(1..=1200).contains(&self.step_ticks)
            || !(1..=1200).contains(&self.seize_ticks)
        {
            return Err("colony root or growth settings are out of range".into());
        }
        if !self.allied && map.economy.as_ref().is_none_or(|e| e.bank.is_none()) {
            return Err("the opposing colony needs a second store".into());
        }
        if self.attack != Attack::Off && !map.battle {
            return Err("colony contact attacks need a battle roster".into());
        }
        Ok(())
    }
}
