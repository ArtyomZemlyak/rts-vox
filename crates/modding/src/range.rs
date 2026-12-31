//! Bounded, integer-only fixtures for the live weapons proving ground.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Authored collision volumes, including cuts, vegetation and initial water.
/// Preview geometry is allocated only for the selection being edited.
pub const MAX_RANGE_BLOCKS: usize = 2048;
const MAX_PACKED_HEIGHT_SAMPLES: u64 = 2_000_000;

#[path = "range_relief.rs"]
mod relief;
pub use relief::ReliefPatch;

#[path = "range_rockbed.rs"]
mod rockbed;
pub use rockbed::Rockbed;

#[path = "range_ore_lenses.rs"]
mod ore;
pub use ore::{OreLenses, OreStrike};

#[path = "range_forest.rs"]
mod forest;
pub use forest::TreeSite;

#[path = "range_strata.rs"]
pub mod strata;
pub use strata::RangeStrata;

/// Machines a range layout places, both sides together (ADR-487).
/// Raised from 128 to 1024 to accommodate modular train consists, flat decks,
/// and deck-mounted buildings alongside full combined-arms armies.
pub const MAX_RANGE_UNITS: usize = 1024;
pub const MAX_RANGE_ZONES: usize = 16;

/// Size of an authored clearing used for remote battle deployment.
#[derive(Clone, Debug, Deserialize)]
pub struct RangeEditor {
    pub clearing_side: i32,
    pub clearing_height: i32,
    #[serde(default)]
    pub subsoil_units: i32,
}
impl RangeEditor {
    pub fn from_ron(s: &str) -> Result<Self, String> {
        let c: Self = ron::from_str(s).map_err(|e| e.to_string())?;
        if !(64..=256).contains(&c.clearing_side)
            || !(32..=160).contains(&c.clearing_height)
            || !(0..=256).contains(&c.subsoil_units)
            || c.subsoil_units % 16 != 0
        {
            return Err("invalid range editor clearing".into());
        }
        Ok(c)
    }
}

/// A prepared sector of the same world, with an authored firing position.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeZone {
    pub name: String,
    pub min: [i32; 2],
    pub max: [i32; 2],
    pub spawn: [i32; 3],
    pub target: [i32; 3],
    /// Optional absolute prepared-surface height for this sector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<i32>,
    /// Optional one-click experiment prepared for this sector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<RangeScenario>,
}
impl RangeZone {
    pub fn contains(&self, p: [i32; 2], margin: i32) -> bool {
        (0..2).all(|a| p[a] >= self.min[a] + margin && p[a] < self.max[a] - margin)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum RangeScenarioWeapon {
    Shell,
    Energy,
    Annihilation,
    Kinetic,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeScenario {
    pub title: String,
    pub description: String,
    pub weapon: RangeScenarioWeapon,
    pub power_milli: u32,
    /// Use the route already authored in the range course for this sector.
    #[serde(default)]
    pub patrols: bool,
    /// The first shot uses the sector's authored target; later shots keep
    /// damage in the same world so their effects can be compared.
    pub shots: Vec<[i32; 3]>,
}
pub const fn stock_gun() -> [i32; 3] {
    [128, 16, 336]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum RangeUnitKind {
    #[default]
    Tank,
    Strider,
    Spider,
    Artillery,
    TurretT1,
    TurretT2,
    Base,
    ArtilleryT2,
    ArtilleryTurretT2,
    ArtilleryTurretT3,
    NuclearSilo,
    Crawler,
    LightningTank,
    EidolonTank,
    Walker04,
    RazlomT3,
    GrebenStorage,
    KilFactoryT1,
    KilFactoryT2,
    KilFactoryT3,
    KilFactoryT4,
    SkobaDrone,
    Commander,
    PowerPlantT1,
    PowerPlantT2,
    PowerPlantT3,
    PryahaT4,
    KupelT4,
    Meridian,
    Iris,
    Fumarole,
    EclipseT1,
    AegisVortexT1,
    BehemothT3,
    NimbusT4,
    RailLoco,
    RailWagon,
    RailDeck,
    RailBorer,
    RailLoader,
    RailDepot,
    RailFieldFactory,
}

impl RangeUnitKind {
    /// Canonical order for kind-indexed capability tables.
    pub const ALL: [Self; 42] = [
        Self::Tank,
        Self::Strider,
        Self::Spider,
        Self::Artillery,
        Self::TurretT1,
        Self::TurretT2,
        Self::Base,
        Self::ArtilleryT2,
        Self::ArtilleryTurretT2,
        Self::ArtilleryTurretT3,
        Self::NuclearSilo,
        Self::Crawler,
        Self::LightningTank,
        Self::EidolonTank,
        Self::Walker04,
        Self::RazlomT3,
        Self::GrebenStorage,
        Self::KilFactoryT1,
        Self::KilFactoryT2,
        Self::KilFactoryT3,
        Self::KilFactoryT4,
        Self::SkobaDrone,
        Self::Commander,
        Self::PowerPlantT1,
        Self::PowerPlantT2,
        Self::PowerPlantT3,
        Self::PryahaT4,
        Self::KupelT4,
        Self::Meridian,
        Self::Iris,
        Self::Fumarole,
        Self::EclipseT1,
        Self::AegisVortexT1,
        Self::BehemothT3,
        Self::NimbusT4,
        Self::RailLoco,
        Self::RailWagon,
        Self::RailDeck,
        Self::RailBorer,
        Self::RailLoader,
        Self::RailDepot,
        Self::RailFieldFactory,
    ];
    pub const COUNT: usize = Self::ALL.len();
    pub const fn index(self) -> usize {
        match self {
            Self::Tank => 0,
            Self::Strider => 1,
            Self::Spider => 2,
            Self::Artillery => 3,
            Self::TurretT1 => 4,
            Self::TurretT2 => 5,
            Self::Base => 6,
            Self::ArtilleryT2 => 7,
            Self::ArtilleryTurretT2 => 8,
            Self::ArtilleryTurretT3 => 9,
            Self::NuclearSilo => 10,
            Self::Crawler => 11,
            Self::LightningTank => 12,
            Self::EidolonTank => 13,
            Self::Walker04 => 14,
            Self::RazlomT3 => 15,
            Self::GrebenStorage => 16,
            Self::KilFactoryT1 => 17,
            Self::KilFactoryT2 => 18,
            Self::KilFactoryT3 => 19,
            Self::KilFactoryT4 => 20,
            Self::SkobaDrone => 21,
            Self::Commander => 22,
            Self::PowerPlantT1 => 23,
            Self::PowerPlantT2 => 24,
            Self::PowerPlantT3 => 25,
            Self::PryahaT4 => 26,
            Self::KupelT4 => 27,
            Self::Meridian => 28,
            Self::Iris => 29,
            Self::Fumarole => 30,
            Self::EclipseT1 => 31,
            Self::AegisVortexT1 => 32,
            Self::BehemothT3 => 33,
            Self::NimbusT4 => 34,
            Self::RailLoco => 35,
            Self::RailWagon => 36,
            Self::RailDeck => 37,
            Self::RailBorer => 38,
            Self::RailLoader => 39,
            Self::RailDepot => 40,
            Self::RailFieldFactory => 41,
        }
    }

    /// The built-in polygon chassis also carry an immutable physical template.
    pub const fn studio_chassis(self) -> bool {
        matches!(self, Self::Meridian | Self::Iris | Self::Fumarole)
    }

    /// Physical blueprints are part of the ruleset. Loading a visual pack
    /// cannot change placement, collision, ammunition or replay state.
    pub fn studio_blueprint(self) -> Option<RangeBody> {
        let data = match self {
            Self::Meridian => include_str!("../../../data/asset-studio/fleet/meridian/body.ron"),
            Self::Iris => include_str!("../../../data/asset-studio/fleet/iris/body.ron"),
            Self::Fumarole => include_str!("../../../data/asset-studio/fleet/fumarole/body.ron"),
            _ => return None,
        };
        let def: RangeBody = ron::from_str(data).expect("shipped 3D chassis");
        assert!(def.valid(self));
        Some(def)
    }

    /// Tanks whose physical grids are shipped with the VXM2 catalog.
    pub const fn fleet_tank(self) -> bool {
        matches!(self, Self::EclipseT1 | Self::AegisVortexT1 | Self::BehemothT3 | Self::NimbusT4)
    }

    /// The Classic ruleset reuses stock rigs, including their mechanical joints.
    pub const fn classic_rig(self) -> Self {
        match self {
            Self::EclipseT1 => Self::EidolonTank,
            Self::AegisVortexT1 | Self::BehemothT3 | Self::NimbusT4 => Self::Tank,
            _ => self,
        }
    }

    pub const fn emplacement(self) -> bool {
        matches!(
            self,
            Self::TurretT1
                | Self::TurretT2
                | Self::ArtilleryTurretT2
                | Self::ArtilleryTurretT3
                | Self::NuclearSilo
                | Self::Base
                | Self::RazlomT3
                | Self::GrebenStorage
                | Self::KilFactoryT1
                | Self::KilFactoryT2
                | Self::KilFactoryT3
                | Self::KilFactoryT4
                | Self::PowerPlantT1
                | Self::PowerPlantT2
                | Self::PowerPlantT3
                | Self::RailLoader
                | Self::RailDepot
                | Self::RailFieldFactory
        )
    }
    /// Rolling-stock vehicles constrained to modular rail tracks.
    pub const fn rail_car(self) -> bool {
        matches!(
            self,
            Self::RailLoco | Self::RailWagon | Self::RailDeck | Self::RailBorer
        )
    }
    /// Rail infrastructure buildings (loaders, modular depots, compact field factories).
    pub const fn rail_structure(self) -> bool {
        matches!(
            self,
            Self::RailLoader | Self::RailDepot | Self::RailFieldFactory
        )
    }
    /// Any unit kind belonging to the railway family.
    pub const fn is_rail(self) -> bool {
        self.rail_car() || self.rail_structure()
    }
    /// Buildings and shield modules that may mount onto a flat `RailDeck` platform.
    pub const fn mountable_on_deck(self) -> bool {
        matches!(
            self,
            Self::TurretT1
                | Self::TurretT2
                | Self::ArtilleryTurretT2
                | Self::ArtilleryTurretT3
                | Self::PowerPlantT1
                | Self::PowerPlantT2
                | Self::PowerPlantT3
                | Self::RailFieldFactory
                | Self::KupelT4
                | Self::PryahaT4
        )
    }
    pub const fn canister(self) -> bool {
        matches!(self, Self::ArtilleryT2 | Self::ArtilleryTurretT2)
    }
    pub const fn artillery(self) -> bool {
        matches!(
            self,
            Self::Artillery
                | Self::ArtilleryT2
                | Self::ArtilleryTurretT2
                | Self::ArtilleryTurretT3
                | Self::RazlomT3
        )
    }
}

/// Authored ammunition for vehicles with a selectable main gun.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum RangeLoadout {
    Blast,
    Kinetic,
    Energy,
    Annihilation,
    Flame,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeUnitDef {
    #[serde(default)]
    pub allied: bool,
    pub kind: RangeUnitKind,
    pub at: [i32; 3],
    /// None keeps the kind's stock gun. Fixed weapons cannot be overridden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon: Option<RangeLoadout>,
}

/// An authored rigid body or registered drive, optionally with a rotating upper group.
/// Coordinates are local X, up Y, Z, with half-open cuboids in paint order.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RangeBody {
    /// Optional physical seams baked for these exact local grids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly: Option<Box<crate::assembly::Assembly>>,
    pub size: [u8; 3],
    pub core_size: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_mm: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<RangeBodyPart>,
    /// Dense hex bytes, X fastest, then Y, then Z. Low nibble is the role
    /// (1 armour, 2 core, 3 engine, 4 weapon, 5 sensor); high nibble is finish.
    /// A zero byte is air. The two geometry representations are exclusive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voxels: Option<String>,
    /// Optional 2x2 finish samples on one exposed face per occupied cell.
    /// Each sorted hex record is five digits of linear cell index, one of
    /// direction (+X,-X,+Y,-Y,+Z,-Z), then four finish codes in UV row order.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub micro: String,
    /// Sorted records: five hex digits for the index, one for a roof shape.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cuts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mobility: Option<StudioDrive>,
    /// First Y row of a separately aimed upper assembly. Omitted on historical rigs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotating_at: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barrel: Option<([u8; 3], [u8; 3], u8)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel: Option<[u8; 3]>,
    /// Optional body-wide presentation. Omitted on legacy bodies because the
    /// canonical RON is embedded verbatim in snapshots and checksums.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<StudioSurface>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum StudioSurface {
    /// Rigid fruiting body with a fluted stem, shelf flesh and pore margins.
    Polypore,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RangeBodyPart {
    pub min: [u8; 3],
    pub max: [u8; 3],
    pub role: crate::PartTag,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<RangeBodyFinish>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum RangeBodyFinish {
    Plate,
    Gun,
    Optic,
    Rubber,
    Core,
    Steel,
    Energy,
    Ivory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum StudioDrive { Wheels, Walk, Hybrid, Joint }

impl RangeBody {
    pub fn voxel_codes(&self) -> impl Iterator<Item = Option<u8>> + '_ {
        self.voxels.as_deref().unwrap_or("").as_bytes().chunks_exact(2).map(|pair| {
            if !pair.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()
        })
    }

    pub fn micro_tiles(text: &str) -> impl Iterator<Item = Option<(usize, u8, [u8; 4])>> + '_ {
        text.as_bytes().chunks_exact(10).map(|row| {
            if !row.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let packed = u64::from_str_radix(std::str::from_utf8(row).ok()?, 16).ok()?;
            let index = (packed >> 20) as usize;
            let side = ((packed >> 16) & 15) as u8;
            let codes = [12, 8, 4, 0].map(|shift| ((packed >> shift) & 15u64) as u8);
            (side < 6 && codes.iter().all(|c| (1..=15).contains(c)))
                .then_some((index, side, codes))
        })
    }

    pub fn cut_cells(&self) -> impl Iterator<Item = Option<(usize, u8)>> + '_ {
        self.cuts.as_bytes().chunks_exact(6).map(|row| {
            if !row.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let n = u32::from_str_radix(std::str::from_utf8(row).ok()?, 16).ok()?;
            let code = (n & 15) as u8;
            (1..=5).contains(&code).then_some(((n >> 4) as usize, code))
        })
    }

    fn valid_cuts(&self, voxels: &str) -> bool {
        let [nx, ny, _] = self.size.map(usize::from);
        let mut next = 0;
        self.cuts.len().is_multiple_of(6)
            && self.cuts.len() <= 3 * voxels.len()
            && self.cut_cells().all(|rec| {
                let Some((i, _)) = rec else { return false };
                if i < next || i >= voxels.len() / 2 || voxels.as_bytes()[2 * i + 1] != b'1' {
                    return false;
                }
                next = i + 1;
                i / nx % ny + 1 == ny || &voxels.as_bytes()[2 * (i + nx)..2 * (i + nx + 1)] == b"00"
            })
    }

    fn valid_micro(&self, voxels: &str) -> bool {
        if self.micro.len() > voxels.len() * 5 || !self.micro.len().is_multiple_of(10) {
            return false;
        }
        let mut next = 0;
        Self::micro_tiles(&self.micro).all(|record| {
            let Some((index, _, _)) = record else { return false };
            if index < next || index >= voxels.len() / 2 || &voxels.as_bytes()[2*index..2*index+2] == b"00" {
                return false;
            }
            next = index + 1;
            true
        })
    }

    fn valid_surface(&self, kind: RangeUnitKind) -> bool {
        let Some(StudioSurface::Polypore) = self.surface else { return true };
        if kind != RangeUnitKind::Base || self.assembly.is_some() || self.mobility.is_some()
            || self.rotating_at.is_some() || self.voxels.is_none()
            || !self.micro.is_empty() || !self.cuts.is_empty()
        {
            return false;
        }
        // Studio Polypore v1. These are authored role/finish pairs, not
        // material IDs. A matching palette alone never opts a body in.
        let mut mask = 0u8;
        let mut solid = 0usize;
        for code in self.voxel_codes() {
            mask |= match code {
                Some(0) => continue,
                Some(0xf1) => 1, // iris flesh
                Some(0xb1) => 2, // recessed folds
                Some(0x81) => 4, // ivory edge
                Some(0x71) => 8, // honey veins
                Some(0x52) => 16, // core
                _ => return false,
            };
            solid += 1;
            if solid > 65_536 { return false; }
        }
        mask == 31
    }

    fn valid(&self, kind: RangeUnitKind) -> bool {
        if self.assembly.as_ref().is_some_and(|a| !a.valid()) { return false; }
        // Locomotion and the head split are part of the rules, never inferred
        // from the picture. Do not reinterpret a historical rigid scene.
        let kind = match kind {
            RangeUnitKind::Meridian if self.mobility == Some(StudioDrive::Wheels)
                && self.rotating_at.is_some() => RangeUnitKind::Tank,
            RangeUnitKind::Fumarole if self.mobility == Some(StudioDrive::Joint)
                && self.rotating_at.is_some() => RangeUnitKind::Tank,
            RangeUnitKind::Iris if self.mobility == Some(StudioDrive::Walk)
                && self.rotating_at.is_some() => RangeUnitKind::Strider,
            _ if kind.studio_chassis() => return false,
            _ => kind,
        };
        if let Some(y) = self.rotating_at {
            if y == 0 || y >= self.size[1] || self.voxels.is_none()
                || !self.micro.is_empty() || !self.cuts.is_empty()
                || self.barrel.is_none_or(|(lo, _, _)| lo[1] < y)
            {
                return false;
            }
        }
        let inside = |min: &[u8; 3], max: &[u8; 3]| {
            (0..3).all(|a| min[a] < max[a] && max[a] <= self.size[a])
        };
        (match self.mobility {
            None => matches!(kind, RangeUnitKind::Tank | RangeUnitKind::Base),
            Some(StudioDrive::Wheels | StudioDrive::Joint) => kind == RangeUnitKind::Tank && self.voxels.is_some(),
            Some(StudioDrive::Walk | StudioDrive::Hybrid) => kind == RangeUnitKind::Strider && self.voxels.is_some(),
        })
            && (1..=8).contains(&self.core_size)
            && matches!(self.cell_mm, None | Some(100 | 200))
            && match &self.voxels {
                Some(voxels) => self.parts.is_empty()
                    && self.size.iter().all(|n| (1..=128).contains(n))
                    && voxels.len() <= 2 * 64usize.pow(3)
                    && voxels.len() == 2 * self.size.iter().map(|&n| usize::from(n)).product::<usize>()
                    && self.valid_micro(voxels)
                    && self.valid_cuts(voxels)
                    && self.voxel_codes().all(|code| {
                        code.is_some_and(|code| code == 0 || (1..=5).contains(&(code & 15)))
                    }),
                None => self.micro.is_empty() && self.cuts.is_empty() && self.size.iter().all(|n| (1..=64).contains(n))
                    && (1..=48).contains(&self.parts.len())
                    && self.parts.iter().all(|p| inside(&p.min, &p.max)),
            }
            && self.valid_surface(kind)
            && match self.fuel {
                Some(at) => matches!(kind, RangeUnitKind::Tank | RangeUnitKind::Strider) && (0..3).all(|a| at[a] < self.size[a]),
                None => kind == RangeUnitKind::Base,
            }
            && self.barrel.is_none_or(|(min, max, axis)| {
                matches!(kind, RangeUnitKind::Tank | RangeUnitKind::Strider) && axis == 0 && inside(&min, &max)
            })
    }
}
impl RangeUnitDef {
    pub fn valid_loadout(&self) -> bool {
        match self.weapon {
            None => true,
            Some(RangeLoadout::Flame) => self.kind == RangeUnitKind::Tank,
            Some(_) => matches!(self.kind, RangeUnitKind::Tank | RangeUnitKind::Artillery),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeBlock {
    pub min: [i32; 3],
    pub max: [i32; 3],
    pub material: u16,
}

/// An authored, resting, reclaimable fragment, in world-cell coordinates.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeDebris {
    pub min: [i32; 3],
    pub max: [i32; 3],
    pub material: u16,
}
/// Smooth elliptical relief. Bounds describe the base and absolute summit height;
/// overlapping mounds take the maximum, rather than adding unbounded elevation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeMound {
    pub min: [i32; 3],
    pub max: [i32; 3],
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeForest {
    pub min: [i32; 2],
    pub max: [i32; 2],
    pub density: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fade_at_edge: bool,
    /// Optional density multiplier (0..f) per 28-voxel forest cell.
    /// Row-major over cells touching [min, max), aligned to the world.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub habitat: String,
    /// Inclusive trunk + crown height range in voxels. Unspecified stands
    /// retain the original procedural height distribution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_height: Option<[u32; 2]>,
}
impl RangeForest {
    pub fn height(&self, seed: u32) -> u32 {
        let [lo, hi] = self.tree_height.unwrap_or([19, 36]);
        lo + ((seed >> 13) % (hi - lo + 1))
    }

    /// The first stand to admit this cell owns the tree. Resolve overlaps
    /// identically in occupancy generation, damage queries and both mesh LODs.
    pub fn height_at(regions: &[Self], x: i32, z: i32, seed: u32) -> Option<u32> {
        regions.iter().find(|f| f.admits(x, z, seed)).map(|f| f.height(seed))
    }

    fn span(&self, axis: usize) -> usize {
        ((self.max[axis]-1) / 28 - self.min[axis] / 28 + 1) as usize
    }

    fn habitat_valid(&self) -> bool {
        self.habitat.is_empty() || (self.habitat.len() == self.span(0) * self.span(1)
            && self.habitat.as_bytes().iter().all(u8::is_ascii_hexdigit))
    }

    /// Density (0..=100) in a painted habitat, before thinning,
    /// exclusions or optional edge fade. A missing map stays distinct
    /// from a deliberately cleared cell. Never index outside the patch.
    pub fn habitat_density(&self, x: i32, z: i32) -> Option<u32> {
        (!self.habitat.is_empty() && self.contains(x, z)).then(|| self.local_density(x, z))
    }

    fn local_density(&self, x: i32, z: i32) -> u32 {
        if self.habitat.is_empty() {
            return self.density;
        }
        let i = (x / 28 - self.min[0] / 28) as usize;
        let j = (z / 28 - self.min[1] / 28) as usize;
        let cover = self.habitat.as_bytes().get(j * self.span(0) + i)
            .and_then(|b| char::from(*b).to_digit(16)).unwrap_or(0);
        (self.density * cover + 7) / 15
    }

    pub fn contains(&self, x: i32, z: i32) -> bool {
        if x < self.min[0] || x >= self.max[0] || z < self.min[1] || z >= self.max[1] {
            return false;
        }
        const Q: i64 = 1024;
        let norm = |v: i32, axis: usize| {
            (2 * i64::from(v) - i64::from(self.min[axis]) - i64::from(self.max[axis])).abs() * Q
                / i64::from(self.max[axis] - self.min[axis])
        };
        let (nx, nz) = (norm(x, 0), norm(z, 1));
        nx * nx + nz * nz < Q * Q
    }

    pub fn admits(&self, x: i32, z: i32, seed: u32) -> bool {
        if !self.contains(x, z) {
            return false;
        }
        let density = self.local_density(x, z);
        if !self.fade_at_edge {
            return seed % 100 < density;
        }
        // The layout validator bounds both widths to 16,384, so even the
        // squared width product times 100 fits i64.
        let width = i64::from(self.max[0] - self.min[0]);
        let depth = i64::from(self.max[1] - self.min[1]);
        let dx = 2 * i64::from(x) - i64::from(self.min[0]) - i64::from(self.max[0]);
        let dz = 2 * i64::from(z) - i64::from(self.min[1]) - i64::from(self.max[1]);
        let edge = (width * depth).pow(2);
        let distance = (dx * depth).pow(2) + (dz * width).pow(2);
        let density = i64::from(density) * (edge - distance).max(0) / edge;
        i64::from(seed.rotate_right(11) % 100) < density
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeCanyon {
    pub depth: i32,
    pub terrace: i32,
    #[serde(default)]
    pub seed: u32,
    /// X, Z and half-width of the canyon's floor at this point.
    pub points: Vec<[i32; 3]>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangePeak {
    pub outline: Vec<[i32; 2]>,
    pub height: i32,
    pub slope: i32,
    pub seed: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeRidge {
    /// X, Z and absolute crest height at each point of the mountain spine.
    pub points: Vec<[i32; 3]>,
    /// Distance from the level foot to the broad central crest.
    pub width: i32,
    pub seed: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeNeck {
    /// X, Z and half-width of the uncut natural ground.
    pub points: Vec<[i32; 3]>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeCanyonRamp {
    /// X, Z, half-width and absolute surface height.
    pub points: Vec<[i32; 4]>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "HeightfieldInput")]
pub struct RangeHeightfield {
    pub origin: [i32; 2],
    pub cell: i32,
    pub size: [u32; 2],
    pub heights: Vec<i32>,
    /// Zero keeps the natural surface; other values are explicit range materials.
    pub materials: Vec<u16>,
    /// Baked image samples at cell centres. Between samples the height is linear.
    pub interpolated: bool,
    /// Signed relief in world cells, applied after coarse height interpolation.
    pub relief: Vec<ReliefPatch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HeightfieldInput {
    origin: [i32; 2],
    cell: i32,
    size: [u32; 2],
    #[serde(default)]
    heights: Vec<i32>,
    #[serde(default)]
    materials: Vec<u16>,
    #[serde(default)]
    packed: String,
    #[serde(default, deserialize_with = "relief::deserialize")]
    relief: Vec<ReliefPatch>,
}

impl TryFrom<HeightfieldInput> for RangeHeightfield {
    type Error = &'static str;

    fn try_from(raw: HeightfieldInput) -> Result<Self, Self::Error> {
        let HeightfieldInput {
            origin,
            cell,
            size,
            mut heights,
            mut materials,
            packed,
            relief,
        } = raw;
        let interpolated = !packed.is_empty();
        if interpolated {
            let count = u64::from(size[0]) * u64::from(size[1]);
            if count > MAX_PACKED_HEIGHT_SAMPLES || packed.len() as u64 != count * 4
                || !heights.is_empty() || !materials.is_empty() {
                return Err("invalid packed heightfield length or mixed formats");
            }
            heights.reserve(count as usize);
            materials.reserve(count as usize);
            for sample in packed.as_bytes().chunks_exact(4) {
                let mut value = 0u16;
                for &byte in sample {
                    let digit = char::from(byte).to_digit(16).ok_or("invalid packed heightfield digit")?;
                    value = (value << 4) | digit as u16;
                }
                heights.push(i32::from(value >> 4));
                materials.push(value & 15);
            }
        }
        Ok(Self {
            origin,
            cell,
            size,
            heights,
            materials,
            interpolated,
            relief,
        })
    }
}

impl Serialize for RangeHeightfield {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let fields = (if self.interpolated { 4 } else { 5 }) + usize::from(!self.relief.is_empty());
        let mut out = serializer.serialize_struct("RangeHeightfield", fields)?;
        out.serialize_field("origin", &self.origin)?;
        out.serialize_field("cell", &self.cell)?;
        out.serialize_field("size", &self.size)?;
        if self.interpolated {
            use std::fmt::Write;
            let mut packed = String::with_capacity(self.heights.len() * 4);
            for (&h, &m) in self.heights.iter().zip(&self.materials) {
                write!(packed, "{:04x}", (h as u16) << 4 | m).expect("write to string");
            }
            out.serialize_field("packed", &packed)?;
        } else {
            out.serialize_field("heights", &self.heights)?;
            out.serialize_field("materials", &self.materials)?;
        }
        if !self.relief.is_empty() {
            out.serialize_field("relief", &self.relief)?;
        }
        out.end()
    }
}
fn segment_distance(x: i32, z: i32, a: [i32; 2], b: [i32; 2]) -> (i128, i128) {
    let (dx, dz) = (i128::from(b[0] - a[0]), i128::from(b[1] - a[1]));
    let (px, pz) = (i128::from(x - a[0]), i128::from(z - a[1]));
    let len2 = dx * dx + dz * dz;
    let along = px * dx + pz * dz;
    if len2 == 0 || along <= 0 {
        (px * px + pz * pz, 1)
    } else if along >= len2 {
        let (qx, qz) = (px - dx, pz - dz);
        (qx * qx + qz * qz, 1)
    } else {
        let cross = px * dz - pz * dx;
        (cross * cross, len2)
    }
}
fn sqrt_ratio(num: i128, den: i128) -> i32 {
    let (mut lo, mut hi) = (0, 1);
    while hi * hi * den < num {
        hi *= 2;
    }
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if mid * mid * den <= num {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo as i32
}
fn terrain_noise(x: i32, z: i32, period: i32, range: i32, seed: u32) -> i32 {
    let (gx, gz) = (x.div_euclid(period), z.div_euclid(period));
    let (u, v) = (x.rem_euclid(period), z.rem_euclid(period));
    let hash = |x: i32, z: i32| {
        let n = (x as u32).wrapping_mul(73_856_093)
            ^ (z as u32).wrapping_mul(19_349_663)
            ^ seed;
        ((n ^ n >> 11 ^ n >> 21) & 255) as i32
    };
    let blend = (hash(gx, gz) * (period - u) + hash(gx + 1, gz) * u) * (period - v)
        + (hash(gx, gz + 1) * (period - u) + hash(gx + 1, gz + 1) * u) * v;
    blend * range / (period * period * 255)
}
impl RangeCanyon {
    const RAGGED_HALF: i32 = 24;
    pub fn bounds(&self) -> ([i32; 2], [i32; 2]) {
        let mut lo = [i32::MAX; 2];
        let mut hi = [i32::MIN; 2];
        for p in &self.points {
            let reach = p[2] + self.terrace * 3 + Self::RAGGED_HALF;
            for a in 0..2 {
                lo[a] = lo[a].min(p[a] - reach);
                hi[a] = hi[a].max(p[a] + reach + 1);
            }
        }
        (lo, hi)
    }
    pub fn floor(&self, x: i32, z: i32, ground: i32) -> Option<i32> {
        let mut floor = None;
        for segment in self.points.windows(2) {
            let (a, b) = (segment[0], segment[1]);
            let (dx, dz) = (i128::from(b[0] - a[0]), i128::from(b[1] - a[1]));
            let len2 = dx * dx + dz * dz;
            let along = (i128::from(x - a[0]) * dx + i128::from(z - a[1]) * dz).clamp(0, len2);
            let width = (i128::from(a[2]) * (len2 - along) + i128::from(b[2]) * along) / len2;
            let (num, den) = segment_distance(x, z, [a[0], a[1]], [b[0], b[1]]);
            let ragged = terrain_noise(x, z, 64, Self::RAGGED_HALF * 2, self.seed) - Self::RAGGED_HALF;
            for tier in 0..=3i128 {
                let reach = width + i128::from(self.terrace) * tier;
                let reach = if tier == 0 { reach } else { reach + i128::from(ragged) };
                if num <= reach * reach * den {
                    let mut candidate = ground + self.depth * (tier as i32 - 4) / 4;
                    if tier > 0 {
                        candidate += terrain_noise(x, z, 96, 24, self.seed ^ 0x9e37_79b9) - 12;
                        candidate = ground + (candidate - ground) / 16 * 16;
                    }
                    floor = Some(floor.map_or(candidate, |old: i32| old.min(candidate)));
                    break;
                }
            }
        }
        floor
    }
}
impl RangeNeck {
    pub fn bounds(&self) -> ([i32; 2], [i32; 2]) {
        let mut lo = [i32::MAX; 2];
        let mut hi = [i32::MIN; 2];
        for p in &self.points {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a] - p[2]);
                hi[a] = hi[a].max(p[a] + p[2] + 1);
            }
        }
        (lo, hi)
    }
    pub fn contains(&self, x: i32, z: i32) -> bool {
        self.points.windows(2).any(|segment| {
            let (a, b) = (segment[0], segment[1]);
            let (dx, dz) = (i128::from(b[0] - a[0]), i128::from(b[1] - a[1]));
            let len2 = dx * dx + dz * dz;
            let along = (i128::from(x - a[0]) * dx + i128::from(z - a[1]) * dz).clamp(0, len2);
            let width = (i128::from(a[2]) * (len2 - along) + i128::from(b[2]) * along) / len2;
            let (num, den) = segment_distance(x, z, [a[0], a[1]], [b[0], b[1]]);
            num <= width * width * den
        })
    }
}
impl RangeCanyonRamp {
    pub fn bounds(&self) -> ([i32; 2], [i32; 2]) {
        let mut lo = [i32::MAX; 2];
        let mut hi = [i32::MIN; 2];
        for p in &self.points {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a] - p[2]);
                hi[a] = hi[a].max(p[a] + p[2] + 1);
            }
        }
        (lo, hi)
    }
    pub fn height(&self, x: i32, z: i32) -> Option<i32> {
        let mut nearest = None;
        for segment in self.points.windows(2) {
            let (a, b) = (segment[0], segment[1]);
            let (dx, dz) = (i128::from(b[0] - a[0]), i128::from(b[1] - a[1]));
            let len2 = dx * dx + dz * dz;
            let along = (i128::from(x - a[0]) * dx + i128::from(z - a[1]) * dz).clamp(0, len2);
            let width = (i128::from(a[2]) * (len2 - along) + i128::from(b[2]) * along) / len2;
            let (num, den) = segment_distance(x, z, [a[0], a[1]], [b[0], b[1]]);
            if num > width * width * den {
                continue;
            }
            let height = (i128::from(a[3]) * (len2 - along) + i128::from(b[3]) * along) / len2;
            let replace = nearest.is_none_or(|(best_num, best_den, _): (i128, i128, i32)| {
                num * best_den < best_num * den
            });
            if replace {
                nearest = Some((num, den, height as i32));
            }
        }
        nearest.map(|(_, _, height)| height)
    }
}
impl RangeHeightfield {
    pub fn new(side: u32, ground: i32) -> Self {
        let cell = 32;
        let n = side.div_ceil(cell as u32);
        let count = (n * n) as usize;
        Self {
            origin: [0, 0],
            cell,
            size: [n, n],
            heights: vec![ground; count],
            materials: vec![0; count],
            interpolated: false,
            relief: Vec::new(),
        }
    }
    pub fn index(&self, x: i32, z: i32) -> Option<usize> {
        let (gx, gz) = (x - self.origin[0], z - self.origin[1]);
        if gx < 0 || gz < 0 {
            return None;
        }
        let (gx, gz) = (gx / self.cell, gz / self.cell);
        if gx >= self.size[0] as i32 || gz >= self.size[1] as i32 {
            return None;
        }
        Some(gz as usize * self.size[0] as usize + gx as usize)
    }
    pub fn height(&self, x: i32, z: i32) -> Option<i32> {
        let i = self.index(x, z)?;
        if !self.interpolated {
            return Some(self.heights[i]);
        }
        let edge = |coord: i32, axis: usize| {
            let coord = (coord - self.origin[axis] - self.cell / 2)
                .clamp(0, (self.size[axis] as i32 - 1) * self.cell);
            let low = coord / self.cell;
            (low as usize, (low + 1).min(self.size[axis] as i32 - 1) as usize, coord % self.cell)
        };
        let (x0, x1, dx) = edge(x, 0);
        let (z0, z1, dz) = edge(z, 1);
        let width = self.size[0] as usize;
        let top = self.heights[z0 * width + x0] * (self.cell - dx) + self.heights[z0 * width + x1] * dx;
        let bottom = self.heights[z1 * width + x0] * (self.cell - dx) + self.heights[z1 * width + x1] * dx;
        let area = self.cell * self.cell;
        let base = (top * (self.cell - dz) + bottom * dz + area / 2) / area;
        Some(base + self.residual(x, z))
    }
    pub fn material(&self, x: i32, z: i32) -> Option<u16> {
        self.index(x, z)
            .map(|i| self.materials[i])
            .filter(|&m| m != 0)
    }
}
impl RangePeak {
    pub fn bounds(&self) -> ([i32; 2], [i32; 2]) {
        let mut lo = [i32::MAX; 2];
        let mut hi = [i32::MIN; 2];
        for p in &self.outline {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a] + 1);
            }
        }
        (lo, hi)
    }
    pub fn height(&self, x: i32, z: i32, ground: i32) -> Option<i32> {
        let mut inside = false;
        let mut nearest = (1, 0);
        let mut previous = *self.outline.last()?;
        for &next in &self.outline {
            let (num, den) = segment_distance(x, z, previous, next);
            if nearest.1 == 0 || num * nearest.1 < nearest.0 * den {
                nearest = (num, den);
            }
            let (dy, dz) = (i128::from(next[1] - previous[1]), i128::from(z - previous[1]));
            if (next[1] > z) != (previous[1] > z) {
                let lhs = i128::from(x - previous[0]) * dy;
                let rhs = dz * i128::from(next[0] - previous[0]);
                if (dy > 0 && lhs < rhs) || (dy < 0 && lhs > rhs) {
                    inside = !inside;
                }
            }
            previous = next;
        }
        if nearest.0 == 0 {
            return Some(ground);
        }
        if !inside {
            return None;
        }
        let distance = sqrt_ratio(nearest.0, nearest.1).min(self.slope);
        let rise = self.height - ground;
        let rugged = terrain_noise(x, z, 128, 160, self.seed)
            + terrain_noise(x, z, 32, 48, self.seed ^ 0x9e37_79b9);
        let height = ground + (rise - rugged) * distance / self.slope;
        Some(ground + (height - ground).max(0) / 16 * 16)
    }
}
impl RangeRidge {
    pub fn bounds(&self) -> ([i32; 2], [i32; 2]) {
        let mut lo = [i32::MAX; 2];
        let mut hi = [i32::MIN; 2];
        let reach = self.width + 64;
        for p in &self.points {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a] - reach);
                hi[a] = hi[a].max(p[a] + reach + 1);
            }
        }
        (lo, hi)
    }
    pub fn height(&self, x: i32, z: i32, ground: i32) -> Option<i32> {
        let mut result = None;
        for segment in self.points.windows(2) {
            let (a, b) = (segment[0], segment[1]);
            let (dx, dz) = (i128::from(b[0] - a[0]), i128::from(b[1] - a[1]));
            let len2 = dx * dx + dz * dz;
            if len2 == 0 {
                continue;
            }
            let along = (i128::from(x - a[0]) * dx + i128::from(z - a[1]) * dz)
                .clamp(0, len2);
            let (num, den) = segment_distance(x, z, [a[0], a[1]], [b[0], b[1]]);
            let width = self.width + terrain_noise(x, z, 128, 96, self.seed) - 48;
            if num > i128::from(width * width) * den {
                continue;
            }
            let distance = sqrt_ratio(num, den).min(width);
            let crest = (i128::from(a[2]) * (len2 - along) + i128::from(b[2]) * along)
                / len2;
            let crest_width = self.width / 5;
            let falloff = (width - crest_width).max(1);
            let remaining = falloff - (distance - crest_width).max(0).min(falloff);
            let rugged = terrain_noise(x, z, 96, 144, self.seed ^ 0x51ed_270b)
                + terrain_noise(x, z, 32, 48, self.seed ^ 0x9e37_79b9);
            let rise = (crest - i128::from(ground) - i128::from(rugged)).max(0);
            let height = ground + (rise * i128::from(remaining) / i128::from(falloff)) as i32;
            let height = ground + (height - ground).max(0) / 16 * 16;
            result = Some(result.map_or(height, |old: i32| old.max(height)));
        }
        result
    }
}
fn mix(mut n: u32) -> u32 {
    n ^= n >> 16;
    n = n.wrapping_mul(0x7feb352d);
    n ^= n >> 15;
    n = n.wrapping_mul(0x846ca68b);
    n ^ (n >> 16)
}

// A change of datum or list order leaves the geology in place.
fn feature_seed(seed: u32, at: [i32; 3]) -> u32 {
    mix(seed
        ^ (at[0] as u32).wrapping_mul(0x9e3779b9)
        ^ (at[2] as u32).wrapping_mul(0x85ebca6b))
}

/// Ground-level track linking sectors. It follows the natural relief and
/// clears trees, so vehicles can use it without a raised collision slab.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeRoad {
    pub width: i32,
    pub points: Vec<[i32; 2]>,
}
impl RangeBlock {
    pub fn contains(&self, p: [i32; 3]) -> bool {
        (0..3).all(|a| p[a] >= self.min[a] && p[a] < self.max[a])
    }
}

/// A dome the range raises over a point of the ground (ADR-276). The
/// sphere continues under the surface unseen, so digging under a shield
/// works (ADR-040).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeShieldDef {
    pub at: [i32; 3],
    pub radius: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeConstructionOrder {
    pub kind: RangeUnitKind,
    pub at: [i32; 3],
    #[serde(default = "default_construction_quota")]
    pub quota: u8,
}
fn default_construction_quota() -> u8 {
    8
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeProductionOrder {
    pub actor: usize,
    pub kind: RangeUnitKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeTankStock {
    pub actor: usize,
    pub amount: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeReady {
    #[serde(default)]
    pub store: u64,
    /// Initial universal matter in each authored commander's own tank.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub commander_stock: u64,
    /// Optional separate starting stock for the opposing side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enemy_commander_stock: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tank_stock: Vec<RangeTankStock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub construction: Vec<RangeConstructionOrder>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub production: Vec<RangeProductionOrder>,
}

fn is_zero_u64(v: &u64) -> bool { *v == 0 }

/// Default mechanical joint activation when a layout omits `linked_parts`.
#[cfg(feature = "foundry")]
pub const fn default_linked_parts() -> bool { true }

/// Default mechanical joint activation when a layout omits `linked_parts`.
#[cfg(not(feature = "foundry"))]
pub const fn default_linked_parts() -> bool { false }

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeLayout {
    /// Experimental mechanical joints on registered templates.
    /// Defaults to true under `foundry` and false without it when omitted;
    /// always serialized explicitly so RON layouts behave identically across
    /// classic and foundry builds.
    #[serde(default = "default_linked_parts")]
    pub linked_parts: bool,
    /// Battle actors are the placed roster; the test gun is parked off-scene.
    #[serde(default)]
    pub battle: bool,
    /// Range exercises remain playable after all targets are destroyed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub endless_battle: bool,
    /// Passive hostile targets keep their positions and never acquire orders.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle_enemies: bool,
    /// Optional authored extraction objectives. Ordinary maps keep their exact RON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expedition: Option<crate::range_expedition::Objective>,
    /// Match rules travel with the layout, including replay and saved games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frontier: Option<crate::range_frontier::Contest>,
    /// Local, opt-in transport network rooted above a solid terrain cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colony: Option<crate::range_colony::Seed>,
    /// Bury the colony headquarters footing under natural soil, retaining
    /// the nine physical bearing points. This is independent of the skin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rooted_colony: bool,
    /// Narrow mineral anchors below a rooted headquarters instead of a
    /// continuous buried slab. Ignored for ordinary buildings and mobile units.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root_piles: bool,
    /// Side, height and side of the world this layout is laid out in,
    /// world units (ADR-315). A layout without one keeps the stock
    /// range, so that every preset written before the size moved into
    /// the data goes on meaning what it meant.
    #[serde(default = "stock_size")]
    pub size: [u32; 3],
    /// Absolute level of the flat ground, including destructible subsoil.
    #[serde(default = "stock_ground", skip_serializing_if = "is_stock_ground")]
    pub ground_level: i32,
    #[serde(default)]
    pub course: Option<RangeCourse>,
    #[serde(default = "stock_gun")]
    pub gun: [i32; 3],
    /// A model-free emitter uses `gun` as its exact origin and has no physical chassis.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gun_point: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub laboratory: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_overlap: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lab_devices: Vec<crate::lab_tools::Device>,
    #[serde(default)]
    pub gun_kind: RangeUnitKind,
    #[serde(default)]
    pub zones: Vec<RangeZone>,
    pub target: [i32; 3],
    /// Automatic acquisition radius in world units; manual fire is unchanged.
    #[serde(default = "default_auto_attack_range")]
    #[serde(deserialize_with = "crate::attack_ranges::deserialize")]
    pub auto_attack_range: i32,
    /// Target-plane fuse makes the with/without-cover comparison reproducible.
    pub airburst_on_target: bool,
    pub clear_min: [i32; 2],
    pub clear_max: [i32; 2],
    pub units: Vec<RangeUnitDef>,
    /// Optional absolute quarter turns; omitted entries keep the side's spawn heading.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unit_yaws: Vec<u8>,
    /// Optional scene-local bodies by index in the initial roster.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unit_bodies: BTreeMap<usize, RangeBody>,
    /// Repeated Studio bodies. Keys and values are initial roster indices.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unit_body_refs: BTreeMap<usize, usize>,
    /// Later blocks override earlier blocks, allowing cladding and cutouts.
    pub blocks: Vec<RangeBlock>,
    /// Opt into physical lens-shaped deposits within mineral blocks only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ore_lenses: Option<OreLenses>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub initial_debris: Vec<RangeDebris>,
    #[serde(default)]
    pub roads: Vec<RangeRoad>,
    /// Optional relief: absent/empty keeps the old layout text and terrain.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mounds: Vec<RangeMound>,
    /// Indices into `mounds` whose uplift is rock rather than soil.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rock_mounds: Vec<u16>,
    /// Optional structural profile for the selected rocky outcrops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rockbed: Option<Rockbed>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub canyons: Vec<RangeCanyon>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub necks: Vec<RangeNeck>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub canyon_ramps: Vec<RangeCanyonRamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heightfield: Option<RangeHeightfield>,
    /// Omit the stock firing lane, pads and scattered rocks over an imported map.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub authored_surface: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peaks: Vec<RangePeak>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ridges: Vec<RangeRidge>,
    #[serde(default = "default_subsoil_material", skip_serializing_if = "is_default_subsoil_material")]
    pub subsoil_material: u16,
    /// Optional subsurface geological strata and localized ore lenses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strata: Option<RangeStrata>,
    #[serde(default = "default_procedural_relief", skip_serializing_if = "is_procedural_relief")]
    pub procedural_relief: bool,
    /// `None` keeps the stock procedural forest. `Some` restricts trees to
    /// these elliptical regions, including no trees for an empty list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forest_regions: Option<Vec<RangeForest>>,
    /// Use the full habitat cell and thin neighbouring stems within 1.8 m.
    /// Omitted for historical layouts to preserve replay geometry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scattered_forest: bool,
    #[serde(default)]
    pub shields: Vec<RangeShieldDef>,
    pub power_milli: Vec<u32>,
    pub unit_resistance: u32,
    /// Dig economy of this layout (ADR-672). A layout without one has no
    /// tanks and no dig orders, and reads and writes as it did before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub economy: Option<crate::range_economy::RangeEconomy>,
    /// Ready-to-play stock and jobs, initialized once at scene construction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<RangeReady>,
    /// Optional authored modular railway lines (prebuilt or planned).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rails: Vec<crate::rail::RangeRailLine>,
    /// Optional authored level crossings placed on prebuilt railway edges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rail_crossings: Vec<crate::rail::RangeRailCrossing>,
    /// Optional authored starting train consists spawned on prebuilt railway edges.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rail_trains: Vec<crate::rail::RangeRailTrain>,
}
fn stock_ground() -> i32 {
    16
}
fn is_stock_ground(v: &i32) -> bool {
    *v == stock_ground()
}
fn default_subsoil_material() -> u16 {
    1
}
fn is_default_subsoil_material(v: &u16) -> bool {
    *v == default_subsoil_material()
}
fn default_procedural_relief() -> bool {
    true
}
fn is_procedural_relief(v: &bool) -> bool {
    *v
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeRamp {
    pub min: [i32; 3],
    pub max: [i32; 3],
    pub axis: usize,
    pub reverse: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Patrol {
    pub unit: usize,
    pub points: Vec<[i32; 2]>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RangeCourse {
    pub min: [i32; 2],
    pub max: [i32; 2],
    pub ramps: Vec<RangeRamp>,
    pub patrols: Vec<Patrol>,
    pub tank_speed: i32,
    pub walker_speed: i32,
    pub step_height: i32,
    #[serde(default = "default_walker_step_height")]
    pub walker_step_height: i32,
    #[serde(default = "default_walker_terrain_tilt_pct")]
    pub walker_terrain_tilt_pct: i32,
    #[serde(default = "default_tank_terrain_tilt_pct")]
    pub tank_terrain_tilt_pct: i32,
    #[serde(default = "default_tank_terrain_approach_pct")]
    pub tank_terrain_approach_pct: i32,
    #[serde(default = "default_walker_terrain_approach_pct")]
    pub walker_terrain_approach_pct: i32,
    pub arrival: i32,
    pub reload_ticks: u32,
    #[serde(default = "default_turn_alignment")]
    pub turn_alignment_pct: i32,
    #[serde(default = "default_replan")]
    pub replan_ticks: u32,
}
fn default_auto_attack_range() -> i32 {
    crate::attack_ranges::stock().acquisition
}
fn default_turn_alignment() -> i32 {
    97
}
fn default_replan() -> u32 {
    90
}
fn default_walker_step_height() -> i32 {
    4
}
fn default_walker_terrain_tilt_pct() -> i32 {
    84
}
fn default_tank_terrain_tilt_pct() -> i32 {
    91
}
fn default_tank_terrain_approach_pct() -> i32 {
    60
}
fn default_walker_terrain_approach_pct() -> i32 {
    50
}
/// The range as it was before the size moved into the data.
pub const fn stock_size() -> [u32; 3] {
    [640, 192, 640]
}

#[cfg(test)]
mod linked_parts_tests {
    use super::*;

    fn with_explicit_linked_parts(clean_ron: &str, value: bool) -> String {
        let open = clean_ron.find('(').expect("RON struct open paren");
        let mut out = String::with_capacity(clean_ron.len() + 24);
        out.push_str(&clean_ron[..=open]);
        out.push_str(if value {
            "linked_parts:true,"
        } else {
            "linked_parts:false,"
        });
        out.push_str(&clean_ron[open + 1..]);
        out
    }

    #[test]
    fn linked_parts_default_and_explicit_roundtrip() {
        let stock_ron = include_str!("../../../data/asset-studio/fleet/meridian/scene.ron");
        assert!(
            !stock_ron.contains("linked_parts"),
            "stock layout fixture should omit linked_parts"
        );
        let stock = RangeLayout::from_ron(stock_ron).unwrap();
        assert_eq!(stock.linked_parts, default_linked_parts());
        #[cfg(feature = "foundry")]
        assert!(stock.linked_parts);
        #[cfg(not(feature = "foundry"))]
        assert!(!stock.linked_parts);

        let mut off = stock.clone();
        off.linked_parts = false;
        let off_ron = ron::to_string(&off).unwrap();
        let off_back = RangeLayout::from_ron(&off_ron).unwrap();
        assert!(!off_back.linked_parts);
        assert_eq!(off_back, off);

        let mut on = stock.clone();
        on.linked_parts = true;
        let on_ron = ron::to_string(&on).unwrap();
        let on_back = RangeLayout::from_ron(&on_ron).unwrap();
        assert!(on_back.linked_parts);
        assert_eq!(on_back, on);

        assert_ne!(off_ron, on_ron);
        assert!(off_ron.contains("linked_parts:false"));
        assert!(on_ron.contains("linked_parts:true"));
        assert!(
            RangeLayout::from_ron(&with_explicit_linked_parts(stock_ron, true))
                .unwrap()
                .linked_parts
        );
        assert!(
            !RangeLayout::from_ron(&with_explicit_linked_parts(stock_ron, false))
                .unwrap()
                .linked_parts
        );
    }
}

impl RangeLayout {
    /// One hop only. Each copy owns live damage and uses the original
    /// immutable template, even if its owner is already a wreck at runtime.
    pub fn unit_body(&self, index: usize) -> Option<&RangeBody> {
        self.unit_bodies.get(&self.unit_body_owner(index))
    }

    pub fn unit_body_owner(&self, index: usize) -> usize {
        self.unit_body_refs.get(&index).copied().unwrap_or(index)
    }

    pub fn clear_unit_bodies(&mut self) {
        self.unit_bodies.clear();
        self.unit_body_refs.clear();
    }

    pub fn remove_unit_body(&mut self, index: usize) {
        self.unit_body_refs.remove(&index);
        if let Some(body) = self.unit_bodies.remove(&index) {
            // The editor can delete the first copy. Promote the lowest
            // surviving roster index and update its siblings before shifting.
            let next = self.unit_body_refs.iter()
                .find_map(|(&i, &source)| (source == index).then_some(i));
            if let Some(next) = next {
                self.unit_body_refs.remove(&next);
                self.unit_bodies.insert(next, body);
                for source in self.unit_body_refs.values_mut() {
                    if *source == index { *source = next; }
                }
            }
        }
        let smaller = |id| if id > index { id - 1 } else { id };
        self.unit_bodies = std::mem::take(&mut self.unit_bodies).into_iter()
            .map(|(i, def)| (smaller(i), def)).collect();
        self.unit_body_refs = std::mem::take(&mut self.unit_body_refs).into_iter()
            .map(|(i, source)| (smaller(i), smaller(source))).collect();
    }

    pub fn unit_yaw(&self, index: usize) -> u8 {
        self.unit_yaws.get(index).copied().unwrap_or_else(|| {
            if self.battle && !self.units[index].allied {
                2
            } else {
                0
            }
        })
    }
    /// Translate the complete authored scene once, preserving sky clearance.
    /// Saved editor layouts already carry their level, so reopening is idempotent.
    pub fn with_ground_level(mut self, level: i32) -> Result<Self, String> {
        self.validate()?;
        if !(16..=272).contains(&level) || (level - 16) % 16 != 0 {
            return Err("invalid range ground level".into());
        }
        let dy = level - self.ground_level;
        if dy == 0 {
            return Ok(self);
        }
        self.size[1] = u32::try_from(i64::from(self.size[1]) + i64::from(dy))
            .map_err(|_| "invalid translated range height")?;
        let shift = |p: &mut [i32; 3]| p[1] += dy;
        shift(&mut self.gun);
        shift(&mut self.target);
        if let Some(seed) = &mut self.colony {
            shift(&mut seed.root);
        }
        for u in &mut self.units {
            shift(&mut u.at);
        }
        for line in &mut self.rails {
            for wp in &mut line.waypoints {
                shift(wp);
            }
        }
        if let Some(ready) = &mut self.ready {
            for order in &mut ready.construction {
                shift(&mut order.at);
            }
        }
        for device in &mut self.lab_devices {
            shift(&mut device.at);
            if let Some(c) = device.collector.as_mut() {
                shift(&mut c.dock);
                shift(&mut c.area);
                if let Some(p) = c.aim.as_mut() {
                    shift(p);
                }
            }
        }
        for b in &mut self.blocks {
            shift(&mut b.min);
            shift(&mut b.max);
        }
        for b in &mut self.initial_debris {
            shift(&mut b.min);
            shift(&mut b.max);
        }
        for m in &mut self.mounds {
            shift(&mut m.min);
            shift(&mut m.max);
        }
        for peak in &mut self.peaks {
            peak.height += dy;
        }
        for ridge in &mut self.ridges {
            for point in &mut ridge.points {
                point[2] += dy;
            }
        }
        for ramp in &mut self.canyon_ramps {
            for point in &mut ramp.points {
                point[3] += dy;
            }
        }
        if let Some(field) = &mut self.heightfield {
            for height in &mut field.heights {
                *height += dy;
            }
        }
        for s in &mut self.shields {
            shift(&mut s.at);
        }
        for z in &mut self.zones {
            shift(&mut z.spawn);
            shift(&mut z.target);
            if let Some(level) = &mut z.level {
                *level += dy;
            }
            if let Some(s) = &mut z.scenario {
                for p in &mut s.shots {
                    shift(p);
                }
            }
        }
        if let Some(c) = &mut self.course {
            for r in &mut c.ramps {
                shift(&mut r.min);
                shift(&mut r.max);
            }
        }
        self.ground_level = level;
        self.validate()?;
        Ok(self)
    }
    pub fn to_ron(&self) -> Result<String, String> {
        self.validate()?;
        // The text is part of the authoritative snapshot/hash. RON's
        // default newline depends on the target OS; keep the established
        // Windows bytes on every platform (ADR-676).
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default().new_line("\r\n"))
            .map_err(|e| e.to_string())
    }
    pub fn from_ron(text: &str) -> Result<Self, String> {
        let r: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        r.validate()?;
        Ok(r)
    }
    /// Upper bound before occlusion and authored overlaps. This is also the
    /// allocation class of a restored world, independent of its live water.
    pub fn authored_water_cells(&self) -> u64 {
        self.blocks
            .iter()
            .filter(|b| b.material == crate::water::MATERIAL)
            .map(|b| {
                (0..3)
                    .map(|a| i64::from(b.max[a]) - i64::from(b.min[a]))
                    .map(|n| u64::try_from(n).unwrap_or(u64::MAX))
                    .fold(1_u64, u64::saturating_mul)
            })
            .fold(0_u64, u64::saturating_add)
    }

    pub fn validate(&self) -> Result<(), String> {
        let r = self;
        if r.unit_bodies.len() > 8 {
            return Err("at most eight authored unit bodies per range".into());
        }
        let volume = |body: &RangeBody| body.size.iter().map(|&n| usize::from(n)).product::<usize>();
        let mut slots = 0;
        for (&i, body) in &r.unit_bodies {
            if !r.units.get(i).is_some_and(|u| body.valid(u.kind)) {
                return Err(format!("invalid authored body for unit {i}"));
            }
            slots += volume(body);
        }
        if r.unit_body_refs.len() > MAX_RANGE_UNITS {
            return Err("too many authored body references".into());
        }
        for (&id, &source) in &r.unit_body_refs {
            let Some(template) = r.unit_bodies.get(&source) else {
                return Err(format!("missing body definition for unit {id}"));
            };
            if r.unit_bodies.contains_key(&id)
                || !r.units.get(id).is_some_and(|u| u.kind == r.units[source].kind)
            {
                return Err(format!("invalid authored body reference for unit {id}"));
            }
            // Keep the original worst-case live volume for eight 64³ grids.
            // A short reference must not turn a small file into 128 huge bodies.
            slots += volume(template);
            if slots > 8 * 64usize.pow(3) {
                return Err("authored instance volume exceeds the range budget".into());
            }
        }
        let size = r.size.map(|v| v as i32);
        // The side is a multiple of sixteen so that every allowed cell of
        // the planner divides it and chunks tile it whole; the ceiling is
        // what a dense volume of occupancy still fits in memory.
        if r.size
            .iter()
            .any(|v| !(128..=16384).contains(v) || v % 16 != 0)
            || !(16..=272).contains(&r.ground_level)
            || (r.ground_level - 16) % 16 != 0
            || r.ground_level >= size[1]
            || r.unit_resistance == 0
            || r.unit_resistance > 1_000_000
            || r.lab_devices.len() > crate::lab_tools::Tuning::stock().devices
            || (!r.laboratory && (!r.lab_devices.is_empty() || r.allow_overlap))
            || r.lab_devices.iter().any(|d| {
                d.turns > 3
                    || (0..3).any(|a| d.at[a] < 1 || d.at[a] >= size[a] - 1)
                    || (d.kind == crate::lab_tools::DeviceKind::Collector) != d.collector.is_some()
                    || d.collector.as_ref().is_some_and(|c| !c.valid(size))
            })
            || r.units.len() > MAX_RANGE_UNITS
            || r.rails.len() > crate::rail::MAX_RAIL_EDGES
            || r.rails.iter().any(|l| l.validate(r.size).is_err())
            || r.unit_yaws.len() > r.units.len()
            || r.unit_yaws.iter().any(|yaw| *yaw > 3)
            || r.units.iter().any(|u| !u.valid_loadout())
            || !(1..=100_000).contains(&r.auto_attack_range)
            || r.blocks.len() > MAX_RANGE_BLOCKS
            || r.initial_debris.len() > 128
            || r.initial_debris.iter().enumerate().any(|(i, b)| {
                ![2, 3, 5, 6].contains(&b.material)
                    || b.min[1] != r.ground_level
                    || (0..3).any(|a| {
                        b.min[a] <= 0
                            || b.max[a] >= size[a]
                            || b.max[a] <= b.min[a]
                            || b.max[a] - b.min[a] > 4
                    })
                    || r.initial_debris[..i].iter().any(|other| {
                        (0..3).all(|a| b.min[a] < other.max[a] && other.min[a] < b.max[a])
                    })
            })
            || r.mounds.len() > 16
            || r.mounds
                .iter()
                .any(|m| (0..3).any(|a| m.min[a] < 0 || m.max[a] > size[a] || m.min[a] >= m.max[a]))
            || !matches!(r.subsoil_material, 1 | 6)
            || r.strata.as_ref().is_some_and(|s| !s.valid())
            || (r.authored_surface && (r.heightfield.is_none() || r.procedural_relief))
            || r.canyons.len() > 8
            || r.canyons.iter().any(|c| {
                c.depth <= 0
                    || c.depth % 4 != 0
                    || i64::from(r.ground_level) - i64::from(c.depth) < 1
                    || !(16..=128).contains(&c.terrace)
                    || !(2..=32).contains(&c.points.len())
                    || c.points.iter().any(|p| {
                        !(16..=512).contains(&p[2])
                            || (0..2).any(|a| p[a] < 0 || p[a] >= size[a * 2])
                    })
                    || c.points.windows(2).any(|pair| pair[0][..2] == pair[1][..2])
            })
            || r.necks.len() > 8
            || r.necks.iter().any(|n| {
                !(2..=16).contains(&n.points.len())
                    || n.points.iter().any(|p| {
                        !(16..=512).contains(&p[2])
                            || (0..2).any(|a| p[a] < 0 || p[a] >= size[a * 2])
                    })
                    || n.points.windows(2).any(|pair| pair[0][..2] == pair[1][..2])
            })
            || r.canyon_ramps.len() > 8
            || r.canyon_ramps.iter().any(|ramp| {
                !(2..=16).contains(&ramp.points.len())
                    || ramp.points.iter().any(|p| {
                        !(16..=512).contains(&p[2])
                            || p[3] <= 0
                            || p[3] >= size[1]
                            || (0..2).any(|a| p[a] < 0 || p[a] >= size[a * 2])
                    })
                    || ramp.points.windows(2).any(|pair| pair[0][..2] == pair[1][..2])
            })
            || r.heightfield.as_ref().is_some_and(|f| {
                let cells = u64::from(f.size[0]) * u64::from(f.size[1]);
                (!matches!(f.cell, 16 | 32 | 64) && !(f.interpolated && (2..=64).contains(&f.cell)))
                    || cells == 0
                    || cells > if f.interpolated { MAX_PACKED_HEIGHT_SAMPLES } else { 1_000_000 }
                    || cells != f.heights.len() as u64
                    || cells != f.materials.len() as u64
                    || f.size.iter().enumerate().any(|(a, &n)| {
                        n == 0
                            || f.origin[a] < 0
                            || i64::from(f.origin[a]) + i64::from(n - 1) * i64::from(f.cell)
                                >= i64::from(size[a * 2])
                    })
                    || f.heights.iter().any(|&h| h <= 0 || h >= size[1] || (f.interpolated && h > 4095))
                    || f.materials.iter().any(|m| ![0, 6, 7, 8, 10].contains(m))
                    || !f.valid_relief(size)
            })
            || r.peaks.len() > 12
            || r.peaks.iter().any(|p| {
                !(16..=1024).contains(&p.slope)
                    || p.height < r.ground_level + 64
                    || p.height >= size[1]
                    || !(3..=32).contains(&p.outline.len())
                    || p.outline.iter().any(|v| {
                        (0..2).any(|a| v[a] < 0 || v[a] >= size[a * 2])
                    })
                    || p.outline.windows(2).any(|pair| pair[0] == pair[1])
                    || p.outline.iter().zip(p.outline.iter().cycle().skip(1)).fold(
                        0i128,
                        |area, (a, b)| area + i128::from(a[0]) * i128::from(b[1])
                            - i128::from(b[0]) * i128::from(a[1]),
                    ) == 0
            })
            || r.ridges.len() > 12
            || r.ridges.iter().any(|ridge| {
                !(128..=2048).contains(&ridge.width)
                    || !(2..=16).contains(&ridge.points.len())
                    || ridge.points.iter().any(|p| {
                        p[2] < r.ground_level + 64
                            || p[2] >= size[1]
                            || (0..2).any(|a| p[a] < 0 || p[a] >= size[a * 2])
                    })
                    || ridge
                        .points
                        .windows(2)
                        .any(|pair| pair[0][..2] == pair[1][..2])
            })
            || r.rock_mounds.len() > r.mounds.len()
            || r.rock_mounds.iter().enumerate().any(|(i, &m)| {
                usize::from(m) >= r.mounds.len() || r.rock_mounds[..i].contains(&m)
            })
            || r.forest_regions.as_ref().is_some_and(|regions| {
                regions.len() > 16
                    || regions.iter().any(|f| {
                        !(1..=100).contains(&f.density)
                            || (0..2).any(|a| {
                                f.min[a] < 0
                                    || f.max[a] > size[a * 2]
                                    || f.max[a] < f.min[a]
                                    || i64::from(f.max[a]) - i64::from(f.min[a]) < 56
                            })
                            || !f.habitat_valid()
                            || f.tree_height.is_some_and(|[lo, hi]| lo < 16 || lo > hi || hi > 70)
                    })
            })
            || r.roads.len() > 16
            || r.roads.iter().any(|road| {
                !(16..=96).contains(&road.width)
                    || !(2..=24).contains(&road.points.len())
                    || road
                        .points
                        .iter()
                        .any(|p| p[0] < 0 || p[0] >= size[0] || p[1] < 0 || p[1] >= size[2])
                    || road.points.windows(2).any(|pair| pair[0] == pair[1])
            })
            || r.power_milli.is_empty()
            || r.power_milli.len() > 8
            || r.power_milli.iter().any(|p| !(100..=4000).contains(p))
            || (r.target[0] <= 160 && !r.gun_point)
            || (0..3).any(|a| r.target[a] < 0 || r.target[a] >= size[a])
            || (0..2).any(|a| {
                r.clear_min[a] < 0
                    || r.clear_max[a] > size[a * 2]
                    || r.clear_min[a] >= r.clear_max[a]
            })
            || (r.blocks.iter().any(|b| b.material == crate::water::MATERIAL)
                && r.authored_water_cells() > crate::water::Tuning::stock().authoring_limit() as u64)
            || r.blocks.iter().any(|b| {
                ![0, 1, 2, 3, 4, 5, 6, 8, 10, 11, 12, 17, 18, 19].contains(&b.material)
                    || (0..3).any(|a| b.min[a] < 0 || b.max[a] > size[a] || b.min[a] >= b.max[a])
            })
            || std::iter::once(r.gun)
                .chain(r.units.iter().map(|u| u.at))
                .any(|at| {
                    at[0] < 32
                        || at[0] >= size[0] - 32
                        || at[1] < 0
                        || at[1] >= size[1]
                        || at[2] < 32
                        || at[2] >= size[2] - 32
                })
            || r.zones.len() > MAX_RANGE_ZONES
            || r.zones.iter().any(|z| {
                z.name.trim().is_empty()
                    || z.name.chars().count() > 48
                    || (0..2).any(|a| {
                        z.min[a] < 0
                            || z.max[a] > size[a * 2]
                            || z.min[a] >= z.max[a]
                            || z.max[a] - z.min[a] < 96
                    })
                    || !z.contains([z.spawn[0], z.spawn[2]], 32)
                    || !z.contains([z.target[0], z.target[2]], 0)
                    || z.level.is_some_and(|level| level <= 0 || level >= size[1])
                    || [z.spawn, z.target]
                        .iter()
                        .any(|p| p[1] < 0 || p[1] >= size[1])
                    || z.scenario.as_ref().is_some_and(|s| {
                        s.title.trim().is_empty()
                            || s.title.chars().count() > 48
                            || s.description.trim().is_empty()
                            || s.description.chars().count() > 160
                            || !r.power_milli.contains(&s.power_milli)
                            || !(1..=4).contains(&s.shots.len())
                            || s.shots.first() != Some(&z.target)
                            || s.shots.iter().any(|p| {
                                !z.contains([p[0], p[2]], 0) || p[1] < 0 || p[1] >= size[1]
                            })
                    })
            })
            || r.ready.as_ref().is_some_and(|ready| {
                (ready.commander_stock.max(ready.enemy_commander_stock.unwrap_or(0)) > 0 && (r.units.iter().all(|u| u.kind != RangeUnitKind::Commander)
                    || r.economy.as_ref().and_then(|e| e.kind(RangeUnitKind::Commander))
                        .is_none_or(|k| k.tank < ready.commander_stock.max(ready.enemy_commander_stock.unwrap_or(0)))))
                    || ready.tank_stock.iter().enumerate().any(|(i, stock)| {
                        r.units.get(stock.actor).is_none_or(|u| r.economy.as_ref()
                            .and_then(|e| e.kind(u.kind)).is_none_or(|k| k.tank < stock.amount))
                            || ready.tank_stock[..i].iter().any(|s| s.actor == stock.actor)
                    })
                    || ready.construction.len() > 8
                    || ready.construction.iter().any(|order| {
                        !matches!(
                            order.kind,
                            RangeUnitKind::TurretT1
                                | RangeUnitKind::KilFactoryT1
                                | RangeUnitKind::GrebenStorage
                        ) || !(1..=32).contains(&order.quota)
                            || (0..3).any(|a| order.at[a] < 0 || order.at[a] >= size[a])
                    })
                    || ready.production.iter().any(|order| {
                        order.actor >= r.units.len()
                            || r.economy.as_ref().is_none_or(|economy| {
                                !economy.produces(r.units[order.actor].kind, order.kind)
                            })
                    })
                    || (!ready.construction.is_empty() && r.economy.is_none())
            })
            || r.shields.len() > 8
            || r.shields.iter().any(|s| {
                !crate::shield::SHIELD_RADIUS.contains(&s.radius)
                    || (0..3).any(|a| s.at[a] < 0 || s.at[a] >= size[a])
            })
        {
            return Err("range layout exceeds supported bounds".into());
        }
        if let Some(c) = &r.course {
            if c.patrols
                .iter()
                .enumerate()
                .any(|(i, p)| c.patrols[..i].iter().any(|q| q.unit == p.unit))
                || c.ramps.len() > 32
                || c.patrols.len() > 8
                || !(1..=100).contains(&c.tank_speed)
                || !(1..=100).contains(&c.walker_speed)
                || !(1..=8).contains(&c.step_height)
                || !(1..=16).contains(&c.walker_step_height)
                || !(50..=99).contains(&c.walker_terrain_tilt_pct)
                || !(50..=99).contains(&c.tank_terrain_tilt_pct)
                || !(1..=100).contains(&c.tank_terrain_approach_pct)
                || !(1..=100).contains(&c.walker_terrain_approach_pct)
                || !(1..=16).contains(&c.arrival)
                || c.reload_ticks > 1800
                || c.replan_ticks == 0
                || c.replan_ticks > 1800
                || !(1..=99).contains(&c.turn_alignment_pct)
                || (0..2).any(|a| c.min[a] < 0 || c.max[a] > size[a * 2] || c.min[a] >= c.max[a])
                || c.patrols.iter().any(|p| {
                    p.unit >= r.units.len()
                        || p.points.len() < 2
                        || p.points.len() > 32
                        || p.points.iter().any(|p| {
                            (0..2).any(|a| p[a] < c.min[a] + 32 || p[a] >= c.max[a] - 32)
                                && !r.zones.iter().any(|z| z.contains(*p, 32))
                        })
                })
                || c.ramps.iter().any(|b| {
                    ![0, 2].contains(&b.axis)
                        || (0..3)
                            .any(|a| b.min[a] < 0 || b.max[a] > size[a] || b.min[a] >= b.max[a])
                })
            {
                return Err("course exceeds supported bounds".into());
            }
        }
        if let Some(seed) = &r.colony {
            seed.validate(r)?;
        }
        if let Some(contest) = &r.frontier {
            contest.validate(r)?;
        }
        if let Some(mission) = &r.expedition {
            mission.validate(r)?;
        }
        if let Some(e) = &r.economy {
            e.validate()?;
        }
        if r.rails.len() > crate::rail::MAX_RAIL_EDGES {
            return Err("too many authored rail lines".into());
        }
        for line in &r.rails {
            line.validate(r.size)?;
        }
        if r.rail_crossings.len() > crate::rail::MAX_RAIL_EDGES {
            return Err("too many authored rail crossings".into());
        }
        for c in &r.rail_crossings {
            if usize::from(c.edge) >= crate::rail::MAX_RAIL_EDGES || c.s < 0 {
                return Err("invalid authored rail crossing coordinates".into());
            }
        }
        if r.rail_trains.len() > crate::rail::MAX_TRAINS {
            return Err("too many authored rail trains".into());
        }
        let mut total_train_cars = 0usize;
        let mut seen_mount_units = std::collections::BTreeSet::new();
        for train in &r.rail_trains {
            train.validate(&r.units)?;
            total_train_cars = total_train_cars.saturating_add(train.cars.len());
            for m in &train.mounts {
                if !seen_mount_units.insert(m.unit_index) {
                    return Err("duplicate mounted unit across rail trains".into());
                }
            }
        }
        if r.units.len().saturating_add(total_train_cars) > MAX_RANGE_UNITS {
            return Err("authored units + rail train cars exceed MAX_RANGE_UNITS".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn studio_rotating_templates_require_consistent_chassis_and_mounts() {
        use RangeUnitKind::*;
        for kind in [Meridian, Iris, Fumarole] {
            let def = kind.studio_blueprint().unwrap();
            assert!(def.valid(kind));
            for other in [Meridian, Iris, Fumarole] {
                assert_eq!(def.valid(other), other == kind);
            }
            for bad in [None, Some(0), Some(def.size[1]), Some(def.barrel.unwrap().0[1] + 1)] {
                assert!(!RangeBody { rotating_at: bad, ..def.clone() }.valid(kind));
            }
            assert!(!RangeBody { mobility: None, ..def.clone() }.valid(kind));
            assert!(!RangeBody { barrel: None, ..def.clone() }.valid(kind));
            assert!(!RangeBody { micro: "0000001111".into(), ..def.clone() }.valid(kind));
            assert!(!RangeBody { cuts: "000001".into(), ..def }.valid(kind));
        }
    }

    #[test]
    fn studio_body_references_survive_removing_a_copy_and_promoting_the_owner() {
        let mut r = RangeLayout::from_ron(include_str!(
            "../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        assert!(!r.to_ron().unwrap().contains("unit_body_refs"));
        let original = r.unit_bodies[&0].clone();
        for i in 1..5 {
            r.units.push(r.units[0].clone());
            r.unit_body_refs.insert(i, 0);
        }
        let mut r = RangeLayout::from_ron(&r.to_ron().unwrap()).unwrap();
        for id in [2,0,0,1] {
            r.units.remove(id);
            r.remove_unit_body(id);
            assert_eq!(r.unit_bodies.len(),1);
            assert_eq!(r.unit_body_refs.len()+1,r.units.len());
            assert!((0..r.units.len()).all(|i| r.unit_body(i)==Some(&original)));
            r.validate().unwrap();
        }
        assert!(!r.to_ron().unwrap().contains("unit_body_refs"));
        r.clear_unit_bodies();
        assert!(r.unit_body(0).is_none());
    }

    #[test]
    fn studio_body_references_require_direct_compatible_and_bounded_sources() {
        let mut r = RangeLayout::from_ron(include_str!(
            "../../../data/asset-studio/meridian/scene.ron"
        )).unwrap();
        r.units.resize(3,r.units[0].clone());
        for refs in [[(1,2),(2,1)],[(1,0),(2,1)],[(0,0),(2,0)],[(1,3),(2,0)],[(3,0),(2,0)]] {
            r.unit_body_refs = refs.into_iter().collect();
            assert!(r.validate().is_err());
        }
        r.unit_body_refs = [(1,0),(2,0)].into_iter().collect();
        r.units[1].kind=RangeUnitKind::Base;
        assert!(r.validate().is_err());
        r.units[1].kind=RangeUnitKind::Tank;
        r.validate().unwrap();
        r.units.resize(MAX_RANGE_UNITS, r.units[0].clone());
        r.unit_body_refs=(1..MAX_RANGE_UNITS).map(|i|(i,0)).collect();
        assert!(r.validate().unwrap_err().contains("instance volume"));
    }

    #[test]
    fn polypore_absence_keeps_legacy_ron_bytes() {
        // This mirrors the exact subset emitted by an unmarked raster body
        // before the optional field existed. Compare the same CRLF printer
        // used for RangeLayout in snapshots, including order and commas.
        #[derive(serde::Serialize)]
        #[serde(rename = "RangeBody")]
        struct Legacy {
            size: [u8; 3],
            core_size: u8,
            cell_mm: Option<u16>,
            voxels: Option<String>,
        }
        let config = || ron::ser::PrettyConfig::default().new_line("\r\n");
        let legacy = Legacy {
            size: [5, 1, 1], core_size: 1, cell_mm: Some(200),
            voxels: Some("f1b1817152".into()),
        };
        let text = ron::ser::to_string_pretty(&legacy, config()).unwrap();
        let mut body: RangeBody = ron::from_str(&text).unwrap();
        assert_eq!(body.surface, None);
        assert!(body.valid(RangeUnitKind::Base));
        assert_eq!(ron::ser::to_string_pretty(&body, config()).unwrap().as_bytes(), text.as_bytes());
        body.surface = Some(StudioSurface::Polypore);
        assert!(body.valid(RangeUnitKind::Base));
        let marked = ron::ser::to_string_pretty(&body, config()).unwrap();
        assert!(marked.contains("surface: Some(Polypore)"));
        assert_eq!(ron::from_str::<RangeBody>(&marked).unwrap(), body);
        assert!(!body.valid_surface(RangeUnitKind::Tank));
        body.micro = "0000001111".into();
        assert!(!body.valid(RangeUnitKind::Base));
        body.micro.clear();
        body.voxels = Some("f1b1811152".into());
        assert!(!body.valid(RangeUnitKind::Base));
        body.surface = None;
        assert!(body.valid(RangeUnitKind::Base));
    }

    #[test]
    fn polypore_map_selection_survives_both_seats_and_legacy_round_trip() {
        use crate::range_frontier::{living_veins, Faction::{Mycelium, Terrans}};
        for (player, rival) in [(Mycelium, Terrans), (Terrans, Mycelium)] {
            let mut layout = living_veins(player, rival).unwrap();
            assert_eq!(layout.unit_body(0).unwrap().surface, Some(StudioSurface::Polypore));
            let marked = layout.to_ron().unwrap();
            assert_eq!(RangeLayout::from_ron(&marked).unwrap(), layout);
            layout.unit_bodies.get_mut(&0).unwrap().surface = None;
            let legacy = layout.to_ron().unwrap();
            let stripped: String = marked.split_inclusive('\n')
                .filter(|line| line.trim() != "surface: Some(Polypore),")
                .collect();
            assert_eq!(stripped.as_bytes(), legacy.as_bytes());
            assert_eq!(RangeLayout::from_ron(&legacy).unwrap().to_ron().unwrap(), legacy);
        }
    }

    #[test]
    fn raster_body_validates_volume_size_and_codes() {
        let mut body = RangeBody {
            assembly: None,
            size: [90, 1, 1],
            core_size: 1,
            cell_mm: Some(100),
            parts: Vec::new(),
            voxels: Some("82".repeat(90)),
            micro: String::new(),
            cuts: String::new(),
            mobility: None,
            rotating_at: None,
            barrel: None,
            fuel: None,
            surface: None,
        };
        assert!(body.valid(RangeUnitKind::Base));
        assert_eq!(body.voxel_codes().next(), Some(Some(0x82)));
        body.micro = "000000888e0005912345".into();
        assert!(body.valid(RangeUnitKind::Base));
        body.micro = "000001111f".into();
        assert!(body.valid(RangeUnitKind::Base));
        assert_eq!(RangeBody::micro_tiles(&body.micro).next(), Some(Some((0, 1, [1, 1, 1, 15]))));
        for bad in ["0", "0000061111", "0000010000", "000001111g", "0005a11111", "00000011110000011111"] {
            body.micro = bad.into();
            assert!(!body.valid(RangeUnitKind::Base), "{bad}");
        }
        body.micro.clear();
        body.voxels.as_mut().unwrap().replace_range(..2, "f1");
        assert!(body.valid(RangeUnitKind::Base));
        assert_eq!(body.voxel_codes().next(), Some(Some(0xf1)));
        body.voxels.as_mut().unwrap().replace_range(..2, "f6");
        assert!(!body.valid(RangeUnitKind::Base));
        body.voxels = Some("82".repeat(89));
        assert!(!body.valid(RangeUnitKind::Base));
    }

    #[test]
    fn baked_heightfield_interpolates_at_world_cell_resolution() {
        let field: super::RangeHeightfield = ron::from_str(
            r#"(origin:(100,200),cell:10,size:(2,2),packed:"0646078708c80a0a")"#,
        ).unwrap();
        assert_eq!(field.height(105, 205), Some(100));
        assert_eq!(field.height(106, 205), Some(102));
        assert_eq!(field.height(110, 210), Some(130));
        assert_eq!(field.height(119, 219), Some(160));
        assert_eq!(field.height(99, 210), None);
        assert_eq!(field.material(110, 210), Some(10));
        assert_eq!(ron::from_str::<super::RangeHeightfield>(&ron::to_string(&field).unwrap()).unwrap(), field);
        assert!(ron::from_str::<super::RangeHeightfield>(
            r#"(origin:(0,0),cell:10,size:(2,2),packed:"abcdef")"#,
        ).is_err());
    }

    use super::*;
    #[test]
    fn rounded_mounds_are_bounded_symmetric_and_old_layouts_omit_them() {
        let old = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        assert!(old.mounds.is_empty());
        assert!(old.procedural_relief);
        assert!(old.forest_regions.is_none());
        assert!(!old.to_ron().unwrap().contains("mounds"));
        assert!(!old.to_ron().unwrap().contains("procedural_relief"));
        assert!(!old.to_ron().unwrap().contains("forest_regions"));
        let m = RangeMound {
            min: [0, 16, 0],
            max: [16384, 192, 16384],
        };
        assert_eq!(m.height(8192, 8192), Some(192));
        assert_eq!(m.height(0, 8192), Some(16));
        assert_eq!(m.height(-1, 8192), None);
        assert_eq!(m.height(16384, 8192), None);
        for x in (1..8192).step_by(31) {
            assert_eq!(m.height(x, 8192), m.height(16384 - x, 8192));
            assert_eq!(m.height(8192, x), m.height(x, 8192));
        }
        let mut layout = old;
        layout.mounds = vec![RangeMound {
            min: [80, 16, 80],
            max: [400, 120, 400],
        }];
        assert_eq!(
            RangeLayout::from_ron(&layout.to_ron().unwrap()).unwrap(),
            layout
        );
        layout.mounds[0].max[1] = layout.size[1] as i32 + 1;
        assert!(layout.validate().is_err());
        layout.mounds[0].max[1] = 120;
        layout.mounds[0].max[0] = layout.mounds[0].min[0];
        assert!(layout.validate().is_err());
        layout.mounds = vec![m; 17];
        assert!(layout.validate().is_err());
    }

    #[test]
    fn authored_forest_regions_and_rock_mounds_are_bounded_and_roundtrip() {
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        layout.mounds = vec![RangeMound { min: [80, 16, 80], max: [400, 120, 400] }];
        layout.rock_mounds = vec![0];
        let forest = RangeForest {
            min: [64, 96],
            max: [320, 352],
            density: 45,
            fade_at_edge: false,
            habitat: String::new(),
            tree_height: None,
        };
        assert!(forest.contains(192, 224));
        assert!(!forest.contains(64, 96));
        layout.forest_regions = Some(vec![forest]);
        assert_eq!(RangeLayout::from_ron(&layout.to_ron().unwrap()).unwrap(), layout);
        layout.rock_mounds.push(0);
        assert!(layout.validate().is_err());
        layout.rock_mounds.pop();
        layout.forest_regions.as_mut().unwrap()[0].density = 0;
        assert!(layout.validate().is_err());
        layout.forest_regions.as_mut().unwrap()[0].density = 45;
        layout.forest_regions.as_mut().unwrap()[0].max[0] = i32::MIN;
        assert!(layout.validate().is_err());
    }

    #[test]
    fn canopy_mask_is_optional_world_aligned_and_validated() {
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        let mut patch = RangeForest {
            min: [83, 83],
            max: [168, 168],
            density: 100,
            fade_at_edge: false,
            habitat: String::new(),
            tree_height: None,
        };
        assert!(!ron::to_string(&patch).unwrap().contains("habitat"));
        assert!(!ron::to_string(&patch).unwrap().contains("tree_height"));
        assert_eq!(patch.height(17 << 13), 36);
        assert_eq!(patch.height(18 << 13), 19);
        assert!(patch.admits(119, 124, 99));
        patch.tree_height = Some([34, 62]);
        let mut taller = patch.clone();
        taller.tree_height = Some([67, 67]);
        let stands = [patch.clone(), taller];
        assert_eq!(RangeForest::height_at(&stands, 119, 124, 28 << 13), Some(62));
        assert_eq!(RangeForest::height_at(&stands, 119, 124, 29 << 13), Some(34));
        assert_eq!(RangeForest::height_at(&stands, 81, 124, 99), None);
        // Covers cells 2..=5, with a clearing at col 4 and row 4.
        patch.habitat = "fffffffff70fffff".into();
        assert!(patch.admits(111, 124, 46));
        assert!(!patch.admits(111, 124, 47));
        assert!(!patch.admits(112, 124, 0));
        patch.fade_at_edge = true;
        assert!(!patch.admits(119, 124, 0));
        assert!(patch.admits(146, 124, 0));
        layout.forest_regions = Some(vec![patch]);
        assert_eq!(RangeLayout::from_ron(&layout.to_ron().unwrap()).unwrap(), layout);
        for invalid in [[14, 53], [44, 37], [35, 71]] {
            layout.forest_regions.as_mut().unwrap()[0].tree_height = Some(invalid);
            assert!(layout.validate().is_err());
        }
        layout.forest_regions.as_mut().unwrap()[0].tree_height = None;
        for invalid in ["fff", "fffffffZffffffff", "fffffffffffffffff"] {
            layout.forest_regions.as_mut().unwrap()[0].habitat = invalid.into();
            assert!(layout.validate().is_err());
        }
    }

    #[test]
    fn canyons_have_variable_terraces_and_peaks_have_jagged_bounded_relief() {
        let canyon = RangeCanyon {
            depth: 240,
            terrace: 64,
            seed: 42,
            points: vec![[1000, 1000, 200], [1200, 1000, 300]],
        };
        let (c_lo, c_hi) = canyon.bounds();
        assert_eq!(c_lo, [1000 - (200 + 64 * 3 + 24), 1000 - (300 + 64 * 3 + 24)]);
        assert_eq!(c_hi, [1200 + (300 + 64 * 3 + 24) + 1, 1000 + (300 + 64 * 3 + 24) + 1]);
        assert_eq!(canyon.floor(1000, 1000, 256), Some(16));
        assert!((60..=92).contains(&canyon.floor(1000, 1264, 256).unwrap()));
        assert!((124..=148).contains(&canyon.floor(1000, 1328, 256).unwrap()));
        assert!((184..=208).contains(&canyon.floor(1000, 1392, 256).unwrap()));
        assert_eq!(canyon.floor(1000, 1457, 256), None);
        let peak = RangePeak {
            outline: vec![[0, 0], [500, 0], [500, 400], [250, 600], [0, 400]],
            height: 800,
            slope: 100,
            seed: 42,
        };
        let inside = peak.height(250, 250, 256).unwrap();
        assert!(inside > 256 && inside <= 800);
        assert_eq!(inside, peak.height(250, 250, 256).unwrap());
        assert_eq!(peak.height(0, 100, 256), Some(256));
        assert_eq!(peak.height(900, 900, 256), None);
        let neck = RangeNeck { points: vec![[1000, 1000, 80], [1200, 1000, 60]] };
        assert!(neck.contains(1100, 1060));
        assert!(!neck.contains(1100, 1100));
        let ramp = RangeCanyonRamp {
            points: vec![[1000, 1000, 80, 256], [2000, 1000, 80, 16]],
        };
        assert_eq!(ramp.height(1000, 1000), Some(256));
        assert_eq!(ramp.height(1500, 1000), Some(136));
        assert_eq!(ramp.height(1500, 1081), None);
        let ridge = RangeRidge {
            points: vec![[1000, 1000, 640], [1600, 1200, 960]],
            width: 320,
            seed: 91,
        };
        let spine = ridge.height(1200, 1067, 256).unwrap();
        assert!(spine > 256 && spine <= 960);
        assert_eq!(spine, ridge.height(1200, 1067, 256).unwrap());
        assert!(
            ridge.height(1600, 1200, 256).unwrap()
                > ridge.height(1000, 1000, 256).unwrap()
        );
        assert_eq!(ridge.height(500, 500, 256), None);
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-cover.ron")).unwrap();
        layout.size = [10000, 1024, 10000];
        layout.ground_level = 256;
        layout.subsoil_material = 6;
        layout.canyons = vec![canyon];
        layout.peaks = vec![peak];
        layout.ridges = vec![ridge];
        layout.necks = vec![neck];
        layout.canyon_ramps = vec![ramp];
        assert_eq!(RangeLayout::from_ron(&layout.to_ron().unwrap()).unwrap(), layout);
        let raised = layout.clone().with_ground_level(272).unwrap();
        assert_eq!(raised.peaks[0].height, 816);
        assert_eq!(raised.ridges[0].points[0][2], 656);
        assert_eq!(raised.ridges[0].points[1][2], 976);
        assert_eq!(raised.canyon_ramps[0].points[0][3], 272);
        assert_eq!(raised.canyon_ramps[0].points[1][3], 32);
        assert_eq!(raised.with_ground_level(256).unwrap(), layout);
    }

    #[test]
    fn crawler_field_debris_survives_scene_roundtrip_and_ground_translation() {
        let original =
            RangeLayout::from_ron(include_str!("../../../data/range-crawler-field.ron")).unwrap();
        assert!(!original.initial_debris.is_empty());
        assert_eq!(
            RangeLayout::from_ron(&original.to_ron().unwrap()).unwrap(),
            original
        );
        let shifted = original.clone().with_ground_level(80).unwrap();
        assert_eq!(
            shifted.initial_debris[0].min[1],
            original.initial_debris[0].min[1] + 64
        );
        assert_eq!(shifted.with_ground_level(16).unwrap(), original);
        let mut invalid = original.clone();
        invalid
            .initial_debris
            .push(invalid.initial_debris[0].clone());
        assert!(
            invalid.validate().is_err(),
            "overlapping fragments must be rejected"
        );
        invalid = original;
        invalid.initial_debris[0].max[0] += 1;
        assert!(
            invalid.validate().is_err(),
            "oversized fragment must be rejected"
        );
    }

    #[test]
    fn snapshot_layout_text_is_canonical_across_input_line_endings() {
        let source = include_str!("../../../data/range-km.ron").replace("\r\n", "\n");
        let lf = RangeLayout::from_ron(&source).unwrap().to_ron().unwrap();
        let crlf = RangeLayout::from_ron(&source.replace('\n', "\r\n"))
            .unwrap()
            .to_ron()
            .unwrap();
        assert_eq!(lf, crlf);
        assert!(lf.contains("\r\n"));
        assert!(!lf.replace("\r\n", "").contains('\n'));
        assert_eq!(RangeLayout::from_ron(&lf).unwrap().to_ron().unwrap(), lf);
    }
    #[test]
    fn stock_scenarios_are_bounded_sequences_in_their_sectors() {
        let layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        assert_eq!(
            layout.zones.iter().filter(|z| z.scenario.is_some()).count(),
            7
        );
        assert!(layout.zones[9].scenario.as_ref().unwrap().patrols);
        assert_eq!(layout.zones[11].scenario.as_ref().unwrap().shots.len(), 2);
        assert_eq!(layout.zones[12].scenario.as_ref().unwrap().shots.len(), 2);
        let mut invalid = layout.clone();
        invalid.zones[0].scenario.as_mut().unwrap().shots[0][0] += 1;
        assert!(invalid.validate().is_err());
        invalid = layout;
        invalid.zones[2]
            .scenario
            .as_mut()
            .unwrap()
            .shots
            .push([i32::MAX, 0, 0]);
        assert!(invalid.validate().is_err());
    }
    #[test]
    fn older_course_defaults_keep_the_walkers_original_limits() {
        let old = include_str!("../../../data/range-cover.ron")
            .replace("walker_step_height: 8,", "")
            .replace("walker_terrain_tilt_pct: 70,", "")
            .replace("tank_terrain_tilt_pct: 88,", "")
            .replace("tank_terrain_approach_pct: 70,", "")
            .replace("walker_terrain_approach_pct: 90,", "");
        let course = RangeLayout::from_ron(&old).unwrap().course.unwrap();
        assert_eq!(course.walker_step_height, 4);
        assert_eq!(course.walker_terrain_tilt_pct, 84);
        assert_eq!(course.tank_terrain_tilt_pct, 91);
        assert_eq!(course.tank_terrain_approach_pct, 60);
        assert_eq!(course.walker_terrain_approach_pct, 50);
    }
    #[test]
    fn sector_bounds_and_catalog_limits_are_rejected_without_overflow() {
        let good = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        for (lo, hi) in [(i32::MAX, i32::MIN), (-1, 100), (100, 101), (100, 20000)] {
            let mut r = good.clone();
            r.zones[0].min[0] = lo;
            r.zones[0].max[0] = hi;
            assert!(r.validate().is_err());
        }
        let mut r = good.clone();
        r.zones = vec![r.zones[0].clone(); MAX_RANGE_ZONES + 1];
        assert!(r.validate().is_err());
        r = good.clone();
        r.blocks = vec![r.blocks[0].clone(); MAX_RANGE_BLOCKS + 1];
        assert!(r.validate().is_err());
        // Sixteen machines a side pair may place; a seventeenth is refused
        // by the catalogue before any placement is checked (ADR-466).
        r = good;
        r.units = vec![r.units[0].clone(); MAX_RANGE_UNITS];
        assert!(r.validate().is_ok());
        r.units.push(r.units[0].clone());
        assert!(r.validate().is_err());
    }
}

#[cfg(test)]
mod subsoil_tests {
    use super::*;
    #[test]
    fn complete_catalogue_translation_is_reversible_and_survives_editor_save() {
        let stock = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        let deep = stock.clone().with_ground_level(80).unwrap();
        assert_eq!(deep.size[1], stock.size[1] + 64);
        assert_eq!(deep.gun[1], stock.gun[1] + 64);
        assert_eq!(
            deep.zones[0].scenario.as_ref().unwrap().shots[0][1],
            stock.zones[0].scenario.as_ref().unwrap().shots[0][1] + 64
        );
        assert_eq!(
            deep,
            RangeLayout::from_ron(&deep.to_ron().unwrap()).unwrap()
        );
        assert_eq!(stock, deep.with_ground_level(16).unwrap());
        assert!(!stock.to_ron().unwrap().contains("ground_level"));
        assert!(stock.clone().with_ground_level(81).is_err());
    }
}

#[cfg(test)]
mod ready_translation_tests {
    use super::*;
    #[test]
    fn construction_orders_follow_the_translated_terrain() {
        let mut layout = RangeLayout::from_ron(include_str!("../../../data/range-km.ron")).unwrap();
        layout.economy = Some(crate::range_economy::RangeEconomy::stock());
        layout.ready = Some(RangeReady {
            construction: vec![RangeConstructionOrder {
                kind: RangeUnitKind::TurretT1,
                at: [400, 16, 400],
                quota: 1,
            }],
            ..Default::default()
        });
        let shifted = layout.clone().with_ground_level(80).unwrap();
        assert_eq!(
            shifted.ready.as_ref().unwrap().construction[0].at,
            [400, 80, 400]
        );
        assert_eq!(shifted.with_ground_level(16).unwrap(), layout);
    }
}
