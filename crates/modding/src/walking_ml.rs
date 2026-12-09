//! Quantized morphology-agnostic neural locomotion controller (`INT8` `SCReLU`).
//!
//! Designed for deterministic lockstep execution inside `sim_closure`:
//! - zero floating-point types or operations;
//! - `#![forbid(unsafe_code)]` inherited from crate root;
//! - symmetric `[-127..=127]` weights and `[0..=127]` `SCReLU` hidden activations
//!   accumulated via `i32::wrapping_add` (provably overflow-free and associative);
//! - shared per-leg encoder (`URMA`-style) pooled over arbitrary leg counts `1..=256`,
//!   preserving Level-1 `.vox + .ron` modding without per-unit retraining;
//! - explicit 3-mode controller selector (`LocomotionMode`: `Classical`, `Hybrid`, `Ml`).

use serde::Deserialize;

pub const LEG_IN: usize = 12;
pub const LEG_HID: usize = 16;
pub const LEG_EMB: usize = 8;

pub const MOTOR_IN: usize = 24;
pub const MOTOR_HID: usize = 20;
pub const MOTOR_OUT: usize = 6;

pub const FOOT_IN: usize = 16;
pub const FOOT_HID: usize = 16;
pub const FOOT_OUT: usize = 1;

pub const LIMP_HULL_IN: usize = 24;
pub const LIMP_HULL_HID: usize = 16;
pub const LIMP_HULL_OUT: usize = 4;

pub const LIMP_LEG_IN: usize = 24;
pub const LIMP_LEG_HID: usize = 16;
pub const LIMP_LEG_OUT: usize = 3;

/// Level-2 exteroceptive terrain (`3x5`) + multi-walker traffic (`3x4`) + kinematic (`5`) steering head.
/// Dimensions `(32, 20, 4)` are exact multiples of 4 for zero-padding `WGSL dot4I8Packed` GPU batching.
pub const NAV_IN: usize = 32;
pub const NAV_HID: usize = 20;
pub const NAV_OUT: usize = 4;

/// Level-2 damaged-walker & detached-debris opening route head (`[direct, wide_away, back_short_away, _]`).
/// Dimensions `(24, 16, 4)` are exact multiples of 4 for zero-padding `WGSL dot4I8Packed` GPU batching.
pub const DMG_ROUTE_IN: usize = 24;
pub const DMG_ROUTE_HID: usize = 16;
pub const DMG_ROUTE_OUT: usize = 4;

pub const MAX_BIAS: i16 = 16_384;

/// Runtime- and data-selectable walking controller mode (`ADR-892`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub enum LocomotionMode {
    #[serde(alias = "classical", alias = "plain", alias = "algo", alias = "off")]
    Classical = 0,
    #[default]
    #[serde(alias = "hybrid", alias = "both", alias = "auto")]
    Hybrid = 1,
    #[serde(alias = "ml", alias = "neural", alias = "full_ml")]
    Ml = 2,
}

impl LocomotionMode {
    pub const ALL: [Self; 3] = [Self::Classical, Self::Hybrid, Self::Ml];

    pub fn from_token(raw: &str) -> Option<Self> {
        if raw.eq_ignore_ascii_case("classical")
            || raw.eq_ignore_ascii_case("plain")
            || raw.eq_ignore_ascii_case("algo")
            || raw.eq_ignore_ascii_case("algorithm")
            || raw.eq_ignore_ascii_case("off")
            || raw == "0"
        {
            Some(Self::Classical)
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
            Self::Classical => "Classical",
            Self::Hybrid => "Hybrid",
            Self::Ml => "Ml",
        }
    }

    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Classical => "classical",
            Self::Hybrid => "hybrid",
            Self::Ml => "ml",
        }
    }
}

const fn default_enabled() -> bool {
    true
}
const fn default_nav_steer_max_deg() -> i32 {
    28
}
const fn default_nav_speed_min_pct() -> i32 {
    45
}

fn default_nav_l1() -> RawLayer {
    RawLayer {
        weights: vec![0; NAV_HID * NAV_IN],
        biases: vec![0; NAV_HID],
    }
}
fn default_nav_l2() -> RawLayer {
    RawLayer {
        weights: vec![0; NAV_OUT * NAV_HID],
        biases: vec![0; NAV_OUT],
    }
}
fn default_damage_route_l1() -> RawLayer {
    RawLayer {
        weights: vec![0; DMG_ROUTE_HID * DMG_ROUTE_IN],
        biases: vec![0; DMG_ROUTE_HID],
    }
}
fn default_damage_route_l2() -> RawLayer {
    RawLayer {
        weights: vec![0; DMG_ROUTE_OUT * DMG_ROUTE_HID],
        biases: vec![0; DMG_ROUTE_OUT],
    }
}

#[derive(Clone, Debug, Deserialize)]
struct RawLayer {
    weights: Vec<i8>,
    biases: Vec<i16>,
}

#[derive(Clone, Debug, Deserialize)]
struct RawTuning {
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default)]
    mode: LocomotionMode,
    motor_weight_milli: i32,
    #[serde(default)]
    quad_motor_weight_milli: i32,
    #[serde(default)]
    octo_motor_weight_milli: i32,
    foothold_weight_milli: i32,
    limp_sway_max_pct: i32,
    limp_speed_min_pct: i32,
    limp_stance_bias_max_pct: i32,
    limp_lift_max_pct: i32,
    limp_deadline_bias_max_milli: i32,
    #[serde(default)]
    nav_weight_milli: i32,
    #[serde(default = "default_nav_steer_max_deg")]
    nav_steer_max_deg: i32,
    #[serde(default = "default_nav_speed_min_pct")]
    nav_speed_min_pct: i32,
    leg_l1: RawLayer,
    leg_l2: RawLayer,
    motor_l1: RawLayer,
    motor_l2: RawLayer,
    foothold_l1: RawLayer,
    foothold_l2: RawLayer,
    limp_hull_l1: RawLayer,
    limp_hull_l2: RawLayer,
    limp_leg_l1: RawLayer,
    limp_leg_l2: RawLayer,
    #[serde(default = "default_nav_l1")]
    nav_l1: RawLayer,
    #[serde(default = "default_nav_l2")]
    nav_l2: RawLayer,
    #[serde(default)]
    damage_route_margin: i32,
    #[serde(default = "default_damage_route_l1")]
    damage_route_l1: RawLayer,
    #[serde(default = "default_damage_route_l2")]
    damage_route_l2: RawLayer,
}

/// Cache-line-aligned fixed-size `INT8` hierarchical locomotion network (`L2 + L1`, `~3.5 KB` in L1d).
#[repr(C, align(64))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tuning {
    pub enabled: bool,
    pub mode: LocomotionMode,
    pub motor_weight_milli: i32,
    pub quad_motor_weight_milli: i32,
    pub octo_motor_weight_milli: i32,
    pub foothold_weight_milli: i32,
    pub limp_sway_max_pct: i32,
    pub limp_speed_min_pct: i32,
    pub limp_stance_bias_max_pct: i32,
    pub limp_lift_max_pct: i32,
    pub limp_deadline_bias_max_milli: i32,
    pub nav_weight_milli: i32,
    pub nav_steer_max_deg: i32,
    pub nav_speed_min_pct: i32,
    pub damage_route_margin: i32,

    pub leg_w1: [i8; LEG_HID * LEG_IN],
    pub leg_b1: [i16; LEG_HID],
    pub leg_w2: [i8; LEG_EMB * LEG_HID],
    pub leg_b2: [i16; LEG_EMB],

    pub motor_w1: [i8; MOTOR_HID * MOTOR_IN],
    pub motor_b1: [i16; MOTOR_HID],
    pub motor_w2: [i8; MOTOR_OUT * MOTOR_HID],
    pub motor_b2: [i16; MOTOR_OUT],

    pub foot_w1: [i8; FOOT_HID * FOOT_IN],
    pub foot_b1: [i16; FOOT_HID],
    pub foot_w2: [i8; FOOT_OUT * FOOT_HID],
    pub foot_b2: [i16; FOOT_OUT],

    pub limp_hull_w1: [i8; LIMP_HULL_HID * LIMP_HULL_IN],
    pub limp_hull_b1: [i16; LIMP_HULL_HID],
    pub limp_hull_w2: [i8; LIMP_HULL_OUT * LIMP_HULL_HID],
    pub limp_hull_b2: [i16; LIMP_HULL_OUT],

    pub limp_leg_w1: [i8; LIMP_LEG_HID * LIMP_LEG_IN],
    pub limp_leg_b1: [i16; LIMP_LEG_HID],
    pub limp_leg_w2: [i8; LIMP_LEG_OUT * LIMP_LEG_HID],
    pub limp_leg_b2: [i16; LIMP_LEG_OUT],

    pub nav_w1: [i8; NAV_HID * NAV_IN],
    pub nav_b1: [i16; NAV_HID],
    pub nav_w2: [i8; NAV_OUT * NAV_HID],
    pub nav_b2: [i16; NAV_OUT],

    pub damage_route_w1: [i8; DMG_ROUTE_HID * DMG_ROUTE_IN],
    pub damage_route_b1: [i16; DMG_ROUTE_HID],
    pub damage_route_w2: [i8; DMG_ROUTE_OUT * DMG_ROUTE_HID],
    pub damage_route_b2: [i16; DMG_ROUTE_OUT],
}

fn check_layer<const W: usize, const B: usize>(
    name: &str,
    raw: &RawLayer,
) -> Result<([i8; W], [i16; B]), String> {
    if raw.weights.len() != W {
        return Err(format!(
            "walking_ml {name}: expected {W} weights, got {}",
            raw.weights.len()
        ));
    }
    if raw.biases.len() != B {
        return Err(format!(
            "walking_ml {name}: expected {B} biases, got {}",
            raw.biases.len()
        ));
    }
    if raw.weights.contains(&i8::MIN) {
        return Err(format!(
            "walking_ml {name}: weight -128 is out of symmetric [-127..=127]"
        ));
    }
    if raw.biases.iter().any(|&b| !(-MAX_BIAS..=MAX_BIAS).contains(&b)) {
        return Err(format!(
            "walking_ml {name}: bias outside [-{MAX_BIAS}..={MAX_BIAS}]"
        ));
    }
    let mut w = [0i8; W];
    w.copy_from_slice(&raw.weights);
    let mut b = [0i16; B];
    b.copy_from_slice(&raw.biases);
    Ok((w, b))
}

#[inline]
fn screlu_from_acc(acc: i32) -> i8 {
    let z = (acc >> 6).clamp(0, 127);
    ((z * z) >> 7) as i8
}

#[inline]
fn linear_i8_from_acc(acc: i32) -> i8 {
    (acc >> 6).clamp(-127, 127) as i8
}

#[inline(always)]
fn dot_row_i8<const IN: usize>(row: &[i8], bias: i16, x: &[i8; IN]) -> i32 {
    debug_assert_eq!(row.len(), IN);
    let mut acc0 = i32::from(bias).wrapping_shl(6);
    let mut acc1 = 0i32;
    let mut acc2 = 0i32;
    let mut acc3 = 0i32;
    let mut w_chunks = row.chunks_exact(4);
    let mut x_chunks = x.chunks_exact(4);
    for (wc, xc) in w_chunks.by_ref().zip(x_chunks.by_ref()) {
        acc0 = acc0.wrapping_add(i32::from(wc[0]).wrapping_mul(i32::from(xc[0])));
        acc1 = acc1.wrapping_add(i32::from(wc[1]).wrapping_mul(i32::from(xc[1])));
        acc2 = acc2.wrapping_add(i32::from(wc[2]).wrapping_mul(i32::from(xc[2])));
        acc3 = acc3.wrapping_add(i32::from(wc[3]).wrapping_mul(i32::from(xc[3])));
    }
    let mut acc = (acc0.wrapping_add(acc1)).wrapping_add(acc2.wrapping_add(acc3));
    for (&wv, &xv) in w_chunks.remainder().iter().zip(x_chunks.remainder()) {
        acc = acc.wrapping_add(i32::from(wv).wrapping_mul(i32::from(xv)));
    }
    acc
}

#[inline]
fn dense_screlu<const IN: usize, const OUT: usize>(
    w: &[i8],
    b: &[i16; OUT],
    x: &[i8; IN],
) -> [i8; OUT] {
    let mut out = [0i8; OUT];
    for j in 0..OUT {
        let row = &w[j * IN..(j + 1) * IN];
        out[j] = screlu_from_acc(dot_row_i8(row, b[j], x));
    }
    out
}

#[inline]
fn dense_linear_i8<const IN: usize, const OUT: usize>(
    w: &[i8],
    b: &[i16; OUT],
    x: &[i8; IN],
) -> [i8; OUT] {
    let mut out = [0i8; OUT];
    for j in 0..OUT {
        let row = &w[j * IN..(j + 1) * IN];
        out[j] = linear_i8_from_acc(dot_row_i8(row, b[j], x));
    }
    out
}

#[inline]
fn dense_raw_i32<const IN: usize, const OUT: usize>(
    w: &[i8],
    b: &[i16; OUT],
    x: &[i8; IN],
) -> [i32; OUT] {
    let mut out = [0i32; OUT];
    for j in 0..OUT {
        let row = &w[j * IN..(j + 1) * IN];
        out[j] = dot_row_i8(row, b[j], x);
    }
    out
}

impl Tuning {
    pub fn disabled_zero() -> Self {
        Self {
            enabled: false,
            mode: LocomotionMode::Classical,
            motor_weight_milli: 0,
            quad_motor_weight_milli: 0,
            octo_motor_weight_milli: 0,
            foothold_weight_milli: 0,
            limp_sway_max_pct: 20,
            limp_speed_min_pct: 65,
            limp_stance_bias_max_pct: 25,
            limp_lift_max_pct: 135,
            limp_deadline_bias_max_milli: 1500,
            nav_weight_milli: 0,
            nav_steer_max_deg: 28,
            nav_speed_min_pct: 45,
            damage_route_margin: 0,
            leg_w1: [0; LEG_HID * LEG_IN],
            leg_b1: [0; LEG_HID],
            leg_w2: [0; LEG_EMB * LEG_HID],
            leg_b2: [0; LEG_EMB],
            motor_w1: [0; MOTOR_HID * MOTOR_IN],
            motor_b1: [0; MOTOR_HID],
            motor_w2: [0; MOTOR_OUT * MOTOR_HID],
            motor_b2: [0; MOTOR_OUT],
            foot_w1: [0; FOOT_HID * FOOT_IN],
            foot_b1: [0; FOOT_HID],
            foot_w2: [0; FOOT_OUT * FOOT_HID],
            foot_b2: [0; FOOT_OUT],
            limp_hull_w1: [0; LIMP_HULL_HID * LIMP_HULL_IN],
            limp_hull_b1: [0; LIMP_HULL_HID],
            limp_hull_w2: [0; LIMP_HULL_OUT * LIMP_HULL_HID],
            limp_hull_b2: [0; LIMP_HULL_OUT],
            limp_leg_w1: [0; LIMP_LEG_HID * LIMP_LEG_IN],
            limp_leg_b1: [0; LIMP_LEG_HID],
            limp_leg_w2: [0; LIMP_LEG_OUT * LIMP_LEG_HID],
            limp_leg_b2: [0; LIMP_LEG_OUT],
            nav_w1: [0; NAV_HID * NAV_IN],
            nav_b1: [0; NAV_HID],
            nav_w2: [0; NAV_OUT * NAV_HID],
            nav_b2: [0; NAV_OUT],
            damage_route_w1: [0; DMG_ROUTE_HID * DMG_ROUTE_IN],
            damage_route_b1: [0; DMG_ROUTE_HID],
            damage_route_w2: [0; DMG_ROUTE_OUT * DMG_ROUTE_HID],
            damage_route_b2: [0; DMG_ROUTE_OUT],
        }
    }

    /// Return a copy of these weights configured for the requested [`LocomotionMode`].
    pub fn with_mode(&self, mode: LocomotionMode) -> Self {
        let mut copy = self.clone();
        copy.mode = mode;
        copy.enabled = !matches!(mode, LocomotionMode::Classical);
        copy
    }

    #[inline]
    pub const fn effective_mode(&self) -> LocomotionMode {
        if !self.enabled || matches!(self.mode, LocomotionMode::Classical) {
            LocomotionMode::Classical
        } else {
            self.mode
        }
    }

    #[inline]
    pub const fn is_classical(&self) -> bool {
        matches!(self.effective_mode(), LocomotionMode::Classical)
    }

    #[inline]
    pub const fn is_hybrid(&self) -> bool {
        matches!(self.effective_mode(), LocomotionMode::Hybrid)
    }

    #[inline]
    pub const fn is_full_ml(&self) -> bool {
        matches!(self.effective_mode(), LocomotionMode::Ml)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(0..=2000).contains(&self.motor_weight_milli) {
            return Err("invalid walking_ml motor_weight_milli".into());
        }
        if !(0..=2000).contains(&self.quad_motor_weight_milli) {
            return Err("invalid walking_ml quad_motor_weight_milli".into());
        }
        if !(0..=2000).contains(&self.octo_motor_weight_milli) {
            return Err("invalid walking_ml octo_motor_weight_milli".into());
        }
        if !(0..=2000).contains(&self.foothold_weight_milli) {
            return Err("invalid walking_ml foothold_weight_milli".into());
        }
        if !(0..=75).contains(&self.limp_sway_max_pct) {
            return Err("invalid walking_ml limp_sway_max_pct".into());
        }
        if !(40..=100).contains(&self.limp_speed_min_pct) {
            return Err("invalid walking_ml limp_speed_min_pct".into());
        }
        if !(0..=45).contains(&self.limp_stance_bias_max_pct) {
            return Err("invalid walking_ml limp_stance_bias_max_pct".into());
        }
        if !(100..=180).contains(&self.limp_lift_max_pct) {
            return Err("invalid walking_ml limp_lift_max_pct".into());
        }
        if !(0..=4000).contains(&self.limp_deadline_bias_max_milli) {
            return Err("invalid walking_ml limp_deadline_bias_max_milli".into());
        }
        if !(0..=1000).contains(&self.nav_weight_milli) {
            return Err("invalid walking_ml nav_weight_milli".into());
        }
        if !(0..=45).contains(&self.nav_steer_max_deg) {
            return Err("invalid walking_ml nav_steer_max_deg".into());
        }
        if !(20..=100).contains(&self.nav_speed_min_pct) {
            return Err("invalid walking_ml nav_speed_min_pct".into());
        }
        if !(0..=254).contains(&self.damage_route_margin) {
            return Err("invalid walking_ml damage_route_margin".into());
        }
        for s in [
            self.leg_w1.as_slice(),
            self.leg_w2.as_slice(),
            self.motor_w1.as_slice(),
            self.motor_w2.as_slice(),
            self.foot_w1.as_slice(),
            self.foot_w2.as_slice(),
            self.limp_hull_w1.as_slice(),
            self.limp_hull_w2.as_slice(),
            self.limp_leg_w1.as_slice(),
            self.limp_leg_w2.as_slice(),
            self.nav_w1.as_slice(),
            self.nav_w2.as_slice(),
            self.damage_route_w1.as_slice(),
            self.damage_route_w2.as_slice(),
        ] {
            if s.contains(&i8::MIN) {
                return Err("walking_ml weight -128 is out of bounds".into());
            }
        }
        for s in [
            self.leg_b1.as_slice(),
            self.leg_b2.as_slice(),
            self.motor_b1.as_slice(),
            self.motor_b2.as_slice(),
            self.foot_b1.as_slice(),
            self.foot_b2.as_slice(),
            self.limp_hull_b1.as_slice(),
            self.limp_hull_b2.as_slice(),
            self.limp_leg_b1.as_slice(),
            self.limp_leg_b2.as_slice(),
            self.nav_b1.as_slice(),
            self.nav_b2.as_slice(),
            self.damage_route_b1.as_slice(),
            self.damage_route_b2.as_slice(),
        ] {
            if s.iter().any(|&b| !(-MAX_BIAS..=MAX_BIAS).contains(&b)) {
                return Err("walking_ml bias is out of bounds".into());
            }
        }
        Ok(())
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        if text.len() > 262_144 {
            return Err("walking_ml file exceeds size bound".into());
        }
        let r: RawTuning = ron::from_str(text).map_err(|e| e.to_string())?;
        let (leg_w1, leg_b1) = check_layer("leg_l1", &r.leg_l1)?;
        let (leg_w2, leg_b2) = check_layer("leg_l2", &r.leg_l2)?;
        let (motor_w1, motor_b1) = check_layer("motor_l1", &r.motor_l1)?;
        let (motor_w2, motor_b2) = check_layer("motor_l2", &r.motor_l2)?;
        let (foot_w1, foot_b1) = check_layer("foothold_l1", &r.foothold_l1)?;
        let (foot_w2, foot_b2) = check_layer("foothold_l2", &r.foothold_l2)?;
        let (limp_hull_w1, limp_hull_b1) = check_layer("limp_hull_l1", &r.limp_hull_l1)?;
        let (limp_hull_w2, limp_hull_b2) = check_layer("limp_hull_l2", &r.limp_hull_l2)?;
        let (limp_leg_w1, limp_leg_b1) = check_layer("limp_leg_l1", &r.limp_leg_l1)?;
        let (limp_leg_w2, limp_leg_b2) = check_layer("limp_leg_l2", &r.limp_leg_l2)?;
        let (nav_w1, nav_b1) = check_layer("nav_l1", &r.nav_l1)?;
        let (nav_w2, nav_b2) = check_layer("nav_l2", &r.nav_l2)?;
        let (damage_route_w1, damage_route_b1) =
            check_layer("damage_route_l1", &r.damage_route_l1)?;
        let (damage_route_w2, damage_route_b2) =
            check_layer("damage_route_l2", &r.damage_route_l2)?;
        let mode = if !r.enabled || r.mode == LocomotionMode::Classical {
            LocomotionMode::Classical
        } else {
            r.mode
        };
        let enabled = !matches!(mode, LocomotionMode::Classical);
        let out = Self {
            enabled,
            mode,
            motor_weight_milli: r.motor_weight_milli,
            quad_motor_weight_milli: r.quad_motor_weight_milli,
            octo_motor_weight_milli: r.octo_motor_weight_milli,
            foothold_weight_milli: r.foothold_weight_milli,
            limp_sway_max_pct: r.limp_sway_max_pct,
            limp_speed_min_pct: r.limp_speed_min_pct,
            limp_stance_bias_max_pct: r.limp_stance_bias_max_pct,
            limp_lift_max_pct: r.limp_lift_max_pct,
            limp_deadline_bias_max_milli: r.limp_deadline_bias_max_milli,
            nav_weight_milli: r.nav_weight_milli,
            nav_steer_max_deg: r.nav_steer_max_deg,
            nav_speed_min_pct: r.nav_speed_min_pct,
            damage_route_margin: r.damage_route_margin,
            leg_w1,
            leg_b1,
            leg_w2,
            leg_b2,
            motor_w1,
            motor_b1,
            motor_w2,
            motor_b2,
            foot_w1,
            foot_b1,
            foot_w2,
            foot_b2,
            limp_hull_w1,
            limp_hull_b1,
            limp_hull_w2,
            limp_hull_b2,
            limp_leg_w1,
            limp_leg_b1,
            limp_leg_w2,
            limp_leg_b2,
            nav_w1,
            nav_b1,
            nav_w2,
            nav_b2,
            damage_route_w1,
            damage_route_b1,
            damage_route_w2,
            damage_route_b2,
        };
        out.validate()?;
        Ok(out)
    }

    pub fn to_ron_string(&self) -> String {
        fn fmt_i8(xs: &[i8]) -> String {
            let mut s = String::from("[");
            for (i, v) in xs.iter().enumerate() {
                if i > 0 {
                    s.push_str(if i % 24 == 0 { ",\n            " } else { ", " });
                }
                s.push_str(&v.to_string());
            }
            s.push(']');
            s
        }
        fn fmt_i16(xs: &[i16]) -> String {
            let mut s = String::from("[");
            for (i, v) in xs.iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                s.push_str(&v.to_string());
            }
            s.push(']');
            s
        }
        fn layer(name: &str, w: &[i8], b: &[i16]) -> String {
            format!(
                "    {name}: (\n        weights: {},\n        biases: {},\n    ),\n",
                fmt_i8(w),
                fmt_i16(b)
            )
        }
        let eff_mode = self.effective_mode();
        let eff_enabled = !matches!(eff_mode, LocomotionMode::Classical);
        let mut out = String::from(
            "// Quantized INT8 SCReLU morphology-agnostic walking policy (trained via train_walking_ml).\n(\n",
        );
        out.push_str(&format!("    enabled: {},\n", eff_enabled));
        out.push_str(&format!("    mode: {},\n", eff_mode.as_str()));
        out.push_str(&format!(
            "    motor_weight_milli: {},\n",
            self.motor_weight_milli
        ));
        out.push_str(&format!(
            "    quad_motor_weight_milli: {},\n",
            self.quad_motor_weight_milli
        ));
        out.push_str(&format!(
            "    octo_motor_weight_milli: {},\n",
            self.octo_motor_weight_milli
        ));
        out.push_str(&format!(
            "    foothold_weight_milli: {},\n",
            self.foothold_weight_milli
        ));
        out.push_str(&format!("    limp_sway_max_pct: {},\n", self.limp_sway_max_pct));
        out.push_str(&format!(
            "    limp_speed_min_pct: {},\n",
            self.limp_speed_min_pct
        ));
        out.push_str(&format!(
            "    limp_stance_bias_max_pct: {},\n",
            self.limp_stance_bias_max_pct
        ));
        out.push_str(&format!("    limp_lift_max_pct: {},\n", self.limp_lift_max_pct));
        out.push_str(&format!(
            "    limp_deadline_bias_max_milli: {},\n",
            self.limp_deadline_bias_max_milli
        ));
        out.push_str(&format!("    nav_weight_milli: {},\n", self.nav_weight_milli));
        out.push_str(&format!(
            "    nav_steer_max_deg: {},\n",
            self.nav_steer_max_deg
        ));
        out.push_str(&format!(
            "    nav_speed_min_pct: {},\n",
            self.nav_speed_min_pct
        ));
        out.push_str(&layer("leg_l1", &self.leg_w1, &self.leg_b1));
        out.push_str(&layer("leg_l2", &self.leg_w2, &self.leg_b2));
        out.push_str(&layer("motor_l1", &self.motor_w1, &self.motor_b1));
        out.push_str(&layer("motor_l2", &self.motor_w2, &self.motor_b2));
        out.push_str(&layer("foothold_l1", &self.foot_w1, &self.foot_b1));
        out.push_str(&layer("foothold_l2", &self.foot_w2, &self.foot_b2));
        out.push_str(&layer("limp_hull_l1", &self.limp_hull_w1, &self.limp_hull_b1));
        out.push_str(&layer("limp_hull_l2", &self.limp_hull_w2, &self.limp_hull_b2));
        out.push_str(&layer("limp_leg_l1", &self.limp_leg_w1, &self.limp_leg_b1));
        out.push_str(&layer("limp_leg_l2", &self.limp_leg_w2, &self.limp_leg_b2));
        out.push_str(&layer("nav_l1", &self.nav_w1, &self.nav_b1));
        out.push_str(&layer("nav_l2", &self.nav_w2, &self.nav_b2));
        if self.has_damage_route() {
            out.push_str(&format!(
                "    damage_route_margin: {},\n",
                self.damage_route_margin
            ));
            out.push_str(&layer(
                "damage_route_l1",
                &self.damage_route_w1,
                &self.damage_route_b1,
            ));
            out.push_str(&layer(
                "damage_route_l2",
                &self.damage_route_w2,
                &self.damage_route_b2,
            ));
        }
        out.push_str(")\n");
        out
    }

    #[inline]
    pub fn has_damage_route(&self) -> bool {
        self.damage_route_margin != 0
            || self.damage_route_w1.iter().any(|&w| w != 0)
            || self.damage_route_b1.iter().any(|&b| b != 0)
            || self.damage_route_w2.iter().any(|&w| w != 0)
            || self.damage_route_b2.iter().any(|&b| b != 0)
    }

    #[inline]
    pub fn damage_route_active(&self) -> bool {
        !self.is_classical()
            && (self.damage_route_b2.iter().any(|&b| b != 0)
                || self.damage_route_w2.iter().any(|&w| w != 0))
    }

    #[inline]
    pub fn eval_damage_route(&self, x: &[i8; DMG_ROUTE_IN]) -> [i8; DMG_ROUTE_OUT] {
        let h = dense_screlu::<DMG_ROUTE_IN, DMG_ROUTE_HID>(
            &self.damage_route_w1,
            &self.damage_route_b1,
            x,
        );
        dense_linear_i8::<DMG_ROUTE_HID, DMG_ROUTE_OUT>(
            &self.damage_route_w2,
            &self.damage_route_b2,
            &h,
        )
    }

    #[inline]
    pub fn eval_nav(&self, x: &[i8; NAV_IN]) -> [i8; NAV_OUT] {
        let h = dense_screlu::<NAV_IN, NAV_HID>(&self.nav_w1, &self.nav_b1, x);
        dense_linear_i8::<NAV_HID, NAV_OUT>(&self.nav_w2, &self.nav_b2, &h)
    }

    #[inline]
    pub fn encode_leg(&self, x: &[i8; LEG_IN]) -> [i8; LEG_EMB] {
        let h = dense_screlu::<LEG_IN, LEG_HID>(&self.leg_w1, &self.leg_b1, x);
        dense_linear_i8::<LEG_HID, LEG_EMB>(&self.leg_w2, &self.leg_b2, &h)
    }

    #[inline]
    pub fn eval_motor(&self, x: &[i8; MOTOR_IN]) -> [i8; MOTOR_OUT] {
        let h = dense_screlu::<MOTOR_IN, MOTOR_HID>(&self.motor_w1, &self.motor_b1, x);
        dense_linear_i8::<MOTOR_HID, MOTOR_OUT>(&self.motor_w2, &self.motor_b2, &h)
    }

    #[inline]
    pub fn eval_foothold_raw(&self, x: &[i8; FOOT_IN]) -> i32 {
        let h = dense_screlu::<FOOT_IN, FOOT_HID>(&self.foot_w1, &self.foot_b1, x);
        dense_raw_i32::<FOOT_HID, FOOT_OUT>(&self.foot_w2, &self.foot_b2, &h)[0]
    }

    #[inline]
    pub fn eval_limp_hull(&self, x: &[i8; LIMP_HULL_IN]) -> [i8; LIMP_HULL_OUT] {
        let h =
            dense_screlu::<LIMP_HULL_IN, LIMP_HULL_HID>(&self.limp_hull_w1, &self.limp_hull_b1, x);
        dense_linear_i8::<LIMP_HULL_HID, LIMP_HULL_OUT>(&self.limp_hull_w2, &self.limp_hull_b2, &h)
    }

    #[inline]
    pub fn eval_limp_leg(&self, x: &[i8; LIMP_LEG_IN]) -> [i8; LIMP_LEG_OUT] {
        let h = dense_screlu::<LIMP_LEG_IN, LIMP_LEG_HID>(&self.limp_leg_w1, &self.limp_leg_b1, x);
        dense_linear_i8::<LIMP_LEG_HID, LIMP_LEG_OUT>(&self.limp_leg_w2, &self.limp_leg_b2, &h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_walking_ml_ron_is_valid_and_roundtrips_bit_identically() {
        let text = include_str!("../../../data/walking-ml.ron");
        let parsed = Tuning::from_ron(text).expect("valid stock walking-ml.ron");
        assert_eq!(parsed.mode, LocomotionMode::Hybrid);
        assert!(parsed.is_hybrid());
        assert!(parsed.has_damage_route());
        assert!(parsed.damage_route_active());
        assert!(!parsed.with_mode(LocomotionMode::Classical).damage_route_active());
        let dumped = parsed.to_ron_string();
        let reparsed = Tuning::from_ron(&dumped).expect("roundtrip walking-ml.ron");
        assert_eq!(parsed, reparsed);

        // Legacy RON without optional `damage_route_*` fields still parses cleanly with zero head.
        let mut legacy = parsed.clone();
        legacy.damage_route_margin = 0;
        legacy.damage_route_w1 = [0; DMG_ROUTE_HID * DMG_ROUTE_IN];
        legacy.damage_route_b1 = [0; DMG_ROUTE_HID];
        legacy.damage_route_w2 = [0; DMG_ROUTE_OUT * DMG_ROUTE_HID];
        legacy.damage_route_b2 = [0; DMG_ROUTE_OUT];
        assert!(!legacy.has_damage_route());
        assert!(!legacy.damage_route_active());
        let legacy_ron = legacy.to_ron_string();
        assert!(!legacy_ron.contains("damage_route_margin"));
        assert_eq!(Tuning::from_ron(&legacy_ron).expect("legacy roundtrip"), legacy);

        for mode in LocomotionMode::ALL {
            let switched = parsed.with_mode(mode);
            assert_eq!(switched.effective_mode(), mode);
            let rt = Tuning::from_ron(&switched.to_ron_string()).expect("mode roundtrip");
            assert_eq!(switched, rt);
        }
    }

    #[test]
    fn untrusted_bounds_and_dimension_mismatches_are_rejected() {
        let mut base = Tuning::disabled_zero().with_mode(LocomotionMode::Hybrid);
        base.motor_weight_milli = 500;
        base.foothold_weight_milli = 500;
        let valid = base.to_ron_string();
        assert!(Tuning::from_ron(&valid).is_ok());

        for (good, bad) in [
            ("motor_weight_milli: 500", "motor_weight_milli: 5000"),
            ("foothold_weight_milli: 500", "foothold_weight_milli: -1"),
            ("limp_sway_max_pct: 20", "limp_sway_max_pct: 99"),
            ("limp_speed_min_pct: 65", "limp_speed_min_pct: 10"),
            ("biases: [0,", "biases: [30000,"),
            ("weights: [0,", "weights: [-128,"),
            ("biases: [0]", "biases: [0, 0]"),
        ] {
            let broken = valid.replacen(good, bad, 1);
            assert!(
                Tuning::from_ron(&broken).is_err(),
                "expected rejection for {bad}"
            );
        }
    }

    #[test]
    fn screlu_and_dense_passes_are_deterministic_and_bounded() {
        let mut m = Tuning::disabled_zero();
        m.leg_w1.fill(127);
        m.leg_b1.fill(MAX_BIAS);
        m.leg_w2.fill(-127);
        m.leg_b2.fill(-MAX_BIAS);
        let emb = m.encode_leg(&[127; LEG_IN]);
        assert!(emb.iter().all(|&v| (-127..=127).contains(&v)));
    }

    #[test]
    fn unrolled_dense_kernels_match_scalar_reference_across_even_and_odd_widths() {
        fn scalar_dot<const IN: usize>(row: &[i8], bias: i16, x: &[i8; IN]) -> i32 {
            let mut acc = i32::from(bias).wrapping_shl(6);
            for k in 0..IN {
                acc = acc.wrapping_add(i32::from(row[k]).wrapping_mul(i32::from(x[k])));
            }
            acc
        }
        fn check_width<const IN: usize, const OUT: usize>(seed0: u64) {
            let mut rng = seed0;
            let mut next = || {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                rng
            };
            for case in 0..32 {
                let w: Vec<i8> = (0..IN * OUT)
                    .map(|i| match case {
                        0 => 127,
                        1 => -127,
                        2 if i % 2 == 0 => 127,
                        2 => -127,
                        _ => ((next() >> 32) as i32 % 255 - 127) as i8,
                    })
                    .collect();
                let b: [i16; OUT] = std::array::from_fn(|j| match case {
                    0 => MAX_BIAS,
                    1 => -MAX_BIAS,
                    _ => ((next() >> 32) as i32 % (2 * i32::from(MAX_BIAS) + 1)
                        - i32::from(MAX_BIAS)) as i16
                        + (j as i16 % 3),
                });
                let x: [i8; IN] = std::array::from_fn(|k| match case {
                    0 | 1 => 127,
                    2 if k % 3 == 0 => -127,
                    _ => ((next() >> 32) as i32 % 255 - 127) as i8,
                });
                let got_raw = dense_raw_i32::<IN, OUT>(&w, &b, &x);
                let got_lin = dense_linear_i8::<IN, OUT>(&w, &b, &x);
                let got_act = dense_screlu::<IN, OUT>(&w, &b, &x);
                for j in 0..OUT {
                    let row = &w[j * IN..(j + 1) * IN];
                    let exp = scalar_dot(row, b[j], &x);
                    assert_eq!(got_raw[j], exp);
                    assert_eq!(got_lin[j], linear_i8_from_acc(exp));
                    assert_eq!(got_act[j], screlu_from_acc(exp));
                }
            }
        }
        check_width::<1, 3>(11);
        check_width::<3, 5>(22);
        check_width::<4, 4>(33);
        check_width::<7, 6>(44);
        check_width::<12, 16>(55);
        check_width::<16, 16>(66);
        check_width::<20, 6>(77);
        check_width::<24, 20>(88);
        check_width::<31, 4>(99);
        check_width::<32, 20>(111);
        check_width::<35, 7>(222);
    }
}
