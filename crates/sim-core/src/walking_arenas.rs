//! Shared deterministic 12-surface walking arenas (`EngineSurface`, `SurfaceArena`)
//! for automated walking verification suites and `walking_lab` headless diagnostics.
//! Pure integer / `Fx` procedural geometry; zero floating-point, zero hash containers,
//! and zero wall-clock or I/O dependencies.

use super::battle::Order;
use super::{BlastRange, FLOOR};
use fx::Fx;
use modding::explosion::ExplosionConfig;
use modding::range::{RangeBlock, RangeLayout, RangeUnitDef, RangeUnitKind};
use voxel::{Generator, World};

/// Border offset so `Walker04` (`shape.half = [200, 200]`, `bounds_hi_y = 397`)
/// never clips `[0..nx, 0..ny, 0..nz]` across any of the 12 compact arenas.
pub const PAD: i32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EngineSurface {
    SoilGrass,
    DenseForest,
    TerracedHills,
    ForestedHills,
    CratersDynamic,
    ConcreteSteelStairs,
    RockyBoulders,
    DebrisRubbleHeaps,
    SandDunesFlow,
    WaterFordShore,
    MoltenScorched,
    SCanyonCauseway,
    MetronomeFlat,
    SplitStairRidge,
    CrossSideSlope,
}

impl EngineSurface {
    /// Original 12-surface stock suite (`48` cases across 4 walkers).
    pub const STOCK_12: [Self; 12] = [
        Self::SoilGrass,
        Self::DenseForest,
        Self::TerracedHills,
        Self::ForestedHills,
        Self::CratersDynamic,
        Self::ConcreteSteelStairs,
        Self::RockyBoulders,
        Self::DebrisRubbleHeaps,
        Self::SandDunesFlow,
        Self::WaterFordShore,
        Self::MoltenScorched,
        Self::SCanyonCauseway,
    ];

    /// Preserves exact 48-case compatibility for `all_surfaces_walking_tests` and `--preset all`.
    pub const ALL: [Self; 12] = Self::STOCK_12;

    /// Complete 15-surface catalog including Wave 1 torture arenas.
    pub const ALL_SURFACES: [Self; 15] = [
        Self::SoilGrass,
        Self::DenseForest,
        Self::TerracedHills,
        Self::ForestedHills,
        Self::CratersDynamic,
        Self::ConcreteSteelStairs,
        Self::RockyBoulders,
        Self::DebrisRubbleHeaps,
        Self::SandDunesFlow,
        Self::WaterFordShore,
        Self::MoltenScorched,
        Self::SCanyonCauseway,
        Self::MetronomeFlat,
        Self::SplitStairRidge,
        Self::CrossSideSlope,
    ];

    pub const QUICK_PRESET: [Self; 4] = [
        Self::ForestedHills,
        Self::CratersDynamic,
        Self::ConcreteSteelStairs,
        Self::SCanyonCauseway,
    ];

    pub const HARD_PRESET: [Self; 4] = [
        Self::MoltenScorched,
        Self::RockyBoulders,
        Self::DebrisRubbleHeaps,
        Self::SCanyonCauseway,
    ];

    pub const TORTURE_PRESET: [Self; 8] = [
        Self::MetronomeFlat,
        Self::SplitStairRidge,
        Self::CrossSideSlope,
        Self::ConcreteSteelStairs,
        Self::RockyBoulders,
        Self::CratersDynamic,
        Self::WaterFordShore,
        Self::SCanyonCauseway,
    ];

    /// Arena families whose entire obstacle layout comes from the generator.
    pub const SEEDED_SURFACES: [Self; 8] = [
        Self::DenseForest,
        Self::TerracedHills,
        Self::ForestedHills,
        Self::ConcreteSteelStairs,
        Self::RockyBoulders,
        Self::SCanyonCauseway,
        Self::SplitStairRidge,
        Self::CrossSideSlope,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::SoilGrass => "SoilGrass",
            Self::DenseForest => "DenseForest",
            Self::TerracedHills => "TerracedHills",
            Self::ForestedHills => "ForestedHills",
            Self::CratersDynamic => "CratersDynamic",
            Self::ConcreteSteelStairs => "ConcreteSteelStairs",
            Self::RockyBoulders => "RockyBoulders",
            Self::DebrisRubbleHeaps => "DebrisRubbleHeaps",
            Self::SandDunesFlow => "SandDunesFlow",
            Self::WaterFordShore => "WaterFordShore",
            Self::MoltenScorched => "MoltenScorched",
            Self::SCanyonCauseway => "SCanyonCauseway",
            Self::MetronomeFlat => "MetronomeFlat",
            Self::SplitStairRidge => "SplitStairRidge",
            Self::CrossSideSlope => "CrossSideSlope",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::SoilGrass => "soil",
            Self::DenseForest => "forest",
            Self::TerracedHills => "hills",
            Self::ForestedHills => "forest-hills",
            Self::CratersDynamic => "craters",
            Self::ConcreteSteelStairs => "stairs",
            Self::RockyBoulders => "boulders",
            Self::DebrisRubbleHeaps => "rubble",
            Self::SandDunesFlow => "sand",
            Self::WaterFordShore => "water",
            Self::MoltenScorched => "molten",
            Self::SCanyonCauseway => "canyon",
            Self::MetronomeFlat => "metronome",
            Self::SplitStairRidge => "split-stair",
            Self::CrossSideSlope => "side-slope",
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        let t = token.trim();
        for s in Self::ALL_SURFACES {
            if t.eq_ignore_ascii_case(s.slug()) || t.eq_ignore_ascii_case(s.name()) {
                return Some(s);
            }
        }
        if t.eq_ignore_ascii_case("forest_hills") || t.eq_ignore_ascii_case("foresthills") {
            return Some(Self::ForestedHills);
        }
        if t.eq_ignore_ascii_case("s-canyon") || t.eq_ignore_ascii_case("scanyon") {
            return Some(Self::SCanyonCauseway);
        }
        if t.eq_ignore_ascii_case("split_stair") || t.eq_ignore_ascii_case("splitstair") {
            return Some(Self::SplitStairRidge);
        }
        if t.eq_ignore_ascii_case("side_slope") || t.eq_ignore_ascii_case("sideslope") {
            return Some(Self::CrossSideSlope);
        }
        None
    }

    pub fn default_ticks(self) -> u32 {
        match self {
            Self::SCanyonCauseway => 660,
            Self::MetronomeFlat => 600,
            Self::SplitStairRidge | Self::CrossSideSlope => 520,
            _ => 420,
        }
    }

    pub fn arena_xz(self) -> [u32; 2] {
        if self == Self::MetronomeFlat {
            [1152, 896]
        } else {
            [896, 896]
        }
    }

    pub fn endpoints(self) -> ([i32; 2], [i32; 2]) {
        let (s, g) = match self {
            Self::SoilGrass | Self::DenseForest => ([112, 160], [528, 280]),
            Self::TerracedHills | Self::ForestedHills => ([112, 136], [528, 312]),
            Self::CratersDynamic => ([112, 256], [528, 256]),
            Self::ConcreteSteelStairs => ([112, 160], [528, 288]),
            Self::RockyBoulders => ([112, 208], [512, 264]),
            Self::DebrisRubbleHeaps => ([112, 240], [512, 256]),
            Self::SandDunesFlow => ([112, 168], [512, 280]),
            Self::WaterFordShore => ([112, 180], [528, 272]),
            Self::MoltenScorched => ([112, 240], [512, 256]),
            Self::SCanyonCauseway => ([80, 232], [488, 160]),
            Self::MetronomeFlat => ([128, 320], [728, 320]),
            Self::SplitStairRidge => ([112, 256], [528, 256]),
            Self::CrossSideSlope => ([104, 256], [536, 256]),
        };
        ([s[0] + PAD, s[1] + PAD], [g[0] + PAD, g[1] + PAD])
    }
}

pub const WALKERS: [RangeUnitKind; 4] = [
    RangeUnitKind::Strider,
    RangeUnitKind::Spider,
    RangeUnitKind::Walker04,
    RangeUnitKind::Commander,
];

pub fn walker_name(kind: RangeUnitKind) -> &'static str {
    match kind {
        RangeUnitKind::Strider => "Strider",
        RangeUnitKind::Spider => "Spider",
        RangeUnitKind::Walker04 => "Walker04",
        RangeUnitKind::Commander => "Commander",
        _ => "Other",
    }
}

pub fn walker_slug(kind: RangeUnitKind) -> &'static str {
    match kind {
        RangeUnitKind::Strider => "strider",
        RangeUnitKind::Spider => "spider",
        RangeUnitKind::Walker04 => "walker04",
        RangeUnitKind::Commander => "commander",
        _ => "other",
    }
}

pub fn parse_walker_token(token: &str) -> Option<RangeUnitKind> {
    let t = token.trim();
    if t.eq_ignore_ascii_case("strider") {
        Some(RangeUnitKind::Strider)
    } else if t.eq_ignore_ascii_case("spider") {
        Some(RangeUnitKind::Spider)
    } else if t.eq_ignore_ascii_case("walker04")
        || t.eq_ignore_ascii_case("walker-04")
        || t.eq_ignore_ascii_case("walker_04")
    {
        Some(RangeUnitKind::Walker04)
    } else if t.eq_ignore_ascii_case("commander") {
        Some(RangeUnitKind::Commander)
    } else {
        None
    }
}

pub struct SurfaceArena {
    pub surface: EngineSurface,
    pub avoid: Vec<[i32; 2]>,
}

impl SurfaceArena {
    fn near_avoid(&self, wx: i32, wz: i32, radius: i32) -> bool {
        for &p in &self.avoid {
            let dx = wx - p[0];
            let dz = wz - p[1];
            if dx * dx + dz * dz < radius * radius {
                return true;
            }
        }
        false
    }

    fn hill_top(x: i32, z: i32) -> i32 {
        if !(176..=464).contains(&x) {
            return FLOOR;
        }
        let env = ((x - 176) / 4).min((464 - x) / 4).clamp(0, 12);
        let d1 = (2 * (x - 248) + (z - 196)).abs();
        let s1 = (12 - d1 / 9).max(0);
        let r1 = if s1 >= 11 { 12 } else { (s1 / 2) * 2 };
        let d2 = (2 * (x - 392) - (z - 252)).abs();
        let s2 = (12 - d2 / 9).max(0);
        let r2 = match s2 {
            11..=12 => 12,
            8..=10 => 9,
            6..=7 => 6,
            4..=5 => 4,
            2..=3 => 2,
            _ => 0,
        };
        FLOOR + r1.max(r2).min(env)
    }

    fn tree_at(&self, wx: i32, wz: i32) -> Option<(i32, i32, bool)> {
        if !matches!(
            self.surface,
            EngineSurface::DenseForest | EngineSurface::ForestedHills
        ) {
            return None;
        }
        let (z_min, z_max) = if self.surface == EngineSurface::DenseForest {
            (130, 310)
        } else {
            (120, 336)
        };
        let (x, z) = (wx - PAD, wz - PAD);
        if !(160..=480).contains(&x) || !(z_min..=z_max).contains(&z) {
            return None;
        }
        let row = (z - z_min) / 28;
        let tz = z_min + 12 + row * 28;
        if (z - tz) < -2 || (z - tz) >= 4 {
            return None;
        }
        let shift = if row % 2 == 1 { 14 } else { 0 };
        let col = (x - (168 + shift)).div_euclid(28);
        let tx = 168 + shift + col * 28;
        if tx < 168 || tx > 468 || (x - tx) < -2 || (x - tx) >= 4 {
            return None;
        }
        let (wtx, wtz) = (tx + PAD, tz + PAD);
        if self.near_avoid(wtx, wtz, 44) {
            return None;
        }
        let h00 = self.ground_height(wtx, wtz);
        let h10 = self.ground_height(wtx + 1, wtz);
        let h01 = self.ground_height(wtx, wtz + 1);
        let h11 = self.ground_height(wtx + 1, wtz + 1);
        let base = h00.min(h10).min(h01).min(h11);
        let top = h00.max(h10).max(h01).max(h11);
        let in_trunk = (0..2).contains(&(x - tx)) && (0..2).contains(&(z - tz));
        Some((base, top, in_trunk))
    }

    fn stairs_height_and_deck(x: i32, z: i32) -> (i32, bool) {
        if !(48..=448).contains(&z) {
            return (FLOOR, false);
        }
        let u_num = 4 * (x - 320) + (z - 224);
        let au = u_num.abs();
        if au <= 160 {
            (FLOOR + 15, true)
        } else if au <= 208 {
            (FLOOR + 10, false)
        } else if au <= 256 {
            (FLOOR + 7, false)
        } else if au <= 304 {
            (FLOOR + 3, false)
        } else {
            (FLOOR, false)
        }
    }

    fn rocky_height_and_gravel(&self, wx: i32, wz: i32) -> (i32, bool) {
        let (x, z) = (wx - PAD, wz - PAD);
        const PILLARS: [([i32; 2], [i32; 2]); 4] = [
            ([220, 220], [230, 230]),
            ([386, 248], [398, 260]),
            ([296, 76], [306, 86]),
            ([312, 404], [324, 416]),
        ];
        for &(lo, hi) in &PILLARS {
            if (lo[0]..hi[0]).contains(&x) && (lo[1]..hi[1]).contains(&z) {
                return (FLOOR + 18, false);
            }
        }
        if self.near_avoid(wx, wz, 48) || !(156..=468).contains(&x) || !(96..=384).contains(&z) {
            return (FLOOR, true);
        }
        let gx = x.div_euclid(20);
        let gz = z.div_euclid(20);
        let lx = x.rem_euclid(20);
        let lz = z.rem_euclid(20);
        let hash = (gx as u32)
            .wrapping_mul(73856093)
            .wrapping_add((gz as u32).wrapping_mul(19349663));
        let cx = 6 + (hash % 8) as i32;
        let cz = 6 + ((hash >> 5) % 8) as i32;
        let dist = (lx - cx).abs().max((lz - cz).abs());
        match hash % 5 {
            0 if dist <= 4 => {
                let h = if dist <= 1 { 4 } else if dist <= 3 { 2 } else { 1 };
                (FLOOR + h, false)
            }
            1 if dist <= 3 => {
                let h = if dist <= 1 { 3 } else { 2 };
                (FLOOR + h, false)
            }
            2 if dist <= 4 => {
                let h = if dist <= 2 { 2 } else { 1 };
                (FLOOR + h, true)
            }
            3 if dist <= 2 => (FLOOR + 1, false),
            _ => (FLOOR, (gx + gz) % 2 == 0),
        }
    }

    fn sand_dune_height_and_crust(&self, wx: i32, wz: i32) -> (i32, bool) {
        let (x, z) = (wx - PAD, wz - PAD);
        if self.near_avoid(wx, wz, 42) || !(156..=468).contains(&x) || !(96..=384).contains(&z) {
            return (FLOOR, false);
        }
        let env = ((x - 156) / 4).min((468 - x) / 4).clamp(0, 10);
        let d1 = (2 * (x - 236) + (z - 196)).abs();
        let dune1 = (10 - d1 / 7).max(0);
        let d2 = (2 * (x - 384) - (z - 252)).abs();
        let dune2 = (9 - d2 / 7).max(0);
        let mut h = dune1.max(dune2).min(env);

        let in_scarp = (244..=356).contains(&x) && (248..=260).contains(&z);
        if in_scarp {
            h = h.max(9);
        }

        let vitrified = !in_scarp
            && ((dune1 >= 8 && (x + z) % 3 != 0)
                || (dune2 >= 7 && (x - z).rem_euclid(4) < 2)
                || (h == 0 && (300..=336).contains(&x) && (204..=232).contains(&z)));
        (FLOOR + h, vitrified)
    }

    fn water_ford_height(x: i32, z: i32) -> (i32, u16) {
        if !(56..=416).contains(&z) {
            return (FLOOR, 1);
        }
        let xc = 320 + (z - 226) / 4;
        let dx = (x - xc).abs();
        let depth = if dx <= 18 {
            4
        } else if dx <= 24 {
            3
        } else if dx <= 36 {
            (36 - dx + 3) / 4
        } else {
            0
        };
        let top = FLOOR - depth;
        let mat = if dx <= 42 && (x + z).rem_euclid(3) != 0 {
            10
        } else {
            1
        };
        (top, mat)
    }

    fn molten_basin_column(x: i32, z: i32) -> (i32, u16) {
        if !(176..=448).contains(&x) || !(160..=336).contains(&z) {
            return (FLOOR, 12);
        }
        let bowl = |cx: i32, cz: i32| -> i32 {
            let dx = x - cx;
            let dz = z - cz;
            let r = ((dx * dx + dz * dz) as u32).isqrt() as i32;
            if r <= 20 {
                -4 + r / 7
            } else if r <= 36 {
                -1 + (r - 20) / 4
            } else if r <= 48 {
                3 - (r - 36) / 4
            } else {
                0
            }
        };
        let mut h = FLOOR + (bowl(256, 244) + bowl(372, 252)).clamp(-4, 4);

        if (236..=396).contains(&x) {
            if (196..=204).contains(&z) || (292..=300).contains(&z) {
                h = FLOOR + 4;
            } else if (205..=210).contains(&z) || (286..=291).contains(&z) {
                h = FLOOR + 2;
            }
        }
        (h, 12)
    }

    fn molten_shelf_liquid(x: i32, y: i32, z: i32) -> Option<u16> {
        if !(244..=388).contains(&x) || (x - 244).rem_euclid(12) >= 4 {
            return None;
        }
        let on_north_shelf = (202..=204).contains(&z);
        let on_south_shelf = (292..=294).contains(&z);
        if !on_north_shelf && !on_south_shelf {
            return None;
        }
        if (FLOOR + 4..FLOOR + 6).contains(&y) {
            let kind = match ((x - 244) / 12) % 3 {
                0 => 13,
                1 => 14,
                _ => 16,
            };
            return Some(kind);
        }
        None
    }

    fn s_canyon_height(x: i32, z: i32) -> i32 {
        if (192..200).contains(&x) && z < 264 {
            return FLOOR + 18;
        }
        if (416..424).contains(&x) && z >= 296 {
            return FLOOR + 18;
        }
        if (136..215).contains(&z) {
            if (404..420).contains(&x) || (533..549).contains(&x) {
                return FLOOR + 2;
            }
            if (420..436).contains(&x) || (517..533).contains(&x) {
                return FLOOR + 4;
            }
            if (436..452).contains(&x) || (501..517).contains(&x) {
                return FLOOR + 6;
            }
            if (452..=500).contains(&x) {
                return FLOOR + 8;
            }
        }
        FLOOR
    }

    fn split_stair_height_and_mat(x: i32, z: i32) -> (i32, u16) {
        if (184..=448).contains(&x) && ((136..148).contains(&z) || (364..=376).contains(&z)) {
            return (FLOOR + 18, 6);
        }
        if !(184..=448).contains(&x) || !(148..364).contains(&z) {
            return (FLOOR, 1);
        }
        let dx_edge = (x - 184).min(448 - x);
        let stage = if dx_edge < 36 {
            1
        } else if dx_edge < 72 {
            2
        } else {
            3
        };
        let dz = z - 256;
        if dz == 0 {
            return (FLOOR + 1, 3);
        }
        if dz < 0 {
            let lat = -dz;
            if lat <= 3 {
                return (FLOOR + 2, 2);
            }
            if lat <= 11 {
                return (FLOOR + 3, 2);
            }
            let h = match stage {
                1 => FLOOR + 3,
                2 => FLOOR + 6,
                _ => {
                    if lat <= 22 {
                        FLOOR + 6
                    } else {
                        FLOOR + 9
                    }
                }
            };
            (h, 2)
        } else {
            let lat = dz;
            if lat <= 3 {
                return (FLOOR - 2, 6);
            }
            if lat <= 11 || stage == 1 {
                return (FLOOR - 3, 6);
            }
            (FLOOR - 6, 6)
        }
    }

    fn cross_side_slope_height_and_mat(x: i32, z: i32) -> (i32, u16) {
        if (296..=368).contains(&x) && !(148..364).contains(&z) {
            return (FLOOR + 18, 6);
        }
        if (128..=548).contains(&x) && ((136..148).contains(&z) || (364..=376).contains(&z)) {
            return (FLOOR + 18, 6);
        }
        if !(148..364).contains(&z) {
            return (FLOOR, 1);
        }
        if (132..=300).contains(&x) {
            let env_pct = ((x - 132) * 100 / 60)
                .min((300 - x) * 100 / 60)
                .clamp(0, 100);
            let dz = (z - 256).clamp(-30, 30);
            let target_delta = -(dz * 9) / 22;
            let h = FLOOR + (target_delta * env_pct) / 100;
            let mat = if dz <= 0 { 6 } else { 2 };
            return (h, mat);
        }
        if (304..=544).contains(&x) {
            let run = (x - 304).min(544 - x);
            let rise = ((run * 7) / 38).min(21);
            let mat = if rise >= 19 { 3 } else { 2 };
            return (FLOOR + rise, mat);
        }
        (FLOOR, 1)
    }

    pub fn ground_height(&self, wx: i32, wz: i32) -> i32 {
        let (x, z) = (wx - PAD, wz - PAD);
        match self.surface {
            EngineSurface::SoilGrass
            | EngineSurface::MetronomeFlat
            | EngineSurface::DenseForest
            | EngineSurface::CratersDynamic
            | EngineSurface::DebrisRubbleHeaps => FLOOR,
            EngineSurface::TerracedHills | EngineSurface::ForestedHills => Self::hill_top(x, z),
            EngineSurface::ConcreteSteelStairs => Self::stairs_height_and_deck(x, z).0,
            EngineSurface::RockyBoulders => self.rocky_height_and_gravel(wx, wz).0,
            EngineSurface::SandDunesFlow => self.sand_dune_height_and_crust(wx, wz).0,
            EngineSurface::WaterFordShore => Self::water_ford_height(x, z).0,
            EngineSurface::MoltenScorched => Self::molten_basin_column(x, z).0,
            EngineSurface::SCanyonCauseway => Self::s_canyon_height(x, z),
            EngineSurface::SplitStairRidge => Self::split_stair_height_and_mat(x, z).0,
            EngineSurface::CrossSideSlope => Self::cross_side_slope_height_and_mat(x, z).0,
        }
    }

    pub fn voxel_material(&self, wx: i32, wy: i32, wz: i32) -> u16 {
        if wy <= 0 {
            return 6;
        }
        let (x, z) = (wx - PAD, wz - PAD);
        match self.surface {
            EngineSurface::SoilGrass | EngineSurface::MetronomeFlat => {
                if wy < FLOOR - 1 {
                    1
                } else if wy == FLOOR - 1 {
                    7
                } else {
                    0
                }
            }
            EngineSurface::DenseForest => {
                if wy < FLOOR - 1 {
                    return 1;
                }
                if wy == FLOOR - 1 {
                    return 7;
                }
                if let Some((base, top, in_trunk)) = self.tree_at(wx, wz) {
                    if in_trunk && wy >= base && wy < top + 12 {
                        return 5;
                    }
                    if wy >= top + 10 && wy < top + 14 {
                        return 4;
                    }
                }
                0
            }
            EngineSurface::TerracedHills | EngineSurface::ForestedHills => {
                let ground = Self::hill_top(x, z);
                if wy < ground {
                    if wy < FLOOR {
                        return 1;
                    }
                    if ground >= FLOOR + 6
                        && (wy + 1 == ground && (x + z) % 2 == 0 || wy + 2 < ground)
                    {
                        return 6;
                    }
                    return 1;
                }
                if let Some((base, top, in_trunk)) = self.tree_at(wx, wz) {
                    if in_trunk && wy >= base && wy < top + 12 {
                        return 5;
                    }
                    if wy >= top + 10 && wy < top + 14 {
                        return 4;
                    }
                }
                0
            }
            EngineSurface::CratersDynamic | EngineSurface::DebrisRubbleHeaps => {
                if wy < FLOOR {
                    1
                } else {
                    0
                }
            }
            EngineSurface::ConcreteSteelStairs => {
                let (ground, is_steel_deck) = Self::stairs_height_and_deck(x, z);
                if wy < ground {
                    if is_steel_deck && wy >= ground - 2 {
                        3
                    } else {
                        2
                    }
                } else {
                    0
                }
            }
            EngineSurface::RockyBoulders => {
                let (ground, gravel_top) = self.rocky_height_and_gravel(wx, wz);
                if wy < ground {
                    if gravel_top && wy >= ground - 2 {
                        8
                    } else {
                        6
                    }
                } else {
                    0
                }
            }
            EngineSurface::SandDunesFlow => {
                let (ground, vitrified) = self.sand_dune_height_and_crust(wx, wz);
                if wy < ground {
                    if wy < FLOOR - 3 {
                        1
                    } else if vitrified && wy >= ground - 2 {
                        12
                    } else {
                        10
                    }
                } else {
                    0
                }
            }
            EngineSurface::WaterFordShore => {
                let (ground, top_mat) = Self::water_ford_height(x, z);
                if wy < ground {
                    if wy >= ground - 3 {
                        top_mat
                    } else {
                        1
                    }
                } else {
                    0
                }
            }
            EngineSurface::MoltenScorched => {
                let (ground, top_mat) = Self::molten_basin_column(x, z);
                if wy < ground {
                    if wy >= ground - 3 {
                        top_mat
                    } else {
                        6
                    }
                } else if let Some(liq) = Self::molten_shelf_liquid(x, wy, z) {
                    liq
                } else {
                    0
                }
            }
            EngineSurface::SCanyonCauseway => {
                let ground = Self::s_canyon_height(x, z);
                if wy < ground {
                    6
                } else {
                    0
                }
            }
            EngineSurface::SplitStairRidge => {
                let (ground, top_mat) = Self::split_stair_height_and_mat(x, z);
                if wy < ground {
                    if wy >= ground - 3 {
                        top_mat
                    } else {
                        6
                    }
                } else {
                    0
                }
            }
            EngineSurface::CrossSideSlope => {
                let (ground, top_mat) = Self::cross_side_slope_height_and_mat(x, z);
                if wy < ground {
                    if wy >= ground - 3 {
                        top_mat
                    } else {
                        6
                    }
                } else {
                    0
                }
            }
        }
    }
}

impl Generator for SurfaceArena {
    fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        Some(self.ground_height(x as i32, z as i32) as u32)
    }

    fn batches_columns(&self) -> bool {
        true
    }

    fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<u16> {
        let air_y = match self.surface {
            EngineSurface::SplitStairRidge | EngineSurface::CrossSideSlope => 56,
            _ => 44,
        };
        if min[1] >= 1 && max[1] <= 9 {
            let sub = match self.surface {
                EngineSurface::ConcreteSteelStairs => 2,
                EngineSurface::RockyBoulders
                | EngineSurface::MoltenScorched
                | EngineSurface::SCanyonCauseway
                | EngineSurface::SplitStairRidge
                | EngineSurface::CrossSideSlope => 6,
                _ => 1,
            };
            Some(sub)
        } else if min[1] >= air_y {
            Some(0)
        } else {
            None
        }
    }

    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        self.voxel_material(x as i32, y as i32, z as i32)
    }

    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        let air_y = match self.surface {
            EngineSurface::SplitStairRidge | EngineSurface::CrossSideSlope => 56,
            _ => 44,
        };
        let (xi, zi) = (x as i32, z as i32);
        for (dy, slot) in out.iter_mut().enumerate() {
            let yi = y0 as i32 + dy as i32;
            if yi >= air_y {
                out[dy..].fill(0);
                break;
            }
            *slot = self.voxel_material(xi, yi, zi);
        }
    }
}

/// Moves and stretches obstacle bands while leaving the start and goal flatlands
/// in their original coordinates. The same transform is used for every read of a column.
struct CourseWarp {
    knots: [i32; 5],
    shifts: [[i32; 2]; 5],
}

impl CourseWarp {
    fn new(seed: u64, spawn: [i32; 2], goal: [i32; 2]) -> Self {
        let start = spawn[0] + 72;
        let end = goal[0] - 56;
        let knots = [0, 1, 2, 3, 4].map(|i| start + (end - start) * i / 4);
        let mut rng = fx::rng::Rng::new(seed, 0x5741_4c4b);
        let mut shifts = [[0; 2]; 5];
        for shift in &mut shifts[1..4] {
            *shift = [rng.range(-20, 20), rng.range(-64, 64)];
        }
        Self { knots, shifts }
    }

    fn column(&self, x: u32, z: u32) -> [u32; 2] {
        let x = x as i32;
        let Some(segment) = self.knots.windows(2).position(|k| (k[0]..k[1]).contains(&x)) else {
            return [x as u32, z];
        };
        let start = self.knots[segment];
        let span = self.knots[segment + 1] - start;
        let shift = |axis| {
            let a = self.shifts[segment][axis];
            let b = self.shifts[segment + 1][axis];
            a + (b - a) * (x - start) / span
        };
        [(x + shift(0)) as u32, z.saturating_add_signed(shift(1))]
    }
}

struct WarpedSurface {
    arena: SurfaceArena,
    warp: CourseWarp,
}

impl Generator for WarpedSurface {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        let [x, z] = self.warp.column(x, z);
        self.arena.material(x, y, z)
    }

    fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        let [x, z] = self.warp.column(x, z);
        self.arena.soil_height(x, z)
    }

    fn batches_columns(&self) -> bool {
        true
    }

    fn uniform_box(&self, [lx, ly, lz]: [u32; 3], [hx, hy, hz]: [u32; 3]) -> Option<u16> {
        // SurfaceArena reports uniform bedrock and air by height alone.
        self.arena.uniform_box([lx, ly, lz], [hx, hy, hz])
    }

    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        let [x, z] = self.warp.column(x, z);
        self.arena.column(x, z, y0, out);
    }
}

struct ReflectedSurface {
    arena: Box<dyn Generator>,
    depth: u32,
}

impl Generator for ReflectedSurface {
    fn material(&self, x: u32, y: u32, z: u32) -> u16 {
        self.arena.material(x, y, self.depth - 1 - z)
    }

    fn soil_height(&self, x: u32, z: u32) -> Option<u32> {
        self.arena.soil_height(x, self.depth - 1 - z)
    }

    fn batches_columns(&self) -> bool {
        self.arena.batches_columns()
    }

    fn uniform_box(&self, [lx, ly, lz]: [u32; 3], [hx, hy, hz]: [u32; 3]) -> Option<u16> {
        self.arena.uniform_box([lx, ly, self.depth - hz], [hx, hy, self.depth - lz])
    }

    fn column(&self, x: u32, z: u32, y0: u32, out: &mut [u16]) {
        self.arena.column(x, self.depth - 1 - z, y0, out);
    }
}

fn compact_layout(
    size: [u32; 3],
    units: Vec<RangeUnitDef>,
    blocks: Vec<RangeBlock>,
) -> RangeLayout {
    let mut l = RangeLayout::from_ron(include_str!("../../../data/range-motion-yard.ron"))
        .expect("stock motion yard");
    l.battle = true;
    l.gun_point = true;
    l.gun_kind = RangeUnitKind::Tank;
    l.gun = [size[0] as i32 - 64, FLOOR, size[2] as i32 - 64];
    l.size = size;
    l.clear_min = [0, 0];
    l.clear_max = [size[0] as i32, size[2] as i32];
    l.target = [size[0] as i32 / 2, FLOOR, size[2] as i32 / 2];
    l.blocks = blocks;
    l.shields.clear();
    if let Some(c) = l.course.as_mut() {
        c.min = [32, 32];
        c.max = [size[0] as i32 - 32, size[2] as i32 - 32];
        c.ramps.clear();
        c.patrols.clear();
    }
    l.units = units;
    l
}

fn crater_config() -> ExplosionConfig {
    let mut c = ExplosionConfig::from_ron(include_str!("../../../data/explosion.ron"))
        .expect("stock explosion");
    c.energy = 2600;
    c
}

fn detonate_at(r: &mut BlastRange, at: [i32; 3]) {
    assert!(
        r.scenario_charge(at, 1000),
        "scenario_charge rejected at {at:?} (tick={})",
        r.tick
    );
}

fn seat_heap(f: &mut crate::burst::Fragment, world: &World) {
    let n = f.count.min(64);
    let mut shape = 0u64;
    let mut c = 0u32;
    while c < n {
        let bit = c % 4 + 4 * (c / 16) + 16 * (c / 4 % 4);
        shape |= 1u64 << bit;
        c += 1;
    }
    f.shape = shape;
    f.side = 4;
    f.basis = crate::burst::IDENTITY;

    let (x, z) = (
        (f.position.x.raw() >> 32) as i32,
        (f.position.z.raw() >> 32) as i32,
    );
    if x >= 0 && z >= 0 && (x as u32) < world.nx && (z as u32) < world.nz {
        let mut y = (f.position.y.raw() >> 32).clamp(0, i64::from(world.ny) - 1) as i32;
        let mut floor = Fx::ZERO;
        while y >= 0 {
            if world.solid(x as u32, y as u32, z as u32) {
                floor = Fx::from_int(y + 1);
                break;
            }
            y -= 1;
        }
        let scale = Fx::from_ratio(f.mm as i32, voxel::unit::WORLD_MM as i32);
        let centre = crate::burst::shape_centre(f.shape, 4);
        f.position.y = floor.add(centre.y.add(Fx::from_ratio(1, 2)).mul(scale));
    }
}

fn drop_concrete_heap(a: &mut BlastRange, at: [i32; 3], mm: u16, cells: u64) {
    let volume = cells * u64::from(mm).pow(3) / u64::from(voxel::unit::WORLD_MM).pow(3);
    let held = a
        .matter
        .economy
        .ledger
        .create(crate::matter::Kind::Debris, 0, u64::MAX);
    let amount = a.matter.economy.per_voxel(2) * cells;
    let ground = a.matter.economy.ground;
    a.matter.economy.ledger.reveal(ground, amount);
    a.matter.economy.ledger.transfer(ground, held, amount);
    let mut f = crate::burst::Fragment {
        id: 0,
        position: phys::V3::new(
            Fx::from_int(at[0]),
            Fx::from_int(at[1]),
            Fx::from_int(at[2]),
        ),
        velocity: phys::V3::ZERO,
        material: 2,
        paint: None,
        mm,
        basis: [phys::V3::ZERO; 3],
        mass_g: 2400 * volume,
        count: cells as u32,
        shape: 0,
        side: 4,
        chunk: None,
        held,
        resting: true,
    };
    seat_heap(&mut f, &a.world);
    let tuning = a.matter.tuning;
    a.matter
        .debris
        .emit_body_fragment(f, phys::V3::ZERO, 0, &tuning);
}

/// Emits a conserved 3D rubble heap of arbitrary solid material (`2` concrete,
/// `6` rock, `3` steel) onto the terrain or airborne for live mid-walk settling.
pub fn drop_varied_heap(
    r: &mut BlastRange,
    at: [i32; 3],
    material: u16,
    mm: u16,
    cells: u64,
    airborne_lift: i32,
) {
    let volume = (cells * u64::from(mm).pow(3) / u64::from(voxel::unit::WORLD_MM).pow(3)).max(1);
    let density = r
        .matter
        .economy
        .mats
        .get(material)
        .map_or(240, |m| u64::from(m.density));
    let held = r
        .matter
        .economy
        .ledger
        .create(crate::matter::Kind::Debris, 0, u64::MAX);
    let amount = r.matter.economy.per_voxel(material) * cells;
    let ground = r.matter.economy.ground;
    assert_eq!(r.matter.economy.ledger.reveal(ground, amount), amount);
    assert_eq!(
        r.matter.economy.ledger.transfer(ground, held, amount),
        amount
    );
    let mut f = crate::burst::Fragment {
        id: 0,
        position: phys::V3::new(
            Fx::from_int(at[0]),
            Fx::from_int(at[1]),
            Fx::from_int(at[2]),
        ),
        velocity: phys::V3::ZERO,
        material,
        paint: None,
        mm,
        basis: [phys::V3::ZERO; 3],
        mass_g: density * 10 * volume,
        count: cells as u32,
        shape: 0,
        side: 4,
        chunk: None,
        held,
        resting: true,
    };
    seat_heap(&mut f, &r.world);
    if airborne_lift > 0 {
        f.position.y = f.position.y.add(Fx::from_int(airborne_lift));
        f.velocity = phys::V3::new(Fx::from_int(-1), Fx::from_int(-3), Fx::ZERO);
        f.resting = false;
    }
    let tuning = r.matter.tuning;
    r.matter
        .debris
        .emit_body_fragment(f, phys::V3::ZERO, 0, &tuning);
}

/// Emits a conserved liquid slag droplet (`13` steel, `14` concrete, `16` glass)
/// into `r.matter.debris.fragments` + `r.matter.debris.molten.cells`, satisfying
/// `burst_molten::State::validate`.
pub fn spawn_molten_slag_drop(r: &mut BlastRange, at: [i32; 3], liquid_mat: u16, heat: u32) {
    let (solid_mat, density_g_per_vox): (u16, u64) = match liquid_mat {
        13 => (3, 7850),
        14 => (2, 2400),
        _ => (12, 1600),
    };
    let held = r
        .matter
        .economy
        .ledger
        .create(crate::matter::Kind::Debris, 0, u64::MAX);
    let amount = r.matter.economy.per_voxel(solid_mat);
    let ground = r.matter.economy.ground;
    assert_eq!(r.matter.economy.ledger.reveal(ground, amount), amount);
    assert_eq!(
        r.matter.economy.ledger.transfer(ground, held, amount),
        amount
    );
    let f = crate::burst::Fragment {
        id: 0,
        position: phys::V3::new(
            Fx::from_int(at[0]).add(Fx::from_ratio(1, 2)),
            Fx::from_int(at[1]).add(Fx::from_ratio(1, 2)),
            Fx::from_int(at[2]).add(Fx::from_ratio(1, 2)),
        ),
        velocity: phys::V3::ZERO,
        material: liquid_mat,
        paint: Some([1, 0, 0]),
        mm: voxel::unit::WORLD_MM,
        basis: crate::burst::IDENTITY,
        mass_g: density_g_per_vox,
        count: 1,
        shape: 1,
        side: 1,
        chunk: None,
        held,
        resting: false,
    };
    let tuning = r.matter.tuning;
    r.matter
        .debris
        .emit_body_fragment(f, phys::V3::ZERO, 0, &tuning);
    let slot = r.matter.debris.fragments.len() - 1;
    let id = r.matter.debris.fragments[slot].id;
    r.matter.debris.register_molten_fragment(slot, id, heat);
}

fn unit_half_extents(kind: RangeUnitKind) -> [i32; 2] {
    let sample = super::RangeUnit::of_kind(kind, [0, FLOOR, 0]);
    let obs = super::motion::Obstacle::of(&sample.motion, &sample.body);
    obs.half.map(|h| ((h.raw() + ((1i64 << 32) - 1)) >> 32).max(1) as i32)
}

fn border_margin_xz(border_half: [i32; 2]) -> [i32; 2] {
    [
        (super::motion::EDGE + border_half[0].min(72) + 8).max(border_half[0] + 8),
        (super::motion::EDGE + border_half[1].min(88) + 8).max(border_half[1] + 8),
    ]
}

fn spot_clear_for_unit(
    arena: &SurfaceArena,
    wx: i32,
    wz: i32,
    border_half: [i32; 2],
    sep_half: [i32; 2],
    placed: &[([i32; 2], [i32; 2])],
    pass: u8,
) -> bool {
    let [nx, nz] = arena.surface.arena_xz().map(|v| v as i32);
    let [mx, mz] = border_margin_xz(border_half);
    let min_ord_x = mx;
    let max_ord_x = nx - mx;
    let min_ord_z = mz;
    let max_ord_z = nz - mz;
    if !(min_ord_x..=max_ord_x).contains(&wx) || !(min_ord_z..=max_ord_z).contains(&wz) {
        return false;
    }
    let margin = match pass {
        0 | 1 => 6,
        2 => 2,
        _ => 0,
    };
    for &(other_p, other_h) in placed {
        let sep_x = sep_half[0] + other_h[0] + margin;
        let sep_z = sep_half[1] + other_h[1] + margin;
        if (wx - other_p[0]).abs() < sep_x && (wz - other_p[1]).abs() < sep_z {
            return false;
        }
    }
    if pass < 2 {
        let check_hx = sep_half[0].min(40);
        let check_hz = sep_half[1].min(40);
        let mut sx = wx - check_hx;
        while sx <= wx + check_hx {
            let mut sz = wz - check_hz;
            while sz <= wz + check_hz {
                if arena.ground_height(sx, sz) > FLOOR + 16 {
                    return false;
                }
                sz += 8;
            }
            sx += 8;
        }
    } else if pass == 2 && arena.ground_height(wx, wz) > FLOOR + 16 {
        return false;
    }
    if pass == 0 {
        let mut min_h = i32::MAX;
        let mut max_h = i32::MIN;
        for dz in [-16, 0, 16] {
            for dx in [-16, 0, 16] {
                let gh = arena.ground_height(wx + dx, wz + dz);
                min_h = min_h.min(gh);
                max_h = max_h.max(gh);
            }
        }
        if max_h - min_h > 5 {
            return false;
        }
    }
    true
}

fn pick_safe_spot_pair(
    arena: &SurfaceArena,
    anchor: [i32; 2],
    preferred_offset: [i32; 2],
    border_half: [i32; 2],
    sep_half: [i32; 2],
    placed: &mut Vec<([i32; 2], [i32; 2])>,
) -> [i32; 2] {
    let [nx, nz] = arena.surface.arena_xz().map(|v| v as i32);
    let [mx, mz] = border_margin_xz(border_half);
    let min_ord = mx;
    let max_ord_x = nx - mx;
    let min_ord_z = mz;
    let max_ord_z = nz - mz;
    let first = [
        (anchor[0] + preferred_offset[0]).clamp(min_ord, max_ord_x),
        (anchor[1] + preferred_offset[1]).clamp(min_ord_z, max_ord_z),
    ];
    for pass in [0u8, 1, 2, 3] {
        if spot_clear_for_unit(arena, first[0], first[1], border_half, sep_half, placed, pass) {
            placed.push((first, sep_half));
            return first;
        }
        let mut ring = 1i32;
        while ring <= 42 {
            let mut iz = -ring;
            while iz <= ring {
                let mut ix = -ring;
                while ix <= ring {
                    if ix.abs() == ring || iz.abs() == ring {
                        let cx = first[0] + ix * 16;
                        let cz = first[1] + iz * 16;
                        if (min_ord..=max_ord_x).contains(&cx)
                            && (min_ord_z..=max_ord_z).contains(&cz)
                            && spot_clear_for_unit(
                                arena,
                                cx,
                                cz,
                                border_half,
                                sep_half,
                                placed,
                                pass,
                            )
                        {
                            placed.push(([cx, cz], sep_half));
                            return [cx, cz];
                        }
                    }
                    ix += 1;
                }
                iz += 1;
            }
            ring += 1;
        }
    }
    placed.push((first, sep_half));
    first
}

fn pick_safe_spot(
    arena: &SurfaceArena,
    anchor: [i32; 2],
    preferred_offset: [i32; 2],
    half: [i32; 2],
    placed: &mut Vec<([i32; 2], [i32; 2])>,
) -> [i32; 2] {
    pick_safe_spot_pair(arena, anchor, preferred_offset, half, half, placed)
}

/// Resolves a walkable order destination near `anchor + preferred_offset` on `surface`.
pub fn pick_arena_spot(
    surface: EngineSurface,
    anchor: [i32; 2],
    preferred_offset: [i32; 2],
    kind: RangeUnitKind,
) -> [i32; 2] {
    let (start, goal) = surface.endpoints();
    let probe_arena = SurfaceArena {
        surface,
        avoid: vec![start, goal],
    };
    let half = unit_half_extents(kind);
    let mut placed = Vec::new();
    pick_safe_spot(&probe_arena, anchor, preferred_offset, half, &mut placed)
}

fn build_surface_arena(
    surface: EngineSurface,
    unit_spawns: &[(RangeUnitKind, [i32; 2])],
    avoid: Vec<[i32; 2]>,
) -> BlastRange {
    let roster: Vec<(RangeUnitKind, [i32; 2], bool)> = unit_spawns
        .iter()
        .map(|&(k, sp)| (k, sp, true))
        .collect();
    build_surface_arena_roster(surface, &roster, Vec::new(), avoid, false)
}

fn build_surface_arena_roster(
    surface: EngineSurface,
    unit_spawns: &[(RangeUnitKind, [i32; 2], bool)],
    extra_blocks: Vec<RangeBlock>,
    avoid: Vec<[i32; 2]>,
    start_combat: bool,
) -> BlastRange {
    let mut r = build_surface_base(surface, unit_spawns, extra_blocks, avoid, start_combat, false, None);

    finish_surface_setup(&mut r, surface);
    r
}

fn build_surface_base(
    surface: EngineSurface,
    unit_spawns: &[(RangeUnitKind, [i32; 2], bool)],
    extra_blocks: Vec<RangeBlock>,
    avoid: Vec<[i32; 2]>,
    start_combat: bool,
    reflected: bool,
    warp: Option<CourseWarp>,
) -> BlastRange {
    let [nx, nz] = surface.arena_xz();
    let arena = SurfaceArena { surface, avoid };
    let mut config = crater_config();
    let mut units = Vec::with_capacity(unit_spawns.len());
    for &(kind, sp, allied) in unit_spawns {
        let spawn_y = arena.ground_height(sp[0], sp[1]);
        units.push(RangeUnitDef {
            kind,
            at: [sp[0], spawn_y, if reflected { nz as i32 - 1 - sp[1] } else { sp[1] }],
            allied,
            weapon: None,
        });
    }
    let mut blocks = extra_blocks;
    match surface {
        EngineSurface::SandDunesFlow => {
            blocks.push(RangeBlock {
                min: [240 + PAD, FLOOR, 236 + PAD],
                max: [302 + PAD, FLOOR + 12, 266 + PAD],
                material: 10,
            });
        }
        EngineSurface::WaterFordShore => {
            blocks.push(RangeBlock {
                min: [268 + PAD, 12, 104 + PAD],
                max: [380 + PAD, 16, 348 + PAD],
                material: 11,
            });
            blocks.push(RangeBlock {
                min: [288 + PAD, 16, 108 + PAD],
                max: [324 + PAD, 18, 136 + PAD],
                material: 11,
            });
        }
        _ => {}
    }

    let ny = if unit_spawns
        .iter()
        .any(|&(kind, _, _)| kind == RangeUnitKind::Walker04)
    {
        448
    } else {
        192
    };
    if reflected {
        for block in &mut blocks {
            [block.min[2], block.max[2]] = [nz as i32 - block.max[2], nz as i32 - block.min[2]];
        }
    }
    let layout = compact_layout([nx, ny, nz], units, blocks);
    config.unit_ablation_resistance = layout.unit_resistance;
    let generator: Box<dyn Generator> = match warp {
        Some(warp) => Box::new(WarpedSurface { arena, warp }),
        None => Box::new(arena),
    };
    let generator = if reflected {
        Box::new(ReflectedSurface { arena: generator, depth: nz })
    } else {
        generator
    };
    let world = World::new(
        layout.size[0],
        layout.size[1],
        layout.size[2],
        config.edits_per_tick,
        generator,
    );
    let mut r = BlastRange::build_in_world(config, Some(layout), true, true, world);
    assert!(r.set_navigation_workers(1));
    assert!(r.set_physics_workers(1));
    if start_combat {
        r.execute_battle_lifecycle(super::battle::commands::BattleLifecycle::StartBattle)
            .expect("start battle");
    } else {
        r.start_free_control().expect("free control");
    }
    r
}

fn finish_surface_setup(r: &mut BlastRange, surface: EngineSurface) {
    match surface {
        EngineSurface::SoilGrass | EngineSurface::MetronomeFlat => {
            let (wx, wz) = ((200 + PAD) as u32, (200 + PAD) as u32);
            assert_eq!(r.world.material(wx, (FLOOR - 1) as u32, wz), 7);
            assert_eq!(r.world.material(wx, (FLOOR - 2) as u32, wz), 1);
        }
        EngineSurface::DenseForest | EngineSurface::ForestedHills => {
            let (tx, tz) = if surface == EngineSurface::DenseForest {
                ((252 + PAD) as u32, (142 + PAD) as u32)
            } else {
                ((252 + PAD) as u32, (132 + PAD) as u32)
            };
            let ground = r.world.soil_height(tx, tz).unwrap_or(FLOOR as u32);
            if r.world.material(tx, ground + 2, tz) == 5 {
                assert_eq!(
                    r.world.material(tx, ground + 12, tz),
                    4,
                    "missing foliage crown"
                );
            }
        }
        EngineSurface::TerracedHills => {
            let (rx, rz) = ((248 + PAD) as u32, (196 + PAD) as u32);
            let h = r.world.soil_height(rx, rz).expect("hill height");
            assert!(h >= (FLOOR + 10) as u32);
            assert_eq!(r.world.material(rx, h - 1, rz), 6, "missing rock terrace");
        }
        EngineSurface::ConcreteSteelStairs => {
            let (dx, dz) = ((320 + PAD) as u32, (224 + PAD) as u32);
            assert_eq!(
                r.world.material(dx, (FLOOR + 14) as u32, dz),
                3,
                "missing steel deck"
            );
            assert_eq!(
                r.world.material((260 + PAD) as u32, (FLOOR + 2) as u32, dz),
                2,
                "missing concrete stair riser"
            );
        }
        EngineSurface::RockyBoulders => {
            assert_eq!(
                r.world
                    .material((224 + PAD) as u32, (FLOOR + 16) as u32, (224 + PAD) as u32),
                6,
                "missing +18 rock pillar"
            );
        }
        EngineSurface::DebrisRubbleHeaps => {
            for x in (164..=452).step_by(24) {
                for z in [224, 244, 264, 280] {
                    let tag = ((x - 164) / 24 + z / 20) as usize;
                    if tag % 3 == 0 {
                        drop_concrete_heap(r, [x + PAD, FLOOR, z + PAD], 150, 24);
                    } else {
                        let mat = if tag % 3 == 1 { 6 } else { 3 };
                        let mm = if tag % 2 == 0 { 200 } else { 120 };
                        drop_varied_heap(r, [x + PAD, FLOOR, z + PAD], mat, mm, 20, 0);
                    }
                }
            }
        }
        EngineSurface::SandDunesFlow => {
            assert_eq!(
                r.world
                    .material((280 + PAD) as u32, (FLOOR + 6) as u32, (252 + PAD) as u32),
                10,
                "missing loose dry sand bank"
            );
        }
        EngineSurface::WaterFordShore => {
            assert!(
                r.water.stats().cells > 1000,
                "river ford was not seeded with cellular Water"
            );
        }
        EngineSurface::MoltenScorched => {
            for x in (244..=388).step_by(12) {
                for dx in 0..4 {
                    for z in [202, 203, 204, 292, 293, 294] {
                        for y in (FLOOR + 4)..(FLOOR + 6) {
                            let p = [(x + dx + PAD) as u32, y as u32, (z + PAD) as u32];
                            if [13, 14, 16].contains(&r.world.material(p[0], p[1], p[2])) {
                                r.heat.add(&r.world, p, 3600);
                                r.heat.mark_molten(p);
                            }
                        }
                    }
                }
            }
            for i in 0..24 {
                let x = 240 + (i % 12) * 12;
                let z = if i < 12 { 205 } else { 291 };
                let liq = [13u16, 14, 16][i as usize % 3];
                spawn_molten_slag_drop(r, [x + PAD, FLOOR + 5, z + PAD], liq, 3200);
            }
            assert!(r.heat.has_molten(), "missing world molten slag cells");
            assert!(
                !r.matter.debris.molten.cells.is_empty(),
                "missing debris.molten slag cells"
            );
        }
        EngineSurface::CratersDynamic => {}
        EngineSurface::SCanyonCauseway => {
            assert_eq!(
                r.world
                    .material((196 + PAD) as u32, (FLOOR + 16) as u32, (200 + PAD) as u32),
                6,
                "missing +18 canyon wall"
            );
            assert_eq!(
                r.world
                    .material((472 + PAD) as u32, (FLOOR + 7) as u32, (160 + PAD) as u32),
                6,
                "missing +8 causeway deck"
            );
            assert_eq!(
                r.world
                    .material((472 + PAD) as u32, (FLOOR + 2) as u32, (124 + PAD) as u32),
                0,
                "causeway flank must drop 8 voxels to FLOOR"
            );
        }
        EngineSurface::SplitStairRidge => {
            assert_eq!(
                r.world
                    .material((316 + PAD) as u32, (FLOOR + 8) as u32, (232 + PAD) as u32),
                2,
                "missing +9 left concrete stair riser"
            );
            assert_eq!(
                r.world
                    .material((316 + PAD) as u32, FLOOR as u32, (256 + PAD) as u32),
                3,
                "missing +1 center steel ridge"
            );
            assert_eq!(
                r.world
                    .material((316 + PAD) as u32, (FLOOR - 4) as u32, (276 + PAD) as u32),
                0,
                "right trench must drop to FLOOR - 6"
            );
        }
        EngineSurface::CrossSideSlope => {
            assert_eq!(
                r.world
                    .material((240 + PAD) as u32, (FLOOR + 10) as u32, (226 + PAD) as u32),
                6,
                "missing uphill cross-slope face"
            );
            assert_eq!(
                r.world
                    .material((424 + PAD) as u32, (FLOOR + 20) as u32, (256 + PAD) as u32),
                3,
                "missing ramp crest"
            );
        }
    }

    for _ in 0..8 {
        r.step();
    }

    if surface == EngineSurface::CratersDynamic {
        for p in [
            [230 + PAD, FLOOR, 246 + PAD],
            [310 + PAD, FLOOR, 268 + PAD],
            [390 + PAD, FLOOR, 248 + PAD],
        ] {
            detonate_at(r, p);
            while !r.shot_ready() {
                r.step();
            }
        }
        for _ in 0..12 {
            r.step();
        }
        assert!(r.removed > 0, "pre-blasted craters did not excavate terrain");
    }
    if surface == EngineSurface::DebrisRubbleHeaps {
        assert!(
            !r.rubble.is_empty(),
            "settled fragment heaps must populate r.rubble"
        );
    }

}

/// Builds and settles the 12-surface arena without issuing `Order::Move` yet,
/// allowing callers to install runtime `.ron` overrides or time `battle_order`.
pub fn setup_surface_case_unissued(
    surface: EngineSurface,
    kind: RangeUnitKind,
) -> (BlastRange, [i32; 2]) {
    let (spawn, goal) = surface.endpoints();
    let r = build_surface_arena(surface, &[(kind, spawn)], vec![spawn, goal]);
    (r, goal)
}

/// Reflects the arena's voxel columns, layout blocks, spawn and goal across Z.
/// Surfaces that add physical fragments, heat or charges after construction
/// require mirrored dynamic state and are kept out of this paired fixture.
pub fn setup_reflected_surface_case_unissued(
    surface: EngineSurface,
    kind: RangeUnitKind,
) -> Option<(BlastRange, [i32; 2])> {
    if matches!(surface, EngineSurface::DebrisRubbleHeaps | EngineSurface::CratersDynamic
        | EngineSurface::SandDunesFlow | EngineSurface::MoltenScorched)
    {
        return None;
    }
    let (spawn, mut goal) = surface.endpoints();
    let mut r = build_surface_base(surface, &[(kind, spawn, true)], Vec::new(), vec![spawn, goal], false, true, None);
    for _ in 0..8 {
        r.step();
    }
    goal[1] = r.world.nz as i32 - 1 - goal[1];
    Some((r, goal))
}

/// Builds an independently seeded version of the obstacle layout, optionally
/// reflected after warping. Distinct seeds can be reserved for evaluation.
pub fn setup_seeded_surface_case_unissued(
    surface: EngineSurface,
    kind: RangeUnitKind,
    seed: u64,
    reflected: bool,
) -> Option<(BlastRange, [i32; 2])> {
    if !EngineSurface::SEEDED_SURFACES.contains(&surface) {
        return None;
    }
    let (spawn, mut goal) = surface.endpoints();
    let warp = CourseWarp::new(seed, spawn, goal);
    let mut range = build_surface_base(surface, &[(kind, spawn, true)], Vec::new(), vec![spawn, goal],
        false, reflected, Some(warp));
    for _ in 0..8 {
        range.step();
    }
    if reflected {
        goal[1] = range.world.nz as i32 - 1 - goal[1];
    }
    Some((range, goal))
}

/// Removes a thigh's attachment in a walking fixture before the first order.
/// The normal damage and matter paths make the loss portable in a snapshot.
pub fn remove_fixture_leg(r: &mut BlastRange, unit: usize, leg: usize) -> bool {
    let Some(actor) = r.units.get_mut(unit) else { return false };
    let Some(rig) = actor.body.legs.get(leg) else { return false };
    let mounts = actor.segment_mounts(usize::from(rig.thigh)).to_vec();
    let mut removed = 0;
    for cell in mounts {
        let [x, y, z] = cell.map(usize::from);
        if actor.body.remove(x, y, z) {
            actor.removed.push(cell);
            removed += 1;
        }
    }
    r.matter.annihilate_body(unit, removed);
    actor.refresh_damage(unit);
    actor.motion.legs_lost[leg] && actor.status.alive
}

/// Starts a walking fixture with a leg already absent. Use the same damage
/// state as a detachment, but account for the absent cells before the first tick
/// so the gait test does not also introduce a chunk obstacle.
pub fn remove_fixture_leg_without_debris(r: &mut BlastRange, unit: usize, leg: usize) -> bool {
    let Some(actor) = r.units.get(unit) else { return false };
    let pending = actor.seg_shed.len();
    if !remove_fixture_leg(r, unit, leg) {
        return false;
    }

    let actor = &mut r.units[unit];
    let root_before = actor.removed.len();
    let segment_before = actor.seg_removed.len();
    for seg in actor.seg_shed.drain(pending..) {
        let index = usize::from(seg);
        actor.seg_sections[index] = None;
        let body = &mut actor.body.segments[index].body;
        for z in 0..usize::from(body.vol.nz) {
            for y in 0..usize::from(body.vol.ny) {
                for x in 0..usize::from(body.vol.nx) {
                    if body.remove(x, y, z) {
                        let key = (seg, [x as u8, y as u8, z as u8]);
                        actor.seg_removed.push(key);
                        actor.seg_dents.remove(&key);
                    }
                }
            }
        }
    }
    let removed = actor.seg_removed.len() - segment_before;
    if removed > 0 {
        actor.geom_rev = actor.geom_rev.wrapping_add(1);
        actor.revision += removed as u64;
        r.matter.annihilate_removed(unit, actor, root_before, segment_before);
        actor.refresh_damage(unit);
    }
    true
}

/// Builds and settles a 4-walker platoon (`crossing == false`) or 2v2 head-on
/// corridor crossing (`crossing == true`) on `surface` without issuing `Order::Move`
/// yet, returning `(range, per_unit_goals)`.
pub fn setup_multi_surface_case_unissued(
    surface: EngineSurface,
    kinds: &[RangeUnitKind; 4],
    crossing: bool,
) -> (BlastRange, [[i32; 2]; 4]) {
    let (raw_start, raw_goal) = surface.endpoints();
    let (start, goal) = if surface == EngineSurface::SCanyonCauseway {
        ([72 + PAD, 288 + PAD], [608 + PAD, 196 + PAD])
    } else {
        (raw_start, raw_goal)
    };
    let probe_arena = SurfaceArena {
        surface,
        avoid: vec![raw_start, raw_goal, start, goal],
    };
    let walker04_count = kinds
        .iter()
        .filter(|&&k| k == RangeUnitKind::Walker04)
        .count();
    let border_halves = kinds.map(unit_half_extents);
    let sep_halves = kinds.map(|k| {
        let h = unit_half_extents(k);
        if k == RangeUnitKind::Walker04 && walker04_count <= 1 {
            [h[0].min(72), h[1].min(88)]
        } else {
            h
        }
    });
    let max_hx = sep_halves.iter().map(|h| h[0]).max().unwrap_or(20);
    let max_hz = sep_halves.iter().map(|h| h[1]).max().unwrap_or(20);
    let sx = (max_hx.min(88) + 6).max(22);
    let sz = (max_hz.min(80) + 6).max(22);

    let mut placed_spawns: Vec<([i32; 2], [i32; 2])> = Vec::with_capacity(4);
    let mut placed_goals: Vec<([i32; 2], [i32; 2])> = Vec::with_capacity(4);
    let mut spawns = [[0i32; 2]; 4];
    let mut goals = [[0i32; 2]; 4];

    if surface == EngineSurface::SCanyonCauseway {
        let west_spots = [[84 + PAD, 144 + PAD], [84 + PAD, 400 + PAD]];
        let east_spots = [[556 + PAD, 168 + PAD], [556 + PAD, 416 + PAD]];
        if crossing {
            for i in 0..2 {
                spawns[i] = pick_safe_spot_pair(
                    &probe_arena,
                    west_spots[i],
                    [0, 0],
                    border_halves[i],
                    sep_halves[i],
                    &mut placed_spawns,
                );
                goals[i] = pick_safe_spot_pair(
                    &probe_arena,
                    east_spots[i],
                    [0, 0],
                    border_halves[i],
                    sep_halves[i],
                    &mut placed_goals,
                );
            }
            for j in 0..2 {
                let idx = 2 + j;
                spawns[idx] = pick_safe_spot_pair(
                    &probe_arena,
                    east_spots[1 - j],
                    [0, 0],
                    border_halves[idx],
                    sep_halves[idx],
                    &mut placed_spawns,
                );
                goals[idx] = pick_safe_spot_pair(
                    &probe_arena,
                    west_spots[1 - j],
                    [0, 0],
                    border_halves[idx],
                    sep_halves[idx],
                    &mut placed_goals,
                );
            }
        } else {
            let w_four = [
                [84 + PAD, 104 + PAD],
                [84 + PAD, 204 + PAD],
                [124 + PAD, 316 + PAD],
                [124 + PAD, 416 + PAD],
            ];
            let e_four = [
                [556 + PAD, 100 + PAD],
                [556 + PAD, 224 + PAD],
                [556 + PAD, 336 + PAD],
                [556 + PAD, 436 + PAD],
            ];
            for i in 0..4 {
                spawns[i] = pick_safe_spot_pair(
                    &probe_arena,
                    w_four[i],
                    [0, 0],
                    border_halves[i],
                    sep_halves[i],
                    &mut placed_spawns,
                );
                goals[i] = pick_safe_spot_pair(
                    &probe_arena,
                    e_four[i],
                    [0, 0],
                    border_halves[i],
                    sep_halves[i],
                    &mut placed_goals,
                );
            }
        }
    } else if crossing {
        let a_offs = [[-sx, -sz], [sx, sz]];
        let b_offs = [[-sx, sz], [sx, -sz]];
        for i in 0..2 {
            spawns[i] = pick_safe_spot_pair(
                &probe_arena,
                start,
                a_offs[i],
                border_halves[i],
                sep_halves[i],
                &mut placed_spawns,
            );
            goals[i] = pick_safe_spot_pair(
                &probe_arena,
                goal,
                a_offs[i],
                border_halves[i],
                sep_halves[i],
                &mut placed_goals,
            );
        }
        for j in 0..2 {
            let idx = 2 + j;
            spawns[idx] = pick_safe_spot_pair(
                &probe_arena,
                goal,
                b_offs[j],
                border_halves[idx],
                sep_halves[idx],
                &mut placed_spawns,
            );
            goals[idx] = pick_safe_spot_pair(
                &probe_arena,
                start,
                b_offs[j],
                border_halves[idx],
                sep_halves[idx],
                &mut placed_goals,
            );
        }
    } else {
        let offs = [[-sx, -sz], [sx, -sz], [-sx, sz], [sx, sz]];
        for i in 0..4 {
            spawns[i] = pick_safe_spot_pair(
                &probe_arena,
                start,
                offs[i],
                border_halves[i],
                sep_halves[i],
                &mut placed_spawns,
            );
            goals[i] = pick_safe_spot_pair(
                &probe_arena,
                goal,
                offs[i],
                border_halves[i],
                sep_halves[i],
                &mut placed_goals,
            );
        }
    }

    let mut avoid = Vec::with_capacity(10);
    avoid.push(start);
    avoid.push(goal);
    for s in spawns {
        if !avoid.contains(&s) {
            avoid.push(s);
        }
    }
    for g in goals {
        if !avoid.contains(&g) {
            avoid.push(g);
        }
    }
    let unit_spawns: Vec<(RangeUnitKind, [i32; 2])> = (0..4).map(|i| (kinds[i], spawns[i])).collect();
    let r = build_surface_arena(surface, &unit_spawns, avoid);
    (r, goals)
}

/// Builds and settles the surface arena with a screened `90°` lateral enemy `Base`
/// dummy so unit `0` tracks sideways (`turret` / arm slew) while executing crab-walk moves.
pub fn setup_strafe_surface_case_unissued(
    surface: EngineSurface,
    kind: RangeUnitKind,
) -> (BlastRange, [i32; 2]) {
    let (spawn, goal) = surface.endpoints();
    let mx = (spawn[0] + goal[0]) / 2;
    let hi_z = spawn[1].max(goal[1]);
    let lo_z = spawn[1].min(goal[1]);
    let [_, nz] = surface.arena_xz().map(|v| v as i32);
    let (dummy_z, screen_z) = if hi_z + 236 <= nz - 144 {
        (hi_z + 216, hi_z + 172)
    } else {
        ((lo_z - 216).max(144), (lo_z - 172).max(128))
    };
    let probe_arena = SurfaceArena {
        surface,
        avoid: vec![spawn, goal],
    };
    let base_half = unit_half_extents(RangeUnitKind::Base);
    let mut placed = vec![
        (spawn, unit_half_extents(kind)),
        (goal, unit_half_extents(kind)),
    ];
    let dummy_pos = pick_safe_spot(&probe_arena, [mx, dummy_z], [0, 0], base_half, &mut placed);
    let sz_lo = screen_z.min(dummy_pos[1] - 28).max(64);
    let screen = RangeBlock {
        min: [dummy_pos[0] - 96, FLOOR - 6, sz_lo],
        max: [dummy_pos[0] + 96, FLOOR + 46, sz_lo + 6],
        material: 6,
    };
    let r = build_surface_arena_roster(
        surface,
        &[(kind, spawn, true), (RangeUnitKind::Base, dummy_pos, false)],
        vec![screen],
        vec![spawn, goal, dummy_pos],
        true,
    );
    (r, goal)
}

/// Builds and settles a 4-way perpendicular traffic junction centered on `(start + goal) / 2`
/// for `bridge-2v2` on wider arenas.
pub fn setup_junction_surface_case_unissued(
    surface: EngineSurface,
    kinds: &[RangeUnitKind; 4],
) -> (BlastRange, [[i32; 2]; 4]) {
    let (start, goal) = surface.endpoints();
    let mid = [(start[0] + goal[0]) / 2, (start[1] + goal[1]) / 2];
    let dx = goal[0] - start[0];
    let dz = goal[1] - start[1];
    let len = ((dx * dx + dz * dz) as u32).isqrt().max(1) as i32;
    let px = (-dz * 168) / len;
    let pz = (dx * 168) / len;
    let raw_spawns = [
        start,
        goal,
        [mid[0] - px, mid[1] - pz],
        [mid[0] + px, mid[1] + pz],
    ];
    let raw_goals = [
        goal,
        start,
        [mid[0] + px, mid[1] + pz],
        [mid[0] - px, mid[1] - pz],
    ];
    let probe_arena = SurfaceArena {
        surface,
        avoid: vec![start, goal, mid],
    };
    let walker04_count = kinds
        .iter()
        .filter(|&&k| k == RangeUnitKind::Walker04)
        .count();
    let border_halves = kinds.map(unit_half_extents);
    let sep_halves = kinds.map(|k| {
        let h = unit_half_extents(k);
        if k == RangeUnitKind::Walker04 && walker04_count <= 1 {
            [h[0].min(72), h[1].min(88)]
        } else {
            h
        }
    });
    let mut placed_spawns: Vec<([i32; 2], [i32; 2])> = Vec::with_capacity(4);
    let mut placed_goals: Vec<([i32; 2], [i32; 2])> = Vec::with_capacity(4);
    let mut spawns = [[0i32; 2]; 4];
    let mut goals = [[0i32; 2]; 4];
    for i in 0..4 {
        spawns[i] = pick_safe_spot_pair(
            &probe_arena,
            raw_spawns[i],
            [0, 0],
            border_halves[i],
            sep_halves[i],
            &mut placed_spawns,
        );
        goals[i] = pick_safe_spot_pair(
            &probe_arena,
            raw_goals[i],
            [0, 0],
            border_halves[i],
            sep_halves[i],
            &mut placed_goals,
        );
    }
    let mut avoid = vec![start, goal, mid];
    for s in spawns {
        if !avoid.contains(&s) {
            avoid.push(s);
        }
    }
    for g in goals {
        if !avoid.contains(&g) {
            avoid.push(g);
        }
    }
    let unit_spawns: Vec<(RangeUnitKind, [i32; 2])> = (0..4).map(|i| (kinds[i], spawns[i])).collect();
    let r = build_surface_arena(surface, &unit_spawns, avoid);
    (r, goals)
}

/// Builds, settles, and issues `Order::Move` toward `goal` on `(surface, kind)`.
pub fn setup_surface_case(surface: EngineSurface, kind: RangeUnitKind) -> (BlastRange, [i32; 2]) {
    let (mut r, goal) = setup_surface_case_unissued(surface, kind);
    assert!(
        r.battle_order(0, Order::Move, Some(goal)),
        "battle_order Move rejected for {kind:?} on {surface:?}"
    );
    (r, goal)
}

/// Triggers the deterministic mid-corridor dynamic terrain event when `pos.x >= 250 + PAD`.
/// Returns `true` once the trigger threshold has been crossed so callers latch it once.
pub fn fire_surface_mid_event(r: &mut BlastRange, surface: EngineSurface, _tick: u32) -> bool {
    if r.units
        .first()
        .is_none_or(|u| u.motion.pos[0] < Fx::from_int(250 + PAD))
    {
        return false;
    }
    match surface {
        EngineSurface::CratersDynamic => {
            detonate_at(r, [355 + PAD, FLOOR, 256 + PAD]);
        }
        EngineSurface::DebrisRubbleHeaps => {
            drop_varied_heap(r, [336 + PAD, FLOOR, 246 + PAD], 2, 200, 28, 12);
            drop_varied_heap(r, [368 + PAD, FLOOR, 254 + PAD], 6, 200, 28, 14);
        }
        EngineSurface::SandDunesFlow => {
            let mut wake_edits = Vec::new();
            for x in (302..=356).step_by(4) {
                for z in [244, 252, 260] {
                    wake_edits.push(voxel::Edit::put(
                        (x + PAD) as u32,
                        (FLOOR + 6) as u32,
                        (z + PAD) as u32,
                        10,
                    ));
                }
            }
            r.granular.observe(&wake_edits, r.size);
        }
        EngineSurface::MoltenScorched => {
            for i in 0..12 {
                let x = 324 + (i % 6) * 12;
                let z = if i < 6 { 205 } else { 291 };
                let liq = [13u16, 14, 16][i as usize % 3];
                spawn_molten_slag_drop(r, [x + PAD, FLOOR + 6, z + PAD], liq, 3400);
            }
        }
        _ => {}
    }
    true
}

/// Shared pure-integer arrival predicate (`Review #19`) used identically by
/// `walking_lab` and `train_walking_v5` so training rewards and acceptance
/// gates agree on every goal offset (`24` vs `25` vs `26`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArrivalVerdict {
    pub within_goal_radius: bool,
    pub order_completed: bool,
}

impl ArrivalVerdict {
    #[inline]
    pub const fn arrived(self) -> bool {
        self.within_goal_radius || self.order_completed
    }
}

#[inline]
pub fn evaluate_unit_arrival(
    m: &crate::blast::motion::Motion,
    goal: [i32; 2],
) -> ArrivalVerdict {
    let dx = m.pos[0].sub(Fx::from_int(goal[0]));
    let dz = m.pos[2].sub(Fx::from_int(goal[1]));
    let r24 = Fx::from_int(24);
    let within_goal_radius = dx.mul(dx).add(dz.mul(dz)) <= r24.mul(r24);
    let ring = Fx::from_int(m.completed_order_ring());
    let order_completed = m.destination.is_none()
        && !m.searching()
        && dx.abs().max(dz.abs()) <= ring;
    ArrivalVerdict {
        within_goal_radius,
        order_completed,
    }
}

/// Exposes whether the last tick drained terrain edits into `world_changed`.
pub fn world_changed(r: &BlastRange) -> bool {
    !r.world_changed.is_empty()
}

/// Materializes procedural `SurfaceArena` chunks across `0..nx, 0..nz` so standalone
/// `BlastRange::restore` (used by `--replay-check` and `blast.exe --load`) preserves
/// 100% of custom surface geometry, blasts, and `RangeTerrain` border tree overrides.
pub fn materialize_arena_for_snapshot(r: &mut BlastRange, _surface: EngineSurface) {
    let cs = voxel::store::CS as u32;
    let interior_max_cy: u32 = 2;
    let (x_lo, x_hi, z_lo, z_hi) = (0u32, r.world.nx, 0u32, r.world.nz);
    let mut z = (z_lo / cs) * cs;
    while z < z_hi.min(r.world.nz) {
        let border_z = z == 0 || z + cs >= r.world.nz;
        let mut x = (x_lo / cs) * cs;
        while x < x_hi.min(r.world.nx) {
            let border_x = x == 0 || x + cs >= r.world.nx;
            // `RangeTerrain` places procedural trees up to y < 64 outside `course` (`[32..nx-32]`).
            let max_cy = if border_x || border_z {
                2
            } else {
                interior_max_cy
            };
            let mut cy = 0u32;
            while cy < max_cy {
                let y = cy * cs;
                if let Some(ci) = r.world.chunk_of(x, y, z) {
                    if r.world.chunk_fresh(ci) {
                        let chunk = r.world.build_chunk(ci);
                        r.world.install_chunk(ci, chunk);
                    }
                }
                cy += 1;
            }
            x += cs;
        }
        z += cs;
    }
}
