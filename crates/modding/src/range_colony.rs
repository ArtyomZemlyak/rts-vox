//! Authored settings for one emergent colony. Coordinates and reach are
//! integer world cells. A map without a colony keeps its existing RON bytes.
use crate::range::RangeLayout;
use serde::{Deserialize, Serialize};

/// Structural bound shared by authored seeds and the network and assault codecs.
/// Existing scenarios keep their own smaller growth and capacity budgets.
// Slot ids and the attack cursor are u32. Spare capacity here never
// grants extra steps, extra searches or permissions to a smaller seed.
pub const MAX_NODES: u32 = 32_768;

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
    /// Diagnostic layouts can start with a completed survey. Ordinary
    /// colonies must discover their own veins, including on older maps.
    #[serde(default, skip_serializing_if = "unexplored")]
    pub surveyed: bool,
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
    /// Optional profile for a blind search. Omission keeps historic map bytes
    /// and uses the engine profile at the time a new colony is started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub growth: Option<Growth>,
}

fn unexplored(surveyed: &bool) -> bool {
    !*surveyed
}

/// Foraging profile. Distances in world cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Growth {
    pub smell: u16,
    pub range_limit: u16,
    pub fork_interval: u16,
    pub frond: u16,
    pub idle_ticks: u16,
    pub side_stride: u16,
    /// Lateral steering amplitude in 1/64 of a forward step.
    pub bend: u16,
    /// Cadence for a new lateral bud from a working conduit.
    pub bud_ticks: u16,
    /// Keep this fraction of the graph available for tip turnover.
    pub renewal_percent: u16,
}

impl Growth {
    pub fn stock() -> Self {
        let g: Self = ron::from_str(include_str!("../../../data/range-mycelium-growth.ron"))
            .expect("mycelium growth settings");
        assert!(g.valid());
        g
    }

    pub fn valid(self) -> bool {
        let g = self;
        (1..=64).contains(&g.smell)
            && (g.smell..=256).contains(&g.range_limit)
            && (4..=128).contains(&g.fork_interval)
            && (4..=128).contains(&g.frond)
            && g.idle_ticks > 0
            && (2..=16).contains(&g.side_stride)
            && (1..=64).contains(&g.bend)
            && (1..=128).contains(&g.bud_ticks)
            && (1..=25).contains(&g.renewal_percent)
    }
}

/// Choose a reproducible resource layout before spawning any colony. N is
/// the number of authored mineral boxes, not the number of exposed faces.
/// Preserve edit order, including non-mineral cuts and cover. Discovery,
/// allocation, support and harvest still run on the resulting world.
pub fn ore_prefix(mut layout: RangeLayout, count: usize) -> Result<RangeLayout, String> {
    if layout.colony.is_none() {
        return Err("selecting colony ore requires a colony layout".into());
    }
    let mut total = 0;
    layout.blocks.retain(|b| {
        if !matches!(b.material, 17..=19) {
            return true;
        }
        total += 1;
        total <= count
    });
    if total < count {
        return Err(format!("requested {count} ore blocks but the map has {total}"));
    }
    layout.validate()?;
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colony_ore_prefix_preserves_terrain_and_interleaved_edits() {
        let mut map = RangeLayout::from_ron(include_str!("../../../data/range-mycelium-branches.ron")).unwrap();
        let mut cover = map.blocks[1].clone();
        cover.material = 6;
        map.blocks.insert(1, cover.clone());
        let mut other = map.blocks[5].clone();
        other.material = 1;
        map.blocks.push(other.clone());
        assert!(ore_prefix(map.clone(), 11).is_err());
        assert!(ore_prefix(map.clone(), 10).unwrap() == map);
        let mut expected = map.clone();
        expected.blocks = vec![map.blocks[0].clone(), cover, other];
        assert!(ore_prefix(map.clone(), 1).unwrap() == expected);
        map.colony = None;
        assert!(ore_prefix(map, 1).is_err());
    }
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
            || !(1..=MAX_NODES).contains(&self.max_nodes)
            || !(1..=4096).contains(&self.search_budget)
            || !(1..=512).contains(&self.growth_budget)
            || !(1..=1024).contains(&self.packet_limit)
            || !(1..=128).contains(&self.hops_per_tick)
            || self.reinforcement == 0
            || self.decay == 0
            || !(1..=1200).contains(&self.step_ticks)
            || !(1..=1200).contains(&self.seize_ticks)
            || self.growth.is_some_and(|g| self.surveyed || !g.valid())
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
