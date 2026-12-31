//! Pooled dynamic combat muzzle-flash and explosion ground-bounce point lights,
//! plus the unified 64-slot GPU `CombatLight` SSBO feeding both `tile_lights.wgsl`
//! and the 2-cascade multi-bounce voxel radiance cache (`radiance_cache_update.wgsl`).
//!
//! The Bevy `PointLight` entity pool remains strictly bounded to `MAX_COMBAT_LIGHTS` (`12`)
//! non-shadow-casting entities reused in-place with zero per-shot spawn/despawn churn,
//! while `GasInput::combat_lights` carries up to `MAX_GPU_COMBAT_LIGHTS` (`64`) ranked
//! dynamic combat lights (explosions, fires, muzzles, sparks, burning wrecks, tracers,
//! energetic/plasma/nuclear flashes, and shield hits/domes) so combat illumination
//! physically bounces off canyon walls, craters, and buildings.
//!
//! All decay curves are pure functions of authoritative simulation time so lights
//! freeze cleanly on pause, survive replay restore identically, and shut off in
//! `F3` voxel or metric diagnostic views.
use super::*;
use fire::timeline::{self, Kind};
use render::gas::radiance_cache::{
    self, CombatLightCandidate, COMBAT_LIGHT_FLAG_BOUNCE, COMBAT_LIGHT_FLAG_GAS_DUPLICATE,
};
use sim_core::blast::battle::Weapon as BattleWeapon;

pub const MAX_COMBAT_LIGHTS: usize = 12;
pub const MAX_GPU_COMBAT_LIGHTS: usize = radiance_cache::MAX_COMBAT_LIGHTS;

/// Calibrated conversion from Bevy PointLight lumens to radiance-cache linear flux
/// (`flux = rgb / (60.0 + d^2)` in `radiance_cache_update.wgsl`).
const LUMEN_TO_CACHE_RADIANCE: f32 = 1.1e-4;
const SHIELD_FLASH_CAP: usize = 32;
const SHIELD_HIT_MAX_AGE: f32 = 0.55;
const SHIELD_COLLAPSE_MAX_AGE: f32 = 0.95;

/// Warm incandescent amber-orange for kinetic/shell blasts & artillery muzzle flashes.
pub const AMBER_ORANGE: Color = Color::srgb(1.0, 0.56, 0.16);
/// Electric cyan for energy/quantum railgun muzzle flashes & blasts.
pub const ELECTRIC_CYAN: Color = Color::srgb(0.24, 0.86, 1.0);
/// Violet-magenta for annihilation muzzle flashes & blasts.
pub const VIOLET_MAGENTA: Color = Color::srgb(0.82, 0.36, 1.0);
/// Warm incandescent white-amber for in-flight nuclear munitions & flashes.
pub const NUCLEAR_AMBER: Color = Color::srgb(1.0, 0.86, 0.52);
/// Warm tracer glow for in-flight kinetic shells.
pub const TRACER_AMBER: Color = Color::srgb(1.0, 0.72, 0.30);
/// Electric cyan for shield field glow & deflection flashes.
pub const SHIELD_CYAN: Color = Color::srgb(0.22, 0.88, 1.0);
/// Hot overload orange for collapsing energy shields.
pub const SHIELD_COLLAPSE_ORANGE: Color = Color::srgb(1.0, 0.44, 0.16);

#[derive(Component)]
pub(super) struct CombatLightSlot(pub usize);

#[derive(Clone, Copy, Debug)]
struct ActiveLight {
    pos: Vec3,
    color: Color,
    intensity: f32,
    range: f32,
    radius: f32,
    born: f32,
}

#[derive(Clone, Copy, Debug)]
struct ShieldLightFlash {
    tick: u32,
    shield: usize,
    at: Vec3,
    born: f32,
    collapsed: bool,
}

#[derive(Resource, Default)]
pub(super) struct CombatLightPool {
    spawned: bool,
    generation: Option<u64>,
    last_tick: Option<u32>,
    scratch: Vec<ActiveLight>,
    gpu_scratch: Vec<CombatLightCandidate>,
    shield_flashes: Vec<ShieldLightFlash>,
    last_peak_radiance: f32,
    spike_counter: u32,
}

#[inline]
fn color_to_linear_vec3(color: Color) -> Vec3 {
    let lin = color.to_linear();
    Vec3::new(lin.red, lin.green, lin.blue)
}

/// Pure simulation-aged exponential decay with a smooth final-15% taper so
/// pooled lights never pop off abruptly at `max_age`.
#[inline]
fn eval_intensity(peak: f32, decay_rate: f32, max_age: f32, age: f32) -> f32 {
    if !age.is_finite() || age < 0.0 || age >= max_age || peak <= 0.0 || max_age <= 0.0 {
        return 0.0;
    }
    let exp_decay = (-age * decay_rate).exp();
    let tail = ((max_age - age) / (max_age * 0.15)).clamp(0.0, 1.0);
    let smooth_tail = tail * tail * (3.0 - 2.0 * tail);
    peak * exp_decay * smooth_tail
}

#[inline]
fn muzzle_color_and_profile(weapon: Option<BattleWeapon>, energy: bool, anni: bool) -> (Color, f32, f32, f32, f32, f32) {
    // Returns `(color, base_peak, base_range, radius, decay_rate, max_age)`.
    match weapon {
        Some(BattleWeapon::Nuclear) => (NUCLEAR_AMBER, 12_000_000.0, 68.0, 2.8, 8.0, 0.46),
        Some(BattleWeapon::Annihilation) => (VIOLET_MAGENTA, 11_000_000.0, 60.0, 2.5, 9.0, 0.42),
        Some(BattleWeapon::Energy) => (ELECTRIC_CYAN, 7_500_000.0, 48.0, 2.0, 11.0, 0.34),
        Some(_) => (AMBER_ORANGE, 5_500_000.0, 42.0, 1.8, 14.0, 0.28),
        None if anni => (VIOLET_MAGENTA, 11_000_000.0, 60.0, 2.5, 9.0, 0.42),
        None if energy => (ELECTRIC_CYAN, 7_500_000.0, 48.0, 2.0, 11.0, 0.34),
        None => (AMBER_ORANGE, 5_500_000.0, 42.0, 1.8, 14.0, 0.28),
    }
}

/// Intensity/range profile for active in-flight energetic & nuclear rounds.
/// Strictly lower intensity than fresh blasts (`>= 13.2M`) and fresh muzzles (`>= 3.85M`)
/// so impacts and muzzles always claim slots first inside `MAX_COMBAT_LIGHTS = 12`.
#[inline]
fn in_flight_round_profile(weapon: BattleWeapon) -> Option<(Color, f32, f32, f32)> {
    // Returns `(color, intensity, range, radius)`.
    match weapon {
        BattleWeapon::Nuclear => Some((NUCLEAR_AMBER, 3_600_000.0, 54.0, 2.4)),
        BattleWeapon::Annihilation => Some((VIOLET_MAGENTA, 3_200_000.0, 46.0, 2.0)),
        BattleWeapon::Energy => Some((ELECTRIC_CYAN, 2_400_000.0, 36.0, 1.4)),
        BattleWeapon::Flame => Some((AMBER_ORANGE, 1_800_000.0, 28.0, 1.2)),
        _ => None,
    }
}

/// Returns true when `gas_draw.wgsl` (`battle_energy_light` / solo direct flash)
/// ALREADY shades PBR meshes for this energetic source, preventing double-lighting (`C09`).
fn shaded_by_gas_energy(gas: Option<&GasInput>, pos: Vec3, is_impact: bool) -> bool {
    let Some(gas) = gas else {
        return false;
    };
    let params = &gas.params;
    if params.energy_count.w > 0.5 {
        let count = (params.energy_count.x.max(0.0) as usize).min(render::gas::ENERGY_SOURCES);
        for src in &params.energy_sources[..count] {
            if src.weapon.x < 0.5 || src.weapon.x > 3.5 {
                continue;
            }
            if is_impact {
                if src.control.z > 0.5 && src.energy.truncate().distance_squared(pos) <= 25.0 * 25.0
                {
                    return true;
                }
            } else if src.energy.w > 0.0 || src.beam.w > 0.0 {
                let centre = if src.energy.w > 0.0 {
                    src.energy.truncate()
                } else {
                    src.beam.truncate()
                };
                if centre.distance_squared(pos) <= 25.0 * 25.0 {
                    return true;
                }
            }
        }
    } else if params.weapon.z > 0.5 && params.weapon.x > 0.5 {
        if is_impact {
            if params.control.z > 0.5
                && params.energy.truncate().distance_squared(pos) <= 32.0 * 32.0
            {
                return true;
            }
        } else if params.energy.w > 0.0 || params.beam.w > 0.0 {
            let centre = if params.energy.w > 0.0 {
                params.energy.truncate()
            } else {
                params.beam.truncate()
            };
            if centre.distance_squared(pos) <= 32.0 * 32.0 {
                return true;
            }
        }
    }
    false
}

fn collect_active(
    scene: &Scene,
    fx: &fire::Effects,
    gas: Option<&GasInput>,
    now: f32,
    fraction: f32,
    out: &mut Vec<ActiveLight>,
) {
    out.clear();
    let sim = &scene.sim;
    let battle = sim.battle_mode();

    for e in &fx.timeline.events {
        let age = now - e.born;
        if age < 0.0 {
            continue;
        }
        match e.kind {
            Kind::Blast => {
                let scale = (e.radius / 22.0).clamp(0.6, 2.2);
                let intensity = eval_intensity(22_000_000.0 * scale, 4.2, 0.85, age);
                if intensity > 1.0 {
                    out.push(ActiveLight {
                        pos: e.at + Vec3::Y * (3.5 * scale.min(1.5)),
                        color: AMBER_ORANGE,
                        intensity,
                        range: (75.0 * scale).clamp(55.0, 145.0),
                        radius: 4.0,
                        born: e.born,
                    });
                }
            }
            Kind::Muzzle => {
                let weapon = if battle && e.source != u32::MAX {
                    sim.battle_weapon(e.source as usize)
                } else {
                    None
                };
                let (color, base_peak, base_range, radius, decay_rate, max_age) =
                    muzzle_color_and_profile(weapon, scene.energy, scene.anni);
                let scale = e.radius.clamp(0.7, 2.0);
                let intensity = eval_intensity(base_peak * scale, decay_rate, max_age, age);
                if intensity > 1.0 {
                    out.push(ActiveLight {
                        pos: e.at + e.axis.normalize_or_zero() * 1.2 + Vec3::Y * 0.6,
                        color,
                        intensity,
                        range: (base_range * scale).clamp(32.0, 96.0),
                        radius,
                        born: e.born,
                    });
                }
            }
            Kind::Metal => {
                let intensity = eval_intensity(4_000_000.0, 18.0, 0.22, age);
                if intensity > 1.0 {
                    out.push(ActiveLight {
                        pos: e.at + e.axis.normalize_or(Vec3::Y) * 1.5,
                        color: AMBER_ORANGE,
                        intensity,
                        range: 32.0,
                        radius: 1.5,
                        born: e.born,
                    });
                }
            }
            // Unit wrecks (`Kind::Wreck`) already have dedicated `fire::DeathLight` slots.
            Kind::Wreck | Kind::Splash | Kind::Wake => {}
        }
    }

    // Energy & annihilation battle impacts recorded in `fire::Effects`.
    for &(impact, tick) in fx.energy_impacts() {
        let born = timeline::seconds(tick, 0.0);
        let age = now - born;
        if age < 0.0 {
            continue;
        }
        let (color, peak, range, radius, decay_rate, max_age, lift) = match impact.weapon {
            BattleWeapon::Annihilation => (VIOLET_MAGENTA, 42_000_000.0, 115.0, 5.0, 3.4, 1.0, 5.5),
            BattleWeapon::Energy => (ELECTRIC_CYAN, 28_000_000.0, 88.0, 4.0, 5.0, 0.72, 4.5),
            _ => continue,
        };
        let pos = Vec3::from(impact.at.map(|v| v as f32)) + Vec3::Y * lift;
        if shaded_by_gas_energy(gas, pos, true) {
            continue;
        }
        let intensity = eval_intensity(peak, decay_rate, max_age, age);
        if intensity > 1.0 {
            out.push(ActiveLight {
                pos,
                color,
                intensity,
                range,
                radius,
                born,
            });
        }
    }

    // Active nuclear flash illumination from `fx.nuclear` (pure sim-time age curve).
    for (pos, color, norm, born) in fx.nuclear_illumination(now) {
        if shaded_by_gas_energy(gas, pos, false) {
            continue;
        }
        let intensity = 90_000_000.0 * norm;
        if intensity > 1.0 {
            out.push(ActiveLight {
                pos,
                color,
                intensity,
                range: 360.0,
                radius: 18.0,
                born,
            });
        }
    }

    // Active in-flight energetic (`Energy` / `Annihilation`), `Nuclear`, and `Flame` rounds,
    // interpolated with the exact `start.lerp(curr, fraction)` path used by `fire.rs::battle_energy`.
    if battle {
        let round_born = timeline::seconds(sim.tick, 0.0);
        for r in &sim.battle.rounds {
            let Some((color, intensity, range, radius)) = in_flight_round_profile(r.weapon) else {
                continue;
            };
            let start = Vec3::from(r.previous.map(|v| v.to_f64_lossy() as f32));
            let curr = Vec3::from(r.pos.map(|v| v.to_f64_lossy() as f32));
            let pos = start.lerp(curr, fraction);
            if r.weapon.energetic() && shaded_by_gas_energy(gas, pos, false) {
                continue;
            }
            out.push(ActiveLight {
                pos,
                color,
                intensity,
                range,
                radius,
                born: round_born,
            });
        }
    }

    // Solo-range (`!battle_mode`) direct energy/annihilation bolts on layout maps
    // (where legacy `BlastLight` is disabled).
    if !battle && sim.layout.is_some() && (scene.energy || scene.anni) {
        if let Some(at) = sim.impact {
            let born = timeline::seconds(sim.impact_tick.saturating_add(1), 0.0);
            let age = now - born;
            let (color, peak, range, radius, decay_rate, max_age, lift) = if scene.anni {
                (VIOLET_MAGENTA, 42_000_000.0, 115.0, 5.0, 3.4, 1.0, 5.5)
            } else {
                (ELECTRIC_CYAN, 28_000_000.0, 88.0, 4.0, 5.0, 0.72, 4.5)
            };
            let pos = Vec3::from(at.map(|v| v as f32)) + Vec3::Y * lift;
            if !shaded_by_gas_energy(gas, pos, true) {
                let intensity = eval_intensity(peak, decay_rate, max_age, age);
                if intensity > 1.0 {
                    out.push(ActiveLight {
                        pos,
                        color,
                        intensity,
                        range,
                        radius,
                        born,
                    });
                }
            }
        }
        if sim.fire_tick > 0 {
            let born = timeline::seconds(sim.fire_tick.saturating_add(1), 0.0);
            let age = now - born;
            let (color, peak, range, radius, decay_rate, max_age) =
                muzzle_color_and_profile(None, scene.energy, scene.anni);
            let intensity = eval_intensity(peak, decay_rate, max_age, age);
            if intensity > 1.0 {
                let muzzle = sim.muzzle();
                let pos = Vec3::from(muzzle.map(|v| v.to_f64_lossy() as f32)) + Vec3::Y * 0.6;
                if !shaded_by_gas_energy(gas, pos, false) {
                    out.push(ActiveLight {
                        pos,
                        color,
                        intensity,
                        range,
                        radius,
                        born,
                    });
                }
            }
        }
    }

    // Prioritize brightest active flashes first, then newest, then deterministic position order.
    out.sort_by(|a, b| {
        b.intensity
            .total_cmp(&a.intensity)
            .then_with(|| b.born.total_cmp(&a.born))
            .then_with(|| a.pos.x.to_bits().cmp(&b.pos.x.to_bits()))
            .then_with(|| a.pos.y.to_bits().cmp(&b.pos.y.to_bits()))
            .then_with(|| a.pos.z.to_bits().cmp(&b.pos.z.to_bits()))
    });
    out.truncate(MAX_COMBAT_LIGHTS);
}

fn record_shield_flashes(flashes: &mut Vec<ShieldLightFlash>, scene: &Scene, now: f32) {
    let hit_born = timeline::seconds(scene.sim.tick, 0.0);
    for hit in &scene.sim.shield_hits {
        let at = Vec3::from(hit.at.map(|v| v as f32));
        let exists = flashes
            .iter()
            .any(|f| f.tick == scene.sim.tick && f.shield == hit.shield && f.at == at);
        if !exists {
            flashes.push(ShieldLightFlash {
                tick: scene.sim.tick,
                shield: hit.shield,
                at,
                born: hit_born,
                collapsed: hit.collapsed,
            });
        }
    }
    flashes.retain(|f| {
        let age = now - f.born;
        let max_age = if f.collapsed {
            SHIELD_COLLAPSE_MAX_AGE
        } else {
            SHIELD_HIT_MAX_AGE
        };
        age >= 0.0 && age < max_age
    });
    if flashes.len() > SHIELD_FLASH_CAP {
        let drop_n = flashes.len() - SHIELD_FLASH_CAP;
        flashes.drain(..drop_n);
    }
}

/// Gather all live dynamic combat light sources (explosions, fires, muzzles, sparks,
/// burning wrecks, tracers, plasma/energy/nuclear impacts, and shield hits/domes)
/// for the unified 64-slot GPU `CombatLight` SSBO feeding `tile_lights.wgsl` and
/// `radiance_cache_update.wgsl`.
fn collect_gpu_combat_lights(
    scene: &Scene,
    fx: &fire::Effects,
    gas: &GasInput,
    shield_flashes: &[ShieldLightFlash],
    now: f32,
    fraction: f32,
    out: &mut Vec<CombatLightCandidate>,
) -> f32 {
    out.clear();
    let sim = &scene.sim;
    let battle = sim.battle_mode();
    let mut max_radiance = 0.0f32;

    let mut push_cand = |pos: Vec3, color: Vec3, radiance: f32, radius: f32, born: f32, flags: f32| {
        if radiance > 0.5 && radius > 1.0 && pos.is_finite() {
            max_radiance = max_radiance.max(radiance);
            out.push(CombatLightCandidate {
                pos,
                color,
                radiance,
                radius,
                born,
                flags,
            });
        }
    };

    // 1. Timeline combat events: blasts, muzzles, metallic impact sparks, and burning wrecks.
    for e in &fx.timeline.events {
        let age = now - e.born;
        if age < 0.0 {
            continue;
        }
        match e.kind {
            Kind::Blast => {
                let scale = (e.radius / 22.0).clamp(0.6, 2.2);
                let intensity = eval_intensity(22_000_000.0 * scale, 4.2, 0.85, age);
                let rad = intensity * LUMEN_TO_CACHE_RADIANCE;
                push_cand(
                    e.at + Vec3::Y * (3.5 * scale.min(1.5)),
                    color_to_linear_vec3(AMBER_ORANGE),
                    rad,
                    (85.0 * scale).clamp(60.0, 160.0),
                    e.born,
                    COMBAT_LIGHT_FLAG_BOUNCE,
                );
            }
            Kind::Muzzle => {
                let weapon = if battle && e.source != u32::MAX {
                    sim.battle_weapon(e.source as usize)
                } else {
                    None
                };
                let (color, base_peak, base_range, _radius, decay_rate, max_age) =
                    muzzle_color_and_profile(weapon, scene.energy, scene.anni);
                let scale = e.radius.clamp(0.7, 2.0);
                let intensity = eval_intensity(base_peak * scale, decay_rate, max_age, age);
                let rad = intensity * LUMEN_TO_CACHE_RADIANCE;
                push_cand(
                    e.at + e.axis.normalize_or_zero() * 1.2 + Vec3::Y * 0.6,
                    color_to_linear_vec3(color),
                    rad,
                    (base_range * scale).clamp(32.0, 96.0),
                    e.born,
                    COMBAT_LIGHT_FLAG_BOUNCE,
                );
            }
            Kind::Metal => {
                let intensity = eval_intensity(4_000_000.0, 18.0, 0.22, age);
                let rad = intensity * LUMEN_TO_CACHE_RADIANCE;
                push_cand(
                    e.at + e.axis.normalize_or(Vec3::Y) * 1.5,
                    color_to_linear_vec3(AMBER_ORANGE),
                    rad,
                    32.0,
                    e.born,
                    COMBAT_LIGHT_FLAG_BOUNCE,
                );
            }
            Kind::Wreck => {
                // Burning vehicle/structure wrecks cast warm ember bounce onto nearby canyon walls & ruins.
                let rad = eval_intensity(780.0, 0.42, 6.0, age);
                push_cand(
                    e.at + Vec3::Y * 2.8,
                    color_to_linear_vec3(AMBER_ORANGE),
                    rad,
                    54.0,
                    e.born,
                    COMBAT_LIGHT_FLAG_BOUNCE,
                );
            }
            Kind::Splash | Kind::Wake => {}
        }
    }

    // 2. Active burning gas/fireball regions from the gas simulation (`GasInput::active_fire_lights`).
    for (pos, color, radiance, radius) in gas.active_fire_lights() {
        push_cand(
            pos,
            color,
            radiance,
            radius,
            now,
            COMBAT_LIGHT_FLAG_BOUNCE,
        );
    }

    // 3. Energy & annihilation battle impacts (always bounce in radiance cache even when also in GasParams).
    for &(impact, tick) in fx.energy_impacts() {
        let born = timeline::seconds(tick, 0.0);
        let age = now - born;
        if age < 0.0 {
            continue;
        }
        let (color, peak, range, decay_rate, max_age, lift) = match impact.weapon {
            BattleWeapon::Annihilation => (VIOLET_MAGENTA, 42_000_000.0, 125.0, 3.4, 1.0, 5.5),
            BattleWeapon::Energy => (ELECTRIC_CYAN, 28_000_000.0, 96.0, 5.0, 0.72, 4.5),
            _ => continue,
        };
        let pos = Vec3::from(impact.at.map(|v| v as f32)) + Vec3::Y * lift;
        let intensity = eval_intensity(peak, decay_rate, max_age, age);
        let dup = if shaded_by_gas_energy(Some(gas), pos, true) {
            COMBAT_LIGHT_FLAG_GAS_DUPLICATE
        } else {
            0.0
        };
        push_cand(
            pos,
            color_to_linear_vec3(color),
            intensity * LUMEN_TO_CACHE_RADIANCE,
            range,
            born,
            COMBAT_LIGHT_FLAG_BOUNCE + dup,
        );
    }

    // 4. Active nuclear flash illumination (massive multi-bounce crater & valley glow).
    for (pos, color, norm, born) in fx.nuclear_illumination(now) {
        let dup = if shaded_by_gas_energy(Some(gas), pos, false) {
            COMBAT_LIGHT_FLAG_GAS_DUPLICATE
        } else {
            0.0
        };
        push_cand(
            pos,
            color_to_linear_vec3(color),
            90_000_000.0 * norm * LUMEN_TO_CACHE_RADIANCE,
            360.0,
            born,
            COMBAT_LIGHT_FLAG_BOUNCE + dup,
        );
    }

    // 5. Active in-flight battle rounds: energetic, nuclear, AND kinetic shell tracers.
    if battle {
        let round_born = timeline::seconds(sim.tick, 0.0);
        for r in &sim.battle.rounds {
            let start = Vec3::from(r.previous.map(|v| v.to_f64_lossy() as f32));
            let curr = Vec3::from(r.pos.map(|v| v.to_f64_lossy() as f32));
            let pos = start.lerp(curr, fraction);
            if let Some((color, intensity, range, _radius)) = in_flight_round_profile(r.weapon) {
                let dup = if r.weapon.energetic() && shaded_by_gas_energy(Some(gas), pos, false) {
                    COMBAT_LIGHT_FLAG_GAS_DUPLICATE
                } else {
                    0.0
                };
                push_cand(
                    pos,
                    color_to_linear_vec3(color),
                    intensity * LUMEN_TO_CACHE_RADIANCE,
                    range,
                    round_born,
                    COMBAT_LIGHT_FLAG_BOUNCE + dup,
                );
            } else {
                // Kinetic tracer streak: low-priority warm illumination for shells passing walls/tunnels.
                push_cand(
                    pos,
                    color_to_linear_vec3(TRACER_AMBER),
                    135.0,
                    24.0,
                    round_born,
                    COMBAT_LIGHT_FLAG_BOUNCE,
                );
            }
        }
    }

    // 6. Shield deflection/collapse flashes + subtle active shield dome glow.
    for flash in shield_flashes {
        let age = now - flash.born;
        let (color, peak, decay_rate, max_age, radius) = if flash.collapsed {
            (
                SHIELD_COLLAPSE_ORANGE,
                2600.0,
                3.2,
                SHIELD_COLLAPSE_MAX_AGE,
                96.0,
            )
        } else {
            (SHIELD_CYAN, 1150.0, 5.5, SHIELD_HIT_MAX_AGE, 56.0)
        };
        let rad = eval_intensity(peak, decay_rate, max_age, age);
        push_cand(
            flash.at + Vec3::Y * 1.5,
            color_to_linear_vec3(color),
            rad,
            radius,
            flash.born,
            COMBAT_LIGHT_FLAG_BOUNCE,
        );
    }
    for s in &sim.shields {
        if s.down == 0 && s.charge > 0 && s.radius > 0 {
            let pos = Vec3::from(s.at.map(|v| v as f32)) + Vec3::Y * (s.radius as f32 * 0.35);
            let radius = (s.radius as f32 * 1.85).clamp(26.0, 96.0);
            push_cand(
                pos,
                color_to_linear_vec3(SHIELD_CYAN),
                110.0,
                radius,
                now,
                COMBAT_LIGHT_FLAG_BOUNCE,
            );
        }
    }

    // 7. Solo-range (`!battle_mode`) direct impacts and muzzles on layout maps.
    if !battle && sim.layout.is_some() && (scene.energy || scene.anni) {
        if let Some(at) = sim.impact {
            let born = timeline::seconds(sim.impact_tick.saturating_add(1), 0.0);
            let age = now - born;
            let (color, peak, range, decay_rate, max_age, lift) = if scene.anni {
                (VIOLET_MAGENTA, 42_000_000.0, 125.0, 3.4, 1.0, 5.5)
            } else {
                (ELECTRIC_CYAN, 28_000_000.0, 96.0, 5.0, 0.72, 4.5)
            };
            let pos = Vec3::from(at.map(|v| v as f32)) + Vec3::Y * lift;
            let intensity = eval_intensity(peak, decay_rate, max_age, age);
            let dup = if shaded_by_gas_energy(Some(gas), pos, true) {
                COMBAT_LIGHT_FLAG_GAS_DUPLICATE
            } else {
                0.0
            };
            push_cand(
                pos,
                color_to_linear_vec3(color),
                intensity * LUMEN_TO_CACHE_RADIANCE,
                range,
                born,
                COMBAT_LIGHT_FLAG_BOUNCE + dup,
            );
        }
        if sim.fire_tick > 0 {
            let born = timeline::seconds(sim.fire_tick.saturating_add(1), 0.0);
            let age = now - born;
            let (color, peak, range, _radius, decay_rate, max_age) =
                muzzle_color_and_profile(None, scene.energy, scene.anni);
            let intensity = eval_intensity(peak, decay_rate, max_age, age);
            let muzzle = sim.muzzle();
            let pos = Vec3::from(muzzle.map(|v| v.to_f64_lossy() as f32)) + Vec3::Y * 0.6;
            let dup = if shaded_by_gas_energy(Some(gas), pos, false) {
                COMBAT_LIGHT_FLAG_GAS_DUPLICATE
            } else {
                0.0
            };
            push_cand(
                pos,
                color_to_linear_vec3(color),
                intensity * LUMEN_TO_CACHE_RADIANCE,
                range,
                born,
                COMBAT_LIGHT_FLAG_BOUNCE + dup,
            );
        }
    }

    max_radiance
}

#[inline]
fn apply_slot(active: Option<&ActiveLight>, light: &mut PointLight, transform: &mut Transform) {
    if let Some(sample) = active {
        light.color = sample.color;
        light.intensity = sample.intensity;
        light.range = sample.range;
        light.radius = sample.radius;
        light.shadow_maps_enabled = false;
        transform.translation = sample.pos;
    } else {
        light.intensity = 0.0;
        light.shadow_maps_enabled = false;
    }
}

/// Synchronize the fixed `MAX_COMBAT_LIGHTS` (`12`) non-shadow-casting `PointLight`
/// pool AND the unified `MAX_GPU_COMBAT_LIGHTS` (`64`) `CombatLight` SSBO snapshot
/// from authoritative simulation-timed combat events.
#[allow(clippy::too_many_arguments)]
pub(super) fn sync(
    mut commands: Commands,
    scene: Res<Scene>,
    fx: Res<fire::Effects>,
    mut gas: Option<ResMut<GasInput>>,
    geometry: Option<Res<PolygonModels>>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut pool: ResMut<CombatLightPool>,
    camera_q: Query<(&GlobalTransform, Option<&Projection>), With<render::gas::GasCamera>>,
    mut lights: Query<(&CombatLightSlot, &mut PointLight, &mut Transform)>,
) {
    let diagnostic = geometry.is_some_and(|g| !g.0)
        || lab.as_ref().is_some_and(|l| l.metric_mode() != 0);
    let fraction = scene.visual_fraction();
    let now = timeline::seconds(scene.sim.tick, fraction);

    let generation_changed = pool.generation != Some(scene.generation);
    let tick_rewound = pool.last_tick.is_some_and(|prev| scene.sim.tick < prev);
    if generation_changed || tick_rewound {
        pool.generation = Some(scene.generation);
        pool.scratch.clear();
        pool.gpu_scratch.clear();
        pool.shield_flashes.clear();
        pool.last_peak_radiance = 0.0;
        if generation_changed {
            pool.spike_counter = pool.spike_counter.wrapping_add(1);
        }
    }
    pool.last_tick = Some(scene.sim.tick);

    record_shield_flashes(&mut pool.shield_flashes, &scene, now);

    if diagnostic {
        pool.scratch.clear();
        pool.gpu_scratch.clear();
        if let Some(gas) = gas.as_deref_mut() {
            gas.combat_lights.lights.clear();
            gas.combat_lights.generation = scene.generation;
            gas.combat_lights.spike_counter = pool.spike_counter;
            gas.combat_lights.managed = true;
        }
    } else {
        let mut scratch = std::mem::take(&mut pool.scratch);
        collect_active(&scene, &fx, gas.as_deref(), now, fraction, &mut scratch);
        pool.scratch = scratch;

        if let Some(gas) = gas.as_deref_mut() {
            let mut gpu_scratch = std::mem::take(&mut pool.gpu_scratch);
            let max_rad = collect_gpu_combat_lights(
                &scene,
                &fx,
                gas,
                &pool.shield_flashes,
                now,
                fraction,
                &mut gpu_scratch,
            );
            if max_rad > pool.last_peak_radiance + 600.0 {
                pool.spike_counter = pool.spike_counter.wrapping_add(1);
            }
            pool.last_peak_radiance = max_rad;

            // Prefer pre-projected battlefield focus in `gas.params.camera` (written by `blast.rs`
            // for orthographic RTS views) over the distant sky `GlobalTransform::translation()`.
            let gas_cam = {
                let c = gas.params.camera.truncate();
                (gas.params.camera.w > 0.5 && c.is_finite()).then_some(c)
            };
            let cam_pos = camera_q
                .iter()
                .next()
                .map(|(tr, proj)| {
                    if matches!(proj, Some(Projection::Orthographic(_))) {
                        if let Some(focus) = gas_cam {
                            return focus;
                        }
                        let eye = tr.translation();
                        let dir = tr.forward().as_vec3();
                        let ground_y = if gas.params.terrain_wrap.w > 0.0 {
                            gas.params.terrain_wrap.w - 1.0
                        } else {
                            16.0
                        };
                        if dir.y < -0.05 && eye.y > ground_y {
                            let t = ((ground_y - eye.y) / dir.y).clamp(0.0, 40_000.0);
                            return eye + dir * t;
                        }
                        eye
                    } else if let Some(focus) = gas_cam.filter(|_| proj.is_none()) {
                        focus
                    } else {
                        tr.translation()
                    }
                })
                .or(gas_cam);
            let packed = radiance_cache::rank_and_pack_combat_lights(
                &gpu_scratch,
                cam_pos,
                pool.spike_counter,
                scene.sim.tick,
            );
            let count = (packed.meta.x as usize).min(MAX_GPU_COMBAT_LIGHTS);
            gas.combat_lights.lights.clear();
            gas.combat_lights
                .lights
                .extend_from_slice(&packed.lights[..count]);
            gas.combat_lights.generation = scene.generation;
            gas.combat_lights.spike_counter = pool.spike_counter;
            gas.combat_lights.managed = true;
            pool.gpu_scratch = gpu_scratch;
        }
    }

    if !pool.spawned {
        pool.spawned = true;
        for slot in 0..MAX_COMBAT_LIGHTS {
            let mut light = PointLight {
                color: AMBER_ORANGE,
                intensity: 0.0,
                range: 64.0,
                radius: 2.0,
                shadow_maps_enabled: false,
                ..default()
            };
            let mut transform = Transform::default();
            apply_slot(pool.scratch.get(slot), &mut light, &mut transform);
            commands.spawn((CombatLightSlot(slot), light, transform));
        }
        return;
    }

    for (slot, mut light, mut transform) in &mut lights {
        apply_slot(pool.scratch.get(slot.0), &mut light, &mut transform);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::blast::battle::Impact;

    fn test_scene_at(tick: u32, acc: f32, paused: bool) -> Scene {
        let mut sim =
            BlastRange::with_layout(config(false, false), fire::effects_battle_layout()).unwrap();
        sim.tick = tick;
        Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc,
            present_alpha: Some((
                1,
                tick,
                acc.to_bits(),
                (acc * sim_core::TICKS_PER_SECOND as f32).clamp(0.0, 1.0),
            )),
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        }
    }

    fn snapshot_lights(app: &mut App) -> Vec<(Entity, usize, Color, f32, f32, bool, Vec3)> {
        let mut q = app
            .world_mut()
            .query::<(Entity, &CombatLightSlot, &PointLight, &Transform)>();
        let mut rows: Vec<_> = q
            .iter(app.world())
            .map(|(e, s, l, t)| {
                (
                    e,
                    s.0,
                    l.color,
                    l.intensity,
                    l.range,
                    l.shadow_maps_enabled,
                    t.translation,
                )
            })
            .collect();
        rows.sort_by_key(|r| r.1);
        rows
    }

    #[test]
    fn combat_lights_pool_cap_zero_churn_and_priority() {
        let mut app = App::new();
        let scene = test_scene_at(20, 0.0, false);
        let now = timeline::seconds(20, 0.0);
        let mut fx = fire::Effects::default();
        // Push 20 concurrent events: 15 older dimmer blasts + 5 newer larger blasts.
        for i in 0..15u32 {
            fx.timeline.push(
                Kind::Blast,
                i,
                Vec3::new(i as f32 * 5.0, 16.0, 100.0),
                Vec3::Y,
                16.0,
                now - 0.35,
            );
        }
        for i in 0..5u32 {
            fx.timeline.push(
                Kind::Blast,
                100 + i,
                Vec3::new(500.0 + i as f32 * 5.0, 16.0, 200.0),
                Vec3::Y,
                34.0,
                now - 0.01,
            );
        }

        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let frame0 = snapshot_lights(&mut app);
        assert_eq!(frame0.len(), MAX_COMBAT_LIGHTS);
        assert!(frame0.iter().all(|r| !r.5), "shadow_maps_enabled must be false");
        assert!(frame0.iter().all(|r| r.3 > 0.0), "all 12 slots populated under saturation");
        // The 5 freshest/brightest blasts (x >= 500) must claim slots 0..5 ahead of older blasts.
        for slot in 0..5 {
            assert!(
                frame0[slot].6.x >= 500.0,
                "brightest/newest blast should occupy top slot {slot}, got pos {:?}",
                frame0[slot].6
            );
        }
        for w in frame0.windows(2) {
            assert!(
                w[0].3 >= w[1].3,
                "active lights must be ordered brightest-first: {} < {}",
                w[0].3,
                w[1].3
            );
        }

        // Advance with additional bursts and verify ZERO entity spawn/despawn churn!
        let entities_before: Vec<Entity> = frame0.iter().map(|r| r.0).collect();
        {
            let mut fx = app.world_mut().resource_mut::<fire::Effects>();
            for i in 0..10u32 {
                fx.timeline.push(
                    Kind::Muzzle,
                    u32::MAX,
                    Vec3::new(800.0 + i as f32, 18.0, 300.0),
                    Vec3::X,
                    1.5,
                    now + 0.05,
                );
            }
        }
        app.world_mut().resource_mut::<Scene>().sim.tick = 21;
        app.update();
        let frame1 = snapshot_lights(&mut app);
        let entities_after: Vec<Entity> = frame1.iter().map(|r| r.0).collect();
        assert_eq!(frame1.len(), MAX_COMBAT_LIGHTS);
        assert_eq!(
            entities_before, entities_after,
            "combat light pool must reuse the exact 12 pre-spawned entities with zero churn"
        );
    }

    #[test]
    fn combat_lights_sim_time_decay_pause_freeze_and_f3_off() {
        let mut app = App::new();
        let scene = test_scene_at(40, 0.0, false);
        let born = timeline::seconds(40, 0.0);
        let mut fx = fire::Effects::default();
        fx.timeline
            .push(Kind::Blast, 1, Vec3::new(120.0, 16.0, 120.0), Vec3::Y, 22.0, born);

        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let i_t0 = snapshot_lights(&mut app)[0].3;
        assert!(i_t0 > 20_000_000.0, "fresh blast should be at peak intensity, got {i_t0}");

        // Pause: calling update repeatedly without advancing sim tick/acc freezes intensity bitwise.
        app.world_mut().resource_mut::<Scene>().paused = true;
        app.update();
        let i_paused_1 = snapshot_lights(&mut app)[0].3;
        app.update();
        let i_paused_2 = snapshot_lights(&mut app)[0].3;
        assert_eq!(i_t0, i_paused_1);
        assert_eq!(i_paused_1, i_paused_2);

        // Advance simulation time by 0.25s (5 ticks @ 20 TPS) -> smooth exponential decay.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.paused = false;
            s.sim.tick = 45;
        }
        app.update();
        let i_t25 = snapshot_lights(&mut app)[0].3;
        assert!(i_t25 > 0.0 && i_t25 < i_t0 * 0.5, "expected smooth decay at +0.25s: {i_t25} vs {i_t0}");

        // F3 voxel mode turns off all pooled combat lights cleanly without despawning them.
        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        let f3_rows = snapshot_lights(&mut app);
        assert_eq!(f3_rows.len(), MAX_COMBAT_LIGHTS);
        assert!(f3_rows.iter().all(|r| r.3 == 0.0));

        // Leaving F3 restores the exact sim-timed intensity!
        app.world_mut().resource_mut::<PolygonModels>().0 = true;
        app.update();
        assert_eq!(snapshot_lights(&mut app)[0].3, i_t25);

        // Past max_age (0.85s = 17 ticks) -> cleanly decays to 0.0.
        app.world_mut().resource_mut::<Scene>().sim.tick = 60;
        app.update();
        assert_eq!(snapshot_lights(&mut app)[0].3, 0.0);
    }

    #[test]
    fn combat_lights_color_differentiation_blast_energy_and_anni() {
        let mut app = App::new();
        let scene = test_scene_at(30, 0.0, false);
        let born = timeline::seconds(30, 0.0);
        let mut fx = fire::Effects::default();

        // 1. Kinetic/shell blast -> AMBER_ORANGE
        fx.timeline
            .push(Kind::Blast, 1, Vec3::new(100.0, 16.0, 100.0), Vec3::Y, 22.0, born);
        // 2. Energy impact -> ELECTRIC_CYAN
        fx.push_energy_impact_for_test(
            Impact {
                at: [200, 16, 100],
                from: [180, 16, 100],
                weapon: BattleWeapon::Energy,
            },
            30,
        );
        // 3. Annihilation impact -> VIOLET_MAGENTA
        fx.push_energy_impact_for_test(
            Impact {
                at: [300, 16, 100],
                from: [280, 16, 100],
                weapon: BattleWeapon::Annihilation,
            },
            30,
        );

        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let rows = snapshot_lights(&mut app);
        let active: Vec<_> = rows.iter().filter(|r| r.3 > 0.0).collect();
        assert_eq!(active.len(), 3);

        let color_near = |target_x: f32| {
            active
                .iter()
                .find(|r| (r.6.x - target_x).abs() < 1.0)
                .map(|r| r.2)
                .expect("expected active combat light at target_x")
        };
        assert_eq!(color_near(100.0), AMBER_ORANGE);
        assert_eq!(color_near(200.0), ELECTRIC_CYAN);
        assert_eq!(color_near(300.0), VIOLET_MAGENTA);

        // Verify muzzle weapon profiles match the same 3-color palette.
        assert_eq!(
            muzzle_color_and_profile(Some(BattleWeapon::Siege), false, false).0,
            AMBER_ORANGE
        );
        assert_eq!(
            muzzle_color_and_profile(Some(BattleWeapon::Energy), false, false).0,
            ELECTRIC_CYAN
        );
        assert_eq!(
            muzzle_color_and_profile(Some(BattleWeapon::Annihilation), false, false).0,
            VIOLET_MAGENTA
        );
    }

    #[test]
    fn combat_lights_clean_reset_and_replay() {
        let mut app = App::new();
        let scene = test_scene_at(50, 0.0, false);
        let born = timeline::seconds(50, 0.0);
        let mut fx = fire::Effects::default();
        fx.timeline
            .push(Kind::Blast, 1, Vec3::new(150.0, 16.0, 150.0), Vec3::Y, 24.0, born);
        let saved_fx = fx.clone();

        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let before = snapshot_lights(&mut app);
        assert!(before[0].3 > 0.0);
        let entities: Vec<Entity> = before.iter().map(|r| r.0).collect();

        // Scene reset (`generation` bumps + `fx.clear()`) -> all 12 pooled lights drop cleanly to 0.0.
        app.world_mut().resource_mut::<fire::Effects>().clear();
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.generation += 1;
            s.sim.tick = 0;
        }
        app.update();
        let reset = snapshot_lights(&mut app);
        assert_eq!(reset.len(), MAX_COMBAT_LIGHTS);
        assert_eq!(reset.iter().map(|r| r.0).collect::<Vec<_>>(), entities);
        assert!(reset.iter().all(|r| r.3 == 0.0));

        // Replay restore brings back the exact intensity at tick 50 with zero entity churn.
        app.world_mut()
            .resource_mut::<fire::Effects>()
            .restore_replay(saved_fx);
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.generation += 1;
            s.sim.tick = 50;
        }
        app.update();
        let replayed = snapshot_lights(&mut app);
        assert_eq!(replayed.iter().map(|r| r.0).collect::<Vec<_>>(), entities);
        assert_eq!(replayed[0].3, before[0].3);
    }

    fn battle_scene_with_round_template() -> (Scene, sim_core::blast::battle::Round) {
        let mut sim =
            BlastRange::with_layout(config(false, false), fire::effects_battle_layout()).unwrap();
        sim.start_battle().unwrap();
        sim.battle.actors[0].weapon = Some(BattleWeapon::Energy);
        assert!(sim.battle_order(0, sim_core::blast::battle::Order::Attack(1), None));
        sim.battle.actors[1].order = sim_core::blast::battle::Order::Hold;
        for _ in 0..160 {
            sim.step();
            if sim.battle.rounds.iter().any(|r| r.weapon.energetic()) {
                break;
            }
        }
        let template = *sim
            .battle
            .rounds
            .iter()
            .find(|r| r.weapon.energetic())
            .expect("expected live energetic battle round");
        sim.battle.rounds.clear();
        let tick = sim.tick;
        let scene = Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: Some((1, tick, 0.0f32.to_bits(), 0.0)),
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        };
        (scene, template)
    }

    fn make_round(
        mut base: sim_core::blast::battle::Round,
        weapon: BattleWeapon,
        previous: [i32; 3],
        pos: [i32; 3],
    ) -> sim_core::blast::battle::Round {
        base.weapon = weapon;
        base.previous = previous.map(fx::Fx::from_int);
        base.pos = pos.map(fx::Fx::from_int);
        base
    }

    #[test]
    fn combat_lights_in_flight_energetic_and_nuclear_rounds_colors_interp_and_pause() {
        let (mut scene, template) = battle_scene_with_round_template();
        let tick = scene.sim.tick;
        scene.sim.battle.rounds = vec![
            make_round(template, BattleWeapon::Energy, [100, 20, 100], [140, 20, 100]),
            make_round(template, BattleWeapon::Annihilation, [200, 24, 120], [260, 24, 120]),
            make_round(template, BattleWeapon::Nuclear, [300, 30, 140], [380, 30, 140]),
            // Kinetic shell round must NOT emit an in-flight energetic light.
            make_round(template, BattleWeapon::Blast, [400, 20, 160], [440, 20, 160]),
        ];
        // Set visual fraction = 0.5 via `acc` + `present_alpha`.
        let half_acc = 0.5 / sim_core::TICKS_PER_SECOND as f32;
        scene.acc = half_acc;
        scene.present_alpha = Some((1, tick, half_acc.to_bits(), 0.5));

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fire::Effects::default())
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let rows = snapshot_lights(&mut app);
        let active: Vec<_> = rows.iter().filter(|r| r.3 > 0.0).collect();
        assert_eq!(active.len(), 3, "only Energy, Annihilation, and Nuclear rounds emit in-flight lights");
        assert!(rows.iter().all(|r| !r.5), "shadow_maps_enabled must remain false");

        // Brightest-first ordering among in-flight rounds: Nuclear > Annihilation > Energy.
        assert_eq!(active[0].2, NUCLEAR_AMBER);
        assert!((active[0].6 - Vec3::new(340.0, 30.0, 140.0)).length() < 1e-3);
        assert_eq!(active[1].2, VIOLET_MAGENTA);
        assert!((active[1].6 - Vec3::new(230.0, 24.0, 120.0)).length() < 1e-3);
        assert_eq!(active[2].2, ELECTRIC_CYAN);
        assert!((active[2].6 - Vec3::new(120.0, 20.0, 100.0)).length() < 1e-3);

        // Pause invariance: repeated updates while paused keep interpolated position & intensity bitwise identical.
        app.world_mut().resource_mut::<Scene>().paused = true;
        app.update();
        let paused_1 = snapshot_lights(&mut app);
        app.update();
        let paused_2 = snapshot_lights(&mut app);
        for slot in 0..3 {
            assert_eq!(paused_1[slot].3.to_bits(), active[slot].3.to_bits());
            assert_eq!(paused_1[slot].6, active[slot].6);
            assert_eq!(paused_2[slot].3.to_bits(), paused_1[slot].3.to_bits());
            assert_eq!(paused_2[slot].6, paused_1[slot].6);
        }

        // Active `fx.nuclear` flash illumination claims slot 0, freezes while paused, and shuts off on F3.
        let now = timeline::seconds(tick, 0.5);
        app.world_mut()
            .resource_mut::<fire::Effects>()
            .push_nuclear_for_test(Vec3::new(520.0, 16.0, 260.0), now - 0.1);
        app.update();
        let with_nuke = snapshot_lights(&mut app);
        assert_eq!(with_nuke.iter().filter(|r| r.3 > 0.0).count(), 4);
        assert!(
            with_nuke[0].3 > with_nuke[1].3 && (with_nuke[0].6.x - 520.0).abs() < 1.0,
            "active nuclear flash must claim top slot above in-flight rounds"
        );

        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        assert!(snapshot_lights(&mut app).iter().all(|r| r.3 == 0.0));
    }

    #[test]
    fn combat_lights_priority_blast_over_muzzle_over_in_flight_and_cap() {
        let (mut scene, template) = battle_scene_with_round_template();
        let tick = scene.sim.tick;
        let now = timeline::seconds(tick, 0.0);
        // 8 in-flight energetic rounds (Energy, Annihilation, Nuclear).
        for i in 0..8 {
            let weapon = match i % 3 {
                0 => BattleWeapon::Nuclear,
                1 => BattleWeapon::Annihilation,
                _ => BattleWeapon::Energy,
            };
            scene.sim.battle.rounds.push(make_round(
                template,
                weapon,
                [800 + i * 10, 22, 100],
                [820 + i * 10, 22, 100],
            ));
        }
        // 6 fresh blasts + 6 fresh muzzles = 12 higher-priority events competing against 8 rounds.
        let mut fx = fire::Effects::default();
        for i in 0..6u32 {
            fx.timeline.push(
                Kind::Blast,
                i,
                Vec3::new(100.0 + i as f32 * 10.0, 16.0, 100.0),
                Vec3::Y,
                22.0,
                now,
            );
            fx.timeline.push(
                Kind::Muzzle,
                u32::MAX,
                Vec3::new(400.0 + i as f32 * 10.0, 18.0, 100.0),
                Vec3::X,
                1.0,
                now,
            );
        }

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let full = snapshot_lights(&mut app);
        assert_eq!(full.len(), MAX_COMBAT_LIGHTS);
        assert!(full.iter().all(|r| r.3 > 0.0 && !r.5));
        // Slots 0..6 must be the 6 fresh blasts (x in 100..200).
        for slot in 0..6 {
            assert!(
                (100.0..200.0).contains(&full[slot].6.x),
                "slot {slot} should hold a fresh blast, got pos {:?}",
                full[slot].6
            );
        }
        // Slots 6..12 must be the 6 fresh muzzles (x in 400..500), ahead of all 8 in-flight rounds (x >= 800).
        for slot in 6..12 {
            assert!(
                (400.0..500.0).contains(&full[slot].6.x),
                "slot {slot} should hold a fresh muzzle ahead of in-flight rounds, got pos {:?}",
                full[slot].6
            );
        }
        for w in full.windows(2) {
            assert!(w[0].3 >= w[1].3, "intensity ordering violated: {} < {}", w[0].3, w[1].3);
        }

        // Now free 6 slots by leaving only 3 blasts + 3 muzzles: the remaining 6 slots must be
        // filled by the 6 brightest in-flight rounds with ZERO entity churn!
        let entities_before: Vec<Entity> = full.iter().map(|r| r.0).collect();
        {
            let mut fx = app.world_mut().resource_mut::<fire::Effects>();
            fx.clear();
            for i in 0..3u32 {
                fx.timeline.push(
                    Kind::Blast,
                    i,
                    Vec3::new(100.0 + i as f32 * 10.0, 16.0, 100.0),
                    Vec3::Y,
                    22.0,
                    now,
                );
                fx.timeline.push(
                    Kind::Muzzle,
                    u32::MAX,
                    Vec3::new(400.0 + i as f32 * 10.0, 18.0, 100.0),
                    Vec3::X,
                    1.0,
                    now,
                );
            }
        }
        app.update();
        let mixed = snapshot_lights(&mut app);
        assert_eq!(mixed.len(), MAX_COMBAT_LIGHTS);
        assert_eq!(mixed.iter().map(|r| r.0).collect::<Vec<_>>(), entities_before);
        for slot in 0..3 {
            assert!((100.0..200.0).contains(&mixed[slot].6.x), "slot {slot} blast");
        }
        for slot in 3..6 {
            assert!((400.0..500.0).contains(&mixed[slot].6.x), "slot {slot} muzzle");
        }
        for slot in 6..12 {
            assert!(mixed[slot].6.x >= 800.0, "slot {slot} in-flight round, got {:?}", mixed[slot].6);
        }
        for w in mixed.windows(2) {
            assert!(w[0].3 >= w[1].3);
        }
    }

    #[test]
    fn combat_lights_avoids_double_lighting_gas_energy_sources() {
        let (mut scene, template) = battle_scene_with_round_template();
        let tick = scene.sim.tick;
        let now = timeline::seconds(tick, 0.0);
        scene.sim.battle.rounds = vec![
            make_round(template, BattleWeapon::Energy, [120, 20, 120], [160, 20, 120]),
            make_round(template, BattleWeapon::Annihilation, [220, 24, 140], [260, 24, 140]),
            make_round(template, BattleWeapon::Nuclear, [320, 30, 160], [360, 30, 160]),
        ];
        let mut fx = fire::Effects::default();
        // Kinetic blast & muzzle MUST stay lit by CombatLightPool.
        fx.timeline
            .push(Kind::Blast, 1, Vec3::new(500.0, 16.0, 200.0), Vec3::Y, 24.0, now);
        fx.timeline
            .push(Kind::Muzzle, u32::MAX, Vec3::new(600.0, 18.0, 200.0), Vec3::X, 1.2, now);
        // Energy impact & nuclear flash will be populated into GasInput via battle_energy.
        fx.push_energy_impact_for_test(
            Impact {
                at: [700, 16, 200],
                from: [660, 16, 200],
                weapon: BattleWeapon::Energy,
            },
            tick,
        );
        fx.push_nuclear_for_test(Vec3::new(820.0, 16.0, 200.0), now - 0.05);

        let mut gas = GasInput::default();
        fx.battle_energy(&scene.sim, 0.0, &mut gas.params);

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(gas)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let rows = snapshot_lights(&mut app);
        let active: Vec<_> = rows.iter().filter(|r| r.3 > 0.0).collect();
        // Expect ONLY kinetic blast (x=500), kinetic muzzle (x=600), and in-flight Nuclear missile (x=320),
        // NOT the Energy/Annihilation rounds, Energy impact, or Nuclear flash already in GasParams!
        assert_eq!(
            active.len(),
            3,
            "energetic sources already in GasParams must not be double-lit as PointLights: {active:?}"
        );
        assert!(active.iter().any(|r| (r.6.x - 500.0).abs() < 2.0 && r.2 == AMBER_ORANGE));
        assert!(active.iter().any(|r| (r.6.x - 600.0).abs() < 3.0 && r.2 == AMBER_ORANGE));
        assert!(active.iter().any(|r| (r.6.x - 320.0).abs() < 2.0 && r.2 == NUCLEAR_AMBER));
    }

    #[test]
    fn combat_lights_solo_range_dedups_impact_without_suppressing_post_fire_muzzle() {
        let mut layout = fire::effects_battle_layout();
        layout.battle = false;
        layout.units.clear();
        let mut sim = BlastRange::with_layout(config(true, false), layout).unwrap();
        assert!(!sim.battle_mode() && sim.layout.is_some());

        let tick = 40;
        sim.tick = tick;
        sim.fire_tick = tick - 2; // fresh post-fire muzzle flash (`age = 1/30 s`)
        let muzzle = Vec3::from(sim.muzzle().map(|v| v.to_f64_lossy() as f32));
        // Far impact > 32 units away from muzzle so legacy fallback to `params.beam` would fail.
        let impact_at = [
            muzzle.x.round() as i32 + 120,
            muzzle.y.round() as i32,
            muzzle.z.round() as i32,
        ];
        sim.shell = None;
        sim.impact = Some(impact_at);
        sim.impact_tick = tick - 1;

        let mut scene = test_scene_at(tick, 0.0, false);
        scene.sim = sim;
        scene.energy = true;
        scene.anni = false;

        // Exact solo-range `gas.params` contract after land impact (`blast.rs:475-480, 2597-2607, 2628`):
        // `energy_count.w == 0.0`, `weapon.x == 1.0`, `weapon.z == 1.0`, `control.z == 1.0`,
        // `energy = (impact_at, 0.0)`, `beam = (muzzle, 0.0)`.
        let mut gas = GasInput::default();
        gas.params.energy_count = Vec4::ZERO;
        gas.params.weapon = Vec4::new(1.0, timeline::seconds(tick, 0.0), 1.0, 0.0);
        gas.params.control.z = 1.0;
        gas.params.energy = Vec4::new(impact_at[0] as f32, impact_at[1] as f32, impact_at[2] as f32, 0.0);
        gas.params.beam = Vec4::new(muzzle.x, muzzle.y, muzzle.z, 0.0);

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fire::Effects::default())
            .insert_resource(gas)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        // 1. Land impact deduped against `params.energy.truncate()` even when `energy.w == 0.0` and far from muzzle;
        //    post-fire muzzle light NOT suppressed when `energy.w == 0.0 && beam.w == 0.0`.
        app.update();
        let rows = snapshot_lights(&mut app);
        let active: Vec<_> = rows.iter().filter(|r| r.3 > 0.0).collect();
        assert_eq!(
            active.len(),
            1,
            "expected only post-fire muzzle PointLight (far land impact deduped by gas): {active:?}"
        );
        assert_eq!(active[0].2, ELECTRIC_CYAN);
        assert!(
            (active[0].6 - (muzzle + Vec3::Y * 0.6)).length() < 1e-3,
            "active solo light must be at gun muzzle, got {:?}",
            active[0].6
        );

        // 2. While charging (`beam.w > 0.0`), direct muzzle flash IS shaded by `gas_draw.wgsl:1885` -> suppressed.
        app.world_mut().resource_mut::<GasInput>().params.beam.w = 0.65;
        app.update();
        let active_charging: Vec<_> = snapshot_lights(&mut app)
            .into_iter()
            .filter(|r| r.3 > 0.0)
            .collect();
        assert!(
            active_charging.is_empty(),
            "active solo beam charge must suppress duplicate muzzle PointLight: {active_charging:?}"
        );

        // 3. Submerged solo impact (`control.z == 0.0`, no gas region emitted) & post-fire muzzle (`beam.w == 0.0`):
        //    BOTH impact and post-fire muzzle PointLights must remain active.
        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            gas.params.beam.w = 0.0;
            gas.params.control.z = 0.0;
        }
        app.update();
        let active_submerged: Vec<_> = snapshot_lights(&mut app)
            .into_iter()
            .filter(|r| r.3 > 0.0)
            .collect();
        assert_eq!(
            active_submerged.len(),
            2,
            "submerged solo impact without gas region + post-fire muzzle must both stay lit: {active_submerged:?}"
        );
    }

    #[test]
    fn combat_lights_64_slot_gpu_ssbo_ranking_saturation_and_sources() {
        let (mut scene, template) = battle_scene_with_round_template();
        let tick = scene.sim.tick;
        let now = timeline::seconds(tick, 0.0);

        // 70 far dim blasts + 6 near bright blasts + 4 burning wrecks + 4 kinetic tracers + 2 shield flashes.
        let mut fx = fire::Effects::default();
        for i in 0..70u32 {
            fx.timeline.push(
                Kind::Blast,
                i,
                Vec3::new(2200.0 + i as f32 * 8.0, 18.0, 2200.0),
                Vec3::Y,
                16.0,
                now - 0.35,
            );
        }
        for i in 0..6u32 {
            fx.timeline.push(
                Kind::Blast,
                200 + i,
                Vec3::new(490.0 + i as f32 * 5.0, 18.0, 505.0),
                Vec3::Y,
                34.0,
                now - 0.01,
            );
        }
        for i in 0..4u32 {
            fx.timeline.push(
                Kind::Wreck,
                300 + i,
                Vec3::new(515.0 + i as f32 * 6.0, 16.0, 515.0),
                Vec3::Y,
                1.0,
                now - 0.2,
            );
        }
        for i in 0..4i32 {
            scene.sim.battle.rounds.push(make_round(
                template,
                BattleWeapon::Blast,
                [500 + i * 8, 22, 490],
                [512 + i * 8, 22, 490],
            ));
        }
        scene.sim.shield_hits.push(sim_core::blast::ShieldHit {
            shield: 0,
            at: [502, 20, 502],
            drained: 120,
            collapsed: true,
        });
        scene.sim.shields.push(sim_core::blast::RangeShield {
            at: [508, 18, 508],
            radius: 30,
            charge: 200,
            down: 0,
            hits: 1,
            allied: None,
            owner_unit: None,
        });

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(GasInput::default())
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);
        app.world_mut().spawn((
            render::gas::GasCamera,
            GlobalTransform::from_translation(Vec3::new(500.0, 90.0, 500.0)),
        ));

        app.update();
        let point_lights = snapshot_lights(&mut app);
        assert_eq!(point_lights.len(), MAX_COMBAT_LIGHTS);

        let gpu_frame0 = app.world().resource::<GasInput>().combat_lights.clone();
        assert_eq!(
            gpu_frame0.lights.len(),
            MAX_GPU_COMBAT_LIGHTS,
            "64-slot CombatLight SSBO must saturate to exactly 64 active lights"
        );
        // Near bright blasts + shield collapse around (500, *, 500) must beat far dim blasts at (2200, *, 2200).
        for slot in 0..7 {
            let p = gpu_frame0.lights[slot].pos_radius.truncate();
            assert!(
                p.distance(Vec3::new(500.0, 20.0, 505.0)) < 60.0,
                "slot {slot} should rank near bright flash ahead of far blasts, got {p:?}"
            );
        }

        // Pause invariance: repeated updates freeze 64-slot SSBO bitwise identically.
        app.world_mut().resource_mut::<Scene>().paused = true;
        app.update();
        let gpu_paused = app.world().resource::<GasInput>().combat_lights.clone();
        assert_eq!(gpu_frame0, gpu_paused);

        // F3 clears all 64 GPU combat lights cleanly; leaving F3 restores them.
        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        assert!(app.world().resource::<GasInput>().combat_lights.lights.is_empty());

        app.world_mut().resource_mut::<PolygonModels>().0 = true;
        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().combat_lights.lights,
            gpu_frame0.lights
        );

        // Generation reset clears shield flashes & bumps generation cleanly.
        app.world_mut().resource_mut::<fire::Effects>().clear();
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.battle.rounds.clear();
            s.sim.shield_hits.clear();
            s.sim.shields.clear();
            s.generation += 1;
            s.sim.tick = 0;
        }
        app.update();
        let after_reset = &app.world().resource::<GasInput>().combat_lights;
        assert!(after_reset.lights.is_empty());
        assert_eq!(after_reset.generation, 2);
    }

    #[test]
    fn combat_lights_gpu_ssbo_keeps_gas_energy_for_bounce_and_persists_shield_hits() {
        let (mut scene, _template) = battle_scene_with_round_template();
        let tick = scene.sim.tick;
        let now = timeline::seconds(tick, 0.0);

        let mut fx = fire::Effects::default();
        fx.push_energy_impact_for_test(
            Impact {
                at: [700, 16, 200],
                from: [660, 16, 200],
                weapon: BattleWeapon::Energy,
            },
            tick,
        );
        fx.push_nuclear_for_test(Vec3::new(820.0, 16.0, 200.0), now - 0.05);
        scene.sim.shield_hits.push(sim_core::blast::ShieldHit {
            shield: 1,
            at: [420, 20, 200],
            drained: 40,
            collapsed: false,
        });

        let mut gas = GasInput::default();
        fx.battle_energy(&scene.sim, 0.0, &mut gas.params);

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(gas)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        // Bevy PointLights dedup gas-shaded Energy impact & Nuclear flash (0 PointLights),
        // while the 64-slot GPU CombatLight SSBO KEEPS them for multi-bounce GI plus the shield hit!
        assert!(snapshot_lights(&mut app).iter().all(|r| r.3 == 0.0));
        let gpu_lights = &app.world().resource::<GasInput>().combat_lights.lights;
        assert_eq!(gpu_lights.len(), 3, "expected nuclear + energy impact + shield hit in GPU SSBO");
        assert!(gpu_lights.iter().any(|l| (l.pos_radius.x - 820.0).abs() < 2.0));
        assert!(gpu_lights.iter().any(|l| (l.pos_radius.x - 700.0).abs() < 2.0
            && l.color_flags.w >= COMBAT_LIGHT_FLAG_BOUNCE + COMBAT_LIGHT_FLAG_GAS_DUPLICATE - 0.1));
        assert!(gpu_lights.iter().any(|l| (l.pos_radius.x - 420.0).abs() < 2.0));

        // Advance 2 ticks after transient `sim.shield_hits` clears: recorded shield flash decays smoothly!
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.shield_hits.clear();
            s.sim.tick += 2;
        }
        app.update();
        let after_2_ticks = &app.world().resource::<GasInput>().combat_lights.lights;
        assert!(
            after_2_ticks.iter().any(|l| (l.pos_radius.x - 420.0).abs() < 2.0),
            "recorded shield deflection flash must persist smoothly after transient tick event clears"
        );
    }

    #[test]
    fn ortho_camera_ranks_64_slot_lights_by_projected_ground_focus_not_sky_eye() {
        let (scene, _template) = battle_scene_with_round_template();
        let tick = scene.sim.tick;
        let now = timeline::seconds(tick, 0.0);

        // Put 64 equal-radiance blasts directly underneath the ortho sky eye at `(1775, 16, 160)`
        // and 4 blasts at the projected PG v2 ground focus `(1200, 80, 1200)`.
        // Eye is at `focus + (575, 765, -1040) = (1775, 845, 160)` (PG v2 ortho offset).
        let mut fx = fire::Effects::default();
        for i in 0..64u32 {
            fx.timeline.push(
                Kind::Blast,
                i,
                Vec3::new(1775.0 + (i % 8) as f32 * 4.0, 16.0, 160.0 + (i / 8) as f32 * 4.0),
                Vec3::Y,
                22.0,
                now - 0.05,
            );
        }
        for i in 0..4u32 {
            fx.timeline.push(
                Kind::Blast,
                100 + i,
                Vec3::new(1200.0 + i as f32 * 5.0, 80.0, 1200.0),
                Vec3::Y,
                22.0,
                now - 0.05,
            );
        }

        let mut gas = GasInput::default();
        gas.params.camera = Vec4::new(1200.0, 80.0, 1200.0, 1.0);
        gas.params.terrain_wrap.w = 81.0;

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fx)
            .insert_resource(gas)
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);
        let sky_eye = Vec3::new(1775.0, 845.0, 160.0);
        let focus = Vec3::new(1200.0, 80.0, 1200.0);
        app.world_mut().spawn((
            render::gas::GasCamera,
            GlobalTransform::from(Transform::from_translation(sky_eye).looking_at(focus, Vec3::Y)),
            Projection::Orthographic(OrthographicProjection::default_3d()),
        ));

        app.update();
        let cl = &app.world().resource::<GasInput>().combat_lights;
        assert!(cl.managed, "combat_lights.sync must mark CombatLightInput as managed");
        assert_eq!(cl.lights.len(), MAX_GPU_COMBAT_LIGHTS);
        // The 4 blasts at the projected ground focus `(1200, 80, 1200)` must claim slots 0..4!
        for slot in 0..4 {
            let p = cl.lights[slot].pos_radius.truncate();
            assert!(
                p.distance(focus) < 30.0,
                "ortho slot {slot} must rank ground-focus light ahead of under-eye light, got {p:?}"
            );
        }

        // F3 clears lights while keeping `managed = true` so fallback energy_sources are not re-injected.
        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        let cl_f3 = &app.world().resource::<GasInput>().combat_lights;
        assert!(cl_f3.managed);
        assert!(cl_f3.lights.is_empty());
    }

    #[test]
    fn in_flight_flame_round_emits_interpolated_bevy_point_light() {
        let (mut scene, template) = battle_scene_with_round_template();
        scene.sim.battle.rounds = vec![make_round(
            template,
            BattleWeapon::Flame,
            [100, 20, 300],
            [140, 20, 300],
        )];
        scene.acc = 0.5 / sim_core::TICKS_PER_SECOND as f32;

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(fire::Effects::default())
            .insert_resource(GasInput::default())
            .insert_resource(PolygonModels(true))
            .init_resource::<CombatLightPool>()
            .add_systems(Update, sync);

        app.update();
        let lit: Vec<_> = snapshot_lights(&mut app)
            .into_iter()
            .filter(|r| r.3 > 0.0)
            .collect();
        assert_eq!(lit.len(), 1, "expected 1 active PointLight for in-flight Flame round");
        assert_eq!(lit[0].2, AMBER_ORANGE);
        assert!((lit[0].3 - 1_800_000.0).abs() < 1.0);
        assert!((lit[0].4 - 28.0).abs() < 1e-4);
        assert!(
            lit[0].6.distance(Vec3::new(120.0, 20.0, 300.0)) < 1e-3,
            "Flame PointLight must interpolate midpoint, got {:?}",
            lit[0].6
        );
    }
}
