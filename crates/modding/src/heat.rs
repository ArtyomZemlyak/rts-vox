//! Heat and secondary combustion tuning for the range (ADR-277). The
//! balance lives in `data/heat.ron`; the model is `sim_core::heat`.
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Transformation {
    pub from: u16,
    pub to: u16,
}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct MeltFlow {
    pub solid: u16,
    pub liquid: u16,
    pub freeze: u32,
}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct HeatTuning {
    /// Share of a cell's heat lost per tick, thousandths; never less than
    /// one unit, so every hot cell goes cold eventually.
    pub cooling_milli: u32,
    /// Ceiling on hot cells visited per tick; the rest wait their turn.
    pub cells_per_tick: usize,
    /// Ticks a lit voxel burns before it is consumed.
    pub burn_ticks: u16,
    #[serde(default)]
    pub transforms: [Option<Transformation>; 4],
    #[serde(default)]
    pub melt_flow: [Option<MeltFlow>; 3],
    #[serde(default)]
    pub melt_moves_per_tick: usize,
    #[serde(default = "legacy_vapor_heat_multiple")]
    pub vapor_heat_multiple: u32,
    /// Energy-conserving heat conduction fraction per tick across 6 solid faces
    /// for hot non-burning cells (thousandths, 0 disables conduction).
    #[serde(default)]
    pub conduction_milli: u32,
    /// Minimum cell heat required to conduct into neighbouring solid voxels.
    #[serde(default = "default_conduction_threshold")]
    pub conduction_threshold: u32,
}
fn legacy_vapor_heat_multiple() -> u32 { 3 }
fn default_conduction_threshold() -> u32 { 180 }
impl HeatTuning {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let t: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        if !(1..=1000).contains(&t.cooling_milli)
            || !(64..=65536).contains(&t.cells_per_tick)
            || !(1..=3600).contains(&t.burn_ticks)
            || t.transforms
                .iter()
                .flatten()
                .any(|p| p.from == 0 || p.to == 0 || p.from == p.to)
            || t.melt_moves_per_tick > 512
            || !(1..=100).contains(&t.vapor_heat_multiple)
            || t.conduction_milli > 250
            || t.melt_flow
                .iter()
                .flatten()
                .any(|p| p.solid == 0 || p.liquid == 0 || p.solid == p.liquid || p.freeze == 0)
        {
            return Err("invalid heat limits".into());
        }
        Ok(t)
    }
}
