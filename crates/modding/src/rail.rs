//! Data-driven railway, multi-lane track, and modular train configuration.
//!
//! All numeric tuning lives in `data/rail.ron` and is parsed with explicit
//! bounds so corrupted files or hostile mods cannot trigger overflow or DoS.

use serde::{Deserialize, Serialize};

pub const MAX_RAIL_NODES: usize = 512;
pub const MAX_RAIL_EDGES: usize = 512;
pub const MAX_RAIL_SECTIONS: usize = 4096;
pub const MAX_TRAINS: usize = 64;
pub const MAX_RAIL_LANES: u8 = 8;
pub const MAX_RAIL_WAYPOINTS: usize = 64;

fn default_one_u8() -> u8 {
    1
}

fn default_one_i8() -> i8 {
    1
}

/// Optional authored level crossing on a prebuilt railway edge.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeRailCrossing {
    pub edge: u16,
    pub s: i32,
}

/// Optional pre-mounted building on a starting train's `RailDeck` car.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeRailMount {
    pub car_index: usize,
    pub unit_index: usize,
    #[serde(default)]
    pub offset: [i32; 3],
    #[serde(default)]
    pub yaw: i32,
}

/// Optional authored starting train consist on a prebuilt railway edge.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeRailTrain {
    #[serde(default)]
    pub allied: bool,
    pub edge: u16,
    pub s: i32,
    #[serde(default = "default_one_i8")]
    pub dir: i8,
    #[serde(default = "default_one_u8")]
    pub lanes: u8,
    /// Rolling-stock specifications `(kind, lanes_w_or_side_locos, len_slots)`.
    pub cars: Vec<(crate::range::RangeUnitKind, u8, u8)>,
    #[serde(default)]
    pub mounts: Vec<RangeRailMount>,
}

impl RangeRailTrain {
    pub fn validate(&self, units: &[crate::range::RangeUnitDef]) -> Result<(), String> {
        if !(1..=MAX_RAIL_LANES).contains(&self.lanes) {
            return Err("invalid rail train lane count".into());
        }
        if self.dir != 1 && self.dir != -1 {
            return Err("invalid rail train direction".into());
        }
        if self.cars.is_empty() || self.cars.len() > 32 {
            return Err("invalid rail train car count".into());
        }
        if self.mounts.len() > self.cars.len().saturating_mul(4) {
            return Err("too many rail train mounts".into());
        }
        for &(kind, a, b) in &self.cars {
            // A live request can be normalised to the depot width before quoting.
            // Authored stock must keep its declared, damageable cross-section.
            use crate::range::RangeUnitKind::{RailDeck, RailLoco};
            if !kind.rail_car() || a == 0 || a > MAX_RAIL_LANES || b == 0 || b > 4
                || (matches!(kind, RailDeck | RailLoco) && a > self.lanes)
            {
                return Err("invalid rail train car specification".into());
            }
        }
        for (mi, m) in self.mounts.iter().enumerate() {
            if m.car_index >= self.cars.len() || m.unit_index >= units.len() {
                return Err("rail train mount index out of bounds".into());
            }
            if self.cars[m.car_index].0 != crate::range::RangeUnitKind::RailDeck {
                return Err("rail train mount target must be a RailDeck car".into());
            }
            if !units[m.unit_index].kind.mountable_on_deck() {
                return Err("rail train mount unit kind is not mountable on RailDeck".into());
            }
            if units[m.unit_index].allied != self.allied {
                return Err("rail train mount unit alliance mismatch".into());
            }
            if self.mounts[..mi].iter().any(|prev| prev.unit_index == m.unit_index) {
                return Err("duplicate unit_index in rail train mounts".into());
            }
        }
        Ok(())
    }
}

/// Optional authored track line inside a `RangeLayout` (pre-built or blueprint).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeRailLine {
    pub waypoints: Vec<[i32; 3]>,
    #[serde(default = "default_one_u8")]
    pub lanes: u8,
    #[serde(default)]
    pub allied: bool,
    #[serde(default)]
    pub prebuilt: bool,
}

impl RangeRailLine {
    pub fn validate(&self, size: [u32; 3]) -> Result<(), String> {
        if self.waypoints.len() < 2 || self.waypoints.len() > MAX_RAIL_WAYPOINTS {
            return Err("invalid rail line waypoint count".into());
        }
        if !(1..=MAX_RAIL_LANES).contains(&self.lanes) {
            return Err("invalid rail line lane count".into());
        }
        for &p in &self.waypoints {
            if p[0] < 0
                || p[1] < 0
                || p[2] < 0
                || p[0] >= size[0] as i32
                || p[1] >= size[1] as i32
                || p[2] >= size[2] as i32
            {
                return Err("rail line waypoint out of bounds".into());
            }
        }
        Ok(())
    }
}

/// Complete railway & modular train balance table loaded from `data/rail.ron`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RailTuning {
    pub lane_pitch_cells: i32,
    pub base_turn_radius_cells: i32,
    pub extra_turn_radius_per_lane: i32,
    pub max_grade_permille: u32,
    pub section_len_cells: i32,
    pub clearance_height_cells: i32,
    pub wide_clearance_height_cells: i32,
    pub trench_cover_depth_cells: i32,
    pub bridge_min_clearance_cells: i32,
    pub bridge_deck_thick_cells: i32,
    pub bridge_pier_width_cells: i32,
    pub bridge_pier_spacing_cells: i32,

    pub bed_material: u16,
    pub rail_material: u16,
    pub rail_edits_in_flight: u32,
    pub track_cost_iu_per_lane_cell: u64,
    pub bridge_cost_iu_per_lane_cell: u64,
    pub damage_ratio_permille: u32,
    pub broken_ratio_permille: u32,
    pub max_water_depth_cells: i32,

    pub max_speed_cells_s: i32,
    pub heavy_speed_cells_s: i32,
    pub loco_tractive_kn: u32,
    pub brake_decel_cells_s2: i32,
    pub emergency_decel_cells_s2: i32,
    pub rolling_drag_permille: u32,
    pub coupler_gap_cells: i32,
    pub bogie_inset_cells: i32,
    pub loco_power_per_tick: u64,
    pub max_cars_per_train: u8,

    pub wagon_tank_iu: u64,
    pub loader_rate_iu_per_tick: u64,
    pub loader_reach_cells: i32,
    pub loader_buffer_iu: u64,

    pub crossing_approach_cells: i32,
    pub crossing_stop_margin_cells: i32,
    pub crossing_starve_ticks: u32,
    pub ram_min_speed_cells_s: i32,
    pub derail_scatter_speed_cells_s: i32,

    pub borer_radius_cells: u32,
    pub borer_reach_cells: u32,
    pub borer_edits_per_tick: u32,
    pub borer_min_rock_roof_cells: i32,

    pub deck_slot_len_cells: i32,
    pub deck_height_cells: i32,
    pub mount_reach_cells: i32,
    pub transfer_speed_cells_s: i32,
    pub derail_threshold_cells_s: i32,
    pub kupel_radius_cells: i32,
    pub pryaha_radius_cells: i32,
    pub artillery_brace_ticks: u32,
    pub factory_onboard_supply_reach_cells: i32,

    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_sections: usize,
    pub max_trains: usize,
    pub max_lanes: u8,
}

impl Default for RailTuning {
    fn default() -> Self {
        Self::stock()
    }
}

impl RailTuning {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let t: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        t.validate()?;
        Ok(t)
    }

    pub fn stock() -> Self {
        Self::stock_ref().clone()
    }

    pub fn stock_ref() -> &'static Self {
        static STOCK: std::sync::LazyLock<RailTuning> = std::sync::LazyLock::new(|| {
            RailTuning::from_ron(include_str!("../../../data/rail.ron")).expect("stock data/rail.ron")
        });
        &STOCK
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(20..=80).contains(&self.lane_pitch_cells)
            || !(80..=1000).contains(&self.base_turn_radius_cells)
            || !(20..=400).contains(&self.extra_turn_radius_per_lane)
            || !(10..=250).contains(&self.max_grade_permille)
            || !(40..=400).contains(&self.section_len_cells)
            || !(24..=160).contains(&self.clearance_height_cells)
            || !(self.clearance_height_cells..=200).contains(&self.wide_clearance_height_cells)
            || !(8..=120).contains(&self.trench_cover_depth_cells)
            || !(2..=40).contains(&self.bridge_min_clearance_cells)
            || !(4..=24).contains(&self.bridge_deck_thick_cells)
            || !(8..=64).contains(&self.bridge_pier_width_cells)
            || !(64..=640).contains(&self.bridge_pier_spacing_cells)
        {
            return Err("invalid rail geometry tuning".into());
        }
        if self.bed_material == 0
            || self.rail_material == 0
            || !(64..=8192).contains(&self.rail_edits_in_flight)
            || self.track_cost_iu_per_lane_cell == 0
            || self.bridge_cost_iu_per_lane_cell == 0
            || !(1..1000).contains(&self.damage_ratio_permille)
            || !(self.damage_ratio_permille + 1..=1000).contains(&self.broken_ratio_permille)
            || !(2..=80).contains(&self.max_water_depth_cells)
        {
            return Err("invalid rail construction/damage tuning".into());
        }
        if !(10..=300).contains(&self.max_speed_cells_s)
            || !(10..=self.max_speed_cells_s).contains(&self.heavy_speed_cells_s)
            || !(50..=10_000).contains(&self.loco_tractive_kn)
            || !(10..=400).contains(&self.brake_decel_cells_s2)
            || !(self.brake_decel_cells_s2..=600).contains(&self.emergency_decel_cells_s2)
            || self.rolling_drag_permille > 200
            || !(2..=40).contains(&self.coupler_gap_cells)
            || !(4..=80).contains(&self.bogie_inset_cells)
            || self.loco_power_per_tick > 100_000
            || !(1..=32).contains(&self.max_cars_per_train)
        {
            return Err("invalid rail kinematics tuning".into());
        }
        if self.wagon_tank_iu == 0
            || self.wagon_tank_iu > (1u64 << 40)
            || self.loader_rate_iu_per_tick == 0
            || self.loader_rate_iu_per_tick > (1u64 << 36)
            || !(20..=400).contains(&self.loader_reach_cells)
            || self.loader_buffer_iu == 0
            || self.loader_buffer_iu > (1u64 << 40)
        {
            return Err("invalid rail logistics tuning".into());
        }
        if !(40..=800).contains(&self.crossing_approach_cells)
            || !(8..=200).contains(&self.crossing_stop_margin_cells)
            || !(20..=2000).contains(&self.crossing_starve_ticks)
            || !(1..=self.max_speed_cells_s).contains(&self.ram_min_speed_cells_s)
            || !(1..=300).contains(&self.derail_scatter_speed_cells_s)
        {
            return Err("invalid rail crossing/collision tuning".into());
        }
        if !(12..=64).contains(&self.borer_radius_cells)
            || !(20..=240).contains(&self.borer_reach_cells)
            || !(64..=4096).contains(&self.borer_edits_per_tick)
            || !(4..=64).contains(&self.borer_min_rock_roof_cells)
            || !(20..=160).contains(&self.deck_slot_len_cells)
            || !(4..=48).contains(&self.deck_height_cells)
            || !(1..=800).contains(&self.mount_reach_cells)
            || !(0..=self.max_speed_cells_s).contains(&self.transfer_speed_cells_s)
            || !(0..=self.max_speed_cells_s).contains(&self.derail_threshold_cells_s)
            || !(16..=512).contains(&self.kupel_radius_cells)
            || !(16..=512).contains(&self.pryaha_radius_cells)
            || self.artillery_brace_ticks > 200
            || !(40..=800).contains(&self.factory_onboard_supply_reach_cells)
        {
            return Err("invalid rail borer/deck tuning".into());
        }
        if !(8..=MAX_RAIL_NODES).contains(&self.max_nodes)
            || !(8..=MAX_RAIL_EDGES).contains(&self.max_edges)
            || !(32..=MAX_RAIL_SECTIONS).contains(&self.max_sections)
            || !(1..=MAX_TRAINS).contains(&self.max_trains)
            || !(1..=MAX_RAIL_LANES).contains(&self.max_lanes)
        {
            return Err("invalid rail hard caps".into());
        }
        Ok(())
    }

    /// Minimum centerline turning radius (cells) for a track of `lanes` width.
    pub fn min_turn_radius(&self, lanes: u8) -> i32 {
        let k = i32::from(lanes.max(1));
        self.base_turn_radius_cells
            .saturating_add(self.extra_turn_radius_per_lane.saturating_mul(k - 1))
    }

    /// Speed ceiling (cells/s) for a train spanning `train_lanes` lanes.
    pub fn speed_cap(&self, train_lanes: u8) -> i32 {
        if train_lanes <= 1 {
            self.max_speed_cells_s
        } else {
            self.heavy_speed_cells_s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_rail_ron_parses_and_validates() {
        let t = RailTuning::stock();
        assert_eq!(t.lane_pitch_cells, 40);
        assert_eq!(t.max_lanes, 8);
        assert_eq!(t.min_turn_radius(1), 240);
        assert_eq!(t.min_turn_radius(3), 400);
        assert_eq!(t.speed_cap(1), t.max_speed_cells_s);
        assert_eq!(t.speed_cap(2), t.heavy_speed_cells_s);
    }

    #[test]
    fn authored_decks_and_engines_must_fit_the_train_before_spawning() {
        use crate::range::RangeUnitKind::{RailDeck, RailLoco};
        for kind in [RailDeck, RailLoco] {
            let mut train = RangeRailTrain {
                allied: true, edge: 0, s: 450, dir: 1, lanes: 2,
                cars: vec![(kind, 3, 2)], mounts: vec![],
            };
            assert!(train.validate(&[]).is_err());
            train.lanes = 3;
            assert!(train.validate(&[]).is_ok());
        }
    }

    #[test]
    fn deck_transfer_and_shield_limits_are_checked_before_start() {
        let t = RailTuning::stock();
        for bad in [
            RailTuning { mount_reach_cells: 0, ..t.clone() },
            RailTuning { transfer_speed_cells_s: -1, ..t.clone() },
            RailTuning { derail_threshold_cells_s: t.max_speed_cells_s + 1, ..t.clone() },
            RailTuning { kupel_radius_cells: 15, ..t.clone() },
            RailTuning { pryaha_radius_cells: i32::MAX, ..t.clone() },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn invalid_rail_bounds_rejected() {
        let mut t = RailTuning::stock();
        t.broken_ratio_permille = t.damage_ratio_permille;
        assert!(t.validate().is_err());

        let mut t2 = RailTuning::stock();
        t2.max_lanes = MAX_RAIL_LANES + 1;
        assert!(t2.validate().is_err());

        let line = RangeRailLine {
            waypoints: vec![[10, 16, 10]],
            lanes: 1,
            allied: true,
            prebuilt: false,
        };
        assert!(line.validate([512, 128, 512]).is_err());
    }
}
