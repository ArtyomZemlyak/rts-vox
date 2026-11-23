//! Hard per-walker biomechanical and anti-twitch gate thresholds (`data/walking-gate.ron`).
//! Pure integer / percentage representation: zero floating-point, zero hash containers,
//! and zero clock or I/O dependencies.

use crate::range::RangeUnitKind;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct ClassGate {
    pub max_teleport_events: u32,
    pub max_swing_reversals: u32,
    pub max_planted_jumps: u32,
    pub min_swing_ticks: u32,
    pub max_short_stances: u32,
    pub min_ds_ticks: u32,
    pub max_duty_dev_pct: i32,
    pub max_stance_asym_pct: i32,
    pub max_urgent_lift_pct: i32,
    pub max_knee_delta_swing_deg: i32,
    pub max_knee_delta_stance_deg: i32,
    pub max_shin_flips: u32,
    pub max_ext98_ticks_pct: i32,
    pub max_subtick_knee_rate_dps: i32,
    pub max_subtick_foot_accel_mps2: i32,
    pub max_zero_planted_ticks: u32,
}

impl ClassGate {
    fn validate(&self) -> Result<(), String> {
        if self.max_teleport_events > 1000
            || self.max_swing_reversals > 1000
            || self.max_planted_jumps > 1000
            || !(1..=60).contains(&self.min_swing_ticks)
            || self.max_short_stances > 10_000
            || self.min_ds_ticks > 30
            || !(1..=100).contains(&self.max_duty_dev_pct)
            || !(1..=100).contains(&self.max_stance_asym_pct)
            || !(1..=100).contains(&self.max_urgent_lift_pct)
            || !(1..=180).contains(&self.max_knee_delta_swing_deg)
            || !(1..=90).contains(&self.max_knee_delta_stance_deg)
            || self.max_shin_flips > 1000
            || !(0..=100).contains(&self.max_ext98_ticks_pct)
            || !(10..=5000).contains(&self.max_subtick_knee_rate_dps)
            || !(1..=4500).contains(&self.max_subtick_foot_accel_mps2)
            || self.max_zero_planted_ticks > 1000
        {
            return Err("invalid walking gate threshold".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct RoughTuning {
    pub commander: ClassGate,
    pub walker04: ClassGate,
    pub strider: ClassGate,
    pub spider: ClassGate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Tuning {
    pub commander: ClassGate,
    pub walker04: ClassGate,
    pub strider: ClassGate,
    pub spider: ClassGate,
    #[serde(default)]
    pub rough: Option<RoughTuning>,
}

impl Tuning {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let t: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        for cls in [t.commander, t.walker04, t.strider, t.spider] {
            cls.validate()?;
        }
        if let Some(r) = t.rough {
            for cls in [r.commander, r.walker04, r.strider, r.spider] {
                cls.validate()?;
            }
        }
        Ok(t)
    }

    pub fn for_kind(&self, kind: RangeUnitKind) -> ClassGate {
        match kind {
            RangeUnitKind::Commander => self.commander,
            RangeUnitKind::Walker04 => self.walker04,
            RangeUnitKind::Spider => self.spider,
            _ => self.strider,
        }
    }

    pub fn for_surface_kind(&self, kind: RangeUnitKind, is_metronome: bool) -> ClassGate {
        if is_metronome {
            return self.for_kind(kind);
        }
        if let Some(r) = self.rough {
            match kind {
                RangeUnitKind::Commander => r.commander,
                RangeUnitKind::Walker04 => r.walker04,
                RangeUnitKind::Spider => r.spider,
                _ => r.strider,
            }
        } else {
            self.for_kind(kind)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_walking_gate_parses_and_enforces_bounds() {
        let text = include_str!("../../../data/walking-gate.ron");
        let t = Tuning::from_ron(text).expect("stock data/walking-gate.ron must parse");
        assert_eq!(t.commander.max_teleport_events, 0);
        assert_eq!(t.commander.min_swing_ticks, 8);
        assert_eq!(t.commander.min_ds_ticks, 2);
        assert_eq!(t.commander.max_subtick_knee_rate_dps, 450);
        assert_eq!(t.walker04.min_swing_ticks, 10);
        assert_eq!(t.walker04.min_ds_ticks, 3);
        assert_eq!(t.walker04.max_subtick_knee_rate_dps, 220);
        assert_eq!(t.strider.min_swing_ticks, 3);
        assert_eq!(t.spider.min_swing_ticks, 3);
        assert_eq!(t.for_kind(RangeUnitKind::Commander), t.commander);
        assert_eq!(t.for_kind(RangeUnitKind::Walker04), t.walker04);
        assert_eq!(t.for_kind(RangeUnitKind::Strider), t.strider);
        assert_eq!(t.for_kind(RangeUnitKind::Spider), t.spider);

        for (good, bad) in [
            ("min_swing_ticks: 8", "min_swing_ticks: 0"),
            ("max_duty_dev_pct: 8", "max_duty_dev_pct: 0"),
            ("max_subtick_knee_rate_dps: 450", "max_subtick_knee_rate_dps: 99999"),
            ("max_ext98_ticks_pct: 1", "max_ext98_ticks_pct: -1"),
        ] {
            assert!(
                Tuning::from_ron(&text.replace(good, bad)).is_err(),
                "expected error for {bad}"
            );
        }
    }
}
