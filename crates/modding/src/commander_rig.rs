//! Mechanical limits of the commander's two different articulated tools.
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Tuning {
    pub yaw_limit_degrees: i32,
    pub pitch_down_degrees: i32,
    pub pitch_up_degrees: i32,
    pub rest_pitch_degrees: i32,
    pub walk_swing_degrees: i32,
    #[serde(default = "turn_swing")]
    pub turn_swing_degrees: i32,
    pub elbow_degrees: i32,
    pub elbow_swing_degrees: i32,
    pub slew_degrees_s: i32,
    #[serde(default = "work_ready")]
    pub work_ready_degrees: i32,
    pub settle_ticks: i32,
    pub target_step_cm: i32,
    pub rest_lookahead_cm: i32,
    #[serde(default = "default_stride_cm")]
    pub stride_cm: i32,
    #[serde(default = "default_duty_pct")]
    pub duty_pct: i32,
    #[serde(default = "default_offset_pct")]
    pub offset_pct: [i32; 4],
    #[serde(default = "default_lift_cm")]
    pub lift_cm: i32,
    #[serde(default = "default_turn_step_degrees")]
    pub turn_step_degrees: i32,
    #[serde(default = "default_turn_deg_s")]
    pub turn_deg_s: i32,
    #[serde(default = "default_thrust_pct")]
    pub thrust_pct: i32,
    #[serde(default = "default_inertia_pct")]
    pub inertia_pct: i32,
    #[serde(default = "default_support_cm")]
    pub support_x_cm: i32,
    #[serde(default = "default_support_cm")]
    pub support_z_cm: i32,
    #[serde(default = "default_max_tilt_pct")]
    pub max_tilt_pct: i32,
    #[serde(default = "default_settle_tilt_pct")]
    pub settle_tilt_pct: i32,
    #[serde(default = "default_body_sway_pct")]
    pub body_sway_pct: u8,
    #[serde(default = "default_spread_pct")]
    pub spread_pct: i32,
    #[serde(default = "default_ride_drop_cm")]
    pub ride_drop_cm: i32,
    #[serde(default = "default_min_swing_ticks")]
    pub min_swing_ticks: u32,
    #[serde(default = "default_max_swing_ticks")]
    pub max_swing_ticks: u32,
    #[serde(default = "default_ds_min_ticks")]
    pub ds_min_ticks: u16,
}

impl Tuning {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let t: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        if !(10..=45).contains(&t.yaw_limit_degrees)
            || !(30..=85).contains(&t.pitch_down_degrees)
            || !(10..=60).contains(&t.pitch_up_degrees)
            || !(-t.pitch_down_degrees..=-20).contains(&t.rest_pitch_degrees)
            || !(0..=12).contains(&t.walk_swing_degrees)
            || !(0..=8).contains(&t.turn_swing_degrees)
            || !(25..=65).contains(&t.elbow_degrees)
            || !(0..=25).contains(&t.elbow_swing_degrees)
            || t.elbow_degrees - t.elbow_swing_degrees < 15
            || t.elbow_degrees + t.elbow_swing_degrees > 85
            || !(10..=90).contains(&t.slew_degrees_s)
            || !(1..=15).contains(&t.work_ready_degrees)
            || !(2..=30).contains(&t.settle_ticks)
            || !(1..=80).contains(&t.target_step_cm)
            || !(100..=1000).contains(&t.rest_lookahead_cm)
            || !(80..=800).contains(&t.stride_cm)
            || !(50..=85).contains(&t.duty_pct)
            || t.offset_pct.iter().any(|v| !(0..100).contains(v))
            || !(10..=200).contains(&t.lift_cm)
            || !(5..=90).contains(&t.turn_step_degrees)
            || !(10..=180).contains(&t.turn_deg_s)
            || !(10..=200).contains(&t.thrust_pct)
            || !(50..=500).contains(&t.inertia_pct)
            || !(20..=300).contains(&t.support_x_cm)
            || !(20..=300).contains(&t.support_z_cm)
            || !(50..=100).contains(&t.max_tilt_pct)
            || !(0..=100).contains(&t.settle_tilt_pct)
            || t.body_sway_pct > 50
            || !(80..=150).contains(&t.spread_pct)
            || !(0..=150).contains(&t.ride_drop_cm)
            || !(2..=40).contains(&t.min_swing_ticks)
            || !(t.min_swing_ticks..=80).contains(&t.max_swing_ticks)
            || t.ds_min_ticks > 20
        {
            return Err("invalid commander arm limits".into());
        }
        Ok(t)
    }
}

fn turn_swing() -> i32 { 3 }
fn work_ready() -> i32 { 6 }
fn default_stride_cm() -> i32 { 320 }
fn default_duty_pct() -> i32 { 62 }
fn default_offset_pct() -> [i32; 4] { [0, 50, 0, 50] }
fn default_lift_cm() -> i32 { 65 }
fn default_turn_step_degrees() -> i32 { 25 }
fn default_turn_deg_s() -> i32 { 60 }
fn default_thrust_pct() -> i32 { 50 }
fn default_inertia_pct() -> i32 { 200 }
fn default_support_cm() -> i32 { 95 }
fn default_max_tilt_pct() -> i32 { 86 }
fn default_settle_tilt_pct() -> i32 { 40 }
fn default_body_sway_pct() -> u8 { 12 }
fn default_spread_pct() -> i32 { 100 }
fn default_ride_drop_cm() -> i32 { 56 }
fn default_min_swing_ticks() -> u32 { 8 }
fn default_max_swing_ticks() -> u32 { 20 }
fn default_ds_min_ticks() -> u16 { 2 }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commander_rig_rejects_intersecting_folds_and_invalid_servos() {
        let stock = include_str!("../../../data/commander-rig.ron");
        Tuning::from_ron(stock).unwrap();
        let legacy=stock.replace("    work_ready_degrees: 6,", "").replace("    turn_swing_degrees: 3,", "");
        assert!(!legacy.contains("work_ready_degrees"));
        assert_eq!(Tuning::from_ron(&legacy).unwrap().work_ready_degrees, 6);
        assert_eq!(Tuning::from_ron(&legacy).unwrap().turn_swing_degrees, 3);
        for (valid, invalid) in [
            ("elbow_degrees: 50", "elbow_degrees: 80"),
            ("turn_swing_degrees: 3", "turn_swing_degrees: 30"),
            ("yaw_limit_degrees: 35", "yaw_limit_degrees: 90"),
            ("settle_ticks: 6", "settle_ticks: 0"),
            ("work_ready_degrees: 6", "work_ready_degrees: 0"),
            ("rest_pitch_degrees: -55", "rest_pitch_degrees: -90"),
        ] {
            assert!(Tuning::from_ron(&stock.replace(valid, invalid)).is_err());
        }
    }
}
