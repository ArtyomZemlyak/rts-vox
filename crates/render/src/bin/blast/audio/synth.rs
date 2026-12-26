//! Self-contained studio-grade procedural SFX synthesizer (44.1 kHz, 16-bit mono WAV).
//!
//! Deterministically synthesizes all combat, destruction, UI, and ambient clips in memory
//! at startup (`< 15 ms`, zero external files required) with an optional override hook for
//! future `assets/packs/audio_sfx.vpak` (`ASFX` v1) content packs.

use bevy::audio::{AudioSource, Decodable};
use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::path::Path;
use std::sync::Arc;

const MAX_PACK_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
const MAX_PACK_ENTRIES: usize = 256;

pub const SAMPLE_RATE: u32 = 44_100;
const SAMPLE_RATE_F: f32 = SAMPLE_RATE as f32;
/// Safe mastering ceiling (-1.0 dBFS) so individual WAV buffers never hard-clip
/// and multi-voice volley sums retain headroom.
const MASTER_PEAK: f32 = 0.89;

/// All logical sound effects in the engine SFX bank.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SfxKind {
    // Weapons
    TankCannon,
    ArtilleryThump,
    EnergyRailgun,
    AnnihilationPlasma,
    AutocannonBurst,
    LaserBeam,
    // Impacts & Shields
    KineticImpact,
    ShieldDeflect,
    ShieldCollapse,
    NuclearDetonation,
    // World Destruction
    StructuralCollapse,
    TreeFall,
    WaterSplash,
    // UI & Orders
    UiClick,
    UiConfirm,
    BuildComplete,
    UiError,
    // Ambient Bed
    AmbientWind,
    // Railways & Trains
    RailWheelClack,
    RailHorn,
    RailBrakeHiss,
    RailCouplerClank,
}

impl SfxKind {
    pub const ALL: [SfxKind; 22] = [
        SfxKind::TankCannon,
        SfxKind::ArtilleryThump,
        SfxKind::EnergyRailgun,
        SfxKind::AnnihilationPlasma,
        SfxKind::AutocannonBurst,
        SfxKind::LaserBeam,
        SfxKind::KineticImpact,
        SfxKind::ShieldDeflect,
        SfxKind::ShieldCollapse,
        SfxKind::NuclearDetonation,
        SfxKind::StructuralCollapse,
        SfxKind::TreeFall,
        SfxKind::WaterSplash,
        SfxKind::UiClick,
        SfxKind::UiConfirm,
        SfxKind::BuildComplete,
        SfxKind::UiError,
        SfxKind::AmbientWind,
        SfxKind::RailWheelClack,
        SfxKind::RailHorn,
        SfxKind::RailBrakeHiss,
        SfxKind::RailCouplerClank,
    ];

    pub const COUNT: usize = Self::ALL.len();

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Stable clip identifier for optional `assets/packs/audio_sfx.vpak` override lookup.
    pub const fn pack_key(self) -> &'static str {
        match self {
            Self::TankCannon => "weapon_tank_cannon",
            Self::ArtilleryThump => "weapon_artillery_thump",
            Self::EnergyRailgun => "weapon_energy_railgun",
            Self::AnnihilationPlasma => "weapon_annihilation_plasma",
            Self::AutocannonBurst => "weapon_autocannon_burst",
            Self::LaserBeam => "weapon_laser_beam",
            Self::KineticImpact => "impact_kinetic",
            Self::ShieldDeflect => "shield_deflect",
            Self::ShieldCollapse => "shield_collapse",
            Self::NuclearDetonation => "detonation_nuclear",
            Self::StructuralCollapse => "world_structural_collapse",
            Self::TreeFall => "world_tree_fall",
            Self::WaterSplash => "world_water_splash",
            Self::UiClick => "ui_click",
            Self::UiConfirm => "ui_confirm",
            Self::BuildComplete => "ui_build_complete",
            Self::UiError => "ui_error",
            Self::AmbientWind => "ambient_wind_loop",
            Self::RailWheelClack => "rail_wheel_clack_loop",
            Self::RailHorn => "rail_horn",
            Self::RailBrakeHiss => "rail_brake_hiss",
            Self::RailCouplerClank => "rail_coupler_clank",
        }
    }

    /// Nominal duration of the synthesized clip in seconds.
    pub const fn duration_secs(self) -> f32 {
        match self {
            Self::TankCannon => 0.62,
            Self::ArtilleryThump => 0.85,
            Self::EnergyRailgun => 0.52,
            Self::AnnihilationPlasma => 0.95,
            Self::AutocannonBurst => 0.18,
            Self::LaserBeam => 0.28,
            Self::KineticImpact => 0.36,
            Self::ShieldDeflect => 0.42,
            Self::ShieldCollapse => 0.78,
            Self::NuclearDetonation => 1.65,
            Self::StructuralCollapse => 0.92,
            Self::TreeFall => 0.58,
            Self::WaterSplash => 0.40,
            Self::UiClick => 0.048,
            Self::UiConfirm => 0.14,
            Self::BuildComplete => 0.28,
            Self::UiError => 0.19,
            Self::AmbientWind => 3.20,
            Self::RailWheelClack => 1.40,
            Self::RailHorn => 0.92,
            Self::RailBrakeHiss => 0.54,
            Self::RailCouplerClank => 0.30,
        }
    }

    /// Base mix gain before 3D distance attenuation and master/polyphony scaling.
    pub const fn base_gain(self) -> f32 {
        match self {
            Self::NuclearDetonation => 0.95,
            Self::AnnihilationPlasma => 0.86,
            Self::ArtilleryThump => 0.80,
            Self::TankCannon => 0.74,
            Self::EnergyRailgun => 0.72,
            Self::ShieldCollapse => 0.76,
            Self::StructuralCollapse => 0.64,
            Self::KineticImpact => 0.60,
            Self::ShieldDeflect => 0.56,
            Self::AutocannonBurst => 0.48,
            Self::LaserBeam => 0.44,
            Self::TreeFall => 0.52,
            Self::WaterSplash => 0.44,
            Self::UiClick => 0.28,
            Self::UiConfirm => 0.34,
            Self::BuildComplete => 0.38,
            Self::UiError => 0.36,
            Self::AmbientWind => 0.055,
            Self::RailWheelClack => 0.26,
            Self::RailHorn => 0.54,
            Self::RailBrakeHiss => 0.42,
            Self::RailCouplerClank => 0.48,
        }
    }

    #[inline]
    pub const fn is_ui(self) -> bool {
        matches!(
            self,
            Self::UiClick | Self::UiConfirm | Self::BuildComplete | Self::UiError
        )
    }

    #[inline]
    pub const fn is_looping(self) -> bool {
        matches!(self, Self::AmbientWind | Self::RailWheelClack)
    }
}

/// Deterministic Xorshift64 PRNG for zero-allocation procedural noise.
#[derive(Clone, Copy)]
struct Rng(u64);

impl Rng {
    const fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Uniform white noise in `[-1.0, 1.0]`.
    #[inline]
    fn white(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as u32; // 24-bit mantissa
        (bits as f32 / ((1u32 << 24) as f32)) * 2.0 - 1.0
    }
}

/// Paul Kellet 3-pole pink noise filter for warm natural rumble/wind.
#[derive(Default)]
struct PinkNoise {
    b0: f32,
    b1: f32,
    b2: f32,
}

impl PinkNoise {
    #[inline]
    fn next(&mut self, rng: &mut Rng) -> f32 {
        let w = rng.white();
        self.b0 = 0.99765 * self.b0 + w * 0.0990460;
        self.b1 = 0.96300 * self.b1 + w * 0.2965164;
        self.b2 = 0.57000 * self.b2 + w * 1.0526913;
        (self.b0 + self.b1 + self.b2 + w * 0.1848) * 0.22
    }
}

/// 2-pole Chamberlin State-Variable Filter (lowpass / bandpass / highpass).
#[derive(Default)]
struct Svf {
    low: f32,
    band: f32,
}

impl Svf {
    #[inline]
    fn process(&mut self, input: f32, cutoff_hz: f32, q: f32) -> (f32, f32, f32) {
        let fc = cutoff_hz.clamp(20.0, SAMPLE_RATE_F * 0.42);
        let f = (2.0 * (std::f32::consts::PI * fc / SAMPLE_RATE_F).sin()).min(0.95);
        let damp = (1.0 / q.max(0.5)).clamp(0.08, 2.0);
        let high = input - self.low - damp * self.band;
        self.band += f * high;
        self.low += f * self.band;
        (self.low, self.band, high)
    }
}

#[inline]
fn soft_sat(x: f32, drive: f32) -> f32 {
    let v = x * drive;
    v.tanh()
}

#[inline]
fn attack_release(t: f32, attack: f32, decay_rate: f32) -> f32 {
    let a = if attack <= 0.0 {
        1.0
    } else {
        (t / attack).clamp(0.0, 1.0)
    };
    a * (-t * decay_rate).exp()
}

/// Apply 2 ms fade-in / 8 ms fade-out (unless looping) and normalize peak to `target_peak`.
fn master_samples(samples: &mut [f32], target_peak: f32, fade_edges: bool) {
    // Remove any DC offset so transitions never click.
    if !samples.is_empty() {
        let mean = samples.iter().copied().sum::<f32>() / samples.len() as f32;
        for s in samples.iter_mut() {
            *s -= mean;
        }
    }

    if fade_edges {
        let fade_in = ((SAMPLE_RATE_F * 0.002) as usize).min(samples.len() / 8);
        for (i, s) in samples.iter_mut().take(fade_in).enumerate() {
            *s *= i as f32 / fade_in.max(1) as f32;
        }
        let fade_out = ((SAMPLE_RATE_F * 0.012) as usize).min(samples.len() / 4);
        let n = samples.len();
        for i in 0..fade_out {
            let w = (fade_out - 1 - i) as f32 / fade_out.max(1) as f32;
            samples[n - fade_out + i] *= w * w;
        }
    }

    let mut peak = 0.0f32;
    for s in samples.iter_mut() {
        if !s.is_finite() {
            *s = 0.0;
        }
        peak = peak.max(s.abs());
    }
    if peak > 1e-6 {
        let scale = target_peak.clamp(0.05, MASTER_PEAK) / peak;
        for s in samples.iter_mut() {
            *s = (*s * scale).clamp(-1.0, 1.0);
        }
    }
}

/// Encode mono f32 samples in `[-1.0, 1.0]` into a valid 44.1 kHz 16-bit PCM RIFF/WAVE buffer.
pub fn encode_wav_mono_16(samples: &[f32]) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk length
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format = 1
    out.extend_from_slice(&1u16.to_le_bytes()); // mono = 1 channel
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = if s.is_finite() {
            s.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let pcm = (clamped * 32_767.0).round() as i16;
        out.extend_from_slice(&pcm.to_le_bytes());
    }
    out
}

/// Synthesize raw float PCM samples in `[-1.0, 1.0]` for the given `SfxKind`.
pub fn synthesize_samples(kind: SfxKind) -> Vec<f32> {
    let n = (kind.duration_secs() * SAMPLE_RATE_F).round() as usize;
    let mut buf = vec![0.0f32; n.max(64)];
    let mut rng = Rng::new(
        0x5254_5356_4f58_0001u64
            ^ ((kind.index() as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)),
    );
    let mut pink = PinkNoise::default();
    let mut svf_a = Svf::default();
    let mut svf_b = Svf::default();

    match kind {
        SfxKind::TankCannon => {
            let mut phase = 0.0f32;
            let mut phase2 = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Sub-bass punch sweep (145 Hz -> 34 Hz)
                let freq = 34.0 + 111.0 * (-t * 24.0).exp();
                phase += TAU * freq / SAMPLE_RATE_F;
                let sub = phase.sin() * attack_release(t, 0.0025, 6.2);
                // Breech mid thud
                let freq2 = 75.0 + 185.0 * (-t * 42.0).exp();
                phase2 += TAU * freq2 / SAMPLE_RATE_F;
                let breech = phase2.sin() * attack_release(t, 0.001, 14.0);
                // High-pressure muzzle crack
                let w = rng.white();
                let (_, crack_bp, crack_hp) = svf_a.process(w, 1350.0 + 1800.0 * (-t * 55.0).exp(), 0.9);
                let crack = (crack_bp * 0.7 + crack_hp * 0.4) * attack_release(t, 0.0006, 48.0);
                // Rolling lowpassed combustion tail
                let p = pink.next(&mut rng);
                let (tail_lp, _, _) = svf_b.process(p, 520.0 * (-t * 3.8).exp() + 110.0, 0.8);
                let tail = tail_lp * attack_release(t, 0.008, 4.8);
                *out = soft_sat(sub * 1.15 + breech * 0.55 + crack * 1.10 + tail * 0.95, 1.55);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::ArtilleryThump => {
            let mut phase = 0.0f32;
            let mut phase_sub = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let f1 = 26.0 + 78.0 * (-t * 14.0).exp();
                phase += TAU * f1 / SAMPLE_RATE_F;
                let f0 = 22.0 + 34.0 * (-t * 8.0).exp();
                phase_sub += TAU * f0 / SAMPLE_RATE_F;
                let punch = (phase.sin() * 0.75 + phase_sub.sin() * 0.55) * attack_release(t, 0.004, 3.9);
                let w = rng.white();
                let (_, mid, _) = svf_a.process(w, 680.0 * (-t * 16.0).exp() + 180.0, 0.85);
                let burst = mid * attack_release(t, 0.0015, 22.0);
                let p = pink.next(&mut rng);
                let (rumble, _, _) = svf_b.process(p, 310.0 * (-t * 2.5).exp() + 75.0, 0.75);
                let tail = rumble * attack_release(t, 0.015, 3.2);
                *out = soft_sat(punch * 1.25 + burst * 0.85 + tail * 1.10, 1.65);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::EnergyRailgun => {
            let mut ph_arc = 0.0f32;
            let mut ph_mod = 0.0f32;
            let mut ph_whine = 0.0f32;
            let mut ph_sub = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // High-voltage FM electric crack
                let mod_f = 220.0 + 1600.0 * (-t * 26.0).exp();
                ph_mod += TAU * mod_f / SAMPLE_RATE_F;
                let carrier_f = 340.0 + 1950.0 * (-t * 32.0).exp() + 260.0 * ph_mod.sin();
                ph_arc += TAU * carrier_f.max(60.0) / SAMPLE_RATE_F;
                let arc = ph_arc.sin() * attack_release(t, 0.0005, 16.0);
                // Harmonic capacitor whine
                let whine_f = 580.0 + 420.0 * (-t * 7.5).exp();
                ph_whine += TAU * whine_f / SAMPLE_RATE_F;
                let whine = (ph_whine.sin() * 0.65 + (ph_whine * 2.0).sin() * 0.25 + (ph_whine * 3.0).sin() * 0.12)
                    * attack_release(t, 0.006, 6.2);
                // Magnetic recoil punch
                let sub_f = 52.0 + 120.0 * (-t * 28.0).exp();
                ph_sub += TAU * sub_f / SAMPLE_RATE_F;
                let sub = ph_sub.sin() * attack_release(t, 0.002, 10.5);
                // Crisp plasma ionization snap
                let (_, _, hp) = svf_a.process(rng.white(), 2400.0, 1.1);
                let snap = hp * attack_release(t, 0.0004, 58.0);
                *out = soft_sat(arc * 0.72 + whine * 0.55 + sub * 0.75 + snap * 0.90, 1.45);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::AnnihilationPlasma => {
            let mut ph_sub = 0.0f32;
            let mut ph_warp = 0.0f32;
            let mut ph_fm = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Deep seismic plasma sub-drop (118 Hz -> 21 Hz)
                let f_sub = 21.0 + 97.0 * (-t * 7.0).exp();
                ph_sub += TAU * f_sub / SAMPLE_RATE_F;
                let sub = (ph_sub.sin() + 0.35 * (ph_sub * 2.0).sin()) * attack_release(t, 0.004, 2.7);
                // Dimensional warp sweep + harmonic distortion
                let f_fm = 95.0 + 340.0 * (-t * 5.0).exp();
                ph_fm += TAU * f_fm / SAMPLE_RATE_F;
                let f_warp = 180.0 + 920.0 * (-t * 9.5).exp() + 180.0 * ph_fm.sin();
                ph_warp += TAU * f_warp.max(40.0) / SAMPLE_RATE_F;
                let warp = ph_warp.sin() * attack_release(t, 0.003, 5.2);
                // Gated electric crackle bursts
                let gate = ((t * 52.0).sin() * (t * 89.0).cos()).abs().powf(1.8);
                let (_, bp, hp) = svf_a.process(rng.white(), 1800.0 + 1200.0 * gate, 1.6);
                let crackle = (bp * 0.65 + hp * 0.55) * (0.35 + 0.65 * gate) * attack_release(t, 0.001, 4.4);
                let (tail, _, _) = svf_b.process(pink.next(&mut rng), 260.0, 0.9);
                *out = soft_sat(sub * 1.15 + warp * 0.65 + crackle * 0.85 + tail * attack_release(t, 0.02, 2.6) * 0.8, 1.65);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::AutocannonBurst => {
            let mut phase = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let f = 78.0 + 210.0 * (-t * 68.0).exp();
                phase += TAU * f / SAMPLE_RATE_F;
                let thump = phase.sin() * attack_release(t, 0.0008, 28.0);
                let (_, bp, hp) = svf_a.process(rng.white(), 1650.0, 1.0);
                let snap = (bp * 0.8 + hp * 0.35) * attack_release(t, 0.0005, 52.0);
                let (body, _, _) = svf_b.process(pink.next(&mut rng), 620.0, 0.8);
                *out = soft_sat(thump * 0.95 + snap * 1.05 + body * attack_release(t, 0.002, 22.0) * 0.65, 1.5);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::LaserBeam => {
            let mut ph1 = 0.0f32;
            let mut ph2 = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let f = 460.0 + 380.0 * (-t * 14.0).exp();
                ph1 += TAU * f / SAMPLE_RATE_F;
                ph2 += TAU * (f * 2.01) / SAMPLE_RATE_F;
                let beam = (ph1.sin() * 0.65 + ph2.sin() * 0.35) * attack_release(t, 0.004, 9.5);
                let (_, _, hp) = svf_a.process(rng.white(), 3000.0, 1.2);
                let sizzle = hp * attack_release(t, 0.002, 13.0) * 0.42;
                *out = soft_sat(beam * 0.9 + sizzle, 1.25);
            }
            master_samples(&mut buf, MASTER_PEAK * 0.85, true);
        }

        SfxKind::KineticImpact => {
            let mut ph_thud = 0.0f32;
            let mut ph_m1 = 0.0f32;
            let mut ph_m2 = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Heavy armor/concrete impact thud
                let f = 42.0 + 150.0 * (-t * 36.0).exp();
                ph_thud += TAU * f / SAMPLE_RATE_F;
                let thud = ph_thud.sin() * attack_release(t, 0.001, 13.0);
                // Short metallic ring overtone
                ph_m1 += TAU * 640.0 / SAMPLE_RATE_F;
                ph_m2 += TAU * 1015.0 / SAMPLE_RATE_F;
                let clang = (ph_m1.sin() * 0.55 + ph_m2.sin() * 0.45) * attack_release(t, 0.0005, 24.0);
                // Concrete/spall crunch
                let (_, bp, _) = svf_a.process(rng.white(), 920.0 * (-t * 8.0).exp() + 260.0, 0.9);
                let crunch = bp * attack_release(t, 0.001, 16.0);
                *out = soft_sat(thud * 1.15 + clang * 0.42 + crunch * 0.95, 1.5);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::ShieldDeflect => {
            let mut ph1 = 0.0f32;
            let mut ph2 = 0.0f32;
            let mut ph3 = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Crystalline harmonic deflect ping with slight upward shimmer
                let bend = 1.0 + 0.08 * (1.0 - (-t * 18.0).exp());
                ph1 += TAU * (720.0 * bend) / SAMPLE_RATE_F;
                ph2 += TAU * (1140.0 * bend) / SAMPLE_RATE_F;
                ph3 += TAU * (1890.0 * bend) / SAMPLE_RATE_F;
                let shimmer = (ph1.sin() * 0.52 + ph2.sin() * 0.34 + ph3.sin() * 0.22)
                    * (0.85 + 0.15 * (TAU * 36.0 * t).sin())
                    * attack_release(t, 0.0015, 7.8);
                let (_, bp, _) = svf_a.process(rng.white(), 2600.0 - 1100.0 * (t / 0.42), 2.4);
                let scatter = bp * attack_release(t, 0.001, 14.0) * 0.55;
                *out = soft_sat(shimmer * 1.05 + scatter, 1.25);
            }
            master_samples(&mut buf, MASTER_PEAK * 0.88, true);
        }

        SfxKind::ShieldCollapse => {
            let mut ph_sweep = 0.0f32;
            let mut ph_sub = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Power-down sweep (940 Hz -> 52 Hz)
                let f = 52.0 + 890.0 * (-t * 4.6).exp();
                ph_sweep += TAU * f / SAMPLE_RATE_F;
                let sweep = (ph_sweep.sin() * 0.7 + (ph_sweep * 1.5).sin() * 0.3)
                    * attack_release(t, 0.003, 3.2);
                // Capacitor collapse thud
                let f_sub = 34.0 + 70.0 * (-t * 9.0).exp();
                ph_sub += TAU * f_sub / SAMPLE_RATE_F;
                let sub = ph_sub.sin() * attack_release(t, 0.006, 4.5);
                // Electric sputter
                let sputter_gate = ((t * 44.0).sin() > 0.2) as u8 as f32;
                let (_, bp, _) = svf_a.process(rng.white(), 1500.0 * (-t * 2.0).exp() + 450.0, 1.8);
                let sputter = bp * (0.3 + 0.7 * sputter_gate) * attack_release(t, 0.002, 5.0);
                *out = soft_sat(sweep * 0.85 + sub * 0.80 + sputter * 0.65, 1.45);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::NuclearDetonation => {
            let mut ph_sub1 = 0.0f32;
            let mut ph_sub2 = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Colossal seismic sub-bass drop (72 -> 18 Hz)
                let f1 = 18.0 + 54.0 * (-t * 3.8).exp();
                let f2 = 31.0 + 62.0 * (-t * 6.0).exp();
                ph_sub1 += TAU * f1 / SAMPLE_RATE_F;
                ph_sub2 += TAU * f2 / SAMPLE_RATE_F;
                let seismic = (ph_sub1.sin() * 0.78 + ph_sub2.sin() * 0.42) * attack_release(t, 0.005, 1.65);
                // Shockwave transient crack
                let (_, crack_bp, crack_hp) = svf_a.process(rng.white(), 1200.0 * (-t * 8.0).exp() + 180.0, 0.75);
                let shock = (crack_bp * 0.8 + crack_hp * 0.35) * attack_release(t, 0.001, 14.0);
                // Secondary thermal roar swelling around 90 ms
                let swell = (1.0 - (-t * 14.0).exp()) * (-t * 1.45).exp();
                let p = pink.next(&mut rng);
                let (roar, _, _) = svf_b.process(p, 420.0 * (-t * 1.2).exp() + 85.0, 0.7);
                *out = soft_sat(seismic * 1.25 + shock * 1.05 + roar * swell * 1.35, 1.8);
            }
            master_samples(&mut buf, MASTER_PEAK, true);
        }

        SfxKind::StructuralCollapse => {
            let mut ph_thud = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Initial masonry fracture + cascading rubble pulses
                let f = 48.0 + 65.0 * (-t * 10.0).exp();
                ph_thud += TAU * f / SAMPLE_RATE_F;
                let frac = ph_thud.sin() * attack_release(t, 0.003, 9.0);
                let cluster = 0.45
                    + 0.30 * (TAU * 7.5 * t).sin().abs()
                    + 0.25 * (TAU * 13.2 * t + 1.1).sin().abs();
                let p = pink.next(&mut rng);
                let (low_rubble, mid_rubble, _) = svf_a.process(p, 290.0 * (-t * 1.5).exp() + 120.0, 0.9);
                let (_, grit, _) = svf_b.process(rng.white(), 860.0, 1.1);
                let env = attack_release(t, 0.015, 2.5) * cluster;
                *out = soft_sat(frac * 0.75 + (low_rubble * 1.25 + mid_rubble * 0.70 + grit * 0.35) * env, 1.55);
            }
            master_samples(&mut buf, MASTER_PEAK * 0.92, true);
        }

        SfxKind::TreeFall => {
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Double fibrous timber crack at t=0 and t=0.055s
                let crack1 = attack_release(t, 0.0005, 55.0);
                let crack2 = if t > 0.055 {
                    attack_release(t - 0.055, 0.0008, 42.0) * 0.75
                } else {
                    0.0
                };
                let (_, wood_bp, _) = svf_a.process(rng.white(), 780.0 + 620.0 * crack1, 2.2);
                let snap = wood_bp * (crack1 + crack2);
                // Pine foliage swoosh & soft ground brush
                let swoosh_env = (t / 0.14).clamp(0.0, 1.0) * (-((t - 0.10).max(0.0)) * 5.2).exp();
                let (_, leaves_bp, _) = svf_b.process(pink.next(&mut rng), 1150.0 - 650.0 * (t / 0.58), 0.95);
                *out = soft_sat(snap * 1.15 + leaves_bp * swoosh_env * 0.90, 1.4);
            }
            master_samples(&mut buf, MASTER_PEAK * 0.90, true);
        }

        SfxKind::WaterSplash => {
            let mut ph = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                // Liquid impact plop
                let f = 130.0 + 240.0 * (-t * 28.0).exp();
                ph += TAU * f / SAMPLE_RATE_F;
                let plop = ph.sin() * attack_release(t, 0.002, 20.0);
                // Foaming spray / steam hiss
                let (_, spray, _) = svf_a.process(pink.next(&mut rng), 1850.0 - 1100.0 * (t / 0.40), 1.0);
                let hiss = spray * attack_release(t, 0.012, 6.2);
                *out = soft_sat(plop * 0.65 + hiss * 0.95, 1.25);
            }
            master_samples(&mut buf, MASTER_PEAK * 0.84, true);
        }

        SfxKind::UiClick => {
            let mut ph1 = 0.0f32;
            let mut ph2 = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                ph1 += TAU * 2350.0 / SAMPLE_RATE_F;
                ph2 += TAU * 3920.0 / SAMPLE_RATE_F;
                let detent = (ph1.sin() * 0.65 + ph2.sin() * 0.35) * attack_release(t, 0.0004, 125.0);
                let (_, tick_bp, _) = svf_a.process(rng.white(), 3100.0, 2.0);
                let impulse = tick_bp * attack_release(t, 0.0003, 210.0) * 0.45;
                *out = detent + impulse;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.75, true);
        }

        SfxKind::UiConfirm => {
            // Crisp two-tone tactical confirmation chime (A5 -> D6)
            let split = 0.052f32;
            let mut ph = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let (freq, env) = if t < split {
                    (880.0, attack_release(t, 0.003, 22.0))
                } else {
                    (1174.66, attack_release(t - split, 0.003, 18.0))
                };
                ph += TAU * freq / SAMPLE_RATE_F;
                *out = (ph.sin() * 0.78 + (ph * 2.0).sin() * 0.18) * env;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.78, true);
        }

        SfxKind::BuildComplete => {
            // Warm ascending 3-note triad chime (C5 -> E5 -> G5)
            let mut ph = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let (freq, local_t) = if t < 0.075 {
                    (523.25, t)
                } else if t < 0.15 {
                    (659.25, t - 0.075)
                } else {
                    (783.99, t - 0.15)
                };
                ph += TAU * freq / SAMPLE_RATE_F;
                let env = attack_release(local_t, 0.004, if t >= 0.15 { 11.0 } else { 18.0 });
                *out = (ph.sin() * 0.72 + (ph * 2.0).sin() * 0.22 + (ph * 3.0).sin() * 0.06) * env;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.80, true);
        }

        SfxKind::UiError => {
            // Low tactical double-beep (210 Hz -> 165 Hz), muted triangle/sine blend
            let mut ph = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let (freq, env) = if t < 0.085 {
                    (210.0, attack_release(t, 0.003, 24.0))
                } else if t < 0.10 {
                    (165.0, 0.0)
                } else {
                    (165.0, attack_release(t - 0.10, 0.003, 22.0))
                };
                ph += TAU * freq / SAMPLE_RATE_F;
                let raw = ph.sin() * 0.72 + (ph * 3.0).sin() * 0.20 + (ph * 5.0).sin() * 0.08;
                let (lp, _, _) = svf_a.process(raw, 720.0, 0.9);
                *out = lp * env;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.78, true);
        }

        SfxKind::AmbientWind => {
            // Seamless crossfaded low-volume atmospheric wind & distant battlefield air bed.
            let xfade = ((SAMPLE_RATE_F * 0.35) as usize).min(n / 4);
            let mut raw = vec![0.0f32; n + xfade];
            let mut ph_air = 0.0f32;
            for (i, out) in raw.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let lfo = 0.5 + 0.5 * (TAU * (t / kind.duration_secs())).sin();
                let cutoff = 190.0 + 210.0 * lfo;
                let p = pink.next(&mut rng);
                let (lp, bp, _) = svf_a.process(p, cutoff, 0.85);
                ph_air += TAU * (58.0 + 8.0 * lfo) / SAMPLE_RATE_F;
                let sub_air = ph_air.sin() * 0.08;
                *out = lp * 0.82 + bp * 0.24 + sub_air;
            }
            // Equal-power overlap-add wraparound for click-free infinite looping
            for i in 0..n {
                buf[i] = raw[i];
            }
            for i in 0..xfade {
                let frac = i as f32 / xfade.max(1) as f32;
                let fade_in = (frac * std::f32::consts::FRAC_PI_2).sin();
                let fade_out = (frac * std::f32::consts::FRAC_PI_2).cos();
                buf[i] = raw[i] * fade_in + raw[n + i] * fade_out;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.65, false);
        }

        SfxKind::RailWheelClack => {
            // Seamless steel wheel-on-rail bed with rhythmic bogie double-clack ("da-dum ... da-dum").
            let xfade = ((SAMPLE_RATE_F * 0.14) as usize).min(n / 6);
            let mut raw = vec![0.0f32; n + xfade];
            let mut ph_hum = 0.0f32;
            let period = kind.duration_secs() * 0.5; // two bogie pairs per loop
            for (i, out) in raw.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let cyc = t % period;
                // Double joint strike at 0.04s and 0.17s within each half-period.
                let hit1 = if cyc >= 0.04 {
                    attack_release(cyc - 0.04, 0.0015, 38.0)
                } else {
                    0.0
                };
                let hit2 = if cyc >= 0.17 {
                    attack_release(cyc - 0.17, 0.0015, 34.0)
                } else {
                    0.0
                };
                let clack_env = hit1 + hit2 * 0.85;
                let p = pink.next(&mut rng);
                let (lp_roll, bp_clack, _) = svf_a.process(p, 165.0 + 950.0 * clack_env, 1.4);
                let metal = ((TAU * 420.0 * cyc).sin() * 0.45 + (TAU * 870.0 * cyc).sin() * 0.30)
                    * clack_env;
                ph_hum += TAU * 64.0 / SAMPLE_RATE_F;
                *out = soft_sat(lp_roll * 0.52 + ph_hum.sin() * 0.12 + bp_clack * 0.55 + metal * 0.35, 1.15);
            }
            for i in 0..n {
                buf[i] = raw[i];
            }
            for i in 0..xfade {
                let frac = i as f32 / xfade.max(1) as f32;
                let fade_in = (frac * std::f32::consts::FRAC_PI_2).sin();
                let fade_out = (frac * std::f32::consts::FRAC_PI_2).cos();
                buf[i] = raw[i] * fade_in + raw[n + i] * fade_out;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.72, false);
        }

        SfxKind::RailHorn => {
            // Heavy two-chime industrial electric locomotive horn (D3 146.8 Hz + F#3 185.0 Hz).
            let mut ph1 = 0.0f32;
            let mut ph2 = 0.0f32;
            let dur = kind.duration_secs();
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let env = if t < 0.06 {
                    t / 0.06
                } else if t < dur - 0.22 {
                    1.0
                } else {
                    ((dur - t) / 0.22).clamp(0.0, 1.0)
                };
                let vib = 1.0 + 0.004 * (TAU * 5.2 * t).sin();
                ph1 += TAU * 146.83 * vib / SAMPLE_RATE_F;
                ph2 += TAU * 185.00 * vib / SAMPLE_RATE_F;
                let brass1 = ph1.sin() * 0.58 + (ph1 * 2.0).sin() * 0.28 + (ph1 * 3.0).sin() * 0.14;
                let brass2 = ph2.sin() * 0.55 + (ph2 * 2.0).sin() * 0.26 + (ph2 * 3.0).sin() * 0.12;
                let air = rng.white() * 0.06;
                let (lp, _, _) = svf_a.process((brass1 + brass2) * 0.55 + air, 980.0, 0.9);
                *out = soft_sat(lp, 1.45) * env;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.82, true);
        }

        SfxKind::RailBrakeHiss => {
            // Pressurized air brake release hiss + faint steel shoe squeal.
            let mut ph_squeal = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let env = attack_release(t, 0.012, 5.2);
                let (_, bp_hiss, hp_hiss) = svf_a.process(rng.white(), 2400.0 - 900.0 * t, 0.95);
                ph_squeal += TAU * (1920.0 - 240.0 * t) / SAMPLE_RATE_F;
                let squeal = ph_squeal.sin() * 0.14 * attack_release(t, 0.03, 9.0);
                *out = (bp_hiss * 0.65 + hp_hiss * 0.35 + squeal) * env;
            }
            master_samples(&mut buf, MASTER_PEAK * 0.78, true);
        }

        SfxKind::RailCouplerClank => {
            // Heavy forged steel coupler latch impact + low resonance ring.
            let mut ph1 = 0.0f32;
            let mut ph2 = 0.0f32;
            for (i, out) in buf.iter_mut().enumerate() {
                let t = i as f32 / SAMPLE_RATE_F;
                let imp = attack_release(t, 0.001, 24.0);
                let ring = attack_release(t, 0.002, 11.0);
                ph1 += TAU * 238.0 / SAMPLE_RATE_F;
                ph2 += TAU * 612.0 / SAMPLE_RATE_F;
                let (_, bp, _) = svf_a.process(rng.white(), 1200.0, 1.8);
                *out = soft_sat(
                    bp * imp * 0.72 + (ph1.sin() * 0.55 + ph2.sin() * 0.35) * ring * 0.55,
                    1.35,
                );
            }
            master_samples(&mut buf, MASTER_PEAK * 0.84, true);
        }
    }

    buf
}

/// Synthesize a complete WAV buffer (44-byte RIFF/WAVE header + 16-bit PCM mono) for `kind`.
pub fn synthesize_wav(kind: SfxKind) -> Arc<[u8]> {
    let samples = synthesize_samples(kind);
    encode_wav_mono_16(&samples).into()
}

/// Optional override hook for future `assets/packs/audio_sfx.vpak` (`ASFX` v1) content packs.
///
/// Format (when present):
/// - Magic `b"ASFX"` (4 bytes)
/// - Version `1u32` LE (4 bytes)
/// - Entry count `u32` LE (4 bytes)
/// - Repeated entries: `key_len: u16`, `key_utf8`, `data_len: u32`, `audio_bytes` (WAV/OGG).
///
/// Returns an empty map silently when the optional pack is not present.
pub fn try_load_override_pack() -> BTreeMap<SfxKind, Arc<[u8]>> {
    try_load_override_pack_from(Path::new("assets/packs/audio_sfx.vpak"))
}

fn is_decodable_audio(bytes: &Arc<[u8]>) -> bool {
    let source = AudioSource {
        bytes: Arc::clone(bytes),
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut decoder = source.decoder();
        decoder.next().is_some()
    }))
    .unwrap_or(false)
}

pub fn try_load_override_pack_from(path: &Path) -> BTreeMap<SfxKind, Arc<[u8]>> {
    let Ok(meta) = std::fs::metadata(path) else {
        return BTreeMap::new();
    };
    if !meta.is_file() || meta.len() < 12 || meta.len() > MAX_PACK_BYTES {
        return BTreeMap::new();
    }
    let Ok(bytes) = std::fs::read(path) else {
        return BTreeMap::new();
    };
    if bytes.len() < 12 || (bytes.len() as u64) > MAX_PACK_BYTES || &bytes[0..4] != b"ASFX" {
        return BTreeMap::new();
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 1 {
        return BTreeMap::new();
    }
    let count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if count > MAX_PACK_ENTRIES {
        return BTreeMap::new();
    }

    let mut pos = 12usize;
    let mut parsed: Vec<(Option<SfxKind>, std::ops::Range<usize>)> = Vec::with_capacity(count);
    for _ in 0..count {
        let Some(key_len_end) = pos.checked_add(2) else {
            return BTreeMap::new();
        };
        if key_len_end > bytes.len() {
            return BTreeMap::new();
        }
        let key_len = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        pos = key_len_end;
        if key_len == 0 {
            return BTreeMap::new();
        }
        let Some(key_end) = pos.checked_add(key_len) else {
            return BTreeMap::new();
        };
        let Some(data_len_end) = key_end.checked_add(4) else {
            return BTreeMap::new();
        };
        if data_len_end > bytes.len() {
            return BTreeMap::new();
        }
        let Ok(key) = std::str::from_utf8(&bytes[pos..key_end]) else {
            return BTreeMap::new();
        };
        let data_len = u32::from_le_bytes([
            bytes[key_end],
            bytes[key_end + 1],
            bytes[key_end + 2],
            bytes[key_end + 3],
        ]) as usize;
        pos = data_len_end;
        if data_len == 0 || data_len > MAX_ENTRY_BYTES {
            return BTreeMap::new();
        }
        let Some(data_end) = pos.checked_add(data_len) else {
            return BTreeMap::new();
        };
        if data_end > bytes.len() {
            return BTreeMap::new();
        }
        let kind = SfxKind::ALL.iter().copied().find(|k| k.pack_key() == key);
        parsed.push((kind, pos..data_end));
        pos = data_end;
    }

    // Reject truncated or trailing-garbage containers atomically.
    if pos != bytes.len() {
        return BTreeMap::new();
    }

    let mut out = BTreeMap::new();
    for (kind, range) in parsed {
        let Some(kind) = kind else {
            continue;
        };
        let audio: Arc<[u8]> = Arc::from(&bytes[range]);
        if is_decodable_audio(&audio) {
            out.insert(kind, audio);
        }
    }
    out
}

/// Build the full studio SFX bank in memory using pre-loaded overrides (falling back to procedural synth).
pub fn build_wav_bank_with_overrides(
    mut overrides: BTreeMap<SfxKind, Arc<[u8]>>,
) -> [Arc<[u8]>; SfxKind::COUNT] {
    std::array::from_fn(|i| {
        let kind = SfxKind::ALL[i];
        overrides
            .remove(&kind)
            .unwrap_or_else(|| synthesize_wav(kind))
    })
}

/// Build the full studio SFX bank in memory (procedural synth + optional `.vpak` overrides).
pub fn build_wav_bank() -> [Arc<[u8]>; SfxKind::COUNT] {
    build_wav_bank_with_overrides(try_load_override_pack())
}
