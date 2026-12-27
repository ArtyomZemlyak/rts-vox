//! One observation per published simulation tick. Replay snapshots own a copy of
//! the cursor and ring, so a restored tick cannot publish its contacts again.
use super::*;
use std::collections::VecDeque;

pub(crate) fn ticks(tick: u32, fraction: f32) -> f32 {
    if tick == 0 {
        0.0
    } else {
        (tick - 1) as f32 + fraction.clamp(0.0, 1.0)
    }
}
pub(crate) fn seconds(tick: u32, fraction: f32) -> f32 {
    ticks(tick, fraction) / sim_core::TICKS_PER_SECOND as f32
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Blast,
    Muzzle,
    Splash,
    Wake,
    Metal,
    Wreck,
}

#[derive(Clone, Copy)]
pub(crate) struct Event {
    pub at: Vec3,
    pub axis: Vec3,
    pub radius: f32,
    pub born: f32,
    pub kind: Kind,
    pub seed: u32,
    pub tick: u32,
    pub source: u32,
}
#[derive(Clone, Default)]
pub(crate) struct Timeline {
    pub tick: Option<u32>,
    generation: u32,
    ordinal: u32,
    pub events: VecDeque<Event>,
    pub duplicates: u64,
    pub evictions: u64,
    pub peak: usize,
    last_present: Option<f32>,
    pub first_after: f32,
}
impl Timeline {
    pub fn reset(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..default()
        };
    }
    pub fn restored(&mut self) {
        self.last_present = self.tick.map(|t| seconds(t, 1.0));
        self.first_after = f32::INFINITY;
    }
    pub fn present(&mut self, now: f32) {
        if self.last_present == Some(now) {
            return;
        }
        self.first_after = self.last_present.unwrap_or(now - 0.05);
        self.last_present = Some(now);
    }
    pub fn accept(&mut self, tick: u32) -> bool {
        if self.tick == Some(tick) {
            self.duplicates = self.duplicates.saturating_add(1);
            return false;
        }
        self.tick = Some(tick);
        self.ordinal = 0;
        self.events.retain(|e| seconds(tick, 0.0) - e.born < 12.0);
        true
    }
    pub fn evict(&mut self, n: usize) {
        self.evictions = self.evictions.saturating_add(n as u64);
    }
    pub fn push(&mut self, kind: Kind, source: u32, at: Vec3, axis: Vec3, radius: f32, born: f32) {
        if self.events.len() == 128 {
            self.events.pop_front();
            self.evict(1);
        }
        let tick = self.tick.unwrap_or_default();
        let seed = self.generation.rotate_left(11)
            ^ tick.wrapping_mul(0x9e3779b9)
            ^ source.rotate_left(7)
            ^ self.ordinal.rotate_left(17)
            ^ kind as u32;
        self.ordinal = self.ordinal.wrapping_add(1);
        self.events.push_back(Event {
            kind,
            at,
            axis,
            radius,
            seed,
            born,
            tick,
            source,
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeline_capture_restore_and_skimming_priority() {
        let sim = BlastRange::with_layout(config(false, false), effects_battle_layout()).unwrap();
        let mut fx = Effects::default();
        fx.before(&sim);
        fx.capture(&sim);
        for i in 0..6 {
            fx.timeline
                .push(Kind::Muzzle, 0, Vec3::X * (i as f32), Vec3::Y, 1.0, 0.0);
        }
        let saved = fx.clone();
        let snapshot = fx.replay_particles();
        fx.clear();
        fx.restore_replay(saved);
        fx.capture(&sim);
        assert_eq!(fx.replay_particles(), snapshot);
        assert_eq!(fx.timeline.duplicates, 1);
        for n in [0, 1, 23, 24] {
            let mut params = render::gas::GasParams::default();
            let count = projectiles::skimming_lights(&sim, &fx.timeline, &mut params, n, 1.0);
            assert_eq!(count, (24 - n).min(4));
            assert!(params.energy_sources[..n].iter().all(|e| e.weapon.x == 0.0));
            for light in &params.energy_sources[n..n + count] {
                assert_eq!(light.weapon.x, 4.0);
                assert_eq!(light.beam, Vec4::ZERO);
            }
        }
    }

    #[test]
    fn timeline_fps_pause_step_seek_and_restore() {
        for fps in [60, 120, 200] {
            let mut t = Timeline::default();
            for frame in 0..fps {
                let tick = 1 + frame * 20 / fps;
                if t.accept(tick) {
                    t.push(
                        Kind::Blast,
                        0,
                        Vec3::ZERO,
                        Vec3::Y,
                        10.0,
                        seconds(tick, 0.0),
                    );
                }
                let now = seconds(tick, (frame * 20 % fps) as f32 / fps as f32);
                t.present(now);
                let before = t.first_after;
                t.present(now);
                assert_eq!(t.first_after, before);
            }
            assert_eq!(t.events.len(), 20);
            assert_eq!(t.duplicates, u64::from(fps - 20));
            let mut replay = t.clone();
            replay.restored();
            assert!(!replay.accept(20));
            assert!(replay.accept(21));
            assert!((seconds(21, 0.39) - seconds(20, 0.39) - 0.05).abs() < 1e-6);
            replay.reset();
            assert!(replay.accept(2));
            assert!(replay.events.is_empty());
        }
    }
    #[test]
    fn timeline_saturation_retains_fresh_impact() {
        for count in [CAP - 1, CAP, 2 * CAP] {
            let mut fx = Effects::default();
            for _ in 0..count {
                fx.add(Vec3::ZERO, Vec3::ZERO, 0., 10., 1., true);
            }
            for i in 0..150 {
                fx.destruction(Vec3::X * i as f32, 0.5, Vec3::Z, 1.0);
            }
            fx.shell_burst(Vec3::Y, 1., 2300, 32);
            assert_eq!(fx.particles.len(), CAP);
            assert_eq!(fx.timeline.peak, CAP);
            assert!(fx.timeline.evictions > 0);
            assert_eq!(fx.timeline.events.len(), 128);
            assert!(fx.particles[CAP - BURST_PARTICLES].burst_flash);
        }
    }
}

/// Optional capture driver. The ordinary --shots sequence keeps its original
/// labels and timing unless a combat witness has been explicitly selected.
#[derive(Default)]
pub(crate) struct Showcase {
    first: Option<u32>,
    ready: bool,
    aim: bool,
    heavy: bool,
}
impl Showcase {
    pub fn stage(&mut self, mode: &str, fx: &Effects, scene: &Scene) -> Option<&'static str> {
        let tick = scene.sim.tick;
        let has = |kind| {
            fx.timeline
                .events
                .iter()
                .rev()
                .take_while(|e| e.tick == tick)
                .any(|e| e.kind == kind)
        };
        if mode == "march" {
            let dust = fx
                .particles
                .iter()
                .filter(|p| matches!(p.motion, Motion::Track))
                .count();
            if dust >= 4
                && fx
                    .particles
                    .iter()
                    .any(|p| matches!(p.motion, Motion::Vortex(_)))
            {
                self.first.get_or_insert(tick);
            }
            return match tick.checked_sub(self.first?)? {
                6 => Some("march"),
                18 => Some("patrol"),
                _ => None,
            };
        }
        if mode == "water" {
            if has(Kind::Splash) {
                self.first.get_or_insert(tick);
            }
            return match tick.checked_sub(self.first?)? {
                3 => Some("splash"),
                8 => Some("column"),
                15 => Some("ripples"),
                _ => None,
            };
        }
        if has(Kind::Blast) {
            self.first.get_or_insert(tick);
        }
        if !self.ready && has(Kind::Muzzle) {
            self.ready = true;
            return Some("00-ready");
        }
        if !self.aim && self.ready && !scene.sim.battle.rounds.is_empty() {
            self.aim = true;
            return Some("01-aim");
        }
        if !self.heavy
            && has(Kind::Muzzle)
            && scene
                .sim
                .battle
                .rounds
                .iter()
                .any(|r| r.weapon == BattleWeapon::Siege)
        {
            self.heavy = true;
            return Some("01-heavy");
        }
        match tick.checked_sub(self.first?)? {
            0 => Some("02-flight"),
            2 => Some("03-contact"),
            6 => Some(if mode == "pilot" {
                "pilot"
            } else {
                "04-exchange"
            }),
            14 => Some("05-dust"),
            39 => Some("06-smoke"),
            159 => Some("07-embers"),
            _ => None,
        }
    }
}
