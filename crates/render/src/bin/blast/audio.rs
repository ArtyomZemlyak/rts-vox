//! Phase 18: AAA Read-Only Audio System.
//!
//! Strictly read-only observer of `Scene` / `sim-core` / `fire::Effects` / UI state:
//! ZERO writes to simulation state, ZERO new external crates (uses Bevy 0.19.1 built-in
//! `bevy_audio` + `wav` + `vorbis`), and clean headless/capture/profile-background suppression.
//!
//! Architecture:
//! - `synth.rs`: deterministic 44.1 kHz 16-bit mono procedural studio SFX bank (`< 15 ms` startup)
//!   with optional `assets/packs/audio_sfx.vpak` override hook.
//! - `VoicePool`: bounded `MAX_ACTIVE_VOICES = 48` priority pool with 5 tiers
//!   (`UiAlert > Superweapon > Weapons > Impacts > Debris`), spatial/temporal dedup
//!   (`8.0 m` / `60 ms`), focus-based 3D distance attenuation, deterministic `±4%` pitch jitter,
//!   and polyphony headroom scaling.

#[path = "audio/synth.rs"]
pub(super) mod synth;

use super::*;
use bevy::audio::{AudioPlayer, AudioSink, AudioSinkPlayback, AudioSource, PlaybackSettings, Volume};
use fire::timeline::Kind as TimelineKind;
use sim_core::blast::battle::{Order as BattleOrder, Weapon as BattleWeapon};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use synth::SfxKind;

/// Hard voice cap across all simultaneous SFX voices.
pub const MAX_ACTIVE_VOICES: usize = 48;
/// World coordinate scale: `10` world units = `1.0` metre (`10_000` units = `1 km`).
pub const WORLD_UNITS_PER_METRE: f32 = 10.0;
/// Spatial deduplication radius in metres per SFX category.
pub const DEDUP_RADIUS_METRES: f32 = 8.0;
/// Spatial deduplication radius in world units (`80.0`).
pub const DEDUP_RADIUS_WORLD: f32 = DEDUP_RADIUS_METRES * WORLD_UNITS_PER_METRE;
/// Temporal deduplication window in seconds (`60 ms`).
pub const DEDUP_WINDOW_SECS: f32 = 0.060;
/// Deterministic pitch jitter amplitude (`±4%` -> `[0.96, 1.04]`).
pub const PITCH_JITTER_FRAC: f32 = 0.04;
/// Minimum audible attenuated gain; quieter distant sources are culled before taking a slot.
const MIN_AUDIBLE_GAIN: f32 = 0.015;
/// UI debounce window per identical UI sound so rapid clicks stay crisp.
const UI_DEBOUNCE_SECS: f32 = 0.025;
/// Voxel material IDs for woodland foliage and tree trunks (`fragments.rs:211-214`).
const MAT_FOLIAGE: usize = 4;
const MAT_WOOD: usize = 5;

/// Five-tier priority ordering: `UiAlert > Superweapon > Weapons > Impacts > Debris`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// P4 (lowest): debris, structural collapse, tree crush, water splash, ambient.
    Debris = 0,
    /// P3: kinetic armor/concrete impacts, shield deflect & collapse.
    Impacts = 1,
    /// P2: tank cannon, artillery, energy railgun, autocannon, laser.
    Weapons = 2,
    /// P1: nuclear detonation & annihilation plasma.
    Superweapon = 3,
    /// P0 (highest): UI clicks, order confirms, construction complete, errors/alerts.
    UiAlert = 4,
}

impl SfxKind {
    #[inline]
    pub const fn priority(self) -> Priority {
        match self {
            Self::UiClick | Self::UiConfirm | Self::BuildComplete | Self::UiError => {
                Priority::UiAlert
            }
            Self::NuclearDetonation | Self::AnnihilationPlasma => Priority::Superweapon,
            Self::TankCannon
            | Self::ArtilleryThump
            | Self::EnergyRailgun
            | Self::AutocannonBurst
            | Self::LaserBeam => Priority::Weapons,
            Self::KineticImpact | Self::ShieldDeflect | Self::ShieldCollapse => Priority::Impacts,
            Self::StructuralCollapse
            | Self::TreeFall
            | Self::WaterSplash
            | Self::AmbientWind
            | Self::RailWheelClack
            | Self::RailHorn
            | Self::RailBrakeHiss
            | Self::RailCouplerClank => Priority::Debris,
        }
    }

    /// Reference and maximum audible distances in world units (`10 u = 1 m`).
    #[inline]
    const fn distance_range(self) -> (f32, f32) {
        match self {
            Self::NuclearDetonation => (420.0, 3200.0),
            Self::AnnihilationPlasma => (340.0, 2400.0),
            Self::ArtilleryThump => (240.0, 1800.0),
            Self::TankCannon | Self::EnergyRailgun | Self::RailHorn => (190.0, 1450.0),
            Self::ShieldCollapse | Self::StructuralCollapse => (170.0, 1250.0),
            Self::KineticImpact
            | Self::ShieldDeflect
            | Self::AutocannonBurst
            | Self::LaserBeam
            | Self::RailBrakeHiss
            | Self::RailCouplerClank => (140.0, 1050.0),
            Self::TreeFall | Self::WaterSplash | Self::RailWheelClack => (125.0, 900.0),
            Self::UiClick
            | Self::UiConfirm
            | Self::BuildComplete
            | Self::UiError
            | Self::AmbientWind => (1.0, f32::INFINITY),
        }
    }
}

/// Runtime audio configuration injected from CLI flags (`--mute`, `--capture`, `--profile-background`, etc.).
#[derive(Resource, Clone, Copy, Debug)]
pub(super) struct AudioConfig {
    /// True in `--capture`, `--shots`, `--profile`, `--profile-background` modes:
    /// emits zero voices, spawns zero audio entities, never opens audio hardware.
    pub headless_silent: bool,
    /// User mute state (`--mute` CLI flag or toggled via `Ctrl+M` / `M` / `AudioVolumeMute`).
    pub muted: bool,
    /// Master linear gain (`0.0..=1.0`).
    pub master_volume: f32,
}

impl AudioConfig {
    pub const fn new(headless_silent: bool, muted: bool) -> Self {
        Self {
            headless_silent,
            muted,
            master_volume: 0.85,
        }
    }
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self::new(false, false)
    }
}

/// Startup-synthesized `AudioSource` handles indexed by `SfxKind::index()`.
#[derive(Resource)]
struct SfxBank {
    handles: [Handle<AudioSource>; SfxKind::COUNT],
}

/// Marker component for pooled one-shot world combat/destruction voices.
#[derive(Component)]
struct WorldSfxVoice;

/// Marker component for UI voices (kept active when simulation is paused).
#[derive(Component)]
struct UiSfxVoice;

/// Marker component for the continuous low-volume ambient wind bed.
#[derive(Component)]
struct AmbientBedVoice;

/// Marker component for the continuous speed-modulated train wheel-clack loop.
#[derive(Component)]
struct RailLoopVoice;

/// A candidate playback request evaluated by `VoicePool`.
#[derive(Clone, Copy, Debug)]
pub struct PlayRequest {
    pub kind: SfxKind,
    /// World coordinates (`None` for non-positional UI/ambient sounds).
    pub pos: Option<Vec3>,
    /// Deterministic seed for `±4%` pitch variation.
    pub seed: u32,
    /// Optional per-event intensity scale (`0.2..=1.5`, default `1.0`).
    pub intensity: f32,
}

impl PlayRequest {
    #[inline]
    pub const fn world(kind: SfxKind, pos: Vec3, seed: u32) -> Self {
        Self {
            kind,
            pos: Some(pos),
            seed,
            intensity: 1.0,
        }
    }

    #[inline]
    pub const fn ui(kind: SfxKind, seed: u32) -> Self {
        Self {
            kind,
            pos: None,
            seed,
            intensity: 1.0,
        }
    }
}

/// Active voice slot tracked by `VoicePool`.
#[derive(Clone, Copy, Debug)]
pub struct ActiveVoice {
    pub id: u64,
    pub entity: Option<Entity>,
    pub priority: Priority,
    pub started_at: f32,
    pub expires_at: f32,
    pub gain: f32,
    pub is_world: bool,
}

#[derive(Clone, Copy, Debug)]
struct DedupEntry {
    kind: SfxKind,
    pos: Option<Vec3>,
    time: f32,
}

/// Outcome of submitting a `PlayRequest` to `VoicePool`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdmitDecision {
    pub voice_id: u64,
    pub gain: f32,
    pub speed: f32,
    /// If the pool was saturated (`MAX_ACTIVE_VOICES`), the evicted voice's `(id, entity)`.
    pub stolen: Option<(u64, Option<Entity>)>,
}

/// Deterministic 3D distance attenuation from battlefield focus (works identically in ortho and pilot views).
pub fn distance_attenuation(kind: SfxKind, pos: Vec3, focus: Vec3, ortho_height: f32) -> f32 {
    if kind.is_ui() || kind == SfxKind::AmbientWind {
        return 1.0;
    }
    let (base_ref, base_max) = kind.distance_range();
    let zoom_scale = (ortho_height / 240.0).clamp(1.0, 2.5);
    let ref_dist = base_ref * zoom_scale;
    let max_dist = base_max * zoom_scale;
    let dist = pos.distance(focus);
    if !dist.is_finite() || dist >= max_dist {
        return 0.0;
    }
    let rolloff = 1.0 / (1.0 + (dist / ref_dist).powf(1.35));
    let ratio = (dist / max_dist).clamp(0.0, 1.0);
    let edge = 1.0 - ratio * ratio;
    (rolloff * edge).clamp(0.0, 1.0)
}

/// Deterministic pitch multiplier in `[1.0 - PITCH_JITTER_FRAC, 1.0 + PITCH_JITTER_FRAC]` (`±4%`).
#[inline]
pub fn pitch_jitter(kind: SfxKind, seed: u32) -> f32 {
    if kind.is_ui() || kind.is_looping() {
        return 1.0;
    }
    let mut h = seed ^ ((kind.index() as u32).wrapping_mul(0x9e37_79b9));
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    let unit = (h as f32 / u32::MAX as f32) * 2.0 - 1.0; // [-1.0, 1.0]
    1.0 + unit * PITCH_JITTER_FRAC
}

/// Pure, ECS-decoupled 48-voice priority pool with spatial/temporal dedup and pause/mute gating.
#[derive(Resource, Default)]
pub struct VoicePool {
    voices: Vec<ActiveVoice>,
    pending_expired: Vec<Entity>,
    dedup: VecDeque<DedupEntry>,
    next_id: u64,
    pub total_admitted: u64,
    pub total_deduped: u64,
    pub total_stolen: u64,
    pub total_culled: u64,
}

impl VoicePool {
    #[cfg(test)]
    pub fn active_voices(&self) -> &[ActiveVoice] {
        &self.voices
    }

    #[cfg(test)]
    pub fn active_count(&self) -> usize {
        self.voices.len()
    }

    pub fn active_world_count(&self) -> usize {
        self.voices.iter().filter(|v| v.is_world).count()
    }

    fn expire_slots(&mut self, now: f32) {
        let pending = &mut self.pending_expired;
        self.voices.retain(|v| {
            if now < v.expires_at {
                true
            } else {
                if let Some(e) = v.entity {
                    pending.push(e);
                }
                false
            }
        });
        while let Some(front) = self.dedup.front() {
            if now - front.time > DEDUP_WINDOW_SECS {
                self.dedup.pop_front();
            } else {
                break;
            }
        }
    }

    /// Expire finished voices and stale dedup entries at time `now` (seconds).
    /// Returns any ECS `Entity` handles owned by expired slots so the caller can stop/despawn them.
    pub fn prune(&mut self, now: f32) -> Vec<Entity> {
        self.expire_slots(now);
        std::mem::take(&mut self.pending_expired)
    }

    /// Remove a voice entry whose ECS entity already finished and despawned.
    pub fn retain_entities<F: Fn(Entity) -> bool>(&mut self, is_alive: F) {
        self.voices
            .retain(|v| v.entity.map_or(true, |e| is_alive(e)));
        self.pending_expired.retain(|&e| is_alive(e));
    }

    /// Attach the spawned Bevy `Entity` to a freshly admitted voice slot.
    pub fn bind_entity(&mut self, voice_id: u64, entity: Entity) {
        if let Some(slot) = self.voices.iter_mut().find(|v| v.id == voice_id) {
            slot.entity = Some(entity);
        }
    }

    /// Silence and remove all active world combat voices (e.g. on pause or scene reset).
    /// Returns evicted ECS entities so the caller can stop/despawn them immediately.
    pub fn silence_world(&mut self) -> Vec<Entity> {
        let mut removed = Vec::new();
        self.voices.retain(|v| {
            if v.is_world {
                if let Some(e) = v.entity {
                    removed.push(e);
                }
                false
            } else {
                true
            }
        });
        self.dedup.retain(|d| d.pos.is_none());
        removed
    }

    /// Silence and remove ALL active voices (world + UI), e.g. on mute.
    pub fn silence_all(&mut self) -> Vec<Entity> {
        let mut removed = std::mem::take(&mut self.pending_expired);
        removed.extend(self.voices.iter().filter_map(|v| v.entity));
        self.voices.clear();
        self.dedup.clear();
        removed
    }

    /// Evaluate and admit a playback request under the 48-voice priority pool,
    /// spatial/temporal deduplication, 3D distance attenuation, and pause/mute/headless gates.
    pub fn admit(
        &mut self,
        req: PlayRequest,
        now: f32,
        focus: Vec3,
        ortho_height: f32,
        paused: bool,
        muted: bool,
        headless_silent: bool,
        master_volume: f32,
    ) -> Option<AdmitDecision> {
        if headless_silent || muted || master_volume <= 0.0 {
            return None;
        }
        let is_world = !req.kind.is_ui();
        if paused && is_world {
            return None;
        }

        self.expire_slots(now);

        // 1. Spatial / temporal deduplication
        if let Some(pos) = req.pos {
            let r2 = DEDUP_RADIUS_WORLD * DEDUP_RADIUS_WORLD;
            let duplicate = self.dedup.iter().any(|d| {
                d.kind == req.kind
                    && (now - d.time) < DEDUP_WINDOW_SECS
                    && d.pos
                        .is_some_and(|dp| dp.distance_squared(pos) < r2)
            });
            if duplicate {
                self.total_deduped = self.total_deduped.saturating_add(1);
                return None;
            }
        } else {
            let duplicate = self
                .dedup
                .iter()
                .any(|d| d.kind == req.kind && d.pos.is_none() && (now - d.time) < UI_DEBOUNCE_SECS);
            if duplicate {
                self.total_deduped = self.total_deduped.saturating_add(1);
                return None;
            }
        }

        // 2. 3D distance attenuation from battlefield focus
        let atten = match req.pos {
            Some(pos) => distance_attenuation(req.kind, pos, focus, ortho_height),
            None => 1.0,
        };
        let raw_gain = req.kind.base_gain() * req.intensity.clamp(0.2, 1.5) * atten;
        if raw_gain < MIN_AUDIBLE_GAIN {
            self.total_culled = self.total_culled.saturating_add(1);
            return None;
        }

        // Soft polyphony headroom scaling so dense 24-48 voice volleys never clip.
        let world_voices = self.active_world_count();
        let poly_scale = if is_world && world_voices > 8 {
            1.0 / (1.0 + 0.045 * (world_voices - 8) as f32).sqrt()
        } else {
            1.0
        };
        let final_gain = (raw_gain * poly_scale * master_volume).clamp(0.0, 1.0);
        if final_gain < MIN_AUDIBLE_GAIN * 0.5 {
            self.total_culled = self.total_culled.saturating_add(1);
            return None;
        }

        let priority = req.kind.priority();

        // 3. 48-voice cap & priority stealing
        let mut stolen = None;
        if self.voices.len() >= MAX_ACTIVE_VOICES {
            // Prefer strictly lower priority (lowest priority -> quietest gain -> oldest).
            let mut victim: Option<usize> = None;
            for (idx, v) in self.voices.iter().enumerate() {
                if v.priority < priority {
                    victim = match victim {
                        None => Some(idx),
                        Some(best) => {
                            let b = &self.voices[best];
                            let better = (v.priority < b.priority)
                                || (v.priority == b.priority && v.gain + 1e-4 < b.gain)
                                || (v.priority == b.priority
                                    && (v.gain - b.gain).abs() <= 1e-4
                                    && v.started_at < b.started_at);
                            if better { Some(idx) } else { Some(best) }
                        }
                    };
                }
            }
            // If all slots are >= our priority, allow stealing same-priority oldest/quietest
            // for Weapons, Superweapon, or UiAlert (never steal a strictly higher priority!).
            if victim.is_none() && priority >= Priority::Weapons {
                for (idx, v) in self.voices.iter().enumerate() {
                    if v.priority == priority {
                        victim = match victim {
                            None => Some(idx),
                            Some(best) => {
                                let b = &self.voices[best];
                                let better = (v.started_at < b.started_at)
                                    || ((v.started_at - b.started_at).abs() <= 1e-4
                                        && v.gain < b.gain);
                                if better { Some(idx) } else { Some(best) }
                            }
                        };
                    }
                }
            }
            let Some(victim_idx) = victim else {
                self.total_culled = self.total_culled.saturating_add(1);
                return None;
            };
            let evicted = self.voices.swap_remove(victim_idx);
            self.total_stolen = self.total_stolen.saturating_add(1);
            stolen = Some((evicted.id, evicted.entity));
        }

        let speed = pitch_jitter(req.kind, req.seed);
        let duration = req.kind.duration_secs() / speed.max(0.5);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let voice_id = self.next_id;

        self.voices.push(ActiveVoice {
            id: voice_id,
            entity: None,
            priority,
            started_at: now,
            expires_at: now + duration,
            gain: final_gain,
            is_world,
        });
        self.dedup.push_back(DedupEntry {
            kind: req.kind,
            pos: req.pos,
            time: now,
        });
        if self.dedup.len() > 256 {
            self.dedup.pop_front();
        }
        self.total_admitted = self.total_admitted.saturating_add(1);

        Some(AdmitDecision {
            voice_id,
            gain: final_gain,
            speed,
            stolen,
        })
    }
}

/// Strictly read-only observation cursors tracking already-heard simulation & UI events.
#[derive(Resource, Default)]
struct AudioObserver {
    generation: Option<u64>,
    last_tick: Option<u32>,
    seen_timeline_seeds: VecDeque<(u32, u32)>,
    seen_bodies: BTreeSet<u64>,
    prev_wood_removed: usize,
    prev_impact_tick: u32,
    prev_selected_units: Vec<usize>,
    prev_selected_orders: Vec<(usize, BattleOrder, Option<[i32; 2]>)>,
    prev_under_construction: Vec<bool>,
    prev_allied_alive: Vec<bool>,
    prev_notice: String,
    ambient_entity: Option<Entity>,
    rail_loop_entity: Option<Entity>,
    prev_train_speeds: BTreeMap<u16, i32>,
    prev_train_cars: BTreeMap<u16, usize>,
    prev_train_states: BTreeMap<u16, sim_core::blast::rail::TrainState>,
    prev_train_braking: BTreeMap<u16, bool>,
    last_horn_tick: BTreeMap<u16, u32>,
    clock_secs: f32,
    ui_serial: u32,
    /// Prevent spamming build/birth chimes on the very first observed frame.
    primed: bool,
}

impl AudioObserver {
    fn reset_for_generation(&mut self, generation: u64, sim: &BlastRange) {
        self.generation = Some(generation);
        self.last_tick = Some(sim.tick);
        self.seen_timeline_seeds.clear();
        self.seen_bodies = sim.bodies.list.iter().map(|b| b.id).collect();
        self.prev_wood_removed = sim.removed_materials[MAT_FOLIAGE] + sim.removed_materials[MAT_WOOD];
        self.prev_impact_tick = sim.impact_tick;
        self.prev_under_construction = (0..sim.units.len())
            .map(|id| sim.unit_under_construction(id))
            .collect();
        self.prev_allied_alive = sim
            .units
            .iter()
            .enumerate()
            .map(|(id, u)| u.status.alive && sim.allied(id))
            .collect();
        self.prev_train_speeds.clear();
        self.prev_train_cars.clear();
        self.prev_train_states.clear();
        self.prev_train_braking.clear();
        self.last_horn_tick.clear();
        self.primed = true;
    }

    fn record_timeline_event(&mut self, tick: u32, seed: u32) -> bool {
        let key = (tick, seed);
        if self.seen_timeline_seeds.contains(&key) {
            return false;
        }
        self.seen_timeline_seeds.push_back(key);
        if self.seen_timeline_seeds.len() > 256 {
            self.seen_timeline_seeds.pop_front();
        }
        true
    }
}

/// Map a battle weapon muzzle launch to its SFX clip.
fn weapon_muzzle_sfx(weapon: Option<BattleWeapon>, energy: bool, anni: bool, delivery: Delivery) -> SfxKind {
    match weapon {
        Some(BattleWeapon::Nuclear) => SfxKind::ArtilleryThump,
        Some(BattleWeapon::Annihilation) => SfxKind::AnnihilationPlasma,
        Some(BattleWeapon::Energy | BattleWeapon::Lightning) => SfxKind::EnergyRailgun,
        Some(BattleWeapon::Siege) => SfxKind::ArtilleryThump,
        Some(BattleWeapon::Blast | BattleWeapon::Kinetic) => SfxKind::TankCannon,
        Some(BattleWeapon::MachineGun | BattleWeapon::Canister | BattleWeapon::Flame) => SfxKind::AutocannonBurst,
        Some(BattleWeapon::Laser) => SfxKind::LaserBeam,
        None => {
            if anni {
                SfxKind::AnnihilationPlasma
            } else if energy {
                SfxKind::EnergyRailgun
            } else {
                match delivery {
                    Delivery::MachineGun => SfxKind::AutocannonBurst,
                    Delivery::Laser => SfxKind::LaserBeam,
                    Delivery::Kinetic => SfxKind::TankCannon,
                    Delivery::Flame => SfxKind::AutocannonBurst,
                    Delivery::Blast => SfxKind::TankCannon,
                }
            }
        }
    }
}

/// Map a battle impact to its SFX clip.
fn weapon_impact_sfx(weapon: BattleWeapon) -> SfxKind {
    match weapon {
        BattleWeapon::Nuclear => SfxKind::NuclearDetonation,
        BattleWeapon::Annihilation => SfxKind::AnnihilationPlasma,
        BattleWeapon::Energy | BattleWeapon::Lightning => SfxKind::EnergyRailgun,
        BattleWeapon::Siege => SfxKind::ArtilleryThump,
        BattleWeapon::Blast | BattleWeapon::Kinetic => SfxKind::KineticImpact,
        BattleWeapon::MachineGun | BattleWeapon::Canister | BattleWeapon::Flame => SfxKind::AutocannonBurst,
        BattleWeapon::Laser => SfxKind::LaserBeam,
    }
}

fn is_error_notice(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "не хват",
        "недостат",
        "нельзя",
        "недоступ",
        "пуста",
        "отклон",
        "занят",
        "нет ",
        "rejected",
        "error",
        "fail",
        "insufficient",
        "exhausted",
        "limit",
        "невозм",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

#[inline]
fn fx_point(p: [fx::Fx; 3]) -> Vec3 {
    Vec3::new(
        p[0].to_f64_lossy() as f32,
        p[1].to_f64_lossy() as f32,
        p[2].to_f64_lossy() as f32,
    )
}

#[inline]
fn i32_point(p: [i32; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

/// Pure ambient-bed target gain: active ONLY in live unpaused interactive play.
pub fn ambient_target_gain(
    paused: bool,
    in_session: bool,
    muted: bool,
    headless_silent: bool,
    master_volume: f32,
    ortho_height: f32,
) -> f32 {
    if headless_silent || muted || paused || !in_session || master_volume <= 0.0 {
        return 0.0;
    }
    // Gently swell wind ambience when zoomed high above the battlefield.
    let altitude_factor = (0.78 + (ortho_height / 900.0).clamp(0.0, 0.52)).clamp(0.75, 1.30);
    (SfxKind::AmbientWind.base_gain() * altitude_factor * master_volume).clamp(0.0, 0.12)
}

/// Startup system: synthesize the full procedural studio SFX bank into Bevy `Assets<AudioSource>`.
/// Skipped gracefully if `headless_silent` or `Assets<AudioSource>` is absent.
fn setup_bank(
    mut commands: Commands,
    cfg: Res<AudioConfig>,
    audio_assets: Option<ResMut<Assets<AudioSource>>>,
) {
    if cfg.headless_silent {
        return;
    }
    let Some(mut assets) = audio_assets else {
        return;
    };
    let wavs = synth::build_wav_bank();
    let handles = std::array::from_fn(|i| {
        assets.add(AudioSource {
            bytes: Arc::clone(&wavs[i]),
        })
    });
    commands.insert_resource(SfxBank { handles });
}

/// Mute toggle hotkey (`Ctrl+M`, `AudioVolumeMute`, or bare `M` when not consumed by battle `MoveOrder`).
/// Runs after `panel::actions` so battle mode's `M` (MoveOrder) always takes precedence.
pub(super) fn toggle_mute_input(
    keys: Res<ButtonInput<KeyCode>>,
    scene: Res<Scene>,
    mut cfg: ResMut<AudioConfig>,
) {
    if cfg.headless_silent {
        return;
    }
    let ctrl = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    let media_mute = keys.just_pressed(KeyCode::AudioVolumeMute);
    let ctrl_m = ctrl && !alt && keys.just_pressed(KeyCode::KeyM);
    let bare_m = !ctrl && !alt && !scene.sim.battle_mode() && keys.just_pressed(KeyCode::KeyM);
    if media_mute || ctrl_m || bare_m {
        cfg.muted = !cfg.muted;
    }
}

/// Read-only observer + 48-voice dispatcher + ambient wind lifecycle.
#[allow(clippy::too_many_arguments)]
fn observe_and_play(
    mut commands: Commands,
    time: Res<Time>,
    cfg: Res<AudioConfig>,
    scene: Res<Scene>,
    fx: Res<fire::Effects>,
    impulse: Option<Res<camera_impulse::ImpulseState>>,
    workshop: Option<Res<workbench::Workshop>>,
    menu: Option<Res<frontend::Menu>>,
    bank: Option<Res<SfxBank>>,
    mut pool: ResMut<VoicePool>,
    mut obs: ResMut<AudioObserver>,
    ui_clicks: Query<&Interaction, Changed<Interaction>>,
    live_world_voices: Query<
        (Entity, Option<&AudioSink>),
        (
            With<WorldSfxVoice>,
            Without<UiSfxVoice>,
            Without<AmbientBedVoice>,
            Without<RailLoopVoice>,
        ),
    >,
    live_ui_voices: Query<
        (Entity, Option<&AudioSink>),
        (
            With<UiSfxVoice>,
            Without<WorldSfxVoice>,
            Without<AmbientBedVoice>,
            Without<RailLoopVoice>,
        ),
    >,
    mut ambient_sinks: Query<
        (Entity, Option<&mut AudioSink>),
        (
            With<AmbientBedVoice>,
            Without<WorldSfxVoice>,
            Without<UiSfxVoice>,
            Without<RailLoopVoice>,
        ),
    >,
    mut rail_loop_sinks: Query<
        (Entity, Option<&mut AudioSink>),
        (
            With<RailLoopVoice>,
            Without<WorldSfxVoice>,
            Without<UiSfxVoice>,
            Without<AmbientBedVoice>,
        ),
    >,
) {
    let dt = time.delta_secs().clamp(0.0, 0.25);
    obs.clock_secs += dt;
    let now = obs.clock_secs;

    // 1. Hard headless/mute gate: silence & sweep every live ECS voice immediately.
    if cfg.headless_silent || cfg.muted {
        let _ = pool.silence_all();
        for (e, sink) in &live_world_voices {
            if let Some(s) = sink {
                s.stop();
            }
            commands.entity(e).despawn();
        }
        for (e, sink) in &live_ui_voices {
            if let Some(s) = sink {
                s.stop();
            }
            commands.entity(e).despawn();
        }
        obs.ambient_entity = None;
        for (ae, sink) in &mut ambient_sinks {
            if let Some(s) = sink {
                s.stop();
            }
            commands.entity(ae).despawn();
        }
        obs.rail_loop_entity = None;
        for (re, sink) in &mut rail_loop_sinks {
            if let Some(s) = sink {
                s.stop();
            }
            commands.entity(re).despawn();
        }
        return;
    }

    // 2. Reconcile pooled entity handles with live ECS entities and collect expired slots.
    pool.retain_entities(|e| live_world_voices.contains(e) || live_ui_voices.contains(e));
    let expired = pool.prune(now);

    let in_session = frontend::in_session(menu);
    let world_silent = scene.paused || !in_session;

    // 3. Reset observer cursors cleanly on scene reset / replay seek.
    let sim = &scene.sim;
    let generation_changed = obs.generation != Some(scene.generation);
    let tick_rewound = obs.last_tick.is_some_and(|prev| sim.tick < prev);
    let reset_world = !obs.primed || generation_changed || tick_rewound;
    if reset_world {
        obs.reset_for_generation(scene.generation, sim);
    }

    // 4. Pause/menu/reset sweep + expired voice cleanup (despawns each entity at most once).
    //    Stopping and despawning expired slots eliminates both the no-device ECS entity leak
    //    (AudioOutput.stream == None) and any post-expires_at / custom-duration tail escape.
    if reset_world || world_silent {
        let _ = pool.silence_world();
        for (e, sink) in &live_world_voices {
            if let Some(s) = sink {
                s.stop();
            }
            commands.entity(e).despawn();
        }
        for e in expired {
            if let Ok((_, sink)) = live_ui_voices.get(e) {
                if let Some(s) = sink {
                    s.stop();
                }
                commands.entity(e).despawn();
            }
        }
    } else {
        for e in expired {
            if let Ok((_, sink)) = live_world_voices.get(e) {
                if let Some(s) = sink {
                    s.stop();
                }
                commands.entity(e).despawn();
            } else if let Ok((_, sink)) = live_ui_voices.get(e) {
                if let Some(s) = sink {
                    s.stop();
                }
                commands.entity(e).despawn();
            }
        }
    }

    let (focus, ortho_height) = impulse
        .as_deref()
        .map(|s| (s.focus, s.ortho_height.max(120.0)))
        .unwrap_or((Vec3::ZERO, 240.0));

    // 5. Ambient wind bed lifecycle (active ONLY in live unpaused interactive play).
    let target_ambient = ambient_target_gain(
        scene.paused,
        in_session,
        cfg.muted,
        cfg.headless_silent,
        cfg.master_volume,
        ortho_height,
    );
    if target_ambient > 0.0 {
        if let Some(ae) = obs.ambient_entity {
            if let Ok((_, sink)) = ambient_sinks.get_mut(ae) {
                if let Some(mut s) = sink {
                    s.set_volume(Volume::Linear(target_ambient));
                    if s.is_paused() {
                        s.play();
                    }
                }
            } else {
                obs.ambient_entity = None;
            }
        }
        if obs.ambient_entity.is_none() {
            if let Some(ref b) = bank {
                let entity = commands
                    .spawn((
                        AmbientBedVoice,
                        AudioPlayer::new(b.handles[SfxKind::AmbientWind.index()].clone()),
                        PlaybackSettings::LOOP.with_volume(Volume::Linear(target_ambient)),
                    ))
                    .id();
                obs.ambient_entity = Some(entity);
            }
        }
    } else {
        obs.ambient_entity = None;
        for (ae, sink) in &mut ambient_sinks {
            if let Some(s) = sink {
                s.stop();
            }
            commands.entity(ae).despawn();
        }
    }

    // 5b. Continuous speed-modulated rail wheel-clack loop (zero sim mutation).
    let (rail_loop_gain, rail_loop_speed) = if !world_silent && !cfg.muted && !cfg.headless_silent {
        let mut best_gain = 0.0f32;
        let mut best_speed = 1.0f32;
        let consider_train = |pos: Vec3, speed_cells_s: f32, best_g: &mut f32, best_s: &mut f32| {
            if speed_cells_s <= 4.0 {
                return;
            }
            let atten = distance_attenuation(SfxKind::RailWheelClack, pos, focus, ortho_height);
            let vel_scale = ((speed_cells_s - 4.0) / 80.0).clamp(0.15, 1.0);
            let gain = SfxKind::RailWheelClack.base_gain() * atten * vel_scale * cfg.master_volume;
            if gain > *best_g {
                *best_g = gain;
                *best_s = (0.65 + speed_cells_s / 140.0).clamp(0.65, 1.85);
            }
        };
        if let Some(pr) = sim.published_rail.as_ref() {
            for t in &pr.trains {
                if let Some(u) = t.lead_unit.and_then(|uid| sim.units.get(uid)) {
                    consider_train(fx_point(u.motion.pos), t.vel_cells_s as f32, &mut best_gain, &mut best_speed);
                }
            }
        } else if let Some(r) = sim.rails.as_ref() {
            for t in r.trains.iter().flatten() {
                if let Some(u) = t.cars.first().and_then(|c| sim.units.get(c.unit_id)) {
                    consider_train(fx_point(u.motion.pos), t.vel.to_int_trunc() as f32, &mut best_gain, &mut best_speed);
                }
            }
        }
        (best_gain.clamp(0.0, 0.45), best_speed)
    } else {
        (0.0, 1.0)
    };
    if rail_loop_gain > 0.008 {
        if let Some(re) = obs.rail_loop_entity {
            if let Ok((_, sink)) = rail_loop_sinks.get_mut(re) {
                if let Some(mut s) = sink {
                    s.set_volume(Volume::Linear(rail_loop_gain));
                    s.set_speed(rail_loop_speed);
                    if s.is_paused() {
                        s.play();
                    }
                }
            } else {
                obs.rail_loop_entity = None;
            }
        }
        if obs.rail_loop_entity.is_none() {
            if let Some(ref b) = bank {
                let entity = commands
                    .spawn((
                        RailLoopVoice,
                        AudioPlayer::new(b.handles[SfxKind::RailWheelClack.index()].clone()),
                        PlaybackSettings::LOOP
                            .with_volume(Volume::Linear(rail_loop_gain))
                            .with_speed(rail_loop_speed),
                    ))
                    .id();
                obs.rail_loop_entity = Some(entity);
            }
        }
    } else {
        obs.rail_loop_entity = None;
        for (re, sink) in &mut rail_loop_sinks {
            if let Some(s) = sink {
                s.stop();
            }
            commands.entity(re).despawn();
        }
    }

    // 6. Gather strictly read-only playback requests.
    let mut requests: Vec<PlayRequest> = Vec::with_capacity(24);

    // 6a. UI button clicks (works even while paused or in main menu!).
    if ui_clicks.iter().any(|i| *i == Interaction::Pressed) {
        obs.ui_serial = obs.ui_serial.wrapping_add(1);
        requests.push(PlayRequest::ui(SfxKind::UiClick, obs.ui_serial));
    }

    // 6b. Unit selection & player order confirmations.
    if let Some(ws) = workshop.as_deref() {
        let selection_changed = ws.selected_units != obs.prev_selected_units;
        if selection_changed {
            obs.prev_selected_units.clone_from(&ws.selected_units);
            if !ws.selected_units.is_empty() && in_session {
                obs.ui_serial = obs.ui_serial.wrapping_add(1);
                requests.push(PlayRequest::ui(SfxKind::UiClick, obs.ui_serial));
            }
            obs.prev_selected_orders.clear();
            for &id in &ws.selected_units {
                let order = sim
                    .battle
                    .actors
                    .get(id)
                    .map_or(BattleOrder::Auto, |a| a.order);
                let goal = sim.units.get(id).and_then(|u| u.motion.path.last().copied());
                obs.prev_selected_orders.push((id, order, goal));
            }
        } else if in_session && !ws.selected_units.is_empty() {
            let mut order_confirmed = false;
            for entry in &mut obs.prev_selected_orders {
                let (id, prev_order, prev_goal) = *entry;
                if !sim.allied(id) {
                    continue;
                }
                let cur_order = sim
                    .battle
                    .actors
                    .get(id)
                    .map_or(BattleOrder::Auto, |a| a.order);
                let cur_goal = sim.units.get(id).and_then(|u| u.motion.path.last().copied());
                if cur_order != prev_order || cur_goal != prev_goal {
                    if cur_order != BattleOrder::Auto || cur_goal.is_some() {
                        order_confirmed = true;
                    }
                    *entry = (id, cur_order, cur_goal);
                }
            }
            if order_confirmed {
                obs.ui_serial = obs.ui_serial.wrapping_add(1);
                requests.push(PlayRequest::ui(SfxKind::UiConfirm, obs.ui_serial));
            }
        }
    }

    // 6c. Notices (errors / insufficient resources vs positive confirmations).
    if scene.notice != obs.prev_notice {
        if !scene.notice.is_empty() {
            obs.ui_serial = obs.ui_serial.wrapping_add(1);
            let kind = if is_error_notice(&scene.notice) {
                SfxKind::UiError
            } else {
                SfxKind::UiConfirm
            };
            requests.push(PlayRequest::ui(kind, obs.ui_serial));
        }
        obs.prev_notice.clone_from(&scene.notice);
    }

    // 6d. World combat, shields, destruction & construction events (only when unpaused in session).
    let tick_advanced = obs.last_tick != Some(sim.tick);
    if !world_silent {
        let battle = sim.battle_mode();

        // Timeline events (`fire::Effects::timeline`)
        for e in &fx.timeline.events {
            if !obs.record_timeline_event(e.tick, e.seed) {
                continue;
            }
            match e.kind {
                TimelineKind::Muzzle => {
                    let weapon = if battle && e.source != u32::MAX {
                        sim.battle_weapon(e.source as usize)
                    } else {
                        None
                    };
                    let kind =
                        weapon_muzzle_sfx(weapon, scene.energy, scene.anni, sim.config.delivery);
                    requests.push(PlayRequest::world(kind, e.at, e.seed));
                }
                TimelineKind::Blast => {
                    let kind = if e.radius >= 38.0 {
                        SfxKind::ArtilleryThump
                    } else {
                        SfxKind::KineticImpact
                    };
                    requests.push(PlayRequest::world(kind, e.at, e.seed));
                }
                TimelineKind::Metal => {
                    requests.push(PlayRequest::world(SfxKind::KineticImpact, e.at, e.seed));
                }
                TimelineKind::Wreck => {
                    requests.push(PlayRequest::world(SfxKind::StructuralCollapse, e.at, e.seed));
                }
                TimelineKind::Splash => {
                    requests.push(PlayRequest::world(SfxKind::WaterSplash, e.at, e.seed));
                }
                TimelineKind::Wake => {}
            }
        }

        // Tick-level sim-core observations (once per simulation tick)
        if tick_advanced {
            obs.last_tick = Some(sim.tick);

            // Battle impacts (Nuclear, Annihilation, Energy, Siege, Kinetic, Autocannon, Laser)
            for (idx, impact) in sim.battle.impacts.iter().enumerate() {
                let kind = weapon_impact_sfx(impact.weapon);
                let seed = sim.tick.wrapping_mul(31).wrapping_add(idx as u32);
                requests.push(PlayRequest::world(kind, i32_point(impact.at), seed));
            }

            // Battle laser & lightning traces
            for (idx, tr) in sim.battle.lightning.iter().take(4).enumerate() {
                let seed = sim.tick.wrapping_mul(53).wrapping_add(idx as u32);
                requests.push(PlayRequest::world(
                    SfxKind::EnergyRailgun,
                    fx_point(tr.from),
                    seed,
                ));
            }
            for (idx, tr) in sim
                .battle
                .lasers
                .iter()
                .chain(sim.battle.walker_lasers.iter())
                .take(4)
                .enumerate()
            {
                let seed = sim.tick.wrapping_mul(71).wrapping_add(idx as u32);
                requests.push(PlayRequest::world(
                    SfxKind::LaserBeam,
                    fx_point(tr.from),
                    seed,
                ));
            }

            // Solo range impact
            if !battle && sim.impact_tick == sim.tick && sim.impact_tick != obs.prev_impact_tick {
                obs.prev_impact_tick = sim.impact_tick;
                if let Some(at) = sim.impact {
                    let kind = if scene.anni {
                        SfxKind::AnnihilationPlasma
                    } else if scene.energy {
                        SfxKind::EnergyRailgun
                    } else {
                        SfxKind::ArtilleryThump
                    };
                    requests.push(PlayRequest::world(kind, i32_point(at), sim.tick));
                }
            }

            // Shield hits & shield collapses
            for (idx, hit) in sim.shield_hits.iter().enumerate() {
                let kind = if hit.collapsed {
                    SfxKind::ShieldCollapse
                } else {
                    SfxKind::ShieldDeflect
                };
                let seed = sim
                    .tick
                    .wrapping_mul(97)
                    .wrapping_add(hit.shield as u32 * 13 + idx as u32);
                requests.push(PlayRequest::world(kind, i32_point(hit.at), seed));
            }

            // Structural collapse & falling trees (`sim.bodies.list`)
            let mut live_ids = BTreeSet::new();
            for body in &sim.bodies.list {
                live_ids.insert(body.id);
                if !obs.seen_bodies.contains(&body.id) {
                    let sample_n = body.voxels.len().min(16);
                    let wood_count = body
                        .voxels
                        .iter()
                        .take(sample_n)
                        .filter(|v| matches!(usize::from(v.mat), MAT_FOLIAGE | MAT_WOOD))
                        .count();
                    let kind = if sample_n > 0 && wood_count * 2 >= sample_n {
                        SfxKind::TreeFall
                    } else {
                        SfxKind::StructuralCollapse
                    };
                    let pos = Vec3::new(body.ox as f32, body.oy as f32, body.oz as f32);
                    requests.push(PlayRequest::world(kind, pos, body.id as u32));
                }
            }
            obs.seen_bodies = live_ids;

            // Woodland crush (`WOOD` / `FOLIAGE` removed voxels)
            let wood_now = sim.removed_materials[MAT_FOLIAGE] + sim.removed_materials[MAT_WOOD];
            if wood_now > obs.prev_wood_removed + 12 {
                // Locate crushed tree via freshest wood/foliage fragment or moving unit near focus.
                let crush_pos = sim
                    .matter
                    .debris
                    .fragments
                    .iter()
                    .rev()
                    .take(64)
                    .find(|f| matches!(usize::from(f.material), MAT_FOLIAGE | MAT_WOOD))
                    .map(|f| {
                        Vec3::new(
                            f.position.x.to_f64_lossy() as f32,
                            f.position.y.to_f64_lossy() as f32,
                            f.position.z.to_f64_lossy() as f32,
                        )
                    })
                    .or_else(|| {
                        sim.units
                            .iter()
                            .filter(|u| u.status.alive && u.motion.speed > 0)
                            .map(|u| fx_point(u.motion.pos))
                            .min_by(|a, b| {
                                a.distance_squared(focus)
                                    .total_cmp(&b.distance_squared(focus))
                            })
                    })
                    .unwrap_or(focus);
                requests.push(PlayRequest::world(SfxKind::TreeFall, crush_pos, sim.tick));
            }
            obs.prev_wood_removed = wood_now;

            // Water vapor / steam splashes
            if let Some(&(p, _)) = sim.water.vapor_events.first() {
                requests.push(PlayRequest::world(
                    SfxKind::WaterSplash,
                    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32),
                    sim.tick,
                ));
            }

            // Railways: locomotive departure horn (state transition + cooldown, never on wrecks),
            // braking-onset air-brake hiss (single trigger per braking event, `P1-20`), and coupler clank.
            let mut next_train_speeds = BTreeMap::new();
            let mut next_train_cars = BTreeMap::new();
            let mut next_train_states = BTreeMap::new();
            let mut next_train_braking = BTreeMap::new();
            let mut observe_train_sfx = |tid: u16,
                                         state: sim_core::blast::rail::TrainState,
                                         vel: i32,
                                         cars: usize,
                                         alive: bool,
                                         pos: Vec3| {
                use sim_core::blast::rail::TrainState;
                let derailed = matches!(state, TrainState::Derailing | TrainState::DerailSettled);
                if alive && !derailed {
                    if let Some(&prev_st) = obs.prev_train_states.get(&tid) {
                        let was_stopped = matches!(
                            prev_st,
                            TrainState::Idle
                                | TrainState::WaitingSignal
                                | TrainState::Loading
                                | TrainState::Unloading
                        );
                        let horn_ready = obs
                            .last_horn_tick
                            .get(&tid)
                            .is_none_or(|&t| sim.tick.saturating_sub(t) >= 60);
                        if was_stopped && state == TrainState::Moving && horn_ready {
                            requests.push(PlayRequest::world(
                                SfxKind::RailHorn,
                                pos,
                                sim.tick ^ u32::from(tid),
                            ));
                            obs.last_horn_tick.insert(tid, sim.tick);
                        }
                    }
                    let is_braking = obs
                        .prev_train_speeds
                        .get(&tid)
                        .is_some_and(|&prev_v| prev_v >= 20 && vel + 2 <= prev_v);
                    let was_braking = obs.prev_train_braking.get(&tid).copied().unwrap_or(false);
                    if is_braking && !was_braking {
                        requests.push(PlayRequest::world(
                            SfxKind::RailBrakeHiss,
                            pos,
                            sim.tick ^ u32::from(tid),
                        ));
                    }
                    next_train_braking.insert(tid, is_braking);
                    if let Some(&prev_c) = obs.prev_train_cars.get(&tid) {
                        if cars != prev_c {
                            requests.push(PlayRequest::world(
                                SfxKind::RailCouplerClank,
                                pos,
                                sim.tick ^ u32::from(tid),
                            ));
                        }
                    }
                }
                next_train_speeds.insert(tid, vel);
                next_train_cars.insert(tid, cars);
                next_train_states.insert(tid, state);
            };
            if let Some(pr) = sim.published_rail.as_ref() {
                for t in &pr.trains {
                    if let Some(u) = t.lead_unit.and_then(|uid| sim.units.get(uid)) {
                        observe_train_sfx(
                            t.id,
                            t.state,
                            t.vel_cells_s,
                            t.car_units.len(),
                            u.status.alive,
                            fx_point(u.motion.pos),
                        );
                    }
                }
            } else if let Some(r) = sim.rails.as_ref() {
                for t in r.trains.iter().flatten() {
                    if let Some(u) = t.cars.first().and_then(|c| sim.units.get(c.unit_id)) {
                        observe_train_sfx(
                            t.id,
                            t.state,
                            t.vel.to_int_trunc(),
                            t.cars.len(),
                            u.status.alive,
                            fx_point(u.motion.pos),
                        );
                    }
                }
            }
            obs.prev_train_speeds = next_train_speeds;
            obs.prev_train_cars = next_train_cars;
            obs.prev_train_states = next_train_states;
            obs.prev_train_braking = next_train_braking;

            // Construction / unit production completion chime
            let mut built = false;
            let n_units = sim.units.len();
            if obs.prev_under_construction.len() < n_units {
                obs.prev_under_construction.resize(n_units, false);
            }
            if obs.prev_allied_alive.len() < n_units {
                obs.prev_allied_alive.resize(n_units, false);
            }
            for (id, u) in sim.units.iter().enumerate() {
                let under = sim.unit_under_construction(id);
                let allied_alive = u.status.alive && sim.allied(id);
                if sim.tick > 2 {
                    if obs.prev_under_construction[id] && !under && allied_alive {
                        built = true;
                    } else if !obs.prev_allied_alive[id] && allied_alive && !under {
                        built = true;
                    }
                }
                obs.prev_under_construction[id] = under;
                obs.prev_allied_alive[id] = allied_alive;
            }
            if built {
                obs.ui_serial = obs.ui_serial.wrapping_add(1);
                requests.push(PlayRequest::ui(SfxKind::BuildComplete, obs.ui_serial));
            }
        }
    }

    // 7. Admit requests through the 48-voice priority pool and spawn Bevy audio entities.
    let Some(ref bank) = bank else {
        return;
    };
    for req in requests {
        let Some(decision) = pool.admit(
            req,
            now,
            focus,
            ortho_height,
            world_silent,
            cfg.muted,
            cfg.headless_silent,
            cfg.master_volume,
        ) else {
            continue;
        };
        if let Some((_, Some(victim_entity))) = decision.stolen {
            if let Ok((_, sink)) = live_world_voices.get(victim_entity) {
                if let Some(s) = sink {
                    s.stop();
                }
            } else if let Ok((_, sink)) = live_ui_voices.get(victim_entity) {
                if let Some(s) = sink {
                    s.stop();
                }
            }
            commands.entity(victim_entity).despawn();
        }
        let settings = PlaybackSettings::DESPAWN
            .with_volume(Volume::Linear(decision.gain))
            .with_speed(decision.speed);
        let player = AudioPlayer::new(bank.handles[req.kind.index()].clone());
        let entity = if req.kind.is_ui() {
            commands.spawn((UiSfxVoice, player, settings)).id()
        } else {
            commands.spawn((WorldSfxVoice, player, settings)).id()
        };
        pool.bind_entity(decision.voice_id, entity);
    }
}

/// Plugin installing the Phase 18 read-only audio system into `blast`.
pub(super) struct AudioSystemPlugin(pub AudioConfig);

impl Plugin for AudioSystemPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(self.0)
            .init_resource::<VoicePool>()
            .init_resource::<AudioObserver>()
            .add_systems(Startup, setup_bank)
            .add_systems(
                Update,
                (
                    toggle_mute_input.after(panel::actions),
                    observe_and_play
                        .after(fire::draw)
                        .after(panel::actions)
                        .after(workbench::input)
                        .after(toggle_mute_input),
                ),
            );
    }
}

pub(super) fn plugin(cfg: AudioConfig) -> AudioSystemPlugin {
    AudioSystemPlugin(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::audio::Decodable;

    #[test]
    fn wav_synthesis_valid_headers_rms_no_nan_or_clipping() {
        let t0 = std::time::Instant::now();
        for kind in SfxKind::ALL {
            let samples = synth::synthesize_samples(kind);
            assert!(
                samples.len() >= 64,
                "{kind:?} produced too few samples: {}",
                samples.len()
            );

            // Check finite, no clipping beyond [-1, 1], and non-silent RMS.
            let mut sum_sq = 0.0f64;
            let mut peak = 0.0f32;
            for &s in &samples {
                assert!(s.is_finite(), "{kind:?} produced NaN/Inf sample");
                assert!(
                    (-1.0..=1.0).contains(&s),
                    "{kind:?} clipped outside [-1, 1]: {s}"
                );
                peak = peak.max(s.abs());
                sum_sq += f64::from(s) * f64::from(s);
            }
            let rms = (sum_sq / samples.len() as f64).sqrt();
            assert!(
                rms > 0.01 && peak > 0.2,
                "{kind:?} is unexpectedly silent (rms={rms:.5}, peak={peak:.4})"
            );

            // Validate RIFF/WAVE header and payload length.
            let wav = synth::encode_wav_mono_16(&samples);
            assert_eq!(&wav[0..4], b"RIFF", "{kind:?} missing RIFF header");
            assert_eq!(&wav[8..12], b"WAVE", "{kind:?} missing WAVE tag");
            assert_eq!(&wav[12..16], b"fmt ", "{kind:?} missing fmt chunk");
            let fmt_len = u32::from_le_bytes([wav[16], wav[17], wav[18], wav[19]]);
            let audio_fmt = u16::from_le_bytes([wav[20], wav[21]]);
            let channels = u16::from_le_bytes([wav[22], wav[23]]);
            let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
            let bits = u16::from_le_bytes([wav[34], wav[35]]);
            assert_eq!(fmt_len, 16);
            assert_eq!(audio_fmt, 1); // PCM
            assert_eq!(channels, 1); // mono
            assert_eq!(sample_rate, synth::SAMPLE_RATE);
            assert_eq!(bits, 16);
            assert_eq!(&wav[36..40], b"data", "{kind:?} missing data chunk");
            let data_bytes = u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize;
            assert_eq!(data_bytes, samples.len() * 2);
            assert_eq!(wav.len(), 44 + data_bytes);

            // Verify Bevy's rodio WAV decoder parses the buffer cleanly without panicking.
            let source = AudioSource {
                bytes: wav.into(),
            };
            let mut decoder = source.decoder();
            assert!(
                decoder.next().is_some(),
                "{kind:?} AudioSource::decoder yielded no samples"
            );
        }
        let elapsed_ms = t0.elapsed().as_millis();
        // Generous upper bound for unoptimized debug test builds; release runs in < 5 ms.
        assert!(
            elapsed_ms < 2500,
            "SFX bank synthesis took too long: {elapsed_ms} ms"
        );
    }

    #[test]
    fn voice_pool_48_cap_and_priority_stealing() {
        let mut pool = VoicePool::default();
        let focus = Vec3::ZERO;

        // Fill all 48 slots with Debris (StructuralCollapse) spaced beyond 8 m dedup radius.
        for i in 0..MAX_ACTIVE_VOICES {
            let pos = Vec3::new((i as f32) * 100.0, 0.0, 0.0);
            let res = pool.admit(
                PlayRequest::world(SfxKind::StructuralCollapse, pos, i as u32),
                0.0,
                pos, // focus at source so zero culling
                240.0,
                false,
                false,
                false,
                1.0,
            );
            assert!(res.is_some(), "slot {i} should be admitted");
        }
        assert_eq!(pool.active_count(), MAX_ACTIVE_VOICES);
        assert_eq!(pool.total_stolen, 0);

        // Nuclear (Superweapon) MUST steal a Debris slot and keep count at 48.
        let nuke = pool.admit(
            PlayRequest::world(SfxKind::NuclearDetonation, focus, 777),
            0.01,
            focus,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(nuke.is_some(), "Nuclear must steal a Debris voice");
        assert!(nuke.unwrap().stolen.is_some());
        assert_eq!(pool.active_count(), MAX_ACTIVE_VOICES);
        assert_eq!(pool.total_stolen, 1);

        // Now fill all 48 slots with Superweapon + UiAlert and verify Debris can NEVER steal them.
        pool.silence_all();
        for i in 0..MAX_ACTIVE_VOICES {
            let pos = Vec3::new(i as f32 * 100.0, 0.0, 0.0);
            let res = pool.admit(
                PlayRequest::world(SfxKind::NuclearDetonation, pos, i as u32),
                0.0,
                pos,
                240.0,
                false,
                false,
                false,
                1.0,
            );
            assert!(res.is_some());
        }
        // UiAlert MUST steal a lower-priority Superweapon slot when pool is saturated.
        let ui_res = pool.admit(
            PlayRequest::ui(SfxKind::UiConfirm, 999),
            0.01,
            focus,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(
            ui_res.is_some(),
            "UI must steal lower-priority Superweapon when pool is full"
        );
        assert_eq!(pool.active_count(), MAX_ACTIVE_VOICES);

        let debris_attempt = pool.admit(
            PlayRequest::world(SfxKind::TreeFall, focus, 1234),
            0.02,
            focus,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(
            debris_attempt.is_none(),
            "Debris must NEVER steal Superweapon or UiAlert voices"
        );
        assert!(
            pool.active_voices()
                .iter()
                .any(|v| v.priority == Priority::UiAlert),
            "UiAlert voice must remain protected in the pool"
        );
        assert_eq!(pool.active_count(), MAX_ACTIVE_VOICES);
    }

    #[test]
    fn override_pack_hook_handles_missing_and_valid_asfx_container() {
        let missing = std::env::temp_dir().join("nonexistent-rts-vox-audio-sfx.vpak");
        assert!(synth::try_load_override_pack_from(&missing).is_empty());

        let path = std::env::temp_dir().join(format!("rts-vox-asfx-{}.vpak", std::process::id()));
        let sample_wav = synth::synthesize_wav(SfxKind::UiClick);
        let key = SfxKind::UiClick.pack_key().as_bytes();
        let mut blob = Vec::new();
        blob.extend_from_slice(b"ASFX");
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&(key.len() as u16).to_le_bytes());
        blob.extend_from_slice(key);
        blob.extend_from_slice(&(sample_wav.len() as u32).to_le_bytes());
        blob.extend_from_slice(&sample_wav);
        std::fs::write(&path, &blob).unwrap();
        let loaded = synth::try_load_override_pack_from(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.get(&SfxKind::UiClick).map(|b| b.as_ref()), Some(sample_wav.as_ref()));
    }

    #[test]
    fn spatial_and_temporal_dedup_8m_60ms() {
        let mut pool = VoicePool::default();
        let origin = Vec3::new(500.0, 16.0, 500.0);

        // First cannon shot at origin, t = 1.000s -> plays.
        let first = pool.admit(
            PlayRequest::world(SfxKind::TankCannon, origin, 1),
            1.000,
            origin,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(first.is_some());

        // Second cannon shot 5.0 m away (50 world units < 80 u) at t = 1.030s (30 ms < 60 ms) -> COLLAPSED.
        let near_fast = pool.admit(
            PlayRequest::world(SfxKind::TankCannon, origin + Vec3::X * 50.0, 2),
            1.030,
            origin,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(near_fast.is_none(), "< 8m within 60ms must be deduplicated");
        assert_eq!(pool.total_deduped, 1);

        // Different SFX category at exact same spot & time -> PLAYS.
        let different_kind = pool.admit(
            PlayRequest::world(SfxKind::ShieldDeflect, origin, 3),
            1.030,
            origin,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(
            different_kind.is_some(),
            "different SFX category at same position must not be deduplicated"
        );

        // Same SFX > 8.0 m away (85 world units > 80 u) within 60 ms -> PLAYS.
        let far_fast = pool.admit(
            PlayRequest::world(SfxKind::TankCannon, origin + Vec3::X * 85.0, 4),
            1.035,
            origin,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(far_fast.is_some(), "> 8m away within 60ms must play");

        // Same SFX at exact same spot after > 60 ms (t = 1.065s) -> PLAYS.
        let near_later = pool.admit(
            PlayRequest::world(SfxKind::TankCannon, origin, 5),
            1.065,
            origin,
            240.0,
            false,
            false,
            false,
            1.0,
        );
        assert!(near_later.is_some(), "same spot after > 60ms must play");
    }

    #[test]
    fn headless_muted_and_paused_suppression() {
        let mut pool = VoicePool::default();
        let focus = Vec3::new(300.0, 16.0, 300.0);

        // Headless (--capture / --profile-background / --out): 0 world & 0 UI voices.
        assert!(pool
            .admit(
                PlayRequest::world(SfxKind::TankCannon, focus, 1),
                0.5,
                focus,
                240.0,
                false,
                false,
                true, // headless_silent
                1.0,
            )
            .is_none());
        assert!(pool
            .admit(
                PlayRequest::ui(SfxKind::UiClick, 2),
                0.5,
                focus,
                240.0,
                false,
                false,
                true, // headless_silent
                1.0,
            )
            .is_none());
        assert_eq!(pool.active_count(), 0);

        // Muted (--mute or M toggle): 0 world & 0 UI voices.
        assert!(pool
            .admit(
                PlayRequest::world(SfxKind::NuclearDetonation, focus, 3),
                0.6,
                focus,
                240.0,
                false,
                true, // muted
                false,
                1.0,
            )
            .is_none());
        assert!(pool
            .admit(
                PlayRequest::ui(SfxKind::UiConfirm, 4),
                0.6,
                focus,
                240.0,
                false,
                true, // muted
                false,
                1.0,
            )
            .is_none());
        assert_eq!(pool.active_count(), 0);

        // Paused: 0 world voices, but UI clicks still play!
        assert!(pool
            .admit(
                PlayRequest::world(SfxKind::TankCannon, focus, 5),
                0.7,
                focus,
                240.0,
                true, // paused
                false,
                false,
                1.0,
            )
            .is_none());
        assert_eq!(pool.active_world_count(), 0);

        let ui_while_paused = pool.admit(
            PlayRequest::ui(SfxKind::UiClick, 6),
            0.7,
            focus,
            240.0,
            true, // paused
            false,
            false,
            1.0,
        );
        assert!(
            ui_while_paused.is_some(),
            "UI click must remain audible while simulation is paused"
        );
        assert_eq!(pool.active_world_count(), 0);
        assert_eq!(pool.active_count(), 1);

        // Ambient bed is strictly 0 when paused, in menu, muted, or headless, and > 0 live.
        assert_eq!(ambient_target_gain(true, true, false, false, 1.0, 240.0), 0.0);
        assert_eq!(ambient_target_gain(false, false, false, false, 1.0, 240.0), 0.0);
        assert_eq!(ambient_target_gain(false, true, true, false, 1.0, 240.0), 0.0);
        assert_eq!(ambient_target_gain(false, true, false, true, 1.0, 240.0), 0.0);
        assert!(ambient_target_gain(false, true, false, false, 0.85, 240.0) > 0.0);
    }

    #[test]
    fn distance_attenuation_and_deterministic_pitch_jitter_bounds() {
        let focus = Vec3::new(1000.0, 20.0, 1000.0);
        let near = distance_attenuation(SfxKind::TankCannon, focus, focus, 240.0);
        let mid = distance_attenuation(SfxKind::TankCannon, focus + Vec3::X * 250.0, focus, 240.0);
        let far = distance_attenuation(SfxKind::TankCannon, focus + Vec3::X * 2000.0, focus, 240.0);
        assert!((near - 1.0).abs() < 1e-5);
        assert!(mid > 0.1 && mid < near, "mid attenuation={mid}");
        assert_eq!(far, 0.0, "out-of-range source must attenuate to 0.0");

        let mut seen_min = f32::INFINITY;
        let mut seen_max = f32::NEG_INFINITY;
        for seed in 0..200u32 {
            let p = pitch_jitter(SfxKind::TankCannon, seed);
            assert!(
                (1.0 - PITCH_JITTER_FRAC - 1e-5..=1.0 + PITCH_JITTER_FRAC + 1e-5).contains(&p),
                "pitch {p} out of ±4% bounds"
            );
            assert_eq!(
                p,
                pitch_jitter(SfxKind::TankCannon, seed),
                "pitch jitter must be deterministic"
            );
            seen_min = seen_min.min(p);
            seen_max = seen_max.max(p);
        }
        assert!(seen_max - seen_min > 0.05, "pitch jitter must vary across seeds");
    }

    fn minimal_test_scene(paused: bool) -> Scene {
        Scene {
            sim: BlastRange::new(super::super::config(false, false)),
            generation: 0,
            energy: false,
            anni: false,
            paused,
            frame: 0,
            finish: 0,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 0,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: false,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: true,
            notice: String::new(),
        }
    }

    #[test]
    fn voice_pool_prune_returns_expired_entities() {
        let mut world = World::new();
        let e_short = world.spawn_empty().id();
        let e_long = world.spawn_empty().id();

        let mut pool = VoicePool::default();
        let focus = Vec3::ZERO;

        let short = pool
            .admit(
                PlayRequest::ui(SfxKind::UiClick, 1),
                0.0,
                focus,
                240.0,
                false,
                false,
                false,
                1.0,
            )
            .expect("UiClick admitted");
        pool.bind_entity(short.voice_id, e_short);

        let long = pool
            .admit(
                PlayRequest::world(SfxKind::NuclearDetonation, focus, 2),
                0.0,
                focus,
                240.0,
                false,
                false,
                false,
                1.0,
            )
            .expect("Nuclear admitted");
        pool.bind_entity(long.voice_id, e_long);

        // Neither expired yet at t = 0.01s
        assert!(pool.prune(0.01).is_empty());
        assert_eq!(pool.active_count(), 2);

        // UiClick (~0.048s) expires by t = 0.20s, Nuclear (~1.65s) stays alive
        let expired_mid = pool.prune(0.20);
        assert_eq!(expired_mid, vec![e_short]);
        assert_eq!(pool.active_count(), 1);

        // Nuclear expires by t = 3.0s
        let expired_late = pool.prune(3.0);
        assert_eq!(expired_late, vec![e_long]);
        assert_eq!(pool.active_count(), 0);
    }

    #[test]
    fn audio_plugin_app_update_has_zero_b0001_conflict_and_sweeps_expired_pause_mute() {
        // 1. Headless mode: installs plugin, runs app.update() with zero B0001 panic and zero bank/voices.
        let mut headless_app = App::new();
        headless_app
            .insert_resource(Time::<()>::default())
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<Assets<AudioSource>>()
            .init_resource::<fire::Effects>()
            .insert_resource(minimal_test_scene(false))
            .add_plugins(plugin(AudioConfig::new(true, false)));
        headless_app.update();
        assert!(headless_app.world().get_resource::<SfxBank>().is_none());

        // 2. Live mode: installs plugin, runs app.update() with zero B0001 panic & creates SfxBank.
        let mut app = App::new();
        app.insert_resource(Time::<()>::default())
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<Assets<AudioSource>>()
            .init_resource::<fire::Effects>()
            .insert_resource(minimal_test_scene(false))
            .add_plugins(plugin(AudioConfig::new(false, false)));
        app.update();
        assert!(app.world().get_resource::<SfxBank>().is_some());

        // 3. No-device ECS entity expiration: voices without AudioSink (AudioOutput.stream == None)
        //    must be despawned once their VoicePool slot expires.
        let now = app.world().resource::<AudioObserver>().clock_secs;
        let world_voice = app.world_mut().spawn(WorldSfxVoice).id();
        let ui_voice = app.world_mut().spawn(UiSfxVoice).id();
        {
            let mut pool = app.world_mut().resource_mut::<VoicePool>();
            let d_world = pool
                .admit(
                    PlayRequest::world(SfxKind::AutocannonBurst, Vec3::ZERO, 11),
                    now,
                    Vec3::ZERO,
                    240.0,
                    false,
                    false,
                    false,
                    1.0,
                )
                .unwrap();
            pool.bind_entity(d_world.voice_id, world_voice);
            let d_ui = pool
                .admit(
                    PlayRequest::ui(SfxKind::UiClick, 12),
                    now,
                    Vec3::ZERO,
                    240.0,
                    false,
                    false,
                    false,
                    1.0,
                )
                .unwrap();
            pool.bind_entity(d_ui.voice_id, ui_voice);
        }
        // Advance clock past both durations (AutocannonBurst ~0.18s, UiClick ~0.048s)
        app.world_mut()
            .resource_mut::<Time<()>>()
            .advance_by(std::time::Duration::from_millis(250));
        app.update();
        let world_count = app
            .world_mut()
            .query_filtered::<Entity, With<WorldSfxVoice>>()
            .iter(app.world())
            .count();
        let ui_count = app
            .world_mut()
            .query_filtered::<Entity, With<UiSfxVoice>>()
            .iter(app.world())
            .count();
        assert_eq!(world_count, 0, "expired WorldSfxVoice must be despawned");
        assert_eq!(ui_count, 0, "expired UiSfxVoice must be despawned");

        // 4. Pause sweep: even untracked/post-expiry WorldSfxVoice entities are swept on Pause,
        //    while active UiSfxVoice remains alive.
        let _orphan_world = app.world_mut().spawn(WorldSfxVoice).id();
        let kept_ui = app.world_mut().spawn(UiSfxVoice).id();
        {
            let now = app.world().resource::<AudioObserver>().clock_secs;
            let mut pool = app.world_mut().resource_mut::<VoicePool>();
            let d_ui = pool
                .admit(
                    PlayRequest::ui(SfxKind::BuildComplete, 13),
                    now,
                    Vec3::ZERO,
                    240.0,
                    false,
                    false,
                    false,
                    1.0,
                )
                .unwrap();
            pool.bind_entity(d_ui.voice_id, kept_ui);
        }
        app.world_mut().resource_mut::<Scene>().paused = true;
        app.world_mut()
            .resource_mut::<Time<()>>()
            .advance_by(std::time::Duration::from_millis(16));
        app.update();
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<WorldSfxVoice>>()
                .iter(app.world())
                .count(),
            0,
            "zero WorldSfxVoice entities may survive Pause"
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<AmbientBedVoice>>()
                .iter(app.world())
                .count(),
            0,
            "zero AmbientBedVoice entities may survive Pause"
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<UiSfxVoice>>()
                .iter(app.world())
                .count(),
            1,
            "active UiSfxVoice must survive Pause"
        );

        // 5. Mute sweep: sweeps ALL live WorldSfxVoice, UiSfxVoice, and AmbientBedVoice directly.
        app.world_mut().spawn(WorldSfxVoice);
        app.world_mut().spawn(AmbientBedVoice);
        app.world_mut().resource_mut::<AudioConfig>().muted = true;
        app.update();
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<WorldSfxVoice>>()
                .iter(app.world())
                .count(),
            0,
            "zero WorldSfxVoice entities may survive Mute"
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<UiSfxVoice>>()
                .iter(app.world())
                .count(),
            0,
            "zero UiSfxVoice entities may survive Mute"
        );
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<AmbientBedVoice>>()
                .iter(app.world())
                .count(),
            0,
            "zero AmbientBedVoice entities may survive Mute"
        );
    }

    #[test]
    fn override_pack_rejects_malformed_truncated_and_unplayable_payloads() {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let valid_wav = synth::synthesize_wav(SfxKind::UiClick);
        let key_click = SfxKind::UiClick.pack_key().as_bytes();
        let key_cannon = SfxKind::TankCannon.pack_key().as_bytes();

        let write_and_load = |tag: &str, blob: &[u8]| {
            let p = base.join(format!("rts-vox-asfx-{tag}-{pid}.vpak"));
            std::fs::write(&p, blob).unwrap();
            let loaded = synth::try_load_override_pack_from(&p);
            let _ = std::fs::remove_file(&p);
            loaded
        };

        // 1. Truncated trailing entry: must reject the ENTIRE pack atomically (entry 1 NOT applied).
        let mut truncated = Vec::new();
        truncated.extend_from_slice(b"ASFX");
        truncated.extend_from_slice(&1u32.to_le_bytes());
        truncated.extend_from_slice(&2u32.to_le_bytes()); // claims 2 entries
        truncated.extend_from_slice(&(key_click.len() as u16).to_le_bytes());
        truncated.extend_from_slice(key_click);
        truncated.extend_from_slice(&(valid_wav.len() as u32).to_le_bytes());
        truncated.extend_from_slice(&valid_wav);
        truncated.extend_from_slice(&(key_cannon.len() as u16).to_le_bytes());
        truncated.extend_from_slice(key_cannon);
        truncated.extend_from_slice(&1024u32.to_le_bytes());
        truncated.extend_from_slice(&[0u8; 16]); // truncated payload!
        assert!(
            write_and_load("truncated", &truncated).is_empty(),
            "truncated pack must be rejected atomically without applying earlier entries"
        );

        // 2. Trailing garbage bytes (`pos != bytes.len()`): rejected atomically.
        let mut trailing = Vec::new();
        trailing.extend_from_slice(b"ASFX");
        trailing.extend_from_slice(&1u32.to_le_bytes());
        trailing.extend_from_slice(&1u32.to_le_bytes());
        trailing.extend_from_slice(&(key_click.len() as u16).to_le_bytes());
        trailing.extend_from_slice(key_click);
        trailing.extend_from_slice(&(valid_wav.len() as u32).to_le_bytes());
        trailing.extend_from_slice(&valid_wav);
        trailing.extend_from_slice(b"EXTRA");
        assert!(
            write_and_load("trailing", &trailing).is_empty(),
            "pack with trailing bytes must be rejected atomically"
        );

        // 3. Entry count > 256: rejected.
        let mut too_many = Vec::new();
        too_many.extend_from_slice(b"ASFX");
        too_many.extend_from_slice(&1u32.to_le_bytes());
        too_many.extend_from_slice(&257u32.to_le_bytes());
        assert!(write_and_load("too-many", &too_many).is_empty());

        // 4. Zero-length payload (`data_len == 0`): rejected.
        let mut empty_entry = Vec::new();
        empty_entry.extend_from_slice(b"ASFX");
        empty_entry.extend_from_slice(&1u32.to_le_bytes());
        empty_entry.extend_from_slice(&1u32.to_le_bytes());
        empty_entry.extend_from_slice(&(key_click.len() as u16).to_le_bytes());
        empty_entry.extend_from_slice(key_click);
        empty_entry.extend_from_slice(&0u32.to_le_bytes());
        assert!(write_and_load("empty-entry", &empty_entry).is_empty());

        // 5. Unplayable/corrupt audio payload: caught safely without panicking, excluded from
        //    overrides, and bank falls back cleanly to procedural decodable WAV.
        let mut bad_audio = Vec::new();
        bad_audio.extend_from_slice(b"ASFX");
        bad_audio.extend_from_slice(&1u32.to_le_bytes());
        bad_audio.extend_from_slice(&1u32.to_le_bytes());
        bad_audio.extend_from_slice(&(key_click.len() as u16).to_le_bytes());
        bad_audio.extend_from_slice(key_click);
        let corrupt_payload = b"NOT_A_VALID_WAV_OR_OGG_PAYLOAD_1234567890";
        bad_audio.extend_from_slice(&(corrupt_payload.len() as u32).to_le_bytes());
        bad_audio.extend_from_slice(corrupt_payload);
        let loaded = write_and_load("bad-audio", &bad_audio);
        assert!(
            !loaded.contains_key(&SfxKind::UiClick),
            "unplayable audio payload must be rejected before insertion"
        );
        let bank = synth::build_wav_bank_with_overrides(loaded);
        let mut decoder = AudioSource {
            bytes: Arc::clone(&bank[SfxKind::UiClick.index()]),
        }
        .decoder();
        assert!(
            decoder.next().is_some(),
            "procedural fallback WAV must decode cleanly after rejecting bad override"
        );
    }
}
