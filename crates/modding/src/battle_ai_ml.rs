//! Pure-integer INT8 tactical battle AI weights and deterministic inference.
//!
//! `TargetHead` (`24 -> 20 -> 4`, `SCReLU` activation) scores candidate `(actor, target)` pairs
//! for focus-fire, voxel terrain LOS / occlusion awareness, kiting, flanking, and shield/ally cover.
//! Dimensions (`24`, `20`, `4`) are exact multiples of `4` so the exact same weights run bit-for-bit
//! identically on CPU and on the verified `WGSL dot4I8Packed` GPU batch engine (`gpu::ml_batch`).
//!
//! Determinism contract (`CLAUDE.md`): zero floating-point types, zero hash containers, only
//! explicit saturating / wrapping integer operations.

use serde::{Deserialize, Serialize};

pub const TGT_IN: usize = 24;
pub const TGT_HID: usize = 20;
pub const TGT_OUT: usize = 4;
/// A policy of this version prefers armed targets with an immediate firing solution.
pub const FIRE_PRIORITY_VERSION: u32 = 2;
/// A policy of this version scores flank destinations with TargetHead.
pub const LEARNED_FLANK_VERSION: u32 = 3;
/// A policy of this version gives diminishing focus credit for repeated target assignments.
pub const DISTRIBUTED_FOCUS_VERSION: u32 = 4;
/// A policy of this version may choose a lateral waypoint during the approach to a target.
pub const APPROACH_FLANK_VERSION: u32 = 5;
/// A policy of this version defers an early terrain flank when TargetHead predicts against it.
pub const GATED_APPROACH_VERSION: u32 = 6;
/// A policy of this version combines immediate fire priority and the learned approach.
pub const FIRE_PRIORITY_APPROACH_VERSION: u32 = 7;
/// A policy of this version uses learned orders until a field unit reaches weapon range.
pub const PRE_CONTACT_APPROACH_VERSION: u32 = 8;
/// A policy of this version ranks targets using the previous orders of its allies.
pub const SNAPSHOT_FOCUS_APPROACH_VERSION: u32 = 9;
/// A policy of this version plans orders for units closest to weapon contact first.
pub const CONTACT_ORDER_APPROACH_VERSION: u32 = 10;
/// A policy of this version keeps Rules target assignments and permits selected learned moves.
pub const RULES_MOVEMENT_VERSION: u32 = 11;
/// A policy of this version finds an artillery firing position beyond a shield boundary.
pub const ARTILLERY_SHIELD_EXIT_VERSION: u32 = 12;
/// A policy of this version prefers a shield exit with fewer exposed firing lines.
pub const ARTILLERY_STANDOFF_EXIT_VERSION: u32 = 13;
/// A policy of this version defers discretionary movement until after a clear shot.
pub const FIRE_THEN_MOVE_VERSION: u32 = 14;
/// A policy of this version keeps the next clear artillery shot during a base siege.
pub const SIEGE_FIRE_THEN_MOVE_VERSION: u32 = 15;
/// A policy of this version prices horizontal aim time in the target score.
pub const AIM_WAIT_VERSION: u32 = 16;
/// Same aim estimate with a larger influence on the chosen target.
pub const STRONG_AIM_WAIT_VERSION: u32 = 17;
/// Unified production Hybrid policy: combines clear-shot priority, active charge/burst lock,
/// turret aim-wait pricing, capacity-aware salvo fire distribution, artillery shield-dome
/// standoff exit, pre-contact/occluded approach flanking, and strict reload-window movement gating.
pub const SALVO_HYBRID_VERSION: u32 = 18;
pub const MAX_BIAS: i16 = 4096;
pub const MAX_RON_BYTES: usize = 1_048_576;

/// Operating mode of the tactical battle AI controller.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum BattleAiMode {
    /// Classical rule-based `ai::Rules` only (zero neural evaluation).
    #[serde(alias = "rules", alias = "classical", alias = "plain", alias = "off")]
    Rules = 0,
    /// Hybrid mode: rule-based guard/emplacement safety gates combined with `INT8` tactical
    /// `TargetHead` for focus-fire, voxel LOS flanking, kiting, and shield/ally cover.
    #[default]
    #[serde(alias = "hybrid", alias = "both", alias = "auto")]
    Hybrid = 1,
    /// Full ML tactical scoring across all eligible combat actors.
    #[serde(alias = "ml", alias = "neural", alias = "full_ml")]
    Ml = 2,
}

impl BattleAiMode {
    pub const ALL: [Self; 3] = [Self::Rules, Self::Hybrid, Self::Ml];

    pub fn from_token(raw: &str) -> Option<Self> {
        if raw.eq_ignore_ascii_case("rules")
            || raw.eq_ignore_ascii_case("classical")
            || raw.eq_ignore_ascii_case("plain")
            || raw.eq_ignore_ascii_case("off")
            || raw == "0"
        {
            Some(Self::Rules)
        } else if raw.eq_ignore_ascii_case("hybrid")
            || raw.eq_ignore_ascii_case("both")
            || raw.eq_ignore_ascii_case("auto")
            || raw == "1"
        {
            Some(Self::Hybrid)
        } else if raw.eq_ignore_ascii_case("ml")
            || raw.eq_ignore_ascii_case("neural")
            || raw.eq_ignore_ascii_case("full_ml")
            || raw.eq_ignore_ascii_case("full-ml")
            || raw == "2"
        {
            Some(Self::Ml)
        } else {
            None
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rules => "Rules",
            Self::Hybrid => "Hybrid",
            Self::Ml => "Ml",
        }
    }

    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::Hybrid => "hybrid",
            Self::Ml => "ml",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RawLayer {
    pub in_dim: usize,
    pub out_dim: usize,
    pub w: Vec<i8>,
    pub b: Vec<i16>,
}

impl RawLayer {
    pub fn zeros(in_dim: usize, out_dim: usize) -> Self {
        Self {
            in_dim,
            out_dim,
            w: vec![0; in_dim * out_dim],
            b: vec![0; out_dim],
        }
    }

    pub fn validate(&self, in_dim: usize, out_dim: usize, name: &str) -> Result<(), String> {
        if self.in_dim != in_dim || self.out_dim != out_dim {
            return Err(format!(
                "{name}: expected {in_dim}->{out_dim}, got {}->{}",
                self.in_dim, self.out_dim
            ));
        }
        if self.w.len() != in_dim * out_dim {
            return Err(format!(
                "{name}: expected {} weights, got {}",
                in_dim * out_dim,
                self.w.len()
            ));
        }
        if self.b.len() != out_dim {
            return Err(format!(
                "{name}: expected {out_dim} biases, got {}",
                self.b.len()
            ));
        }
        if self.w.iter().any(|&w| w == i8::MIN) {
            return Err(format!(
                "{name}: weight -128 (i8::MIN) is forbidden; weights must be in -127..=127"
            ));
        }
        if self.b.iter().any(|&b| !(-MAX_BIAS..=MAX_BIAS).contains(&b)) {
            return Err(format!(
                "{name}: bias out of bounds [-{MAX_BIAS}..={MAX_BIAS}]"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Tuning {
    pub enabled: bool,
    #[serde(default)]
    pub mode: BattleAiMode,
    pub version: u32,
    /// Weight (`0..=1000`) scaling `TargetHead` `out[0]` into tactical score units.
    pub target_weight_milli: i32,
    /// Extra tactical penalty (`0..=4000` world units) when terrain occludes direct LOS.
    pub los_block_penalty: i32,
    /// Extra focus-fire bonus (`0..=2000` world units) per ally already focusing a target.
    pub focus_bonus: i32,
    /// Extra bonus (`0..=2000` world units) for finishing damaged / leg-crippled targets.
    pub wounded_finish_bonus: i32,
    /// Minimum `out[1]` (`0..=127`) to trigger tactical kiting / standoff retreat.
    pub kite_threshold: i32,
    /// Minimum `out[2]` (`0..=127`) to trigger perpendicular flanking around blocking terrain.
    pub flank_threshold: i32,
    /// Minimum `out[3]` (`0..=127`) to retreat into a standing shield dome or behind healthy allies.
    pub cover_threshold: i32,
    /// Step size in world units (`40..=600`) for kite / flank maneuver waypoints.
    pub kite_step: i32,
    pub target_l1: RawLayer,
    pub target_l2: RawLayer,
}

impl Tuning {
    pub fn disabled_zero() -> Self {
        Self {
            enabled: false,
            mode: BattleAiMode::Rules,
            version: 1,
            target_weight_milli: 0,
            los_block_penalty: 0,
            focus_bonus: 0,
            wounded_finish_bonus: 0,
            kite_threshold: 64,
            flank_threshold: 64,
            cover_threshold: 64,
            kite_step: 180,
            target_l1: RawLayer::zeros(TGT_IN, TGT_HID),
            target_l2: RawLayer::zeros(TGT_HID, TGT_OUT),
        }
    }

    /// Return a copy of these weights configured for the requested [`BattleAiMode`].
    pub fn with_mode(&self, mode: BattleAiMode) -> Self {
        let mut copy = self.clone();
        copy.mode = mode;
        copy.enabled = !matches!(mode, BattleAiMode::Rules);
        copy
    }

    #[inline]
    pub const fn effective_mode(&self) -> BattleAiMode {
        if !self.enabled || matches!(self.mode, BattleAiMode::Rules) {
            BattleAiMode::Rules
        } else {
            self.mode
        }
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        !matches!(self.effective_mode(), BattleAiMode::Rules)
    }

    pub fn from_ron(src: &str) -> Result<Self, String> {
        if src.len() > MAX_RON_BYTES {
            return Err(format!(
                "battle_ai_ml RON exceeds max size ({} > {MAX_RON_BYTES} bytes)",
                src.len()
            ));
        }
        let value: Self = ron::from_str(src).map_err(|e| e.to_string())?;
        value.validate()?;
        Ok(value)
    }

    pub fn to_ron_string(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::new().compact_arrays(true))
            .map_err(|e| e.to_string())
    }

    pub fn stock() -> Self {
        Self::from_ron(include_str!("../../../data/battle-ai-ml.ron"))
            .expect("stock data/battle-ai-ml.ron must be valid")
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version == 0
            || !(0..=1000).contains(&self.target_weight_milli)
            || !(0..=4000).contains(&self.los_block_penalty)
            || !(0..=2000).contains(&self.focus_bonus)
            || !(0..=2000).contains(&self.wounded_finish_bonus)
            || !(0..=127).contains(&self.kite_threshold)
            || !(0..=127).contains(&self.flank_threshold)
            || !(0..=127).contains(&self.cover_threshold)
            || !(40..=600).contains(&self.kite_step)
        {
            return Err("invalid battle_ai_ml tuning bounds".into());
        }
        self.target_l1.validate(TGT_IN, TGT_HID, "target_l1")?;
        self.target_l2.validate(TGT_HID, TGT_OUT, "target_l2")?;
        Ok(())
    }

    /// Evaluate `TargetHead` (`24 -> 20 -> 4`, `INT8 SCReLU`).
    /// Bit-exact match to `gpu::ml_batch::PackedMlp` (`WGSL dot4I8Packed`).
    #[inline]
    pub fn eval_target(&self, x: &[i8; TGT_IN]) -> [i8; TGT_OUT] {
        let mut h = [0i8; TGT_HID];
        dense_screlu::<TGT_IN, TGT_HID>(&self.target_l1.w, &self.target_l1.b, x, &mut h);
        let mut out = [0i8; TGT_OUT];
        dense_linear::<TGT_HID, TGT_OUT>(&self.target_l2.w, &self.target_l2.b, &h, &mut out);
        out
    }

    /// Evaluate a contiguous batch of `TargetHead` inputs on CPU while keeping L1 weights hot.
    /// Bit-exact match to per-item [`Self::eval_target`] and `gpu::ml_batch` (`WGSL dot4I8Packed`).
    pub fn eval_target_batch(&self, inputs: &[[i8; TGT_IN]], outputs: &mut [[i8; TGT_OUT]]) {
        assert_eq!(inputs.len(), outputs.len());
        for (x, out) in inputs.iter().zip(outputs.iter_mut()) {
            *out = self.eval_target(x);
        }
    }
}

/// 4-wide integer dot-product step matching `WGSL dot4I8Packed` bit-for-bit.
#[inline(always)]
fn dot4_i8_slice(a: &[i8], b: &[i8]) -> i32 {
    let a0 = i32::from(a[0]).wrapping_mul(i32::from(b[0]));
    let a1 = i32::from(a[1]).wrapping_mul(i32::from(b[1]));
    let a2 = i32::from(a[2]).wrapping_mul(i32::from(b[2]));
    let a3 = i32::from(a[3]).wrapping_mul(i32::from(b[3]));
    a0.wrapping_add(a1).wrapping_add(a2.wrapping_add(a3))
}

/// Pure-integer dense layer with `SCReLU`: `z = clamp(acc >> 6, 0, 127); out = (z * z) >> 7`.
/// Matches `gpu::ml_batch` (`WGSL dot4I8Packed`) bit-for-bit.
#[inline]
fn dense_screlu<const IN: usize, const OUT: usize>(
    w: &[i8],
    b: &[i16],
    x: &[i8; IN],
    out: &mut [i8; OUT],
) {
    let chunks = IN / 4;
    for j in 0..OUT {
        let mut acc: i32 = i32::from(b[j]).wrapping_shl(6);
        let row = &w[j * IN..(j + 1) * IN];
        for c in 0..chunks {
            let off = c * 4;
            acc = acc.wrapping_add(dot4_i8_slice(&row[off..off + 4], &x[off..off + 4]));
        }
        for i in (chunks * 4)..IN {
            acc = acc.wrapping_add(i32::from(row[i]).wrapping_mul(i32::from(x[i])));
        }
        let z = (acc >> 6).clamp(0, 127);
        out[j] = ((z * z) >> 7) as i8;
    }
}

/// Pure-integer linear output layer clamped symmetrically to `[-127..=127]`.
/// Matches `gpu::ml_batch` (`WGSL dot4I8Packed`) bit-for-bit.
#[inline]
fn dense_linear<const IN: usize, const OUT: usize>(
    w: &[i8],
    b: &[i16],
    x: &[i8; IN],
    out: &mut [i8; OUT],
) {
    let chunks = IN / 4;
    for j in 0..OUT {
        let mut acc: i32 = i32::from(b[j]).wrapping_shl(6);
        let row = &w[j * IN..(j + 1) * IN];
        for c in 0..chunks {
            let off = c * 4;
            acc = acc.wrapping_add(dot4_i8_slice(&row[off..off + 4], &x[off..off + 4]));
        }
        for i in (chunks * 4)..IN {
            acc = acc.wrapping_add(i32::from(row[i]).wrapping_mul(i32::from(x[i])));
        }
        out[j] = (acc >> 6).clamp(-127, 127) as i8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_battle_ai_ml_parses_and_eval_is_deterministic() {
        let t = Tuning::stock();
        assert!(t.validate().is_ok());
        assert_eq!(t.effective_mode(), BattleAiMode::Hybrid);
        let x = [
            40, 127, 0, 127, 0, 127, 64, 48, 32, 24, 80, 0, 127, 127, 64, -127, 110, 127, 0, 32,
            -127, 0, -127, 0,
        ];
        let a = t.eval_target(&x);
        let b = t.eval_target(&x);
        assert_eq!(a, b);
        for mode in BattleAiMode::ALL {
            let switched = t.with_mode(mode);
            assert_eq!(switched.effective_mode(), mode);
            assert_eq!(BattleAiMode::from_token(mode.slug()), Some(mode));
            assert_eq!(BattleAiMode::from_token(mode.as_str()), Some(mode));
        }
    }

    #[test]
    fn disabled_zero_roundtrips_ron() {
        let z = Tuning::disabled_zero();
        let ron = z.to_ron_string().unwrap();
        let parsed = Tuning::from_ron(&ron).unwrap();
        assert_eq!(z, parsed);
        assert!(!parsed.is_active());
    }

    #[test]
    fn rejects_i8_min_weight_out_of_range_bias_and_oversized_ron() {
        let mut t = Tuning::disabled_zero();
        t.target_l1.w[0] = i8::MIN;
        assert!(t.validate().is_err(), "i8::MIN weight in l1 must be rejected");

        let mut t = Tuning::disabled_zero();
        t.target_l2.w[0] = i8::MIN;
        assert!(t.validate().is_err(), "i8::MIN weight in l2 must be rejected");

        let mut t = Tuning::disabled_zero();
        t.target_l1.b[0] = MAX_BIAS;
        t.target_l2.b[0] = -MAX_BIAS;
        assert!(t.validate().is_ok(), "boundary biases +-MAX_BIAS must pass");

        t.target_l1.b[0] = MAX_BIAS + 1;
        assert!(t.validate().is_err(), "bias > MAX_BIAS must be rejected");

        let mut t = Tuning::disabled_zero();
        t.target_l2.b[0] = -MAX_BIAS - 1;
        assert!(t.validate().is_err(), "bias < -MAX_BIAS must be rejected");

        let oversized = " ".repeat(MAX_RON_BYTES + 1);
        assert!(
            Tuning::from_ron(&oversized).is_err(),
            "RON exceeding MAX_RON_BYTES must be rejected"
        );
    }
}
