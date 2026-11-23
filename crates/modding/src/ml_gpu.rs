//! Verified `INT8` GPU batch inference pipeline settings (`data/ml-gpu.ron`, ADR-092 / `docs/13-gpu.md`).
//! Pure integer configuration: zero floats, zero GPU/wgpu dependencies.
//!
//! Lag policy (`docs/13-gpu.md`):
//! - `lag_ticks = 1..=2` applies strictly to advisory/tactical ML inference (e.g. navigation or
//!   tactical scoring advisories) outside same-tick passability, rock connectivity, body collision,
//!   and combat damage/ballistics, which MUST observe world changes on the same tick.
//! - Wiring lagged GPU ML outputs into gameplay requires an explicit ADR exemption.

use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Tuning {
    pub enabled: bool,
    /// Fixed deterministic pipeline latency in simulation ticks (`1..=2`).
    /// Strictly scoped to advisory/tactical ML inference outside same-tick collision/damage (`docs/13-gpu.md`).
    pub lag_ticks: u32,
    /// Minimum batch size to dispatch on GPU; smaller batches run directly on CPU reference.
    pub min_batch_for_gpu: u32,
    /// Upper bound on unit slots per dispatch (`64..=16384`); larger batches fall back cleanly to CPU.
    pub max_batch_units: u32,
    /// Periodic bit-exact spot-verification cadence in ticks (`0` = startup conformance only).
    pub verify_every_ticks: u32,
}

impl Tuning {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let t: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        t.validate()?;
        Ok(t)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(1..=2).contains(&self.lag_ticks) {
            return Err(format!("ml_gpu lag_ticks {} out of 1..=2", self.lag_ticks));
        }
        if !(1..=16_384).contains(&self.min_batch_for_gpu) {
            return Err(format!(
                "ml_gpu min_batch_for_gpu {} out of 1..=16384",
                self.min_batch_for_gpu
            ));
        }
        if !(64..=16_384).contains(&self.max_batch_units)
            || self.max_batch_units < self.min_batch_for_gpu
        {
            return Err(format!(
                "ml_gpu max_batch_units {} invalid (min_batch={})",
                self.max_batch_units, self.min_batch_for_gpu
            ));
        }
        if self.verify_every_ticks > 3600 {
            return Err(format!(
                "ml_gpu verify_every_ticks {} out of 0..=3600",
                self.verify_every_ticks
            ));
        }
        Ok(())
    }

    pub fn stock() -> Self {
        Self::from_ron(include_str!("../../../data/ml-gpu.ron")).expect("stock data/ml-gpu.ron")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_ml_gpu_parses_and_validates_bounds() {
        let raw = include_str!("../../../data/ml-gpu.ron");
        let t = Tuning::from_ron(raw).expect("stock ml-gpu.ron");
        assert!(t.enabled);
        assert_eq!(t.lag_ticks, 2);
        assert_eq!(t.min_batch_for_gpu, 512);
        assert_eq!(t.max_batch_units, 8192);
        assert!(Tuning::from_ron(&raw.replace("lag_ticks: 2", "lag_ticks: 0")).is_err());
        assert!(Tuning::from_ron(&raw.replace("lag_ticks: 2", "lag_ticks: 3")).is_err());
        assert!(Tuning::from_ron(&raw.replace("max_batch_units: 8192", "max_batch_units: 32")).is_err());
    }
}
