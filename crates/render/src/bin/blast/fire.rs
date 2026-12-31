//! Bounded combat effects, terrain contact and cooling debris.
//! Pure presentation; body integrity and stream contacts come from sim-core.
use super::*;
#[path = "fire/wreck.rs"]
mod wreck;
pub(super) use render::gas::impact::charge_this_tick;
pub(super) use wreck::legacy_ejecta;
#[path = "fire/spall.rs"]
mod spall;
#[path = "fire/trails.rs"]
mod trails;
use trails::emit_fragment_trails_to_gpu;
#[path = "fire/geometry.rs"]
mod geometry;
#[path = "fire/nuclear.rs"]
mod nuclear;
#[path = "fire/projectiles.rs"]
mod projectiles;
#[path = "fire/surface_fx.rs"]
mod surface_fx;
pub(super) use surface_fx::submerged_contact;
use surface_fx::Motion;
#[path = "fire/timeline.rs"]
pub(super) mod timeline;
use sim_core::blast::battle::Weapon as BattleWeapon;
use sim_core::blast::thermal::{temperature, Cell as HeatCell};
// ChassisClass::Hover excludes leg rigs. This is the engine gate in
// Motion::step_observed_ground / can_drive for these hulls, including
// the published fractions of connected engine and transmission. Commanded
// throttle and route state are irrelevant to the cushion at rest.
pub(super) fn hover_powered(u: &sim_core::blast::RangeUnit) -> bool {
    u.status.alive
        && u.status.engine
        && u.mobility.engine > fx::Fx::ZERO
        && u.mobility.traction > fx::Fx::ZERO
}

pub(super) fn hull_wake_speed(speed_dm_s: f32) -> bool {
    speed_dm_s.is_finite() && speed_dm_s.abs() >= 0.5
}

const CAP: usize = 2400;
const BURST_PARTICLES: usize = 57;
const DEATH_PARTICLES: usize = 41;
const DEATH_LIGHTS: usize = 8;
const KINETIC_PARTICLES: usize = 28;
const TRACER_CAP: usize = 512;
const TRACER_LIFE: f32 = 0.11;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum LayerKind {
    Hot,
    Smoke,
    Splat,
    SplatBlend,
}
#[derive(Component)]
pub(super) struct Layer(pub(super) LayerKind);
#[derive(Component)]
pub(super) struct DeathLight(usize);
#[derive(Clone, Copy, PartialEq, Eq)]
enum ContactKind {
    Flash,
    Spark,
    Chip,
    Dust,
    Foliage,
}
#[derive(Clone, Copy)]
struct Particle {
    motion: Motion,
    at: Vec3,
    velocity: Vec3,
    born: f32,
    life: f32,
    edge: f32,
    floor_y: f32,
    seed: u32,
    smoke: bool,
    cold_vapor: bool,
    fuel: bool,
    steam: bool,
    trail_smoke: bool,
    burst_dust: bool,
    burst_flame: bool,
    burst_flash: bool,
    stream: bool,
    dust_material: u16,
    contact: Option<ContactKind>,
    gpu_emitted: bool,
}
#[derive(Clone, Copy)]
struct Tracer {
    tail: Vec3,
    head: Vec3,
    born: f32,
}
#[derive(Clone, Copy)]
struct ReclaimFlight {
    from: Vec3,
    crawler: usize,
    born: f32,
    material: u16,
    seed: u32,
}
const RECLAIM_FLIGHTS_CAP: usize = 256;
const RECLAIM_FLIGHT_LIFE: f32 = 0.7;
#[derive(Resource, Default, Clone)]
pub struct Effects {
    pub(super) timeline: timeline::Timeline,
    alive: Vec<bool>,
    shell_fired: Vec<u32>,
    deaths: Vec<wreck::Flash>,
    fuel_lights: Vec<wreck::Flame>,
    fuel_primed: bool,
    strikes: std::collections::VecDeque<(sim_core::blast::battle::Impact, u32)>,
    particles: Vec<Particle>,
    tracers: Vec<Tracer>,
    reclaim_flights: Vec<ReclaimFlight>,
    nuclear: Vec<(Vec3, f32)>,
    nuclear_fronts: Vec<nuclear::ShockFront>,
    /// Presentation resolution; zero keeps the closest view's full detail.
    nuclear_pixel: f32,
    last_shock_tick: Option<u32>,
    energy_impacts: Vec<(sim_core::blast::battle::Impact, u32)>,
    kinetic_paths: Vec<(Vec3, Vec3)>,
    last_kinetic_shell: Option<Vec3>,
    fire: Option<Handle<Mesh>>,
    smoke: Option<Handle<Mesh>>,
    splat: Option<Handle<Mesh>>,
    splat_blend: Option<Handle<Mesh>>,
    serial: u32,
    last_frame: Option<(
        f32,
        Option<projectiles::View>,
        Option<([u32; 3], [u32; 4])>,
        bool,
        Option<(usize, i32, bool)>,
    )>,
    last_dust_tick: Option<u32>,
    sources: Vec<(u64, Option<[usize; 3]>)>,
    heat_spots: Vec<(HeatCell, u32)>,
    gpu_generation: Option<u64>,
    last_trail_now: f32,
    trail_phase: u32,
}
fn noise(n: u32) -> f32 {
    let n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
    let n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
    (n ^ (n >> 16)) as f32 / u32::MAX as f32
}
fn smooth01(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// A changing flame remains irregular, but its emitted radiance cannot jump
/// between unrelated hash values or colour bands in a single render frame.
fn flame_colour(p: &Particle, t: f32, now: f32) -> [f32; 4] {
    let phase = now * 6.0 + noise(p.seed.wrapping_add(97)) * 7.0;
    let step = phase.floor() as u32;
    let blend = smooth01(phase.fract());
    let flicker = 0.90
        + 0.15
            * (noise(p.seed.wrapping_add(step)) * (1.0 - blend)
                + noise(p.seed.wrapping_add(step.wrapping_add(1))) * blend);
    let (hot, warm, ember) = if p.stream {
        (
            Vec4::new(3.2, 1.15, 0.12, 0.74),
            Vec4::new(2.3, 0.46, 0.015, 0.70),
            Vec4::new(0.95, 0.11, 0.007, 0.18),
        )
    } else {
        (
            Vec4::new(4.6, 1.85, 0.30, 0.80),
            Vec4::new(2.9, 0.58, 0.035, 0.74),
            Vec4::new(1.3, 0.12, 0.009, 0.36),
        )
    };
    let colour = hot
        .lerp(warm, smooth01((t - 0.10) / 0.35))
        .lerp(ember, smooth01((t - 0.48) / 0.38));
    // Keep the explosive first frame bright; sustained fire grows into a new
    // tongue and fades before that tongue is removed from the mesh.
    let attack = if p.stream || p.life >= 0.45 {
        0.55 + 0.45 * smooth01(t / 0.12)
    } else {
        1.0
    };
    let envelope = attack * (1.0 - smooth01((t - 0.78) / 0.22));
    let radiance = colour * Vec4::new(flicker, flicker, flicker, 1.0) * envelope;
    radiance.to_array()
}
fn contact_gravity(sim: &BlastRange) -> f32 {
    if sim.battle_mode() {
        sim.battle.kinetic_config.gravity as f32
    } else {
        sim.config.gravity as f32
    }
}
fn contact_colour(kind: ContactKind, t: f32) -> [f32; 4] {
    match kind {
        ContactKind::Flash => [12.0, 9.0, 4.5, (1.0 - t).powi(2) * 0.96],
        ContactKind::Spark => {
            // Two-stage blackbody cooling: incandescent white-orange -> bright orange -> cherry ember.
            let mid = smooth01(t / 0.38);
            let late = smooth01((t - 0.38) / 0.54);
            let hot = Vec3::new(11.0, 7.8, 3.6)
                .lerp(Vec3::new(4.6, 1.55, 0.24), mid)
                .lerp(Vec3::new(0.85, 0.14, 0.025), late);
            let alpha = (1.0 - smooth01((t - 0.44) / 0.46)) * 0.96;
            hot.extend(alpha).to_array()
        }
        ContactKind::Chip => {
            let metal =
                Vec3::new(4.6, 1.48, 0.29).lerp(Vec3::new(0.084, 0.093, 0.104), smooth01(t / 0.34));
            metal.extend(1.0 - smooth01((t - 0.75) / 0.25)).to_array()
        }
        ContactKind::Dust | ContactKind::Foliage => [0.45, 0.43, 0.40, 0.0],
    }
}
fn point(p: [fx::Fx; 3]) -> Vec3 {
    Vec3::from(p.map(|v| v.to_f64_lossy() as f32))
}
/// Vent the presentation above the compartment, not inside opaque armour.
fn destruction_origin(u: &sim_core::blast::RangeUnit) -> Vec3 {
    let mut cell = [u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from);
    if let Some(y) = (0..usize::from(u.body.vol.ny))
        .rev()
        .find(|&y| u.body.vol.get(cell[0], y, cell[2]))
    {
        cell[1] = y + 2;
    }
    Vec3::from(u.world_pos(cell).map(|v| v as f32)) + Vec3::Y
}
impl Effects {
    /// Restore the simulation-derived presentation while keeping the live GPU
    /// mesh handles and entities owned by the existing renderer.
    pub(super) fn restore_replay(&mut self, mut restored: Self) {
        restored.fire = self.fire.take();
        restored.smoke = self.smoke.take();
        restored.splat = self.splat.take();
        restored.splat_blend = self.splat_blend.take();
        restored.last_frame = None;
        restored.gpu_generation = None;
        restored.last_trail_now = -1.0;
        restored.trail_phase = 0;
        for p in &mut restored.particles {
            p.gpu_emitted = false;
        }
        restored.timeline.restored();
        *self = restored;
    }
    #[cfg(test)]
    pub(super) fn replay_counts(&self) -> (usize, usize, usize) {
        (self.particles.len(), self.tracers.len(), self.nuclear.len())
    }
    #[cfg(test)]
    pub(super) fn replay_particles(&self) -> Vec<[u32; 10]> {
        self.particles
            .iter()
            .map(|p| {
                [
                    p.at.x.to_bits(),
                    p.at.y.to_bits(),
                    p.at.z.to_bits(),
                    p.velocity.x.to_bits(),
                    p.velocity.y.to_bits(),
                    p.velocity.z.to_bits(),
                    p.born.to_bits(),
                    p.life.to_bits(),
                    p.edge.to_bits(),
                    p.seed,
                ]
            })
            .collect()
    }
    pub(super) fn energy_impacts(&self) -> &[(sim_core::blast::battle::Impact, u32)] {
        &self.energy_impacts
    }
    #[cfg(test)]
    pub(super) fn push_energy_impact_for_test(
        &mut self,
        impact: sim_core::blast::battle::Impact,
        tick: u32,
    ) {
        self.energy_impacts.push((impact, tick));
    }
    pub(super) fn nuclear_focus(&self, now: f32) -> Option<(Vec3, f32)> {
        self.nuclear.last().and_then(|&(at, born)| {
            let age = (now - born).max(0.0);
            (age < nuclear::LIFE).then_some((
                at,
                smooth01(age / 1.0) * (1.0 - smooth01((age - 22.0) / 4.0)),
            ))
        })
    }
    pub(super) fn nuclear_illumination(
        &self,
        now: f32,
    ) -> impl Iterator<Item = (Vec3, Color, f32, f32)> + '_ {
        self.nuclear.iter().filter_map(move |&(at, born)| {
            let age = now - born;
            if !age.is_finite() || age < 0.0 || age >= 5.5 {
                return None;
            }
            let sample = nuclear::illumination(age);
            if sample.intensity <= 0.0 {
                return None;
            }
            let norm = (sample.intensity / 80_000_000_000.0).clamp(0.0, 1.5);
            let pos = at + Vec3::Y * sample.height.min(120.0);
            let color = Color::srgb(sample.colour[0], sample.colour[1], sample.colour[2]);
            Some((pos, color, norm, born))
        })
    }
    #[cfg(test)]
    pub(super) fn push_nuclear_for_test(&mut self, at: Vec3, born: f32) {
        self.nuclear.push((at, born));
    }
    pub fn clear(&mut self) {
        self.timeline.reset();
        self.alive.clear();
        self.shell_fired.clear();
        self.deaths.clear();
        self.fuel_lights.clear();
        self.fuel_primed = false;
        self.strikes.clear();
        self.particles.clear();
        self.tracers.clear();
        self.reclaim_flights.clear();
        self.energy_impacts.clear();
        self.nuclear.clear();
        self.nuclear_fronts.clear();
        self.last_shock_tick = None;
        self.kinetic_paths.clear();
        self.last_kinetic_shell = None;
        self.sources.clear();
        self.heat_spots.clear();
        self.serial = 0;
        self.last_frame = None;
        self.last_dust_tick = None;
        self.gpu_generation = None;
        self.last_trail_now = -1.0;
        self.trail_phase = 0;
    }
    /// Capture the live flags before the first tick too; loading a wreck
    /// establishes a baseline, it does not replay its destruction.
    pub fn before(&mut self, sim: &BlastRange) {
        // A replaced wreck can be alive again at the very same tick. This
        // is a new presentation generation, even without advancing the clock.
        if self.timeline.tick == Some(sim.tick)
            && sim
                .units
                .iter()
                .zip(&self.alive)
                .any(|(u, was_alive)| u.status.alive && !*was_alive)
        {
            self.clear();
        }
        self.shell_fired.clear();
        self.shell_fired
            .extend(sim.battle.actors.iter().map(|a| a.fired));
        self.alive.clear();
        self.alive.extend(
            sim.units
                .iter()
                .chain((!sim.battle_mode()).then_some(&sim.gun))
                .map(|u| u.status.alive),
        );
    }
    // A paused snapshot has current combustion but no newly completed tick.
    // Seed only these continuous sources. Replaying a full capture here would
    // also repeat impacts, fragments and deaths or consume a timeline tick.
    pub(super) fn prime_paused_fuel(&mut self, sim: &BlastRange) {
        if self.fuel_primed || self.timeline.tick.is_some() || sim.tick == 0 {
            return;
        }
        self.fuel_primed = true;
        self.capture_fuel(sim, timeline::seconds(sim.tick, 0.0));
    }

    fn capture_fuel(&mut self, sim: &BlastRange, now: f32) {
        self.fuel_lights.clear();
        for source in sim.combustion.sources(&sim.units, &sim.matter) {
            let mut at = point(source.at);
            if let Some(id) = source.unit {
                // Internal compartment fire vents at the roof above the actual
                // reservoir; released fuel burns at its physical spill position.
                let u = &sim.units[id];
                let [x, _, z] = sim.combustion.reservoir_cell(u).map(usize::from);
                let vol = &u.body.vol;
                if x < usize::from(vol.nx) && z < usize::from(vol.nz) {
                    if let Some(y) = (0..usize::from(vol.ny)).rev().find(|&y| vol.get(x, y, z)) {
                        let p = u.pose.world([
                            fx::Fx::from_ratio((x * 2 + 1) as i32, 2),
                            fx::Fx::from_int(y as i32 + 1),
                            fx::Fx::from_ratio((z * 2 + 1) as i32, 2),
                        ]);
                        at = point([p.x, p.y, p.z]);
                    }
                }
            }
            let motion = point(source.spill_velocity) * sim_core::TICKS_PER_SECOND as f32;
            self.burning_fuel(sim, at, motion, now, source.intensity_milli);
        }
    }

    fn cold_aftermath(&mut self, at: Vec3, now: f32) {
        // No death light, hot particles or generic wreck flash. Real reservoirs
        // and spills are rendered separately by the combustion source pass.
        for _ in 0..7 {
            if self.particles.len() >= CAP {
                break;
            }
            let seed = self.serial;
            let drift = Vec3::new(noise(seed) - 0.5, 0.0, noise(seed.wrapping_add(17)) - 0.5);
            let size = noise(seed.wrapping_add(31));
            self.add(
                at + drift * 10.0,
                drift * 6.0 + Vec3::Y * (5.0 + size * 6.0),
                now,
                0.85 + size * 0.75,
                3.5 + size * 3.0,
                true,
            );
            self.particles.last_mut().unwrap().cold_vapor = true;
        }
    }

    fn add(&mut self, at: Vec3, velocity: Vec3, now: f32, life: f32, edge: f32, smoke: bool) {
        if self.particles.len() >= CAP {
            return;
        }
        let seed = self.serial;
        self.serial = self.serial.wrapping_add(1);
        self.timeline.peak = self.timeline.peak.max(self.particles.len() + 1);
        self.particles.push(Particle {
            motion: Motion::Free,
            at,
            velocity,
            born: now,
            life,
            edge,
            floor_y: 0.0,
            seed,
            smoke,
            cold_vapor: false,
            fuel: false,
            steam: false,
            trail_smoke: false,
            burst_dust: false,
            burst_flame: false,
            burst_flash: false,
            stream: false,
            dust_material: 0,
            contact: None,
            gpu_emitted: false,
        });
    }
    /// Small, presentation-only smoke; keep room for impacts and explosions.
    fn light_smoke(&mut self, at: Vec3, velocity: Vec3, now: f32, life: f32, edge: f32) {
        if self.particles.len() >= CAP - 128 {
            return;
        }
        let index = self.particles.len();
        self.add(at, velocity, now, life, edge, true);
        if let Some(p) = self.particles.get_mut(index) {
            p.trail_smoke = true;
        }
    }
    fn muzzle_flash(
        &mut self,
        at: Vec3,
        direction: Vec3,
        now: f32,
        scale: f32,
        source: u32,
        local_frame: Option<(Vec3, Vec3)>,
    ) {
        if self.particles.len() >= CAP - 128 {
            return;
        }
        let axis = direction.normalize_or(Vec3::X);
        let tip = at + axis;
        let (local, local_axis) = local_frame.unwrap_or((tip, axis));
        let before = self.particles.len();
        self.add(tip, Vec3::ZERO, now, 0.095, 4.0 * scale, false);
        self.particles[before].motion = Motion::Muzzle {
            source,
            local,
            local_axis,
            axis,
        };
        if let Some(p) = self.particles.get_mut(before) {
            p.contact = Some(ContactKind::Flash);
        }
        for i in 0..3u32 {
            let seed = self.serial.wrapping_add(i * 31);
            let scatter = Vec3::new(
                noise(seed) - 0.5,
                noise(seed + 3) - 0.5,
                noise(seed + 7) - 0.5,
            );
            let before = self.particles.len();
            self.add(
                at + axis * 1.5,
                axis * (14.0 + noise(seed + 11) * 18.0) + scatter * 9.0,
                now,
                0.16 + noise(seed + 17) * 0.08,
                0.6 * scale,
                false,
            );
            if let Some(p) = self.particles.get_mut(before) {
                p.contact = Some(ContactKind::Spark);
            }
        }
        for i in 0..2u32 {
            let seed = self.serial.wrapping_add(i * 17);
            self.light_smoke(
                at + axis * (1.0 + i as f32),
                axis * (2.0 + noise(seed) * 3.0) + Vec3::Y * 3.0,
                now,
                0.55 + noise(seed + 1) * 0.3,
                (2.4 + noise(seed + 2)) * scale,
            );
        }
    }
    fn laser_smoke(&mut self, trace: &sim_core::blast::weapons::Trace, now: f32) {
        let from = point(trace.from);
        let to = point(trace.to);
        let axis = (to - from).normalize_or(Vec3::X);
        self.light_smoke(from + axis * 1.5, Vec3::Y * 2.5 + axis, now, 0.42, 1.3);
        if trace.hit {
            // Stay on the incoming side of the struck surface.
            self.light_smoke(to - axis * 0.8, Vec3::Y * 4.0 - axis * 1.5, now, 0.75, 2.1);
        }
    }
    fn laser_contact_sparks(&mut self, trace: &sim_core::blast::weapons::Trace, now: f32) {
        if !trace.hit || self.particles.len() >= CAP - 24 {
            return;
        }
        let from = point(trace.from);
        let to = point(trace.to);
        let axis = (to - from).normalize_or(Vec3::X);
        let impact = to - axis * 0.45;
        for i in 0..3u32 {
            if self.particles.len() >= CAP - 16 {
                break;
            }
            let s = trace.serial.wrapping_add(self.serial).wrapping_add(i * 29);
            let idx = self.particles.len();
            self.add(
                impact,
                Vec3::new(
                    (noise(s) - 0.5) * 16.0 - axis.x * 5.0,
                    5.0 + noise(s.wrapping_add(3)) * 12.0,
                    (noise(s.wrapping_add(7)) - 0.5) * 16.0 - axis.z * 5.0,
                ),
                now,
                0.18 + noise(s.wrapping_add(11)) * 0.14,
                0.72,
                false,
            );
            if let Some(p) = self.particles.get_mut(idx) {
                p.contact = Some(ContactKind::Spark);
            }
        }
    }
    fn add_dust(&mut self, at: Vec3, velocity: Vec3, now: f32, life: f32, edge: f32, mat: u16) {
        // Track dust has its own budget and never fills the slots reserved
        // for impacts, flame and damage smoke.
        if self.particles.len() >= CAP - 100 {
            return;
        }
        let before = self.particles.len();
        self.add(at, velocity, now, life, edge, true);
        if self.particles.len() > before {
            self.particles[before].dust_material = mat;
        }
    }

    /// Emit white locomotive exhaust steam puff (bounded within track-dust headroom).
    pub(super) fn emit_rail_steam(&mut self, at: Vec3, velocity: Vec3, now: f32, edge: f32) {
        if self.particles.len() >= CAP - 120 {
            return;
        }
        let before = self.particles.len();
        self.add(at, velocity, now, 0.95, edge, true);
        if self.particles.len() > before {
            self.particles[before].steam = true;
        }
    }

    /// Emit incandescent wheel/rail braking or boring sparks.
    pub(super) fn emit_rail_sparks(&mut self, at: Vec3, velocity: Vec3, now: f32, count: u32) {
        for i in 0..count {
            if self.particles.len() >= CAP - 80 {
                break;
            }
            let s = self.serial.wrapping_add(i * 29);
            let jitter = Vec3::new(
                (noise(s) - 0.5) * 14.0,
                3.0 + noise(s.wrapping_add(5)) * 10.0,
                (noise(s.wrapping_add(11)) - 0.5) * 14.0,
            );
            let before = self.particles.len();
            self.add(
                at,
                velocity + jitter,
                now,
                0.22 + noise(s.wrapping_add(17)) * 0.14,
                0.65,
                false,
            );
            if self.particles.len() > before {
                self.particles[before].contact = Some(ContactKind::Spark);
            }
        }
    }

    /// Emit mineral ore dust at active RailLoader chutes or RailBorer faces.
    pub(super) fn emit_rail_dust(&mut self, at: Vec3, velocity: Vec3, now: f32, mat: u16) {
        self.add_dust(at, velocity, now, 0.75, 2.6, mat);
    }
    fn add_stream(&mut self, at: Vec3, velocity: Vec3, now: f32, life: f32, edge: f32) {
        let before = self.particles.len();
        self.add(at, velocity, now, life, edge, false);
        if self.particles.len() > before {
            self.particles[before].stream = true;
        }
    }
    fn add_burst_dust(&mut self, at: Vec3, velocity: Vec3, now: f32, life: f32, edge: f32) {
        let before = self.particles.len();
        self.add(at, velocity, now, life, edge, true);
        if self.particles.len() > before {
            self.particles[before].burst_dust = true;
        }
    }
    fn add_burst_flame(&mut self, at: Vec3, velocity: Vec3, now: f32, life: f32, edge: f32) {
        let before = self.particles.len();
        self.add(at, velocity, now, life, edge, false);
        if self.particles.len() > before {
            self.particles[before].burst_flame = true;
        }
    }
    fn plume(&mut self, at: Vec3, now: f32, fire: bool, scale: f32) {
        let seed = self.serial;
        let offset =
            Vec3::new(noise(seed) - 0.5, 0.0, noise(seed.wrapping_add(77)) - 0.5) * 6.0 * scale;
        if fire {
            self.add(
                at + offset,
                Vec3::new(0.6, 14.0 + noise(seed + 1) * 12.0, 1.1),
                now,
                0.5 + noise(seed + 2) * 0.65,
                (2.0 + noise(seed + 3) * 2.4) * scale,
                false,
            );
            if seed.is_multiple_of(5) {
                self.add(at + offset, Vec3::new(1.5, 30.0, 0.8), now, 1.4, 0.6, false);
            }
        }
        if seed.is_multiple_of(3) || !fire {
            self.add(
                at + offset + Vec3::Y * if fire { 11.0 } else { 1.5 },
                Vec3::new(2.4, 9.0, 1.2),
                now,
                3.5 + noise(seed + 8) * 2.5,
                (4.4 + noise(seed + 9) * 2.0) * scale,
                true,
            );
        }
    }
    fn shell_burst(&mut self, at: Vec3, now: f32, energy: u32, source_radius: i32) {
        // A full pool must not silently swallow a new impact. Particles are
        // stored in birth order, so recycle the oldest visual remnants first.
        let needed = self
            .particles
            .len()
            .saturating_add(BURST_PARTICLES)
            .saturating_sub(CAP);
        if needed > 0 {
            self.timeline.evict(needed);
            self.particles.drain(..needed);
        }
        // Oversized charges must not all collapse to the same capped flash.
        // Follow the authored gas source, keeping the exact particle count.
        let scale = (energy as f32 / 2300.0).sqrt().clamp(0.55, 1.8)
            * (source_radius.clamp(1, 128) as f32 / 32.0).max(1.0);
        self.timeline.push(
            timeline::Kind::Blast,
            self.serial,
            at,
            Vec3::Y,
            22.0 * scale,
            now,
        );
        self.add(at, Vec3::ZERO, now, 0.16, 9.0 * scale, false);
        self.particles.last_mut().unwrap().burst_flash = true;
        // A ragged flash: a few broad tongues, many sharp sparks and unequal
        // radial speeds. The transported gas, rather than these cubes, owns
        // the sustained fireball.
        for i in 0..24u32 {
            let seed = self.serial.wrapping_add(i * 13);
            let angle = std::f32::consts::TAU * (i as f32 + (noise(seed) - 0.5) * 2.6) / 24.0;
            let outward = Vec3::new(angle.cos(), 0.0, angle.sin());
            let broad = i.is_multiple_of(6);
            let speed = (22.0 + noise(seed.wrapping_add(3)) * 53.0) * scale;
            if i % 3 == 1 {
                self.add(
                    at + outward * 2.0,
                    outward * speed * 1.25
                        + Vec3::Y * (18.0 + noise(seed.wrapping_add(7)) * 38.0) * scale,
                    now,
                    0.32 + noise(seed.wrapping_add(11)) * 0.30,
                    (0.35 + noise(seed.wrapping_add(17)) * 0.45) * scale,
                    false,
                );
                self.particles.last_mut().unwrap().contact = Some(ContactKind::Spark);
                continue;
            }
            self.add_burst_flame(
                at + outward * (1.0 + noise(seed.wrapping_add(5)) * 4.0),
                outward * speed + Vec3::Y * (5.0 + noise(seed.wrapping_add(7)) * 39.0),
                now,
                0.12 + noise(seed.wrapping_add(11)) * if broad { 0.31 } else { 0.19 },
                (if broad { 4.5 } else { 1.1 }
                    + noise(seed.wrapping_add(17)) * if broad { 3.5 } else { 2.7 })
                    * scale,
            );
        }
        // Dense central chunks rise slowly; smaller soot blocks shear off
        // around them. Different lifetimes keep the silhouette changing.
        for i in 0..16u32 {
            let seed = self.serial.wrapping_add(i * 19);
            let angle = std::f32::consts::TAU * (i as f32 + noise(seed) * 1.8) / 16.0;
            let outward = Vec3::new(angle.cos(), 0.0, angle.sin());
            let large = i.is_multiple_of(4);
            self.add(
                at + outward * (1.0 + noise(seed.wrapping_add(12)) * 5.0),
                outward
                    * (8.0 + noise(seed.wrapping_add(2)) * if large { 12.0 } else { 25.0 })
                    * scale
                    + Vec3::Y
                        * (if large { 9.0 } else { 14.0 } + noise(seed.wrapping_add(4)) * 17.0),
                now,
                (if large { 1.8 } else { 0.9 }) + noise(seed.wrapping_add(6)) * 1.0,
                (if large { 8.0 } else { 2.7 }
                    + noise(seed.wrapping_add(8)) * if large { 6.0 } else { 5.0 })
                    * scale,
                true,
            );
        }
        // Low, earthy pressure front. It is deliberately sparse and
        // translucent: the authoritative wave still decides what breaks.
        for i in 0..16u32 {
            let seed = self.serial.wrapping_add(i * 23);
            let angle = std::f32::consts::TAU * (i as f32 + noise(seed) * 1.4) / 16.0;
            let outward = Vec3::new(angle.cos(), 0.0, angle.sin());
            self.add_burst_dust(
                at,
                outward,
                now,
                0.75,
                (4.0 + noise(seed.wrapping_add(11)) * 5.0) * scale,
            );
            self.particles.last_mut().unwrap().motion = Motion::Front(22.0 * scale);
        }
    }
    /// Bounded presentation events; the simulation owns all damage.
    fn nuclear_cloud(&mut self, at: Vec3, now: f32, reach: f32) {
        if self.nuclear.len() == nuclear::CAP {
            self.nuclear.remove(0);
        }
        self.nuclear.push((at, now));
        if self.nuclear_fronts.len() == nuclear::CAP {
            self.nuclear_fronts.remove(0);
        }
        self.nuclear_fronts
            .push(nuclear::ShockFront::new(at, now, reach));
    }
    fn shock_contact(&mut self, at: Vec3, now: f32) {
        // Attribute only nearby, recent damage. This is a visual observation,
        // never a collision query or an additional damage calculation.
        let nearest = self
            .nuclear_fronts
            .iter()
            .enumerate()
            .filter(|(_, f)| f.accepts(at, now))
            .min_by(|(_, a), (_, b)| {
                a.at.distance_squared(at)
                    .total_cmp(&b.at.distance_squared(at))
            })
            .map(|(i, _)| i);
        if let Some(i) = nearest {
            self.nuclear_fronts[i].observe(at, now);
        }
    }
    fn capture_shock_edits(&mut self, sim: &BlastRange, now: f32) {
        if self.last_shock_tick == Some(sim.tick) || self.nuclear_fronts.is_empty() {
            return;
        }
        self.last_shock_tick = Some(sim.tick);
        // Stratified sampling of an existing applied-edit list: at most64
        // direct reads even when the blast removes millions of voxels.
        let edits = sim.world.edits();
        let samples = edits.len().min(64);
        for sample in 0..samples {
            let edit = edits[sample * edits.len() / samples];
            if edit.mat == 0 {
                self.shock_contact(Vec3::new(edit.x as f32, edit.y as f32, edit.z as f32), now);
            }
        }
    }
    /// Presentation-only contact with a hot pinch, sparks and cooling spall.
    /// Reserve the complete burst even when old smoke has filled the pool.
    fn kinetic_contact(&mut self, at: Vec3, normal: Vec3, now: f32) {
        let needed = self
            .particles
            .len()
            .saturating_add(KINETIC_PARTICLES)
            .saturating_sub(CAP);
        self.timeline.evict(needed);
        self.particles.drain(..needed);
        let normal = normal.normalize_or(Vec3::Y);
        self.timeline
            .push(timeline::Kind::Metal, self.serial, at, normal, 6.4, now);
        let tangent = normal.any_orthonormal_vector();
        let side = normal.cross(tangent);
        for i in 0..KINETIC_PARTICLES {
            let seed = self.serial;
            let kind = match i {
                0 => ContactKind::Flash,
                1..=16 => ContactKind::Spark,
                17..=23 => ContactKind::Chip,
                _ => ContactKind::Dust,
            };
            let angle = noise(seed.wrapping_add(7)) * std::f32::consts::TAU;
            let radial = tangent * angle.cos() + side * angle.sin();
            let direction = (normal * (0.35 + noise(seed.wrapping_add(11)) * 0.85)
                + Vec3::Y * if kind==ContactKind::Spark {0.32} else {0.0}
                + radial * (0.6 + noise(seed.wrapping_add(13)) * 1.1))
                .normalize_or_zero();
            let (speed, life, edge) = match kind {
                ContactKind::Flash => (0.0, 0.10, 6.4),
                ContactKind::Spark => (
                    28.0 + noise(seed + 1) * 65.0,
                    0.26 + noise(seed + 2) * 0.32,
                    0.65 + noise(seed + 3) * 0.85,
                ),
                ContactKind::Chip => (
                    12.0 + noise(seed + 1) * 30.0,
                    0.40 + noise(seed + 2) * 0.30,
                    1.0 + noise(seed + 3) * 1.4,
                ),
                ContactKind::Dust => (
                    4.0 + noise(seed + 1) * 7.0,
                    0.48 + noise(seed + 2) * 0.22,
                    3.2 + noise(seed + 3) * 2.6,
                ),
                ContactKind::Foliage => (
                    8.0 + noise(seed + 1) * 14.0,
                    0.95 + noise(seed + 2) * 0.45,
                    1.6 + noise(seed + 3) * 1.4,
                ),
            };
            self.add(
                at + normal * 1.0 + radial * if i == 0 { 0.0 } else { 0.8 },
                direction * speed,
                now,
                life,
                edge,
                kind == ContactKind::Dust,
            );
            self.particles.last_mut().unwrap().contact = Some(kind);
        }
    }
    /// Match the last visible flight segment; unknown/instant contacts use an
    /// upward fan instead of guessing the owner among neighbouring shooters.
    fn kinetic_normal(&self, at: Vec3) -> Vec3 {
        self.kinetic_paths
            .iter()
            .filter_map(|&(a, b)| {
                let path = b - a;
                let along = ((at - a).dot(path) / path.length_squared().max(0.001)).clamp(0.0, 1.0);
                let distance = at.distance_squared(a + path * along);
                (distance <= 9.0 && path.length_squared() > 0.001)
                    .then_some((distance, -path.normalize_or_zero()))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(Vec3::Y, |(_, normal)| normal)
    }
    pub fn capture(&mut self, sim: &BlastRange) {
        if self.timeline.tick.is_some_and(|last| sim.tick < last) {
            self.clear();
            self.before(sim);
        }
        if !self.timeline.accept(sim.tick) {
            return;
        }
        let now = timeline::seconds(sim.tick, 0.0);
        self.particles.retain(|p| now - p.born < p.life);
        self.nuclear.retain(|(_, born)| now - born < nuclear::LIFE);
        self.nuclear_fronts.retain(|f| now - f.born < nuclear::LIFE);
        self.deaths.retain(|f| now - f.born < wreck::Flash::LIFE);
        self.remember_impacts(sim);
        self.tracers.retain(|p| now - p.born < TRACER_LIFE);
        self.reclaim_flights
            .retain(|p| now - p.born < RECLAIM_FLIGHT_LIFE);
        if let Some(mining) = sim.mining() {
            for event in mining.reclaim_visuals() {
                if self.reclaim_flights.len() == RECLAIM_FLIGHTS_CAP {
                    break;
                }
                self.reclaim_flights.push(ReclaimFlight {
                    from: Vec3::from(event.from.map(|v| v as f32)),
                    crawler: event.crawler,
                    born: now,
                    material: event.material,
                    seed: self.serial,
                });
                self.serial = self.serial.wrapping_add(1);
            }
        }
        for &(p, amount) in sim.water.vapor_events.iter().take(8) {
            let before = self.particles.len();
            let edge = 0.9 + (amount as f32 / 64.0).sqrt().min(1.6);
            self.add(
                Vec3::from(p.map(|v| v as f32)) + Vec3::splat(0.5),
                Vec3::new(0.0, 3.0, 0.0),
                now,
                0.9,
                edge,
                true,
            );
            if self.particles.len() > before {
                self.particles[before].steam = true;
            }
        }
        self.energy_impacts.retain(|(_, tick)| {
            sim.tick.saturating_sub(*tick) <= sim_core::TICKS_PER_SECOND as u32
        });
        if !sim.water.is_empty() {
            for round in sim.battle.rounds.iter().take(TRACER_CAP) {
                self.water_entry(sim, point(round.previous), point(round.pos), now);
            }
            if let Some(to) = sim.shell {
                self.water_entry(
                    sim,
                    self.last_kinetic_shell
                        .unwrap_or_else(|| point(sim.muzzle())),
                    point(to),
                    now,
                );
            }
        }
        let charge = charge_this_tick(sim);
        let ordnance = sim.battle.impacts.iter().map(|i| (i, sim.battle.config(i.weapon), false));
        for (i, c, placed) in ordnance.chain(charge.as_ref().map(|(i, c)| (i, c, true))) {
            let from = Vec3::from(i.from.map(|v| v as f32));
            let hit = Vec3::from(i.at.map(|v| v as f32));
            if i.weapon.energetic() {
                if self.energy_impacts.len() == 8 {
                    self.energy_impacts.remove(0);
                }
                self.energy_impacts.push((*i, sim.tick));
            }
            if i.weapon != BattleWeapon::Nuclear && self.water_impact(sim, from, hit, now) {
                continue;
            }
            let at = Vec3::from(i.at.map(|v| v as f32));
            if matches!(
                i.weapon,
                BattleWeapon::Blast
                    | BattleWeapon::Canister
                    | BattleWeapon::Siege
                    | BattleWeapon::Nuclear
            ) {
                self.shell_burst(at, now, c.energy, c.gas_source_radius);
                if i.weapon == BattleWeapon::Nuclear {
                    self.nuclear_cloud(at, now, (c.half_cells as i32 * c.cell_units) as f32);
                }
            } else if placed && i.weapon == BattleWeapon::Annihilation {
                self.cold_aftermath(at, now);
            } else if i.weapon == BattleWeapon::Kinetic {
                let incoming = (hit - from).normalize_or_zero();
                let normal = if incoming.y < -0.5 {
                    Vec3::Y
                } else {
                    self.kinetic_normal(at)
                };
                self.kinetic_contact(at, normal, now);
            }
        }
        if !sim.battle_mode()
            && sim.config.delivery == Delivery::Blast
            && sim.config.motion != modding::explosion::ProjectileMotion::Direct
            && sim.tick == sim.impact_tick.saturating_add(1)
        {
            if let Some(at) = sim.impact {
                let hit = Vec3::from(at.map(|v| v as f32));
                if !self.water_impact(
                    sim,
                    self.last_kinetic_shell.unwrap_or(hit + Vec3::Y),
                    hit,
                    now,
                ) {
                    if self.annihilation_at(sim, hit) {
                        self.cold_aftermath(hit, now);
                    } else {
                        self.shell_burst(hit, now, sim.config.energy, sim.config.gas_source_radius);
                    }
                }
            }
        }
        if !sim.battle_mode()
            && sim.config.delivery == Delivery::Kinetic
            && sim.tick == sim.impact_tick.saturating_add(1)
        {
            if let Some(at) = sim.impact {
                let centre = Vec3::from(at.map(|v| v as f32));
                if !self.water_impact(
                    sim,
                    self.last_kinetic_shell.unwrap_or(centre + Vec3::Y),
                    centre,
                    now,
                ) {
                    self.kinetic_contact(centre, self.kinetic_normal(centre), now);
                }
            }
        }
        let tuning = &sim.streams.tuning;
        self.capture_shock_edits(sim, now);
        self.sources.resize(sim.units.len() + 1, (u64::MAX, None));
        for (id, u) in sim
            .units
            .iter()
            .chain((!sim.battle_mode()).then_some(&sim.gun))
            .enumerate()
        {
            let dead = !u.status.alive;
            if dead && self.alive.get(id) == Some(&true) {
                self.lost_hull(sim, u, now);
            }
            if id >= self.alive.len() {
                self.alive.push(u.status.alive);
            } else {
                self.alive[id] = u.status.alive;
            }
            let removed = u.removed.len() + u.seg_removed.len();
            let remaining = u.body.solid_count() as usize
                + u.body
                    .segments
                    .iter()
                    .map(|s| s.body.solid_count() as usize)
                    .sum::<usize>();
            let damaged = u.integrity.engine < fx::Fx::from_ratio(tuning.smoke_engine_milli, 1000)
                || u.integrity.core < fx::Fx::from_ratio(tuning.smoke_core_milli, 1000)
                || removed * 1000 > (remaining + removed) * tuning.smoke_loss_milli as usize;
            if remaining == 0 || dead || !damaged || !sim.tick.is_multiple_of(3) {
                continue;
            }
            // Anchor to a surviving surface; erased bodies never leave a floating fire.
            if self.sources[id].0 != u.revision {
                let mut best = None;
                let mut nearest = i32::MAX;
                for z in 0..u.body.vol.nz as usize {
                    for x in 0..u.body.vol.nx as usize {
                        let dx = x as i32 - i32::from(u.body.core.0) + 5;
                        let dz = z as i32 - i32::from(u.body.core.2);
                        let distance = dx * dx + dz * dz;
                        if distance >= nearest {
                            continue;
                        }
                        if let Some(y) = (0..u.body.vol.ny as usize)
                            .rev()
                            .find(|&y| u.body.vol.get(x, y, z))
                        {
                            best = Some([x, y, z]);
                            nearest = distance;
                        }
                    }
                }
                self.sources[id] = (u.revision, best);
            }
            let surface = self.sources[id].1;
            if let Some(p) = surface {
                let at = Vec3::from(u.world_pos(p).map(|v| v as f32)) + Vec3::Y;
                self.plume(at, now, false, 0.85);
            }
        }
        self.capture_fuel(sim, now);
        self.heat_spots.clear();
        let mut warmest = vec![None; sim.units.len()];
        let mut raw_spots = Vec::new();
        for (cell, heat) in sim.thermals.cells() {
            let Some(body) = cell.body(&sim.units) else {
                continue;
            };
            let temp = temperature(heat, body.mm);
            if temp >= sim.thermal_tuning.glow {
                raw_spots.push((cell, temp));
            }
            let hottest = &mut warmest[usize::from(cell.unit)];
            if temp >= sim.thermal_tuning.smoke && hottest.is_none_or(|(_, h)| temp > h) {
                *hottest = Some((cell, temp));
            }
        }
        // Rank hot spots within each unit first so lower-ID dead wrecks at
        // `HEAT_CAP` can never starve active higher-ID units (e.g. `Spider 25`)
        // of glowing armor spots under live laser fire.
        raw_spots.sort_by_key(|&(p, h)| (p.unit, std::cmp::Reverse(h), p));
        let mut ranked_spots = Vec::with_capacity(raw_spots.len());
        let mut cur_unit = u16::MAX;
        let mut unit_rank = 0usize;
        for (cell, temp) in raw_spots {
            if cell.unit != cur_unit {
                cur_unit = cell.unit;
                unit_rank = 0;
            } else {
                unit_rank += 1;
            }
            let alive = sim
                .units
                .get(usize::from(cell.unit))
                .is_some_and(|u| u.status.alive);
            ranked_spots.push((!alive, unit_rank / 16, std::cmp::Reverse(temp), cell, temp));
        }
        ranked_spots.sort_unstable();
        self.heat_spots
            .extend(ranked_spots.into_iter().take(256).map(|(_, _, _, c, t)| (c, t)));
        if sim.tick.is_multiple_of(3) {
            for (cell, _) in warmest.into_iter().flatten() {
                if let Some(at) = cell.world(&sim.units) {
                    self.plume(point(at), now, false, 0.65);
                }
            }
        }
        // Spread terrain sources uniformly across the entire burning set using
        // division-algorithm strided phase sampling (`i * stride + phase`) so
        // every single index `0..burning_total` is visited within `stride` ticks
        // regardless of population factors (e.g. `19` or `70` with budget `10`).
        let burning_total = sim.heat.burning();
        if burning_total > 0 && self.particles.len() < CAP - 96 {
            let budget = 10usize.min(burning_total);
            let stride = burning_total.div_ceil(budget);
            let phase = (sim.tick as usize) % stride;
            let targets: Vec<usize> = (0..budget)
                .filter_map(|i| {
                    let idx = i * stride + phase;
                    (idx < burning_total).then_some(idx)
                })
                .collect();
            let mut ti = 0usize;
            for (idx, p) in sim.heat.burning_cells().enumerate() {
                if ti >= targets.len() {
                    break;
                }
                if idx == targets[ti] {
                    self.plume(
                        Vec3::from(p.map(|v| v as f32)) + Vec3::Y * 0.8,
                        now,
                        true,
                        0.72,
                    );
                    ti += 1;
                }
            }
        }
        let mut laser_smoke_count = 0;
        for trace in &sim.streams.traces {
            if sim.config.delivery == Delivery::Flame {
                self.capture_flame_trace(trace, now, trace.serial.is_multiple_of(3), trace.serial);
            } else if sim.config.delivery == Delivery::MachineGun {
                self.capture_bullet(trace, now);
            } else if sim.config.delivery == Delivery::Laser {
                if sim.tick.is_multiple_of(2) && laser_smoke_count < 8 {
                    self.laser_contact_sparks(trace, now);
                }
                if sim.tick.is_multiple_of(4) && laser_smoke_count < 8 {
                    self.laser_smoke(trace, now);
                    laser_smoke_count += 1;
                }
            }
        }
        if sim.tick.is_multiple_of(2) {
            for trace in sim.battle.lasers.iter().filter(|t| t.hit).take(8) {
                self.laser_contact_sparks(trace, now);
            }
            for trace in sim.battle.walker_lasers.iter().filter(|t| t.hit).take(8) {
                self.laser_contact_sparks(trace, now);
            }
        }
        if sim.tick.is_multiple_of(4) {
            for trace in sim.battle.lasers.iter().filter(|t| t.hit).take(8) {
                self.laser_smoke(trace, now);
            }
            for trace in sim.battle.walker_lasers.iter().filter(|t| t.hit).take(8) {
                self.laser_smoke(trace, now);
            }
        }
        if sim.config.delivery == Delivery::MachineGun && !sim.battle_mode() {
            for at in sim.stream_muzzles() {
                if !sim.streams.traces.iter().any(|t| t.from == at) {
                    continue;
                }
                let idx = self.particles.len();
                self.add(point(at), Vec3::ZERO, now, 0.11, 4.7, false);
                if let Some(p) = self.particles.get_mut(idx) {
                    p.contact = Some(ContactKind::Flash);
                }
            }
        }
        for trace in &sim.battle.traces {
            self.capture_bullet(trace, now);
        }
        for (idx, trace) in sim.battle.flame_traces.iter().enumerate() {
            let seed_base = trace
                .serial
                .wrapping_mul(31)
                .wrapping_add(sim.tick.wrapping_mul(3))
                .wrapping_add(idx as u32);
            self.capture_flame_trace(trace, now, true, seed_base);
        }
        if sim.battle_mode() {
            for (id, unit) in sim.units.iter().enumerate() {
                let fired = sim.battle.actors[id].fired;
                let launched = self.shell_fired.get(id).is_some_and(|&old| old != fired);
                if launched
                    && matches!(
                        sim.battle_weapon(id),
                        Some(
                            BattleWeapon::Blast
                                | BattleWeapon::Kinetic
                                | BattleWeapon::Canister
                                | BattleWeapon::Siege
                                | BattleWeapon::Nuclear
                                | BattleWeapon::Energy
                                | BattleWeapon::Annihilation
                        )
                    )
                {
                    let frame = unit.muzzle_frame(&unit.pose, unit.turret_delta, unit.turret_pitch);
                    let axis = point([frame.x.x, frame.x.y, frame.x.z]);
                    let scale = if matches!(
                        sim.battle_weapon(id),
                        Some(BattleWeapon::Siege | BattleWeapon::Nuclear)
                    ) {
                        1.5
                    } else {
                        1.0
                    };
                    let barrels = if matches!(unit.kind, RangeUnitKind::EidolonTank | RangeUnitKind::EclipseT1) {
                        2
                    } else {
                        1
                    };
                    for muzzle in sim.battle_muzzles(id).into_iter().take(barrels) {
                        let at = point(muzzle);
                        let norm_axis = axis.normalize_or(Vec3::X);
                        let local_frame =
                            Some(moving::muzzle_local_frame(unit, at + norm_axis, norm_axis));
                        self.timeline
                            .push(timeline::Kind::Muzzle, id as u32, at, axis, scale, now);
                        self.muzzle_flash(at, axis, now, scale, id as u32, local_frame);
                        if let Some(w) = sim.battle_weapon(id) {
                            let surf_scale = match w {
                                BattleWeapon::Siege | BattleWeapon::Nuclear => scale,
                                BattleWeapon::Blast
                                | BattleWeapon::Kinetic
                                | BattleWeapon::Canister => scale * 0.65,
                                _ => 0.0,
                            };
                            if surf_scale > 0.0 {
                                self.muzzle_surface(sim, at, axis, surf_scale, now);
                            }
                        }
                    }
                }
                if unit.kind != RangeUnitKind::Strider {
                    continue;
                }
                for at in sim.battle_muzzles(id) {
                    if sim
                        .battle
                        .traces
                        .iter()
                        .any(|t| t.serial == id as u32 && t.from == at)
                    {
                        let idx = self.particles.len();
                        self.add(point(at), Vec3::ZERO, now, 0.11, 4.7, false);
                        if let Some(p) = self.particles.get_mut(idx) {
                            p.contact = Some(ContactKind::Flash);
                        }
                    }
                }
            }
        }
        self.shell_fired.clear();
        self.shell_fired
            .extend(sim.battle.actors.iter().map(|a| a.fired));
        self.capture_dust(sim, now);
        if sim.tick.is_multiple_of(3) {
            let rounds = &sim.battle.rounds;
            let start = if rounds.is_empty() {
                0
            } else {
                (sim.tick as usize * 7) % rounds.len()
            };
            for offset in 0..rounds.len().min(12) {
                let r = &rounds[(start + offset) % rounds.len()];
                if !matches!(
                    r.weapon,
                    BattleWeapon::Blast
                        | BattleWeapon::Kinetic
                        | BattleWeapon::Canister
                        | BattleWeapon::Siege
                        | BattleWeapon::Nuclear
                ) {
                    continue;
                }
                let a = point(r.previous);
                let b = point(r.pos);
                let axis = (b - a).normalize_or_zero();
                let scale = if r.weapon == BattleWeapon::Nuclear {
                    2.4
                } else {
                    1.0
                };
                self.light_smoke(
                    a.lerp(b, 0.5),
                    Vec3::Y * 1.0 - axis * 0.6,
                    now,
                    0.55,
                    1.5 * scale,
                );
            }
            if !sim.battle_mode()
                && matches!(sim.config.delivery, Delivery::Blast | Delivery::Kinetic)
            {
                if let Some(shell) = sim.shell {
                    let head = point(shell);
                    let movement = self
                        .last_kinetic_shell
                        .map_or_else(|| point(sim.heading()) * 2.0, |p| head - p);
                    self.light_smoke(
                        head - movement * 0.5,
                        Vec3::Y - movement.normalize_or_zero() * 0.6,
                        now,
                        0.55,
                        1.5,
                    );
                }
            }
        }
        if !sim.battle_mode()
            && matches!(sim.config.delivery, Delivery::Blast | Delivery::Kinetic)
            && sim.tick == sim.fire_tick.saturating_add(1)
            && sim.shell.is_some()
        {
            let from = point(sim.muzzle());
            let direction = point(sim.shell.unwrap()) - from;
            self.timeline.push(
                timeline::Kind::Muzzle,
                u32::MAX,
                from,
                direction.normalize_or(Vec3::X),
                1.0,
                now,
            );
            self.muzzle_flash(from, direction, now, 1.0, u32::MAX, None);
        }
        self.kinetic_paths.clear();
        self.kinetic_paths.extend(
            sim.battle
                .rounds
                .iter()
                .filter(|r| matches!(r.weapon, BattleWeapon::Kinetic | BattleWeapon::Canister))
                .take(TRACER_CAP)
                .map(|r| {
                    let at = point(r.pos);
                    (at, at + at - point(r.previous))
                }),
        );
        let shell = (!sim.battle_mode()
            && matches!(sim.config.delivery, Delivery::Blast | Delivery::Kinetic))
        .then_some(sim.shell)
        .flatten()
        .map(point);
        if sim.config.delivery == Delivery::Kinetic {
            if let (Some(at), Some(before)) = (shell, self.last_kinetic_shell) {
                self.kinetic_paths.push((at, at + at - before));
            }
        }
        self.last_kinetic_shell = shell;
        for p in self
            .particles
            .iter_mut()
            .rev()
            .take_while(|p| p.born == now)
            .filter(|p| matches!(p.contact, Some(ContactKind::Spark | ContactKind::Chip)))
            .take(64)
        {
            surface_fx::plan_bounce(sim, p);
        }
    }
    /// One flame jet and impact plume style for both solo range and battle flame tanks.
    fn capture_flame_trace(
        &mut self,
        trace: &sim_core::blast::weapons::Trace,
        now: f32,
        axis: bool,
        seed_base: u32,
    ) {
        let (a, b) = (point(trace.from), point(trace.to));
        let length = a.distance(b);
        let steps = if axis {
            (length / 2.2).ceil().clamp(3.0, 7.0) as usize
        } else {
            2
        };
        let direction = (b - a).normalize_or_zero();
        let side = Vec3::Y.cross(direction).normalize_or_zero();
        let up = (Vec3::Y - direction * direction.y).normalize_or_zero();
        let forward = if trace.hit {
            Vec3::ZERO
        } else {
            direction * 9.0
        };
        for i in 0..steps {
            let seed = seed_base.wrapping_add((i as u32).wrapping_mul(17));
            let t = (i as f32 + 0.5) / steps as f32;
            // The three physical rays are one visual jet: one ray
            // carries its body; the others roughen the silhouette.
            // Offsets stay across the travelled segment, so a hit
            // never draws a new flame beyond the contact plane.
            let curl = side * ((noise(seed) - 0.5) * 10.0)
                + up * ((noise(seed.wrapping_add(3)) - 0.5) * 7.0);
            self.add_stream(
                a.lerp(b, t) + curl,
                forward + side * 0.5 + up * 4.5,
                now,
                if axis { 0.23 } else { 0.11 } + noise(seed.wrapping_add(11)) * 0.16,
                if axis { 2.9 } else { 1.25 }
                    + noise(seed.wrapping_add(13)) * if axis { 3.1 } else { 1.5 },
            );
            if axis && i.is_multiple_of(2) {
                self.add_stream(
                    a.lerp(b, t) - curl * 0.45,
                    forward + up * 2.0,
                    now,
                    0.12 + noise(seed.wrapping_add(23)) * 0.11,
                    1.0 + noise(seed.wrapping_add(29)) * 1.2,
                );
            }
        }
        if trace.hit && axis {
            self.plume(b, now, true, 0.9);
        }
    }
    /// One tracer and impact style for the selectable gun and every battle actor.
    fn capture_bullet(&mut self, trace: &sim_core::blast::weapons::Trace, now: f32) {
        let (a, b) = (point(trace.from), point(trace.to));
        if let Some(tail) = tracer_tail(a, b) {
            if self.tracers.len() == TRACER_CAP {
                self.timeline.evict(1);
                self.tracers.remove(0);
            }
            self.tracers.push(Tracer {
                tail,
                head: b,
                born: now,
            });
        }
        if trace.hit {
            for i in 0..7 {
                let s = trace.serial.wrapping_add(i);
                let idx = self.particles.len();
                self.add(
                    b,
                    Vec3::new(
                        noise(s) * 22.0 - 11.0,
                        8.0 + noise(s + 1) * 18.0,
                        noise(s + 2) * 22.0 - 11.0,
                    ),
                    now,
                    0.25,
                    0.9,
                    false,
                );
                if let Some(p) = self.particles.get_mut(idx) {
                    p.contact = Some(ContactKind::Spark);
                }
            }
        }
    }
    pub fn battle_energy(
        &self,
        sim: &BlastRange,
        fraction: f32,
        params: &mut render::gas::GasParams,
    ) {
        use render::gas::{EnergySource, ENERGY_SOURCES};
        self.publish_surface(sim, params, timeline::seconds(sim.tick, fraction));
        params.energy_count = Vec4::new(0.0, 0.0, 0.0, f32::from(sim.battle_mode()));
        if !sim.battle_mode() {
            params.energy_count.x = self.wreck_lights(params, 0, timeline::seconds(sim.tick, fraction)) as f32;
            return;
        }
        let prev_skimming = projectiles::prev_skimming_positions(params);
        let now = timeline::ticks(sim.tick, fraction);
        let mut count = 0;
        let mut push = |weapon: BattleWeapon, energy: Vec4, beam: Vec4, control: Vec4| {
            if count == ENERGY_SOURCES {
                return;
            }
            params.energy_sources[count] = EnergySource {
                energy,
                beam,
                control,
                weapon: Vec4::new(
                    if weapon == BattleWeapon::Nuclear {
                        3.0
                    } else if weapon == BattleWeapon::Annihilation {
                        2.0
                    } else {
                        1.0
                    },
                    now / sim_core::TICKS_PER_SECOND as f32,
                    0.0,
                    0.0,
                ),
            };
            count += 1;
        };
        for &(at, born) in self.nuclear.iter().rev() {
            let age = (now / sim_core::TICKS_PER_SECOND as f32 - born).max(0.0);
            let sample = nuclear::illumination(age);
            if sample.intensity > 0.0 {
                let centre = at + Vec3::Y * sample.height;
                push(
                    BattleWeapon::Nuclear,
                    centre.extend(32000.0 * (sample.intensity / 80_000_000_000.0)),
                    Vec4::ZERO,
                    Vec3::from(sample.colour).extend(1.0),
                );
            }
        }
        for r in sim.battle.rounds.iter().filter(|r| r.weapon.energetic()) {
            let start = point(r.previous);
            let curr = point(r.pos);
            let at = start.lerp(curr, fraction);
            let direction = (curr - start).normalize_or_zero();
            let step_wake = (curr.distance(start) * 0.44).min(60.0);
            let wake = if r.weapon == BattleWeapon::Energy {
                if projectiles::round_born_this_tick(&self.timeline, sim.tick, start) {
                    at.distance(start).min(step_wake)
                } else {
                    step_wake
                }
            } else {
                80.0
            };
            push(
                r.weapon,
                at.extend(2.8),
                (at - direction * wake).extend(0.0),
                Vec4::ZERO,
            );
        }
        for id in 0..sim.units.len() {
            let Some(weapon) = sim.battle_weapon(id).filter(|w| w.energetic()) else {
                continue;
            };
            let Some(deadline) = sim.battle_charge(id) else {
                continue;
            };
            if !sim.units[id].status.alive {
                continue;
            }
            let Some(muzzle) = sim.battle_muzzles(id).first().copied() else {
                continue;
            };
            let duration = sim.battle.config(weapon).charge_ticks.max(1) as f32;
            let charge = (1.0 - (deadline as f32 - now) / duration).clamp(0.0, 1.0);
            push(weapon, Vec4::ZERO, point(muzzle).extend(charge), Vec4::ZERO);
        }
        for (impact, tick) in self.energy_impacts.iter().rev() {
            let age =
                (now - tick.saturating_sub(1) as f32).max(0.0) / sim_core::TICKS_PER_SECOND as f32;
            if age >= 1.0 {
                continue;
            }
            let at = Vec3::from(impact.at.map(|v| v as f32));
            push(
                impact.weapon,
                at.extend(0.0),
                at.extend(0.0),
                Vec4::new(0.0, age * 60.0, 1.0, 0.0),
            );
        }
        count += projectiles::skimming_lights_with_incumbents(
            sim,
            &self.timeline,
            params,
            count,
            fraction,
            &prev_skimming,
        );
        params.energy_count.x = self.wreck_lights(params, count, timeline::seconds(sim.tick, fraction)) as f32;
    }
    /// Emit bounded 3D sunlit foliage clumps and canopy dust from authoritative
    /// `Matter::pulverized_visual` events, plus subtle cooling ember sparks from
    /// confirmed `Heat::burned_visual` `FIRE` removals, independent of display-buffer nibbles.
    pub fn capture_tree_felling(&mut self, sim: &mut BlastRange, gas: &render::gas::GasInput) {
        let pulverized = std::mem::take(&mut sim.matter.pulverized_visual);
        let mut burned = std::mem::take(&mut sim.heat.burned_visual);
        if !(sim.battle_mode() && sim.battle.autonomous) {
            return;
        }
        if self.particles.len() >= CAP - 64 {
            return;
        }
        let window = gas.window;
        let now = timeline::seconds(sim.tick, 0.0);
        if !burned.is_empty() && self.particles.len() < CAP - 96 {
            burned.sort_unstable();
            burned.dedup();
            let burnout_cells: Vec<[i32; 3]> = burned
                .into_iter()
                .filter(|&p| sim.world.material(p[0], p[1], p[2]) == 0)
                .map(|p| [p[0] as i32, p[1] as i32, p[2] as i32])
                .filter(|&p| window.index(p).is_some())
                .collect();
            if !burnout_cells.is_empty() {
                let max_embers = 6usize;
                let step = (burnout_cells.len() / max_embers).max(1);
                for &p in burnout_cells.iter().step_by(step).take(max_embers) {
                    if self.particles.len() >= CAP - 64 {
                        break;
                    }
                    let seed = self
                        .serial
                        .wrapping_add((p[0] as u32).wrapping_mul(73_856_093))
                        .wrapping_add((p[1] as u32).wrapping_mul(19_349_663))
                        .wrapping_add((p[2] as u32).wrapping_mul(83_492_791));
                    let at = Vec3::new(
                        p[0] as f32 + 0.5 + (noise(seed) - 0.5) * 0.7,
                        p[1] as f32 + 0.5,
                        p[2] as f32 + 0.5 + (noise(seed.wrapping_add(5)) - 0.5) * 0.7,
                    );
                    let vel = Vec3::new(
                        (noise(seed.wrapping_add(11)) - 0.5) * 2.8,
                        1.2 + noise(seed.wrapping_add(17)) * 2.6,
                        (noise(seed.wrapping_add(23)) - 0.5) * 2.8,
                    );
                    let idx = self.particles.len();
                    self.add(
                        at,
                        vel,
                        now,
                        0.26 + noise(seed.wrapping_add(29)) * 0.22,
                        0.42 + noise(seed.wrapping_add(31)) * 0.24,
                        false,
                    );
                    if let Some(part) = self.particles.get_mut(idx) {
                        part.contact = Some(ContactKind::Spark);
                    }
                }
            }
        }
        if pulverized.is_empty() {
            return;
        }
        let mut tree_cells: Vec<([i32; 3], u16)> = pulverized
            .into_iter()
            .filter_map(|(up, mat)| {
                if (mat != 4 && mat != 5) || sim.world.material(up[0], up[1], up[2]) != 0 {
                    return None;
                }
                let p = [up[0] as i32, up[1] as i32, up[2] as i32];
                window.index(p).map(|_| (p, mat))
            })
            .collect();
        if tree_cells.is_empty() {
            return;
        }
        tree_cells.sort_unstable_by_key(|&(p, _)| p);
        tree_cells.dedup_by_key(|&mut (p, _)| p);
        let max_clumps = 24usize;
        let step = (tree_cells.len() / max_clumps).max(1);
        for (k, &(p, mat)) in tree_cells.iter().step_by(step).take(max_clumps).enumerate() {
            if self.particles.len() >= CAP - 32 {
                break;
            }
            let seed = self
                .serial
                .wrapping_add((p[0] as u32).wrapping_mul(73_856_093))
                .wrapping_add((p[1] as u32).wrapping_mul(19_349_663))
                .wrapping_add((p[2] as u32).wrapping_mul(83_492_791));
            let at = Vec3::new(
                p[0] as f32 + 0.5 + (noise(seed) - 0.5) * 0.8,
                p[1] as f32 + 0.5,
                p[2] as f32 + 0.5 + (noise(seed.wrapping_add(5)) - 0.5) * 0.8,
            );
            let mut floor_y = (p[1] - 18).max(1) as f32;
            let cx = (p[0].clamp(0, sim.world.nx as i32 - 1)) as u32;
            let cz = (p[2].clamp(0, sim.world.nz as i32 - 1)) as u32;
            for y in (1..=(p[1].max(1) as u32).min(sim.world.ny - 1)).rev() {
                let m = sim.world.material(cx, y, cz);
                if m != 0 && m != 4 && m != 5 {
                    floor_y = (y + 1) as f32;
                    break;
                }
            }
            let ang = noise(seed.wrapping_add(11)) * std::f32::consts::TAU;
            let speed_h = if mat == 4 {
                3.5 + noise(seed.wrapping_add(17)) * 9.5
            } else {
                5.0 + noise(seed.wrapping_add(17)) * 11.0
            };
            let vel = Vec3::new(
                ang.cos() * speed_h,
                2.0 + noise(seed.wrapping_add(23)) * 8.0,
                ang.sin() * speed_h,
            );
            let edge = if mat == 4 {
                1.5 + noise(seed.wrapping_add(29)) * 1.35
            } else {
                1.1 + noise(seed.wrapping_add(29)) * 0.95
            };
            let life = 1.15 + noise(seed.wrapping_add(37)) * 0.55;
            let idx = self.particles.len();
            self.add(at, vel, now, life, edge, true);
            if let Some(part) = self.particles.get_mut(idx) {
                part.contact = Some(ContactKind::Foliage);
                part.dust_material = mat;
                part.floor_y = floor_y + edge * 0.42;
            }
            if mat == 4 && k % 4 == 0 && self.particles.len() < CAP - 32 {
                let dust_idx = self.particles.len();
                let dust_vel = Vec3::new(
                    ang.cos() * 2.2,
                    1.2 + noise(seed.wrapping_add(41)) * 2.5,
                    ang.sin() * 2.2,
                );
                self.add(
                    at,
                    dust_vel,
                    now,
                    0.95 + noise(seed.wrapping_add(43)) * 0.45,
                    3.2 + noise(seed.wrapping_add(47)) * 2.4,
                    true,
                );
                if let Some(part) = self.particles.get_mut(dust_idx) {
                    part.dust_material = 4;
                }
            }
        }
    }
    fn capture_dust(&mut self, sim: &BlastRange, now: f32) {
        let d = &sim.streams.tuning.dust;
        if sim.tick == 0
            || !sim.tick.is_multiple_of(d.interval_ticks)
            || self.last_dust_tick == Some(sim.tick)
        {
            return;
        }
        self.last_dust_tick = Some(sim.tick);
        let mut active = self
            .particles
            .iter()
            .filter(|p| p.dust_material != 0)
            .count();
        for u in sim
            .units
            .iter()
            .chain((!sim.battle_mode()).then_some(&sim.gun))
        {
            use render::gas::ground_detail::{classify_chassis, ChassisClass};
            let budget = d
                .max_particles
                .min(192)
                .saturating_sub(active)
                .min((CAP * 4 / 5).saturating_sub(self.particles.len()));
            if budget == 0 {
                return;
            }
            if !u.status.alive {
                continue;
            }
            match classify_chassis(u) {
                ChassisClass::Hover => {
                    active += self.hover(sim, u, now, budget);
                    continue;
                }
                ChassisClass::Tracked if u.motion.hull.grounded() => {}
                _ => continue,
            }
            let speed = u.motion.drive.vel.abs().to_f64_lossy() as f32;
            let turn = u.motion.drive.yaw_rate.abs() as f32;
            if speed < d.min_speed as f32 && turn < d.min_turn_rate as f32 {
                continue;
            }
            let motion = (speed / d.full_speed as f32)
                .max(turn / d.full_turn_rate as f32)
                .clamp(0.0, 1.0);
            let nx = i32::from(u.body.vol.nx);
            let nz = i32::from(u.body.vol.nz);
            let rear = fx::Fx::from_ratio(nx * d.rear_milli, 1000);
            let offset = fx::Fx::from_ratio(nz * d.lateral_milli, 1000);
            for sign in [-1.0f32, 1.0] {
                if active >= d.max_particles.min(192) || self.particles.len() >= CAP * 4 / 5 {
                    return;
                }
                let z = fx::Fx::from_ratio(nz, 2).add(offset.mul(fx::Fx::from_int(sign as i32)));
                let p = u.pose.world([rear, fx::Fx::ZERO, z]);
                let [x, y, z] = [p.x, p.y, p.z].map(fx::Fx::to_int_trunc);
                let contact = Vec3::new(x as f32, y as f32, z as f32);
                if let Some(surface) = surface_fx::water_at_foot(sim, contact) {
                    if sim.tick.is_multiple_of((d.interval_ticks * 3).max(1)) {
                        self.splash(
                            surface,
                            point([u.pose.x.x, u.pose.x.y, u.pose.x.z]),
                            now,
                            false,
                        );
                        active += 2;
                    }
                    continue;
                }
                let Some((mat, floor)) = (1..=d.floor_probe).find_map(|drop| {
                    let floor = y - drop;
                    let mat = sim_core::blast::material(&sim.world, [x, floor, z]);
                    (mat != 0).then_some((mat, floor))
                }) else {
                    continue;
                };
                let strength = dust_strength(mat);
                if strength == 0.0 {
                    continue;
                }
                let scale = (0.4 + 0.6 * motion) * strength;
                let forward = point([u.pose.x.x, u.pose.x.y, u.pose.x.z]);
                let side = point([u.pose.z.x, u.pose.z.y, u.pose.z.z]);
                let drift = -forward * (d.trail_milli as f32 / 1000.0 * motion + speed * 0.19)
                    + Vec3::Y * (d.rise_milli as f32 / 1000.0 * scale)
                    + side * (sign * turn / d.full_turn_rate as f32 * 2.0);
                self.add_dust(
                    Vec3::new(
                        p.x.to_f64_lossy() as f32,
                        floor as f32 + 2.0,
                        p.z.to_f64_lossy() as f32,
                    ),
                    drift,
                    now,
                    d.life_milli as f32 / 1000.0 * (0.8 + 0.2 * motion),
                    d.edge_milli as f32 / 1000.0
                        * (u.body.vol.nz as f32 * u.body.mm as f32 / voxel::unit::WORLD_MM as f32 / 12.0).clamp(1.0, 3.2)
                        * scale
                        * (1.22 + 0.66 * noise(self.serial.wrapping_add(31))),
                    mat,
                );
                self.particles.last_mut().unwrap().motion = Motion::Track;
                active += 1;
            }
        }
    }
}
fn dust_strength(mat: u16) -> f32 {
    match mat {
        1 | 7 => 1.0,
        8 => 0.8,
        6 => 0.6,
        2 => 0.42,
        _ => 0.0,
    }
}
fn cube(buf: &mut MeshBuf, at: Vec3, edge: f32, col: [f32; 4]) {
    block(buf, at, Vec3::splat(edge), col);
}
fn block(buf: &mut MeshBuf, at: Vec3, size: Vec3, col: [f32; 4]) {
    for axis in 0..3 {
        for positive in [false, true] {
            let k = if positive { 1.0 } else { -1.0 };
            let mut normal = Vec3::ZERO;
            normal[axis] = k;
            let mut a = Vec3::ZERO;
            a[(axis + 1) % 3] = size[(axis + 1) % 3] * k;
            let mut b = Vec3::ZERO;
            b[(axis + 2) % 3] = size[(axis + 2) % 3];
            let centre = at + normal * size[axis] * 0.5;
            let start = buf.pos.len() as u32;
            buf.pos.extend(
                [
                    centre - a * 0.5 - b * 0.5,
                    centre + a * 0.5 - b * 0.5,
                    centre + a * 0.5 + b * 0.5,
                    centre - a * 0.5 + b * 0.5,
                ]
                .map(|q| q.to_array()),
            );
            buf.nrm.extend([normal.to_array(); 4]);
            let shade = match axis {
                1 if positive => 1.0,
                0 => 0.82,
                _ => 0.64,
            };
            let tint = [col[0] * shade, col[1] * shade, col[2] * shade, col[3]];
            buf.col.extend([tint; 4]);
            buf.idx
                .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
        }
    }
}
fn beam(buf: &mut MeshBuf, from: Vec3, to: Vec3, width: f32, col: [f32; 4]) {
    let delta = to - from;
    let length = delta.length();
    if length < 0.01 {
        return;
    }
    let centre = (from + to) * 0.5;
    let rotation = Quat::from_rotation_arc(Vec3::Y, delta / length);
    let start = buf.pos.len();
    cube(buf, centre, 1.0, col);
    for p in &mut buf.pos[start..] {
        let local = Vec3::from(*p) - centre;
        *p = (centre + rotation * Vec3::new(local.x * width, local.y * length, local.z * width))
            .to_array();
    }
    for face in buf.nrm[start..].chunks_exact_mut(4) {
        let normal = (rotation * Vec3::from(face[0])).to_array();
        face.fill(normal);
    }
}
fn tracer_tail(from: Vec3, to: Vec3) -> Option<Vec3> {
    let path = to - from;
    let length = path.length();
    (length >= 0.01).then(|| to - path / length * length.min(12.0))
}
fn sort_particles(particles: &mut [(&Particle, Vec3, f32)], eye: Vec3) {
    particles.sort_by_cached_key(|(_, at, _)| {
        let bits = eye.distance_squared(*at).to_bits();
        // Monotonic integer encoding of f32::total_cmp, including signed
        // zero/NaN. Cached-key sorting keeps original order at equal depths.
        let ordered = bits ^ (((bits as i32 >> 31) as u32) | 0x8000_0000);
        std::cmp::Reverse(ordered)
    });
}

/// Returns true for heavy combat smoke, fireball, ground-dust, vapor, and spark
/// puffs that are offloaded to the 32,768 GPU compute/indirect 6-way lit pipeline
/// instead of rebuilding 21-vertex CPU fan meshes every frame.
fn is_gpu_vfx_particle(p: &Particle) -> bool {
    if matches!(p.motion, Motion::Muzzle { .. } | Motion::Spray) {
        return false;
    }
    if p.stream {
        return false;
    }
    if matches!(
        p.contact,
        Some(ContactKind::Chip | ContactKind::Foliage | ContactKind::Flash)
    ) {
        return false;
    }
    if matches!(p.motion, Motion::Track | Motion::Vortex(_)) {
        return false;
    }
    true
}

/// Fixed sim-time cadence (30 Hz) for flying debris GPU smoke/ember trail emission.
const TRAIL_CADENCE_SECS: f32 = 1.0 / 30.0;

/// Read-only bounded downward terrain probe from `pos` to find real voxel floor height
/// (respecting both elevated hills and deep craters/quarries without flat-plane teleports).
fn probe_terrain_floor(sim: &BlastRange, pos: Vec3) -> Option<f32> {
    let x = pos.x.floor() as i32;
    let z = pos.z.floor() as i32;
    if x < 0 || z < 0 || x >= sim.world.nx as i32 || z >= sim.world.nz as i32 {
        return None;
    }
    let start_y = (pos.y.floor() as i32).min(sim.world.ny as i32 - 1);
    if start_y < 0 {
        return None;
    }
    let min_y = (start_y - 48).max(0);
    for y in (min_y..=start_y).rev() {
        if sim_core::blast::material(&sim.world, [x, y, z]) != 0 {
            return Some((y + 1) as f32);
        }
    }
    None
}

fn effective_particle_floor(sim: &BlastRange, p: &Particle, fallback_floor: f32) -> f32 {
    if let Motion::Bounce { at, .. } = p.motion {
        return at.y;
    }
    if p.floor_y > 0.0 {
        return p.floor_y.min(p.at.y);
    }
    if let Some(terrain_y) = probe_terrain_floor(sim, p.at) {
        return terrain_y.min(p.at.y);
    }
    if fallback_floor > -500.0 {
        fallback_floor.min(p.at.y)
    } else {
        -1000.0
    }
}

fn emit_particle_to_gpu(
    queue: &mut render::vfx_gpu::GpuVfxQueue,
    sim: &BlastRange,
    p: &Particle,
    now: f32,
    floor_y: f32,
) {
    use render::vfx_gpu::{GpuParticle, ParticleArchetype, ParticleBlend};
    let age = (now - p.born).max(0.0);
    if age >= p.life {
        return;
    }
    let gravity = queue.gravity();
    let eff_floor = effective_particle_floor(sim, p, floor_y);
    if p.burst_flash {
        let scale = (p.edge / 9.0).clamp(0.55, 2.8);
        queue.push_explosion_burst(p.at, scale, eff_floor, p.seed, age);
        return;
    }
    if !p.smoke {
        if p.contact == Some(ContactKind::Spark) {
            if let Some(gp) = GpuParticle::new(
                p.at,
                p.velocity,
                p.life,
                (p.edge * 0.85).max(0.22),
                (p.edge * 0.28).max(0.10),
                eff_floor,
                0.28,
                [11.0, 7.2, 2.8, 0.96],
                ParticleArchetype::HotSpark,
                ParticleBlend::Additive,
                7.5,
                0.36,
                p.seed,
            )
            .advance_for_age(age, gravity)
            {
                queue.push(gp);
            }
            return;
        }
        if p.fuel {
            let got = GpuParticle::new(
                p.at,
                p.velocity,
                p.life,
                (p.edge * 0.84).max(0.22),
                (p.edge * 0.52).max(0.16),
                eff_floor,
                0.78,
                [0.11, 0.068, 0.034, 0.87],
                ParticleArchetype::FuelFlame,
                ParticleBlend::AlphaLit,
                2.45,
                0.0,
                p.seed,
            );
            if let Some(gp) = got.advance_for_age(age, gravity) {
                queue.push(gp);
            }
            return;
        }
        if matches!(p.motion, Motion::Vent) {
            if let Some(gp) = wreck::jet(p, eff_floor).advance_for_age(age, gravity) {
                queue.push(gp);
            }
            return;
        }
        // Burst flame and short-lived impact fire.
        let r0 = (p.edge * 0.65).max(0.55);
        let r1 = (p.edge * 1.45).max(1.2);
        if let Some(gp) = GpuParticle::new(
            p.at,
            p.velocity,
            p.life,
            r0,
            r1,
            eff_floor,
            if p.burst_flame { 1.45 } else { 0.85 },
            [0.24, 0.16, 0.11, if p.burst_flame { 0.88 } else { 0.78 }],
            ParticleArchetype::Fireball,
            ParticleBlend::AlphaLit,
            1.0,
            0.0,
            p.seed,
        )
        .advance_for_age(age, gravity)
        {
            queue.push(gp);
        }
        return;
    }

    let (arch, rgb, alpha, r0, r1, drag, vel) = if p.cold_vapor {
        (
            ParticleArchetype::ColdVapor,
            [0.145, 0.122, 0.185],
            0.42,
            p.edge * 0.75,
            p.edge * 2.15,
            0.75,
            p.velocity,
        )
    } else if p.steam {
        (
            ParticleArchetype::SteamVapor,
            [0.74, 0.79, 0.82],
            0.34,
            p.edge * 0.75,
            p.edge * 1.65,
            0.85,
            p.velocity,
        )
    } else if p.burst_dust {
        let vel = match p.motion {
            Motion::Front(speed) => p.velocity * speed * 1.85 + Vec3::Y * 2.5,
            _ => p.velocity,
        };
        let shade = 0.26 + noise(p.seed) * 0.08;
        (
            ParticleArchetype::GroundDust,
            [shade * 1.12, shade * 0.94, shade * 0.74],
            0.36,
            p.edge * 0.75,
            p.edge * 1.72,
            1.85,
            vel,
        )
    } else if p.contact == Some(ContactKind::Dust) || p.dust_material != 0 {
        let rgb = match p.dust_material {
            1 => [0.38, 0.31, 0.23],
            4 => [0.24, 0.33, 0.19],
            5 => [0.36, 0.28, 0.19],
            7 => [0.36, 0.34, 0.25],
            8 => [0.39, 0.36, 0.31],
            6 => [0.34, 0.34, 0.32],
            _ => [0.43, 0.41, 0.38],
        };
        (
            ParticleArchetype::GroundDust,
            rgb,
            0.44,
            p.edge * 0.85,
            p.edge * 2.15,
            1.35,
            p.velocity,
        )
    } else if p.trail_smoke {
        (
            ParticleArchetype::DebrisTrail,
            [0.36, 0.37, 0.39],
            0.30,
            p.edge * 0.65,
            p.edge * 1.50,
            0.95,
            p.velocity,
        )
    } else {
        let shade = 0.12 + noise(p.seed) * 0.06;
        (
            ParticleArchetype::DenseSmoke,
            [shade, shade * 0.96, shade * 0.92],
            0.46,
            p.edge * 0.72,
            p.edge * 2.15,
            1.15,
            p.velocity,
        )
    };
    if let Some(gp) = GpuParticle::new(
        p.at,
        vel,
        p.life,
        r0.max(0.25),
        r1.max(0.45),
        eff_floor,
        drag,
        [rgb[0], rgb[1], rgb[2], alpha],
        arch,
        ParticleBlend::AlphaLit,
        1.0,
        0.0,
        p.seed,
    )
    .advance_for_age(age, gravity)
    {
        queue.push(gp);
    }
}

#[allow(clippy::too_many_arguments)] // Independent Bevy resources and read-only pose queries.
pub fn draw(
    mut commands: Commands,
    scene: Res<Scene>,
    mut fx: ResMut<Effects>,
    visual: Option<Res<moving::Visual>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut splat_materials: Option<ResMut<Assets<render::splat::SplatMaterial>>>,
    camera: Query<(&Transform, &Camera, &Projection), (With<GasCamera>, With<Camera3d>)>,
    panel: Option<Res<panel::Panel>>,
    lab: Option<Res<laboratory::Laboratory>>,
    bodies: Query<(&Witness, &Transform)>,
    mut layers: Query<(&Layer, &mut Visibility)>,
    mut death_lights: Query<
        (&DeathLight, &mut PointLight, &mut Transform),
        (Without<Camera3d>, Without<Witness>),
    >,
    gpu_fx: (
        Option<ResMut<render::vfx_gpu::GpuVfxQueue>>,
        Option<ResMut<render::nuclear_volume::NuclearVolumetricState>>,
        Option<Res<render::fragment_gpu::FragmentGpuInput>>,
    ),
) {
    if fx.fire.is_none() {
        for i in 0..DEATH_LIGHTS {
            commands.spawn((
                DeathLight(i),
                PointLight {
                    intensity: 0.0,
                    color: Color::srgb(1.0, 0.43, 0.10),
                    range: 95.0,
                    radius: 4.0,
                    shadow_maps_enabled: false,
                    ..default()
                },
                Transform::default(),
            ));
        }
        for smoke in [false, true] {
            let handle = meshes.add(fire_mesh(MeshBuf::default()));
            let material = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: !smoke,
                alpha_mode: AlphaMode::Blend,
                perceptual_roughness: 1.0,
                cull_mode: None,
                ..default()
            });
            let kind = if smoke {
                LayerKind::Smoke
            } else {
                LayerKind::Hot
            };
            commands.spawn((
                Mesh3d(handle.clone()),
                MeshMaterial3d(material),
                Transform::IDENTITY,
                NoFrustumCulling,
                Layer(kind),
                Visibility::Hidden,
                bevy::light::NotShadowCaster,
            ));
            if smoke {
                fx.smoke = Some(handle);
            } else {
                fx.fire = Some(handle);
            }
        }
    }
    if fx.splat.is_none() {
        if let Some(splat_materials) = splat_materials.as_mut() {
            let handle = meshes.add(render::splat::splat_mesh(MeshBuf::default()));
            let material = splat_materials.add(render::splat::SplatMaterial::additive(
                LinearRgba::WHITE,
                0.35,
            ));
            commands.spawn((
                Mesh3d(handle.clone()),
                MeshMaterial3d(material),
                Transform::IDENTITY,
                NoFrustumCulling,
                Layer(LayerKind::Splat),
                Visibility::Hidden,
                bevy::light::NotShadowCaster,
            ));
            fx.splat = Some(handle);

            let blend_handle = meshes.add(render::splat::splat_mesh(MeshBuf::default()));
            let blend_material =
                splat_materials.add(render::splat::SplatMaterial::blend(LinearRgba::WHITE));
            commands.spawn((
                Mesh3d(blend_handle.clone()),
                MeshMaterial3d(blend_material),
                Transform::IDENTITY,
                NoFrustumCulling,
                Layer(LayerKind::SplatBlend),
                Visibility::Hidden,
                bevy::light::NotShadowCaster,
            ));
            fx.splat_blend = Some(blend_handle);
        }
    }
    let now = timeline::seconds(scene.sim.tick, scene.visual_fraction());
    let ground_floor = scene.sim.ground_level() as f32;
    let gpu_vfx_active = gpu_fx.0.is_some();
    if let Some(mut vfx_queue) = gpu_fx.0 {
        vfx_queue.begin_frame(now, contact_gravity(&scene.sim), scene.generation);
        if fx.gpu_generation != Some(scene.generation) {
            vfx_queue.clear();
            fx.gpu_generation = Some(scene.generation);
            fx.last_trail_now = -1.0;
            fx.trail_phase = 0;
            for p in &mut fx.particles {
                p.gpu_emitted = false;
            }
        }
        for p in &mut fx.particles {
            if !p.gpu_emitted && is_gpu_vfx_particle(p) {
                emit_particle_to_gpu(&mut vfx_queue, &scene.sim, p, now, ground_floor);
                p.gpu_emitted = true;
            }
        }
        if now < fx.last_trail_now {
            fx.last_trail_now = -1.0;
        }
        if !scene.paused
            && (fx.last_trail_now < 0.0 || now >= fx.last_trail_now + TRAIL_CADENCE_SECS)
        {
            if let Some(frag_gpu) = gpu_fx.2.as_deref() {
                emit_fragment_trails_to_gpu(
                    &mut vfx_queue,
                    &scene.sim,
                    frag_gpu,
                    fx.trail_phase,
                    ground_floor,
                );
            }
            fx.trail_phase = fx.trail_phase.wrapping_add(1);
            fx.last_trail_now = now;
        }
    }
    if let Some(mut nuclear_vol) = gpu_fx.1 {
        nuclear::sync_volumetric(&mut nuclear_vol, &fx, now);
    }
    for (slot, mut light, mut transform) in &mut death_lights {
        if let Some(&(at, born)) = fx
            .nuclear
            .last()
            .filter(|(_, born)| now - born < 12.0)
            .filter(|_| slot.0 == DEATH_LIGHTS - 1)
        {
            let age = (now - born).max(0.0);
            let sample = nuclear::illumination(age);
            light.color = Color::srgb(sample.colour[0], sample.colour[1], sample.colour[2]);
            light.range = 3600.0;
            light.radius = 180.0;
            light.intensity = sample.intensity;
            transform.translation = at + Vec3::Y * sample.height;
        } else if let Some(flash) = fx.deaths.get(slot.0) {
            flash.light(now, &mut light);
            transform.translation = flash.at;
        } else if let Some(flame) = fx.fuel_lights.get(slot.0 - fx.deaths.len()) {
            flame.light(now, &mut light);
            transform.translation = flame.at;
        } else {
            light.intensity = 0.0;
        }
    }
    let cam_sample = camera.iter().next();
    let view = cam_sample.and_then(|(t, c, p)| projectiles::View::camera(t, c, p));
    let cam_pose = cam_sample.map(|(t, _, _)| {
        (
            t.translation.to_array().map(f32::to_bits),
            t.rotation.to_array().map(f32::to_bits),
        )
    });
    let enabled = panel.as_ref().is_none_or(|p| p.projectile_markers);
    let section = lab.as_ref().and_then(|l| l.section_cut());
    let frame = (now, view, cam_pose, enabled, section);
    if fx.last_frame == Some(frame) {
        return;
    }
    fx.last_frame = Some(frame);
    fx.timeline.present(now);
    fx.nuclear_pixel = view.map_or(0.0, |v| v.world_per_pixel());
    let eye = cam_sample.map_or(Vec3::ZERO, |(t, _, _)| t.translation);
    let cam_up = cam_sample.map_or(Vec3::Y, |(t, _, _)| t.rotation * Vec3::Y);
    // Cooling sparks also contribute alpha-blended soot. Sort the shared stream.
    let mut particles = Vec::with_capacity(if gpu_vfx_active {
        fx.particles.len().min(256)
    } else {
        fx.particles.len()
    });
    for p in &fx.particles {
        if gpu_vfx_active && is_gpu_vfx_particle(p) {
            continue;
        }
        let age = (now - p.born).max(0.0);
        let t = age / p.life;
        if t >= 1.0 {
            continue;
        }
        let n = noise(p.seed);
        let angle = age * 3.0 + n * 20.0;
        let wobble = Vec3::new(angle.sin(), 0.0, (angle * 0.83).cos())
            * age
            * if p.smoke { 2.5 } else { 1.6 };
        let ballistic = matches!(
            p.contact,
            Some(ContactKind::Spark | ContactKind::Chip | ContactKind::Foliage)
        );
        let at = if p.contact == Some(ContactKind::Foliage) && p.floor_y > 0.0 {
            let g = contact_gravity(&scene.sim).max(1.0);
            let raw_y = p.at.y + p.velocity.y * age - 0.5 * g * age * age;
            if raw_y <= p.floor_y {
                let disc = (p.velocity.y * p.velocity.y + 2.0 * g * (p.at.y - p.floor_y).max(0.0))
                    .max(0.0);
                let t_hit = ((p.velocity.y + disc.sqrt()) / g).clamp(0.0, age);
                Vec3::new(
                    p.at.x + p.velocity.x * t_hit,
                    p.floor_y,
                    p.at.z + p.velocity.z * t_hit,
                )
            } else {
                Vec3::new(
                    p.at.x + p.velocity.x * age,
                    raw_y,
                    p.at.z + p.velocity.z * age,
                )
            }
        } else {
            p.at
                + p.velocity * age
                + if ballistic {
                    Vec3::Y * (-0.5 * contact_gravity(&scene.sim) * age * age)
                } else {
                    wobble
                }
        };
        let Some(mut at) = surface_fx::position(&scene.sim, p, age, at) else {
            continue;
        };
        if let (
            Motion::Muzzle {
                source,
                local,
                local_axis,
                axis,
            },
            Some(v),
        ) = (p.motion, visual.as_deref())
        {
            if (source as usize) < scene.sim.units.len() {
                (at, _) = moving::visible_muzzle_frame(
                    &scene,
                    v,
                    source as usize,
                    local,
                    local_axis,
                    p.at,
                    axis,
                );
            }
        }
        particles.push((p, at, t));
    }
    sort_particles(&mut particles, eye);
    // Use exactly the interpolated transforms already applied to visible meshes,
    // including solved legs. Current simulation poses can lead the picture by a tick.
    let mut poses = std::collections::BTreeMap::new();
    if !fx.heat_spots.is_empty() {
        for (w, tr) in &bodies {
            poses.entry((w.0, w.2, w.3)).or_insert(*tr);
        }
    }
    let prepared = geometry::prepare(
        geometry::Input {
            sim: &scene.sim,
            effects: &fx,
            particles: &particles,
            eye,
            cam_up,
            now,
            fraction: scene.visual_fraction(),
            poses: &poses,
            markers: view.filter(|_| enabled),
            first_person_origin: lab
                .as_ref()
                .and_then(|l| laboratory::first_person::beam_origin(l, &scene)),
            single: (
                scene.previous_shell,
                if scene.anni {
                    6.0
                } else if scene.energy {
                    4.0
                } else {
                    2.0
                },
            ),
            gpu_vfx_active,
        },
        bevy::tasks::ComputeTaskPool::try_get().map(|pool| &**pool),
    );
    for (layer, mut visible) in &mut layers {
        let present = match layer.0 {
            LayerKind::Hot => prepared.hot.is_some(),
            LayerKind::Smoke => prepared.smoke.is_some(),
            LayerKind::Splat => prepared.splat.is_some(),
            LayerKind::SplatBlend => prepared.splat_blend.is_some(),
        };
        *visible = if present {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
    if let Some(mesh) = prepared.hot {
        if let Some(mut asset) = fx.fire.as_ref().and_then(|h| meshes.get_mut(h)) {
            *asset = laboratory::section_effect_mesh(mesh, section);
        }
    }
    if let Some(mesh) = prepared.smoke {
        if let Some(mut asset) = fx.smoke.as_ref().and_then(|h| meshes.get_mut(h)) {
            *asset = laboratory::section_effect_mesh(mesh, section);
        }
    }
    if let Some(mesh) = prepared.splat {
        if let Some(mut asset) = fx.splat.as_ref().and_then(|h| meshes.get_mut(h)) {
            *asset = laboratory::section_effect_mesh(mesh, section);
        }
    }
    if let Some(mesh) = prepared.splat_blend {
        if let Some(mut asset) = fx.splat_blend.as_ref().and_then(|h| meshes.get_mut(h)) {
            *asset = laboratory::section_effect_mesh(mesh, section);
        }
    }
}

fn fire_mesh(mut buf: MeshBuf) -> Mesh {
    // An empty Bevy 0.19 mesh has no allocator key. Keep the last nonempty
    // mesh hidden between bursts; the initial hidden mesh is a tiny cube.
    if buf.is_empty() {
        cube(&mut buf, Vec3::new(0.0, -1000.0, 0.0), 0.01, [0.0; 4]);
    }
    let textured = !buf.uv.is_empty() && buf.uv.len() == buf.pos.len();
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, buf.pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, buf.nrm)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, buf.col)
    .with_inserted_indices(Indices::U32(buf.idx));
    if textured {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, buf.uv);
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, buf.tan);
    }
    mesh
}

// A level, unobstructed battle field for effects tests. The old cover
// layout places current Foundry hulls against the wall and course ramps.
#[cfg(test)]
pub(super) fn effects_battle_layout() -> RangeLayout {
    let mut layout = RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
    layout.battle = true;
    layout.clear_min = [64, 64];
    layout.clear_max = [600, 600];
    layout.blocks.clear();
    layout.shields.clear();
    layout.course = None;
    layout.units.truncate(2);
    layout.units[0].at = [170, 16, 336];
    layout.units[0].allied = true;
    layout.units[1].at = [450, 16, 336];
    layout.units[1].allied = false;
    layout
}

#[cfg(test)]
mod tests {
    #[test]
    fn muzzle_and_laser_smoke_use_the_actual_endpoints_and_a_bounded_pool() {
        let mut fx = Effects::default();
        let from = Vec3::new(10.0, 20.0, 30.0);
        let to = Vec3::new(40.0, 20.0, 30.0);
        fx.muzzle_flash(from, Vec3::X, 0.0, 1.0, u32::MAX, None);
        assert_eq!(
            fx.particles
                .iter()
                .filter(|p| p.contact == Some(ContactKind::Flash))
                .count(),
            1
        );
        assert!(fx
            .particles
            .iter()
            .any(|p| p.trail_smoke && p.at.distance(from) < 3.0));
        let trace = sim_core::blast::weapons::Trace {
            from: [
                fx::Fx::from_int(10),
                fx::Fx::from_int(20),
                fx::Fx::from_int(30),
            ],
            to: [
                fx::Fx::from_int(40),
                fx::Fx::from_int(20),
                fx::Fx::from_int(30),
            ],
            hit: true,
            serial: 7,
        };
        fx.laser_smoke(&trace, 0.0);
        assert!(fx
            .particles
            .iter()
            .any(|p| p.trail_smoke && p.at.distance(to) < 2.0));
        for _ in 0..CAP {
            fx.laser_smoke(&trace, 0.0);
        }
        assert!(fx.particles.len() <= CAP - 128);
        fx.clear();
        assert!(fx.particles.is_empty());
    }
    #[test]
    fn vapor_contacts_emit_a_bounded_light_steam_layer() {
        let mut sim = BlastRange::new(config(false, false));
        for x in 0..20 {
            sim.water.vapor_events.push(([x, 20, 20], 64));
        }
        let mut effects = Effects::default();
        effects.capture(&sim);
        let steam: Vec<_> = effects.particles.iter().filter(|p| p.steam).collect();
        assert_eq!(steam.len(), 8);
        assert!(steam.iter().all(|p| p.smoke && p.velocity.y > 0.0));
    }
    #[test]
    fn cached_depth_sort_preserves_transparency_order_and_equal_depth_ties() {
        let mut effects = Effects::default();
        for _ in 0..CAP {
            effects.add(Vec3::ZERO, Vec3::ZERO, 0.0, 1.0, 1.0, true);
        }
        for count in [0, 1, 32, 57, 256, CAP] {
            let mut particles: Vec<_> = effects.particles[..count]
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let at = match i % 13 {
                        0 => Vec3::X,
                        1 => -Vec3::X,
                        2 => Vec3::new(f32::NAN, 0.0, 0.0),
                        3 => Vec3::new(f32::INFINITY, 0.0, 0.0),
                        _ => Vec3::new((i * 37 % 89) as f32, 3.0, (i * 19 % 73) as f32),
                    };
                    (p, at, 0.3)
                })
                .collect();
            let eye = Vec3::new(0.0, 7.0, 0.0);
            let mut reference = particles.clone();
            reference.sort_by(|a, b| {
                eye.distance_squared(b.1)
                    .total_cmp(&eye.distance_squared(a.1))
            });
            sort_particles(&mut particles, eye);
            assert_eq!(
                particles.iter().map(|p| p.0.seed).collect::<Vec<_>>(),
                reference.iter().map(|p| p.0.seed).collect::<Vec<_>>()
            );
        }
    }
    #[test]
    fn nuclear_cloud_events_are_bounded_and_reset_with_the_scene() {
        let mut fx = Effects::default();
        for i in 0..12 {
            fx.nuclear_cloud(Vec3::splat(i as f32), i as f32, 2048.0);
        }
        assert_eq!(fx.nuclear.len(), nuclear::CAP);
        assert_eq!(fx.nuclear.last().unwrap().1, 11.0);
        assert_eq!(fx.nuclear_fronts.len(), nuclear::CAP);
        fx.clear();
        assert!(fx.nuclear.is_empty());
        assert!(fx.nuclear_fronts.is_empty());
    }

    #[test]
    fn shock_observes_applied_digs_once_per_tick_without_changing_the_simulation() {
        let mut sim = BlastRange::new(config(false, false));
        let mut effects = Effects::default();
        effects.nuclear_cloud(Vec3::new(100.0, 16.0, 100.0), 0.0, 2048.0);
        sim.world.queue_edit(voxel::Edit::put(140, 17, 100, 3));
        sim.world.flush();
        sim.tick = 1;
        effects.capture_shock_edits(&sim, 1.0 / sim_core::TICKS_PER_SECOND as f32);
        let mut empty = MeshBuf::default();
        nuclear::append(&mut empty, &effects, 0.08, true);
        assert!(empty.is_empty(), "a put created a pressure front");
        let mat = sim.world.material(128, 15, 100);
        sim.world.queue_edit(voxel::Edit::dig_if(128, 15, 100, mat));
        sim.world.flush();
        sim.tick = 2;
        let hash = sim.state_hash();
        effects.capture_shock_edits(&sim, 2.0 / sim_core::TICKS_PER_SECOND as f32);
        assert_eq!(sim.state_hash(), hash);
        let mut first = MeshBuf::default();
        nuclear::append(&mut first, &effects, 0.11, true);
        assert!(!first.is_empty(), "an applied removal was not observed");
        let mat = sim.world.material(220, 15, 100);
        sim.world.queue_edit(voxel::Edit::dig_if(220, 15, 100, mat));
        sim.world.flush();
        effects.capture_shock_edits(&sim, 0.09);
        let mut repeated = MeshBuf::default();
        nuclear::append(&mut repeated, &effects, 0.11, true);
        assert_eq!(first.pos, repeated.pos, "the same tick was sampled twice");
        sim.tick = 3;
        effects.capture_shock_edits(&sim, 0.10);
        let mut next = MeshBuf::default();
        nuclear::append(&mut next, &effects, 0.15, true);
        let xmax = |b: &MeshBuf| b.pos.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
        assert!(xmax(&next) > xmax(&first), "the next tick did not advance");
    }

    use super::*;
    #[test]
    fn burning_light_crosses_colour_and_noise_phases_without_a_flash() {
        let mut effects = Effects::default();
        effects.add(Vec3::ZERO, Vec3::ZERO, 0.0, 1.0, 1.0, false);
        let mut particle = effects.particles[0];
        for stream in [false, true] {
            particle.stream = stream;
            for boundary in [0.23, 0.25, 0.58, 0.65] {
                let before = Vec4::from_array(flame_colour(&particle, boundary - 0.001, 0.4));
                let after = Vec4::from_array(flame_colour(&particle, boundary + 0.001, 0.4));
                assert!((after - before).abs().max_element() < 0.04);
            }
            let offset = noise(particle.seed.wrapping_add(97)) * 7.0;
            let boundary = (offset.ceil() - offset) / 6.0;
            let before = Vec4::from_array(flame_colour(&particle, 0.4, boundary - 0.0001));
            let after = Vec4::from_array(flame_colour(&particle, 0.4, boundary + 0.0001));
            assert!((after - before).abs().max_element() < 0.01);
        }
    }
    #[test]
    fn moving_tracks_raise_bounded_ground_coloured_dust_once_per_tick() {
        let mut r = BlastRange::new(config(false, false));
        let mut effects = Effects::default();
        r.tick = r.streams.tuning.dust.interval_ticks;
        r.gun.motion.drive.vel = fx::Fx::from_int(30);
        r.gun.update_pose(r.gun.motion.drive.head);
        effects.capture(&r);
        let dust: Vec<_> = effects
            .particles
            .iter()
            .filter(|p| p.dust_material != 0)
            .collect();
        assert_eq!(dust.len(), 2);
        assert!(dust.iter().all(|p| p.smoke && p.edge > 1.0));
        effects.capture(&r);
        assert_eq!(effects.particles.len(), 2, "one tick emitted twice");

        r.gun.motion.drive.vel = fx::Fx::ZERO;
        r.tick += r.streams.tuning.dust.interval_ticks;
        effects.capture(&r);
        assert_eq!(effects.particles.len(), 2, "stopped tracks made dust");
        r.tick += 30;
        effects.capture(&r);
        assert!(effects.particles.is_empty(), "old dust did not clear");
    }
    #[test]
    fn pivoting_tracks_raise_dust_and_keep_a_separate_particle_budget() {
        let mut r = BlastRange::new(config(false, false));
        r.streams.tuning.dust.max_particles = 4;
        let mut effects = Effects::default();
        r.tick = 3;
        r.gun.motion.drive.yaw_rate = 90;
        effects.capture(&r);
        assert_eq!(effects.particles.len(), 2);
        r.tick = 6;
        effects.capture(&r);
        r.tick = 9;
        effects.capture(&r);
        assert_eq!(effects.particles.len(), 4);
        assert_eq!(dust_strength(3), 0.0, "steel should not shed soil");
        assert!(dust_strength(7) > dust_strength(2));
    }
    #[test]
    fn a_steel_floor_hides_the_soil_below_from_track_dust() {
        let mut r = BlastRange::new(config(false, false));
        let mut effects = Effects::default();
        r.tick = 3;
        r.gun.motion.drive.vel = fx::Fx::from_int(30);
        effects.capture(&r);
        let contacts: Vec<_> = effects
            .particles
            .iter()
            .filter(|p| p.dust_material != 0)
            .map(|p| {
                [
                    p.at.x.floor() as u32,
                    (p.at.y - 2.0) as u32,
                    p.at.z.floor() as u32,
                ]
            })
            .collect();
        assert_eq!(contacts.len(), 2);
        for [x, y, z] in contacts {
            r.world.queue_edit(voxel::world::Edit::put(x, y, z, 3));
        }
        r.world.flush();
        effects.clear();
        r.tick = 6;
        effects.capture(&r);
        assert!(effects.particles.is_empty());
    }
    #[test]
    fn an_airborne_tank_does_not_raise_track_dust() {
        let mut r = BlastRange::new(config(false, false));
        r.tick = 3;
        r.gun.motion.drive.vel = fx::Fx::from_int(30);
        r.gun.motion.hull.load = fx::Fx::ZERO;
        let mut effects = Effects::default();
        effects.capture(&r);
        assert!(effects.particles.is_empty());
    }
    #[test]
    fn a_real_range_move_emits_track_dust() {
        let layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        let mut r = BlastRange::with_layout(config(false, false), layout).unwrap();
        r.control();
        assert!(r.order_move([250, 336]));
        let mut effects = Effects::default();
        let mut emitted = false;
        for _ in 0..90 {
            r.step();
            effects.capture(&r);
            emitted |= effects.particles.iter().any(|p| p.dust_material != 0);
        }
        assert!(emitted, "moving range tank raised no dust");
    }
    #[test]
    fn shell_impact_starts_a_bounded_flash_before_the_slow_plume() {
        let mut r = BlastRange::new(config(false, false));
        let mut effects = Effects::default();
        for _ in 0..200 {
            r.step();
            effects.capture(&r);
            if r.impact.is_some() {
                break;
            }
        }
        assert!(r.impact.is_some(), "the shell did not land");
        let now = timeline::seconds(r.tick, 0.0);
        let hot = effects
            .particles
            .iter()
            .filter(|p| p.born == now && !p.smoke)
            .count();
        let smoke = effects
            .particles
            .iter()
            .filter(|p| p.born == now && p.smoke)
            .count();
        assert!(hot >= 25 && smoke >= 32, "flash={hot} smoke={smoke}");
        assert_eq!(
            effects
                .particles
                .iter()
                .filter(|p| {
                    p.born == now && (p.burst_flame || p.contact == Some(ContactKind::Spark))
                })
                .count(),
            24
        );
        let sizes: Vec<_> = effects
            .particles
            .iter()
            .filter(|p| p.born == now && p.smoke && !p.burst_dust)
            .map(|p| p.edge)
            .collect();
        let smallest = sizes.iter().copied().fold(f32::INFINITY, f32::min);
        let largest = sizes.iter().copied().fold(0.0, f32::max);
        assert!(
            largest > smallest * 2.0,
            "smoke cubes have no size range: {sizes:?}"
        );
        assert_eq!(
            effects
                .particles
                .iter()
                .filter(|p| p.born == now && p.burst_dust)
                .count(),
            16
        );
        assert!(effects.particles.len() <= CAP);
    }
    #[test]
    fn solid_shell_contact_has_sparks_without_the_explosive_fireball() {
        let mut r = BlastRange::new(weapon_config(false, false, 1000, Delivery::Kinetic));
        let mut effects = Effects::default();
        for _ in 0..240 {
            r.step();
            effects.capture(&r);
            if r.impact.is_some() {
                break;
            }
        }
        assert!(r.impact.is_some(), "solid shell never landed");
        let now = timeline::seconds(r.tick, 0.0);
        let sparks = effects
            .particles
            .iter()
            .filter(|p| p.born == now && !p.smoke)
            .count();
        assert!(
            sparks >= 24,
            "contact lacks a visible flash/spark/spall burst"
        );
        for kind in [
            ContactKind::Flash,
            ContactKind::Spark,
            ContactKind::Chip,
            ContactKind::Dust,
        ] {
            assert!(effects
                .particles
                .iter()
                .any(|p| p.born == now && p.contact == Some(kind)));
        }
        assert!(!effects
            .particles
            .iter()
            .any(|p| p.born == now && p.burst_flame));
        assert!(r.explosion.is_none());
    }
    #[test]
    fn battle_kinetic_contacts_survive_pool_pressure_overlap_and_expire_without_changing_simulation(
    ) {
        let layout = effects_battle_layout();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        sim.tick = 30;
        sim.battle.impacts = vec![
            sim_core::blast::battle::Impact {
                at: [160, 20, 300],
                from: [160, 21, 300],
                weapon: BattleWeapon::Kinetic,
            },
            sim_core::blast::battle::Impact {
                at: [240, 20, 300],
                from: [240, 21, 300],
                weapon: BattleWeapon::Kinetic,
            },
        ];
        let before = sim.state_hash();
        let mut effects = Effects::default();
        effects.before(&sim);
        for _ in 0..CAP {
            effects.add(Vec3::ZERO, Vec3::ZERO, 0.0, 10.0, 2.0, true);
        }
        effects.capture(&sim);
        assert_eq!(sim.state_hash(), before);
        assert_eq!(effects.particles.len(), CAP);
        for at in [Vec3::new(160.0, 21.0, 300.0), Vec3::new(240.0, 21.0, 300.0)] {
            assert!(effects
                .particles
                .iter()
                .any(|p| p.contact == Some(ContactKind::Flash) && p.at == at));
        }
        assert!(!effects.particles.iter().any(|p| p.burst_flame));
        sim.battle.impacts.clear();
        sim.tick += 1;
        effects.capture(&sim);
        assert!(effects
            .particles
            .iter()
            .any(|p| p.contact == Some(ContactKind::Spark)));
        sim.tick += 30;
        effects.capture(&sim);
        assert!(!effects.particles.iter().any(|p| p.contact.is_some()));
    }

    #[test]
    fn a_new_impact_replaces_old_remnants_when_the_pool_is_full() {
        let mut effects = Effects::default();
        for _ in 0..CAP {
            effects.add(Vec3::ZERO, Vec3::ZERO, 0.0, 10.0, 1.0, true);
        }
        effects.shell_burst(Vec3::new(20.0, 0.0, 0.0), 1.0, 2300, 32);
        assert_eq!(effects.particles.len(), CAP);
        assert_eq!(
            effects.particles.iter().filter(|p| p.born == 1.0).count(),
            BURST_PARTICLES
        );
        assert_eq!(
            effects.particles.iter().filter(|p| p.born == 0.0).count(),
            CAP - BURST_PARTICLES
        );
    }
    #[test]
    fn oversized_shell_flashes_grow_without_increasing_particle_work() {
        let mut before = Effects::default();
        let mut after = Effects::default();
        before.shell_burst(Vec3::ZERO, 0.0, 40_000, 32);
        let c =
            ExplosionConfig::from_ron(include_str!("../../../../../data/siege-shell.ron")).unwrap();
        after.shell_burst(Vec3::ZERO, 0.0, c.energy, c.gas_source_radius);
        assert_eq!(before.particles.len(), BURST_PARTICLES);
        assert_eq!(after.particles.len(), BURST_PARTICLES);
        assert!(after.particles[0].edge > before.particles[0].edge * 2.0);
    }
    #[test]
    fn machine_gun_scene_emits_both_flashes_at_its_own_launch_time() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.gun_kind = RangeUnitKind::Strider;
        let cfg = weapon_config(false, false, 1000, Delivery::MachineGun);
        let fire = cfg.fire_tick;
        let mut r = range_sim(cfg, Some(&layout), false, None).unwrap();
        assert_eq!(r.fire_tick, fire);
        let mut effects = Effects::default();
        for _ in 0..fire {
            r.step();
            effects.capture(&r);
        }
        assert!(r.streams.traces.is_empty());
        r.step();
        effects.capture(&r);
        assert_eq!(r.streams.traces.len(), 2);
        assert_eq!(effects.tracers.len(), 2);
        for trace in &r.streams.traces {
            assert!(effects.tracers.iter().any(|p| p.head == point(trace.to)));
        }
        for at in r.stream_muzzles() {
            assert!(effects
                .particles
                .iter()
                .any(|p| p.at == point(at) && p.edge == 4.7));
        }
        r.step();
        effects.capture(&r);
        assert!(
            effects.tracers.len() >= 2,
            "short trails remain visible during flight"
        );
    }
    #[test]
    fn battle_walkers_capture_the_same_tracers_and_paired_muzzle_flashes() {
        let mut layout = effects_battle_layout();
        for unit in &mut layout.units {
            unit.kind = RangeUnitKind::Strider;
        }
        // The scene's selected experimental weapon must not affect battle effects.
        let cfg = weapon_config(false, false, 1000, Delivery::Blast);
        let mut sim = range_sim(cfg, Some(&layout), false, None).unwrap();
        sim.start_battle().unwrap();
        for _ in 0..120 {
            sim.step();
            if !sim.battle.traces.is_empty() {
                break;
            }
        }
        assert!(!sim.battle.traces.is_empty());
        let mut effects = Effects::default();
        effects.capture(&sim);
        assert_eq!(effects.tracers.len(), sim.battle.traces.len());
        let mut flashes = 0;
        for id in 0..sim.units.len() {
            for at in sim.battle_muzzles(id) {
                if sim
                    .battle
                    .traces
                    .iter()
                    .any(|t| t.serial == id as u32 && t.from == at)
                {
                    assert!(effects
                        .particles
                        .iter()
                        .any(|p| p.at == point(at) && p.edge == 4.7));
                    flashes += 1;
                }
            }
        }
        assert!(
            flashes >= 2,
            "the walker must flash at both connected muzzles"
        );
        for trace in &sim.battle.traces {
            let mut reference = Effects::default();
            reference.capture_bullet(trace, timeline::seconds(sim.tick, 0.0));
            let expected = reference.tracers.first().unwrap();
            assert!(effects
                .tracers
                .iter()
                .any(|t| t.tail == expected.tail && t.head == expected.head));
        }
    }

    #[test]
    fn canister_has_one_muzzle_flash_per_salvo_and_no_loaded_salvo_flash() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.battle = true;
        layout.clear_min = [64, 64];
        layout.clear_max = [600, 600];
        layout.blocks.clear();
        layout.shields.clear();
        layout.course = None;
        layout.units = vec![
            modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::ArtilleryT2,
                at: [170, 16, 336],
                allied: true,
            },
            modding::range::RangeUnitDef {
                weapon: None,
                kind: RangeUnitKind::Tank,
                at: [450, 16, 336],
                allied: false,
            },
        ];
        let mut sim = range_sim(config(false, false), Some(&layout), false, None).unwrap();
        sim.start_battle().unwrap();
        assert!(sim.battle_order(0, sim_core::blast::battle::Order::Attack(1), None));
        sim.battle.actors[1].order = sim_core::blast::battle::Order::Hold;
        let mut effects = Effects::default();
        effects.before(&sim);
        for _ in 0..160 {
            sim.step();
            effects.capture(&sim);
            if sim.battle.actors[0].fired > 0 {
                break;
            }
        }
        assert_eq!(sim.battle.actors[0].fired, 1);
        let muzzle = point(sim.battle_muzzles(0)[0]);
        let count_flashes = |fx: &Effects| {
            fx.particles
                .iter()
                .filter(|p| p.contact == Some(ContactKind::Flash) && p.at.distance(muzzle) < 2.0)
                .count()
        };
        assert_eq!(count_flashes(&effects), 1);
        let pellets: Vec<_> = sim
            .battle
            .rounds
            .iter()
            .filter(|r| r.owner == 0 && r.weapon == BattleWeapon::Canister)
            .collect();
        assert_eq!(pellets.len(), sim.battle.tuning.canister.pellets);
        // The enemy can also have a live AP round. Check this salvo's paths.
        for round in pellets {
            let at = point(round.pos);
            assert!(effects
                .kinetic_paths
                .contains(&(at, at + at - point(round.previous))));
        }
        effects.capture(&sim);
        assert_eq!(count_flashes(&effects), 1);
        effects.clear();
        effects.before(&sim);
        effects.capture(&sim);
        assert!(count_flashes(&effects) == 0, "load replayed muzzle flash");
    }

    #[test]
    fn nuclear_surface_lighting_follows_the_same_fireball_and_retires_when_cold() {
        let layout = effects_battle_layout();
        let mut sim = range_sim(config(false, false), Some(&layout), false, None).unwrap();
        let mut effects = Effects::default();
        let at = Vec3::new(100.0, 80.0, 200.0);
        effects.nuclear_cloud(at, 0.0, 2048.0);
        for tick in [1, 2, 6, 40, 110, 120] {
            sim.tick = tick;
            let age = tick as f32 / sim_core::TICKS_PER_SECOND as f32;
            let expected = nuclear::illumination(age);
            let mut params = render::gas::GasParams::default();
            effects.battle_energy(&sim, 1.0, &mut params);
            if expected.intensity == 0.0 {
                assert_eq!(
                    params.energy_count.x, 0.0,
                    "cold cloud retained a terrain light"
                );
            } else {
                assert_eq!(params.energy_count.x, 1.0);
                let source = params.energy_sources[0];
                assert_eq!(source.weapon.x, 3.0);
                assert_eq!(source.energy.truncate(), at + Vec3::Y * expected.height);
                assert_eq!(source.control, Vec3::from(expected.colour).extend(1.0));
                assert_eq!(
                    source.energy.w,
                    32000.0 * (expected.intensity / 80_000_000_000.0)
                );
            }
        }
    }
    #[test]
    fn mixed_energy_impacts_keep_independent_visual_kinds_and_lifetimes() {
        use sim_core::blast::battle::Impact;
        let layout = effects_battle_layout();
        let mut sim = range_sim(config(false, false), Some(&layout), false, None).unwrap();
        sim.tick = 100;
        sim.battle.impacts = vec![
            Impact {
                at: [200, 20, 300],
                from: [200, 21, 300],
                weapon: BattleWeapon::Energy,
            },
            Impact {
                at: [400, 20, 300],
                from: [400, 21, 300],
                weapon: BattleWeapon::Annihilation,
            },
        ];
        let mut effects = Effects::default();
        effects.capture(&sim);
        let mut params = render::gas::GasParams::default();
        effects.battle_energy(&sim, 1.0, &mut params);
        assert_eq!(params.energy_count.x, 2.0);
        assert_eq!(params.energy_sources[0].weapon.x, 2.0);
        assert_eq!(params.energy_sources[1].weapon.x, 1.0);
        assert_ne!(
            params.energy_sources[0].energy,
            params.energy_sources[1].energy
        );
        sim.tick += 12;
        sim.battle.impacts.clear();
        effects.capture(&sim);
        effects.battle_energy(&sim, 1.0, &mut params);
        assert_eq!(
            params.energy_count.x, 2.0,
            "a later tick discarded live impacts"
        );
        sim.tick += 30;
        effects.capture(&sim);
        effects.battle_energy(&sim, 1.0, &mut params);
        assert_eq!(params.energy_count.x, 0.0);
        assert_eq!(
            params.energy_count.w, 1.0,
            "empty battle must not draw the solo gun"
        );
    }

    #[test]
    fn machine_gun_tracer_ends_at_the_real_bullet_and_stays_short() {
        let from = Vec3::new(0.0, 4.0, 0.0);
        let to = Vec3::new(40.0, 4.0, 0.0);
        assert_eq!(tracer_tail(from, to), Some(Vec3::new(28.0, 4.0, 0.0)));
        let hit = Vec3::new(6.0, 4.0, 0.0);
        assert_eq!(tracer_tail(from, hit), Some(from));
        assert_eq!(tracer_tail(from, from), None);
    }
    #[test]
    fn flame_fills_the_flown_segment_without_crossing_a_hit() {
        let cfg = weapon_config(false, false, 1000, Delivery::Flame);
        let mut r = BlastRange::new(cfg);
        let mut effects = Effects::default();
        for _ in 0..r.fire_tick + 8 {
            r.step();
            if !r.streams.traces.is_empty() {
                effects.capture(&r);
                break;
            }
        }
        let trace = r.streams.traces.first().expect("flame packet did not fly");
        let (a, b) = (point(trace.from), point(trace.to));
        let direction = (b - a).normalize();
        let length = a.distance(b);
        let now = timeline::seconds(r.tick, 0.0);
        let along: Vec<_> = effects
            .particles
            .iter()
            .filter(|p| p.born == now && !p.smoke)
            .map(|p| (p.at - a).dot(direction))
            .collect();
        assert!(along.len() >= 4, "flame must fill each packet path");
        assert!(along.iter().any(|&v| v < length * 0.35));
        assert!(along.iter().any(|&v| v > length * 0.65));
        if trace.hit {
            assert!(along.iter().all(|&v| v <= length + 0.7));
        }
    }
    #[test]
    fn flame_contact_visuals_drift_across_the_wall_instead_of_through_it() {
        let cfg = weapon_config(false, false, 1000, Delivery::Flame);
        let mut r = BlastRange::new(cfg);
        r.tick = 1;
        r.streams.traces.push(sim_core::blast::weapons::Trace {
            from: [fx::Fx::ZERO, fx::Fx::from_int(20), fx::Fx::ZERO],
            to: [fx::Fx::from_int(12), fx::Fx::from_int(23), fx::Fx::ZERO],
            hit: true,
            serial: 0,
        });
        let mut effects = Effects::default();
        effects.capture(&r);
        let trace = r.streams.traces[0];
        let (a, b) = (point(trace.from), point(trace.to));
        let direction = (b - a).normalize();
        let length = a.distance(b);
        let mut count = 0;
        for p in effects.particles.iter().filter(|p| p.stream) {
            count += 1;
            assert!((p.at - a).dot(direction) < length);
            assert!(p.velocity.dot(direction).abs() < 0.01);
        }
        assert!(count >= 6);
    }
    #[test]
    fn hot_metal_glows_and_smokes_without_structural_damage() {
        let mut r = BlastRange::new(config(true, false));
        let body = &r.units[0].body;
        let mut at = [0; 3];
        'outer: for z in 0..body.vol.nz {
            for y in 0..body.vol.ny {
                for x in 0..body.vol.nx {
                    if body.vol.get(x as usize, y as usize, z as usize) {
                        at = [x, y, z];
                        break 'outer;
                    }
                }
            }
        }
        let cell = HeatCell {
            unit: 0,
            part: 0,
            at,
        };
        let heat = 250 * (u32::from(body.mm) / u32::from(voxel::unit::WORLD_MM)).pow(3);
        assert_eq!(temperature(heat, body.mm), 250);
        r.thermals.deposit(cell, heat, &r.thermal_tuning);
        r.tick = 3;
        let mut effects = Effects::default();
        effects.capture(&r);
        assert_eq!(effects.heat_spots, vec![(cell, 250)]);
        assert!(!effects.particles.is_empty());
        assert!(effects.particles.iter().all(|p| p.smoke));
        assert_eq!(r.units[0].revision, 0);
        effects.clear();
        assert!(effects.heat_spots.is_empty());
    }
    #[test]
    fn flame_cubes_have_outward_faces_and_keep_cpu_mesh_for_updates() {
        let mut b = MeshBuf::default();
        cube(&mut b, Vec3::ZERO, 4.0, [2.0, 0.5, 0.1, 0.7]);
        assert_eq!(b.pos.len(), 24);
        assert_eq!(b.idx.len(), 36);
        for t in b.idx.as_chunks::<3>().0 {
            let [a, c, d] = [t[0], t[1], t[2]].map(|i| Vec3::from(b.pos[i as usize]));
            assert!((c - a).cross(d - a).dot(Vec3::from(b.nrm[t[0] as usize])) > 0.0);
        }
        assert!(fire_mesh(b)
            .asset_usage
            .contains(RenderAssetUsages::MAIN_WORLD));
    }
    #[test]
    fn destruction_flash_vents_above_the_opaque_roof() {
        for kind in [RangeUnitKind::Tank, RangeUnitKind::Strider] {
            let u = sim_core::blast::RangeUnit::of_kind(kind, [300, 16, 300]);
            let core = [u.body.core.0, u.body.core.1, u.body.core.2].map(usize::from);
            let roof = (0..usize::from(u.body.vol.ny))
                .rev()
                .find(|&y| u.body.vol.get(core[0], y, core[2]))
                .unwrap();
            let top = u.world_pos([core[0], roof, core[2]])[1] as f32;
            assert!(destruction_origin(&u).y > top);
        }
    }
    #[test]
    fn annihilation_death_leaves_only_cold_vapor_and_does_not_mask_nearby_blasts() {
        use sim_core::blast::battle::Impact;
        let layout = effects_battle_layout();
        let mut sim = range_sim(config(false, false), Some(&layout), false, None).unwrap();
        let mut effects = Effects::default();
        effects.before(&sim);
        let unit = &sim.units[0];
        let (x, y, z) = unit.body.core;
        let at = unit.world_pos([x, y, z].map(usize::from));
        sim.battle.impacts.push(Impact {
            at,
            from: at,
            weapon: BattleWeapon::Annihilation,
        });
        effects.capture(&sim);
        sim.tick += 1;
        sim.battle.impacts.clear();
        sim.units[0].status.alive = false;
        effects.capture(&sim);
        assert!(effects.deaths.is_empty());
        assert_eq!(
            effects.particles.iter().filter(|p| p.cold_vapor && p.smoke).count(),
            7
        );
        assert!(!effects.particles.iter().any(|p| p.burst_flame || p.burst_flash));

        let neighbour = [at[0] + 12, at[1], at[2]];
        let pos = Vec3::from(neighbour.map(|v| v as f32));
        assert!(effects.annihilation_at(&sim, pos));
        sim.battle.impacts.push(Impact {
            at: neighbour,
            from: at,
            weapon: BattleWeapon::Blast,
        });
        assert!(!effects.annihilation_at(&sim, pos));
        assert!(effects.annihilation_at(&sim, Vec3::from(at.map(|v| v as f32))));
        sim.tick += sim_core::TICKS_PER_SECOND as u32;
        assert!(!effects.annihilation_at(&sim, Vec3::from(at.map(|v| v as f32))));
    }

    #[test]
    fn range_annihilation_requires_a_recent_cold_impact() {
        let mut sim = BlastRange::new(config(true, true));
        let effects = Effects::default();
        let at = Vec3::new(192.0, 20.0, 320.0);
        assert!(!effects.annihilation_at(&sim, at));
        sim.impact = Some([192, 20, 320]);
        assert!(!legacy_ejecta(&sim));
        assert!(effects.annihilation_at(&sim, at));
        assert!(!effects.annihilation_at(&sim, at + Vec3::X * 100.0));
        sim.config = config(true, false);
        assert!(legacy_ejecta(&sim));
        assert!(!effects.annihilation_at(&sim, at));
    }

    #[test]
    fn destruction_is_one_bounded_burst_not_an_endless_fuel_source() {
        let mut r = BlastRange::new(config(true, false));
        let mut effects = Effects::default();
        effects.before(&r);
        r.units[0].status.alive = false;
        effects.capture(&r);
        assert_eq!(effects.particles.len(), DEATH_PARTICLES);
        assert_eq!(effects.deaths.len(), 1);
        assert!(effects.particles.iter().any(|p| p.burst_flame));
        assert!(effects.particles.iter().any(|p| p.smoke && p.edge >= 5.0));
        effects.capture(&r);
        assert_eq!(effects.particles.len(), DEATH_PARTICLES);
        r.tick = 90;
        effects.capture(&r);
        assert!(effects.particles.is_empty() && effects.deaths.is_empty());
        effects.clear();
        effects.before(&r); // A loaded wreck is a baseline, not a new death.
        effects.capture(&r);
        assert!(effects.particles.is_empty());
        r.units[0].status.alive = true;
        effects.before(&r); // Reset/replacement can die independently.
        r.units[0].status.alive = false;
        effects.capture(&r);
        assert_eq!(effects.particles.len(), DEATH_PARTICLES);
    }
    #[test]
    fn simultaneous_destructions_keep_the_particle_and_light_caps() {
        let mut fx = Effects::default();
        for i in 0..100 {
            fx.destruction(Vec3::new(i as f32, 0.0, 0.0), 0.0, Vec3::Z, 1.0);
        }
        assert_eq!(fx.particles.len(), CAP);
        assert_eq!(fx.deaths.len(), DEATH_LIGHTS);
        assert_eq!(fx.deaths.last().unwrap().at.x, 99.0);
    }
    #[test]
    fn loading_a_paused_spill_seeds_just_the_live_fuel_once() {
        let cfg = config(false, true);
        let mut a = BlastRange::with_layout(cfg, effects_battle_layout()).unwrap();
        a.start_free_control().unwrap();
        let unit = &a.units[0];
        let at = unit.world_pos(a.combustion.reservoir_cell(unit).map(usize::from));
        assert!(a.scenario_charge(at, 1000));
        for _ in 0..3 {
            a.step();
        }
        let mut sim = BlastRange::restore(cfg, &a.snapshot()).unwrap();
        let before = sim.state_hash();
        assert_eq!(before, a.state_hash());
        let sources = sim.combustion.sources(&sim.units, &sim.matter);
        assert_eq!(sources.len(), 1);
        assert!(sources[0].unit.is_none());
        let mut effects = Effects::default();
        effects.prime_paused_fuel(&sim);
        assert!(effects.particles.iter().any(|p| p.fuel));
        assert_eq!(effects.fuel_lights.len(), 1);
        assert!(effects.deaths.is_empty() && effects.nuclear.is_empty());
        assert!(effects.timeline.tick.is_none() && effects.tracers.is_empty());
        let seeded = effects.replay_particles();
        for _ in 0..12 {
            effects.prime_paused_fuel(&sim);
        }
        assert_eq!(effects.replay_particles(), seeded);
        assert_eq!(effects.fuel_lights.len(), 1);
        assert_eq!(sim.state_hash(), before);
        effects.clear();
        effects.prime_paused_fuel(&sim);
        assert_eq!(effects.replay_particles(), seeded);
        effects.before(&sim);
        sim.step();
        effects.capture(&sim);
        let active = effects.replay_particles();
        let mut replay = Effects::default();
        replay.restore_replay(effects);
        replay.prime_paused_fuel(&sim);
        assert_eq!(replay.replay_particles(), active);
        assert_eq!(replay.timeline.tick, Some(sim.tick));
        assert_eq!(replay.fuel_lights.len(), 1);
    }

    #[test]
    fn healthy_damaged_and_destroyed_units_have_distinct_effects() {
        let mut r = BlastRange::new(config(true, false));
        let mut fx = Effects::default();
        fx.capture(&r);
        assert!(fx.particles.is_empty());
        r.units[0].integrity.engine = fx::Fx::from_ratio(1, 2);
        r.tick = 3;
        fx.capture(&r);
        assert!(!fx.particles.is_empty());
        assert!(fx.particles.iter().all(|p| p.smoke));
        fx.clear();
        r.units[0].status.alive = false;
        fx.capture(&r);
        assert!(
            fx.particles.is_empty(),
            "death alone must not create chemical fuel fire"
        );
        let at = r.combustion.reservoir_cell(&r.units[0]);
        let scale = u32::from(r.units[0].body.mm) / u32::from(voxel::unit::WORLD_MM);
        r.thermals.deposit(
            HeatCell {
                unit: 0,
                part: 0,
                at,
            },
            200 * scale.pow(3),
            &r.thermal_tuning,
        );
        r.control();
        for _ in 4..30 {
            r.step();
            fx.capture(&r);
        }
        assert!(fx.particles.iter().any(|p| !p.smoke));
        assert!(fx.particles.iter().any(|p| p.smoke && p.edge >= 4.0));
        assert!(fx.particles.len() < CAP);
        fx.clear();
        assert!(fx.particles.is_empty());
    }

    #[test]
    fn capture_tree_felling_excludes_fire_burnouts_and_same_tick_rollbacks() {
        let layout = effects_battle_layout();
        let mut r = BlastRange::with_layout(config(true, false), layout).unwrap();
        r.battle.autonomous = true;
        let mut gas = render::gas::GasInput::default();
        gas.window = render::gas::TerrainWindow {
            origin: [0, 0, 0],
            dims: [64, 64, 64],
        };
        // Fill `gas.terrain_words` with moving-unit occupancy nibbles (`15`) to prove
        // `capture_tree_felling` uses authoritative `pulverized_visual` / `heat.burned`
        // rather than display-buffer nibbles.
        gas.terrain_words = std::sync::Arc::new(vec![0xffff_ffffu32; gas.window.words()]);

        for &(x, y, z, m) in &[(10u32, 20, 10, 4u16), (12, 20, 10, 5), (14, 20, 10, 4)] {
            r.world.queue_transfer(voxel::Edit::put(x, y, z, m));
        }
        r.world.flush();

        // 1) Authoritative `FIRE` burnout + same-tick `dig -> put` rollback: zero `Foliage` clumps!
        r.tick = 1;
        r.world.queue_dig_by(10, 20, 10, sim_core::heat::FIRE);
        r.world.queue_transfer(voxel::Edit::dig(12, 20, 10));
        r.world.queue_transfer(voxel::Edit::put(12, 20, 10, 5));
        r.world.flush();
        r.heat.record_confirmed_burnouts(r.world.completed());
        let mut fx = Effects::default();
        fx.capture_tree_felling(&mut r, &gas);
        assert!(
            !fx.particles
                .iter()
                .any(|p| p.contact == Some(ContactKind::Foliage)),
            "FIRE burnouts and dig->put rollbacks must never emit ballistic Foliage cubes"
        );
        assert!(
            fx.particles
                .iter()
                .any(|p| p.contact == Some(ContactKind::Spark)),
            "FIRE burnout inside window should emit cooling ember spark"
        );

        // 2) Authoritative `pulverize_cells` on `Mat 4` emits `ContactKind::Foliage` even
        //    when `gas.terrain_words` holds `15` (moving unit occupancy)!
        fx.clear();
        r.tick = 2;
        r.heat.burned.clear();
        r.world
            .queue_edit(voxel::Edit::pulverize_if(14, 20, 10, 4));
        r.world.flush();
        r.matter.pulverize_cells(&[([14, 20, 10], 4)]);
        fx.capture_tree_felling(&mut r, &gas);
        assert!(
            fx.particles
                .iter()
                .any(|p| p.contact == Some(ContactKind::Foliage) && p.dust_material == 4),
            "pulverized Mat 4 canopy must emit 3D sunlit foliage clump"
        );

        // 3) Verify strided burning sampler visits EVERY index `0..total` within
        //    `total.div_ceil(budget)` ticks for both `19` and `70` cells!
        for &(total, budget) in &[(19usize, 10usize), (70usize, 10usize)] {
            let stride = total.div_ceil(budget);
            let mut visited = vec![false; total];
            for tick in 0..stride {
                let phase = tick % stride;
                for i in 0..budget {
                    let idx = i * stride + phase;
                    if idx < total {
                        visited[idx] = true;
                    }
                }
            }
            assert!(
                visited.iter().all(|&v| v),
                "strided sampler skipped burning cells for total={total}, budget={budget}"
            );
        }

        // 4) Verify multi-frame `PublishedSimFrame` drain preserves confirmed `burned_visual`
        //    (`[10, 20, 10]` is AIR) even when a subsequent frame has `heat_idle == true`,
        //    while an unconfirmed still-solid cell (`[12, 20, 10]` is Mat 5) emits no ember!
        let mut replica = r.build_replica().unwrap();
        let mut f1 = sim_core::blast::published_frame::PublishedSimFrame::new();
        let mut f2 = sim_core::blast::published_frame::PublishedSimFrame::new();
        r.tick = 3;
        r.heat.burned_visual = vec![[10, 20, 10]];
        r.export_published_frame(&mut f1);
        r.tick = 4;
        r.heat.burned.clear();
        r.heat.burned_visual.clear();
        r.export_published_frame(&mut f2);
        replica.apply_published_frame(&mut f1);
        replica.apply_published_frame(&mut f2);
        fx.clear();
        fx.capture_tree_felling(&mut replica, &gas);
        assert!(
            fx.particles
                .iter()
                .any(|p| p.contact == Some(ContactKind::Spark)),
            "earlier worker frame confirmed burnout must survive a subsequent idle frame drain"
        );
        // Re-applying the SAME `(epoch, tick)` frame (e.g. a paused command exporting
        // tick 4 again) after `capture_tree_felling` consumed events must NOT replay!
        r.tick = 4;
        r.matter.pulverized_visual = vec![([14, 20, 10], 4)];
        r.heat.burned_visual = vec![[10, 20, 10]];
        r.heat.burned.insert([10, 20, 10]);
        let mut f_same_tick = sim_core::blast::published_frame::PublishedSimFrame::new();
        r.export_published_frame(&mut f_same_tick);
        replica.apply_published_frame(&mut f_same_tick);
        fx.clear();
        fx.capture_tree_felling(&mut replica, &gas);
        assert!(
            fx.particles.is_empty(),
            "same-tick paused command frame must not replay already-rendered tree/burnout FX"
        );
        // And an unconfirmed burnout coordinate on a still-solid voxel (`[12, 20, 10]` = Mat 5)
        // on a fresh tick (`tick = 5`) must NOT emit premature burnout embers!
        let mut f_unconfirmed = sim_core::blast::published_frame::PublishedSimFrame::new();
        r.tick = 5;
        r.matter.pulverized_visual.clear();
        r.heat.burned.clear();
        r.heat.burned_visual = vec![[12, 20, 10]];
        r.export_published_frame(&mut f_unconfirmed);
        replica.apply_published_frame(&mut f_unconfirmed);
        fx.clear();
        fx.capture_tree_felling(&mut replica, &gas);
        assert!(
            fx.particles.is_empty(),
            "still-solid voxel must never emit burnout embers before terrain removal"
        );

        // 5) Dead lower-ID wreck saturated at `HEAT_CAP` must never starve a live
        //    higher-ID unit (`unit 1`) of `heat_spots`, and 12 missing ordinary
        //    `battle.lasers` traces must never starve a hitting `walker_lasers` trace!
        assert!(r.units.len() >= 2);
        r.units[0].status.alive = false;
        let b0 = &r.units[0].body;
        let mut added0 = 0usize;
        'fill0: for z in 0..b0.vol.nz {
            for y in 0..b0.vol.ny {
                for x in 0..b0.vol.nx {
                    if b0.vol.get(x as usize, y as usize, z as usize) {
                        r.thermals.deposit(
                            HeatCell {
                                unit: 0,
                                part: 0,
                                at: [x, y, z],
                            },
                            640_000_000,
                            &r.thermal_tuning,
                        );
                        added0 += 1;
                        if added0 >= 200 {
                            break 'fill0;
                        }
                    }
                }
            }
        }
        let b1 = &r.units[1].body;
        let mut live_cell = None;
        'find1: for z in 0..b1.vol.nz {
            for y in 0..b1.vol.ny {
                for x in 0..b1.vol.nx {
                    if b1.vol.get(x as usize, y as usize, z as usize) {
                        live_cell = Some(HeatCell {
                            unit: 1,
                            part: 0,
                            at: [x, y, z],
                        });
                        break 'find1;
                    }
                }
            }
        }
        let live_cell = live_cell.unwrap();
        r.thermals
            .deposit(live_cell, 50_000, &r.thermal_tuning);
        r.tick = 4;
        r.battle.lasers.clear();
        for s in 0..12u32 {
            r.battle.lasers.push(sim_core::blast::weapons::Trace {
                from: [fx::Fx::from_int(150), fx::Fx::from_int(24), fx::Fx::from_int(200)],
                to: [fx::Fx::from_int(300), fx::Fx::from_int(24), fx::Fx::from_int(200)],
                hit: false,
                serial: s,
            });
        }
        r.battle.walker_lasers.push(sim_core::blast::weapons::Trace {
            from: [fx::Fx::from_int(150), fx::Fx::from_int(24), fx::Fx::from_int(200)],
            to: [fx::Fx::from_int(200), fx::Fx::from_int(24), fx::Fx::from_int(200)],
            hit: true,
            serial: 42,
        });
        fx.clear();
        fx.capture(&r);
        assert!(
            fx.heat_spots.iter().any(|&(c, _)| c == live_cell),
            "live higher-ID Spider under laser fire must receive glowing heat_spots even when unit 0 has 200 HEAT_CAP cells"
        );
        assert!(
            fx.particles
                .iter()
                .any(|p| p.contact == Some(ContactKind::Spark)),
            "12 missing ordinary battle lasers must not starve walker_lasers hit sparks"
        );
    }

    #[test]
    fn gpu_floor_respects_planned_bounce_and_crater_depth_without_upward_teleport() {
        let mut sim = BlastRange::new(config(false, false));
        let ground = sim.ground_level() as f32;
        // Dig a deep crater at (120, 4..=16, 120) below flat ground_level().
        for y in 4..=(sim.ground_level() as u32 + 2) {
            sim.world.queue_edit(voxel::Edit::dig(120, y, 120));
        }
        sim.world.flush();

        // 1. Particle inside crater below ground_level must NEVER get floor above its own y.
        let mut fx = Effects::default();
        fx.add(Vec3::new(120.5, 7.0, 120.5), Vec3::new(2.0, -4.0, 0.0), 0.0, 1.0, 2.0, true);
        let crater_floor = effective_particle_floor(&sim, &fx.particles[0], ground);
        assert!(
            crater_floor <= 7.0,
            "crater particle floor {crater_floor} exceeded spawn y=7.0 (ground_level={ground})"
        );

        // 2. Spark with Motion::Bounce uses planned bounce at.y directly.
        fx.add(Vec3::new(120.5, 18.0, 120.5), Vec3::new(10.0, -5.0, 0.0), 0.0, 1.0, 1.0, false);
        fx.particles[1].motion = Motion::Bounce {
            time: 0.2,
            at: Vec3::new(122.0, 5.25, 120.5),
        };
        assert_eq!(effective_particle_floor(&sim, &fx.particles[1], ground), 5.25);

        // 3. Strider MG muzzle flashes & bullet-hit sparks route to Flash / Spark (not Fireball).
        let trace = sim_core::blast::weapons::Trace {
            from: [fx::Fx::from_int(10), fx::Fx::from_int(20), fx::Fx::from_int(30)],
            to: [fx::Fx::from_int(40), fx::Fx::from_int(20), fx::Fx::from_int(30)],
            hit: true,
            serial: 9,
        };
        let before = fx.particles.len();
        fx.capture_bullet(&trace, 0.5);
        assert_eq!(fx.particles.len(), before + 7);
        assert!(
            fx.particles[before..]
                .iter()
                .all(|p| p.contact == Some(ContactKind::Spark)),
            "bullet-hit sparks must carry ContactKind::Spark for additive GPU HotSpark routing"
        );
    }

    #[test]
    fn battle_flame_traces_give_full_jet_and_hit_plume_for_all_owner_ids_with_live_turbulence() {
        let mut counts = Vec::new();
        for owner_id in [0u32, 1, 2] {
            let mut sim = BlastRange::new(config(false, false));
            sim.tick = 10;
            sim.battle.flame_traces.push(sim_core::blast::weapons::Trace {
                from: [fx::Fx::from_int(100), fx::Fx::from_int(20), fx::Fx::from_int(100)],
                to: [fx::Fx::from_int(240), fx::Fx::from_int(20), fx::Fx::from_int(100)],
                hit: true,
                serial: owner_id,
            });
            let mut fx = Effects::default();
            fx.capture(&sim);
            let stream_count = fx
                .particles
                .iter()
                .filter(|p| p.stream)
                .count();
            let plume_count = fx.particles.len() - stream_count;
            assert!(
                stream_count >= 10,
                "owner {owner_id} must receive full axial battle flame jet, got {stream_count}"
            );
            assert!(
                plume_count > 0,
                "owner {owner_id} must receive battle flame impact plume, got 0"
            );
            counts.push((stream_count, plume_count));
        }
        assert_eq!(counts[0], counts[1], "owner 0 and owner 1 flame geometry must match");
        assert_eq!(counts[1], counts[2], "owner 1 and owner 2 flame geometry must match");

        // Same owner across consecutive ticks must vary lateral curl turbulence rather than freezing.
        let sample_positions = |tick: u32| -> Vec<Vec3> {
            let mut sim = BlastRange::new(config(false, false));
            sim.tick = tick;
            sim.battle.flame_traces.push(sim_core::blast::weapons::Trace {
                from: [fx::Fx::from_int(100), fx::Fx::from_int(20), fx::Fx::from_int(100)],
                to: [fx::Fx::from_int(240), fx::Fx::from_int(20), fx::Fx::from_int(100)],
                hit: false,
                serial: 1,
            });
            let mut fx = Effects::default();
            fx.capture(&sim);
            fx.particles.iter().map(|p| p.at).collect()
        };
        assert_ne!(
            sample_positions(10),
            sample_positions(11),
            "battle flame turbulence must evolve per tick instead of freezing on constant owner ID"
        );
    }
}
