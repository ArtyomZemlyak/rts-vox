//! Interpret one authoritative impulse consistently in the terrain,
//! foliage, plume, transient light and wreck passes. No simulation edits.
use modding::explosion::{Delivery, ExplosionConfig};
use sim_core::blast::{
    battle::{Impact, Weapon as BattleWeapon},
    BlastRange,
};

pub fn cold(c: &ExplosionConfig) -> bool {
    c.delivery == Delivery::Blast
        && c.material_energy_j == 0
        && c.heat_units == 0
        && c.gas_fuel_milli == 0
}

/// A scenario charge can be planted between two steps, including before
/// the first step of a save. It has no actor and no battle impact record.
pub fn charge_this_tick(sim: &BlastRange) -> Option<(Impact, ExplosionConfig)> {
    if !sim.battle_mode()
        || sim.config.delivery != Delivery::Blast
        || sim.impact_tick.checked_add(1) != Some(sim.tick)
    {
        return None;
    }
    let at = sim.impact?;
    let mut c = sim.config;
    let weapon = if cold(&c) {
        BattleWeapon::Annihilation
    } else if c.motion == modding::explosion::ProjectileMotion::Direct {
        BattleWeapon::Energy
    } else {
        BattleWeapon::Blast
    };
    if let Some(pressure) = sim.impact_pressure() {
        let milli = (u64::from(pressure) * 1000 / u64::from(c.energy.max(1)))
            .clamp(1, 1_000_000_000) as u32;
        c.gas_source_radius = c.gas_radius_at_power(milli);
        c.energy = pressure;
    }
    let from = [at[0], at[1] + 1, at[2]];
    Some((Impact { weapon, at, from }, c))
}
