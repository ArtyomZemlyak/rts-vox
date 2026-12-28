//! Presentation of placed charges and one transition from a live hull to a wreck.
//! The simulation owns body cuts, detached masses, ground damage and heat.
use super::*;
use sim_core::blast::{battle::Impact, RangeUnit};

const RECENT: u32 = sim_core::TICKS_PER_SECOND as u32 / 3;

use render::gas::impact::cold;

/// The old range gun can dress an impact with extra block meshes. In
/// a battle its global impact is a placed charge, already represented by
/// the simulation's fragments. Annihilation never creates solid debris.
pub(crate) fn legacy_ejecta(sim: &BlastRange) -> bool {
    !sim.battle_mode() && !cold(&sim.config)
}

#[derive(Clone, Copy)]
struct Strike {
    centre: Vec3,
    incident: Vec3,
    cold: bool,
    planted: bool,
}

fn at(point: [i32; 3]) -> Vec3 {
    Vec3::from(point.map(|n| n as f32))
}

impl Effects {
    // The last shell can finish just before the hull loses connectivity.
    // Keep a short visual history. It is not damage attribution or scoring.
    pub(super) fn remember_impacts(&mut self, sim: &BlastRange) {
        while self
            .strikes
            .front()
            .is_some_and(|(_, tick)| sim.tick.saturating_sub(*tick) > RECENT)
        {
            self.strikes.pop_front();
        }
        for impact in &sim.battle.impacts {
            if impact.weapon.bursts() || impact.weapon == BattleWeapon::Kinetic {
                if self.strikes.len() == 32 {
                    self.strikes.pop_front();
                }
                self.strikes.push_back((*impact, sim.tick));
            }
        }
    }

    fn strike(&self, sim: &BlastRange, core: Vec3) -> Option<Strike> {
        let recent = |tick| sim.tick.checked_sub(tick).is_some_and(|d| d <= RECENT);
        let mut closest = None;
        let mut best = f32::INFINITY;
        let mut consider = |s: Strike, c: &ExplosionConfig| {
            let radius = c.half_cells as f32 * c.cell_units as f32;
            let d = core.distance_squared(s.centre);
            if d <= radius * radius && d < best {
                best = d;
                closest = Some(s);
            }
        };
        if sim.battle_mode() {
            let previous = self
                .strikes
                .iter()
                .rev()
                .filter(|(_, tick)| *tick != sim.tick && recent(*tick))
                .map(|&(i, _)| i);
            let waves = sim.battle.wave_progress().map(|w| Impact {
                weapon: w.weapon,
                at: w.at,
                from: w.at,
            });
            // Test fresh impacts first. At equal distance keep the last
            // free sweep sample in preference to a directionless wave.
            for i in sim
                .battle
                .impacts
                .iter()
                .copied()
                .chain(previous)
                .chain(waves)
            {
                if !i.weapon.bursts() && i.weapon != BattleWeapon::Kinetic {
                    continue;
                }
                let centre = at(i.at);
                consider(
                    Strike {
                        centre,
                        incident: centre - at(i.from),
                        cold: i.weapon == BattleWeapon::Annihilation,
                        planted: false,
                    },
                    sim.battle.config(i.weapon),
                );
            }
        }
        if let Some(p) = sim.impact.filter(|_| recent(sim.impact_tick)) {
            let centre = at(p);
            let incident = if sim.battle_mode() {
                Vec3::ZERO
            } else {
                centre - self.last_kinetic_shell.unwrap_or(centre)
            };
            consider(
                Strike {
                    centre,
                    incident,
                    cold: cold(&sim.config),
                    planted: sim.battle_mode(),
                },
                &sim.config,
            );
        }
        closest
    }

    pub(super) fn annihilation_at(&self, sim: &BlastRange, core: Vec3) -> bool {
        self.strike(sim, core).is_some_and(|s| s.cold)
    }

    pub(super) fn lost_hull(&mut self, sim: &BlastRange, unit: &RangeUnit, now: f32) {
        let core = at(
            unit.world_pos([unit.body.core.0, unit.body.core.1, unit.body.core.2].map(usize::from))
        );
        let vent = destruction_origin(unit);
        let strike = self.strike(sim, core);
        if submerged_contact(sim, core, core) {
            return;
        }
        self.shock_contact(vent, now);
        if let Some(s) = strike.filter(|s| s.cold) {
            if !(s.planted && charge_this_tick(sim).is_some()) {
                self.cold_aftermath(vent, now);
            }
            return;
        }
        let axis = strike.map_or(Vec3::ZERO, |s| {
            let offset = core - s.centre;
            let impulse = offset.normalize_or_zero() + s.incident.normalize_or_zero() * 0.55;
            impulse.with_y(0.).normalize_or_zero()
        });
        let vol = &unit.body.vol;
        let length = (vol.nx as f32 * vol.ny as f32 * vol.nz as f32).cbrt() * unit.body.mm as f32
            / voxel::unit::WORLD_MM as f32;
        let scale = (length / 40.).sqrt().clamp(0.65, 1.65);
        self.destruction(vent, now, axis, scale);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Flash {
    pub(super) at: Vec3,
    pub(super) born: f32,
    scale: f32,
}

/// A live reservoir or spill, not a second detonation. Keep the terrain
/// and mesh colours in sync, with a much shorter reach than a hull flash.
#[derive(Clone, Copy)]
pub(super) struct Flame {
    pub(super) at: Vec3,
    strength: f32,
}

impl Flame {
    fn sample(self, now: f32) -> (Vec3, f32) {
        let phase = self.at.x * 0.16 + self.at.z * 0.11;
        let roll = (now * 11.6 + phase).sin() * 0.14 + (now * 17.1 - phase).sin() * 0.08;
        let tint = Vec3::new(1., 0.295 + 0.17 * roll, 0.047);
        (tint, self.strength * (0.90 + roll))
    }

    fn range(self) -> f32 {
        11. + 16. * self.strength.sqrt()
    }

    pub(super) fn light(self, now: f32, light: &mut PointLight) {
        let (c, strength) = self.sample(now);
        light.color = Color::linear_rgb(c.x, c.y, c.z);
        light.intensity = 1_040_000. * strength;
        light.range = self.range();
        light.radius = 1.75;
    }
}

impl Flash {
    pub(super) const LIFE: f32 = 0.45;
    fn sample(&self, now: f32) -> (Vec3, f32) {
        let t = ((now - self.born) / Self::LIFE).clamp(0., 1.);
        // The early incandescent discharge recedes before the orange afterglow.
        let colour = Vec3::new(1., 0.51, 0.19).lerp(Vec3::new(1., 0.125, 0.022), smooth01(t * 3.1));
        let pulse = (1. - smooth01(t)) * (0.36 + 0.64 * (1. - smooth01(t * 3.25)));
        (colour, pulse * self.scale * self.scale)
    }
    fn range(&self) -> f32 {
        95. * self.scale
    }
    pub(super) fn light(&self, now: f32, light: &mut PointLight) {
        let (c, strength) = self.sample(now);
        light.color = Color::linear_rgb(c.x, c.y, c.z);
        light.intensity = 14_000_000. * strength;
        light.range = self.range();
        light.radius = 4. * self.scale;
    }
}

impl Effects {
    // The Bevy point lights above only reach meshes. Terrain uses the
    // existing tile cull and visibility ray. Never evict a weapon light.
    pub(super) fn wreck_lights(
        &self,
        params: &mut render::gas::GasParams,
        mut count: usize,
        now: f32,
    ) -> usize {
        let start = count;
        for f in self.deaths.iter().rev() {
            if count == render::gas::ENERGY_SOURCES || count >= start + 3 {
                break;
            }
            let (colour, k) = f.sample(now);
            if k <= 0.01 {
                continue;
            }
            params.energy_sources[count] = render::gas::EnergySource {
                weapon: Vec4::new(6., 0., f.range(), 0.),
                energy: f.at.extend(10.5 * k),
                beam: Vec4::ZERO,
                control: colour.extend(1.),
            };
            count += 1;
        }
        let reserved = usize::from(self.nuclear.last().is_some_and(|(_, born)| now - born < 12.));
        let slots = DEATH_LIGHTS.saturating_sub(self.deaths.len() + reserved);
        for f in self.fuel_lights.iter().take(slots) {
            if count == render::gas::ENERGY_SOURCES || count >= start + 3 {
                break;
            }
            let (colour, k) = f.sample(now);
            if k <= 0.01 {
                continue;
            }
            params.energy_sources[count] = render::gas::EnergySource {
                weapon: Vec4::new(6., 0., f.range(), 0.),
                energy: f.at.extend(0.78 * k),
                beam: Vec4::ZERO,
                control: colour.extend(1.),
            };
            count += 1;
        }
        count
    }

    /// Vent, incandescent material, unpowered spall and cooling exhaust.
    /// No secondary damage, fuel, gameplay fragments or persistent lights.
    pub(super) fn destruction(&mut self, at: Vec3, now: f32, impulse: Vec3, scale: f32) {
        let needed = self
            .particles
            .len()
            .saturating_add(DEATH_PARTICLES)
            .saturating_sub(CAP);
        self.timeline.evict(needed);
        self.particles.drain(..needed);
        if self.deaths.len() == DEATH_LIGHTS {
            self.deaths.remove(0);
        }
        self.deaths.push(Flash {
            at,
            born: now,
            scale,
        });
        let key = self.serial ^ at.x.to_bits().rotate_left(11) ^ at.z.to_bits().rotate_left(19);
        let sample = |i: u32| noise(key.wrapping_add(i));
        let theta = std::f32::consts::TAU * sample(801);
        let axis = impulse.normalize_or(Vec3::new(theta.cos(), 0., theta.sin()));
        let side = Vec3::Y.cross(axis);
        let fan = |i: u32| {
            let a = (sample(i) * 2. - 1.) * if i.is_multiple_of(3) { 1.82 } else { 0.83 };
            let sign = if i.is_multiple_of(4) { -1. } else { 1. };
            axis * (a.cos() * sign) + side * a.sin()
        };
        self.timeline.push(
            timeline::Kind::Wreck,
            self.serial,
            at,
            axis,
            16. * scale,
            now,
        );

        // A short additive core, separate from the shell's volumetric plume.
        self.add(at, Vec3::Y * 8., now, 0.145, 13. * scale, false);
        self.particles.last_mut().unwrap().contact = Some(ContactKind::Flash);
        // A brief pressure release from the compartment, accounted for
        // inside the original ten flames. The three broad jets emerge
        // first, close to the breach. Faster narrow tongues break away.
        // None of these is a continuing source of heat or fuel.
        for i in 0..10u32 {
            let k = i * 23;
            let dir = fan(k);
            let (out, up, life, edge) = if i < 3 {
                (
                    9. + 19. * sample(k + 2),
                    33. + 26. * sample(k + 3),
                    0.48 + 0.21 * sample(k + 4),
                    9.4 + 4.6 * sample(k + 5),
                )
            } else {
                (
                    29. + 41. * sample(k + 2),
                    14. + 38. * sample(k + 3),
                    0.26 + 0.19 * sample(k + 4),
                    4.6 + 4.1 * sample(k + 5),
                )
            };
            self.add_burst_flame(
                at + dir * ((1.2 + sample(k + 1) * 3.6) * scale),
                (dir * out + Vec3::Y * up) * scale,
                now,
                life,
                edge * scale,
            );
            self.particles.last_mut().unwrap().motion = Motion::Vent;
        }
        // Lighter sparks outrun the lobes. Wide plates tumble along a
        // shorter arc and can rebound on dry surfaces. Both have gravity.
        for i in 0..20u32 {
            let k = 240 + i * 13;
            let dir = fan(k);
            let (kind, reach, lift, life, edge) = if i < 12 {
                (
                    ContactKind::Spark,
                    45. + sample(k + 1) * 69.,
                    22. + sample(k + 2) * 56.,
                    0.33 + sample(k + 3) * 0.51,
                    0.46 + sample(k + 4) * 0.68,
                )
            } else {
                (
                    ContactKind::Chip,
                    22. + sample(k + 1) * 44.,
                    15. + sample(k + 2) * 31.,
                    1.16 + sample(k + 3) * 0.55,
                    1.35 + sample(k + 4) * 2.1,
                )
            };
            let speed = scale.sqrt();
            let origin = at + dir * ((3. + sample(k + 5) * 3.) * scale);
            self.add(
                origin,
                (dir * reach + Vec3::Y * lift) * speed,
                now,
                life,
                edge * scale,
                false,
            );
            self.particles.last_mut().unwrap().contact = Some(kind);
        }
        for i in 0..10u32 {
            let k = 514 + i * 31;
            let dir = fan(k);
            let offset = dir * (2. + sample(k + 1) * 5.) + Vec3::Y * (2. + sample(k + 2) * 5.);
            let drift = dir * (4. + sample(k + 3) * 8.) + Vec3::Y * (9. + sample(k + 4) * 14.);
            self.add(
                at + offset * scale,
                drift * scale,
                now,
                1.35 + sample(k + 5) * 1.25,
                (5.2 + sample(k + 6) * 6.) * scale,
                true,
            );
        }
    }
}

/// A short pressure pulse uses the same floor and clock as other hot
/// particles. Fuel flames use their own emitter, lifetime and material.
pub(super) fn jet(p: &Particle, floor: f32) -> render::vfx_gpu::GpuParticle {
    use render::vfx_gpu::{GpuParticle, ParticleArchetype, ParticleBlend};
    GpuParticle::new(
        p.at,
        p.velocity,
        p.life,
        p.edge * 0.65,
        p.edge * 1.36,
        floor,
        0.76,
        [0.072, 0.055, 0.047, 0.94],
        ParticleArchetype::WreckJet,
        ParticleBlend::AlphaLit,
        1.86,
        0.0,
        p.seed,
    )
}

impl Effects {
    /// The reservoir can fall into a crater long after its owner disappeared.
    /// Spawn close to the moving source. A bright tongue is shorter-lived
    /// than the soot it leaves behind. No heat is submitted back to the sim.
    pub(super) fn burning_fuel(
        &mut self,
        sim: &BlastRange,
        at: Vec3,
        motion: Vec3,
        now: f32,
        amount: u32,
    ) {
        if amount == 0 || !motion.is_finite() || !at.is_finite() {
            return;
        }
        let scale = (amount.min(1000) as f32 / 1000.).sqrt();
        let key = self.serial ^ at.x.to_bits().rotate_left(7) ^ at.z.to_bits().rotate_left(16);
        let sample = |i: u32| noise(key.wrapping_add(i));
        if submerged_contact(sim, at, at) {
            if let Some(top) = surface_fx::water_at_foot(sim, at) {
                let idx = self.particles.len();
                self.add(top, Vec3::Y * 9., now, 0.65, 4.2 * scale, true);
                if let Some(p) = self.particles.get_mut(idx) {
                    p.steam = true;
                }
            }
            return;
        }
        // A shared root follows the real spill. Only the smaller tongues
        // wander sideways as successive emissions rise into the wind.
        let theta = now * 4.8 + 1.8 * (sample(11) - 0.5);
        let side = Vec3::new(theta.cos(), 0., theta.sin());
        let wind = Vec3::new(1.7, 0., 0.9);
        // Only a genuinely moving spill pulls its flame into a short
        // wake. The direction comes from the same fixed-step trajectory
        // as the collision, including any inherited horizontal velocity.
        let flying = motion.length_squared() > 0.0001;
        let slip = motion.clamp_length_max(90.);
        let lift = if flying { 0.9 } else { 2.45 };
        let centre = at + Vec3::Y * (lift * scale);
        let strength = scale * scale * if flying { 0.36 } else { 1. };
        let light = Flame { at: centre, strength };
        // At most three local spill sources, selected by power and stable
        // source order. Projectile, strategic and hull light slots win.
        let pos = self.fuel_lights.partition_point(|p| p.strength >= strength);
        if pos < 3 {
            self.fuel_lights.insert(pos, light);
            self.fuel_lights.truncate(3);
        }
        if self.particles.len() >= CAP {
            return;
        }
        if flying {
            let tail = -slip * 0.034;
            let lobes = if amount >= 500 { 2 } else { 1 };
            for i in 0..lobes {
                let k = 17 + 6 * i;
                let follow = if i == 0 { 0.1 } else { 0.9 };
                let across = side * (sample(k) - 0.5);
                let root = centre + tail * follow + across * scale;
                let vent = (0.25 - 0.16 * follow) * slip
                    + wind
                    + across * 6.
                    + Vec3::Y * (3. + sample(k + 1) * 4.);
                let edge = (2.05 + sample(k + 2) * 0.82) * (1. - 0.39 * follow) * scale;
                let idx = self.particles.len();
                self.add(root, vent, now, 0.13 + sample(k + 3) * 0.09, edge, false);
                if let Some(p) = self.particles.get_mut(idx) {
                    p.fuel = true;
                }
            }
            if sim.tick.is_multiple_of(2) {
                self.add(
                    centre + tail,
                    slip * 0.08 + side * 2.8 + Vec3::Y * 4.,
                    now,
                    0.54 + sample(63) * 0.54,
                    (2.5 + sample(64) * 1.6) * scale,
                    true,
                );
            }
            return;
        }
        let above = at + Vec3::Y * (0.62 * scale);
        let lobes = if amount >= 500 { 2 } else { 1 };
        for i in 0..lobes {
            let k = i * 7;
            let drift = side * if i == 0 { 0.42 } else { -1. };
            let root = above + drift * ((0.14 + sample(k + 3) * 0.77) * scale);
            let size = if i == 0 {
                1.
            } else {
                0.38 + 0.33 * sample(k + 6)
            };
            let edge = (3.22 + sample(k + 4) * 1.88) * scale * size;
            let lift = if i == 0 { 10.2 } else { 5.3 };
            let vel =
                wind + drift * (0.65 + sample(k) * 3.) + Vec3::Y * (lift + sample(k + 1) * 8.);
            let idx = self.particles.len();
            self.add(root, vel, now, 0.26 + sample(k + 2) * 0.27, edge, false);
            if let Some(p) = self.particles.get_mut(idx) {
                p.fuel = true;
            }
        }
        if sim.tick.is_multiple_of(2) {
            let drift = wind * 1.7 + side * 2.7 + Vec3::Y * (8.3 + sample(141) * 5.5);
            self.add(
                above + Vec3::Y * (3.52 * scale) + side * scale,
                drift,
                now,
                1.4 + sample(13) * 1.22,
                (5.2 + sample(9) * 3.9) * scale,
                true,
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use render::gas::{GasParams, ENERGY_SOURCES};
    use timeline::Kind;
    #[test]
    fn falling_fuel_follows_the_real_velocity_then_lights_the_floor() {
        let sim = BlastRange::with_layout(config(false, false), effects_battle_layout()).unwrap();
        let at = Vec3::new(128., 66., 148.);
        let mut fx = Effects::default();
        fx.burning_fuel(&sim, at, Vec3::new(-16., -72., 0.), 3., 1000);
        assert_eq!(fx.fuel_lights.len(), 1);
        let air = fx.fuel_lights[0];
        let mut flames = fx.particles.iter().filter(|p| p.fuel);
        let head = flames.next().unwrap();
        let tail = flames.next().unwrap();
        assert!(head.velocity.y < 0. && head.at.y + 1. < tail.at.y);
        assert!(head.life < 0.23 && tail.life < 0.23 && head.edge < 3.);
        assert!(flames.next().is_none());
        fx.clear();
        assert!(fx.fuel_lights.is_empty());
        fx.burning_fuel(&sim, at, Vec3::ZERO, 3., 1000);
        let pool = fx.fuel_lights[0];
        assert!(pool.strength > air.strength && pool.range() < 30.);
        let mut params = GasParams::default();
        let n = ENERGY_SOURCES - 1;
        params.energy_sources[n - 1].weapon.x = 2.;
        assert_eq!(fx.wreck_lights(&mut params, n, 3.), ENERGY_SOURCES);
        assert_eq!(params.energy_sources[n - 1].weapon.x, 2.);
        let s = &params.energy_sources[n];
        let mut bulb = PointLight::default();
        pool.light(3., &mut bulb);
        assert_eq!(s.weapon.x, 6.);
        assert_eq!(s.energy.truncate(), pool.at);
        assert_eq!(s.weapon.z, bulb.range);
        assert!(s.energy.w > 0. && bulb.intensity > 0.);
        assert!(s.control.x > s.control.y && s.control.y > s.control.z);
        for amount in [1, 200, 400, 800, 900] {
            fx.burning_fuel(&sim, at, Vec3::ZERO, 3., amount);
        }
        assert_eq!(fx.fuel_lights.len(), 3);
        assert!(fx.fuel_lights[2].strength > 0.79);
        fx.destruction(Vec3::X, 3., Vec3::Z, 1.);
        assert_eq!(fx.wreck_lights(&mut params, n, 3.), ENERGY_SOURCES);
        assert_eq!(params.energy_sources[n].energy.x, 1.);
    }

    #[test]
    fn spill_has_a_narrow_updraft_and_never_vents_when_dry_or_over_budget() {
        let sim = BlastRange::with_layout(config(false, false), effects_battle_layout()).unwrap();
        let at = Vec3::new(128., 66., 148.);
        let mut fx = Effects::default();
        fx.burning_fuel(&sim, at, Vec3::ZERO, 3.0, 0);
        assert!(fx.particles.is_empty());
        fx.serial = u32::MAX - 1;
        fx.burning_fuel(&sim, at, Vec3::ZERO, 3.0, 1000);
        let flames: Vec<_> = fx.particles.iter().filter(|p| p.fuel).collect();
        assert_eq!(flames.len(), 2);
        assert!(flames[0].at.distance(flames[1].at) < 1.3);
        for p in flames {
            assert!(is_gpu_vfx_particle(p) && !p.smoke && !p.burst_flame && !p.burst_flash);
            assert!(p.at.distance(at) < 2. && p.velocity.y > 0. && p.life < 0.55);
        }
        let first = fx.particles[0];
        fx.particles.resize(CAP, first);
        let before = fx.replay_particles();
        fx.burning_fuel(&sim, at, Vec3::ZERO, 3.1, 1000);
        assert_eq!(before, fx.replay_particles());
    }

    #[test]
    fn wreck_vents_follow_the_impulse_and_taper_after_the_flash() {
        let mut fx = Effects::default();
        fx.serial = u32::MAX - 5;
        fx.destruction(Vec3::new(162., 34., 197.), 0., Vec3::X, 1.);
        assert_eq!(fx.particles.len(), DEATH_PARTICLES);
        let count = |kind| {
            fx.particles
                .iter()
                .filter(|p| p.contact == Some(kind))
                .count()
        };
        assert_eq!(count(ContactKind::Flash), 1);
        assert_eq!(count(ContactKind::Spark), 12);
        assert_eq!(count(ContactKind::Chip), 8);
        assert_eq!(fx.particles.iter().filter(|p| p.smoke).count(), 10);
        assert_eq!(fx.particles.iter().filter(|p| p.burst_flame).count(), 10);
        let mut jets = 0;
        for p in &fx.particles {
            let vent = matches!(p.motion, Motion::Vent);
            assert_eq!(p.burst_flame, vent);
            if vent {
                jets += 1;
                assert!(!p.fuel && !p.smoke && p.contact.is_none() && is_gpu_vfx_particle(p));
                assert!(p.velocity.y >= 14. && p.life < 0.70);
                assert!(p.at.distance(fx.deaths[0].at) < 5.);
                let gp = jet(p, 0.);
                let kind = render::vfx_gpu::ParticleArchetype::WreckJet as u32;
                assert_eq!(gp.color_meta[2] & 255, kind);
                assert_eq!(gp.color_meta[3], p.seed);
                assert!(gp.size_phys[0] > 0. && gp.size_phys[0] < gp.size_phys[1]);
                let first = gp.advance_for_age(0., 98.1).unwrap();
                assert_eq!(first.pos_age, p.at.extend(0.).to_array());
                let halfway = gp.advance_for_age(p.life * 0.5, 98.1).unwrap();
                assert!(halfway.pos_age[1] > first.pos_age[1]);
                assert!(gp.advance_for_age(p.life, 98.1).is_none());
            }
        }
        assert_eq!(jets, 10);
        assert!(!fx.particles.iter().any(|p| p.burst_flash));
        let mut other = Effects::default();
        other.serial = u32::MAX - 5;
        other.destruction(Vec3::new(162., 34., 197.), 0., Vec3::NEG_X, 1.);
        for (l, r) in fx.particles.iter().zip(&other.particles) {
            assert!(l.at.is_finite() && l.velocity.is_finite());
            assert!((l.velocity.x + r.velocity.x).abs() < 0.0001);
            assert!((l.velocity.z + r.velocity.z).abs() < 0.0001);
            assert_eq!(l.velocity.y, r.velocity.y);
            assert!(l.life > 0. && l.edge > 0.);
            if l.contact == Some(ContactKind::Chip) {
                assert!(!is_gpu_vfx_particle(l));
            }
        }
        let flash = fx.deaths[0];
        let (early, k) = flash.sample(0.);
        let (late, k2) = flash.sample(0.24);
        assert!(early.y > late.y && k > k2 && k2 > 0.);
        assert_eq!(flash.sample(Flash::LIFE).1, 0.);
        let mut light = PointLight::default();
        flash.light(0.24, &mut light);
        let mut p = GasParams::default();
        assert_eq!(fx.wreck_lights(&mut p, 0, 0.24), 1);
        let s = &p.energy_sources[0];
        assert_eq!(s.energy.truncate(), flash.at);
        assert_eq!(s.weapon.z, light.range);
        assert_eq!(s.control.truncate(), late);
        assert!((light.intensity / 14_000_000. - s.energy.w / 10.5).abs() < 0.00001);
        assert_eq!(fx.wreck_lights(&mut p, 0, Flash::LIFE), 0);
    }

    #[test]
    fn limited_wreck_spill_uses_only_free_terrain_light_slots() {
        let mut fx = Effects::default();
        for i in 0..DEATH_LIGHTS {
            fx.destruction(Vec3::X * i as f32, 0., Vec3::Z, 1.);
        }
        let mut p = GasParams::default();
        assert_eq!(fx.wreck_lights(&mut p, 0, 0.), 3);
        assert_eq!(p.energy_sources[0].energy.x, (DEATH_LIGHTS - 1) as f32);
        for n in [ENERGY_SOURCES, ENERGY_SOURCES - 1, ENERGY_SOURCES - 2] {
            let mut p = GasParams::default();
            for s in &mut p.energy_sources[..n] {
                s.weapon.x = 2.;
            }
            assert_eq!(fx.wreck_lights(&mut p, n, 0.), ENERGY_SOURCES);
            assert!(p.energy_sources[..n].iter().all(|s| s.weapon.x == 2.));
            assert!(p.energy_sources[n..].iter().all(|s| s.weapon.x == 6.));
        }
    }

    #[test]
    fn placed_charge_emits_once_and_keeps_cold_and_hot_deaths_distinct() {
        for ice in [false, true] {
            let config = config(ice, ice);
            let mut sim = BlastRange::with_layout(config, effects_battle_layout()).unwrap();
            sim.start_free_control().unwrap();
            let u = &sim.units[0];
            let hit = u.world_pos([u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from));
            let power = if ice { 1000 } else { 3500 };
            assert!(sim.scenario_charge(hit, power));
            assert!(!legacy_ejecta(&sim));
            assert!(charge_this_tick(&sim).is_none());
            let mut fx = Effects::default();
            fx.before(&sim);
            let mut detail = render::gas::ground_detail::GroundDetail::default();
            detail.observe_sim(&sim, 1);
            let burns = |d: &render::gas::ground_detail::GroundDetail| {
                d.stamps()
                    .iter()
                    .filter(|s| s.kind == render::gas::ground_detail::StampKind::Blast)
                    .count()
            };
            assert_eq!(burns(&detail), 0);
            let before = (sim.impact, sim.impact_tick);
            sim.step();
            let (event, actual) = charge_this_tick(&sim).unwrap();
            assert_eq!(before, (sim.impact, sim.impact_tick));
            detail.observe_sim(&sim, 1);
            let count = burns(&detail);
            if !ice {
                assert_eq!(count, 1);
                let mut first = render::gas::ground_detail::GroundDetail::default();
                first.observe_sim(&sim, 2);
                assert_eq!(burns(&first), 1);
                let s = first
                    .stamps()
                    .iter()
                    .find(|s| s.kind == render::gas::ground_detail::StampKind::Blast)
                    .unwrap();
                assert!(s.extent > 26.0);
                assert!((s.pos.y - hit[1] as f32).abs() <= 14.);
            }
            detail.observe_sim(&sim, 1);
            assert_eq!(burns(&detail), count);
            assert!(sim.battle.impacts.is_empty());
            assert_eq!(event.at, hit);
            assert_eq!(actual.energy, config.at_power(power).energy);
            assert_eq!(actual.gas_source_radius, config.gas_radius_at_power(power));
            assert_eq!(cold(&actual), ice);
            assert!(!sim.units[0].status.alive);
            let hash = sim.state_hash();
            let mut gas = GasInput::default();
            configure_gas(&sim, ice, ice, &mut gas);
            emit_battle_impacts_to_gas(&sim, &mut gas);
            assert_eq!(gas.atmosphere.peak_pending, 1);
            fx.capture(&sim);
            let first = fx.replay_particles();
            fx.capture(&sim);
            assert_eq!(fx.replay_particles(), first);
            assert_eq!(sim.state_hash(), hash);
            let events = |k| fx.timeline.events.iter().filter(|e| e.kind == k).count();
            if ice {
                assert_eq!((events(Kind::Blast), events(Kind::Wreck)), (0, 0));
                assert_eq!(fx.particles.iter().filter(|p| p.cold_vapor).count(), 7);
                assert!(fx.deaths.is_empty());
                assert!(!fx.particles.iter().any(|p| p.burst_flash || p.burst_flame));
            } else {
                assert_eq!((events(Kind::Blast), events(Kind::Wreck)), (1, 1));
                assert_eq!(fx.deaths.len(), 1);
                assert!(fx.particles.iter().any(|p| p.burst_flash));
            }
            fx.before(&sim);
            sim.step();
            assert!(charge_this_tick(&sim).is_none());
            detail.observe_sim(&sim, 1);
            assert_eq!(burns(&detail), count);
            emit_battle_impacts_to_gas(&sim, &mut gas);
            assert_eq!(gas.atmosphere.peak_pending, 1);
            fx.capture(&sim);
            assert_eq!(
                fx.timeline
                    .events
                    .iter()
                    .filter(|e| e.kind == Kind::Wreck)
                    .count(),
                usize::from(!ice)
            );
        }
    }
}
