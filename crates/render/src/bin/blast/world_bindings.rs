//! Bind the post-menu layout to the published toroidal window, never to unit indices.
use super::*;
use render::gas::distant;
use render::world_props::{
    damage::{Bounds, CAP, DIRECTORY, Mask},
    instances::{PineVariation, grove_variation, pine_lod, pine_lod_xz_boost, pine_variation, wind},
    pack,
};
use std::collections::{BTreeMap, BTreeSet};

#[path = "world_bindings/stone.rs"]
pub(super) mod stone;
#[path = "world_bindings/fracture.rs"]
mod fracture;
#[path = "world_bindings/forest_detail.rs"]
mod forest_detail;
#[path = "world_bindings/forest_motion.rs"]
mod forest_motion;
#[path = "world_bindings/needle_light.rs"]
mod needle_light;
#[path = "world_bindings/studio_trees.rs"]
mod studio_trees;
#[path = "world_bindings/tree_preview.rs"]
pub(super) mod tree_preview;

const TILE_CELLS: i32 = 64;
const TILE_GRID: usize = 20;
const TILE_WORDS: usize = (TILE_GRID * TILE_GRID + 63) / 64;
const MAX_PROPS: usize = 8192;
pub(super) const MAX_VILLAGE_LIGHTS: usize = 8;
const VILLAGE_LIGHT_DEDUP_DIST: f32 = 25.0;
const VILLAGE_LIGHT_COLOR: Color = Color::srgb(1.0, 0.70, 0.34);

#[derive(Resource)]
pub(super) struct Recipes {
    maps: Vec<pack::Kit>,
    shapes: Vec<u8>,
}

impl Recipes {
    pub fn load(path: Option<std::path::PathBuf>, sim: &BlastRange) -> Self {
        let mut maps: Vec<pack::Kit> = pack::MAPS
            .iter()
            .filter_map(|b| serde_json::from_slice(b).ok())
            .collect();
        let mut shapes = pack::SHAPES.to_vec();
        if let Some(path) = path {
            match Self::try_load_external(&path, sim) {
                Ok((kit, ext_shapes)) => {
                    maps.insert(0, kit);
                    shapes = ext_shapes;
                }
                Err(err) => {
                    eprintln!("world-kit {}: {err}", path.display());
                    tree_preview::reject_invalid_kit();
                }
            }
        }
        tree_preview::confirm(&maps, &shapes, sim);
        Self { maps, shapes }
    }

    pub(super) fn try_load_external(
        path: &std::path::Path,
        sim: &BlastRange,
    ) -> Result<(pack::Kit, Vec<u8>), String> {
        let folder = path
            .parent()
            .ok_or_else(|| "missing world-kit parent directory".to_string())?;
        let raw_manifest =
            std::fs::read(path).map_err(|e| format!("failed to read manifest: {e}"))?;
        let manifest: serde_json::Value = serde_json::from_slice(&raw_manifest)
            .map_err(|e| format!("invalid manifest JSON: {e}"))?;
        if manifest["schema"] != "world-kit/1" {
            return Err("expected schema world-kit/1".into());
        }
        if manifest["world_mm"] != 100 {
            return Err("expected world_mm = 100".into());
        }
        let stride = manifest["vertex_stride"].as_u64().unwrap_or(0);
        if stride != 28 && stride != 36 {
            return Err(format!("unsupported vertex_stride {stride}"));
        }
        let verified = |name: &str| -> Result<Vec<u8>, String> {
            let bytes = std::fs::read(folder.join(name))
                .map_err(|e| format!("missing world-kit part {name}: {e}"))?;
            let digest = laboratory::replay_digest::sha256(&bytes);
            let hex = digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            let expected = manifest["sha256"][name]
                .as_str()
                .ok_or_else(|| format!("missing sha256 entry for {name}"))?;
            if expected != hex {
                return Err(format!("checksum mismatch for {name}"));
            }
            Ok(bytes)
        };
        let kit: pack::Kit = serde_json::from_slice(&verified("owners.bin")?)
            .map_err(|e| format!("invalid owners.bin: {e}"))?;
        let shapes = verified("mesh.bin")?;
        let lib = pack::decode(&shapes).ok_or_else(|| "invalid world-kit mesh.bin".to_string())?;
        for (name, entry) in &lib {
            if reserved_profile(name) && (!shapes.starts_with(b"WKM3") || !profile_mesh(name, entry)) {
                return Err(format!("invalid physical module {name}"));
            }
        }
        let Some(map) = sim.layout.as_ref() else {
            return Err("world-kit requires an active scene layout".into());
        };
        if !matches_map(&kit, map) {
            return Err("world-kit owners do not match active scene blocks".into());
        }
        if !kit
            .kinds
            .iter()
            .all(|k| k.is_empty() || lib.contains_key(k))
        {
            return Err("world-kit references unknown mesh kind".into());
        }
        if ![
            "pine", "pine_mid", "pine_far", "grass", "boulder", "shrub", "frame",
        ]
        .iter()
        .all(|n| lib.contains_key(*n))
        {
            return Err("world-kit missing required nature/structural meshes".into());
        }
        // Print a positive receipt only after checking the manifest, external
        // parts, the active layout and their required mesh bindings.
        let digest = laboratory::replay_digest::sha256(&raw_manifest)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        println!("WORLD_KIT loaded manifest_sha256={digest}");
        Ok((kit, shapes))
    }
}

fn parse_cameras(text: &str, fov: f32) -> Option<Vec<[f32; 8]>> {
    let parse = |point: &str| {
        let mut values: Vec<f32> = point.split(',').map(str::parse).collect::<Result<_, _>>().ok()?;
        if values.len() == 7 {
            values.push(fov);
        }
        let mut values: [f32; 8] = values.try_into().ok()?;
        let dir = Vec3::from_slice(&values) - Vec3::from_slice(&values[3..]);
        if !values.iter().all(|n| n.is_finite())
            || dir.cross(Vec3::Y).length() <= 0.01
            || values[6] < 0.0
        {
            return None;
        }
        // The entire orthographic near plane must clear the plane through
        // the aim point. Pull back on the optical axis, so centring, scale,
        // shadow cascade signs and the target stay intact. Oblique survey
        // views otherwise show a black section through the soil at the foot.
        if values[6] > 0. && dir.y > 0. {
            let up_y = dir.xz().length() / dir.length();
            let clearance = values[6] * 0.5 * up_y + 24.;
            if clearance > dir.y {
                let delta = dir * (clearance / dir.y - 1.);
                // Leave headroom for the far plane on nearly level views.
                let shifted = Vec3::from_slice(&values)
                    + delta.clamp_length_max((18000. - dir.length()).max(0.));
                if !shifted.is_finite() {
                    return None;
                }
                values[..3].copy_from_slice(&shifted.to_array());
            }
        }
        values[7] = values[7].clamp(20.,90.);
        Some(values)
    };
    text.split('|').map(parse).collect()
}

fn witnesses() -> &'static [[f32; 8]] {
    static CAMERAS: std::sync::OnceLock<Vec<[f32; 8]>> = std::sync::OnceLock::new();
    CAMERAS.get_or_init(|| {
        let fov = std::env::var("RTS_VOX_WORLD_FOV")
            .ok().and_then(|s| s.parse::<f32>().ok())
            .filter(|f| f.is_finite()).unwrap_or(75.0);
        std::env::var("RTS_VOX_WORLD_CAMERA")
            .ok().and_then(|s| parse_cameras(&s, fov)).unwrap_or_default()
    })
}

pub(super) fn camera_count() -> usize {
    witnesses().len()
}

pub(super) fn fixed_camera() -> bool {
    witnesses().windows(2).all(|pair| pair[0] == pair[1])
}

pub(super) fn profile_camera() -> Option<[f32; 8]> {
    witnesses().first().copied()
}

/// Gallery views settle independently. For a continuity test, warm up only
/// the first view and then take consecutive native frames as the eye moves.
fn camera_interval() -> Option<usize> {
    static STEP: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *STEP.get_or_init(|| {
        std::env::var("RTS_VOX_WORLD_INTERVAL")
            .ok().and_then(|v| v.parse().ok()).filter(|v| (1..=240).contains(v))
    })
}

pub(super) fn settle_camera(index: usize) -> bool {
    index == 0 || camera_interval().is_none()
}

pub(super) fn camera_delay(index: usize) -> usize {
    match camera_interval() {
        Some(_) if index == 0 => 32,
        Some(n) => n,
        None => 12,
    }
}

pub(super) fn witness(
    transform: &mut Transform,
    projection: &mut Projection,
    aspect: f32,
    index: usize,
) -> bool {
    let cameras = witnesses();
    let Some(c) = cameras.get(index).or_else(|| cameras.last()) else {
        return false;
    };
    *transform = Transform::from_translation(Vec3::from_slice(c))
        .looking_at(Vec3::from_slice(&c[3..]), Vec3::Y);
    *projection = if c[6] == 0. {
        Projection::Perspective(PerspectiveProjection {
            fov: c[7].to_radians(),
            aspect_ratio: aspect,
            near: 0.15,
            far: 20000.,
            ..default()
        })
    } else {
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: c[6],
            },
            near: 1.,
            far: 20000.,
            ..OrthographicProjection::default_3d()
        })
    };
    true
}

const fn allowed_owner_material(m: i32) -> bool {
    matches!(m, 2..=6 | 8 | 10..=12)
}

fn reserved_profile(name: &str) -> bool {
    name.starts_with("crag_") || name.starts_with("shore_")
        || name.starts_with("arc_") || name.starts_with("fab_")
}

fn owner_profile(name: &str) -> Option<(u16, render::world_props::surface::SurfaceKind)> {
    use render::world_props::surface::SurfaceKind;
    let (profile, "0" | "1" | "2" | "3") = name.rsplit_once("_q")? else { return None };
    Some(match profile {
        "crag_bed" | "crag_blade" | "crag_cap" | "crag_chip" => (6, SurfaceKind::RockGranite),
        "shore_strand" | "shore_drift" | "shore_shoal" | "shore_berm" => (10, SurfaceKind::Stucco),
        "shore_arm" | "shore_crown" | "shore_spall" => (2, SurfaceKind::ConcretePad),
        "shore_bollard" | "shore_rim" | "shore_girder" => (3, SurfaceKind::MetalSeam),
        "shore_log" | "shore_branch" | "shore_root" | "shore_stump" | "shore_snag"
        | "shore_pile" | "shore_fender" | "shore_boards" => (5, SurfaceKind::Bark),
        "arc_c_base" | "arc_c_sill" | "arc_c_cap" | "arc_c_foot" | "arc_c_apron"
        | "arc_c_riser" | "arc_c_pylon" | "arc_c_corner" | "arc_c_pier"
        | "arc_c_keel" | "arc_c_wall" | "arc_c_strip" | "arc_c_road"
        | "arc_c_cooler" | "arc_c_focus" | "arc_c_panel_l" | "arc_c_panel_r"
        | "arc_c_wing_l" | "arc_c_wing_r" | "fab_pad" | "fab_plinth"
        | "fab_paving" | "fab_track" | "fab_liner" | "fab_brace" => (2, SurfaceKind::ConcretePad),
        "arc_s_hangar" | "arc_s_door" | "arc_s_gate" | "arc_s_fin" | "arc_s_stay"
        | "arc_s_yoke" | "arc_s_mast" | "arc_s_post" | "arc_s_beam"
        | "arc_s_portal" | "arc_s_rail" | "arc_s_roof" | "arc_s_ridge"
        | "arc_s_canopy" | "arc_s_hub" | "arc_s_vane" | "arc_s_feed" | "arc_s_rim"
        | "arc_s_skirt" | "fab_tie" | "fab_dome" | "fab_hatch" | "fab_riser"
        | "fab_header" | "fab_pipe" | "fab_tail" | "fab_bend14" | "fab_bend23"
        | "fab_rope" | "fab_swivel" | "fab_hook" | "fab_ram" | "fab_buffer"
        | "fab_strap" | "fab_canopy" | "fab_socket" | "fab_post" | "fab_bridge"
        | "fab_bearer" | "fab_apron" | "fab_visor" | "fab_crab" | "fab_block"
        | "fab_saddle" | "fab_skip" | "fab_edge" | "fab_mast" | "fab_head"
        | "fab_hood" | "fab_stop" | "fab_tray" | "fab_throat" | "fab_gate"
            => (3, SurfaceKind::MetalSeam),
        "arc_g_cabin" | "arc_g_lantern" | "arc_g_band" | "arc_g_lamp"
        | "arc_g_sensor" => (12, SurfaceKind::WindowInterior),
        "fab_body" | "fab_cheek" | "fab_winch" => (2, SurfaceKind::Stucco),
        "fab_skid" | "fab_crate" | "fab_sling" => (5, SurfaceKind::Bark),
        "fab_cab" | "fab_skylight" | "fab_red" | "fab_amber" | "fab_green"
            => (12, SurfaceKind::MetalSeam),
        "fab_bed" | "fab_heap" => (17, SurfaceKind::RockGranite),
        _ => return None,
    })
}

fn profile_mesh(name: &str, entry: &pack::MeshEntry) -> bool {
    use bevy::mesh::VertexAttributeValues;
    if !owner_profile(name).is_some_and(|(_, surface)| surface == entry.surface)
        || !entry.cast_shadow || entry.alpha_mask
        || entry.is_window != name.starts_with("arc_g_")
    {
        return false;
    }
    let Some(VertexAttributeValues::Float32x3(points)) = entry.mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return false;
    };
    (0..3).all(|axis| {
        points.iter().all(|v| (0.0..=1.0).contains(&v[axis]))
            && points.iter().any(|v| v[axis] == 0.0)
            && points.iter().any(|v| v[axis] == 1.0)
    })
}

use distant::terrain_nibble;

/// Match both the playable range and the solo kit by their destructible
/// owners, independent of file name, active camera and current zone.
pub(super) fn proving_ground_kit(map: &RangeLayout) -> Option<&'static pack::Kit> {
    static KIT: std::sync::OnceLock<pack::Kit> = std::sync::OnceLock::new();
    let kit = KIT.get_or_init(|| serde_json::from_slice(pack::PROVING_GROUND)
        .expect("built-in proving ground kit"));
    matches_map(kit, map).then_some(kit)
}

pub(super) fn proving_ground(map: &RangeLayout) -> bool {
    proving_ground_kit(map).is_some()
}

fn matches_map(kit: &pack::Kit, map: &RangeLayout) -> bool {
    let Some(dy) = map.ground_level.checked_sub(kit.ground) else {
        return false;
    };
    kit.schema == "world-kit/1"
        && !kit.blocks.is_empty()
        && kit.blocks.len() == kit.kinds.len()
        && map.blocks.len() >= kit.blocks.len()
        && kit
            .blocks
            .iter()
            .zip(&map.blocks)
            .zip(&kit.kinds)
            .all(|((a, b), k)| {
                let [x, y, z, u, v, w, m] = *a;
                y.checked_add(dy) == Some(b.min[1])
                    && [b.min[0], b.min[2]] == [x, z]
                    && v.checked_add(dy) == Some(b.max[1])
                    && [b.max[0], b.max[2]] == [u, w]
                    && i32::from(b.material) == m
                    && if reserved_profile(k) {
                        owner_profile(k).is_some_and(|(mat, _)| i32::from(mat) == m)
                    } else {
                        k.is_empty() || allowed_owner_material(m)
                    }
            })
}

#[derive(Clone, Copy)]
enum BoxYaw {
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

fn oriented_box_pose(b: Bounds, yaw: BoxYaw) -> Transform {
    let lo = Vec3::from(b.lo.map(|v| v as f32));
    let ext = Vec3::from([0, 1, 2].map(|i| (b.hi[i] - b.lo[i]) as f32));
    match yaw {
        BoxYaw::Deg0 => Transform {
            translation: lo,
            rotation: Quat::IDENTITY,
            scale: ext,
        },
        BoxYaw::Deg90 => Transform {
            translation: Vec3::new(lo.x, lo.y, lo.z + ext.z),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            scale: Vec3::new(ext.z, ext.y, ext.x),
        },
        BoxYaw::Deg180 => Transform {
            translation: Vec3::new(lo.x + ext.x, lo.y, lo.z + ext.z),
            rotation: Quat::from_rotation_y(std::f32::consts::PI),
            scale: ext,
        },
        BoxYaw::Deg270 => Transform {
            translation: Vec3::new(lo.x + ext.x, lo.y, lo.z),
            rotation: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
            scale: Vec3::new(ext.z, ext.y, ext.x),
        },
    }
}

#[derive(Clone)]
struct Instance {
    kind: String,
    pose: Transform,
    crown_gain: f32,
    weather_anchor: [i32; 2],
    bay_index: u32,
    carved: Option<Handle<Mesh>>,
    // Exact integer box before the module's orientation and weathering.
    // Rubble, vegetation and single-owner profiles have no segment.
    segment: Option<Bounds>,
}

impl Instance {
    fn simple(kind: impl Into<String>, pose: Transform) -> Self {
        Self {
            kind: kind.into(),
            crown_gain: 1.,
            weather_anchor: [
                pose.translation.x.floor() as i32,
                pose.translation.z.floor() as i32,
            ],
            pose,
            bay_index: 0,
            carved: None,
            segment: None,
        }
    }
}

#[derive(Clone)]
enum SlotSpec {
    ArchBay {
        block_idx: usize,
        bounds: Bounds,
        orig: Bounds,
        mat: u16,
        kind: String,
        bridge_along_x: bool,
        across_idx: i32,
        across_count: i32,
        was_intact: bool,
        cut: CutState,
        solid_cells: Box<[u64]>,
    },
    PitchedRoof {
        block_idx: usize,
        end_idx: usize,
        envelope: Bounds,
        tiers: Vec<(Bounds, Bounds, u16, String)>,
    },
    PlantedTree {
        block_idx: usize,
        profile: Option<usize>,
        root: Bounds,
        crowns: Vec<Bounds>,
        origin: [i32; 3],
        width: f32,
        height: f32,
        seed: u32,
        leaves: i32,
        stump: bool,
    },
    ForestCell {
        cx: i32,
        cz: i32,
        // A zone can clip the stem and shift the surviving anchor.
        // Keep the actual planted centre for crown queries and streaming.
        centre: [i32; 2],
        anchor: [i32; 3],
        base_y: i32,
        tree_height: i32,
        top_y: i32,
        clipped: bool,
        width: f32,
        seed: u32,
        leaves: i32,
        stump: bool,
    },
    GroundProp {
        cell: [i32; 2],
        anchor: [i32; 3],
        support_mat: u32,
    },
}

/// Smooth physics-feel tipping/settling animation for crushed WKM3 pines (`Phase 14D`).
/// Driven strictly by `gas.params.world_quality.y` (`sim_t`) so paused frames freeze cleanly.
#[derive(Component, Clone, Copy, Debug)]
pub(super) struct FallingPine {
    pivot: Vec3,
    axis: Vec3,
    rest: Quat,
    base_scale: Vec3,
    angle: f32,
    angular_vel: f32,
    age: f32,
    max_age: f32,
    last_sim_t: f32,
}

#[derive(Clone, Copy)]
enum BindingSource<'a> {
    Layout(&'a RangeLayout, Option<&'a pack::Kit>),
    DefaultRange {
        size: [u32; 3],
        ground_level: i32,
    },
}

impl<'a> BindingSource<'a> {
    fn zones(&self) -> &'a [modding::range::RangeZone] {
        match self {
            Self::Layout(map, _) => &map.zones,
            Self::DefaultRange { .. } => &[],
        }
    }

    fn ground_env(&self) -> GroundEnv<'a> {
        match self {
            Self::Layout(map, _) => GroundEnv {
                ground_level: map.ground_level,
                roads: &map.roads,
                clear_min: map.clear_min,
                clear_max: map.clear_max,
                exclude_default_lane: false,
            },
            Self::DefaultRange { ground_level, .. } => GroundEnv {
                ground_level: *ground_level,
                roads: &[],
                clear_min: [0, 0],
                clear_max: [0, 0],
                exclude_default_lane: true,
            },
        }
    }

    fn max_y(&self) -> i32 {
        match self {
            Self::Layout(map, _) => map.size[1].max(1024) as i32,
            Self::DefaultRange { size, .. } => size[1].max(1024) as i32,
        }
    }

    fn has_procedural_nature(&self) -> bool {
        match self {
            Self::Layout(map, _) => has_forest(map),
            Self::DefaultRange { .. } => true,
        }
    }
}

#[derive(Clone, Copy)]
struct GroundEnv<'a> {
    ground_level: i32,
    roads: &'a [modding::range::RangeRoad],
    clear_min: [i32; 2],
    clear_max: [i32; 2],
    exclude_default_lane: bool,
}

struct Slot {
    spec: SlotSpec,
    #[allow(dead_code)]
    footprint_xz: [[i32; 2]; 2],
    out_of_window_y: bool,
    masked_rows: Vec<([i32; 3], i32)>,
    // Subdivided roofs and off-window wall/deck modules need exact coverage.
    // Some(empty) means DDA alone, even when a rubble mesh was spawned.
    distant_segments: Option<Vec<Bounds>>,
    entities: Vec<Entity>,
    visit_stamp: u32,
}

#[derive(Clone)]
struct LibraryAsset {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    foliage_tones: Option<[Handle<StandardMaterial>; pack::FOLIAGE_TONE_COUNT]>,
    arch_variants: Option<[Handle<StandardMaterial>; pack::ARCH_WEATHER_COUNT]>,
    stone: Option<Handle<stone::Material>>,
    cast_shadow: bool,
    is_window: bool,
}

type AssetsByName = BTreeMap<String, LibraryAsset>;

/// Geometry pairs share an origin and transform. Only the closest crown has
/// solid secondary growth. Mid and far forms keep the inexpensive shared bole.
struct Conifer {
    crown: [&'static str; 3],
    limbs: &'static str,
}

const CONIFERS: [Conifer; 7] = [
    Conifer {
        crown: ["pine", "pine_mid", "pine_far"],
        limbs: "pine_limbs",
    },
    Conifer {
        crown: ["range_fir", "range_fir_mid", "range_fir_far"],
        limbs: "range_fir_limbs",
    },
    Conifer {
        crown: ["range_veteran", "range_veteran_mid", "range_veteran_far"],
        limbs: "range_veteran_limbs",
    },
    Conifer {
        crown: ["pine_edge", "pine_edge_mid", "pine_edge_far"],
        limbs: "pine_edge_limbs",
    },
    Conifer {
        crown: ["range_fir_edge", "range_fir_edge_mid", "range_fir_edge_far"],
        limbs: "range_fir_edge_limbs",
    },
    Conifer {
        crown: ["range_veteran_edge", "range_veteran_edge_mid", "range_veteran_edge_far"],
        limbs: "range_veteran_edge_limbs",
    },
    // Runtime-only keys. The separator is rejected by WKM3, and these
    // names exceed the 16-byte name limit of WKM1/2.
    Conifer {
        crown: ["studio\x1ffield_pine", "studio\x1ffield_pine_mid", "studio\x1ffield_pine_far"],
        limbs: "studio\x1ffield_pine_limbs",
    },
];

/// The same integer root selects the live mesh, branch wood and far atlas.
/// Blend the 11.2 m stands by jittering the lookup, never the physical tree.
pub(super) fn conifer_form(root: Vec3) -> usize {
    let x = root.x.floor() as u32;
    let z = root.z.floor() as u32;
    let specimen = range_landscape::hash(x.rotate_left(16) ^ z);
    let sample = if specimen >> 24 < 192 {
        // Two independent 6-bit draws per axis give a triangular offset
        // centred on the root (sigma 5.23 m). Across a stand boundary,
        // nearby trees can thus sample either side with one stand hash.
        let cell = |axis: u32, bits: u32| {
            let offset = i64::from((bits & 63) + ((bits >> 6) & 63)) - 63;
            (i64::from(axis) + 2 * offset).div_euclid(112) as u32
        };
        range_landscape::hash(cell(x, specimen).rotate_left(16) ^ cell(z, specimen >> 12))
    } else {
        // Keep a quarter of the trees independent of the local stand.
        specimen
    };
    match sample % 100 {
        0..=45 => 0,
        46..=77 => 1,
        _ => 2,
    }
}

fn conifer_style(library: &AssetsByName, root: Vec3) -> &'static Conifer {
    // An ordinary kit may have just the three planted forms available.
    // Keep automatic forest selection confined to a full woodland library.
    if !library.contains_key(CONIFERS[0].limbs) {
        return &CONIFERS[0];
    }
    let species = conifer_form(root);
    let key = (root.x.floor() as u32).rotate_left(16) ^ root.z.floor() as u32;
    let edge = &CONIFERS[species + 3];
    if mix32(key ^ 0x65f8_2ab3) & 1 != 0 && library.contains_key(edge.crown[0]) {
        edge
    } else if library.contains_key(CONIFERS[species].crown[0]) {
        &CONIFERS[species]
    } else {
        &CONIFERS[0]
    }
}

fn conifer_at(library: &AssetsByName, root: Vec3, lod: usize) -> Option<&LibraryAsset> {
    library.get(conifer_style(library, root).crown[lod])
        .or_else(|| library.get(CONIFERS[0].crown[lod]))
}

fn tree_budget(library: &pack::Library) -> [usize; 3] {
    let mut price = pack::pine_lod_triangles(library);
    let triangles = |name: &str| library.get(name).map_or(0, |e| pack::mesh_triangles(&e.mesh));
    // The trunk is present even at the cheapest level. Only pay for the
    // additional solid branches when the matching crown is promoted.
    let base = triangles("pine_trunk");
    for tree in &CONIFERS {
        for (lod, &name) in tree.crown.iter().enumerate() {
            let extra = if lod == 0 { triangles(tree.limbs).saturating_sub(base) } else { 0 };
            price[lod] = price[lod].max(triangles(name) + extra);
        }
    }
    price
}

/// Decide at library load, so spawning a tree directly at a coarser LOD and
/// switching to it later give the same silhouette. The surveyed woodland
/// replaces its physical canopy in the sun traversal as well as in colour.
/// Without the matching caster every mid-distance tree shadows only its pole.
fn casts_shadow(kind: &str, authored: bool, detailed_trees: bool) -> bool {
    authored && (detailed_trees || !matches!(kind, "pine_mid" | "pine_far"))
}

#[derive(Component, Default, Clone, Copy, Debug)]
pub(super) struct WorldProp;
/// Ray material for world-projected surfaces. Preserve the WKM3 map handles
/// without inserting a second draw on the same entity.
#[derive(Component)]
pub(super) struct StoneSource(pub Handle<StandardMaterial>);

// LF in the high bits of MeshTag opts only cutout foliage into lens
// clearance (low bits in dm). This tag belongs on leaves, never wood.
pub(super) const CROWN_TAG: u32 = 0x4c46_0000 | 24;

#[derive(Component, Default, Clone, Copy, Debug)]
pub(super) struct BreachRubble;

#[derive(Component, Default, Clone, Copy, Debug)]
pub(super) struct FacadeWindow {
    pub spill_pos: Vec3,
    pub seed: u32,
}

#[derive(Component, Clone, Copy, Debug)]
pub(super) struct VillageLightSlot(pub usize);

#[derive(Clone, Copy)]
struct VillageLightCandidate {
    pos: Vec3,
    seed: u32,
    dist_sq: f32,
}

#[derive(Resource, Default)]
pub(super) struct VillageLightPool {
    spawned: bool,
    scratch: Vec<VillageLightCandidate>,
    selected: Vec<VillageLightCandidate>,
}

#[derive(Resource, Default)]
pub(super) struct Batch {
    library: AssetsByName,
    range_library: bool,
    studio_library: bool,
    field_library: bool,
    studio_trees: studio_trees::Profiles,
    scattered_forest: bool,
    pine_tris: [usize; 3],
    last_mood: Option<render::world_light::Mood>,
    generation: Option<u64>,
    window: TerrainWindow,
    terrain_revision: u64,
    mask_bits: Vec<u32>,
    slots: Vec<Slot>,
    tile_slots: Vec<Vec<u32>>,
    occupied_tiles: [u64; TILE_WORDS],
    visit_epoch: u32,
    entities: Vec<Entity>,
    pub(super) masked_distant: overview::Caps,
    distant_ready: bool,
}

impl Batch {
    #[inline]
    pub(super) fn window(&self) -> TerrainWindow {
        self.window
    }

    /// A dormant batch retains the asset library and its last horizontal
    /// window. Neither gives the canopy permission to respawn mesh pairs.
    pub(super) fn active_in(&self, generation: u64) -> bool {
        self.generation == Some(generation)
    }

    /// Full mesh representation when a tree is horizontally near the camera,
    /// but the scrolling voxel window clips its roots or its crown. The
    /// interactive slot still has priority, including when it holds a stump.
    pub(super) fn elevated_budget(&self) -> usize {
        // Only promote authored sets with a complete canopy. A partial
        // external WKM3 may still use grouped silhouettes in this band.
        let studio = self.studio_library
            && CONIFERS[0].crown.iter().all(|name| self.library.contains_key(*name));
        if self.generation.is_none() || !(self.range_library || studio)
            || !self.library.contains_key("pine") || !self.library.contains_key("pine_trunk")
        {
            return 0;
        }
        let active = self.slots.iter().map(|s| s.entities.len()).sum::<usize>();
        MAX_PROPS.saturating_sub(active + self.entities.len()) / 2
    }

    #[cfg(test)]
    pub(super) fn canopy_fixture(window: TerrainWindow, generation: Option<u64>) -> Self {
        let mut batch = Self { window, generation, range_library: true, ..default() };
        for name in ["pine", "pine_trunk"] {
            batch.library.insert(name.into(), LibraryAsset {
                mesh: Handle::default(),
                material: Handle::default(),
                foliage_tones: None,
                arch_variants: None, stone: None,
                cast_shadow: true,
                is_window: false,
            });
        }
        batch
    }

    pub(super) fn elevated_tree(&self, x: i32, z: i32, previous: bool) -> bool {
        let margin = if previous { 128 } else { 64 };
        [x, z].into_iter().zip([0, 2]).all(|(p, axis)| {
            let start = self.window.origin[axis];
            p >= start - margin && p < start + self.window.dims[axis] as i32 + margin
        })
    }

    pub(super) fn spawn_elevated_tree(
        &self,
        commands: &mut Commands,
        [x, y, z]: [i32; 3],
        height: i32,
        planted_width: Option<f32>,
        stand: Option<f32>,
    ) -> [Entity; 2] {
        let mut instances = Vec::with_capacity(1);
        let scattered = stand.is_some();
        let width = planted_width.unwrap_or_else(|| {
            range_fringes::crown::forest_width(height, scattered) * stand.unwrap_or(1.)
        });
        let base = Vec3::new(x as f32, y as f32, z as f32);
        let anchor = if planted_width.is_some() { base } else { base + Vec3::new(0.5, -0.65, 0.5) };
        let var = if scattered && planted_width.is_none() {
            grove_variation(x, z)
        } else {
            pine_variation(x, z)
        };
        plant_pine(&mut instances, anchor, width, height as f32, var);
        if let (None, Some(spread)) = (planted_width, stand) {
            instances[0].pose.scale.y = height as f32
                * range_fringes::crown::stand_height(var.height_scale, spread);
            instances[0].crown_gain = range_fringes::crown::crown_gain(x, z, spread);
        }
        if planted_width.is_some() {
            let profile = self.studio_trees.get(&[x, y, z]).copied();
            let tree = planted_species(instances.pop().unwrap(), &self.library, profile);
            instances.push(tree);
        }
        let mut entities = Vec::with_capacity(2);
        spawn_instances(commands, &self.library, instances, &mut entities);
        entities.try_into().expect("paired crown and trunk")
    }

    /// Only a live, paired conifer can hand its silhouette to the map.
    /// Planted broadleaf trees and stumps keep their interactive slot.
    pub(super) fn tree_cells(&self) -> impl Iterator<Item = ([i32; 2], Option<[Entity; 2]>)> + '_ {
        self.slots.iter().filter_map(|s| {
            if s.entities.is_empty() {
                return None;
            }
            match s.spec {
                SlotSpec::ForestCell { cx, cz, stump, .. } => {
                    let pair = if stump { None } else { s.entities.as_slice().try_into().ok() };
                    Some(([cx, cz], pair))
                }
                SlotSpec::PlantedTree { origin, .. } => Some(([-origin[0], -origin[2]], None)),
                _ => None,
            }
        })
    }
}

#[derive(Component)]
pub(super) struct Plant {
    rest: Quat,
    base_scale: Vec3,
    crown_gain: f32,
    lod: usize,
    pine: bool,
    fixed_form: Option<usize>,
    // Set only for the owner of a stem with near-field branches.
    stem: Option<Entity>,
    trunk: bool,
    rigid: bool,
    wind_tick: i32,
}

impl Plant {
    pub(super) fn needle_lod(&self) -> Option<usize> {
        self.pine.then_some(self.lod)
    }
}

// Keep wind, branch selection and detail budgets on the original dimensions.
fn pine_crown_scale(base: Vec3, lod: usize, gain: f32) -> Vec3 {
    let xz = pine_lod_xz_boost(lod) * gain;
    Vec3::new(base.x * xz, base.y, base.z * xz)
}

fn bounds(b: &modding::range::RangeBlock) -> Bounds {
    Bounds {
        lo: b.min,
        hi: b.max,
    }
}

fn mix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^ (h >> 16)
}

fn tile_coords(w: TerrainWindow, x: i32, z: i32) -> Option<(usize, usize)> {
    if x < w.origin[0]
        || x >= w.origin[0] + w.dims[0] as i32
        || z < w.origin[2]
        || z >= w.origin[2] + w.dims[2] as i32
    {
        return None;
    }
    let tx = ((x - w.origin[0]) / TILE_CELLS).clamp(0, TILE_GRID as i32 - 1) as usize;
    let tz = ((z - w.origin[2]) / TILE_CELLS).clamp(0, TILE_GRID as i32 - 1) as usize;
    Some((tx, tz))
}

fn register_slot_tiles(
    w: TerrainWindow,
    xz: [[i32; 2]; 2],
    slot_id: u32,
    tile_slots: &mut [Vec<u32>],
    occupied: &mut [u64; TILE_WORDS],
) {
    let x0 = xz[0][0].max(w.origin[0]);
    let x1 = (xz[1][0] - 1).min(w.origin[0] + w.dims[0] as i32 - 1);
    let z0 = xz[0][1].max(w.origin[2]);
    let z1 = (xz[1][1] - 1).min(w.origin[2] + w.dims[2] as i32 - 1);
    if x0 > x1 || z0 > z1 {
        return;
    }
    let tx0 = ((x0 - w.origin[0]) / TILE_CELLS).clamp(0, TILE_GRID as i32 - 1) as usize;
    let tx1 = ((x1 - w.origin[0]) / TILE_CELLS).clamp(0, TILE_GRID as i32 - 1) as usize;
    let tz0 = ((z0 - w.origin[2]) / TILE_CELLS).clamp(0, TILE_GRID as i32 - 1) as usize;
    let tz1 = ((z1 - w.origin[2]) / TILE_CELLS).clamp(0, TILE_GRID as i32 - 1) as usize;
    for tz in tz0..=tz1 {
        for tx in tx0..=tx1 {
            let idx = tz * TILE_GRID + tx;
            tile_slots[idx].push(slot_id);
            occupied[idx / 64] |= 1u64 << (idx % 64);
        }
    }
}

/// Check intactness inside `mask.window` via packed nibbles, and outside vertical
/// window bounds (tall roofs/cupolas/deep piers) against authoritative `sim_world`.
fn intact_with_world(
    mask: &Mask,
    sim_world: Option<&voxel::World>,
    b: Bounds,
    raw_mat: u16,
) -> bool {
    let w = mask.window;
    let x_span = w.span(0);
    let z_span = w.span(2);
    if b.lo[0] < x_span.start || b.hi[0] > x_span.end || b.lo[2] < z_span.start || b.hi[2] > z_span.end
    {
        return false;
    }
    let y_span = w.span(1);
    let in_lo_y = b.lo[1].max(y_span.start);
    let in_hi_y = b.hi[1].min(y_span.end);
    if in_lo_y < in_hi_y {
        let inside = Bounds {
            lo: [b.lo[0], in_lo_y, b.lo[2]],
            hi: [b.hi[0], in_hi_y, b.hi[2]],
        };
        if !mask.intact(inside, terrain_nibble(raw_mat)) {
            return false;
        }
    }
    if b.lo[1] < y_span.start || b.hi[1] > y_span.end {
        let Some(world) = sim_world else {
            return false;
        };
        let check_band = |y0: i32, y1: i32| -> bool {
            for z in b.lo[2]..b.hi[2] {
                for y in y0..y1 {
                    for x in b.lo[0]..b.hi[0] {
                        if sim_core::blast::material(world, [x, y, z]) != raw_mat {
                            return false;
                        }
                    }
                }
            }
            true
        };
        if b.lo[1] < y_span.start && !check_band(b.lo[1], b.hi[1].min(y_span.start)) {
            return false;
        }
        if b.hi[1] > y_span.end && !check_band(b.lo[1].max(y_span.end), b.hi[1]) {
            return false;
        }
    }
    true
}

// A partial bay keeps intact submeshes on either side of a breach.
// Two edits in one publication can move the opening without changing
// the material count. Compare the occupied cells exactly, in the same
// order across window shifts. Only bays with partial shape coverage store
// the bits. Checking an unchanged bay needs no temporary allocation.
fn bay_occupancy<'a>(
    mask: &'a Mask<'a>,
    world: &'a voxel::World,
    b: Bounds,
    raw_mat: u16,
) -> impl Iterator<Item = u64> + 'a {
    let span = mask.window.span(1);
    let len = (0..3)
        .map(|i| (b.hi[i] - b.lo[i]) as usize)
        .product::<usize>();
    let mut p = b.lo;
    (0..len.div_ceil(64)).map(move |word| {
        let mut bits = 0u64;
        for bit in 0..(len - word * 64).min(64) {
            let matches = owner_cell(mask, world, p, raw_mat, span.contains(&p[1]));
            bits |= u64::from(matches) << bit;
            p[0] += 1;
            if p[0] == b.hi[0] {
                p[0] = b.lo[0];
                p[1] += 1;
                if p[1] == b.hi[1] {
                    p[1] = b.lo[1];
                    p[2] += 1;
                }
            }
        }
        bits
    })
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum CutState {
    #[default]
    None,
    Pending,
    Rejected,
    Drawn,
}

// Only touched owners can request a new mesh. Limit both the work in one
// publication and the number of live dynamic assets. IDs are weak references.
// The entity keeps the mesh alive until it is removed with its physical mask.
#[derive(Default)]
pub(super) struct CutBudget {
    attempted: usize,
    live: Vec<bevy::asset::AssetId<Mesh>>,
    pending: BTreeSet<usize>,
    cursor: usize,
}

impl CutBudget {
    fn available(&mut self, meshes: &Assets<Mesh>) -> bool {
        const MAX_LIVE: usize = 48;
        // A single curved cut can already cost several milliseconds.
        if self.attempted != 0 {
            return false;
        }
        if self.live.len() >= MAX_LIVE {
            self.live.retain(|&id| meshes.contains(id));
            if self.live.len() >= MAX_LIVE {
                return false;
            }
        }
        true
    }

    fn reserve(&mut self, meshes: &Assets<Mesh>) -> bool {
        if !self.available(meshes) {
            return false;
        }
        self.attempted = 1;
        true
    }

    fn index(&mut self, id: usize, spec: &SlotSpec) {
        if matches!(spec, SlotSpec::ArchBay { cut: CutState::Pending, .. }) {
            self.pending.insert(id);
        }
    }

    fn update(&mut self, id: usize, spec: &SlotSpec) {
        self.pending.remove(&id);
        self.index(id, spec);
    }

    // Rebuild alongside the spatial index after eviction and compaction.
    fn begin_reindex(&mut self) {
        self.pending.clear();
    }

    fn next(&mut self, meshes: &Assets<Mesh>) -> Option<usize> {
        if self.pending.is_empty() || !self.available(meshes) {
            return None;
        }
        // Round-robin so that repeated damage to a low index cannot
        // indefinitely strand another owner in the physical representation.
        let id = *self.pending.range(self.cursor..).next().or_else(|| self.pending.first())?;
        self.pending.remove(&id);
        self.cursor = id + 1;
        Some(id)
    }
}

struct Bay<'a> {
    bounds: Bounds,
    orig: Bounds,
    mat: u16,
    kind: &'a str,
    along_x: bool,
    across: i32,
    lanes: i32,
}

#[derive(Default)]
struct BayParts {
    intact: bool,
    cut: CutState,
    occupancy: Box<[u64]>,
    instances: Vec<Instance>,
    rows: Vec<([i32; 3], i32)>,
}

fn owner_cell(mask: &Mask, world: &voxel::World, p: [i32; 3], mat: u16, in_window: bool) -> bool {
    // Ore and sand have the same packed value. In particular the replacement
    // of a shoreline voxel by ore must open the corresponding mesh and mask.
    if in_window && mask.cell(p) != terrain_nibble(mat) {
        return false;
    }
    (in_window && mat != 10) || sim_core::blast::material(world, p) == mat
}

impl Bay<'_> {
    // One assembly path for first publication, camera re-entry and damage.
    #[allow(clippy::too_many_arguments)]
    fn build(
        &self,
        mask: &mut Mask,
        world: &voxel::World,
        tops: &[u16],
        library: &AssetsByName,
        meshes: &mut Assets<Mesh>,
        cuts: &mut CutBudget,
    ) -> BayParts {
        let b = self.bounds;
        let mut parts = BayParts {
            intact: bay_intact(mask, Some(world), b, self.mat, self.kind),
            ..default()
        };
        if !parts.intact && reserved_profile(self.kind) {
            self.cut(mask, world, library, meshes, cuts, &mut parts);
            if std::env::var_os("RTS_VOX_CAPTURE_VERIFY_STATE").is_some()
                && (self.kind.starts_with("crag_") || self.kind.starts_with("shore_"))
            {
                let mesh = parts
                    .instances
                    .first()
                    .and_then(|i| i.carved.as_ref())
                    .and_then(|handle| meshes.get(handle));
                println!(
                    "WORLD_CUT kind={} min={:?} accepted={} triangles={} masked_spans={}",
                    self.kind,
                    b.lo,
                    mesh.is_some(),
                    mesh.map_or(0, |m| m.count_vertices() / 3),
                    parts.rows.len()
                );
            }
            return parts;
        }
        if !parts.intact {
            parts.occupancy = bay_occupancy(mask, world, b, self.mat).collect();
        }
        segment_with_world(
            mask,
            Some(world),
            b,
            self.orig,
            self.mat,
            self.kind,
            self.along_x,
            self.across,
            self.lanes,
            &mut parts.instances,
            Some(&mut parts.rows),
            0,
        );
        if !parts.intact {
            append_breach_rubble_skirts(
                library,
                b,
                self.mat,
                self.kind,
                mask,
                Some(world),
                tops,
                &mut parts.instances,
            );
        }
        parts
    }

    fn cut(
        &self,
        mask: &mut Mask,
        world: &voxel::World,
        library: &AssetsByName,
        meshes: &mut Assets<Mesh>,
        cuts: &mut CutBudget,
        parts: &mut BayParts,
    ) {
        let b = self.bounds;
        if b != self.orig
            || !(self.kind.starts_with("crag_") || self.kind.starts_with("shore_"))
            || !owner_profile(self.kind).is_some_and(|(m, _)| m == self.mat)
            || !profile_fits(mask, b)
            || std::env::var_os("RTS_VOX_PROFILE_CUT").is_some_and(|v| v == "raw")
        {
            return;
        }
        let Some(asset) = library.get(self.kind) else {
            return;
        };
        let Some(mesh) = meshes.get(&asset.mesh) else {
            return;
        };
        // Only complete horizontal footprints may claim a toroidal row.
        if [0, 2].into_iter().any(|axis| {
            let span = mask.window.span(axis);
            b.lo[axis] < span.start || b.hi[axis] > span.end
        }) {
            return;
        }
        if !cuts.reserve(meshes) {
            parts.cut = CutState::Pending;
            return;
        }
        let width = [0, 1, 2].map(|i| (b.hi[i] - b.lo[i]) as u32);
        let span = mask.window.span(1);
        let Some(cells) = fracture::Cells::sample(width, |offset| {
            let p = [0, 1, 2].map(|i| b.lo[i] + offset[i] as i32);
            owner_cell(mask, world, p, self.mat, span.contains(&p[1]))
        }) else {
            return;
        };
        // Failure must leave the entire owner to DDA. In particular, never
        // stamp a solid box into a tunnel while awaiting a successful cut.
        let Some(piece) = fracture::carve(mesh, &cells) else {
            // Remember a rejected mask for comparison only. A different
            // breach on the same still-damaged owner may now be representable.
            parts.cut = CutState::Rejected;
            parts.occupancy = cells.into_words();
            return;
        };
        parts.cut = CutState::Drawn;
        for (p, end) in cells.rows() {
            let y = b.lo[1] + p[1];
            if span.contains(&y) {
                let from = [b.lo[0] + p[0], y, b.lo[2] + p[2]];
                let end = b.lo[0] + end;
                parts.rows.push((from, end));
            }
        }
        parts.occupancy = cells.into_words();
        let handle = meshes.add(piece);
        cuts.live.push(handle.id());
        let mut instance = Instance::simple(self.kind, oriented_box_pose(b, BoxYaw::Deg0));
        instance.carved = Some(handle);
        parts.instances.push(instance);
        for &(p, end) in &parts.rows {
            mask.mark_row(p, end);
        }
    }
}

fn bay_intact(mask: &Mask, world: Option<&voxel::World>, b: Bounds, mat: u16, kind: &str) -> bool {
    if !intact_with_world(mask, world, b, mat) {
        return false;
    }
    if mat != 10 || !kind.starts_with("shore_") {
        return true;
    }
    // Sand and ore share nibble 8. A material replacement must expose ore
    // even if occupancy did not change. Only shoreline sand needs this pass.
    let Some(world) = world else { return false };
    let span = mask.window.span(1);
    (b.lo[2]..b.hi[2]).all(|z| {
        (b.lo[1].max(span.start)..b.hi[1].min(span.end)).all(|y| {
            (b.lo[0]..b.hi[0]).all(|x| sim_core::blast::material(world, [x, y, z]) == mat)
        })
    })
}

// Reserve a conservative upper bound before the first write. Mask::mark_row
// stops on exhaustion, which would leave voxels visible through a closed shell.
fn profile_fits(mask: &Mask, b: Bounds) -> bool {
    let w = mask.window;
    let clip = Bounds { lo: w.origin, hi: [0, 1, 2].map(|i| w.span(i).end) };
    let Some(c) = b.intersection(clip) else {
        return true;
    };
    let bricks = (0..3).map(|i| ((c.hi[i] - 1) / 8 - c.lo[i] / 8 + 1) as usize).product::<usize>();
    mask.bits.len() + 16 * bricks <= CAP
}

fn cover_clipped_rows(
    mask: &mut Mask,
    b: Bounds,
    recorded_rows: Option<&mut Vec<([i32; 3], i32)>>,
) {
    let w = mask.window;
    let clip = Bounds {
        lo: w.origin,
        hi: [0, 1, 2].map(|i| w.span(i).end),
    };
    let Some(c) = b.intersection(clip) else {
        return;
    };
    let mut rows_out = recorded_rows;
    for z in c.lo[2]..c.hi[2] {
        for y in c.lo[1]..c.hi[1] {
            mask.mark_row([c.lo[0], y, z], c.hi[0]);
            if let Some(ref mut list) = rows_out {
                list.push(([c.lo[0], y, z], c.hi[0]));
            }
        }
    }
}

fn wall_pose_and_module<'a>(
    b: Bounds,
    orig: Bounds,
    kind: &'a str,
    subdivided: bool,
) -> (&'a str, Transform) {
    let extent = [0, 1, 2].map(|i| b.hi[i] - b.lo[i]);
    let is_wall_family = matches!(
        kind,
        "wall" | "wall_plain" | "hangar" | "hangar_plain" | "masonry" | "masonry_plain" | "brick"
    );
    if !is_wall_family {
        let side = extent[2] > extent[0] && !matches!(kind, "roof" | "zinc" | "stone" | "chimney");
        let yaw = if side { BoxYaw::Deg90 } else { BoxYaw::Deg0 };
        return (kind, oriented_box_pose(b, yaw));
    }

    // Floor or ceiling slabs carved out of a hollow building shell become structural frames/slabs.
    if extent[1] < 10 && extent[0] >= 16 && extent[2] >= 16 {
        return ("frame", oriented_box_pose(b, BoxYaw::Deg0));
    }

    // Orient local +Z strictly toward the building's true exterior boundary so open hangars
    // never stamp exterior windows onto interior walls.
    let on_lo_z = b.lo[2] == orig.lo[2] && b.hi[2] < orig.hi[2];
    let on_hi_z = b.hi[2] == orig.hi[2] && b.lo[2] > orig.lo[2];
    let on_lo_x = b.lo[0] == orig.lo[0] && b.hi[0] < orig.hi[0];
    let on_hi_x = b.hi[0] == orig.hi[0] && b.lo[0] > orig.lo[0];

    let yaw = if extent[2] > extent[0] {
        if on_lo_x {
            BoxYaw::Deg270
        } else if on_hi_x {
            BoxYaw::Deg90
        } else {
            BoxYaw::Deg90
        }
    } else if on_lo_z {
        BoxYaw::Deg180
    } else if on_hi_z {
        BoxYaw::Deg0
    } else {
        BoxYaw::Deg0
    };

    let pose = oriented_box_pose(b, yaw);
    let elevated_lintel = b.lo[1] > orig.lo[1] + 4;
    let narrow_bay = pose.scale.y < 26.0 || pose.scale.x < 30.0;
    let resolved = if subdivided || elevated_lintel || narrow_bay {
        match kind {
            "wall" | "wall_plain" => "wall_plain",
            "hangar" | "hangar_plain" => "hangar_plain",
            "masonry" | "masonry_plain" => "masonry_plain",
            "brick" => "brick",
            _ => kind,
        }
    } else {
        kind
    };
    (resolved, pose)
}

fn deck_pose_and_module(
    b: Bounds,
    bridge_along_x: bool,
    across_idx: i32,
    across_count: i32,
) -> (&'static str, Transform) {
    let base_yaw = if bridge_along_x { 1 } else { 0 };
    let rot = |steps: i32| match (base_yaw + steps).rem_euclid(4) {
        0 => BoxYaw::Deg0,
        1 => BoxYaw::Deg90,
        2 => BoxYaw::Deg180,
        _ => BoxYaw::Deg270,
    };
    if across_count <= 1 {
        return ("deck_center", oriented_box_pose(b, rot(0)));
    }
    if across_idx == 0 {
        return ("deck_edge", oriented_box_pose(b, rot(2)));
    }
    if across_idx == across_count - 1 {
        return ("deck_edge", oriented_box_pose(b, rot(0)));
    }
    if across_count % 2 == 1 && across_idx == across_count / 2 {
        return ("deck_center", oriented_box_pose(b, rot(0)));
    }
    if across_count % 2 == 0 {
        if across_idx == across_count / 2 - 1 {
            return ("deck_line", oriented_box_pose(b, rot(0)));
        }
        if across_idx == across_count / 2 {
            return ("deck_line", oriented_box_pose(b, rot(2)));
        }
    }
    ("deck", oriented_box_pose(b, rot(0)))
}

#[allow(clippy::too_many_arguments)]
fn segment_with_world(
    mask: &mut Mask,
    sim_world: Option<&voxel::World>,
    b: Bounds,
    orig: Bounds,
    raw_mat: u16,
    k: &str,
    bridge_along_x: bool,
    across_idx: i32,
    across_count: i32,
    out: &mut Vec<Instance>,
    mut recorded_rows: Option<&mut Vec<([i32; 3], i32)>>,
    depth: u32,
) {
    if out.len() >= MAX_PROPS || mask.bits.len() > CAP {
        return;
    }
    let extent = [0, 1, 2].map(|i| b.hi[i] - b.lo[i]);
    if extent.iter().any(|&e| e <= 0) {
        return;
    }
    if let Some((required, _)) = owner_profile(k) {
        // WKM3 vertices already include Studio's quarter turn about the
        // rotated minimum. A breach exposes the owner's remaining voxels.
        if raw_mat == required && b == orig && depth == 0 && profile_fits(mask, b)
            && bay_intact(mask, sim_world, b, raw_mat, k)
        {
            cover_clipped_rows(mask, b, recorded_rows);
            out.push(Instance::simple(k, oriented_box_pose(b, BoxYaw::Deg0)));
        }
        return;
    }
    if !intact_with_world(mask, sim_world, b, raw_mat) {
        // Recursive subdivision localizes shell breaches on walls, roofs, piers, and decks
        // down to tight ~12-16 cell modules around the physical crater instead of popping
        // an entire 72-cell 3-window facade bay back to raw voxels on one hit.
        let axis = (0..3).max_by_key(|&i| extent[i]).unwrap();
        let min_split = if matches!(
            k,
            "wall" | "wall_plain" | "masonry" | "masonry_plain" | "brick" | "hangar" | "hangar_plain"
        ) {
            12
        } else {
            16
        };
        if depth < 4 && extent[axis] > min_split {
            let mut a = b;
            let mut c = b;
            a.hi[axis] = b.lo[axis] + extent[axis] / 2;
            c.lo[axis] = a.hi[axis];
            for part in [a, c] {
                segment_with_world(
                    mask,
                    sim_world,
                    part,
                    orig,
                    raw_mat,
                    k,
                    bridge_along_x,
                    across_idx,
                    across_count,
                    out,
                    recorded_rows.as_deref_mut(),
                    depth + 1,
                );
            }
        }
        return;
    }

    let (name, pose) = if k == "deck" {
        if depth > 0 {
            ("deck", oriented_box_pose(b, if bridge_along_x { BoxYaw::Deg90 } else { BoxYaw::Deg0 }))
        } else {
            deck_pose_and_module(b, bridge_along_x, across_idx, across_count)
        }
    } else {
        wall_pose_and_module(b, orig, k, depth > 0)
    };

    let bay_step_x = extent[0].max(1);
    let bay_step_y = extent[1].max(1);
    let bay_step_z = extent[2].max(1);
    let bx = ((b.lo[0] - orig.lo[0]).max(0) / bay_step_x) as u32;
    let by = ((b.lo[1] - orig.lo[1]).max(0) / bay_step_y) as u32;
    let bz = ((b.lo[2] - orig.lo[2]).max(0) / bay_step_z) as u32;
    // Step by +1 along the wall's primary horizontal run and +2 across the perpendicular
    // axis so both 1D multi-bay facades and 2x2 watchtower window grids visit distinct
    // consecutive indices without adjacent repeats.
    let bay_index = if extent[2] > extent[0] {
        bz.wrapping_add(bx.wrapping_mul(2))
            .wrapping_add(by.wrapping_mul(3))
    } else {
        bx.wrapping_add(bz.wrapping_mul(2))
            .wrapping_add(by.wrapping_mul(3))
    };

    if !profile_fits(mask, b) {
        return;
    }
    cover_clipped_rows(mask, b, recorded_rows);
    out.push(Instance {
        kind: name.into(),
        pose,
        crown_gain: 1.,
        weather_anchor: [orig.lo[0], orig.lo[2]],
        bay_index,
        carved: None,
        segment: Some(b),
    });
}

#[cfg(test)]
fn segment(mask: &mut Mask, b: Bounds, mat: u32, k: &str, out: &mut Vec<Instance>, depth: u32) {
    segment_with_world(
        mask,
        None,
        b,
        b,
        mat as u16,
        k,
        false,
        0,
        1,
        out,
        None,
        depth,
    );
}

fn carve_block_pieces(
    map: &RangeLayout,
    index: usize,
    clip_xz: Bounds,
) -> Option<Vec<Bounds>> {
    let orig = bounds(&map.blocks[index]);
    let b = orig.intersection(clip_xz)?;
    let mut pieces = vec![b];
    for later in &map.blocks[index + 1..] {
        if later.material == modding::water::MATERIAL || b.intersection(bounds(later)).is_none() {
            continue;
        }
        let mut next = Vec::new();
        for p in pieces {
            p.subtract(bounds(later), &mut next);
        }
        pieces = next;
    }
    (!pieces.is_empty()).then_some(pieces)
}

fn try_detect_roof_stack(
    map: &RangeLayout,
    kit: &pack::Kit,
    start: usize,
    clip_xz: Bounds,
) -> Option<(usize, Bounds, String, BoxYaw)> {
    let base_kind = kit.kinds[start].as_str();
    if !matches!(base_kind, "roof" | "zinc") {
        return None;
    }
    let first = bounds(&map.blocks[start]);
    if first.lo[0] < clip_xz.lo[0]
        || first.hi[0] > clip_xz.hi[0]
        || first.lo[2] < clip_xz.lo[2]
        || first.hi[2] > clip_xz.hi[2]
        || first.hi[1] - first.lo[1] > 14
    {
        return None;
    }
    let mut end = start + 1;
    let mut prev = first;
    while end < kit.kinds.len() && end - start < 6 && kit.kinds[end] == base_kind {
        let cur = bounds(&map.blocks[end]);
        let h = cur.hi[1] - cur.lo[1];
        if cur.lo[1] != prev.hi[1]
            || h <= 0
            || h > 14
            || cur.lo[0] < prev.lo[0]
            || cur.hi[0] > prev.hi[0]
            || cur.lo[2] < prev.lo[2]
            || cur.hi[2] > prev.hi[2]
            || (cur.lo[0] == prev.lo[0]
                && cur.hi[0] == prev.hi[0]
                && cur.lo[2] == prev.lo[2]
                && cur.hi[2] == prev.hi[2])
        {
            break;
        }
        prev = cur;
        end += 1;
    }
    if end - start < 2 {
        return None;
    }
    let shrink_x = (first.hi[0] - first.lo[0]) - (prev.hi[0] - prev.lo[0]);
    let shrink_z = (first.hi[2] - first.lo[2]) - (prev.hi[2] - prev.lo[2]);
    if shrink_x < 14 && shrink_z < 14 {
        return None;
    }
    let envelope = Bounds {
        lo: first.lo,
        hi: [first.hi[0], prev.hi[1], first.hi[2]],
    };
    let roof_area = i64::from(first.hi[0] - first.lo[0]) * i64::from(first.hi[2] - first.lo[2]);
    // Reject pitched merging if an air cut hollows out the roof or a wide tower (>12% area) sits through it.
    for (li, later) in map.blocks[start + 1..].iter().enumerate() {
        let abs_idx = start + 1 + li;
        if abs_idx < end {
            continue;
        }
        if let Some(ov) = envelope.intersection(bounds(later)) {
            if later.material == 0 {
                return None;
            }
            let ov_area = i64::from(ov.hi[0] - ov.lo[0]) * i64::from(ov.hi[2] - ov.lo[2]);
            if ov_area * 8 > roof_area {
                return None;
            }
        }
    }
    let is_zinc = base_kind == "zinc";
    let (pitched_kind, yaw) = if shrink_x >= 16 && shrink_z >= 16 {
        (
            if is_zinc { "hip_zinc" } else { "hip_roof" },
            if (first.hi[2] - first.lo[2]) > (first.hi[0] - first.lo[0]) {
                BoxYaw::Deg90
            } else {
                BoxYaw::Deg0
            },
        )
    } else if shrink_z > shrink_x {
        (
            if is_zinc { "gable_zinc" } else { "gable_roof" },
            BoxYaw::Deg90,
        )
    } else {
        (
            if is_zinc { "gable_zinc" } else { "gable_roof" },
            BoxYaw::Deg0,
        )
    };
    Some((end, envelope, pitched_kind.into(), yaw))
}

fn pose_yaw_slot(rot: Quat) -> u32 {
    let fwd = rot * Vec3::Z;
    if fwd.z > 0.5 {
        0
    } else if fwd.x > 0.5 {
        1
    } else if fwd.z < -0.5 {
        2
    } else {
        3
    }
}

fn building_window_seed(weather_anchor: [i32; 2]) -> u32 {
    mix32(
        (weather_anchor[0] as u32).wrapping_mul(0x9e37_79b9)
            ^ (weather_anchor[1] as u32).wrapping_mul(0xc2b2_ae3d),
    )
}

fn standalone_window_asset<'a>(
    library: &'a AssetsByName,
    weather_anchor: [i32; 2],
    bay_index: u32,
) -> Option<&'a LibraryAsset> {
    let base_seed = building_window_seed(weather_anchor) as usize;
    let idx = base_seed.wrapping_add(bay_index as usize) % pack::WINDOW_INTERIOR_VARIANTS.len();
    library
        .get(pack::WINDOW_INTERIOR_VARIANTS[idx])
        .or_else(|| library.get("window"))
}

fn facade_window_asset<'a>(
    library: &'a AssetsByName,
    kind: &str,
    pose: Transform,
    weather_anchor: [i32; 2],
    bay_index: u32,
) -> Option<&'a LibraryAsset> {
    let base_seed = building_window_seed(weather_anchor) as usize;
    let face_slot = pose_yaw_slot(pose.rotation) as usize;
    let slot = base_seed
        .wrapping_add(bay_index as usize)
        .wrapping_add(face_slot);
    match kind {
        "wall" => {
            let name = pack::WALL_WINDOW_VARIANTS[slot % pack::WALL_WINDOW_VARIANTS.len()];
            library.get(name).or_else(|| library.get("wall_windows"))
        }
        "masonry" => {
            let name = pack::MASONRY_WINDOW_VARIANTS[slot % pack::MASONRY_WINDOW_VARIANTS.len()];
            library
                .get(name)
                .or_else(|| library.get("masonry_windows"))
                .or_else(|| library.get("wall_windows"))
        }
        _ => None,
    }
}

/// Only authored tree slots use the large crowns. A shot through the stem
/// still drives the original fall/stump transition for both paired meshes.
fn planted_species(mut inst: Instance, library: &AssetsByName, profile: Option<usize>) -> Instance {
    if let Some(form) = profile {
        let tree = &CONIFERS[form];
        if library.contains_key(tree.crown[0]) && library.contains_key(tree.limbs) {
            inst.kind = tree.crown[0].into();
            return inst;
        }
    }
    let [x, z] = inst.weather_anchor;
    let seed = mix32((x as u32).wrapping_mul(0x9e37) ^ z as u32);
    let name = if seed % 5 < 2 { "range_birch" } else { "range_ash" };
    if library.contains_key(name) {
        inst.kind = name.into();
        // Keep the mature canopy below the commander, even on a tall
        // seed. The two parts of the tree share this transform.
        inst.pose.scale.y = inst.pose.scale.y.min(70.0);
        inst.pose.translation.y -= 0.72;
    }
    inst
}

pub(super) fn foliage_cutout(bytes: &[u8; 1_398_100]) -> Image {
    render::tex::tile_image(render::look::Tile {
        size: 512,
        mips: 10,
        rgba: super::grass::leaf_mips(bytes),
    }, true)
}

fn spawn_instances(
    commands: &mut Commands,
    library: &AssetsByName,
    instances: Vec<Instance>,
    out_entities: &mut Vec<Entity>,
) {
    spawn_with_segments(commands, library, instances, out_entities, None);
}

fn spawn_with_segments(
    commands: &mut Commands,
    library: &AssetsByName,
    instances: Vec<Instance>,
    out_entities: &mut Vec<Entity>,
    mut segments: Option<&mut Vec<Bounds>>,
) {
    for i in instances {
        let custom = match (i.kind.as_str(), i.pose.scale.to_array()) {
            ("window", [80.0, 24.0, 80.0]) => library.get("range_cabin"),
            ("zinc", [112.0, 6.0, 142.0]) => library.get("range_gallery"),
            ("rail", [4.0, 41.0, 4.0]) => library.get("range_mast"),
            _ => None,
        };
        let Some(asset) = (if custom.is_some() {
            custom
        } else if i.kind == "window" {
            standalone_window_asset(library, i.weather_anchor, i.bay_index)
        } else {
            library.get(&i.kind)
        }) else {
            continue;
        };
        let fixed_form = studio_trees::fixed(&i.kind);
        let is_pine = fixed_form.is_some() || matches!(i.kind.as_str(), "pine" | "pine_mid" | "pine_far");
        let bark = match i.kind.as_str() {
            "range_ash" => Some("range_ash_bark"),
            "range_birch" => Some("range_birch_bark"),
            _ if is_pine => Some("pine_trunk"),
            _ => None,
        };
        let initial_lod = match i.kind.as_str() {
            "pine_mid" => 1,
            "pine_far" => 2,
            _ => 0,
        };
        let asset = if is_pine && fixed_form.is_none() {
            conifer_at(library, i.pose.translation, initial_lod).unwrap_or(asset)
        } else { asset };
        let material = if let Some(tones) = asset.foliage_tones.as_ref() {
            let tone = pack::foliage_tone_index(
                i.pose.translation.x.floor() as i32,
                i.pose.translation.z.floor() as i32,
            );
            tones[tone].clone()
        } else if let Some(variants) = asset.arch_variants.as_ref() {
            let idx = pack::arch_weather_index(i.weather_anchor[0], i.weather_anchor[1]);
            variants[idx].clone()
        } else {
            asset.material.clone()
        };
        let base_scale = i.pose.scale;
        let mut spawn_pose = i.pose;
        if is_pine {
            spawn_pose.scale = pine_crown_scale(base_scale, initial_lod, i.crown_gain);
        }
        let mut entity = commands.spawn((
            WorldProp,
            Mesh3d(i.carved.unwrap_or_else(|| asset.mesh.clone())),
            spawn_pose,
            Visibility::Inherited,
        ));
        if let Some(handle) = asset.stone.as_ref() {
            entity.insert((MeshMaterial3d(handle.clone()), StoneSource(material)));
        } else {
            entity.insert(MeshMaterial3d(material));
        }
        if bark.is_some() {
            entity.insert(bevy::mesh::MeshTag(CROWN_TAG));
            if reflectors::tag_trees() {
                entity.insert(if is_pine {
                    reflectors::TreePart::Needles
                } else {
                    reflectors::TreePart::Broadleaf
                });
            }
        } else if matches!(i.kind.as_str(), "pine_stump" | "pine_trunk")
            && reflectors::tag_trees()
        {
            // The short standalone trunk is the fallback stump in smaller kits.
            entity.insert(reflectors::TreePart::Stump);
        }
        if bark.is_some() && library.contains_key("range_fir") {
            entity.insert(bevy::light::TransmittedShadowReceiver);
        }
        if i.kind.starts_with("rubble_skirt") {
            entity.insert(BreachRubble);
        }
        if !asset.cast_shadow {
            entity.insert(bevy::light::NotShadowCaster);
        }
        let is_boulder = i.kind.starts_with("boulder");
        // Pair `wall` and `masonry` bays with synthesized `WindowInterior` casement panes
        // as a child entity so transforms, damage teardown, and F3 voxel toggles stay in lockstep.
        if let Some(win_asset) =
            facade_window_asset(library, &i.kind, i.pose, i.weather_anchor, i.bay_index)
        {
            let window_center = i.pose.transform_point(Vec3::new(0.5, 0.55, 1.0));
            let outward = i.pose.rotation * Vec3::Z;
            let spill_pos = window_center + outward * 4.5;
            let win_seed = mix32(
                (window_center.x.round() as i32 as u32).wrapping_mul(0x9e37_79b9)
                    ^ (window_center.y.round() as i32 as u32).wrapping_mul(0x85eb_ca6b)
                    ^ (window_center.z.round() as i32 as u32).wrapping_mul(0xc2b2_ae3d),
            );
            entity.with_children(|parent| {
                let mut pane = parent.spawn((
                    WorldProp,
                    FacadeWindow {
                        spill_pos,
                        seed: win_seed,
                    },
                    Mesh3d(win_asset.mesh.clone()),
                    MeshMaterial3d(win_asset.material.clone()),
                    Transform::IDENTITY,
                    Visibility::Inherited,
                ));
                if !win_asset.cast_shadow {
                    pane.insert(bevy::light::NotShadowCaster);
                }
            });
        }
        let owner = entity.id();
        out_entities.push(owner);
        if let (Some(boxes), Some(b)) = (segments.as_deref_mut(), i.segment) {
            boxes.push(b);
        }
        let mut stem = None;

        // Pair alpha-masked pine crowns with the opaque solid `pine_trunk` at the exact same base transform & slot.
        if let Some(name) = bark {
            if let Some(trunk) = library.get(name) {
                let limbs = if is_pine {
                    let tree = fixed_form.map_or_else(
                        || conifer_style(library, i.pose.translation), |form| &CONIFERS[form],
                    );
                    library.get(tree.limbs)
                } else {
                    None
                };
                let timber = if initial_lod == 0 { limbs.unwrap_or(trunk) } else { trunk };
                let mut trunk_entity = commands.spawn((
                    WorldProp,
                    Mesh3d(timber.mesh.clone()),
                    MeshMaterial3d(trunk.material.clone()),
                    i.pose,
                    Visibility::Inherited,
                    Plant {
                        rest: i.pose.rotation,
                        base_scale,
                        crown_gain: 1.,
                        lod: 0,
                        pine: false,
                        fixed_form: None,
                        stem: None,
                        trunk: true,
                        rigid: false,
                        wind_tick: i32::MIN,
                    },
                ));
                if reflectors::tag_trees() {
                    // Keep the role when a cut removes Plant and starts FallingPine.
                    trunk_entity.insert(reflectors::TreePart::Timber);
                }
                if !trunk.cast_shadow {
                    trunk_entity.insert(bevy::light::NotShadowCaster);
                }
                if limbs.is_some() {
                    stem = Some(trunk_entity.id());
                }
                out_entities.push(trunk_entity.id());
            }
        }
        if is_boulder || bark.is_some() || matches!(i.kind.as_str(), "grass" | "shrub") {
            commands.entity(owner).insert(Plant {
                rest: i.pose.rotation,
                base_scale,
                crown_gain: i.crown_gain,
                lod: initial_lod,
                pine: is_pine,
                fixed_form,
                stem,
                trunk: false,
                rigid: is_boulder,
                wind_tick: i32::MIN,
            });
            refresh_plant_budget();
        }
    }
}

fn breach_rubble_kinds(library: &AssetsByName) -> Vec<&'static str> {
    ["rubble_skirt_01", "rubble_skirt_02", "rubble_skirt_03"]
        .into_iter()
        .filter(|name| library.contains_key(*name))
        .collect()
}

fn probe_voxel(mask: &Mask, sim_world: Option<&voxel::World>, p: [i32; 3]) -> u32 {
    if mask.window.holds(p) {
        mask.cell(p)
    } else if let Some(world) = sim_world {
        if p[0] >= 0 && p[1] >= 0 && p[2] >= 0 {
            u32::from(sim_core::blast::material(world, p))
        } else {
            0
        }
    } else {
        0
    }
}

fn find_rubble_ground_y(
    mask: &Mask,
    sim_world: Option<&voxel::World>,
    tops: &[u16],
    x: i32,
    z: i32,
    base_y: i32,
) -> Option<i32> {
    let hi_y = base_y + 2;
    let lo_y = (base_y - 12).max(1);
    for y in (lo_y..=hi_y).rev() {
        if probe_voxel(mask, sim_world, [x, y, z]) == 0
            && probe_voxel(mask, sim_world, [x, y - 1, z]) != 0
        {
            return Some(y);
        }
    }
    // When lower wall courses still stand on solid ground, anchor the rubble skirt cleanly at the grounded wall foot.
    if base_y >= 1 && probe_voxel(mask, sim_world, [x, base_y - 1, z]) != 0 {
        return Some(base_y);
    }
    let w = mask.window;
    if w.holds([x, w.origin[1], z]) && !tops.is_empty() {
        let top = tops[(x as u32 % w.dims[0] + w.dims[0] * (z as u32 % w.dims[2])) as usize] as i32;
        if top >= lo_y && top <= base_y + 4 {
            return Some(top);
        }
    }
    None
}

/// Deterministically spawn 2-3 rotated/scaled rubble skirt piles anchored to the breach base
/// whenever an architectural `ArchBay` transitions from intact to damaged/breached.
#[allow(clippy::too_many_arguments)]
fn append_breach_rubble_skirts(
    library: &AssetsByName,
    bounds: Bounds,
    raw_mat: u16,
    kind: &str,
    mask: &Mask,
    sim_world: Option<&voxel::World>,
    tops: &[u16],
    out: &mut Vec<Instance>,
) {
    if kind.starts_with("deck") || kind == "rail" || reserved_profile(kind) || out.len() >= MAX_PROPS {
        return;
    }
    let rubble_kinds = breach_rubble_kinds(library);
    if rubble_kinds.is_empty() {
        return;
    }

    let ext = [0, 1, 2].map(|i| (bounds.hi[i] - bounds.lo[i]).max(1));
    let vol = i64::from(ext[0]) * i64::from(ext[1]) * i64::from(ext[2]);
    let step = if vol > 4096 { 2 } else { 1 };
    let nib = terrain_nibble(raw_mat);
    let y_span = mask.window.span(1);
    let mut sum_x = 0i64;
    let mut sum_z = 0i64;
    let mut missing = 0i64;
    let mut z = bounds.lo[2];
    while z < bounds.hi[2] {
        let mut y = bounds.lo[1];
        while y < bounds.hi[1] {
            let mut x = bounds.lo[0];
            while x < bounds.hi[0] {
                let intact_cell = if y >= y_span.start && y < y_span.end && mask.window.holds([x, y, z]) {
                    mask.cell([x, y, z]) == nib
                } else if let Some(world) = sim_world {
                    sim_core::blast::material(world, [x, y, z]) == raw_mat
                } else {
                    false
                };
                if !intact_cell {
                    sum_x += i64::from(x);
                    sum_z += i64::from(z);
                    missing += 1;
                }
                x += step;
            }
            y += step;
        }
        z += step;
    }
    if missing == 0 {
        return;
    }
    let bx = (sum_x / missing) as i32;
    let bz = (sum_z / missing) as i32;

    let seed = mix32(
        (bounds.lo[0] as u32).wrapping_mul(0x9e37_79b9)
            ^ (bounds.lo[1] as u32).wrapping_mul(0x85eb_ca6b)
            ^ (bounds.lo[2] as u32).wrapping_mul(0xc2b2_ae3d)
            ^ (bounds.hi[0] as u32).wrapping_mul(0x27d4_eb2f),
    );
    let pile_count = 2 + (seed & 1) as usize;
    let max_span = ext[0].max(ext[2]).max(6) as f32;

    for pi in 0..pile_count {
        if out.len() >= MAX_PROPS {
            break;
        }
        let s = mix32(seed.wrapping_add((pi as u32 + 1).wrapping_mul(0x9e37_79b9)));
        let angle = (s & 1023) as f32 * (std::f32::consts::TAU / 1024.0);
        let radius = if pi == 0 {
            ((s >> 10) & 3) as f32 * 0.75
        } else {
            3.0 + ((s >> 10) & 7) as f32 * 0.70
        };
        let px = bx + (angle.cos() * radius).round() as i32;
        let pz = bz + (angle.sin() * radius).round() as i32;
        let Some(ground_y) = find_rubble_ground_y(mask, sim_world, tops, px, pz, bounds.lo[1]) else {
            continue;
        };
        let width = (5.0 + ((s >> 14) & 15) as f32 * 0.35).min(max_span);
        let depth = width * (0.78 + ((s >> 18) & 7) as f32 * 0.06);
        let height = 2.6 + ((s >> 21) & 15) as f32 * 0.22;
        let yaw = ((s >> 3) & 1023) as f32 * (std::f32::consts::TAU / 1024.0);
        let chosen = rubble_kinds[(pi + ((s >> 25) as usize)) % rubble_kinds.len()];
        out.push(Instance::simple(
            chosen,
            Transform::from_translation(Vec3::new(
                px as f32 + 0.5,
                ground_y as f32 - 0.15,
                pz as f32 + 0.5,
            ))
            .with_rotation(Quat::from_rotation_y(yaw))
            .with_scale(Vec3::new(width, height, depth)),
        ));
    }
}

fn plant(out: &mut Vec<Instance>, kind: &str, at: Vec3, width: f32, height: f32, seed: u32) {
    if out.len() >= MAX_PROPS {
        return;
    }
    let (sx, sz) = if kind == "shrub" {
        let rx = 0.88 + ((seed >> 17) & 15) as f32 * 0.018;
        let rz = 0.88 + ((seed >> 21) & 15) as f32 * 0.018;
        (width * rx, width * rz)
    } else {
        (width, width)
    };
    out.push(Instance::simple(
        kind,
        Transform::from_translation(at)
            .with_rotation(Quat::from_rotation_y((seed & 1023) as f32 * 0.00614))
            .with_scale(Vec3::new(sx, height, sz)),
    ));
}

fn plant_pine(
    out: &mut Vec<Instance>,
    base_at: Vec3,
    base_width: f32,
    base_height: f32,
    var: PineVariation,
) {
    if out.len() >= MAX_PROPS {
        return;
    }
    let at = Vec3::new(
        base_at.x + var.jitter_xz.x,
        base_at.y + var.base_sink,
        base_at.z + var.jitter_xz.y,
    );
    let width = base_width * var.width_scale;
    let height = base_height * var.height_scale;
    out.push(Instance::simple(
        "pine",
        Transform::from_translation(at)
            .with_rotation(var.rest_rotation())
            .with_scale(Vec3::new(width, height, width)),
    ));
}

fn plant_boulder(out: &mut Vec<Instance>, kind: &str, at: Vec3, width: f32, height: f32, seed: u32) {
    if out.len() >= MAX_PROPS {
        return;
    }
    let sx = width * (0.88 + ((seed >> 17) & 15) as f32 * 0.018);
    let sz = width * (0.88 + ((seed >> 21) & 15) as f32 * 0.018);
    out.push(Instance::simple(
        kind,
        Transform::from_translation(at)
            .with_rotation(Quat::from_rotation_y((seed & 1023) as f32 * 0.00614))
            .with_scale(Vec3::new(sx, height, sz)),
    ));
}

struct ForestEval {
    inst: Instance,
    centre: [i32; 2],
    anchor: [i32; 3],
    base_y: i32,
    tree_height: i32,
    top_y: i32,
    clipped: bool,
    width: f32,
    seed: u32,
    leaves: i32,
    rows: Vec<([i32; 3], i32)>,
}

impl ForestEval {
    // Match the distant crown even after an edit leaves only part of
    // the canopy. Keep the physical footprint and surviving leaf fraction.
    fn with_crown(mut self, map: Option<&RangeLayout>) -> Self {
        if let Some(map) = map.filter(|m| m.scattered_forest) {
            let width = range_fringes::crown::forest_width;
            let [x, _, z] = self.anchor;
            let single = pine_variation(x, z);
            let stand = grove_variation(x, z);
            let habitat = range_fringes::crown::stand_spread(map, x, z);
            self.inst.crown_gain = range_fringes::crown::crown_gain(x, z, habitat);
            let spread = stand.width_scale / single.width_scale * habitat;
            let ratio = spread * width(self.tree_height, true) / width(self.tree_height, false);
            self.inst.pose.scale.x *= ratio;
            let height = range_fringes::crown::stand_height(stand.height_scale, habitat);
            self.inst.pose.scale.y *= height / single.height_scale;
            self.inst.pose.scale.z *= ratio;
            // A stump reuses the recorded width with the stock transform.
            self.width *= spread;
        }
        self
    }
}

fn eval_forest_cell(
    mask: &Mask,
    tops: &[u16],
    zones: &[modding::range::RangeZone],
    map: Option<&RangeLayout>,
    cx: i32,
    cz: i32,
) -> Option<ForestEval> {
    let w = mask.window;
    let (x, z, seed, h) = if map.is_some_and(|m| m.scattered_forest || m.forest_regions.is_some()) {
        let site = modding::range::TreeSite::in_cell(map, cx.try_into().ok()?, cz.try_into().ok()?)?;
        (site.x as i32, site.z as i32, site.seed, site.height as i32)
    } else {
        let (x, z, seed) = super::range_woods::stock_pine(cx, cz);
        (x, z, seed, 19 + ((seed >> 13) % 18) as i32)
    };
    // Validate horizontal X/Z footprint BEFORE indexing toroidal `tops` (`P2-1.3`).
    if !w.holds([x - 8, w.origin[1], z - 8]) || !w.holds([x + 8, w.origin[1], z + 8]) {
        return None;
    }
    let surface = |u: i32, v: i32| {
        tops[(u as u32 % w.dims[0] + w.dims[0] * (v as u32 % w.dims[2])) as usize] as i32
    };
    let pad = |u, v| zones.iter().any(|zone| zone.contains([u, v], 0));
    let (mut ax, mut az, mut top) = (x, z, surface(x, z));
    let clipped = pad(x, z);
    if clipped {
        let (u, v, tip) = [(-1, 0), (1, 0), (0, -1), (0, 1)]
            .into_iter()
            .find_map(|(dx, dz)| {
                let (u, v) = (x + dx, z + dz);
                if pad(u, v) {
                    return None;
                }
                let high = surface(u, v);
                (high - 5..high)
                    .rev()
                    .find(|&y| mask.cell([u, y, v]) == 5)
                    .map(|y| (u, v, y + 5))
            })?;
        (ax, az, top) = (u, v, tip);
    } else if mask.cell([x, top - 1, z]) != 4 {
        // Tolerate 1..3 stray debris cells resting atop the tree tip without reverting the whole pine (`P2-1.3`).
        let found_tip = (top - 4..top)
            .rev()
            .find(|&y| w.holds([x, y, z]) && mask.cell([x, y, z]) == 4);
        top = found_tip? + 1;
    }
    let base = top - h;
    if !w.holds([x - 8, base - 1, z - 8]) || !w.holds([x + 8, top - 1, z + 8]) {
        return None;
    }
    let mut root = base;
    while root < base + 5 && matches!(mask.cell([ax, root, az]), 1 | 6 | 7) {
        root += 1;
    }
    eval_forest_slot_standing(mask, [x, z], seed, [ax, root, az], base, h, top, clipped)
        .map(|ev| ev.with_crown(map))
}

/// Evaluate a standing procedural pine against its immutable original `anchor`, `base_y`,
/// `tree_height`, and `top_y` — completely independent of `gas.terrain_column_top` so
/// grazing the tip or outer leaves never shifts `base_y` or nukes the tree (`Phase 14D`).
#[allow(clippy::too_many_arguments)]
fn eval_forest_slot_standing(
    mask: &Mask,
    [x, z]: [i32; 2],
    seed: u32,
    anchor: [i32; 3],
    base_y: i32,
    tree_height: i32,
    top_y: i32,
    clipped: bool,
) -> Option<ForestEval> {
    let w = mask.window;
    let [ax, root, az] = anchor;
    if !w.holds([x - 8, base_y - 1, z - 8]) || !w.holds([x + 8, top_y - 1, z + 8]) {
        return None;
    }
    if !matches!(mask.cell([ax, root - 1, az]), 1 | 6 | 7)
        || !(root..top_y - 4).all(|y| mask.cell([ax, y, az]) == 5)
    {
        return None;
    }
    let mut rows = Vec::new();
    let mut leaves = 0;
    let mut expected = 0;
    for dy in 0..tree_height {
        let radius = if dy > 5 {
            ((tree_height - dy) / 3 + (dy % 5) / 2).clamp(1, 9)
        } else {
            0
        };
        for dz in -radius.max(1)..=radius.max(1) {
            let mut start = None;
            for dx in -radius.max(1)..=radius.max(1) + 1 {
                let trunk = dx.abs() <= 1 && dz.abs() <= 1 && dy < tree_height - 4;
                let leaf = !trunk && dx * dx + dz * dz < radius * radius;
                // The extra dx is only a sentinel that closes the current run.
                let owned = (trunk || leaf)
                    && mask.cell([x + dx, base_y + dy, z + dz]) == if trunk { 5 } else { 4 };
                expected += i32::from(leaf);
                leaves += i32::from(leaf && owned);
                if owned {
                    start.get_or_insert(x + dx);
                } else if let Some(first) = start.take() {
                    rows.push(([first, base_y + dy, z + dz], x + dx));
                }
            }
        }
    }
    if expected <= 0 || leaves * (if clipped { 4 } else { 2 }) < expected {
        return None;
    }
    let width = range_fringes::crown::forest_width(tree_height, false)
        * (leaves as f32 / expected as f32).sqrt();
    let var = pine_variation(ax, az);
    let mut tmp = Vec::with_capacity(1);
    plant_pine(
        &mut tmp,
        Vec3::new(ax as f32 + 0.5, root as f32, az as f32 + 0.5),
        width,
        (top_y - root) as f32,
        var,
    );
    Some(ForestEval {
        inst: tmp.pop()?,
        centre: [x, z],
        anchor,
        base_y,
        tree_height,
        top_y,
        clipped,
        width,
        seed,
        leaves,
        rows,
    })
}

/// Evaluate an authored `PlantedTree` with partial-damage tolerance consistent with
/// `ForestCell`: stem core intact + >=50% stem/crown surviving keeps the 3D pine standing,
/// masking ONLY voxels that are currently present (`mat=5` stem, `mat=4` crown).
fn eval_planted_tree_standing(
    mask: &Mask,
    world: &voxel::World,
    root: Bounds,
    crowns: &[Bounds],
    origin: [i32; 3],
    width: f32,
    height: f32,
    seed: u32,
) -> Option<(Instance, i32, i32, Vec<([i32; 3], i32)>)> {
    let w = mask.window;
    let cell = |p| probe_voxel(mask, Some(world), p);
    if cell([origin[0], origin[1] - 1, origin[2]]) == 0
        || !(root.lo[1]..root.hi[1]).all(|y| cell([origin[0], y, origin[2]]) == 5)
    {
        return None;
    }
    let mut rows = Vec::new();
    let mut stem_present = 0i32;
    let mut stem_expected = 0i32;
    for z in root.lo[2]..root.hi[2] {
        for y in root.lo[1]..root.hi[1] {
            let mut start = None;
            for x in root.lo[0]..=root.hi[0] {
                let inside = x < root.hi[0];
                let owned = inside && cell([x, y, z]) == 5;
                stem_expected += i32::from(inside);
                stem_present += i32::from(owned);
                if owned && w.holds([x, y, z]) {
                    start.get_or_insert(x);
                } else if let Some(first) = start.take() {
                    rows.push(([first, y, z], x));
                }
            }
        }
    }
    if stem_expected <= 0 || stem_present * 2 < stem_expected {
        return None;
    }
    let mut leaves = 0i32;
    let mut expected = 0i32;
    for cb in crowns {
        for z in cb.lo[2]..cb.hi[2] {
            for y in cb.lo[1]..cb.hi[1] {
                let mut start = None;
                for x in cb.lo[0]..=cb.hi[0] {
                    let inside = x < cb.hi[0];
                    let owned = inside && cell([x, y, z]) == 4;
                    expected += i32::from(inside);
                    leaves += i32::from(owned);
                    if owned && w.holds([x, y, z]) {
                        start.get_or_insert(x);
                    } else if let Some(first) = start.take() {
                        rows.push(([first, y, z], x));
                    }
                }
            }
        }
    }
    if expected <= 0 || leaves * 2 < expected {
        return None;
    }
    let _ = seed;
    let scaled_w = width * (leaves as f32 / expected as f32).sqrt();
    let var = pine_variation(origin[0], origin[2]);
    let mut tmp = Vec::with_capacity(1);
    plant_pine(
        &mut tmp,
        Vec3::from(origin.map(|v| v as f32)),
        scaled_w,
        height,
        var,
    );
    Some((tmp.pop()?, leaves, expected, rows))
}

/// Build a stump instance (`pine_stump` if present in `WKM3`, else a short scaled `pine_trunk`
/// fallback) anchored at `anchor` while ground support remains solid. Masks ONLY remaining
/// `mat == 5` wood voxels physically covered by the stump (`strict mask invariant`).
fn eval_stump(
    mask: &Mask,
    library: &AssetsByName,
    anchor: [i32; 3],
    width: f32,
    seed: u32,
) -> Option<(Instance, Vec<([i32; 3], i32)>)> {
    let w = mask.window;
    let [ax, root, az] = anchor;
    if !w.holds([ax, root - 1, az]) || mask.cell([ax, root - 1, az]) == 0 {
        return None;
    }
    let mut rows = Vec::new();
    for dy in 0..3 {
        let y = root + dy;
        for dz in -1..=1 {
            let z = az + dz;
            let mut start = None;
            for dx in -1..=2 {
                let x = ax + dx;
                let owned = dx <= 1 && w.holds([x, y, z]) && mask.cell([x, y, z]) == 5;
                if owned {
                    start.get_or_insert(x);
                } else if let Some(first) = start.take() {
                    rows.push(([first, y, z], x));
                }
            }
        }
    }
    let _ = seed;
    let var = pine_variation(ax, az);
    let eff_width = width * var.width_scale;
    let (kind, sx, sy) = if library.contains_key("pine_stump") {
        ("pine_stump", (eff_width * 0.42).clamp(3.2, 7.5), 3.8)
    } else if library.contains_key("pine_trunk") {
        ("pine_trunk", (eff_width * 1.15).clamp(7.0, 18.0), 3.8)
    } else {
        return None;
    };
    let inst = Instance::simple(
        kind,
        Transform::from_translation(Vec3::new(
            ax as f32 + 0.5 + var.jitter_xz.x,
            root as f32 + var.base_sink,
            az as f32 + 0.5 + var.jitter_xz.y,
        ))
        .with_rotation(Quat::from_rotation_y(var.yaw))
        .with_scale(Vec3::new(sx, sy, sx)),
    );
    Some((inst, rows))
}

/// Choose a horizontal fall direction away from the nearest crushing unit or blast.
fn choose_fall_direction(sim: &BlastRange, anchor: [i32; 3], seed: u32) -> Vec3 {
    let pos = Vec3::new(anchor[0] as f32 + 0.5, anchor[1] as f32, anchor[2] as f32 + 0.5);
    let mut nearest: Option<(f32, Vec3)> = None;
    let mut consider = |src: Vec3| {
        let delta = Vec3::new(pos.x - src.x, 0.0, pos.z - src.z);
        let d2 = delta.length_squared();
        if d2 > 0.25 && d2 <= 96.0 * 96.0 && nearest.is_none_or(|(best, _)| d2 < best) {
            nearest = Some((d2, delta.normalize()));
        }
    };
    for u in &sim.units {
        if u.status.alive {
            consider(moving::pose(u).pos);
        }
    }
    if sim.physical_gun() {
        consider(moving::pose(&sim.gun).pos);
    }
    for impact in &sim.battle.impacts {
        consider(Vec3::from(impact.at.map(|v| v as f32)));
    }
    if let Some(impact) = sim.impact {
        consider(Vec3::from(impact.map(|v| v as f32)));
    }
    if let Some((_, dir)) = nearest {
        return dir;
    }
    let yaw = ((seed.wrapping_mul(0x9e37_79b9) >> 22) as f32) * (std::f32::consts::TAU / 1024.0);
    Vec3::new(yaw.cos(), 0.0, yaw.sin()).normalize_or(Vec3::X)
}

#[cfg(test)]
fn forest(
    mask: &mut Mask,
    tops: &[u16],
    zones: &[modding::range::RangeZone],
    out: &mut Vec<Instance>,
) {
    let w = mask.window;
    for cz in w.origin[2].div_euclid(28)..=(w.span(2).end - 1).div_euclid(28) {
        for cx in w.origin[0].div_euclid(28)..=(w.span(0).end - 1).div_euclid(28) {
            if let Some(ev) = eval_forest_cell(mask, tops, zones, None, cx, cz) {
                for (p, end) in ev.rows {
                    mask.mark_row(p, end);
                }
                out.push(ev.inst);
            }
        }
    }
}

fn road_list(roads: &[modding::range::RangeRoad], x: i32, z: i32) -> bool {
    let point = Vec2::new(x as f32, z as f32);
    roads.iter().any(|r| {
        r.points.windows(2).any(|s| {
            let [a, b] = [0, 1].map(|i| Vec2::from(s[i].map(|v| v as f32)));
            let v = b - a;
            let t = ((point - a).dot(v) / v.length_squared().max(1.0)).clamp(0.0, 1.0);
            point.distance_squared(a + t * v) < (0.5 * r.width as f32 + 6.).powi(2)
        })
    })
}

fn eval_ground_cell(
    env: GroundEnv<'_>,
    library: &AssetsByName,
    mask: &Mask,
    tops: &[u16],
    i: i32,
    j: i32,
) -> Option<(Instance, [i32; 3], u32)> {
    let w = mask.window;
    let seed = mix32((i as u32).wrapping_mul(0x9e37_79b9) ^ (j as u32).wrapping_mul(0x85eb_ca6b));
    let (x, z) = (
        i * 16 + 1 + (seed % 14) as i32,
        j * 16 + 1 + ((seed >> 5) % 14) as i32,
    );
    if !w.holds([x - 6, w.origin[1], z - 6]) || !w.holds([x + 6, w.origin[1], z + 6]) {
        return None;
    }
    if env.exclude_default_lane
        && ((x < 268 && (318..=355).contains(&z))
            || ((252..=268).contains(&x) && (287..=387).contains(&z)))
    {
        return None;
    }
    let height = |ux: i32, uz: i32| {
        tops[(ux as u32 % w.dims[0] + w.dims[0] * (uz as u32 % w.dims[2])) as usize] as i32
    };
    let y = height(x, z);
    if !w.holds([x - 6, y - 3, z - 6])
        || !w.holds([x + 6, y + 3, z + 6])
        || mask.cell([x, y, z]) != 0
    {
        return None;
    }
    let mat = mask.cell([x, y - 1, z]);
    // Never spawn on blast-scarred rock/concrete (`12`), damaged steel (`9, 10`), or masked prop cells!
    if !matches!(mat, 1 | 6 | 7) {
        return None;
    }
    let addr_check = |p: [i32; 3]| -> bool {
        let [nx, ny, nz] = w.dims;
        let (u, v, q) = (p[0] as u32 % nx, p[1] as u32 % ny, p[2] as u32 % nz);
        let brick = ((u >> 3) + (nx >> 3) * ((v >> 3) + (ny >> 3) * (q >> 3))) as usize;
        let addr = mask.bits[brick] as usize;
        if addr == 0 {
            return false;
        }
        let bit = (u & 7) + 8 * ((v & 7) + 8 * (q & 7));
        (mask.bits[addr + (bit / 32) as usize] & (1u32 << (bit & 31))) != 0
    };
    if addr_check([x, y - 1, z]) {
        return None;
    }

    let slope = (height(x - 2, z) - height(x + 2, z))
        .abs()
        .max((height(x, z - 2) - height(x, z + 2)).abs());
    let shelf = matches!(mat, 1 | 6 | 7)
        && slope <= 6
        && [(16, 0), (-16, 0), (0, 16), (0, -16)]
            .iter()
            .any(|&(dx, dz)| {
                let p = [x + dx, y + 10, z + dz];
                w.holds(p) && mask.cell(p) == 6
            });

    let site = super::grass::habitat(x, z);
    let roll = (mix32(seed ^ 0xa754_b6e1) >> 8) as f32 / 16_777_216.0;
    let family = site.clump * site.clump;
    // Probe only columns inside the already validated footprint. The raw top
    // survives replacement of tree voxels by their WKM3 canopy.
    let woodland = mat == 7
        && [(6, 0), (-6, 0), (0, 6), (0, -6)].iter().any(|&(dx, dz)| {
            let tip = [x + dx, height(x + dx, z + dz) - 1, z + dz];
            tip[1] > y + 3 && w.holds(tip) && matches!(mask.cell(tip), 4 | 5)
        });
    let shelter = if woodland || shelf { 0.45 } else { 0.0 };
    let shrub = family * (0.20 * site.edge + 0.12 * site.cover + shelter);
    let mut boulder_kinds = [""; 5];
    let mut boulder_len = 0usize;
    for cand in [
        "boulder",
        "boulder_slab",
        "boulder_angular",
        "boulder_tall",
        "boulder_flat",
    ] {
        if library.contains_key(cand) {
            boulder_kinds[boulder_len] = cand;
            boulder_len += 1;
        }
    }
    let b_kind = if boulder_len > 0 {
        boulder_kinds[((seed >> 10) as usize) % boulder_len]
    } else {
        "boulder"
    };
    let (kind, width, h, is_rock) = match mat {
        _ if shelf && roll < 0.06 + 0.66 * family => (b_kind, 7.2, 4.4, true),
        6 if (slope > 0 || y > env.ground_level + 3) && slope <= 6 && roll < 0.04 + 0.54 * family => {
            (b_kind, 5.4, 3.3, true)
        }
        7 if slope <= 2 && roll > 1.0 - shrub => ("shrub", 6.0, 4.0, false),
        7 if slope <= 2 && roll < 0.58 * site.cover => ("grass", 4.0, 2.8, false),
        _ => return None,
    };

    if road_list(env.roads, x, z)
        || (x >= env.clear_min[0]
            && z >= env.clear_min[1]
            && x < env.clear_max[0]
            && z < env.clear_max[1])
    {
        return None;
    }

    let size = 0.78 + ((seed >> 13) & 15) as f32 * 0.030;
    if is_rock {
        // Validate full boulder footprint across cardinal & diagonal perimeter points
        // so boulders NEVER cantilever over quarry cliff edges (`P1-4`).
        let r = ((width * size * 0.5).ceil() as i32 + 1).clamp(2, 6);
        let d = (r * 7 / 10).max(1);
        for (dx, dz) in [
            (-r, 0),
            (r, 0),
            (0, -r),
            (0, r),
            (-d, -d),
            (d, -d),
            (-d, d),
            (d, d),
        ] {
            let py = height(x + dx, z + dz);
            if (py - y).abs() > 2
                || !w.holds([x + dx, py - 1, z + dz])
                || !matches!(mask.cell([x + dx, py - 1, z + dz]), 1 | 6 | 7)
            {
                return None;
            }
        }
    }

    let mut tmp = Vec::with_capacity(1);
    let pos = Vec3::new(x as f32 + 0.5, y as f32 - 0.16, z as f32 + 0.5);
    if is_rock {
        plant_boulder(&mut tmp, kind, pos, width * size, h * size, seed);
    } else {
        plant(&mut tmp, kind, pos, width * size, h * size, seed);
    }
    Some((tmp.pop()?, [x, y, z], mat))
}

fn has_forest(map: &RangeLayout) -> bool {
    let cleared_all = map.clear_min[0] <= 10
        && map.clear_min[1] <= 10
        && map.clear_max[0] + 10 >= map.size[0] as i32
        && map.clear_max[1] + 10 >= map.size[2] as i32;
    !cleared_all && map.forest_regions.as_ref().is_none_or(|r| !r.is_empty())
}

fn enabled(
    gas: &GasInput,
    map: &RangeLayout,
    kit: Option<&pack::Kit>,
    props_suspended: bool,
) -> bool {
    !props_suspended
        && gas.terrain_valid
        && gas.params.world_quality.x > 0.5
        && gas.window.dims.iter().all(|n| *n > 0 && n % 8 == 0)
        && (kit.is_some() || has_forest(map))
}

fn enabled_default_range(gas: &GasInput, props_suspended: bool) -> bool {
    !props_suspended
        && gas.terrain_valid
        && gas.params.world_quality.x > 0.5
        && gas.window.dims.iter().all(|n| *n > 0 && n % 8 == 0)
}

/// Return `true` iff marking every row in `rows` into `mask` fits within `CAP`
/// without truncating any brick. Prevents `CAP` overflow from tearing down the whole window.
fn mask_fits_rows(mask: &Mask, rows: &[([i32; 3], i32)]) -> bool {
    if rows.is_empty() {
        return true;
    }
    let [nx, ny, nz] = mask.window.dims;
    let mut new_bricks: Vec<usize> = Vec::new();
    for &([mut x, y, z], end) in rows {
        if !mask.window.holds([x, y, z]) {
            continue;
        }
        let (v, w) = (y as u32 % ny, z as u32 % nz);
        while x < end {
            let u = x as u32 % nx;
            let brick = ((u >> 3) + (nx >> 3) * ((v >> 3) + (ny >> 3) * (w >> 3))) as usize;
            if mask.bits[brick] == 0 && !new_bricks.contains(&brick) {
                new_bricks.push(brick);
                if mask.bits.len() + new_bricks.len() * 16 > CAP {
                    return false;
                }
            }
            let n = ((end - x) as u32).min(8 - (u & 7));
            x += n as i32;
        }
    }
    true
}

fn windows_overlap(a: TerrainWindow, b: TerrainWindow) -> bool {
    a.origin[0] < b.span(0).end
        && b.origin[0] < a.span(0).end
        && a.origin[2] < b.span(2).end
        && b.origin[2] < a.span(2).end
}

fn bounds_xz_inside(b: Bounds, w: TerrainWindow) -> bool {
    b.lo[0] >= w.origin[0]
        && b.hi[0] <= w.span(0).end
        && b.lo[2] >= w.origin[2]
        && b.hi[2] <= w.span(2).end
}

fn slot_survives_window(slot: &Slot, old_w: TerrainWindow, new_w: TerrainWindow) -> bool {
    match &slot.spec {
        SlotSpec::ArchBay { orig, .. } => {
            bounds_xz_inside(*orig, old_w) && bounds_xz_inside(*orig, new_w)
        }
        SlotSpec::PitchedRoof { envelope, .. } => {
            bounds_xz_inside(*envelope, old_w) && bounds_xz_inside(*envelope, new_w)
        }
        SlotSpec::PlantedTree {
            root,
            crowns,
            origin,
            ..
        } => {
            // Clipped rows must be rebuilt as soon as any of the tree
            // moves into the local volume. Never reuse a partial mask.
            !slot.out_of_window_y
                && new_w.holds([origin[0], origin[1] - 1, origin[2]])
                && new_w.holds(root.lo)
                && new_w.holds(root.hi.map(|v| v - 1))
                && crowns
                    .iter()
                    .all(|c| new_w.holds(c.lo) && new_w.holds(c.hi.map(|v| v - 1)))
        }
        SlotSpec::ForestCell {
            centre,
            base_y,
            top_y,
            ..
        } => {
            let [x, z] = *centre;
            new_w.holds([x - 8, base_y - 1, z - 8]) && new_w.holds([x + 8, top_y - 1, z + 8])
        }
        SlotSpec::GroundProp { anchor, .. } => {
            let [x, y, z] = *anchor;
            new_w.holds([x - 6, y - 3, z - 6]) && new_w.holds([x + 6, y + 3, z + 6])
        }
    }
}

struct CapGrid {
    size: [u32; 3],
    grid: [u32; 3],
    span: std::ops::Range<i32>,
    wanted: BTreeMap<[u32; 2], Vec<[i32; 2]>>,
}

impl CapGrid {
    fn new(size: [u32; 3], span: std::ops::Range<i32>) -> Self {
        Self {
            size,
            grid: distant::grid(size),
            span,
            wanted: BTreeMap::new(),
        }
    }

    fn record(&mut self, spec: &SlotSpec, segments: Option<&[Bounds]>) {
        if let Some(boxes) = segments {
            // A solid cell between two emitted segments can still belong to DDA.
            // Never infer segment ownership from a wall's damage fingerprint.
            for &b in boxes {
                self.record_box(b, None, false);
            }
            return;
        }
        match spec {
            SlotSpec::ArchBay {
                bounds,
                was_intact: true,
                ..
            } => {
                self.record_box(*bounds, None, false);
            }
            SlotSpec::ArchBay {
                bounds,
                kind,
                solid_cells,
                cut: CutState::Drawn,
                ..
            } if reserved_profile(kind) && !solid_cells.is_empty() => {
                self.record_box(*bounds, Some(solid_cells), false);
            }
            SlotSpec::PlantedTree {
                root,
                crowns,
                stump: false,
                ..
            } => {
                self.record_box(*root, None, true);
                for &crown in crowns {
                    self.record_box(crown, None, true);
                }
            }
            SlotSpec::PitchedRoof { tiers, .. } => {
                for (piece, _, _, _) in tiers {
                    self.record_box(*piece, None, false);
                }
            }
            _ => {}
        }
    }

    fn record_box(&mut self, b: Bounds, cells: Option<&[u64]>, planted: bool) {
        let [nx, nz, step] = self.grid;
        let [width, height, depth] = self.size;
        if !planted && b.lo[1] >= self.span.start && b.hi[1] <= self.span.end {
            return;
        }
        let qx0 = b.lo[0].max(0) as u32 / step;
        let qx1 = ((b.hi[0] - 1).max(0) as u32 / step).min(nx.saturating_sub(1));
        let qz0 = b.lo[2].max(0) as u32 / step;
        let qz1 = ((b.hi[2] - 1).max(0) as u32 / step).min(nz.saturating_sub(1));
        for qz in qz0..=qz1 {
            for qx in qx0..=qx1 {
                let sx = (qx * step + step / 2).min(width - 1) as i32;
                let sz = (qz * step + step / 2).min(depth - 1) as i32;
                if !(b.lo[0]..b.hi[0]).contains(&sx) || !(b.lo[2]..b.hi[2]).contains(&sz) {
                    continue;
                }
                let mut push = |range| self.wanted.entry([qx, qz]).or_default().push(range);
                if planted {
                    // Crown meshes own the whole column across XYZ window edges.
                    push([b.lo[1], b.hi[1]]);
                    continue;
                }
                let lo = b.lo[1].max(0);
                let hi = b.hi[1].min(height as i32);
                for [a, end] in [[lo, hi.min(self.span.start)], [lo.max(self.span.end), hi]] {
                    if a >= end {
                        continue;
                    }
                    let Some(bits) = cells else {
                        push([a, end]);
                        continue;
                    };
                    // Same X-fast layout as fracture::Cells::sample and ::rows.
                    let dx = (b.hi[0] - b.lo[0]) as usize;
                    let dy = (b.hi[1] - b.lo[1]) as usize;
                    let base = (sx - b.lo[0]) as usize + dx * dy * (sz - b.lo[2]) as usize;
                    let mut start = a;
                    for y in a..end {
                        let i = base + dx * (y - b.lo[1]) as usize;
                        if !bits
                            .get(i / 64)
                            .is_some_and(|w| *w & (1u64 << (i % 64)) != 0)
                        {
                            if start < y {
                                push([start, y]);
                            }
                            start = y + 1;
                        }
                    }
                    if start < end {
                        push([start, end]);
                    }
                }
            }
        }
    }
}

/// Mask out-of-window vertical spans (tall cupolas/roof peaks above `w.span(1).end`
/// and bridge piers below `w.origin[1]`) in `gas.distant_uploads`, and restore retired
/// `4x4` columns whenever `F3`, `map_scale`, panning, or damage releases them (`P1-1`).
fn sync_distant_vertical_caps(
    sim: &BlastRange,
    gas: &mut GasInput,
    batch: &mut Batch,
    active: bool,
) {
    let size = sim.size();
    let distant_live = gas.params.distant.w > 0.5 && size[0] > 0 && size[1] > 0 && size[2] > 0;
    let mut caps = CapGrid::new(size, batch.window.span(1));
    if active && distant_live {
        for slot in &batch.slots {
            if slot.out_of_window_y && !slot.entities.is_empty() {
                caps.record(&slot.spec, slot.distant_segments.as_deref());
            }
        }
    }

    if !distant_live {
        batch.masked_distant.clear();
        batch.distant_ready = false;
        return;
    }

    // Compare the actual vertical intervals. A change of slice height can
    // keep the same x/z key while moving the part covered by a mesh.
    batch.masked_distant.sync(sim, gas, caps.wanted);
    batch.distant_ready = true;
}

fn slot_is_unchanged(
    slot: &Slot,
    library: &AssetsByName,
    mask: &Mask,
    sim_world: &voxel::World,
) -> bool {
    match &slot.spec {
        SlotSpec::ArchBay {
            bounds,
            mat,
            was_intact,
            solid_cells,
            kind,
            ..
        } => {
            if reserved_profile(kind) && solid_cells.is_empty() {
                return bay_intact(mask, Some(sim_world), *bounds, *mat, kind) == *was_intact;
            }
            if *was_intact {
                intact_with_world(mask, Some(sim_world), *bounds, *mat)
            } else {
                bay_occupancy(mask, sim_world, *bounds, *mat).eq(solid_cells.iter().copied())
            }
        }
        SlotSpec::PitchedRoof { tiers, .. } => {
            // Fully repaired tiers must also replace the previous partial
            // coverage. Whole tiers are emitted in their original order.
            slot.distant_segments.as_ref().is_none_or(|segments| {
                segments.iter().eq(tiers.iter().map(|tier| &tier.0))
            }) && tiers.iter().all(|(piece, _, mat, _)| {
                intact_with_world(mask, Some(sim_world), *piece, *mat)
            })
        }
        SlotSpec::PlantedTree {
            root,
            crowns,
            origin,
            width,
            height,
            seed,
            leaves,
            stump,
            ..
        } => {
            if *stump {
                if slot.entities.is_empty() {
                    true
                } else {
                    eval_stump(mask, library, *origin, *width, *seed)
                        .is_some_and(|(_, rows)| rows == slot.masked_rows)
                }
            } else {
                eval_planted_tree_standing(mask, sim_world, *root, crowns, *origin, *width, *height, *seed)
                    .is_some_and(|(_, next_leaves, _, _)| next_leaves == *leaves)
            }
        }
        SlotSpec::ForestCell {
            centre,
            anchor,
            base_y,
            tree_height,
            top_y,
            clipped,
            width,
            seed,
            leaves,
            stump,
            ..
        } => {
            if *stump {
                if slot.entities.is_empty() {
                    true
                } else {
                    eval_stump(mask, library, *anchor, *width, *seed)
                        .is_some_and(|(_, rows)| rows == slot.masked_rows)
                }
            } else {
                eval_forest_slot_standing(
                    mask,
                    *centre,
                    *seed,
                    *anchor,
                    *base_y,
                    *tree_height,
                    *top_y,
                    *clipped,
                )
                .is_some_and(|ev| ev.leaves == *leaves)
            }
        }
        SlotSpec::GroundProp {
            anchor,
            support_mat,
            ..
        } => {
            let [x, y, z] = *anchor;
            mask.cell([x, y, z]) == 0 && mask.cell([x, y - 1, z]) == *support_mat
        }
    }
}

fn launch_falling_pine(
    commands: &mut Commands,
    entities: &mut Vec<Entity>,
    plant_transforms: &Query<&Transform, With<Plant>>,
    sim: &BlastRange,
    anchor: [i32; 3],
    seed: u32,
    sim_t: f32,
) {
    let fall_dir = choose_fall_direction(sim, anchor, seed);
    let axis = Vec3::Y.cross(fall_dir).normalize_or(Vec3::Z);
    let fallback_pivot = Vec3::new(anchor[0] as f32 + 0.5, anchor[1] as f32, anchor[2] as f32 + 0.5);
    for entity in entities.drain(..) {
        let (pivot, rest, base_scale) = plant_transforms
            .get(entity)
            .map(|tr| (tr.translation, tr.rotation, tr.scale))
            .unwrap_or((fallback_pivot, Quat::IDENTITY, Vec3::ONE));
        commands
            .entity(entity)
            .remove::<Plant>()
            .insert(Visibility::Inherited)
            .insert(FallingPine {
                pivot,
                axis,
                rest,
                base_scale,
                angle: 0.0,
                angular_vel: 0.55,
                age: 0.0,
                max_age: 1.45,
                last_sim_t: sim_t,
            });
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_damaged_slot(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    cuts: &mut CutBudget,
    library: &AssetsByName,
    slot: &mut Slot,
    mask: &mut Mask,
    sim: &BlastRange,
    tops: &[u16],
    sim_t: f32,
    plant_transforms: &Query<&Transform, With<Plant>>,
) {
    // Handle standing-tree -> FallingPine + Stump transitions BEFORE despawning entities.
    let tree_fell = match &slot.spec {
        SlotSpec::PlantedTree {
            root,
            crowns,
            origin,
            width,
            height,
            seed,
            stump,
            ..
        } if !*stump => {
            eval_planted_tree_standing(mask, &sim.world, *root, crowns, *origin, *width, *height, *seed).is_none()
        }
        SlotSpec::ForestCell {
            centre,
            anchor,
            base_y,
            tree_height,
            top_y,
            clipped,
            seed,
            stump,
            ..
        } if !*stump => eval_forest_slot_standing(
            mask,
            *centre,
            *seed,
            *anchor,
            *base_y,
            *tree_height,
            *top_y,
            *clipped,
        )
        .is_none(),
        _ => false,
    };

    if tree_fell {
        let (anchor, width, seed) = match &mut slot.spec {
            SlotSpec::PlantedTree {
                origin,
                width,
                seed,
                leaves,
                stump,
                ..
            } => {
                *leaves = 0;
                *stump = true;
                (*origin, *width, *seed)
            }
            SlotSpec::ForestCell {
                anchor,
                width,
                seed,
                leaves,
                stump,
                ..
            } => {
                *leaves = 0;
                *stump = true;
                (*anchor, *width, *seed)
            }
            _ => unreachable!(),
        };
        launch_falling_pine(
            commands,
            &mut slot.entities,
            plant_transforms,
            sim,
            anchor,
            seed,
            sim_t,
        );
        for (p, end) in slot.masked_rows.drain(..) {
            mask.clear_row(p, end);
        }
        let mut instances = Vec::new();
        if let Some((stump_inst, stump_rows)) = eval_stump(mask, library, anchor, width, seed) {
            if mask_fits_rows(mask, &stump_rows) {
                for (p, end) in stump_rows {
                    mask.mark_row(p, end);
                    slot.masked_rows.push((p, end));
                }
                instances.push(stump_inst);
            }
        }
        spawn_instances(commands, library, instances, &mut slot.entities);
        return;
    }

    for entity in slot.entities.drain(..) {
        commands.entity(entity).despawn();
    }
    for (p, end) in slot.masked_rows.drain(..) {
        mask.clear_row(p, end);
    }

    let sim_world = &sim.world;
    let mut instances = Vec::new();
    slot.distant_segments = None;
    match &mut slot.spec {
        SlotSpec::ArchBay {
            bounds,
            orig,
            mat,
            kind,
            bridge_along_x,
            across_idx,
            across_count,
            was_intact,
            solid_cells,
            cut,
            ..
        } => {
            let parts = Bay {
                bounds: *bounds,
                orig: *orig,
                mat: *mat,
                kind,
                along_x: *bridge_along_x,
                across: *across_idx,
                lanes: *across_count,
            }
            .build(mask, sim_world, tops, library, meshes, cuts);
            *was_intact = parts.intact;
            if slot.out_of_window_y && !parts.intact && !reserved_profile(kind) {
                slot.distant_segments = Some(Vec::new());
            }
            *cut = parts.cut;
            *solid_cells = parts.occupancy;
            instances = parts.instances;
            slot.masked_rows = parts.rows;
        }
        SlotSpec::PitchedRoof { tiers, .. } => {
            // Compare the emitted segments again on repair, even if the whole
            // roof currently fits inside the vertical terrain window.
            slot.distant_segments = Some(Vec::new());
            // Once any roof tier takes damage, hand back from the merged pitched mesh
            // to localized subdivided roof segments so only the shell breach opens up.
            for (piece, orig, mat, tier_kind) in tiers.iter() {
                segment_with_world(
                    mask,
                    Some(sim_world),
                    *piece,
                    *orig,
                    *mat,
                    tier_kind,
                    false,
                    0,
                    1,
                    &mut instances,
                    Some(&mut slot.masked_rows),
                    0,
                );
            }
        }
        SlotSpec::PlantedTree {
            root,
            crowns,
            origin,
            width,
            height,
            seed,
            leaves,
            stump,
            profile,
            ..
        } => {
            if *stump {
                if let Some((stump_inst, stump_rows)) =
                    eval_stump(mask, library, *origin, *width, *seed)
                {
                    if mask_fits_rows(mask, &stump_rows) {
                        for (p, end) in stump_rows {
                            mask.mark_row(p, end);
                            slot.masked_rows.push((p, end));
                        }
                        instances.push(stump_inst);
                    }
                }
            } else if let Some((inst, next_leaves, _, rows)) =
                eval_planted_tree_standing(mask, &sim.world, *root, crowns, *origin, *width, *height, *seed)
            {
                if mask_fits_rows(mask, &rows) {
                    *leaves = next_leaves;
                    for (p, end) in rows {
                        mask.mark_row(p, end);
                        slot.masked_rows.push((p, end));
                    }
                    instances.push(planted_species(inst, library, *profile));
                }
            }
        }
        SlotSpec::ForestCell {
            centre,
            anchor,
            base_y,
            tree_height,
            top_y,
            clipped,
            width,
            seed,
            leaves,
            stump,
            ..
        } => {
            if *stump {
                if let Some((stump_inst, stump_rows)) =
                    eval_stump(mask, library, *anchor, *width, *seed)
                {
                    if mask_fits_rows(mask, &stump_rows) {
                        for (p, end) in stump_rows {
                            mask.mark_row(p, end);
                            slot.masked_rows.push((p, end));
                        }
                        instances.push(stump_inst);
                    }
                }
            } else if let Some(ev) = eval_forest_slot_standing(
                mask,
                *centre,
                *seed,
                *anchor,
                *base_y,
                *tree_height,
                *top_y,
                *clipped,
            ) {
                let ev = ev.with_crown(sim.layout.as_ref());
                if mask_fits_rows(mask, &ev.rows) {
                    *leaves = ev.leaves;
                    *width = ev.width;
                    for (p, end) in ev.rows {
                        mask.mark_row(p, end);
                        slot.masked_rows.push((p, end));
                    }
                    instances.push(ev.inst);
                }
            }
        }
        SlotSpec::GroundProp { .. } => {
            // Excavated/cratered ground permanently retires decorative boulder/shrub/grass (`P1-4`).
        }
    }

    spawn_with_segments(
        commands, library, instances, &mut slot.entities, slot.distant_segments.as_mut(),
    );
}

fn teardown_batch(
    commands: &mut Commands,
    sim: &BlastRange,
    gas: &mut GasInput,
    batch: &mut Batch,
    falling_pines: &Query<Entity, With<FallingPine>>,
) {
    for slot in batch.slots.drain(..) {
        for entity in slot.entities {
            commands.entity(entity).despawn();
        }
    }
    for entity in batch.entities.drain(..) {
        commands.entity(entity).despawn();
    }
    for entity in falling_pines {
        commands.entity(entity).despawn();
    }
    for bucket in &mut batch.tile_slots {
        bucket.clear();
    }
    batch.occupied_tiles = [0; TILE_WORDS];
    batch.mask_bits.clear();
    if !gas.prop_mask.is_empty() {
        gas.prop_mask = default();
        gas.prop_revision = gas.prop_revision.wrapping_add(1);
    }
    gas.params.terrain.w = 0.0;
    sync_distant_vertical_caps(sim, gas, batch, false);
}

/// Both native libraries use the same twig UVs. The procedural WPK fallback
/// has solid alpha even on foliage, so bind the coverage-preserving atlas
/// before cloning material tones, regardless of the presence of a WPK.
fn attach_tree_surfaces(lib: &mut pack::Library, imgs: &mut Assets<Image>) {
    // The ray scene only samples one small CPU mip per cutout.
    // Keep both source images readable through cache eviction
    // and world switches, including a late first tree.
    let crown_image = |mut image: Image| {
        if render::gas::water_rays::requested() {
            image.asset_usage |= bevy::asset::RenderAssetUsages::MAIN_WORLD;
        }
        image
    };
    let leaves = ["range_ash", "range_birch"].iter().any(|name| lib.contains_key(*name))
        .then(|| imgs.add(crown_image(foliage_cutout(tree_preview::leaves()))));
    let needles = imgs.add(crown_image(render::tex::tile_image(render::look::Tile {
        size: 1024,
        mips: 11,
        rgba: super::grass::twig_mips(tree_preview::needles()),
    }, true)));
    // The bark uses the trunk's arc length in metres. Only the
    // colour is sRGB. ARM and the tangent-space normal are linear.
    let mut bark_map = |rgba: &[u8], srgb| {
        imgs.add(render::tex::tile_image(render::look::Tile {
            size: 512,
            mips: 10,
            rgba: rgba.to_vec(),
        }, srgb))
    };
    let bark = bark_map(include_bytes!(
        "../../../../../data/asset-studio/world/range-bark-diff.rgba"
    ), true);
    let normal = bark_map(include_bytes!(
        "../../../../../data/asset-studio/world/range-bark-nor_gl.rgba"
    ), false);
    let arm = bark_map(include_bytes!(
        "../../../../../data/asset-studio/world/range-bark-arm.rgba"
    ), false);
    for name in ["range_ash_bark", "range_birch_bark", "pine_trunk", "pine_stump"]
        .into_iter().chain(CONIFERS.iter().map(|tree| tree.limbs))
    {
        let Some(entry) = lib.get_mut(name) else { continue };
        let mat = &mut entry.material;
        mat.base_color = if name.starts_with("pine_") || name.ends_with("_limbs") {
            Color::srgb(0.57, 0.48, 0.43)
        } else {
            Color::srgb(0.78, 0.75, 0.71)
        };
        mat.base_color_texture = Some(bark.clone());
        mat.normal_map_texture = Some(normal.clone());
        mat.metallic_roughness_texture = Some(arm.clone());
        mat.occlusion_texture = Some(arm.clone());
        mat.perceptual_roughness = 1.0;
        mat.reflectance = 0.24;
    }
    // All needle LODs share tones cloned from pine, including the
    // planted forms. Shrubs use their own atlas and never enter this loop.
    for name in ["range_ash", "range_birch"].into_iter()
        .chain(CONIFERS.iter().flat_map(|tree| tree.crown))
    {
        let Some(entry) = lib.get_mut(name) else { continue };
        let mat = &mut entry.material;
        let conifer = !matches!(name, "range_ash" | "range_birch");
        mat.base_color_texture = if conifer { Some(needles.clone()) } else { leaves.clone() };
        mat.normal_map_texture = None;
        mat.metallic_roughness_texture = None;
        mat.occlusion_texture = None;
        mat.reflectance = 0.19;
        mat.perceptual_roughness = 0.88;
        mat.alpha_mode = AlphaMode::Mask(0.42);
        mat.diffuse_transmission = if conifer { 0.095 } else { 0.115 };
        mat.base_color = Color::srgb(0.89, 0.94, 0.84);
        // Soft normals point away from the crown on both faces.
        mat.cull_mode = None;
        mat.double_sided = false;
    }
}

fn sync_window_emissive(
    batch: &mut Batch,
    materials: &mut Assets<StandardMaterial>,
    active_mood: render::world_light::Mood,
) {
    if batch.library.is_empty() || batch.last_mood == Some(active_mood) {
        return;
    }
    let glow = pack::window_emissive_for_mood(active_mood);
    for asset in batch.library.values() {
        if !asset.is_window {
            continue;
        }
        if let Some(mut mat) = materials.get_mut(&asset.material) {
            mat.emissive = if mat.emissive_texture.is_some() {
                glow
            } else {
                LinearRgba::BLACK
            };
        }
    }
    batch.last_mood = Some(active_mood);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn publish(
    mut commands: Commands,
    mut cuts: Local<CutBudget>,
    scene: Res<Scene>,
    recipes: Res<Recipes>,
    stream: Option<Res<streaming::Streaming>>,
    mut gas: ResMut<GasInput>,
    mut batch: ResMut<Batch>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: Option<ResMut<Assets<Image>>>,
    mut stones: Option<ResMut<Assets<stone::Material>>>,
    mood: Option<Res<render::world_light::Mood>>,
    pbr_bank: Option<Res<model_atlas::PbrMaterialBank>>,
    plant_transforms: Query<&Transform, With<Plant>>,
    falling_pines: Query<Entity, With<FallingPine>>,
) {
    let active_mood = mood.as_deref().copied().unwrap_or_default();
    let hardware_bc = pbr_bank.as_deref().is_some_and(|b| b.hardware_bc);
    cuts.attempted = 0;
    sync_window_emissive(&mut batch, &mut materials, active_mood);

    // Decouple WKM3 prop visibility from the early `at_map_scale` cliff (`P0-04`/`C05`):
    // keep roofs, windows, dormers, and 3D pines active through Kamenets (h=535) and
    // tactical zoom-outs until `stream.props_suspended` trips with wide hysteresis.
    let props_suspended = stream.as_deref().is_some_and(|s| s.props_suspended);
    let source = match scene.sim.layout.as_ref() {
        Some(map) => {
            let kit = recipes.maps.iter().find(|k| matches_map(k, map));
            enabled(&gas, map, kit, props_suspended).then_some(BindingSource::Layout(map, kit))
        }
        None => enabled_default_range(&gas, props_suspended).then_some(
            BindingSource::DefaultRange {
                size: scene.sim.size(),
                ground_level: scene.sim.ground_level(),
            },
        ),
    };
    let generation = source.map(|_| scene.generation);
    let distant_just_finished =
        generation.is_some() && !batch.distant_ready && gas.params.distant.w > 0.5;
    let sim_t = gas.params.world_quality.y;
    let vertical_dirty = std::mem::take(&mut gas.prop_vertical_dirty);

    if generation == batch.generation {
        if generation.is_none() {
            return;
        }
        if gas.window == batch.window {
            let retry = cuts.next(&meshes);
            let terrain_changed = gas.prop_dirty;
            if !terrain_changed && retry.is_none() {
                if distant_just_finished {
                    sync_distant_vertical_caps(&scene.sim, &mut gas, &mut batch, true);
                }
                return;
            }
            // Incremental combat/digging fast path (`P0-1` / `NEW-P1-2`):
            // Zero full-world teardown, zero allocation when edits miss prop footprints!
            gas.prop_dirty = false;
            let w = batch.window;
            let mut touched = [0u64; TILE_WORDS];
            let dirty_words: usize = gas.terrain_dirty.iter().map(|r| r.len()).sum();
            if !terrain_changed {
                // Only retry the queued owner. No terrain tiles to query.
            } else if !vertical_dirty
                && !gas.terrain_dirty.is_empty()
                && gas.terrain_revision != batch.terrain_revision
                && dirty_words <= 8192
            {
                for span in &gas.terrain_dirty {
                    for word_idx in span.clone() {
                        let p0 = w.position(word_idx * 8);
                        if let Some((tx, tz)) = tile_coords(w, p0[0], p0[2]) {
                            let idx = tz * TILE_GRID + tx;
                            touched[idx / 64] |= 1u64 << (idx % 64);
                        }
                        if let Some((tx2, tz2)) = tile_coords(w, p0[0] + 7, p0[2]) {
                            let idx2 = tz2 * TILE_GRID + tx2;
                            touched[idx2 / 64] |= 1u64 << (idx2 % 64);
                        }
                    }
                }
            } else {
                touched = batch.occupied_tiles;
            }
            batch.terrain_revision = gas.terrain_revision;

            if retry.is_none()
                && (0..TILE_WORDS).all(|i| (touched[i] & batch.occupied_tiles[i]) == 0)
            {
                if distant_just_finished {
                    sync_distant_vertical_caps(&scene.sim, &mut gas, &mut batch, true);
                }
                return;
            }

            batch.visit_epoch = batch.visit_epoch.wrapping_add(1).max(1);
            let stamp = batch.visit_epoch;
            let mut changed_ids: Vec<usize> = Vec::new();
            if let Some(id) = retry {
                batch.slots[id].visit_stamp = stamp;
                changed_ids.push(id);
            }
            {
                let mask_view = Mask {
                    window: w,
                    words: &gas.terrain_words,
                    bits: Vec::new(),
                };
                let Batch {
                    ref library,
                    ref occupied_tiles,
                    ref tile_slots,
                    ref mut slots,
                    ..
                } = *batch;
                for word_i in 0..TILE_WORDS {
                    let mut bits = touched[word_i] & occupied_tiles[word_i];
                    while bits != 0 {
                        let bit = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let tile_idx = word_i * 64 + bit;
                        if tile_idx >= tile_slots.len() {
                            continue;
                        }
                        for &slot_id in &tile_slots[tile_idx] {
                            let sid = slot_id as usize;
                            if slots[sid].visit_stamp == stamp {
                                continue;
                            }
                            slots[sid].visit_stamp = stamp;
                            if slots[sid].entities.is_empty()
                                && matches!(
                                    slots[sid].spec,
                                    SlotSpec::GroundProp { .. }
                                        | SlotSpec::PlantedTree { stump: true, .. }
                                        | SlotSpec::ForestCell { stump: true, .. }
                                )
                            {
                                continue;
                            }
                            if !slot_is_unchanged(
                                &slots[sid],
                                library,
                                &mask_view,
                                &scene.sim.world,
                            ) {
                                changed_ids.push(sid);
                            }
                        }
                    }
                }
            }

            if changed_ids.is_empty() {
                if distant_just_finished {
                    sync_distant_vertical_caps(&scene.sim, &mut gas, &mut batch, true);
                }
                return;
            }

            let Batch {
                ref library,
                ref mut mask_bits,
                ref mut slots,
                ..
            } = *batch;
            let mut mask = Mask {
                window: w,
                words: &gas.terrain_words,
                bits: std::mem::take(mask_bits),
            };
            let mut out_of_window_changed = false;
            for sid in changed_ids {
                out_of_window_changed |= slots[sid].out_of_window_y;
                rebuild_damaged_slot(
                    &mut commands,
                    &mut meshes,
                    &mut cuts,
                    library,
                    &mut slots[sid],
                    &mut mask,
                    &scene.sim,
                    &gas.terrain_column_top,
                    sim_t,
                    &plant_transforms,
                );
                cuts.update(sid, &slots[sid].spec);
            }
            let has_any_masked = mask.bits.len() > DIRECTORY
                && mask.bits[DIRECTORY..].iter().any(|&word| word != 0);
            *mask_bits = mask.bits;
            gas.prop_mask = if has_any_masked && batch.mask_bits.len() <= CAP {
                Arc::new(batch.mask_bits.clone())
            } else {
                default()
            };
            if gas.prop_mask.is_empty() {
                gas.params.terrain.w = 0.0;
            }
            gas.prop_revision = gas.prop_revision.wrapping_add(1);
            if out_of_window_changed || distant_just_finished {
                sync_distant_vertical_caps(&scene.sim, &mut gas, &mut batch, true);
            }
            return;
        }
    }

    let Some(source) = source else {
        batch.generation = None;
        batch.scattered_forest = false;
        batch.window = gas.window;
        batch.terrain_revision = gas.terrain_revision;
        gas.prop_dirty = false;
        teardown_batch(&mut commands, &scene.sim, &mut gas, &mut batch, &falling_pines);
        return;
    };

    let range = matches!(source, BindingSource::Layout(map, Some(_)) if proving_ground(map));
    let mut field_library = batch.field_library;
    if batch.generation != generation {
        let stock = !range && studio_trees::stock_core(&recipes.shapes);
        batch.studio_trees = studio_trees::scan(source, stock);
        field_library = batch.studio_trees.values().any(|&form| form == studio_trees::FIELD);
    }
    let studio_library = !range && !batch.studio_trees.is_empty();
    if batch.library.is_empty() || batch.range_library != range
        || batch.studio_library != studio_library || batch.field_library != field_library
    {
        let Some(mut lib) = pack::decode(&recipes.shapes) else {
            return;
        };
        pack::insert_facade_windows(&mut lib);
        let modules = include_bytes!("../../../../../data/asset-studio/world/range-industrial.bin");
        if range {
            lib.extend(pack::decode(modules).expect("built-in range industrial modules"));
        } else if studio_library {
            lib.extend(studio_trees::modules(modules, field_library));
        }
        tree_preview::apply(&mut lib, range, studio_library, field_library);
        batch.studio_library = studio_library;
        batch.field_library = field_library;
        batch.library.clear();
        batch.range_library = range;
        let mut scanned = false;
        if let Some(ref mut imgs) = images {
            scanned = pack::attach_surfaces(&mut lib, imgs, hardware_bc, active_mood);
            if range || studio_library {
                attach_tree_surfaces(&mut lib, imgs);
            }
            // Keep outward/upward foliage normals unflipped on backfaces across all maps.
            for entry in lib.values_mut() {
                if matches!(entry.material.alpha_mode, AlphaMode::Mask(_)) {
                    entry.material.double_sided = false;
                }
            }
        }
        batch.pine_tris = tree_budget(&lib);
        if (range || studio_library) && images.is_some() {
            needle_light::prepare(&mut lib);
        }
        batch.last_mood = Some(active_mood);
        let shared_window_mat = lib
            .get("window")
            .filter(|entry| entry.is_window)
            .map(|entry| materials.add(entry.material.clone()));
        let shared_foliage_tones = lib
            .get("pine")
            .or_else(|| lib.get("shrub"))
            .map(|entry| {
                pack::foliage_tone_materials(&entry.material)
                    .map(|variant| materials.add(variant))
            });
        let mut shared_arch_variants: BTreeMap<
            (render::world_props::surface::SurfaceKind, u32, u32),
            [Handle<StandardMaterial>; pack::ARCH_WEATHER_COUNT],
        > = BTreeMap::new();
        let projection = !std::env::var_os("RTS_VOX_STONE_UV").is_some_and(|v| v == "mesh");
        let mut projected = 0;
        for (k, mut entry) in lib {
            if k == "range_cabin" {
                // Laminated control-room glass reflects the live environment.
                entry.material.base_color_texture = None;
                entry.material.normal_map_texture = None;
                entry.material.metallic_roughness_texture = None;
                entry.material.occlusion_texture = None;
                entry.material.reflectance = 0.72;
            }
            let is_foliage = pack::is_woodland_foliage_kind(&k)
                || CONIFERS[1..].iter().any(|tree| tree.crown.contains(&k.as_str()));
            let foliage_tones = if matches!(k.as_str(), "range_ash" | "range_birch")
                || ((range || studio_library) && k == "shrub")
            {
                Some(pack::foliage_tone_materials(&entry.material)
                    .map(|variant| materials.add(variant)))
            } else if is_foliage {
                shared_foliage_tones.clone()
            } else {
                None
            };
            let arch_variants = if !is_foliage
                && !entry.is_window
                && pack::is_weathered_arch_surface(entry.surface)
            {
                let key = (
                    entry.surface,
                    entry.material.perceptual_roughness.to_bits(),
                    entry.material.metallic.to_bits(),
                );
                let variants = shared_arch_variants
                    .entry(key)
                    .or_insert_with(|| {
                        pack::arch_weather_materials(&entry.material)
                            .map(|variant| materials.add(variant))
                    })
                    .clone();
                Some(variants)
            } else {
                None
            };
            let stone = if projection {
                stone::project(&k, entry.surface, &mut entry.material, stones.as_deref_mut(), scanned)
            } else {
                None
            };
            projected += usize::from(stone.is_some());
            let material = if let Some(ref tones) = foliage_tones {
                tones[1].clone()
            } else if let Some(ref variants) = arch_variants {
                variants[0].clone()
            } else if entry.is_window {
                shared_window_mat
                    .clone()
                    .unwrap_or_else(|| materials.add(entry.material))
            } else {
                materials.add(entry.material)
            };
            let cast_shadow = casts_shadow(&k, entry.cast_shadow, range || studio_library);
            batch.library.insert(
                k,
                LibraryAsset {
                    mesh: meshes.add(entry.mesh),
                    material,
                    foliage_tones,
                    arch_variants,
                    stone,
                    cast_shadow,
                    is_window: entry.is_window,
                },
            );
        }
        if std::env::var_os("RTS_VOX_CAPTURE_VERIFY_STATE").is_some() {
            println!("WORLD_STONE scanned={scanned} projected={projected}");
            if studio_library {
                let field = batch.studio_trees.values().filter(|&&i| i == studio_trees::FIELD).count();
                let authored = batch.studio_trees.len() - field;
                println!("WORLD_TREES authored={authored} field={field} lod_tris={:?}", batch.pine_tris);
            }
        }
    }

    let w = gas.window;
    let old_w = batch.window;
    let was_prop_dirty = gas.prop_dirty;
    let incremental_shift = generation == batch.generation
        && !batch.slots.is_empty()
        && w.dims == old_w.dims
        && w.origin[1] == old_w.origin[1]
        && windows_overlap(old_w, w);

    batch.generation = generation;
    batch.scattered_forest = matches!(source, BindingSource::Layout(map, _) if map.scattered_forest);
    batch.window = w;
    batch.terrain_revision = gas.terrain_revision;
    gas.prop_dirty = false;

    if !incremental_shift {
        teardown_batch(&mut commands, &scene.sim, &mut gas, &mut batch, &falling_pines);
    }

    let mut mask = Mask {
        window: w,
        words: &gas.terrain_words,
        bits: vec![0; DIRECTORY],
    };
    let mut tile_slots = vec![Vec::new(); TILE_GRID * TILE_GRID];
    let mut occupied_tiles = [0u64; TILE_WORDS];
    let mut slots: Vec<Slot> = Vec::new();
    let mut pending_instances: Vec<(usize, Vec<Instance>)> = Vec::new();
    let mut total_instances = 0usize;

    let mut retained_arch_blocks: BTreeSet<usize> = BTreeSet::new();
    let mut retained_planted: BTreeSet<usize> = BTreeSet::new();
    let mut retained_forest: BTreeSet<(i32, i32)> = BTreeSet::new();
    let mut retained_ground: BTreeSet<(i32, i32)> = BTreeSet::new();
    let mut evicted_slots: BTreeSet<usize> = BTreeSet::new();

    if incremental_shift {
        // Incremental window diff (`NEW-P1-03`): retain all surviving slots & their live
        // ECS entities untouched, despawning ONLY cells leaving or clipped by the boundary!
        let old_slots = std::mem::take(&mut batch.slots);
        for mut slot in old_slots {
            if slot_survives_window(&slot, old_w, w) && mask_fits_rows(&mask, &slot.masked_rows) {
                for &(p, end) in &slot.masked_rows {
                    mask.mark_row(p, end);
                }
                match &slot.spec {
                    SlotSpec::ArchBay { block_idx, .. } => {
                        retained_arch_blocks.insert(*block_idx);
                    }
                    SlotSpec::PitchedRoof {
                        block_idx, end_idx, ..
                    } => {
                        for ti in *block_idx..*end_idx {
                            retained_arch_blocks.insert(ti);
                        }
                    }
                    SlotSpec::PlantedTree { block_idx, .. } => {
                        retained_planted.insert(*block_idx);
                    }
                    SlotSpec::ForestCell { cx, cz, .. } => {
                        retained_forest.insert((*cx, *cz));
                    }
                    SlotSpec::GroundProp { cell, .. } => {
                        retained_ground.insert((cell[0], cell[1]));
                    }
                }
                slot.visit_stamp = 0;
                total_instances += slot.entities.len().max(1);
                slots.push(slot);
            } else {
                for entity in slot.entities.drain(..) {
                    commands.entity(entity).despawn();
                }
            }
        }
        // If edits happened on the same frame as a shift, reconcile retained slots cleanly.
        if was_prop_dirty {
            for slot in &mut slots {
                if slot.entities.is_empty()
                    && matches!(
                        slot.spec,
                        SlotSpec::GroundProp { .. }
                            | SlotSpec::PlantedTree { stump: true, .. }
                            | SlotSpec::ForestCell { stump: true, .. }
                    )
                {
                    continue;
                }
                if !slot_is_unchanged(slot, &batch.library, &mask, &scene.sim.world) {
                    rebuild_damaged_slot(
                        &mut commands,
                        &mut meshes,
                        &mut cuts,
                        &batch.library,
                        slot,
                        &mut mask,
                        &scene.sim,
                        &gas.terrain_column_top,
                        sim_t,
                        &plant_transforms,
                    );
                }
            }
        }
    }
    let retained_slot_count = slots.len();

    let y_span = w.span(1);
    // Clip horizontally to `w.span(0) x w.span(2)` while allowing vertical height `0..max_y`
    // so tall roofs, hangar cupolas, and deep piers are never sliced at `TERRAIN_WINDOW.y = 192` (`P1-1`).
    let clip_xz = Bounds {
        lo: [w.origin[0], 0, w.origin[2]],
        hi: [w.span(0).end, source.max_y(), w.span(2).end],
    };

    if let BindingSource::Layout(map, Some(kit)) = source {
        // 1. Architecture (with automatic pitched gable/hipped roof stack merging!)
        let mut idx = 0usize;
        while idx < kit.kinds.len() && total_instances < MAX_PROPS {
            let k = kit.kinds[idx].as_str();
            if k.is_empty() || k == "pine" {
                idx += 1;
                continue;
            }
            if let Some((end_idx, envelope, pitched_kind, yaw)) =
                try_detect_roof_stack(map, kit, idx, clip_xz)
            {
                let exact_retained_roof =
                    slots[..retained_slot_count]
                        .iter()
                        .enumerate()
                        .any(|(si, slot)| {
                            !evicted_slots.contains(&si)
                                && matches!(
                                    slot.spec,
                                    SlotSpec::PitchedRoof {
                                        block_idx,
                                        end_idx: r_end,
                                        ..
                                    } if block_idx == idx && r_end == end_idx
                                )
                        });
                if exact_retained_roof {
                    idx = end_idx;
                    continue;
                }
                let mut tier_specs = Vec::with_capacity(end_idx - idx);
                let mut all_intact = true;
                for ti in idx..end_idx {
                    let orig = bounds(&map.blocks[ti]);
                    let raw_mat = map.blocks[ti].material;
                    let t_kind = kit.kinds[ti].clone();
                    if let Some(pieces) = carve_block_pieces(map, ti, clip_xz) {
                        for p in pieces {
                            if !intact_with_world(&mask, Some(&scene.sim.world), p, raw_mat) {
                                all_intact = false;
                            }
                            tier_specs.push((p, orig, raw_mat, t_kind.clone()));
                        }
                    }
                }
                if all_intact
                    && !tier_specs.is_empty()
                    && batch.library.contains_key(&pitched_kind)
                    && mask.bits.len() + 256 <= CAP
                {
                    // If the lower eave just scrolled into view while upper tier(s) survived
                    // retention as partial `PitchedRoof(ti..end_idx)` or `ArchBay(ti)` slots,
                    // evict those partial slots and release their `masked_rows` first so we
                    // never leak duplicate roof entities or overlapping mask ownership.
                    if (idx..end_idx).any(|ti| retained_arch_blocks.contains(&ti)) {
                        for si in 0..retained_slot_count {
                            if evicted_slots.contains(&si) {
                                continue;
                            }
                            let overlap_range = match &slots[si].spec {
                                SlotSpec::ArchBay { block_idx, .. }
                                    if *block_idx >= idx && *block_idx < end_idx =>
                                {
                                    Some(*block_idx..*block_idx + 1)
                                }
                                SlotSpec::PitchedRoof {
                                    block_idx,
                                    end_idx: r_end,
                                    ..
                                } if *block_idx < end_idx && *r_end > idx => {
                                    Some(*block_idx..*r_end)
                                }
                                _ => None,
                            };
                            if let Some(range) = overlap_range {
                                for ti in range {
                                    retained_arch_blocks.remove(&ti);
                                }
                                total_instances = total_instances
                                    .saturating_sub(slots[si].entities.len().max(1));
                                for entity in slots[si].entities.drain(..) {
                                    commands.entity(entity).despawn();
                                }
                                for (p, end) in slots[si].masked_rows.drain(..) {
                                    mask.clear_row(p, end);
                                }
                                evicted_slots.insert(si);
                            }
                        }
                    }
                    let mut rows = Vec::new();
                    for (p, _, _, _) in &tier_specs {
                        cover_clipped_rows(&mut mask, *p, Some(&mut rows));
                    }
                    let inst = Instance {
                        kind: pitched_kind.clone(),
                        crown_gain: 1.,
                        pose: oriented_box_pose(envelope, yaw),
                        weather_anchor: [envelope.lo[0], envelope.lo[2]],
                        bay_index: 0,
                        carved: None,
                        segment: None,
                    };
                    let out_y = envelope.lo[1] < y_span.start || envelope.hi[1] > y_span.end;
                    let xz = [[envelope.lo[0], envelope.lo[2]], [envelope.hi[0], envelope.hi[2]]];
                    let slot_id = slots.len();
                    slots.push(Slot {
                        spec: SlotSpec::PitchedRoof {
                            block_idx: idx,
                            end_idx,
                            envelope,
                            tiers: tier_specs,
                        },
                        footprint_xz: xz,
                        out_of_window_y: out_y,
                        masked_rows: rows,
                        distant_segments: None,
                        entities: Vec::new(),
                        visit_stamp: 0,
                    });
                    total_instances += 1;
                    pending_instances.push((slot_id, vec![inst]));
                    idx = end_idx;
                    continue;
                }
            }

            if retained_arch_blocks.contains(&idx) {
                idx += 1;
                continue;
            }
            if !batch.library.contains_key(k) {
                idx += 1;
                continue;
            }

            let block = &map.blocks[idx];
            let orig = bounds(block);
            // Keep the entire flush apron on the terrain receiver. Its seams,
            // wheel wear, impact decals and crater borders share one surface.
            if range && matches!(k, "stone" | "deck") && orig.hi[1] == map.ground_level {
                idx += 1;
                continue;
            }
            if let Some(pieces) = carve_block_pieces(map, idx, clip_xz) {
                let profile = reserved_profile(k);
                // A later air cut or the XZ window boundary can truncate the
                // owner. Leave those voxels in DDA until the full box is back.
                if profile && (pieces.len() != 1 || pieces[0] != orig) {
                    idx += 1;
                    continue;
                }
                let orig_size = [0, 1, 2].map(|a| orig.hi[a] - orig.lo[a]);
                let bridge_along_x = k == "deck" && orig_size[0] > orig_size[2];
                for p in pieces {
                    let size = [0, 1, 2].map(|a| p.hi[a] - p.lo[a]);
                    // The gallery and cabin are single manufactured assemblies.
                    // Damage subdivision still falls back to the normal modules.
                    let step = if range && matches!(k, "window" | "zinc") {
                        160
                    } else if k == "deck" {
                        100
                    } else {
                        72
                    };
                    let count = if profile { [1; 3] } else { size.map(|n| ((n + step - 1) / step).max(1)) };
                    let across_axis = if bridge_along_x { 2 } else { 0 };
                    for z in 0..count[2] {
                        for y in 0..count[1] {
                            for x in 0..count[0] {
                                if total_instances >= MAX_PROPS || mask.bits.len() + 256 > CAP {
                                    break;
                                }
                                let edge = |d| {
                                    [0, 1, 2].map(|a| {
                                        p.lo[a] + size[a] * ([x, y, z][a] + d) / count[a]
                                    })
                                };
                                let bay = Bounds {
                                    lo: edge(0),
                                    hi: edge(1),
                                };
                                let across_idx = [x, y, z][across_axis];
                                let across_count = count[across_axis];
                                let BayParts {
                                    intact: is_intact,
                                    occupancy: solid_cells,
                                    cut,
                                    rows: bay_rows,
                                    instances: bay_instances,
                                } = Bay {
                                    bounds: bay,
                                    orig,
                                    mat: block.material,
                                    kind: k,
                                    along_x: bridge_along_x,
                                    across: across_idx,
                                    lanes: across_count,
                                }
                                .build(
                                    &mut mask,
                                    &scene.sim.world,
                                    &gas.terrain_column_top,
                                    &batch.library,
                                    &mut meshes,
                                    &mut cuts,
                                );
                                let out_y = bay.lo[1] < y_span.start || bay.hi[1] > y_span.end;
                                let xz = [[bay.lo[0], bay.lo[2]], [bay.hi[0], bay.hi[2]]];
                                let slot_id = slots.len();
                                total_instances += bay_instances.len();
                                slots.push(Slot {
                                    spec: SlotSpec::ArchBay {
                                        block_idx: idx,
                                        bounds: bay,
                                        orig,
                                        mat: block.material,
                                        kind: k.to_owned(),
                                        bridge_along_x,
                                        across_idx,
                                        across_count,
                                        was_intact: is_intact,
                                        cut,
                                        solid_cells,
                                    },
                                    footprint_xz: xz,
                                    out_of_window_y: out_y,
                                    masked_rows: bay_rows,
                                    distant_segments: (out_y && !is_intact && !reserved_profile(k))
                                        .then(Vec::new),
                                    entities: Vec::new(),
                                    visit_stamp: 0,
                                });
                                if !bay_instances.is_empty() {
                                    pending_instances.push((slot_id, bay_instances));
                                }
                            }
                        }
                    }
                }
            }
            idx += 1;
        }

        // 2. Authored planted pines (supports 1 stem `mat=5` + 1..=3 crown blocks `mat=4`)
        let pine_entities = 1 + usize::from(batch.library.contains_key("pine_trunk"));
        let mut p_idx = 0usize;
        while p_idx < kit.kinds.len() && total_instances + pine_entities <= MAX_PROPS {
            if kit.kinds[p_idx] != "pine" || map.blocks[p_idx].material != 5 {
                p_idx += 1;
                continue;
            }
            let mut crown_end = p_idx + 1;
            while crown_end < kit.kinds.len()
                && crown_end - p_idx <= 4
                && kit.kinds[crown_end] == "pine"
                && map.blocks[crown_end].material == 4
            {
                crown_end += 1;
            }
            if crown_end == p_idx + 1 {
                p_idx += 1;
                continue;
            }
            if retained_planted.contains(&p_idx) || !batch.library.contains_key("pine") {
                p_idx = crown_end;
                continue;
            }
            let group = &map.blocks[p_idx..crown_end];
            let [x, y, z] = group[0].min;
            let origin = [(x + group[0].max[0]) / 2, y, (z + group[0].max[2]) / 2];
            let crown = &group[1];
            let height = group.last().unwrap().max[1] - y;
            let mut root = bounds(&group[0]);
            root.hi[1] = crown.min[1].min(root.hi[1]);
            let crowns: Vec<Bounds> = group[1..].iter().map(bounds).collect();
            let width = (crown.max[0] - crown.min[0]) as f32;
            let seed = p_idx as u32;
            let clipped = !group.iter()
                .all(|b| w.holds(b.min) && w.holds(b.max.map(|v| v - 1)));
            if root.lo[1] < root.hi[1] && height > 0 && (range || !clipped) {
                if let Some((inst, leaves, _expected_leaves, rows)) = eval_planted_tree_standing(
                    &mask,
                    &scene.sim.world,
                    root,
                    &crowns,
                    origin,
                    width,
                    height as f32,
                    seed,
                ) {
                    if mask_fits_rows(&mask, &rows) {
                        for &(p, end) in &rows {
                            mask.mark_row(p, end);
                        }
                        let xz = [
                            [crown.min[0], crown.min[2]],
                            [crown.max[0], crown.max[2]],
                        ];
                        let slot_id = slots.len();
                        total_instances += pine_entities;
                        let profile = batch.studio_trees.get(&origin).copied();
                        slots.push(Slot {
                            spec: SlotSpec::PlantedTree {
                                block_idx: p_idx,
                                profile,
                                root,
                                crowns,
                                origin,
                                width,
                                height: height as f32,
                                seed,
                                leaves,
                                stump: false,
                            },
                            footprint_xz: xz,
                            out_of_window_y: clipped,
                            masked_rows: rows,
                            distant_segments: None,
                            entities: Vec::new(),
                            visit_stamp: 0,
                        });
                        pending_instances.push((slot_id, vec![planted_species(inst, &batch.library, profile)]));
                    }
                }
            }
            p_idx = crown_end;
        }
    }

    // 3. Procedural forests & ground rocks/shrubs/grass (enabled for BOTH authored layouts
    //    AND layout-less default Полигон `BlastRange::new`!)
    if source.has_procedural_nature() {
        let zones = source.zones();
        let forest_map = match source {
            BindingSource::Layout(map, _) => Some(map),
            BindingSource::DefaultRange { .. } => None,
        };
        let pine_entities = 1 + usize::from(batch.library.contains_key("pine_trunk"));
        if batch.library.contains_key("pine") {
            for cz in w.origin[2].div_euclid(28)..=(w.span(2).end - 1).div_euclid(28) {
                for cx in w.origin[0].div_euclid(28)..=(w.span(0).end - 1).div_euclid(28) {
                    if total_instances + pine_entities > MAX_PROPS {
                        break;
                    }
                    if retained_forest.contains(&(cx, cz)) {
                        continue;
                    }
                    if let Some(ev) =
                        eval_forest_cell(&mask, &gas.terrain_column_top, zones, forest_map, cx, cz)
                    {
                        if !mask_fits_rows(&mask, &ev.rows) {
                            continue;
                        }
                        for &(p, end) in &ev.rows {
                            mask.mark_row(p, end);
                        }
                        let xz = [
                            [ev.anchor[0] - 9, ev.anchor[2] - 9],
                            [ev.anchor[0] + 10, ev.anchor[2] + 10],
                        ];
                        let slot_id = slots.len();
                        total_instances += pine_entities;
                        slots.push(Slot {
                            spec: SlotSpec::ForestCell {
                                cx,
                                cz,
                                centre: ev.centre,
                                anchor: ev.anchor,
                                base_y: ev.base_y,
                                tree_height: ev.tree_height,
                                top_y: ev.top_y,
                                clipped: ev.clipped,
                                width: ev.width,
                                seed: ev.seed,
                                leaves: ev.leaves,
                                stump: false,
                            },
                            footprint_xz: xz,
                            out_of_window_y: false,
                            masked_rows: ev.rows,
                            distant_segments: None,
                            entities: Vec::new(),
                            visit_stamp: 0,
                        });
                        pending_instances.push((slot_id, vec![ev.inst]));
                    }
                }
            }
        }
        let ground_env = source.ground_env();
        // Surveyed outcrops and clustered debris replace the stock stone
        // primitives. Keep the old kit when the survey isn't available.
        let surveyed = range && gas.ground_survey.is_some() && gas.params.world_quality.z > 1.5;
        if !surveyed {
            for j in w.origin[2].div_euclid(16)..w.span(2).end.div_euclid(16) {
                for i in w.origin[0].div_euclid(16)..w.span(0).end.div_euclid(16) {
                    if total_instances >= MAX_PROPS {
                        break;
                    }
                    if retained_ground.contains(&(i, j)) {
                        continue;
                    }
                    if let Some((inst, anchor, support_mat)) = eval_ground_cell(
                        ground_env,
                        &batch.library,
                        &mask,
                        &gas.terrain_column_top,
                        i,
                        j,
                    ) {
                        // This map has a continuous, damage-aware meadow and
                        // scrub pass of its own. Do not mix in stock cross cards.
                        if range && matches!(inst.kind.as_str(), "grass" | "shrub") {
                            continue;
                        }
                        if !batch.library.contains_key(&inst.kind) {
                            continue;
                        }
                        let xz = [[anchor[0] - 4, anchor[2] - 4], [anchor[0] + 5, anchor[2] + 5]];
                        let slot_id = slots.len();
                        total_instances += 1;
                        slots.push(Slot {
                            spec: SlotSpec::GroundProp {
                                cell: [i, j],
                                anchor,
                                support_mat,
                            },
                            footprint_xz: xz,
                            out_of_window_y: false,
                            masked_rows: Vec::new(),
                            distant_segments: None,
                            entities: Vec::new(),
                            visit_stamp: 0,
                        });
                        pending_instances.push((slot_id, vec![inst]));
                    }
                }
            }
        }
    }

    if scene.out.is_some() && scene.captured == 0 && !incremental_shift {
        let mut totals = BTreeMap::new();
        for (_, list) in &pending_instances {
            for i in list {
                *totals.entry(i.kind.as_str()).or_insert(0) += 1;
            }
        }
        println!(
            "WORLD_KIT origin={:?} masks={} instances={totals:?}",
            gas.window.origin,
            (mask.bits.len() - DIRECTORY) / 16
        );
    }

    let mask_bits = mask.bits;
    let has_any_masked =
        mask_bits.len() > DIRECTORY && mask_bits[DIRECTORY..].iter().any(|&word| word != 0);
    gas.prop_mask = if has_any_masked && mask_bits.len() <= CAP {
        Arc::new(mask_bits.clone())
    } else {
        default()
    };
    if gas.prop_mask.is_empty() {
        gas.params.terrain.w = 0.0;
    }
    gas.prop_revision = gas.prop_revision.wrapping_add(1);

    for (slot_id, list) in pending_instances {
        let slot = &mut slots[slot_id];
        spawn_with_segments(
            &mut commands,
            &batch.library,
            list,
            &mut slot.entities,
            slot.distant_segments.as_mut(),
        );
    }

    if !evicted_slots.is_empty() {
        let mut slot_idx = 0usize;
        slots.retain(|_| {
            let keep = !evicted_slots.contains(&slot_idx);
            slot_idx += 1;
            keep
        });
    }
    cuts.begin_reindex();
    for (slot_id, slot) in slots.iter().enumerate() {
        cuts.index(slot_id, &slot.spec);
        register_slot_tiles(
            w,
            slot.footprint_xz,
            slot_id as u32,
            &mut tile_slots,
            &mut occupied_tiles,
        );
    }

    batch.mask_bits = mask_bits;
    batch.slots = slots;
    batch.tile_slots = tile_slots;
    batch.occupied_tiles = occupied_tiles;
    sync_distant_vertical_caps(&scene.sim, &mut gas, &mut batch, true);
}

fn choose_pine_detail(pixels: f32, previous: usize, cut: bool) -> usize {
    if !cut {
        return pine_lod(pixels, previous);
    }
    use render::world_props::instances::{PINE_LOD_MID_PX, PINE_LOD_NEAR_PX};
    if pixels > PINE_LOD_NEAR_PX { 0 }
    else if pixels > PINE_LOD_MID_PX { 1 }
    else { 2 }
}

static PLANT_BUDGET_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

// Card handovers can change the number of active crowns while the camera,
// total entity count, world revision and simulation clock all stay fixed.
pub(super) fn refresh_plant_budget() {
    PLANT_BUDGET_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

pub(super) struct PlantAnimCache {
    lod_key: Option<forest_motion::Key>,
    crowns: forest_detail::Crowns,
    last_wind_tick: Option<i32>,
    wind: forest_motion::WindRows,
    proof: Option<forest_motion::Probe>,
}

impl Default for PlantAnimCache {
    fn default() -> Self {
        Self {
            lod_key: None,
            crowns: default(),
            last_wind_tick: None,
            wind: default(),
            proof: forest_motion::Probe::enabled(),
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn animate(
    mut commands: Commands,
    gas: Res<GasInput>,
    cameras: Query<(Option<&Camera>, &Transform, &Projection), With<GasCamera>>,
    mut plants: Query<
        (
            Entity,
            &mut Plant,
            &mut Transform,
            &mut Mesh3d,
            Option<&mut MeshMaterial3d<StandardMaterial>>,
            &mut Visibility,
        ),
        (Without<GasCamera>, Without<FallingPine>),
    >,
    mut falling: Query<
        (Entity, &mut FallingPine, &mut Transform),
        (Without<GasCamera>, Without<Plant>),
    >,
    batch: Res<Batch>,
    streaming: Option<Res<streaming::Streaming>>,
    mut anim_cache: Local<PlantAnimCache>,
) {
    let sim_t = gas.params.world_quality.y;
    let cut = streaming.is_some_and(|s| s.rebase_lod(gas.window));
    for (entity, mut fp, mut tr) in &mut falling {
        let dt = (sim_t - fp.last_sim_t).clamp(0.0, 0.1);
        if dt <= 0.0 {
            continue;
        }
        fp.last_sim_t = sim_t;
        fp.age += dt;
        if fp.age >= fp.max_age {
            commands.entity(entity).despawn();
            continue;
        }
        const GROUND_ANGLE: f32 = 1.50; // ~86 deg resting on woodland floor
        if fp.angle < GROUND_ANGLE || fp.angular_vel.abs() > 0.12 {
            fp.angular_vel += (2.0 + 5.2 * fp.angle.sin()) * dt;
            fp.angle += fp.angular_vel * dt;
            if fp.angle >= GROUND_ANGLE {
                fp.angle = GROUND_ANGLE;
                fp.angular_vel = -fp.angular_vel.abs() * 0.18;
                if fp.angular_vel.abs() <= 0.12 {
                    fp.angular_vel = 0.0;
                }
            }
        }
        let settle = ((fp.age - 0.95) / (fp.max_age - 0.95).max(0.05)).clamp(0.0, 1.0);
        let smooth_settle = settle * settle * (3.0 - 2.0 * settle);
        let tip = Quat::from_axis_angle(fp.axis, fp.angle);
        tr.translation = fp.pivot - Vec3::Y * (smooth_settle * 2.2);
        tr.rotation = tip * fp.rest;
        tr.scale = fp.base_scale * (1.0 - smooth_settle * 0.92).max(0.05);
    }

    let Ok((cam_opt, camera, projection)) = cameras.single() else {
        return;
    };
    let plants_len = plants.iter().len();
    if plants_len == 0 {
        anim_cache.lod_key = None;
        anim_cache.last_wind_tick = None;
        anim_cache.wind.rebuild(0);
        return;
    }
    // Use actual physical viewport height instead of hardcoded 1080.0 (`P1-5.2` / `NEW-P2-3`).
    let viewport_px = cam_opt
        .and_then(|c| {
            c.physical_viewport_size()
                .map(|v| v.y.max(1) as f32)
                .or_else(|| c.logical_viewport_size().map(|v| v.y.max(1.0)))
        })
        .unwrap_or(1080.0);

    // Hoist camera projection scale factor out of per-plant loops (eliminates 2*N tan() calls/frame).
    let survey = batch.scattered_forest && matches!(projection, Projection::Orthographic(_));
    let (is_persp, proj_scale, proj_bits) = match projection {
        Projection::Perspective(p) => (
            true,
            viewport_px / (2.0 * (p.fov * 0.5).tan()),
            p.fov.to_bits(),
        ),
        Projection::Orthographic(p) => {
            let h = match p.scaling_mode {
                bevy::camera::ScalingMode::FixedVertical { viewport_height } if survey => {
                    viewport_height * p.scale
                }
                _ => p.area.height(),
            }.max(1.0);
            (false, viewport_px / h, h.to_bits())
        }
        _ => (false, 1.0, 0),
    };
    let cam_pos = camera.translation;
    let pixels_at = |translation: Vec3, base_scale_x: f32| -> f32 {
        if is_persp {
            (proj_scale / translation.distance(cam_pos).max(1.0)) * base_scale_x
        } else {
            proj_scale * base_scale_x
        }
    };

    // Quantize wind phase to 30 Hz ticks and skip sub-pixel distant sway to eliminate 200 Hz ECS Transform churn (`NEW-P2-3`).
    let wind_tick = (sim_t * 30.0).round() as i32;
    let quantized_t = wind_tick as f32 / 30.0;
    let pose = forest_motion::Pose::of(camera);
    let cur_lod_key = forest_motion::Key {
        pose: (!survey).then_some(pose),
        viewport_px: viewport_px.to_bits(),
        projection: proj_bits,
        perspective: is_persp,
        generation: batch.generation,
        props: gas.prop_revision,
        owners: PLANT_BUDGET_EPOCH.load(std::sync::atomic::Ordering::Relaxed),
        cost: batch.pine_tris,
        count: plants_len,
    };
    let wind_cos_thresh = |pixels: f32| -> f32 {
        let min_sin_half = (0.035 / pixels.max(1.0)).min(0.05);
        (1.0 - min_sin_half * min_sin_half).min(0.999_999)
    };
    let lod_unchanged = !cut && anim_cache.lod_key == Some(cur_lod_key);
    let same_tick = anim_cache.last_wind_tick == Some(wind_tick);
    let cache = &mut *anim_cache;
    if let Some(proof) = &mut cache.proof {
        proof.record(
            pose,
            plants_len,
            lod_unchanged,
            same_tick,
            cache.wind.sparse().map(|ids| ids.len()),
        );
    }
    if lod_unchanged {
        if same_tick {
            return;
        }
        cache.last_wind_tick = Some(wind_tick);
        let sway = |mut plant: Mut<Plant>, mut pose: Mut<Transform>, visibility: Visibility| {
            if plant.rigid || visibility == Visibility::Hidden || plant.wind_tick == wind_tick {
                return;
            }
            let pixels = pixels_at(pose.translation, plant.base_scale.x);
            if pixels < 10.0 {
                return;
            }
            let rotation = wind(pose.translation, quantized_t, pose.scale.y) * plant.rest;
            if pose.rotation.dot(rotation).abs() < wind_cos_thresh(pixels) {
                plant.wind_tick = wind_tick;
                pose.rotation = rotation;
            }
        };
        if let Some(ids) = cache.wind.sparse() {
            let mut selected = plants.iter_many_mut(ids);
            while let Some((_, plant, pose, _, _, visibility)) = selected.fetch_next() {
                sway(plant, pose, *visibility);
            }
        } else {
            for (_, plant, pose, _, _, visibility) in &mut plants {
                sway(plant, pose, *visibility);
            }
        }
        return;
    }
    cache.wind.rebuild(plants_len);

    let lod_weights = if batch.pine_tris[0] > 0 {
        batch.pine_tris
    } else {
        [944, 224, 68]
    };

    // Distance-bucket pine triangle budget so foreground trees NEVER drop to `pine_far`
    // because distant entities iterated earlier in ECS table order (`P1-5.3`).
    let mut bucket_near = 0usize;
    let mut bucket_mid = 0usize;
    let mut pine_count = 0usize;
    for (_, plant, pose, _, _, visibility) in &plants {
        // A hidden pair is held warm behind a card. Charge exactly one owner.
        if !plant.pine || *visibility == Visibility::Hidden {
            continue;
        }
        let px = pixels_at(pose.translation, plant.base_scale.x);
        if survey {
            anim_cache.crowns.record(pose.translation, px);
            continue;
        }
        pine_count += 1;
        match choose_pine_detail(px, plant.lod, cut) {
            0 => bucket_near += 1,
            1 => bucket_mid += 1,
            _ => {}
        }
    }
    let budget_cap = 800_000usize;
    if survey {
        anim_cache.crowns.resolve(lod_weights, budget_cap);
    }
    let allow_near = if pine_count * lod_weights[2] >= budget_cap {
        0
    } else {
        (budget_cap - pine_count * lod_weights[2]) / (lod_weights[0] - lod_weights[2]).max(1)
    };
    let force_near_demote = bucket_near > allow_near;
    let rem_budget = budget_cap.saturating_sub(bucket_near.min(allow_near) * lod_weights[0]);
    let allow_mid = rem_budget / lod_weights[1].max(1);
    let force_mid_demote = bucket_mid > allow_mid;

    let mut near_used = 0usize;
    let mut mid_used = 0usize;
    let mut stem_changes = Vec::new();

    for (entity, mut plant, mut pose, mut mesh, mat_opt, mut visibility) in &mut plants {
        // Small props below still need their own visibility hysteresis.
        if (plant.pine || plant.trunk) && *visibility == Visibility::Hidden {
            continue;
        }
        let pixels = pixels_at(pose.translation, plant.base_scale.x);

        if plant.pine {
            let lod = if survey {
                anim_cache.crowns.level(pose.translation, pixels)
            } else {
                let mut lod = choose_pine_detail(pixels, plant.lod, cut);
                if lod == 0 {
                    if force_near_demote && (pixels < 100.0 || near_used >= allow_near) {
                        lod = 1;
                    } else {
                        near_used += 1;
                    }
                }
                if lod == 1 {
                    if force_mid_demote && (pixels < 32.0 || mid_used >= allow_mid) {
                        lod = 2;
                    } else {
                        mid_used += 1;
                    }
                }
                lod
            };
            if plant.lod != lod {
                let next = plant.fixed_form.map_or_else(
                    || conifer_at(&batch.library, pose.translation, lod),
                    |form| batch.library.get(CONIFERS[form].crown[lod]),
                );
                if let Some(asset) = next {
                    mesh.0 = asset.mesh.clone();
                    if let Some(mut mat) = mat_opt {
                        mat.0 = if let Some(tones) = asset.foliage_tones.as_ref() {
                            let tone = pack::foliage_tone_index(
                                pose.translation.x.floor() as i32,
                                pose.translation.z.floor() as i32,
                            );
                            tones[tone].clone()
                        } else {
                            asset.material.clone()
                        };
                    }
                    // Reuse the final decision including any budget demotion. Stem entities
                    // may be visited first, and must never inherit the leaf scale boost.
                    if let Some(stem) = plant.stem.filter(|_| (plant.lod == 0) != (lod == 0)) {
                        let name = if lod == 0 {
                            plant.fixed_form.map_or_else(
                                || conifer_style(&batch.library, pose.translation).limbs,
                                |form| CONIFERS[form].limbs,
                            )
                        } else {
                            "pine_trunk"
                        };
                        if let Some(wood) = batch.library.get(name) {
                            stem_changes.push((stem, wood.mesh.clone()));
                        }
                    }
                    // Apply lateral XZ canopy fullness boost on mid/far LOD crowns while keeping
                    // vertical height and paired opaque `pine_trunk` dimensions unchanged.
                    pose.scale = pine_crown_scale(plant.base_scale, lod, plant.crown_gain);
                    if asset.cast_shadow {
                        commands
                            .entity(entity)
                            .remove::<bevy::light::NotShadowCaster>();
                    } else {
                        commands
                            .entity(entity)
                            .insert(bevy::light::NotShadowCaster);
                    }
                }
                plant.lod = lod;
            }
        } else if !plant.trunk {
            // 20% hysteresis band (`< 2.6` hide / `> 3.4` show) prevents small-prop pop flickering during zoom.
            let vis = if cut {
                if pixels >= 3.0 { Visibility::Inherited } else { Visibility::Hidden }
            } else if *visibility == Visibility::Hidden {
                if pixels > 3.4 {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                }
            } else if pixels < 2.6 {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
            if *visibility != vis {
                *visibility = vis;
            }
            if vis == Visibility::Hidden || plant.rigid {
                continue;
            }
        }

        if pixels < 10.0 {
            continue;
        }
        // Record eligibility even if this tick's rotation is unchanged.
        // A stationary pair must still be considered on the next gust.
        anim_cache.wind.include(entity);
        if plant.wind_tick == wind_tick {
            continue;
        }
        let rotation = wind(pose.translation, quantized_t, pose.scale.y) * plant.rest;
        if pose.rotation.dot(rotation).abs() < wind_cos_thresh(pixels) {
            plant.wind_tick = wind_tick;
            pose.rotation = rotation;
        }
    }
    for (stem, handle) in stem_changes {
        if let Ok((_, _, _, mut mesh, _, _)) = plants.get_mut(stem) {
            mesh.0 = handle;
        }
    }
    anim_cache.lod_key = Some(cur_lod_key);
    anim_cache.last_wind_tick = Some(wind_tick);
}

#[inline]
fn village_light_params(seed: u32) -> (f32, f32) {
    let range = 36.0 + (seed & 255) as f32 * (8.0 / 255.0);
    let intensity = 110_000.0 + ((seed >> 8) & 255) as f32 * (40_000.0 / 255.0);
    (range, intensity)
}

#[inline]
fn apply_village_light_slot(
    candidate: Option<&VillageLightCandidate>,
    light: &mut PointLight,
    transform: &mut Transform,
) {
    if let Some(c) = candidate {
        let (range, intensity) = village_light_params(c.seed);
        if light.color != VILLAGE_LIGHT_COLOR {
            light.color = VILLAGE_LIGHT_COLOR;
        }
        if (light.intensity - intensity).abs() > 1e-2 {
            light.intensity = intensity;
        }
        if (light.range - range).abs() > 1e-3 {
            light.range = range;
        }
        if (light.radius - 1.5).abs() > 1e-3 {
            light.radius = 1.5;
        }
        if light.shadow_maps_enabled {
            light.shadow_maps_enabled = false;
        }
        if transform.translation.distance_squared(c.pos) > 1e-6 {
            transform.translation = c.pos;
        }
    } else {
        if light.intensity != 0.0 {
            light.intensity = 0.0;
        }
        if light.shadow_maps_enabled {
            light.shadow_maps_enabled = false;
        }
    }
}

/// Maintain a strictly bounded `MAX_VILLAGE_LIGHTS` (`8`) zero-churn pool of warm tungsten
/// non-shadow-casting `PointLight`s attached to up to 8 nearest intact `FacadeWindow` bays
/// around the camera in `Mood::Dusk` (spatially deduplicated by `25` world cells), and publish
/// active Dusk village spill lights plus active `UnitGlow` beacons into `gas.params.energy_sources`
/// (`weapon.x = 5.0`, terrain-only) so raymarched voxel terrain receives matching warm tungsten
/// street pools and IFF beacon light without double-lighting PBR meshes.
/// Strictly `intensity = 0.0` in `Golden`, `Overcast`, `Legacy`, `F3` voxel mode, or metric mode.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn sync_village_lights(
    mut commands: Commands,
    mut gas: ResMut<GasInput>,
    mood: Option<Res<render::world_light::Mood>>,
    lab: Option<Res<laboratory::Laboratory>>,
    cameras: Query<&Transform, (With<GasCamera>, Without<VillageLightSlot>)>,
    windows: Query<(&FacadeWindow, &Transform), Without<VillageLightSlot>>,
    unit_glows: Query<
        (&PointLight, &Transform),
        (
            With<moving::AegisHoverGlow>,
            Without<VillageLightSlot>,
            Without<GasCamera>,
        ),
    >,
    mut pool: ResMut<VillageLightPool>,
    mut lights: Query<(&VillageLightSlot, &mut PointLight, &mut Transform)>,
) {
    let active_mood = mood.as_deref().copied().unwrap_or_default();
    let metric_active = gas.params.look.y != 0.0
        || lab.as_ref().is_some_and(|l| l.metric_mode() != 0);
    let terrain_modern = gas.params.world_quality.x > 0.5 && !metric_active;
    let active = active_mood == render::world_light::Mood::Dusk && terrain_modern;

    let cam_pos = cameras
        .iter()
        .next()
        .map_or(Vec3::ZERO, |t| t.translation);

    let VillageLightPool {
        ref mut spawned,
        ref mut scratch,
        ref mut selected,
    } = *pool;

    scratch.clear();
    selected.clear();

    if active {
        for (win, tr) in &windows {
            let pos = if win.spill_pos != Vec3::ZERO {
                win.spill_pos
            } else {
                tr.translation
            };
            scratch.push(VillageLightCandidate {
                pos,
                seed: win.seed,
                dist_sq: pos.distance_squared(cam_pos),
            });
        }
        scratch.sort_by(|a, b| {
            a.dist_sq
                .total_cmp(&b.dist_sq)
                .then_with(|| a.pos.x.to_bits().cmp(&b.pos.x.to_bits()))
                .then_with(|| a.pos.y.to_bits().cmp(&b.pos.y.to_bits()))
                .then_with(|| a.pos.z.to_bits().cmp(&b.pos.z.to_bits()))
        });
        let min_sep_sq = VILLAGE_LIGHT_DEDUP_DIST * VILLAGE_LIGHT_DEDUP_DIST;
        for cand in scratch.iter() {
            if selected.len() >= MAX_VILLAGE_LIGHTS {
                break;
            }
            if selected
                .iter()
                .all(|prev| prev.pos.distance_squared(cand.pos) >= min_sep_sq)
            {
                selected.push(*cand);
            }
        }
    }

    if !*spawned {
        *spawned = true;
        for slot in 0..MAX_VILLAGE_LIGHTS {
            let mut light = PointLight {
                color: VILLAGE_LIGHT_COLOR,
                intensity: 0.0,
                range: 40.0,
                radius: 1.5,
                shadow_maps_enabled: false,
                ..default()
            };
            let mut transform = Transform::default();
            apply_village_light_slot(selected.get(slot), &mut light, &mut transform);
            commands.spawn((VillageLightSlot(slot), light, transform));
        }
    } else {
        for (slot, mut light, mut transform) in &mut lights {
            apply_village_light_slot(selected.get(slot.0), &mut light, &mut transform);
        }
    }

    // Publish active Dusk village spill lights and active unit beacons into the tiled
    // terrain point-light path (`weapon.x = 5.0` = terrain-only, never double-lights PBR meshes).
    let mut count = (gas.params.energy_count.x.max(0.0) as usize).min(render::gas::ENERGY_SOURCES);
    // The battle pass owns transient wrecks (tag 6). Replace only the
    // tail appended here, including when a paused view is refreshed.
    while count > 0 && gas.params.energy_sources[count - 1].weapon.x == 5.0 {
        gas.params.energy_sources[count - 1] = render::gas::EnergySource::default();
        count -= 1;
    }

    if terrain_modern {
        let village_lin = VILLAGE_LIGHT_COLOR.to_linear();
        let village_tint = Vec4::new(
            village_lin.red,
            village_lin.green.max(0.42),
            village_lin.blue.max(0.12),
            1.0,
        );
        for cand in selected.iter() {
            if count >= render::gas::ENERGY_SOURCES {
                break;
            }
            let (range, intensity) = village_light_params(cand.seed);
            let strength = (0.34 + 0.12 * ((intensity - 110_000.0) / 40_000.0)).clamp(0.25, 0.50);
            gas.params.energy_sources[count] = render::gas::EnergySource {
                energy: cand.pos.extend(strength),
                beam: Vec4::ZERO,
                weapon: Vec4::new(5.0, 0.0, range, 0.0),
                control: village_tint,
            };
            count += 1;
        }

        if count < render::gas::ENERGY_SOURCES {
            let mut beacons: Vec<(f32, Vec3, f32, f32, Vec4)> = unit_glows
                .iter()
                .filter(|(l, _)| l.intensity > 1.0 && l.range > 1.0)
                .map(|(l, tr)| {
                    let lin = l.color.to_linear();
                    let peak = lin.red.max(lin.green).max(lin.blue).max(1e-3);
                    let tint = Vec4::new(lin.red / peak, lin.green / peak, lin.blue / peak, 1.0);
                    let strength = (l.intensity / 450_000.0).clamp(0.14, 0.55);
                    (
                        tr.translation.distance_squared(cam_pos),
                        tr.translation,
                        l.range,
                        strength,
                        tint,
                    )
                })
                .collect();
            beacons.sort_by(|a, b| {
                a.0.total_cmp(&b.0)
                    .then_with(|| a.1.x.to_bits().cmp(&b.1.x.to_bits()))
                    .then_with(|| a.1.z.to_bits().cmp(&b.1.z.to_bits()))
            });
            for (_, pos, range, strength, tint) in beacons {
                if count >= render::gas::ENERGY_SOURCES {
                    break;
                }
                gas.params.energy_sources[count] = render::gas::EnergySource {
                    energy: pos.extend(strength),
                    beam: Vec4::ZERO,
                    weapon: Vec4::new(5.0, 0.0, range, 0.0),
                    control: tint,
                };
                count += 1;
            }
        }
    }

    gas.params.energy_count.x = count as f32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_bindings_deferred_cuts_survive_shift_and_do_not_starve_or_requeue_repairs() {
        let meshes = Assets::<Mesh>::default();
        let mut budget = CutBudget::default();
        let b = Bounds { lo: [0; 3], hi: [4; 3] };
        let pending = || {
            let mut spec = cap_bay(b, "crag_blade_q1", Box::default());
            if let SlotSpec::ArchBay { cut, .. } = &mut spec {
                *cut = CutState::Pending;
            }
            spec
        };
        assert!(budget.reserve(&meshes));
        assert!(!budget.reserve(&meshes));
        for id in [9, 12, 9, 25] {
            budget.update(id, &pending());
        }
        assert_eq!(budget.pending.len(), 3);
        assert_eq!(budget.next(&meshes), None);
        budget.attempted = 0;
        assert_eq!(budget.next(&meshes), Some(9));
        assert!(budget.reserve(&meshes));
        budget.update(9, &pending());
        assert_eq!(budget.next(&meshes), None);
        budget.attempted = 0;
        assert_eq!(budget.next(&meshes), Some(12));
        let mut repaired = pending();
        if let SlotSpec::ArchBay { was_intact, cut, .. } = &mut repaired {
            *was_intact = true;
            *cut = CutState::None;
        }
        budget.update(25, &repaired);
        assert_eq!(budget.next(&meshes), Some(9));
        assert_eq!(budget.next(&meshes), None);

        // A shift evicts 73, retains 90 as slot 0, and adds a repaired owner.
        budget.update(73, &pending());
        budget.update(90, &pending());
        budget.begin_reindex();
        for (id, spec) in [pending(), repaired].iter().enumerate() {
            budget.index(id, spec);
        }
        assert_eq!(budget.next(&meshes), Some(0));
        assert_eq!(budget.next(&meshes), None);
    }

    #[test]
    fn world_bindings_distant_rejected_cells_cannot_erase_the_physical_surface() {
        let b = Bounds { lo: [0; 3], hi: [4, 12, 4] };
        let bits = fracture::Cells::sample([4, 12, 4], |[x, _, _]| x != 3).unwrap();
        let mut spec = cap_bay(b, "crag_blade_q1", bits.into_words());
        let mut caps = CapGrid::new([8, 16, 8], 4..8);
        for state in [CutState::Rejected, CutState::Pending, CutState::None] {
            if let SlotSpec::ArchBay { cut, .. } = &mut spec {
                *cut = state;
            }
            caps.record(&spec, None);
            assert!(caps.wanted.is_empty());
        }
        if let SlotSpec::ArchBay { cut, .. } = &mut spec {
            *cut = CutState::Drawn;
        }
        caps.record(&spec, None);
        assert_eq!(caps.wanted[&[0, 0]], [[0, 4], [8, 12]]);
    }

    fn cap_bay(bounds: Bounds, kind: &str, solid_cells: Box<[u64]>) -> SlotSpec {
        SlotSpec::ArchBay {
            block_idx: 0, bounds, orig: bounds, mat: if kind.starts_with("shore_") { 10 } else { 2 },
            kind: kind.into(), bridge_along_x: true, across_idx: 0, across_count: 1,
            was_intact: false, cut: CutState::Drawn, solid_cells,
        }
    }

    #[test]
    fn world_bindings_distant_carved_caps_follow_rows_across_vertical_shift_and_repair() {
        let b = Bounds {
            lo: [1, 2, 1],
            hi: [9, 18, 5],
        };
        // Centers (2,2), (6,2), (8,2), (2,4), ... include clamped edge samples.
        let cells = fracture::Cells::sample([8, 16, 4], |[x, y, z]| {
            (x == 1 && z == 1 && y != 2 && y != 12) || (x == 7 && z == 3)
        })
        .unwrap();
        let mut spec = cap_bay(b, "shore_berm_q1", cells.into_words());
        let mut caps = CapGrid::new([9, 24, 5], 6..12);
        caps.record(&spec, None);
        assert_eq!(caps.wanted.len(), 2);
        assert_eq!(caps.wanted[&[0, 0]], [[2, 4], [5, 6], [12, 14], [15, 18]]);
        assert_eq!(caps.wanted[&[2, 1]], [[2, 6], [12, 18]]);

        let mut moved = CapGrid::new([9, 24, 5], 3..16);
        moved.record(&spec, None);
        assert_eq!(moved.wanted[&[0, 0]], [[2, 3], [16, 18]]);
        let mut raw = CapGrid::new([9, 24, 5], 6..12);
        raw.record(&cap_bay(b, "shore_berm_q1", Box::default()), None);
        assert!(raw.wanted.is_empty());
        if let SlotSpec::ArchBay {
            was_intact,
            solid_cells,
            ..
        } = &mut spec
        {
            *was_intact = true;
            *solid_cells = Box::default();
        }
        raw.record(&spec, None);
        assert_eq!(raw.wanted.len(), 6);
        assert_eq!(raw.wanted[&[0, 0]], [[2, 6], [12, 18]]);
    }

    #[test]
    fn world_bindings_distant_segments_leave_solid_dda_between_wall_and_deck_parts() {
        struct Wall;
        impl voxel::Generator for Wall {
            fn material(&self, x: u32, _: u32, _: u32) -> u16 {
                if x == 23 {
                    0
                } else {
                    2
                }
            }
        }
        let world = voxel::World::new(96, 32, 32, 100_000, Box::new(Wall));
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64, 8, 8],
        };
        let b = Bounds {
            lo: [8, 0, 0],
            hi: [56, 10, 4],
        };
        let mut words = vec![0u32; window.words()];
        for z in 0..4 {
            for y in 0..8 {
                for x in 8..56 {
                    let i = window.index([x, y, z]).unwrap();
                    if x != 23 {
                        words[i / 8] |= terrain_nibble(2) << (4 * (i & 7));
                    }
                }
            }
        }
        for kind in ["wall", "deck"] {
            let mut mask = Mask {
                window,
                words: &words,
                bits: vec![0; DIRECTORY],
            };
            let mut instances = Vec::new();
            let mut rows = Vec::new();
            segment_with_world(
                &mut mask,
                Some(&world),
                b,
                b,
                2,
                kind,
                true,
                0,
                1,
                &mut instances,
                Some(&mut rows),
                0,
            );
            let spec = cap_bay(b, kind, bay_occupancy(&mask, &world, b, 2).collect());
            let mut library = AssetsByName::default();
            instances.push(Instance::simple("rubble_skirt", Transform::IDENTITY));
            for inst in &instances {
                library.insert(
                    inst.kind.clone(),
                    LibraryAsset {
                        mesh: default(),
                        material: default(),
                        foliage_tones: None,
                        arch_variants: None, stone: None,
                        cast_shadow: true,
                        is_window: false,
                    },
                );
            }
            let mut missing = Instance::simple("missing", Transform::IDENTITY);
            missing.segment = Some(b);
            instances.push(missing);
            let mut segments = Vec::new();
            let mut app = App::new();
            let mut entities = Vec::new();
            spawn_with_segments(
                &mut app.world_mut().commands(),
                &library,
                instances,
                &mut entities,
                Some(&mut segments),
            );
            assert_eq!(segments.len(), 2);
            assert_eq!(entities.len(), 3);
            let mut caps = CapGrid::new([96, 32, 32], window.span(1));
            caps.record(&spec, Some(&[]));
            assert!(caps.wanted.is_empty());
            caps.record(&spec, Some(&segments));
            assert_eq!(caps.wanted[&[3, 0]], [[8, 10]]);
            assert_eq!(caps.wanted[&[9, 0]], [[8, 10]]);
            // X=26 remains solid in the same unsplittable leaf as X=23.
            assert_eq!(world.material(26, 9, 2), 2);
            assert!(!caps.wanted.contains_key(&[6, 0]));
            for q in 2..14 {
                let x = (q * 4 + 2) as i32;
                let near = rows
                    .iter()
                    .any(|&([a, y, z], end)| y == 7 && z == 2 && (a..end).contains(&x));
                assert_eq!(near, caps.wanted.contains_key(&[q, 0]));
            }
            let slot = Slot {
                spec,
                footprint_xz: [[8, 0], [56, 4]],
                out_of_window_y: true,
                masked_rows: rows,
                distant_segments: Some(segments),
                entities,
                visit_stamp: 0,
            };
            let shifted = |x| TerrainWindow {
                origin: [x, 0, 0],
                ..window
            };
            assert!(slot_survives_window(&slot, window, shifted(8)));
            assert!(!slot_survives_window(&slot, window, shifted(16)));
            // A restored tier now passes the integrity test, but a previous
            // subset of that tier must be rebuilt before it can be reused.
            let full = Bounds {
                lo: [32, 0, 0],
                hi: [56, 10, 4],
            };
            let mut roof = Slot {
                spec: SlotSpec::PitchedRoof {
                    block_idx: 0,
                    end_idx: 1,
                    envelope: full,
                    tiers: vec![(full, full, 2, "roof".into())],
                },
                distant_segments: Some(vec![Bounds {
                    hi: [44, 10, 4],
                    ..full
                }]),
                ..slot
            };
            assert!(!slot_is_unchanged(&roof, &library, &mask, &world));
            roof.distant_segments = Some(vec![full]);
            assert!(slot_is_unchanged(&roof, &library, &mask, &world));
        }
    }

    #[test]
    fn world_bindings_camera_list_keeps_single_view_defaults() {
        assert_eq!(parse_cameras("2,1,7,5,4,0,0", 75.).unwrap()[0][7],75.);
        let views = parse_cameras("1,2,3,4,5,6,0,39|2,1,7,5,4,0,845",54.).unwrap();
        assert_eq!(views[0][7],39.);
        assert_eq!(views[1][6],845.);
        assert_eq!(views[1][7],54.);
        assert!(parse_cameras("1,2,3,1,1,3,0",45.).is_none());
        assert!(parse_cameras("1,2,3,4,5,6,0|NaN,2,3,4,5,6,0",45.).is_none());
    }

    #[test]
    fn world_bindings_camera_ortho_clears_the_aim_plane_and_keeps_framing() {
        let camera = parse_cameras("3950,644,3600,3310,367,4370,850", 40.).unwrap()[0];
        let axis = Vec3::from_slice(&camera) - Vec3::from_slice(&camera[3..]);
        let original = Vec3::new(640.,277.,-770.);
        assert!(axis.normalize().distance(original.normalize()) < 1e-6);
        assert!(axis.y - camera[6] * 0.5 * axis.normalize().xz().length() >= 23.99);
        assert_eq!(&camera[3..], &[3310.,367.,4370.,850.,40.]);
        for span in [0, 100] {
            let input = format!("3950,644,3600,3310,367,4370,{span}");
            assert_eq!(&parse_cameras(&input,40.).unwrap()[0][..3], &[3950.,644.,3600.]);
        }
    }

    #[test]
    fn world_bindings_structures_use_real_ore_and_separate_glass_from_signals() {
        use render::world_props::surface::SurfaceKind;
        for q in 0..4 {
            assert_eq!(owner_profile(&format!("fab_heap_q{q}")), Some((17, SurfaceKind::RockGranite)));
            assert_eq!(owner_profile(&format!("fab_red_q{q}")), Some((12, SurfaceKind::MetalSeam)));
            assert_eq!(owner_profile(&format!("arc_g_lamp_q{q}")), Some((12, SurfaceKind::WindowInterior)));
            assert_eq!(owner_profile(&format!("arc_c_base_q{q}")), Some((2, SurfaceKind::ConcretePad)));
        }
        for invalid in ["arc_c_base", "fab_bed_q4", "fab_bed_q01", "arc_s_foo_q1"] {
            assert!(reserved_profile(invalid) && owner_profile(invalid).is_none());
        }
        assert!(!allowed_owner_material(17));
        let window = TerrainWindow { origin: [0; 3], dims: [16; 3] };
        let words = vec![0xeeee_eeee; window.words()];
        let mut mask = Mask { window, words: &words, bits: vec![0; DIRECTORY] };
        let mut out = Vec::new();
        let b = Bounds { lo: [1, 2, 3], hi: [4, 4, 9] };
        for mat in [8, 18, 17] {
            segment_with_world(&mut mask, None, b, b, mat, "fab_heap_q2", false, 0, 1, &mut out, None, 0);
            assert_eq!(out.len(), usize::from(mat == 17));
        }
    }

    #[test]
    fn world_bindings_shore_distinguishes_sand_from_ore_in_the_same_mask() {
        use render::world_props::surface::SurfaceKind;
        assert_eq!(owner_profile("shore_boards_q1"), Some((5, SurfaceKind::Bark)));
        assert_eq!(owner_profile("shore_arm_q3"), Some((2, SurfaceKind::ConcretePad)));
        assert_eq!(owner_profile("shore_girder_q1"), Some((3, SurfaceKind::MetalSeam)));
        assert!(owner_profile("shore_arm_q4").is_none());
        struct Beach;
        impl voxel::Generator for Beach {
            fn material(&self, x: u32, _y: u32, _z: u32) -> u16 {
                if x == 4 { 8 } else { 10 }
            }
        }
        let world = voxel::World::new(64, 64, 64, 100_000, Box::new(Beach));
        let window = TerrainWindow { origin: [0; 3], dims: [16; 3] };
        assert_eq!(terrain_nibble(10), terrain_nibble(8));
        let words = vec![0x8888_8888; window.words()];
        let mut mask = Mask { window, words: &words, bits: vec![0; DIRECTORY] };
        let mut out = Vec::new();
        let sand = Bounds { lo: [1, 2, 3], hi: [4, 4, 9] };
        let ore = Bounds { hi: [5, 4, 9], ..sand };
        for (b, mat) in [(ore, 10), (ore, 8), (sand, 10)] {
            segment_with_world(&mut mask, Some(&world), b, b, mat, "shore_berm_q1",
                               false, 0, 1, &mut out, None, 0);
            assert_eq!(out.len(), usize::from(b == sand));
        }
        assert_eq!(out[0].pose.scale, Vec3::new(3., 2., 6.));
    }

    #[test]
    fn world_bindings_crag_masks_one_intact_bed_and_releases_the_whole_cut() {
        let w = TerrainWindow { origin: [16, 8, 24], dims: [32, 8, 32] };
        let b = Bounds { lo: [19, 9, 27], hi: [24, 14, 49] };
        let kind = "crag_blade_q3";
        assert!(owner_profile("crag_bed_q4").is_none());
        assert!(owner_profile("boulder_tall").is_none());
        let mut words = vec![0x6666_6666; w.words()];
        let mut bits = vec![0; DIRECTORY];
        let mut out = vec![];
        let mut rows = vec![];
        {
            let mut mask = Mask { window: w, words: &words, bits };
            segment_with_world(&mut mask, None, b, b, 6, kind, false, 0, 1, &mut out, Some(&mut rows), 0);
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].kind, kind);
            assert_eq!(out[0].pose.translation, Vec3::new(19., 9., 27.));
            assert_eq!(out[0].pose.scale, Vec3::new(5., 5., 22.));
            assert_eq!(out[0].pose.rotation, Quat::IDENTITY);
            assert_eq!(rows.len(), 5 * 22);
            assert_eq!(rows[0], ([19, 9, 27], 24));
            assert_eq!(rows[109], ([19, 13, 48], 24));
            assert!(mask.bits[DIRECTORY..].iter().any(|&x| x != 0));
            for (p, end) in rows.drain(..) {
                mask.clear_row(p, end);
            }
            out.clear();
            for clipped in [Bounds { lo: [15, 9, 27], ..b }, Bounds { hi: [24, 17, 49], ..b }] {
                segment(&mut mask, clipped, 6, kind, &mut out, 0);
            }
            // A later cut cannot resize the profile to the carved remainder.
            let part = Bounds { hi: [23, 14, 49], ..b };
            segment_with_world(&mut mask, None, part, b, 6, kind, false, 0, 1, &mut out, None, 0);
            assert!(out.is_empty());
            bits = mask.bits;
        }
        let i = w.index([20, 11, 29]).unwrap();
        words[i / 8] &= !(15 << (4 * (i & 7)));
        let mut mask = Mask { window: w, words: &words, bits };
        segment(&mut mask, b, 6, kind, &mut out, 0);
        assert!(out.is_empty());
        assert!(mask.bits[DIRECTORY..].iter().all(|&x| x == 0));
    }

    #[test]
    fn world_bindings_oriented_box_rotations_preserve_exact_bounds() {
        let b = Bounds {
            lo: [120, 40, 260],
            hi: [192, 94, 266],
        };
        let expected_lo = Vec3::new(120.0, 40.0, 260.0);
        let expected_hi = Vec3::new(192.0, 94.0, 266.0);
        for yaw in [BoxYaw::Deg0, BoxYaw::Deg90, BoxYaw::Deg180, BoxYaw::Deg270] {
            let pose = oriented_box_pose(b, yaw);
            let mut min_p = Vec3::splat(f32::INFINITY);
            let mut max_p = Vec3::splat(f32::NEG_INFINITY);
            for c in 0..8 {
                let local = Vec3::new(
                    (c & 1) as f32,
                    ((c >> 1) & 1) as f32,
                    ((c >> 2) & 1) as f32,
                );
                let world = pose.transform_point(local);
                min_p = min_p.min(world);
                max_p = max_p.max(world);
            }
            assert!((min_p - expected_lo).length() < 1e-3, "{min_p:?} vs {expected_lo:?}");
            assert!((max_p - expected_hi).length() < 1e-3, "{max_p:?} vs {expected_hi:?}");
        }
    }

    #[test]
    fn world_bindings_tree_root_burn_and_empty_region() {
        let w = TerrainWindow {
            origin: [0; 3],
            dims: [32, 48, 32],
        };
        let mut words = vec![0; w.words()];
        let mut tops = vec![0; 32 * 32];
        let (x, z, base, h) = (8, 8, 4, 19);
        tops[x + 32 * z] = (base + h) as u16;
        let mut put = |p, m| {
            let i = w.index(p).unwrap();
            words[i / 8] |= m << ((i & 7) * 4);
        };
        put([8, 3, 8], 7u32);
        for dy in 0..h {
            let radius = ((h - dy) / 3 + dy % 5 / 2).clamp(1, 9);
            for dz in -8i32..=8 {
                for dx in -8i32..=8 {
                    let m = if dx.abs() <= 1 && dz.abs() <= 1 && dy < h - 4 {
                        5
                    } else if dy > 5 && dx * dx + dz * dz < radius * radius {
                        4
                    } else {
                        0
                    };
                    put([8 + dx, base + dy, 8 + dz], m);
                }
            }
        }
        let count = |words: &[u32]| {
            let mut mask = Mask {
                window: w,
                words,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            forest(&mut mask, &tops, &[], &mut out);
            assert_eq!(mask.bits.len() > DIRECTORY, !out.is_empty());
            out.len()
        };
        assert_eq!(count(&words), 1);
        for y in [base - 1, base, base + 4] {
            let mut edited = words.clone();
            let i = w.index([8, y, 8]).unwrap();
            edited[i / 8] &= !(15 << ((i & 7) * 4));
            assert_eq!(count(&edited), 0);
        }
        let mut zone = battle_maps::FIELDS[2].layout().unwrap().zones[0].clone();
        zone.min = [0, 0];
        zone.max = [32, 9];
        let mut clipped = words.clone();
        let mut clipped_tops = vec![0; 32 * 32];
        for y in 0..48 {
            for z in 0..=8 {
                for x in 0..32 {
                    let i = w.index([x, y, z]).unwrap();
                    clipped[i / 8] &= !(15 << ((i & 7) * 4));
                }
            }
            if (words[w.index([8, y, 9]).unwrap() / 8] & 15) != 0 {
                clipped_tops[8 + 9 * 32] = (y + 1) as u16;
            }
        }
        let support = w.index([8, 3, 9]).unwrap();
        clipped[support / 8] |= 7 << ((support & 7) * 4);
        for expected in [1, 0] {
            let mut mask = Mask {
                window: w,
                words: &clipped,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            forest(
                &mut mask,
                &clipped_tops,
                std::slice::from_ref(&zone),
                &mut out,
            );
            assert_eq!(out.len(), expected);
            clipped[support / 8] &= !(15 << ((support & 7) * 4));
        }
        let mut map = battle_maps::FIELDS[1].layout().unwrap();
        map.blocks.clear();
        let mut gas = GasInput::default();
        gas.window = w;
        gas.params.world_quality.x = 1.;
        assert!(!enabled(&gas, &map, None, false));

        // Verify `P0-3` fix: `range-km.ron` (FIELDS[0]) & `range-caldera.ron` (FIELDS[7]) have
        // `forest_regions: None` and MUST enable 3D forests even when `kit` is `None`!
        for id in [0, 7] {
            let forest_map = battle_maps::FIELDS[id].layout().unwrap();
            assert!(enabled(&gas, &forest_map, None, false));
            // Verify `P1-2` fix: `at_map_scale = true` disables detail props cleanly!
            assert!(!enabled(&gas, &forest_map, None, true));
        }
    }

    #[test]
    fn world_bindings_ecs_wind_freezes_in_both_passes() {
        let mut app = App::new();
        app.insert_resource(GasInput::default());
        app.init_resource::<Batch>();
        app.add_systems(Update, animate);
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(0., 2., 45.),
            Projection::default(),
        ));
        let id = app
            .world_mut()
            .spawn((
                Plant {
                    rest: Quat::IDENTITY,
                    base_scale: Vec3::new(12., 28., 12.),
                    crown_gain: 1.,
                    lod: 0,
                    pine: true,
                    fixed_form: None,
                    stem: None,
                    trunk: false,
                    rigid: false,
                    wind_tick: i32::MIN,
                },
                Transform::from_scale(Vec3::new(12., 28., 12.)),
                Mesh3d::default(),
                Visibility::Inherited,
            ))
            .id();
        app.update();
        let paused = *app.world().get::<Transform>(id).unwrap();
        app.update();
        assert_eq!(*app.world().get::<Transform>(id).unwrap(), paused);
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .y = 1.5;
        app.update();
        assert_ne!(*app.world().get::<Transform>(id).unwrap(), paused);
    }

    #[test]
    fn world_bindings_after_menu_and_f3_covers_all_eight_battle_maps() {
        let expected_fields = [2, 3, 1, 0, 4, 5, 6, 7];
        for (i, id) in expected_fields.into_iter().enumerate() {
            let kit: pack::Kit = serde_json::from_slice(pack::MAPS[i]).unwrap();
            let mut layout = battle_maps::FIELDS[id].layout().unwrap();
            assert!(matches_map(&kit, &layout), "field {id} failed matches_map");
            layout.units.clear();
            layout.blocks.push(modding::range::RangeBlock {
                min: [100, 100, 100],
                max: [200, 200, 200],
                material: 0,
            });
            assert!(matches_map(&kit, &layout));
            let mut gas = GasInput::default();
            gas.window.dims = [1280, 192, 1280];
            for j in 0..16 {
                gas.params.world_quality.x = (j % 2) as f32;
                assert_eq!(enabled(&gas, &layout, Some(&kit), false), j % 2 == 1);
                assert!(!enabled(&gas, &layout, Some(&kit), true));
            }
            layout.blocks[0].material = 0;
            assert!(!matches_map(&kit, &layout));
        }
    }

    #[test]
    fn world_bindings_proving_ground_v2_matches_embedded_pack() {
        let kit: pack::Kit = serde_json::from_slice(pack::MAPS[8]).unwrap();
        let raw = include_str!("../../../../../data/range-proving-ground-v2.ron");
        let layout = modding::range::RangeLayout::from_ron(raw).unwrap();
        assert!(
            matches_map(&kit, &layout),
            "proving-ground-v2.bin must match data/range-proving-ground-v2.ron"
        );
    }

    #[test]
    fn world_bindings_recipes_load_gracefully_handles_bad_manifest_and_retains_builtins() {
        let sim = BlastRange::new(super::super::config(false, false));
        let missing = std::path::PathBuf::from("out/__nonexistent_world_kit__/manifest.json");
        let fallback = Recipes::load(Some(missing), &sim);
        assert_eq!(fallback.maps.len(), pack::MAPS.len());
        assert_eq!(fallback.shapes.len(), pack::SHAPES.len());
    }

    fn test_scene(sim: BlastRange) -> Scene {
        Scene {
            sim,
            generation: 0,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 0,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 0,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: false,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: true,
            notice: String::new(),
        }
    }

    #[test]
    fn world_bindings_edits_outside_prop_footprints_do_zero_respawns_and_zero_rebuilds() {
        let mut layout = battle_maps::FIELDS[2].layout().unwrap(); // Alpine Pass
        layout.units.clear();
        let sim = BlastRange::with_layout(super::super::config(false, false), layout.clone()).unwrap();
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let focus = [4460, layout.ground_level, 2640];
        let win = TerrainWindow::around(sim.size(), focus, [256, 192, 256], 8);
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes::load(None, &app.world().resource::<Scene>().sim));
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.add_systems(Update, publish);

        app.update();
        let initial_entities: Vec<Entity> = app
            .world()
            .resource::<Batch>()
            .slots
            .iter()
            .flat_map(|s| s.entities.iter().copied())
            .collect();
        assert!(!initial_entities.is_empty(), "expected spawned Alpine village props");
        let rev_before = app.world().resource::<GasInput>().prop_revision;

        // 1. Crater / dig edit in open ground OUTSIDE every prop footprint:
        // MUST do 0 entity despawns/respawns and 0 `prop_revision` uploads!
        let outside_xz = {
            let batch = app.world().resource::<Batch>();
            let w = app.world().resource::<GasInput>().window;
            let mut chosen = [w.origin[0] + 8, w.origin[2] + 8];
            'pick: for z in (w.origin[2] + 8..w.origin[2] + w.dims[2] as i32 - 8).step_by(4) {
                for x in (w.origin[0] + 8..w.origin[0] + w.dims[0] as i32 - 8).step_by(4) {
                    let inside_any = batch.slots.iter().any(|s| {
                        x >= s.footprint_xz[0][0] - 2
                            && x <= s.footprint_xz[1][0] + 2
                            && z >= s.footprint_xz[0][1] - 2
                            && z <= s.footprint_xz[1][1] + 2
                    });
                    if !inside_any {
                        chosen = [x, z];
                        break 'pick;
                    }
                }
            }
            chosen
        };
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(
                outside_xz[0] as u32,
                (layout.ground_level - 1) as u32,
                outside_xz[1] as u32,
            ));
            scene.sim.world.flush();
        }
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            // Apply edit to gas terrain_words & mark prop_dirty just like `apply_terrain`
            let p = [outside_xz[0], layout.ground_level - 1, outside_xz[1]];
            let idx = g.window.index(p).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            let w_idx = idx / 8;
            g.publish_terrain(std::iter::once(w_idx..w_idx + 1));
            g.prop_dirty = true;
        }
        app.update();

        let after_outside_entities: Vec<Entity> = app
            .world()
            .resource::<Batch>()
            .slots
            .iter()
            .flat_map(|s| s.entities.iter().copied())
            .collect();
        let rev_after_outside = app.world().resource::<GasInput>().prop_revision;
        assert_eq!(
            initial_entities, after_outside_entities,
            "edit outside prop footprints must not despawn/respawn any prop entities"
        );
        assert_eq!(
            rev_before, rev_after_outside,
            "edit outside prop footprints must not bump prop_revision or re-upload prop_mask"
        );

        // 2. Shell breach inside ONE wall voxel `[4390, 290, 2600]` of house `[16]`:
        // MUST update ONLY that damaged bay while keeping other house/roof entities untouched!
        let target_cell = [4390, 290, 2600];
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(
                target_cell[0] as u32,
                target_cell[1] as u32,
                target_cell[2] as u32,
            ));
            scene.sim.world.flush();
        }
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(target_cell).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            let w_idx = idx / 8;
            g.publish_terrain(std::iter::once(w_idx..w_idx + 1));
            g.prop_dirty = true;
        }
        app.update();

        let after_hit_entities: Vec<Entity> = app
            .world()
            .resource::<Batch>()
            .slots
            .iter()
            .flat_map(|s| s.entities.iter().copied())
            .collect();
        let preserved = initial_entities
            .iter()
            .filter(|e| after_hit_entities.contains(e))
            .count();
        assert!(
            preserved + 1 >= initial_entities.len(),
            "only the single breached wall bay should be replaced (preserved {preserved}/{})",
            initial_entities.len()
        );
        assert_ne!(
            app.world().resource::<GasInput>().prop_revision,
            rev_before,
            "breaching a wall bay must update prop_mask revision"
        );
    }

    #[test]
    fn world_bindings_moved_opening_invalidates_a_partly_damaged_wall_and_deck() {
        struct Panel;
        impl voxel::Generator for Panel {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if (3..60).contains(&x)
                    && (5..14).contains(&y)
                    && (6..13).contains(&z)
                    && !(6..25).contains(&x)
                {
                    2
                } else {
                    0
                }
            }
        }
        let mut world = voxel::World::new(64, 32, 32, 100_000, Box::new(Panel));
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64, 32, 32],
        };
        let b = Bounds {
            lo: [3, 5, 6],
            hi: [60, 14, 13],
        };
        let publish_words = |world: &voxel::World| {
            let mut words = vec![0u32; window.words()];
            for z in 6..13 {
                for y in 5..14 {
                    for x in 3..60 {
                        let p = [x, y, z];
                        let i = window.index(p).unwrap();
                        let mat = world.material(x as u32, y as u32, z as u32);
                        words[i / 8] |= terrain_nibble(mat) << (4 * (i & 7));
                    }
                }
            }
            words
        };
        let covers = |rows: &[([i32; 3], i32)], x| {
            rows.iter()
                .any(|&([a, y, z], end)| y == 8 && z == 9 && (a..end).contains(&x))
        };
        let library = AssetsByName::default();
        let before = publish_words(&world);
        let mut slots = Vec::new();
        for kind in ["wall", "deck"] {
            let mut mask = Mask {
                window,
                words: &before,
                bits: vec![0; DIRECTORY],
            };
            let mut rows = Vec::new();
            segment_with_world(
                &mut mask,
                Some(&world),
                b,
                b,
                2,
                kind,
                true,
                0,
                1,
                &mut Vec::new(),
                Some(&mut rows),
                0,
            );
            assert!(!covers(&rows, 15) && covers(&rows, 47));
            let slot = Slot {
                spec: SlotSpec::ArchBay {
                    block_idx: 0,
                    bounds: b,
                    orig: b,
                    mat: 2,
                    kind: kind.into(),
                    bridge_along_x: true,
                    across_idx: 0,
                    across_count: 1,
                    was_intact: false,
                    cut: CutState::None,
                    solid_cells: bay_occupancy(&mask, &world, b, 2).collect(),
                },
                footprint_xz: [[3, 6], [60, 13]],
                out_of_window_y: false,
                masked_rows: rows,
                distant_segments: None,
                entities: Vec::new(),
                visit_stamp: 0,
            };
            assert!(slot_is_unchanged(&slot, &library, &mask, &world));
            slots.push(slot);
        }
        // A single publication repairs the left opening while cutting
        // an equal through-section from the previously masked right side.
        for z in 6..13 {
            for y in 5..14 {
                for x in 6..25 {
                    world.queue_edit(voxel::Edit::put(x, y, z, 2));
                    world.queue_dig(x + 32, y, z);
                }
            }
        }
        while world.has_pending_edits() {
            world.flush();
        }
        assert!(!world.any_solid_box([38, 5, 6], [56, 13, 12]));
        let after = publish_words(&world);
        let count = |words: &[u32]| words.iter().map(|w| w.count_ones()).sum::<u32>();
        assert_eq!(count(&before), count(&after));
        for slot in slots {
            let SlotSpec::ArchBay { kind, .. } = &slot.spec else {
                unreachable!()
            };
            let mut mask = Mask {
                window,
                words: &after,
                bits: vec![0; DIRECTORY],
            };
            assert!(!slot_is_unchanged(&slot, &library, &mask, &world));
            let mut rows = Vec::new();
            segment_with_world(
                &mut mask,
                Some(&world),
                b,
                b,
                2,
                kind,
                true,
                0,
                1,
                &mut Vec::new(),
                Some(&mut rows),
                0,
            );
            assert!(covers(&rows, 15) && !covers(&rows, 47));
            assert!(rows.iter().all(|&([x, _, _], end)| end <= 38 || x >= 57));
        }
    }

    #[test]
    fn world_bindings_physical_bridge_detaches_once_across_chunks() {
        struct Bridge;
        impl voxel::Generator for Bridge {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if z == 8 && ((x == 8 && y < 40) || (y == 40 && (8..60).contains(&x))) {
                    2
                } else {
                    0
                }
            }
        }
        let mut world = voxel::World::new(64, 64, 64, 100_000, Box::new(Bridge));
        let mut collapse = voxel::collapse::CollapseLayer::new(&world);
        let mut bodies = voxel::Bodies::new(16, fx::Fx::from_int(10));
        let deck = Bounds {
            lo: [8, 40, 8],
            hi: [60, 41, 9],
        };
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };
        let publish_deck = |world: &voxel::World| {
            let mut words = vec![0; window.words()];
            for x in 8..60 {
                let i = window.index([x, 40, 8]).unwrap();
                words[i / 8] |= u32::from(world.material(x as u32, 40, 8)) << ((i & 7) * 4);
            }
            let mut mask = Mask {
                window,
                words: &words,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            segment(&mut mask, deck, 2, "deck", &mut out, 0);
            (out.len(), mask.bits.len() > DIRECTORY)
        };
        assert_eq!(publish_deck(&world), (1, true));
        world.queue_edit(voxel::Edit::dig(8, 4, 8));
        world.flush();
        let edits = world.edits().to_vec();
        assert_eq!(collapse.apply(&mut world, &edits, &mut bodies).detached, 1);
        world.flush();
        assert_eq!(publish_deck(&world), (0, false));
        assert_eq!(collapse.apply(&mut world, &[], &mut bodies).detached, 0);
    }

    #[test]
    fn world_bindings_support_loss_hands_back_without_a_static_shell() {
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [16; 3],
        };
        let bounds = Bounds {
            lo: [0; 3],
            hi: [16; 3],
        };
        for (mat, count) in [(0x22222222, 1), (0, 0), (0xffffffff, 0)] {
            let words = vec![mat; window.words()];
            let mut mask = Mask {
                window,
                words: &words,
                bits: vec![0; DIRECTORY],
            };
            let mut out = vec![];
            segment(&mut mask, bounds, 2, "pier", &mut out, 0);
            assert_eq!(out.len(), count);
            assert_eq!(mask.bits.len() == DIRECTORY, count == 0);
        }
    }

    #[test]
    fn world_bindings_breach_rubble_spawns_on_damage_and_clears_on_f3() {
        // Compact 256x64x256 synthetic village wall so this end-to-end test runs in milliseconds even in debug!
        let layout = modding::range::RangeLayout::from_ron(
            r#"(
                size: (256, 128, 256),
                ground_level: 16,
                gun: (180, 16, 180),
                gun_point: true,
                target: (180, 16, 128),
                airburst_on_target: false,
                clear_min: (0, 0),
                clear_max: (256, 256),
                units: [],
                power_milli: [1000],
                unit_resistance: 100,
                procedural_relief: false,
                forest_regions: Some([]),
                blocks: [
                    (min: (32, 16, 48), max: (80, 44, 54), material: 2),
                ],
            )"#,
        )
        .unwrap();
        let kit = pack::Kit {
            schema: "world-kit/1".into(),
            ground: 16,
            blocks: vec![[32, 16, 48, 80, 44, 54, 2]],
            kinds: vec!["wall".into()],
        };
        let sim =
            BlastRange::with_layout(super::super::config(false, false), layout.clone()).unwrap();
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let win = TerrainWindow {
            origin: [0, 0, 0],
            dims: [128, 64, 128],
        };
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: vec![kit],
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.add_systems(Update, publish);

        // Initial intact spawn.
        app.update();
        // Inject synthetic `rubble_skirt_01..03` assets into library (simulating WKM3 merged mesh.bin).
        {
            let dummy_mesh = app
                .world_mut()
                .resource_mut::<Assets<Mesh>>()
                .add(Mesh::new(
                    bevy::render::render_resource::PrimitiveTopology::TriangleList,
                    bevy::asset::RenderAssetUsages::default(),
                ));
            let dummy_mat = app
                .world_mut()
                .resource_mut::<Assets<StandardMaterial>>()
                .add(StandardMaterial::default());
            let mut batch = app.world_mut().resource_mut::<Batch>();
            for name in ["rubble_skirt_01", "rubble_skirt_02", "rubble_skirt_03"] {
                batch.library.insert(
                    name.into(),
                    LibraryAsset {
                        mesh: dummy_mesh.clone(),
                        material: dummy_mat.clone(),
                        foliage_tones: None,
                        arch_variants: None, stone: None,
                        cast_shadow: true,
                        is_window: false,
                    },
                );
            }
        }
        let rubble_before = app
            .world_mut()
            .query_filtered::<Entity, With<BreachRubble>>()
            .iter(app.world())
            .count();
        assert_eq!(rubble_before, 0, "intact buildings must spawn 0 breach rubble");

        // Breach ONE wall voxel `[56, 26, 50]` -> transitions that ArchBay intact -> damaged!
        let target_cell = [56, 26, 50];
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(
                target_cell[0] as u32,
                target_cell[1] as u32,
                target_cell[2] as u32,
            ));
            scene.sim.world.flush();
        }
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(target_cell).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            let w_idx = idx / 8;
            g.publish_terrain(std::iter::once(w_idx..w_idx + 1));
            g.prop_dirty = true;
        }
        app.update();

        let rubble_entities: Vec<Entity> = app
            .world_mut()
            .query_filtered::<Entity, (With<BreachRubble>, With<WorldProp>)>()
            .iter(app.world())
            .collect();
        assert!(
            (2..=3).contains(&rubble_entities.len()),
            "expected 2..=3 breach rubble skirts tagged WorldProp, got {}",
            rubble_entities.len()
        );
        // Every breach rubble entity MUST live inside `batch.slots[..].entities`!
        {
            let batch = app.world().resource::<Batch>();
            let all_slot_entities: BTreeSet<Entity> = batch
                .slots
                .iter()
                .flat_map(|s| s.entities.iter().copied())
                .collect();
            for e in &rubble_entities {
                assert!(
                    all_slot_entities.contains(e),
                    "breach rubble entity must be owned by its damaged slot"
                );
            }
        }

        // Toggle F3 voxel mode (`world_quality.x = 0.0`) -> 100% of rubble & world props MUST disappear!
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.0;
        app.update();
        let rubble_after_f3 = app
            .world_mut()
            .query_filtered::<Entity, With<BreachRubble>>()
            .iter(app.world())
            .count();
        let props_after_f3 = app
            .world_mut()
            .query_filtered::<Entity, With<WorldProp>>()
            .iter(app.world())
            .count();
        assert_eq!(rubble_after_f3, 0, "F3 must despawn all breach rubble skirts");
        assert_eq!(props_after_f3, 0, "F3 must despawn all WorldProp entities");
    }

    #[test]
    fn studio_trees_keep_cutout_and_bark_without_deciduous_modules_or_wpk() {
        use bevy::render::render_resource::TextureFormat;
        let mut lib = pack::decode(pack::SHAPES).unwrap();
        lib.retain(|k, _| matches!(k.as_str(), "pine" | "pine_trunk" | "shrub"));
        let bytes = include_bytes!("../../../../../data/asset-studio/world/range-industrial.bin");
        lib.extend(studio_trees::modules(bytes, true));
        let mut images = Assets::<Image>::default();
        attach_tree_surfaces(&mut lib, &mut images);
        // Only needles, bark, normal, ARM. No unused broadleaf atlas.
        assert_eq!(images.len(), 4);
        assert!(lib["shrub"].material.base_color_texture.is_none());
        let pine = &lib["pine"].material;
        let needle = images.get(pine.base_color_texture.as_ref().unwrap()).unwrap();
        assert_eq!(needle.texture_descriptor.mip_level_count, 11);
        assert_eq!(needle.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
        let pixels = &needle.data.as_ref().unwrap()[..1024*1024*4];
        assert!(pixels.chunks_exact(4).any(|rgba| rgba[3] < 107));
        assert!(pixels.chunks_exact(4).any(|rgba| rgba[3] > 108));
        let trunk = &lib["pine_trunk"].material;
        for (texture, format) in [
            (&trunk.base_color_texture, TextureFormat::Rgba8UnormSrgb),
            (&trunk.normal_map_texture, TextureFormat::Rgba8Unorm),
            (&trunk.metallic_roughness_texture, TextureFormat::Rgba8Unorm),
        ] {
            let image = images.get(texture.as_ref().unwrap()).unwrap();
            assert_eq!(image.texture_descriptor.mip_level_count, 10);
            assert_eq!(image.texture_descriptor.format, format);
        }
        assert_eq!(trunk.occlusion_texture, trunk.metallic_roughness_texture);
        for i in [1, 2, 3, studio_trees::FIELD] {
            let wood = &lib[CONIFERS[i].limbs].material;
            assert_eq!(wood.normal_map_texture, trunk.normal_map_texture);
            assert_eq!(wood.base_color_texture, trunk.base_color_texture);
            assert_eq!(wood.occlusion_texture, trunk.occlusion_texture);
            for name in CONIFERS[i].crown {
                let mat = &lib[name].material;
                assert_eq!(mat.base_color_texture, pine.base_color_texture);
                assert_eq!(mat.alpha_mode, AlphaMode::Mask(0.42));
                assert!(mat.cull_mode.is_none() && mat.diffuse_transmission > 0.);
            }
        }
        for variant in pack::foliage_tone_materials(pine) {
            assert_eq!(variant.base_color_texture, pine.base_color_texture);
            assert_eq!(variant.alpha_mode, AlphaMode::Mask(0.42));
        }
    }

    #[test]
    fn studio_planted_forms_keep_their_lods_without_replacing_scattered_pines() {
        let bytes = include_bytes!("../../../../../data/asset-studio/world/range-industrial.bin");
        assert_eq!(studio_trees::modules(bytes, false).len(), 12);
        let subset = studio_trees::modules(bytes, true);
        assert_eq!(subset.len(), 16);
        assert!(!subset.contains_key("pine") && !subset.contains_key("pine_limbs"));
        let core = pack::decode_builtin_subset(pack::SHAPES, &CONIFERS[0].crown).unwrap();
        let envelope = |mesh: &Mesh| {
            let Some(bevy::mesh::VertexAttributeValues::Float32x3(points)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else { panic!("missing crown positions") };
            let high = Vec3::splat(f32::INFINITY);
            points.iter().fold((high, -high), |(lo, hi), &position| {
                let p = Vec3::from(position);
                (lo.min(p), hi.max(p))
            })
        };
        for lod in 0..3 {
            let old = &core[CONIFERS[0].crown[lod]].mesh;
            let new = &subset[CONIFERS[studio_trees::FIELD].crown[lod]].mesh;
            assert_eq!(envelope(old), envelope(new));
            assert!(pack::mesh_triangles(new) > pack::mesh_triangles(old));
        }
        assert!(pack::decode_builtin_subset(bytes, &["missing_conifer"]).is_none());
        assert!(pack::decode_builtin_subset(&bytes[..bytes.len()-1], &["pine_edge"]).is_none());
        let mut library = AssetsByName::new();
        let mut meshes = Assets::<Mesh>::default();
        for (name, item) in subset {
            library.insert(name, LibraryAsset {
                mesh: meshes.add(item.mesh), material: Handle::default(), foliage_tones: None,
                arch_variants: None, stone: None, cast_shadow: item.cast_shadow, is_window: false,
            });
        }
        for name in ["pine", "pine_mid", "pine_far", "pine_trunk", "range_ash", "range_birch"] {
            library.insert(name.into(), LibraryAsset {
                mesh: Handle::default(), material: Handle::default(), foliage_tones: None,
                arch_variants: None, stone: None, cast_shadow: true, is_window: false,
            });
        }
        for (form, name) in [
            (2, "range_veteran"),
            (1, "range_fir"),
            (3, "pine_edge"),
            (studio_trees::FIELD, CONIFERS[studio_trees::FIELD].crown[0]),
        ] {
            let tree = &CONIFERS[form];
            assert_eq!(studio_trees::fixed(name), Some(form));
            assert!(library[tree.limbs].cast_shadow);
            assert_ne!(library[tree.limbs].mesh, library["pine_trunk"].mesh);
            for lod in 0..3 {
                assert!(library[tree.crown[lod]].cast_shadow);
                assert_ne!(library[tree.crown[lod]].mesh, library[CONIFERS[0].crown[lod]].mesh);
            }
            for n in 1..12 {
                let pose = Transform::from_xyz((n*38) as f32, 30., (n*13) as f32);
                let src = Instance::simple("pine", pose);
                let item = planted_species(src.clone(), &library, Some(form));
                assert_eq!(item.kind.as_str(), name);
                assert_eq!(item.pose, pose);
                assert_eq!(conifer_style(&library, pose.translation).crown[0], "pine");
                assert!(matches!(planted_species(src, &library, None).kind.as_str(),
                                 "range_ash" | "range_birch"));
            }
        }
    }

    #[test]
    fn conifer_neighbours_keep_local_variety_across_stand_boundaries() {
        // Equal-distance neighbours on both axes, inside or across what
        // used to be hard four-cell species boundaries.
        let mut totals = [0u32; 2];
        let mut same = totals;
        let mut counts = [0u32; 3];
        let at = |x: u32, z: u32| Vec3::new(x as f32 + 0.5, 30., z as f32 + 0.5);
        for i in 0..128 {
            for j in 0..128 {
                let (x, z) = (28 * i + 14, 28 * j + 14);
                let root = at(x, z);
                let form = conifer_form(root);
                counts[form] += 1;
                assert_eq!(form, conifer_form(root + Vec3::new(-0.35, 200., 0.35)));
                for (xx, zz) in [(x + 28, z), (x, z + 28)] {
                    let cross = usize::from(x / 112 != xx / 112 || z / 112 != zz / 112);
                    totals[cross] += 1;
                    same[cross] += u32::from(form == conifer_form(at(xx, zz)));
                }
            }
        }
        let rate = |k: usize| same[k] as f32 / totals[k] as f32;
        assert!((rate(0) - rate(1)).abs() < 0.03);
        assert!((0.42..0.55).contains(&rate(0)));
        for (n, expected) in counts.into_iter().zip([0.46, 0.32, 0.22]) {
            assert!((n as f32 / (128. * 128.) - expected).abs() < 0.03);
        }
    }

    #[test]
    fn conifer_forms_reuse_owner_pivots_and_follow_all_lods() {
        let mut library = AssetsByName::new();
        let mut meshes = Assets::<Mesh>::default();
        let mut pack = pack::decode(include_bytes!(
            "../../../../../data/asset-studio/world/range-industrial.bin"
        )).unwrap();
        let prices = tree_budget(&pack);
        assert!(prices[0] > prices[1] && prices[1] > prices[2]);
        for tree in &CONIFERS[..studio_trees::FIELD] {
            let wood = &pack[tree.limbs];
            assert!(wood.cast_shadow && matches!(wood.material.alpha_mode, AlphaMode::Opaque));
            assert!(pack::mesh_triangles(&wood.mesh) > 96);
            for (lod, &name) in tree.crown.iter().enumerate() {
                let extra = if lod == 0 { pack::mesh_triangles(&wood.mesh) } else { 0 };
                assert!(pack::mesh_triangles(&pack[name].mesh) + extra <= prices[lod]);
            }
            for name in tree.crown.into_iter().chain([tree.limbs]) {
                let item = pack.remove(name).unwrap();
                library.insert(name.into(), LibraryAsset {
                    mesh: meshes.add(item.mesh), material: Handle::default(), foliage_tones: None,
                    arch_variants: None, stone: None, cast_shadow: item.cast_shadow, is_window: false,
                });
            }
        }
        let mut counts = [0; 6];
        for i in 0..600 {
            let root = Vec3::new((i*37) as f32, 217., (i*23) as f32);
            let tree = conifer_style(&library, root);
            let kind = CONIFERS.iter().position(|t| t.limbs == tree.limbs).unwrap();
            assert_eq!(kind % 3, conifer_form(root));
            counts[kind] += 1;
            for lod in 0..=2 {
                let crown = conifer_at(&library, root + Vec3::Y*4., lod).unwrap();
                assert_eq!(library[tree.crown[lod]].mesh, crown.mesh);
                assert!(crown.cast_shadow);
            }
        }
        assert!(counts.into_iter().all(|n| n > 25));
        library.retain(|name, _| CONIFERS[0].crown.contains(&name.as_str()));
        for lod in 0..=2 {
            let fallback = conifer_at(&library, Vec3::new(415., 20., 504.), lod).unwrap();
            assert_eq!(fallback.mesh, library[CONIFERS[0].crown[lod]].mesh);
        }
    }

    #[test]
    fn cut_ignores_lod_history_while_continuous_travel_keeps_it() {
        for (extent, lod) in [(16., 2), (19., 1), (58., 1), (65., 0)] {
            for old in 0..=2 {
                assert_eq!(choose_pine_detail(extent, old, true), lod);
            }
        }
        assert_eq!(choose_pine_detail(58., 0, false), 0);
        assert_eq!(choose_pine_detail(58., 1, false), 1);
    }

    #[test]
    fn canopy_dense_elevated_pair_changes_only_needle_width() {
        let window = TerrainWindow { origin: [0; 3], dims: [256; 3] };
        let batch = Batch::canopy_fixture(window, Some(1));
        let mut world = World::new();
        let mut map = crate::range_woods::canopy_fixture();
        map.scattered_forest = true;
        map.forest_regions.as_mut().unwrap()[0].habitat = "f".repeat(36);
        let mut varied = false;
        for x in [112, 144, 176] {
            let [y, z] = [272, 144];
            let root = [x, y, z];
            let spread = range_fringes::crown::stand_spread(&map, x, z);
            let gain = range_fringes::crown::crown_gain(x, z, spread);
            varied |= (gain - 1.).abs() > 0.001;
            let [crown, stem] = batch.spawn_elevated_tree(
                &mut world.commands(), root, 38, None, Some(spread),
            );
            world.flush();
            let c = world.get::<Transform>(crown).unwrap();
            let s = world.get::<Transform>(stem).unwrap();
            let var = grove_variation(x, z);
            let width = range_fringes::crown::forest_width(38, true) * spread * var.width_scale;
            let scale = range_fringes::crown::stand_height(var.height_scale, spread);
            assert_eq!(s.scale, Vec3::new(width, 38. * scale, width));
            let (_, card) = range_fringes::crown::forest_card(38, spread, &var);
            assert!((card - 0.65 - s.scale.y).abs() < 0.0001);
            assert_eq!(s.translation, c.translation);
            assert_eq!(s.rotation, c.rotation);
            assert_eq!(c.scale, Vec3::new(width * gain, s.scale.y, width * gain));
            assert_eq!(world.get::<Plant>(crown).unwrap().base_scale, s.scale);
            assert_eq!(world.get::<Plant>(stem).unwrap().crown_gain, 1.);
            // Local slots reconstruct their pose from the stock envelope.
            let stock = pine_variation(x, z);
            let stock_width = range_fringes::crown::forest_width(38, false);
            let mut instances = Vec::new();
            plant_pine(&mut instances, Vec3::ZERO, stock_width, 38., stock);
            let local = ForestEval {
                inst: instances.pop().unwrap(), anchor: root, centre: [x, z],
                base_y: y, top_y: y + 38, tree_height: 38, clipped: false,
                width: stock_width, seed: 0, leaves: 1, rows: Vec::new(),
            }.with_crown(Some(&map));
            assert_eq!(local.anchor, root);
            assert_eq!((local.tree_height, local.top_y, local.base_y), (38, y + 38, y));
            assert_eq!(local.inst.crown_gain, gain);
            assert!(local.inst.pose.scale.abs_diff_eq(s.scale, 0.0001));
            assert!((local.width * stock.width_scale - stock_width * spread * var.width_scale).abs() < 0.0001);
        }
        assert!(varied);
    }

    #[test]
    fn elevated_trees_follow_horizontal_window_with_hysteresis() {
        let window = TerrainWindow { origin: [400, 200, 320], dims: [1280, 192, 1280] };
        let empty = Batch { window, generation: Some(3), range_library: true, ..default() };
        assert_eq!(empty.elevated_budget(), 0);
        assert_eq!(Batch::canopy_fixture(window, None).elevated_budget(), 0);
        let batch = Batch::canopy_fixture(window, Some(3));
        let root = [411, 610, 380];
        assert!(!batch.window.holds(root));
        assert!(batch.elevated_tree(root[0], root[2], false));
        assert!(!batch.elevated_tree(310, 380, false));
        assert!(batch.elevated_tree(310, 380, true));
        assert!(!batch.elevated_tree(310, 1800, true));
        assert_eq!(batch.elevated_budget(), MAX_PROPS / 2);
        let mut world = World::new();
        let [crown, trunk] = batch.spawn_elevated_tree(&mut world.commands(), root, 38, None, None);
        world.flush();
        assert_eq!(world.get::<Transform>(crown).unwrap(), world.get::<Transform>(trunk).unwrap());
        assert!(world.get::<Plant>(crown).unwrap().pine);
        assert_eq!(world.get::<bevy::mesh::MeshTag>(crown).unwrap().0, CROWN_TAG);
        assert!(world.get::<bevy::mesh::MeshTag>(trunk).is_none());
        assert!(world.get::<Plant>(trunk).unwrap().trunk);
    }

    #[test]
    fn studio_canopy_promotes_only_complete_pairs_with_all_lods() {
        let window = TerrainWindow { origin: [0; 3], dims: [640, 192, 640] };
        let mut batch = Batch::canopy_fixture(window, Some(1));
        batch.range_library = false;
        batch.studio_library = true;
        assert_eq!(batch.elevated_budget(), 0);
        for name in ["pine_mid", "pine_far"] {
            let mut crown = batch.library["pine"].clone();
            crown.cast_shadow = casts_shadow(name, true, batch.studio_library);
            assert!(crown.cast_shadow);
            assert!(!casts_shadow(name, false, batch.studio_library));
            batch.library.insert(name.into(), crown);
        }
        assert_eq!(batch.elevated_budget(), MAX_PROPS / 2);
        batch.studio_library = false;
        assert_eq!(batch.elevated_budget(), 0);
        batch.studio_library = true;
        batch.library.remove("pine_trunk");
        assert_eq!(batch.elevated_budget(), 0);
    }

    #[test]
    fn world_bindings_pine_trunk_pairs_and_lod_toggles_crown_shadow_caster() {
        pine_shadow_transitions(false);
        pine_shadow_transitions(true);
        assert!(!casts_shadow("pine_far", false, true));
    }

    fn pine_shadow_transitions(range: bool) {
        let mut app = App::new();
        app.insert_resource(GasInput::default());
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.add_systems(Update, animate);

        let mk_mesh = |meshes: &mut Assets<Mesh>| {
            meshes.add(Mesh::new(
                bevy::render::render_resource::PrimitiveTopology::TriangleList,
                bevy::asset::RenderAssetUsages::default(),
            ))
        };
        let (m_pine, m_mid, m_far, m_trunk, m_limbs) = {
            let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
            (
                mk_mesh(&mut meshes),
                mk_mesh(&mut meshes),
                mk_mesh(&mut meshes),
                mk_mesh(&mut meshes),
                mk_mesh(&mut meshes),
            )
        };
        let (mat_foliage, mat_trunk) = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            (
                mats.add(StandardMaterial::default()),
                mats.add(StandardMaterial::default()),
            )
        };
        {
            let mut batch = app.world_mut().resource_mut::<Batch>();
            batch.pine_tris = [420, 150, 28];
            for (name, mesh, mat, shadow) in [
                ("pine", m_pine.clone(), mat_foliage.clone(), true),
                ("pine_mid", m_mid.clone(), mat_foliage.clone(), true),
                ("pine_far", m_far.clone(), mat_foliage.clone(), true),
                ("pine_trunk", m_trunk.clone(), mat_trunk.clone(), true),
            ] {
                batch.library.insert(
                    name.into(),
                    LibraryAsset {
                        mesh,
                        material: mat,
                        foliage_tones: None,
                        arch_variants: None, stone: None,
                        cast_shadow: casts_shadow(name, shadow, range),
                        is_window: false,
                    },
                );
            }
            if range {
                let mut branches = batch.library["pine_trunk"].clone();
                branches.mesh = m_limbs.clone();
                batch.library.insert("pine_limbs".into(), branches);
            }
        }

        // Spawn pine via `spawn_instances` -> MUST produce paired crown + trunk with identical pose!
        let pose = Transform::from_xyz(0.0, 0.0, 0.0)
            .with_rotation(Quat::from_rotation_y(0.5))
            .with_scale(Vec3::new(12.0, 28.0, 12.0));
        let mut spawned = Vec::new();
        {
            let lib = app.world().resource::<Batch>().library.clone();
            let mut commands = app.world_mut().commands();
            spawn_instances(
                &mut commands,
                &lib,
                vec![Instance::simple("pine", pose)],
                &mut spawned,
            );
        }
        app.world_mut().flush();
        assert_eq!(spawned.len(), 2, "expected paired pine crown + pine_trunk");
        let (crown, trunk) = (spawned[0], spawned[1]);
        let near_wood = if range { &m_limbs } else { &m_trunk };
        assert_eq!(&app.world().get::<Mesh3d>(trunk).unwrap().0, near_wood);
        assert_eq!(app.world().get::<Plant>(crown).unwrap().stem, range.then_some(trunk));
        assert_eq!(
            *app.world().get::<Transform>(crown).unwrap(),
            *app.world().get::<Transform>(trunk).unwrap()
        );
        assert!(app.world().get::<bevy::light::NotShadowCaster>(crown).is_none());
        assert!(app.world().get::<bevy::light::NotShadowCaster>(trunk).is_none());

        // Place camera at mid range (`z = 260`, ~32px -> LOD 1 `pine_mid`) -> crown gets 1.04x XZ boost, trunk stays unchanged!
        let cam = app
            .world_mut()
            .spawn((
                GasCamera,
                Transform::from_xyz(0.0, 15.0, 260.0),
                Projection::Perspective(PerspectiveProjection {
                    fov: 75_f32.to_radians(),
                    ..default()
                }),
            ))
            .id();
        app.update();
        assert_eq!(app.world().get::<Plant>(crown).unwrap().lod, 1);
        assert_eq!(app.world().get::<Mesh3d>(crown).unwrap().0, m_mid);
        assert_eq!(&app.world().get::<Mesh3d>(trunk).unwrap().0, &m_trunk);
        assert_eq!(app.world().get::<bevy::light::NotShadowCaster>(crown).is_none(), range);
        let mid_scale = app.world().get::<Transform>(crown).unwrap().scale;
        assert!((mid_scale.x - 12.0 * pine_lod_xz_boost(1)).abs() < 1e-4);
        assert!((mid_scale.y - 28.0).abs() < 1e-4);
        assert!((mid_scale.z - 12.0 * pine_lod_xz_boost(1)).abs() < 1e-4);
        assert_eq!(
            app.world().get::<Transform>(trunk).unwrap().scale,
            Vec3::new(12.0, 28.0, 12.0),
            "opaque pine_trunk must not inherit lateral canopy LOD boost"
        );

        // At LOD 2 the conventional kit culls alpha shadows. The range keeps them.
        app.world_mut().get_mut::<Transform>(cam).unwrap().translation =
            Vec3::new(0.0, 20.0, 1200.0);
        app.update();
        assert_eq!(app.world().get::<Plant>(crown).unwrap().lod, 2);
        assert_eq!(app.world().get::<Mesh3d>(crown).unwrap().0, m_far);
        assert_eq!(&app.world().get::<Mesh3d>(trunk).unwrap().0, &m_trunk);
        let far_scale = app.world().get::<Transform>(crown).unwrap().scale;
        assert!((far_scale.x - 12.0 * pine_lod_xz_boost(2)).abs() < 1e-4);
        assert!((far_scale.y - 28.0).abs() < 1e-4);
        assert!((far_scale.z - 12.0 * pine_lod_xz_boost(2)).abs() < 1e-4);
        assert_eq!(
            app.world().get::<Transform>(trunk).unwrap().scale,
            Vec3::new(12.0, 28.0, 12.0)
        );
        assert_eq!(app.world().get::<bevy::light::NotShadowCaster>(crown).is_none(), range);
        assert!(
            app.world().get::<bevy::light::NotShadowCaster>(trunk).is_none(),
            "opaque pine_trunk must keep casting shadows"
        );
        assert_eq!(
            *app.world().get::<Visibility>(trunk).unwrap(),
            Visibility::Inherited
        );

        // Move camera close (Cascade-0) + advance wind time -> crown restores exact base_scale, regains shadow casting & sways in lockstep with trunk!
        app.world_mut().get_mut::<Transform>(cam).unwrap().translation =
            Vec3::new(0.0, 5.0, 40.0);
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .y = 2.0;
        app.update();
        assert_eq!(app.world().get::<Plant>(crown).unwrap().lod, 0);
        assert_eq!(app.world().get::<Mesh3d>(crown).unwrap().0, m_pine);
        assert_eq!(&app.world().get::<Mesh3d>(trunk).unwrap().0, near_wood);
        assert_eq!(
            app.world().get::<Transform>(crown).unwrap().scale,
            Vec3::new(12.0, 28.0, 12.0),
            "returning to LOD 0 must restore exact base_scale with zero drift"
        );
        assert!(
            app.world().get::<bevy::light::NotShadowCaster>(crown).is_none(),
            "near Cascade-0 pine crown must cast shadows"
        );
        assert_eq!(
            app.world().get::<Transform>(crown).unwrap().rotation,
            app.world().get::<Transform>(trunk).unwrap().rotation,
            "paired pine crown and trunk must sway in exact wind lockstep"
        );
        if range {
            // FixedVertical changes before the camera system has recomputed
            // area. Return to the same paused view from opposite zoom levels.
            app.world_mut().resource_mut::<Batch>().scattered_forest = true;
            // Introduce a dense crown before changing level. The same
            // projected-size thresholds must still select the same meshes.
            app.world_mut().get_mut::<Plant>(crown).unwrap().crown_gain = 1.08;
            let mut at = |px: f32| {
                let viewport_height = 1080. * 12. / px;
                *app.world_mut().get_mut::<Projection>(cam).unwrap() =
                    Projection::Orthographic(OrthographicProjection {
                        scaling_mode: bevy::camera::ScalingMode::FixedVertical { viewport_height },
                        ..OrthographicProjection::default_3d()
                    });
                app.update();
                let world = app.world();
                let tree = world.get::<Plant>(crown).unwrap();
                let pose = world.get::<Transform>(crown).unwrap();
                let xz = 12. * pine_lod_xz_boost(tree.lod) * 1.08;
                assert!(pose.scale.abs_diff_eq(Vec3::new(xz, 28., xz), 0.0001));
                assert_eq!(
                    world.get::<Transform>(trunk).unwrap().scale,
                    Vec3::new(12.0, 28.0, 12.0)
                );
                (
                    tree.lod,
                    world.get::<Mesh3d>(crown).unwrap().0.id(),
                    pose.scale,
                    world.get::<bevy::light::NotShadowCaster>(crown).is_some(),
                )
            };
            for (lo, stop, hi, mid) in [(45., 62., 82., 1), (12., 18., 24., 2)] {
                assert_eq!(at(lo).0, mid);
                let before = at(stop);
                assert_eq!(at(hi).0, mid - 1);
                assert_eq!(at(stop), before);
            }
        }
    }

    #[test]
    fn canopy_handoff_releases_detail_and_wind_even_on_the_same_camera() {
        let mut app = App::new();
        app.insert_resource(GasInput::default());
        let mut batch = Batch::default();
        batch.scattered_forest = true;
        // Exactly one near fits. Two visible owners must share the mid tier.
        batch.pine_tris = [700_000, 290_000, 150_000];
        app.insert_resource(batch).add_systems(Update, animate);
        app.world_mut().spawn((
            GasCamera, Transform::IDENTITY,
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: bevy::camera::ScalingMode::FixedVertical { viewport_height: 108. },
                ..OrthographicProjection::default_3d()
            }),
        ));
        let mut spawn = |x: f32, trunk: bool| {
            app.world_mut().spawn((
                Mesh3d::default(), Transform::from_xyz(x, 0., 0.), Visibility::Inherited,
                Plant {
                    pine: !trunk, trunk, lod: 2, rigid: false, stem: None, fixed_form: None,
                    rest: Quat::from_rotation_y(1.), wind_tick: i32::MIN,
                    base_scale: Vec3::new(12., 28., 12.), crown_gain: 1.,
                },
            )).id()
        };
        let active = spawn(1., false);
        let held = spawn(11., false);
        let trunk = spawn(11., true);
        app.update();
        let level = |app: &App, id| app.world().get::<Plant>(id).unwrap().lod;
        assert_eq!(level(&app, active), 1);
        assert_eq!(level(&app, held), 1);
        for e in [held, trunk] {
            *app.world_mut().get_mut::<Visibility>(e).unwrap() = Visibility::Hidden;
            app.world_mut().get_mut::<Transform>(e).unwrap().rotation = Quat::IDENTITY;
            app.world_mut().get_mut::<Plant>(e).unwrap().wind_tick = i32::MIN;
        }
        refresh_plant_budget();
        app.update();
        assert_eq!(level(&app, active), 0);
        assert_eq!(level(&app, held), 1);
        app.world_mut().resource_mut::<GasInput>().params.world_quality.y = 2.;
        app.update();
        for e in [held, trunk] {
            assert_eq!(app.world().get::<Plant>(e).unwrap().wind_tick, i32::MIN);
            assert_eq!(app.world().get::<Transform>(e).unwrap().rotation, Quat::IDENTITY);
            *app.world_mut().get_mut::<Visibility>(e).unwrap() = Visibility::Inherited;
        }
        refresh_plant_budget();
        app.update();
        assert_eq!(level(&app, active), 1);
        for e in [held, trunk] {
            assert_ne!(app.world().get::<Transform>(e).unwrap().rotation, Quat::IDENTITY);
        }
    }

    #[test]
    fn world_bindings_dusk_mood_boosts_window_emissive() {
        let mut materials = Assets::<StandardMaterial>::default();
        let mut images = Assets::<Image>::default();
        let dummy_em = images.add(Image::default());
        let win_handle = materials.add(StandardMaterial {
            emissive_texture: Some(dummy_em),
            emissive: LinearRgba::BLACK,
            ..default()
        });
        let wall_handle = materials.add(StandardMaterial::default());
        let mut batch = Batch::default();
        batch.library.insert(
            "window".into(),
            LibraryAsset {
                mesh: Handle::default(),
                material: win_handle.clone(),
                foliage_tones: None,
                arch_variants: None, stone: None,
                cast_shadow: true,
                is_window: true,
            },
        );
        batch.library.insert(
            "wall".into(),
            LibraryAsset {
                mesh: Handle::default(),
                material: wall_handle.clone(),
                foliage_tones: None,
                arch_variants: None, stone: None,
                cast_shadow: true,
                is_window: false,
            },
        );

        sync_window_emissive(&mut batch, &mut materials, render::world_light::Mood::Golden);
        let golden_r = materials.get(&win_handle).unwrap().emissive.red;
        assert!(golden_r > 0.1 && golden_r < 1.0);

        sync_window_emissive(&mut batch, &mut materials, render::world_light::Mood::Dusk);
        let dusk_em = materials.get(&win_handle).unwrap().emissive;
        assert!(dusk_em.red > golden_r * 3.0 && dusk_em.red > dusk_em.blue);
        assert_eq!(
            materials.get(&wall_handle).unwrap().emissive,
            LinearRgba::BLACK
        );

        sync_window_emissive(&mut batch, &mut materials, render::world_light::Mood::Legacy);
        assert_eq!(
            materials.get(&win_handle).unwrap().emissive,
            LinearRgba::BLACK
        );
    }

    #[test]
    fn world_bindings_wall_facade_windows_glow_at_dusk_and_teardown_on_damage_and_f3() {
        let layout = modding::range::RangeLayout::from_ron(
            r#"(
                size: (256, 128, 256),
                ground_level: 16,
                gun: (180, 16, 180),
                gun_point: true,
                target: (180, 16, 128),
                airburst_on_target: false,
                clear_min: (0, 0),
                clear_max: (256, 256),
                units: [],
                power_milli: [1000],
                unit_resistance: 100,
                procedural_relief: false,
                forest_regions: Some([]),
                blocks: [
                    (min: (24, 16, 40), max: (72, 46, 46), material: 2),
                    (min: (24, 16, 80), max: (72, 46, 86), material: 2),
                ],
            )"#,
        )
        .unwrap();
        let kit = pack::Kit {
            schema: "world-kit/1".into(),
            ground: 16,
            blocks: vec![
                [24, 16, 40, 72, 46, 46, 2],
                [24, 16, 80, 72, 46, 86, 2],
            ],
            kinds: vec!["wall".into(), "masonry".into()],
        };
        let sim =
            BlastRange::with_layout(super::super::config(false, false), layout.clone()).unwrap();
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let win = TerrainWindow {
            origin: [0, 0, 0],
            dims: [128, 64, 128],
        };
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: vec![kit],
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.insert_resource(render::world_light::Mood::Golden);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, publish);

        // 1. Spawn intact `wall` + `masonry` bays in Golden mood -> 2 paired FacadeWindow children.
        app.update();
        let panes: Vec<(Entity, Handle<StandardMaterial>, bool)> = app
            .world_mut()
            .query_filtered::<(Entity, &MeshMaterial3d<StandardMaterial>, Option<&bevy::light::NotShadowCaster>), (With<FacadeWindow>, With<WorldProp>)>()
            .iter(app.world())
            .map(|(e, mat, nsc)| (e, mat.0.clone(), nsc.is_some()))
            .collect();
        assert_eq!(panes.len(), 2, "expected 1 FacadeWindow for wall and 1 for masonry");
        assert!(panes.iter().all(|p| p.2), "facade windows must not cast shadows");
        assert_eq!(panes[0].1, panes[1].1, "facade windows should share WindowInterior material");
        let golden_em = app
            .world()
            .resource::<Assets<StandardMaterial>>()
            .get(&panes[0].1)
            .unwrap()
            .emissive;
        assert!(golden_em.red > 0.1 && golden_em.red < 1.0);

        // 2. Switch Mood -> Dusk: boosts paired FacadeWindow emissive to warm cozy amber!
        *app.world_mut().resource_mut::<render::world_light::Mood>() =
            render::world_light::Mood::Dusk;
        app.update();
        let dusk_em = app
            .world()
            .resource::<Assets<StandardMaterial>>()
            .get(&panes[0].1)
            .unwrap()
            .emissive;
        assert!(
            dusk_em.red > golden_em.red * 3.0 && dusk_em.red > dusk_em.blue,
            "Dusk must boost facade window amber glow: {dusk_em:?} vs {golden_em:?}"
        );

        // 3. Distant edit outside both walls -> ZERO respawns of FacadeWindow entities!
        let distant_cell = [110, 15, 110];
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(
                distant_cell[0] as u32,
                distant_cell[1] as u32,
                distant_cell[2] as u32,
            ));
            scene.sim.world.flush();
        }
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(distant_cell).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            let w_idx = idx / 8;
            g.publish_terrain(std::iter::once(w_idx..w_idx + 1));
            g.prop_dirty = true;
        }
        app.update();
        let panes_after_distant: Vec<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<FacadeWindow>>()
            .iter(app.world())
            .collect();
        assert_eq!(panes_after_distant.len(), 2);
        assert!(
            panes.iter().all(|(e, _, _)| panes_after_distant.contains(e)),
            "distant terrain edits must not respawn facade windows"
        );

        // 4. Damage the first wall (`z in 40..46`) -> its FacadeWindow despawns while masonry's stays!
        let wall_cell = [48, 28, 42];
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(
                wall_cell[0] as u32,
                wall_cell[1] as u32,
                wall_cell[2] as u32,
            ));
            scene.sim.world.flush();
        }
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(wall_cell).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            let w_idx = idx / 8;
            g.publish_terrain(std::iter::once(w_idx..w_idx + 1));
            g.prop_dirty = true;
        }
        app.update();
        let panes_after_hit = app
            .world_mut()
            .query_filtered::<Entity, With<FacadeWindow>>()
            .iter(app.world())
            .count();
        assert_eq!(
            panes_after_hit, 1,
            "damaging wall section must despawn its FacadeWindow while leaving masonry intact"
        );

        // 5. Toggle F3 voxel mode -> ALL remaining FacadeWindow & WorldProp entities disappear!
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.0;
        app.update();
        let panes_after_f3 = app
            .world_mut()
            .query_filtered::<Entity, With<FacadeWindow>>()
            .iter(app.world())
            .count();
        let props_after_f3 = app
            .world_mut()
            .query_filtered::<Entity, With<WorldProp>>()
            .iter(app.world())
            .count();
        assert_eq!(panes_after_f3, 0, "F3 must despawn all FacadeWindow entities");
        assert_eq!(props_after_f3, 0, "F3 must despawn all WorldProp entities");
    }

    #[test]
    fn world_bindings_dusk_village_lights_cap_dedup_mood_and_blast_teardown() {
        let mut app = App::new();
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        app.insert_resource(gas);
        app.insert_resource(render::world_light::Mood::Dusk);
        app.init_resource::<VillageLightPool>();
        app.add_systems(Update, sync_village_lights);

        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(0.0, 40.0, 0.0),
            Projection::default(),
        ));

        // Spawn 12 well-spaced windows (every 30 cells) PLUS 2 stacked windows only 10 cells
        // from the first house so we test both the MAX_VILLAGE_LIGHTS=8 cap and 25-cell dedup.
        let mut window_entities = Vec::new();
        for i in 0..12 {
            let pos = Vec3::new((i as f32) * 30.0, 24.0, 0.0);
            let e = app
                .world_mut()
                .spawn((
                    FacadeWindow {
                        spill_pos: pos,
                        seed: mix32(i as u32 + 1),
                    },
                    Transform::from_translation(pos),
                ))
                .id();
            window_entities.push((e, pos));
        }
        // Two close neighbors on house 0 (distances 10 and 15 < 25) must be deduplicated out.
        for dx in [10.0_f32, 15.0_f32] {
            let pos = Vec3::new(dx, 24.0, 0.0);
            app.world_mut().spawn((
                FacadeWindow {
                    spill_pos: pos,
                    seed: mix32(999 + dx as u32),
                },
                Transform::from_translation(pos),
            ));
        }

        let snapshot_lights = |app: &mut App| -> Vec<(Entity, usize, Color, f32, f32, bool, Vec3)> {
            let mut q = app
                .world_mut()
                .query::<(Entity, &VillageLightSlot, &PointLight, &Transform)>();
            let mut rows: Vec<_> = q
                .iter(app.world())
                .map(|(e, s, l, t)| {
                    (
                        e,
                        s.0,
                        l.color,
                        l.intensity,
                        l.range,
                        l.shadow_maps_enabled,
                        t.translation,
                    )
                })
                .collect();
            rows.sort_by_key(|r| r.1);
            rows
        };

        // 1. Dusk mode -> exactly 8 non-shadow-casting tungsten lights, all >= 25 cells apart!
        app.update();
        let dusk_rows = snapshot_lights(&mut app);
        assert_eq!(dusk_rows.len(), MAX_VILLAGE_LIGHTS);
        let pool_ids: Vec<Entity> = dusk_rows.iter().map(|r| r.0).collect();
        for r in &dusk_rows {
            assert_eq!(r.2, VILLAGE_LIGHT_COLOR);
            assert!(
                (110_000.0..=150_000.0).contains(&r.3),
                "expected warm intensity 110k..150k, got {}",
                r.3
            );
            assert!(
                (36.0..=44.0).contains(&r.4),
                "expected cozy range 36..44, got {}",
                r.4
            );
            assert!(!r.5, "village lights must never cast shadows");
        }
        for i in 0..dusk_rows.len() {
            for j in (i + 1)..dusk_rows.len() {
                let d = dusk_rows[i].6.distance(dusk_rows[j].6);
                assert!(
                    d >= VILLAGE_LIGHT_DEDUP_DIST - 1e-3,
                    "village lights {i} and {j} stacked closer than 25 cells: {d}"
                );
            }
        }
        // Nearest 8 spaced windows (x = 0, 30, 60, ..., 210) selected deterministically.
        assert!((dusk_rows[0].6.x - 0.0).abs() < 1e-3);
        assert!((dusk_rows[7].6.x - 210.0).abs() < 1e-3);

        // 2. Non-Dusk moods (Golden, Overcast, Legacy) -> strictly intensity 0.0, zero pool churn!
        for inactive_mood in [
            render::world_light::Mood::Golden,
            render::world_light::Mood::Overcast,
            render::world_light::Mood::Legacy,
        ] {
            *app.world_mut().resource_mut::<render::world_light::Mood>() = inactive_mood;
            app.update();
            let rows = snapshot_lights(&mut app);
            assert_eq!(rows.len(), MAX_VILLAGE_LIGHTS);
            assert_eq!(
                rows.iter().map(|r| r.0).collect::<Vec<_>>(),
                pool_ids,
                "zero-churn pool must reuse the exact same light entities"
            );
            assert!(
                rows.iter().all(|r| r.3 == 0.0 && !r.5),
                "{inactive_mood:?} must keep all village lights strictly at 0.0 intensity"
            );
        }

        // 3. Return to Dusk, then test F3 voxel mode & metric mode -> strictly 0.0 intensity!
        *app.world_mut().resource_mut::<render::world_light::Mood>() =
            render::world_light::Mood::Dusk;
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.0;
        app.update();
        assert!(
            snapshot_lights(&mut app).iter().all(|r| r.3 == 0.0),
            "F3 voxel mode must disable all village lights"
        );

        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 1.0;
        app.world_mut().resource_mut::<GasInput>().params.look.y = 2.0;
        app.update();
        assert!(
            snapshot_lights(&mut app).iter().all(|r| r.3 == 0.0),
            "metric overlay mode must disable all village lights"
        );
        assert_eq!(
            app.world().resource::<GasInput>().params.energy_count.x, 0.0,
            "metric overlay mode must clear terrain village lights from GasParams"
        );

        // 4. Restore Dusk normal mode and blast house 0 (despawn its window + close neighbors)
        //    -> slot reassigns cleanly to the next intact house (x = 240)!
        app.world_mut().resource_mut::<GasInput>().params.look.y = 0.0;
        app.update();
        assert_eq!(
            snapshot_lights(&mut app)
                .iter()
                .filter(|r| r.3 > 0.0)
                .count(),
            MAX_VILLAGE_LIGHTS
        );
        {
            let gas = app.world().resource::<GasInput>();
            assert_eq!(
                gas.params.energy_count.x as usize, MAX_VILLAGE_LIGHTS,
                "active Dusk village spill lights must publish to GasParams terrain lights"
            );
            for slot in 0..MAX_VILLAGE_LIGHTS {
                let src = gas.params.energy_sources[slot];
                assert_eq!(src.weapon.x, 5.0, "terrain-only village spill tag");
                assert!((36.0..=44.0).contains(&src.weapon.z));
                assert!(src.energy.w > 0.0);
                assert_eq!(src.control.w, 1.0);
            }
        }

        // Blast all 12 spaced windows and 2 close windows except 2 remaining intact houses.
        let all_wins: Vec<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<FacadeWindow>>()
            .iter(app.world())
            .collect();
        for e in all_wins {
            if e != window_entities[10].0 && e != window_entities[11].0 {
                app.world_mut().entity_mut(e).despawn();
            }
        }
        app.update();
        let after_blast = snapshot_lights(&mut app);
        assert_eq!(
            after_blast.iter().map(|r| r.0).collect::<Vec<_>>(),
            pool_ids
        );
        let active_after: Vec<_> = after_blast.iter().filter(|r| r.3 > 0.0).collect();
        assert_eq!(
            active_after.len(),
            2,
            "blasted houses must turn off/reassign so only 2 intact houses stay lit"
        );
        assert_eq!(
            app.world().resource::<GasInput>().params.energy_count.x as usize, 2,
            "blasted houses must also retire from GasParams terrain village lights"
        );
        assert!((active_after[0].6.x - 300.0).abs() < 1e-3);
        assert!((active_after[1].6.x - 330.0).abs() < 1e-3);

        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            gas.params.energy_count.x = 1.0;
            gas.params.energy_sources[0].weapon.x = 6.0;
        }
        for _ in 0..2 {
            app.update();
            let gas = app.world().resource::<GasInput>();
            assert_eq!(gas.params.energy_count.x, 3.0);
            assert_eq!(gas.params.energy_sources[0].weapon.x, 6.0);
            assert_eq!(gas.params.energy_sources[1].weapon.x, 5.0);
            assert_eq!(gas.params.energy_sources[2].weapon.x, 5.0);
        }
    }

    #[test]
    fn world_bindings_woodland_foliage_uses_deterministic_six_tone_shared_handles() {
        let layout = modding::range::RangeLayout::from_ron(
            r#"(
                size: (256, 128, 256),
                ground_level: 16,
                gun: (180, 16, 180),
                gun_point: true,
                target: (180, 16, 128),
                airburst_on_target: false,
                clear_min: (0, 0),
                clear_max: (256, 256),
                units: [],
                power_milli: [1000],
                unit_resistance: 100,
                procedural_relief: false,
                forest_regions: Some([]),
                blocks: [
                    (min: (24, 16, 40), max: (72, 46, 46), material: 2),
                ],
            )"#,
        )
        .unwrap();
        let kit = pack::Kit {
            schema: "world-kit/1".into(),
            ground: 16,
            blocks: vec![[24, 16, 40, 72, 46, 46, 2]],
            kinds: vec!["wall".into()],
        };
        let sim =
            BlastRange::with_layout(super::super::config(false, false), layout.clone()).unwrap();
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let win = TerrainWindow {
            origin: [0, 0, 0],
            dims: [128, 64, 128],
        };
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: vec![kit],
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.add_systems(Update, (publish, animate).chain());
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(0.0, 20.0, 1400.0),
            Projection::Perspective(PerspectiveProjection {
                fov: 75_f32.to_radians(),
                ..default()
            }),
        ));
        app.update();

        let lib = app.world().resource::<Batch>().library.clone();
        let pine_tones = lib["pine"]
            .foliage_tones
            .as_ref()
            .expect("pine must have 6 shared foliage tones");
        assert_eq!(pine_tones.len(), pack::FOLIAGE_TONE_COUNT);
        for k in ["pine_mid", "pine_far", "shrub"] {
            assert_eq!(
                lib[k].foliage_tones.as_ref(),
                Some(pine_tones),
                "{k} must share the exact same 6 FoliageCards material handles as pine"
            );
        }

        // Spawn 36 woodland foliage instances on a 6x6 world-cell grid across pine/pine_mid/pine_far/shrub
        // and verify deterministic hash assignment and total unique material handle count == 6.
        let mut instances = Vec::new();
        let kinds = ["pine", "pine_mid", "pine_far", "shrub"];
        for row in 0..6i32 {
            for col in 0..6i32 {
                let idx = (row * 6 + col) as usize;
                let x = 10 + col * 7;
                let z = 13 + row * 11;
                instances.push(Instance::simple(
                    kinds[idx % kinds.len()],
                    Transform::from_xyz(x as f32 + 0.5, 16.0, z as f32 + 0.5)
                        .with_scale(Vec3::new(12.0, 24.0, 12.0)),
                ));
            }
        }
        let mut spawned = Vec::new();
        {
            let mut commands = app.world_mut().commands();
            spawn_instances(&mut commands, &lib, instances, &mut spawned);
        }
        app.world_mut().flush();

        let mut unique_foliage_handles = BTreeSet::new();
        for &e in &spawned {
            let Some(plant) = app.world().get::<Plant>(e) else {
                continue;
            };
            if plant.trunk {
                continue;
            }
            let pos = app.world().get::<Transform>(e).unwrap().translation;
            let expected_idx = pack::foliage_tone_index(pos.x.floor() as i32, pos.z.floor() as i32);
            let mat_h = &app
                .world()
                .get::<MeshMaterial3d<StandardMaterial>>(e)
                .unwrap()
                .0;
            assert_eq!(
                *mat_h, pine_tones[expected_idx],
                "foliage entity at {pos:?} must deterministically use tone {expected_idx}"
            );
            unique_foliage_handles.insert(mat_h.id());
        }
        assert!(
            !unique_foliage_handles.is_empty()
                && unique_foliage_handles.len() <= pack::FOLIAGE_TONE_COUNT,
            "shared woodland foliage material handles must be <= {}, got {}",
            pack::FOLIAGE_TONE_COUNT,
            unique_foliage_handles.len()
        );
        assert_eq!(
            unique_foliage_handles.len(),
            pack::FOLIAGE_TONE_COUNT,
            "36 varied world cells should exercise all 6 woodland foliage tones"
        );

        // Run animate() with far camera -> pine switches to LOD 2 (`pine_far`) while
        // preserving its exact assigned foliage tone handle and boosting XZ canopy volume!
        app.update();
        for &e in &spawned {
            let Some(plant) = app.world().get::<Plant>(e) else {
                continue;
            };
            if !plant.pine {
                continue;
            }
            assert_eq!(plant.lod, 2, "far camera should switch pine to pine_far");
            let tr = app.world().get::<Transform>(e).unwrap();
            let pos = tr.translation;
            assert!((tr.scale.x - 12.0 * pine_lod_xz_boost(2)).abs() < 1e-4);
            assert!((tr.scale.y - 24.0).abs() < 1e-4);
            let expected_idx = pack::foliage_tone_index(pos.x.floor() as i32, pos.z.floor() as i32);
            let mat_h = &app
                .world()
                .get::<MeshMaterial3d<StandardMaterial>>(e)
                .unwrap()
                .0;
            assert_eq!(
                *mat_h, pine_tones[expected_idx],
                "LOD transition must preserve pine's deterministic foliage tone"
            );
        }
    }

    #[test]
    fn world_bindings_default_range_without_layout_spawns_3d_pines_and_keeps_firing_lane_clear() {
        let sim = BlastRange::new(super::super::config(false, false));
        assert!(sim.layout.is_none());
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let win = TerrainWindow::around(sim.size(), [200, sim.ground_level(), 336], [256, 128, 256], 8);
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: Vec::new(),
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.add_systems(Update, publish);
        app.update();

        let pine_count = app
            .world_mut()
            .query_filtered::<&Plant, With<WorldProp>>()
            .iter(app.world())
            .filter(|p| p.pine)
            .count();
        assert!(
            pine_count > 0,
            "default BlastRange::new (layout == None) must spawn 3D WKM3 pines"
        );
        assert!(
            !app.world().resource::<GasInput>().prop_mask.is_empty(),
            "default BlastRange::new pines must populate prop_mask"
        );
        // Verify no decorative ground prop intrudes on the default firing lane (z 318..=355, x < 268).
        for slot in &app.world().resource::<Batch>().slots {
            if let SlotSpec::GroundProp { anchor, .. } = slot.spec {
                assert!(
                    !(anchor[0] < 268 && (318..=355).contains(&anchor[2])),
                    "ground prop intruded on firing lane at {anchor:?}"
                );
            }
        }
    }

    #[test]
    fn world_bindings_incremental_window_shift_retains_surviving_entities() {
        let sim = BlastRange::new(super::super::config(false, false));
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let win0 = TerrainWindow {
            origin: [64, 0, 64],
            dims: [256, 128, 256],
        };
        gas.terrain_words = Arc::new(vec![0u32; win0.words()]);
        gas.terrain_column_top = vec![0; (win0.dims[0] * win0.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win0, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: Vec::new(),
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.add_systems(Update, publish);
        app.update();

        let before: BTreeSet<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<WorldProp>>()
            .iter(app.world())
            .collect();
        assert!(before.len() >= 10, "expected initial props, got {}", before.len());

        // Shift window horizontally by +32 voxels (3.2 m scroll).
        let win1 = TerrainWindow {
            origin: [96, 0, 64],
            dims: [256, 128, 256],
        };
        {
            let sim_ref = app.world().resource::<Scene>();
            let sim_clone_ref = &sim_ref.sim;
            let mut tmp_gas = app.world().resource::<GasInput>().clone();
            super::super::write_window(sim_clone_ref, &mut tmp_gas, win1, Some(win0));
            *app.world_mut().resource_mut::<GasInput>() = tmp_gas;
        }
        app.update();

        let after: BTreeSet<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<WorldProp>>()
            .iter(app.world())
            .collect();
        let retained = before.intersection(&after).count();
        let batch = app.world().resource::<Batch>();
        let mut ground_cells = BTreeSet::new();
        for slot in &batch.slots {
            if let SlotSpec::GroundProp { cell, .. } = &slot.spec {
                assert!(ground_cells.insert(*cell), "duplicate ground prop after pan");
            }
        }
        assert!(!ground_cells.is_empty(), "pan must exercise ground dressing");
        assert!(batch.slots.len() <= MAX_PROPS);
        assert!(
            retained * 2 >= before.len(),
            "incremental window shift must retain surviving entities instead of full teardown (retained={retained}, before={})",
            before.len()
        );
    }

    #[test]
    fn scattered_forest_crown_and_stump_follow_the_same_stem_in_the_window() {
        let mut map = super::super::range_woods::canopy_fixture();
        map.scattered_forest = true;
        map.forest_regions.as_mut().unwrap()[0].tree_height = Some([44,44]);
        // Same physical occupancy as the unpainted 100% stand.
        map.forest_regions.as_mut().unwrap()[0].habitat = "f".repeat(36);
        let sim = BlastRange::with_layout(super::super::config(false,false), map).unwrap();
        check_crushed_pine(sim, true);
    }

    #[test]
    fn world_bindings_crushed_pine_launches_falling_pine_and_spawns_stump_with_strict_mask() {
        let sim = BlastRange::new(super::super::config(false, false));
        check_crushed_pine(sim, false);
    }

    fn check_crushed_pine(sim: BlastRange, scattered: bool) {
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.y = 1.0;
        let win = TerrainWindow {
            origin: [64, 0, 64],
            dims: [192, 128, 192],
        };
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: Vec::new(),
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        if scattered {
            app.init_resource::<streaming::Streaming>()
                .init_resource::<Assets<Image>>()
                .init_resource::<Assets<grass::FoliageMaterial>>()
                .add_systems(Update, (publish, range_woods::publish, animate).chain());
        } else {
            app.add_systems(Update, (publish, animate).chain());
        }
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(160.0, 90.0, 260.0).looking_at(Vec3::new(160.0, 20.0, 160.0), Vec3::Y),
            Projection::default(),
        ));
        app.update();

        // Find one standing ForestCell slot.
        let (target_anchor, first_leaf_row) = {
            let batch = app.world().resource::<Batch>();
            let slot = batch
                .slots
                .iter()
                .find(|s| {
                    let SlotSpec::ForestCell { cx, cz, centre, stump: false, .. } = s.spec else {
                        return false;
                    };
                    if !scattered { return true; }
                    let map = app.world().resource::<Scene>().sim.layout.as_ref();
                    let site = modding::range::TreeSite::in_cell(map, cx as u32, cz as u32).unwrap();
                    assert_eq!(centre, [site.x as i32,site.z as i32]);
                    s.masked_rows.iter().any(|(p, end)| {
                        p[0]/28 != cx || (end-1)/28 != cx || p[2]/28 != cz
                    })
                })
                .expect("expected at least one standing ForestCell");
            let SlotSpec::ForestCell { anchor, .. } = slot.spec else {
                unreachable!();
            };
            if scattered {
                let SlotSpec::ForestCell { top_y, .. } = slot.spec else {
                    unreachable!();
                };
                let [x, y, z] = anchor;
                let grouped = grove_variation(x, z);
                let map = app.world().resource::<Scene>().sim.layout.as_ref().unwrap();
                let spread = range_fringes::crown::stand_spread(map, x, z);
                let scale = range_fringes::crown::stand_height(grouped.height_scale, spread);
                let height = (top_y - y) as f32 * scale;
                let crown = app.world().get::<Plant>(slot.entities[0]).unwrap();
                assert!((crown.base_scale.y - height).abs() < 0.0001);
                assert_eq!(slot.entities.len(), 2);
            }
            let leaf_row = slot
                .masked_rows
                .iter()
                .copied()
                .find(|(p, _)| p[1] > anchor[1] + 6)
                .expect("expected canopy row");
            (anchor, leaf_row)
        };

        if scattered {
            let cards = |app: &mut App| {
                let w = app.world_mut();
                let mut q = w.query_filtered::<&Mesh3d, With<MeshMaterial3d<grass::FoliageMaterial>>>();
                let meshes = w.resource::<Assets<Mesh>>();
                q.iter(w).map(|h| meshes.get(&h.0).unwrap().indices().unwrap().len()).sum::<usize>()
            };
            let baseline = cards(&mut app);
            let revision = app.world().resource::<GasInput>().prop_revision;
            let mut last = 0;
            for step in [0, 8, 16, 24, 32, 16, 0, 32] {
                app.world_mut().resource_mut::<streaming::Streaming>().canopy_steps = step;
                app.update();
                let w = app.world();
                let batch = w.resource::<Batch>();
                let mut hidden = 0;
                let mut total = 0;
                for (_, pair) in batch.tree_cells() {
                    let Some([a, b]) = pair else { continue };
                    let vis = w.get::<Visibility>(a).unwrap();
                    assert_eq!(vis, w.get::<Visibility>(b).unwrap(), "orphan trunk");
                    hidden += usize::from(*vis == Visibility::Hidden);
                    total += 1;
                }
                assert!(total > 0);
                assert_eq!(w.resource::<GasInput>().prop_revision, revision);
                if step == 0 { assert_eq!(hidden, 0); }
                if step == 32 { assert!(hidden > 0); }
                if step == 16 {
                    if last > 0 { assert_eq!(hidden, last); }
                    last = hidden;
                }
                assert_eq!(cards(&mut app), baseline + hidden * 30);
            }
        }

        // 1. Grazing 1 canopy voxel must keep the tree standing (0 FallingPine).
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(first_leaf_row.0).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            g.publish_terrain(std::iter::once(idx / 8..idx / 8 + 1));
            g.prop_dirty = true;
        }
        app.update();
        let falling_after_graze = app
            .world_mut()
            .query::<&FallingPine>()
            .iter(app.world())
            .count();
        assert_eq!(falling_after_graze, 0, "grazing 1 leaf voxel must not topple tree");

        // 2. Severing the trunk at root+3 launches FallingPine + spawns stump, clearing air mask.
        let cut = [target_anchor[0], target_anchor[1] + 3, target_anchor[2]];
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(cut).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            g.publish_terrain(std::iter::once(idx / 8..idx / 8 + 1));
            g.prop_dirty = true;
        }
        app.update();

        let falling_now: Vec<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<FallingPine>>()
            .iter(app.world())
            .collect();
        assert!(!falling_now.is_empty(), "crushed pine must launch FallingPine animation");
        for &entity in &falling_now {
            assert_eq!(app.world().get::<Visibility>(entity), Some(&Visibility::Inherited));
        }

        // Verify strict mask invariant: severed air voxel at `cut` must NOT be masked!
        {
            let g = app.world().resource::<GasInput>();
            if !g.prop_mask.is_empty() {
                let [nx, ny, nz] = g.window.dims;
                let (u, v, w) = (
                    cut[0] as u32 % nx,
                    cut[1] as u32 % ny,
                    cut[2] as u32 % nz,
                );
                let brick = ((u >> 3) + (nx >> 3) * ((v >> 3) + (ny >> 3) * (w >> 3))) as usize;
                let addr = g.prop_mask[brick] as usize;
                if addr != 0 {
                    let bit = (u & 7) + 8 * ((v & 7) + 8 * (w & 7));
                    assert_eq!(
                        g.prop_mask[addr + (bit / 32) as usize] & (1u32 << (bit & 31)),
                        0,
                        "severed trunk air cell must not remain masked"
                    );
                }
            }
        }

        // Verify the slot transitioned to `stump = true` with a stump entity at the root.
        let has_stump = app.world().resource::<Batch>().slots.iter().any(|s| {
            matches!(s.spec, SlotSpec::ForestCell { anchor, stump: true, .. } if anchor == target_anchor)
                && !s.entities.is_empty()
        });
        assert!(has_stump, "crushed pine must leave a root stump entity");

        // 3. Paused frame keeps FallingPine frozen; advancing sim_t tips and despawns cleanly.
        let rot_paused = app.world().get::<Transform>(falling_now[0]).unwrap().rotation;
        app.update();
        assert_eq!(
            app.world().get::<Transform>(falling_now[0]).unwrap().rotation,
            rot_paused,
            "FallingPine must freeze while paused"
        );
        for step in 1..=20 {
            app.world_mut().resource_mut::<GasInput>().params.world_quality.y =
                1.0 + step as f32 * 0.10;
            app.update();
        }
        assert_eq!(
            app.world_mut().query::<&FallingPine>().iter(app.world()).count(),
            0,
            "FallingPine must despawn cleanly after settling"
        );
    }

    #[test]
    fn world_bindings_pitched_roof_incremental_pan_no_duplicates_or_mask_overlap() {
        // Reproduces audit Finding #1 for BOTH a 3-tier inset roof stack (0..3 -> retained
        // partial PitchedRoof(1..3)) and a 2-tier inset roof stack (3..5 -> retained ArchBay(4))
        // when Frame N clips each lower eave (`lo.x = 40 < origin.x = 48`) and Frame N+1 pans left
        // so both full roof stacks enter the window via `incremental_shift = true`.
        let layout = modding::range::RangeLayout::from_ron(
            r#"(
                size: (512, 128, 256),
                ground_level: 16,
                gun: (380, 16, 128),
                gun_point: true,
                target: (320, 16, 128),
                airburst_on_target: false,
                clear_min: (0, 0),
                clear_max: (512, 256),
                units: [],
                power_milli: [1000],
                unit_resistance: 100,
                procedural_relief: false,
                forest_regions: Some([]),
                blocks: [
                    (min: (40, 24, 40), max: (184, 30, 120), material: 8),
                    (min: (58, 30, 50), max: (166, 36, 110), material: 8),
                    (min: (76, 36, 60), max: (148, 42, 100), material: 8),
                    (min: (40, 24, 140), max: (160, 30, 200), material: 8),
                    (min: (58, 30, 140), max: (142, 36, 200), material: 8),
                ],
            )"#,
        )
        .unwrap();
        let kit = pack::Kit {
            schema: "world-kit/1".into(),
            ground: 16,
            blocks: vec![
                [40, 24, 40, 184, 30, 120, 8],
                [58, 30, 50, 166, 36, 110, 8],
                [76, 36, 60, 148, 42, 100, 8],
                [40, 24, 140, 160, 30, 200, 8],
                [58, 30, 140, 142, 36, 200, 8],
            ],
            kinds: vec![
                "roof".into(),
                "roof".into(),
                "roof".into(),
                "zinc".into(),
                "zinc".into(),
            ],
        };
        let sim =
            BlastRange::with_layout(super::super::config(false, false), layout.clone()).unwrap();
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let win0 = TerrainWindow {
            origin: [48, 0, 0],
            dims: [256, 128, 256],
        };
        gas.terrain_words = Arc::new(vec![0u32; win0.words()]);
        gas.terrain_column_top = vec![0; (win0.dims[0] * win0.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win0, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: vec![kit],
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.add_systems(Update, publish);

        let assert_no_mask_overlap_and_exact_entities = |app: &mut App, stage: &str| {
            let live_props: BTreeSet<Entity> = app
                .world_mut()
                .query_filtered::<Entity, With<WorldProp>>()
                .iter(app.world())
                .collect();
            let batch = app.world().resource::<Batch>();
            let mut slot_entities: BTreeSet<Entity> = BTreeSet::new();
            let mut seen_cells: BTreeSet<[i32; 3]> = BTreeSet::new();
            for (sid, slot) in batch.slots.iter().enumerate() {
                for &e in &slot.entities {
                    assert!(
                        slot_entities.insert(e),
                        "{stage}: duplicate entity {e:?} referenced by multiple slots"
                    );
                }
                for &([x0, y, z], x1) in &slot.masked_rows {
                    for x in x0..x1 {
                        assert!(
                            seen_cells.insert([x, y, z]),
                            "{stage}: overlapping masked_rows cell [{x}, {y}, {z}] in slot {sid}"
                        );
                    }
                }
            }
            assert_eq!(
                live_props, slot_entities,
                "{stage}: live WorldProp entities must match Batch::slots with zero leaks"
            );
        };

        // Frame N: origin.x = 48 clips lower eaves 0 and 3, while upper tiers (1..3 as PitchedRoof,
        // 4 as ArchBay) sit completely inside the window.
        app.update();
        assert_no_mask_overlap_and_exact_entities(&mut app, "frame N (clipped eave)");
        {
            let batch = app.world().resource::<Batch>();
            assert!(
                batch.slots.iter().any(|s| matches!(
                    s.spec,
                    SlotSpec::PitchedRoof {
                        block_idx: 1,
                        end_idx: 3,
                        ..
                    }
                )),
                "frame N should spawn partial upper PitchedRoof(1..3)"
            );
            assert!(
                batch
                    .slots
                    .iter()
                    .any(|s| matches!(s.spec, SlotSpec::ArchBay { block_idx: 4, .. })),
                "frame N should spawn upper ArchBay(4) for clipped 2-tier stack"
            );
        }

        // Frame N+1: pan left to origin.x = 16 -> both 0..3 and 3..5 now fit fully inside `win1`.
        // Partial upper slots MUST be evicted (despawned + mask cleared) before spawning the
        // merged full PitchedRoof(0..3) and PitchedRoof(3..5)!
        let win1 = TerrainWindow {
            origin: [16, 0, 0],
            dims: [256, 128, 256],
        };
        {
            let sim_ref = app.world().resource::<Scene>();
            let mut tmp_gas = app.world().resource::<GasInput>().clone();
            super::super::write_window(&sim_ref.sim, &mut tmp_gas, win1, Some(win0));
            *app.world_mut().resource_mut::<GasInput>() = tmp_gas;
        }
        app.update();
        assert_no_mask_overlap_and_exact_entities(&mut app, "frame N+1 (full stack pan)");
        let (roof0_entities, roof3_entities) = {
            let batch = app.world().resource::<Batch>();
            let pitched: Vec<(usize, usize, Vec<Entity>)> = batch
                .slots
                .iter()
                .filter_map(|s| match &s.spec {
                    SlotSpec::PitchedRoof {
                        block_idx, end_idx, ..
                    } => Some((*block_idx, *end_idx, s.entities.clone())),
                    _ => None,
                })
                .collect();
            assert_eq!(
                pitched.len(),
                2,
                "frame N+1 must have exactly 2 full PitchedRoof slots (0..3 and 3..5), got {pitched:?}"
            );
            assert_eq!((pitched[0].0, pitched[0].1), (0, 3));
            assert_eq!((pitched[1].0, pitched[1].1), (3, 5));
            let leftover_arch = batch
                .slots
                .iter()
                .filter(|s| matches!(s.spec, SlotSpec::ArchBay { .. }))
                .count();
            assert_eq!(
                leftover_arch, 0,
                "frame N+1 must evict all partial ArchBay roof slots"
            );
            (pitched[0].2.clone(), pitched[1].2.clone())
        };

        // Frame N+2: pan slightly right to origin.x = 24 (both full stacks still inside) ->
        // both full PitchedRoof slots survive untouched with identical Entity IDs and zero overlap.
        let win2 = TerrainWindow {
            origin: [24, 0, 0],
            dims: [256, 128, 256],
        };
        {
            let sim_ref = app.world().resource::<Scene>();
            let mut tmp_gas = app.world().resource::<GasInput>().clone();
            super::super::write_window(&sim_ref.sim, &mut tmp_gas, win2, Some(win1));
            *app.world_mut().resource_mut::<GasInput>() = tmp_gas;
        }
        app.update();
        assert_no_mask_overlap_and_exact_entities(&mut app, "frame N+2 (retained full stack)");
        {
            let batch = app.world().resource::<Batch>();
            assert_eq!(batch.slots.len(), 2);
            assert_eq!(batch.slots[0].entities, roof0_entities);
            assert_eq!(batch.slots[1].entities, roof3_entities);
        }

        // Verify prop_mask is still set on a middle-tier roof voxel and clears cleanly on damage.
        let hit_cell = [100, 32, 80];
        {
            let g = app.world().resource::<GasInput>();
            let [nx, ny, nz] = g.window.dims;
            let (u, v, q) = (
                hit_cell[0] as u32 % nx,
                hit_cell[1] as u32 % ny,
                hit_cell[2] as u32 % nz,
            );
            let brick = ((u >> 3) + (nx >> 3) * ((v >> 3) + (ny >> 3) * (q >> 3))) as usize;
            let addr = g.prop_mask[brick] as usize;
            assert_ne!(addr, 0, "intact merged roof voxel must be masked in prop_mask");
            let bit = (u & 7) + 8 * ((v & 7) + 8 * (q & 7));
            assert_ne!(
                g.prop_mask[addr + (bit / 32) as usize] & (1u32 << (bit & 31)),
                0,
                "intact merged roof voxel bit must be set"
            );
        }
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(
                hit_cell[0] as u32,
                hit_cell[1] as u32,
                hit_cell[2] as u32,
            ));
            scene.sim.world.flush();
        }
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(hit_cell).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            g.publish_terrain(std::iter::once(idx / 8..idx / 8 + 1));
            g.prop_dirty = true;
        }
        app.update();
        assert_no_mask_overlap_and_exact_entities(&mut app, "post-damage rebuild");
        // Second roof stack (3..5) must be completely unaffected by damage to stack 0..3.
        assert_eq!(
            app.world().resource::<Batch>().slots[1].entities,
            roof3_entities
        );
    }

    #[test]
    fn world_bindings_f3_unit_toggle_preserves_world_quality_and_props() {
        let sim = BlastRange::new(super::super::config(false, false));
        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(PolygonModels(false));
        app.insert_resource(render::world_light::Mood::Golden);
        app.insert_resource(GasInput::default());
        app.add_systems(Update, world_quality::publish);
        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().params.world_quality.x,
            1.0,
            "F3 PolygonModels(false) must keep world_quality.x == 1.0 in modern moods"
        );
    }

    #[test]
    fn world_bindings_living_forest_variation_grounded_and_falling_pine_matches_pose() {
        let sim = BlastRange::new(super::super::config(false, false));
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.y = 1.0;
        let win = TerrainWindow {
            origin: [64, 0, 64],
            dims: [256, 128, 256],
        };
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: Vec::new(),
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.add_systems(Update, (publish, animate).chain());
        // Distant camera so forest pines enter `pine_far` (LOD 2) with lateral canopy boost.
        app.world_mut().spawn((
            GasCamera,
            Transform::from_xyz(192.0, 120.0, 1450.0)
                .looking_at(Vec3::new(192.0, 20.0, 192.0), Vec3::Y),
            Projection::Perspective(PerspectiveProjection {
                fov: 75_f32.to_radians(),
                ..default()
            }),
        ));
        app.update();

        let live_total = app
            .world_mut()
            .query_filtered::<Entity, With<WorldProp>>()
            .iter(app.world())
            .count();
        assert!(live_total <= MAX_PROPS, "entity count must stay <= MAX_PROPS");

        // Inspect standing ForestCell slots: every pine must have grounded base sink,
        // bounded organic lean <= 3.8 deg, horizontal jitter <= +-0.35 staying inside its anchor cell,
        // and crown + trunk sharing exact translation & rotation!
        let mut target_slot: Option<([i32; 3], Vec<(Entity, Transform)>)> = None;
        let mut heights = Vec::new();
        {
            let batch = app.world().resource::<Batch>();
            for slot in &batch.slots {
                let SlotSpec::ForestCell {
                    anchor,
                    stump: false,
                    ..
                } = slot.spec
                else {
                    continue;
                };
                assert_eq!(slot.entities.len(), 2, "standing pine must pair crown + trunk");
                let crown = slot.entities[0];
                let trunk = slot.entities[1];
                let c_tr = *app.world().get::<Transform>(crown).unwrap();
                let t_tr = *app.world().get::<Transform>(trunk).unwrap();
                let c_plant = app.world().get::<Plant>(crown).unwrap();
                let var = pine_variation(anchor[0], anchor[2]);

                assert_eq!(c_tr.translation, t_tr.translation);
                assert_eq!(c_tr.rotation, t_tr.rotation);
                assert_eq!(c_tr.translation.x.floor() as i32, anchor[0]);
                assert_eq!(c_tr.translation.z.floor() as i32, anchor[2]);
                let dy = c_tr.translation.y - anchor[1] as f32;
                assert!(
                    (render::world_props::instances::PINE_BASE_SINK_MIN - 1e-5
                        ..=render::world_props::instances::PINE_BASE_SINK_MAX + 1e-5)
                        .contains(&dy),
                    "pine base sink {dy} out of grounded range"
                );
                assert!((c_tr.translation.x - (anchor[0] as f32 + 0.5)).abs() <= 0.351);
                assert!((c_tr.translation.z - (anchor[2] as f32 + 0.5)).abs() <= 0.351);
                let up = c_tr.rotation * Vec3::Y;
                let lean = up.y.clamp(-1.0, 1.0).acos();
                assert!(
                    lean <= render::world_props::instances::PINE_MAX_LEAN_RAD + 1e-3,
                    "pine lean {lean} exceeded 3.8 deg"
                );
                assert_eq!(c_plant.lod, 2, "far camera should switch forest pine to pine_far");
                assert!(
                    (c_tr.scale.x - c_plant.base_scale.x * pine_lod_xz_boost(2)).abs() < 1e-4,
                    "pine_far crown must apply lateral XZ boost"
                );
                assert_eq!(
                    t_tr.scale, c_plant.base_scale,
                    "paired pine_trunk must keep unboosted base_scale"
                );
                assert!((c_tr.scale.y - t_tr.scale.y).abs() < 1e-4);
                let _ = var;
                heights.push(c_tr.scale.y);
                if target_slot.is_none() {
                    target_slot = Some((anchor, vec![(crown, c_tr), (trunk, t_tr)]));
                }
            }
        }
        assert!(heights.len() >= 4, "expected multiple forest pines, got {}", heights.len());
        let min_h = heights.iter().copied().fold(f32::INFINITY, f32::min);
        let max_h = heights.iter().copied().fold(0.0_f32, f32::max);
        assert!(
            max_h > min_h * 1.15,
            "living forest pines should show clear height diversity (min={min_h}, max={max_h})"
        );

        // Sever trunk of target pine while in LOD 2 -> FallingPine must inherit EXACT live pose!
        let (target_anchor, before_poses) = target_slot.unwrap();
        let cut = [target_anchor[0], target_anchor[1] + 2, target_anchor[2]];
        {
            let mut g = app.world_mut().resource_mut::<GasInput>();
            let idx = g.window.index(cut).unwrap();
            let words = Arc::make_mut(&mut g.terrain_words);
            words[idx / 8] &= !(15 << ((idx % 8) * 4));
            g.publish_terrain(std::iter::once(idx / 8..idx / 8 + 1));
            g.prop_dirty = true;
        }
        app.update();
        for (entity, expected_tr) in before_poses {
            let fp = app
                .world()
                .get::<FallingPine>(entity)
                .expect("felled pine entity must become FallingPine");
            assert_eq!(fp.pivot, expected_tr.translation);
            assert_eq!(fp.rest, expected_tr.rotation);
            assert_eq!(fp.base_scale, expected_tr.scale);
        }

        // Teardown via F3 -> zero leaked WorldProp or FallingPine entities!
        app.world_mut()
            .resource_mut::<GasInput>()
            .params
            .world_quality
            .x = 0.0;
        app.update();
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<WorldProp>>()
                .iter(app.world())
                .count(),
            0
        );
        assert_eq!(
            app.world_mut()
                .query::<&FallingPine>()
                .iter(app.world())
                .count(),
            0
        );
    }

    #[test]
    fn world_bindings_arch_four_variant_weathering_and_watchtower_window_diversity() {
        let sim = BlastRange::new(super::super::config(false, false));
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        let win = TerrainWindow {
            origin: [0, 0, 0],
            dims: [64, 64, 64],
        };
        gas.terrain_words = Arc::new(vec![0u32; win.words()]);
        gas.terrain_column_top = vec![0; (win.dims[0] * win.dims[2]) as usize];
        super::super::write_window(&sim, &mut gas, win, None);

        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.insert_resource(test_scene(sim));
        app.insert_resource(Recipes {
            maps: Vec::new(),
            shapes: pack::SHAPES.to_vec(),
        });
        app.insert_resource(gas);
        app.init_resource::<Batch>();
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.init_resource::<Assets<Image>>();
        app.insert_resource(render::world_light::Mood::Dusk);
        app.add_systems(Update, publish);
        app.update();

        let lib = app.world().resource::<Batch>().library.clone();
        // 1. All 5 architectural families carry 4 deterministic shared weathering variants,
        //    and siblings (`wall`/`wall_plain`, `roof`/`gable_roof`/`hip_roof`) share the exact handles.
        for k in ["roof", "gable_roof", "hip_roof", "zinc", "hangar", "wall", "wall_plain", "masonry"] {
            let variants = lib[k]
                .arch_variants
                .as_ref()
                .unwrap_or_else(|| panic!("{k} missing 4-variant architectural weathering"));
            assert_eq!(variants.len(), pack::ARCH_WEATHER_COUNT);
        }
        assert_eq!(
            lib["wall"].arch_variants.as_ref(),
            lib["wall_plain"].arch_variants.as_ref()
        );
        assert_eq!(
            lib["roof"].arch_variants.as_ref(),
            lib["gable_roof"].arch_variants.as_ref()
        );
        assert!(lib["window"].arch_variants.is_none());

        // 2. Spawn 16 buildings across distinct (x, z) origins + 2 bays of the same building:
        //    same building bays share 1 exact material handle, across buildings all 4 variants appear.
        let mut arch_instances = Vec::new();
        for gz in 0..4i32 {
            for gx in 0..4i32 {
                let anchor = [4000 + gx * 120, 2600 + gz * 120];
                for bay in 0..2u32 {
                    arch_instances.push(Instance {
                        kind: "wall".into(),
                        crown_gain: 1.,
                        pose: Transform::from_xyz(
                            (anchor[0] + (bay as i32) * 72) as f32,
                            272.0,
                            anchor[1] as f32,
                        )
                        .with_scale(Vec3::new(72.0, 54.0, 8.0)),
                        weather_anchor: anchor,
                        bay_index: bay,
                        carved: None,
                        segment: None,
                    });
                }
            }
        }
        let mut spawned_arch = Vec::new();
        {
            let mut commands = app.world_mut().commands();
            spawn_instances(&mut commands, &lib, arch_instances, &mut spawned_arch);
        }
        app.world_mut().flush();

        let mut unique_wall_mats = BTreeSet::new();
        for pair in spawned_arch.chunks_exact(2) {
            let m0 = app
                .world()
                .get::<MeshMaterial3d<StandardMaterial>>(pair[0])
                .unwrap()
                .0
                .id();
            let m1 = app
                .world()
                .get::<MeshMaterial3d<StandardMaterial>>(pair[1])
                .unwrap()
                .0
                .id();
            assert_eq!(m0, m1, "two bays of the same building must share one weathering variant");
            unique_wall_mats.insert(m0);

            // Adjacent bays of the same facade must pick DIFFERENT synthesized wall_windows meshes!
            let c0 = app.world().get::<Children>(pair[0]).unwrap()[0];
            let c1 = app.world().get::<Children>(pair[1]).unwrap()[0];
            let wmesh0 = app.world().get::<Mesh3d>(c0).unwrap().0.id();
            let wmesh1 = app.world().get::<Mesh3d>(c1).unwrap().0.id();
            assert_ne!(
                wmesh0, wmesh1,
                "adjacent facade bays on the same house must not clone identical window interiors"
            );
            // Yet both share the single Dusk-glowing WindowInterior material!
            let wmat0 = app
                .world()
                .get::<MeshMaterial3d<StandardMaterial>>(c0)
                .unwrap()
                .0
                .id();
            let wmat1 = app
                .world()
                .get::<MeshMaterial3d<StandardMaterial>>(c1)
                .unwrap()
                .0
                .id();
            assert_eq!(wmat0, wmat1);
        }
        assert_eq!(
            unique_wall_mats.len(),
            pack::ARCH_WEATHER_COUNT,
            "16 buildings must span all 4 architectural weathering variants"
        );

        // 3. Replicate the Proving Ground watchtower 2x1x2 `"window"` grid (4 adjacent windows):
        //    all 4 must spawn 4 DISTINCT window mesh handles while sharing 1 WindowInterior material!
        let watchtower_anchor = [5160, 3734];
        let mut wt_instances = Vec::new();
        for bz in 0..2u32 {
            for bx in 0..2u32 {
                wt_instances.push(Instance {
                    kind: "window".into(),
                    crown_gain: 1.,
                    pose: Transform::from_xyz(
                        (5160 + bx * 40) as f32,
                        383.0,
                        (3734 + bz * 40) as f32,
                    )
                    .with_scale(Vec3::new(40.0, 24.0, 40.0)),
                    weather_anchor: watchtower_anchor,
                    bay_index: bx + bz * 2,
                    carved: None,
                    segment: None,
                });
            }
        }
        let mut spawned_wt = Vec::new();
        {
            let mut commands = app.world_mut().commands();
            spawn_instances(&mut commands, &lib, wt_instances, &mut spawned_wt);
        }
        app.world_mut().flush();
        assert_eq!(spawned_wt.len(), 4);
        let wt_meshes: BTreeSet<_> = spawned_wt
            .iter()
            .map(|&e| app.world().get::<Mesh3d>(e).unwrap().0.id())
            .collect();
        assert_eq!(
            wt_meshes.len(),
            4,
            "all 4 Proving Ground watchtower windows must use distinct interior mesh variants"
        );
        let wt_mats: BTreeSet<_> = spawned_wt
            .iter()
            .map(|&e| {
                app.world()
                    .get::<MeshMaterial3d<StandardMaterial>>(e)
                    .unwrap()
                    .0
                    .id()
            })
            .collect();
        assert_eq!(
            wt_mats.len(),
            1,
            "all watchtower window variants must share 1 WindowInterior material (0 extra VRAM)"
        );
    }
}
