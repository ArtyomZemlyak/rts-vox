//! A single PBR atlas for all finishes of a moving imported surface.
//! Reuse the game's actual texture mips, without extra work in ordinary maps.
use super::*;

#[path = "model_atlas/seizure.rs"]
mod seizure;

pub const CHANNEL: usize = look::FINISHES;
use render::model::pbr_cut::Surface;
use render::model::vpak::{self, HeroFxSet};
const SIDE: usize = 4;
const WIDTH: usize = 256;
const COLUMNS: usize = SIDE + 3;
const PIXELS: usize = (4 * WIDTH * WIDTH - 1) / 3;
const LIVERY: &[u8; PIXELS * 5 * 10] =
    include_bytes!("../../../../../data/asset-studio/foundry/livery.tile");

// The last three columns hold ten painted panels, including the two
// rear plates, without another material or draw.
fn atlas_image(tile: look::Tile, srgb: bool) -> Image {
    let width = tile.size * COLUMNS as u32 / SIDE as u32;
    let mut image = render::tex::tile_image(tile, srgb);
    image.texture_descriptor.size.width = width;
    image
}

#[derive(Resource)]
pub struct Atlas {
    pub clean: Handle<StandardMaterial>,
    pub burned: Handle<StandardMaterial>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PbrState {
    Powered,
    Unpowered,
    Burned,
}

impl PbrState {
    pub fn attached(dead: bool) -> Self {
        if dead { Self::Burned } else { Self::Powered }
    }

    pub fn detached(dead: bool) -> Self {
        if dead { Self::Burned } else { Self::Unpowered }
    }
}

#[derive(Clone)]
struct Variants {
    clean: Handle<StandardMaterial>,
    unpowered: Handle<StandardMaterial>,
    burned: Handle<StandardMaterial>,
}

impl Variants {
    fn select(&self, state: PbrState) -> Handle<StandardMaterial> {
        match state {
            PbrState::Powered => &self.clean,
            PbrState::Unpowered => &self.unpowered,
            PbrState::Burned => &self.burned,
        }.clone()
    }
}

/// Shared GPU storage & shield material state owned inside `PbrMaterialBank` so `sync_armor`
/// (`Last`) and `sync_field_shield_domes` (`PostUpdate`) share ONE `Handle<Armor>` across all
/// shields (`FieldShieldDome` + `Surface::Energy`) and ONE `@binding(109)` `ShaderBuffer`.
#[derive(Default)]
struct ArmorShared {
    shells: std::collections::BTreeMap<AssetId<StandardMaterial>, Handle<Armor>>,
    last_weather: Option<Vec4>,
    grain: Option<Handle<Image>>,
    fallback_faction: Option<FactionPbrHandles>,
    kinematics: Option<Handle<bevy::render::storage::ShaderBuffer>>,
    kinematics_slots: Vec<Vec4>,
    dirty_slots: Vec<(usize, Vec4)>,
    shield_armor: Option<Handle<Armor>>,
    hits: ShieldHitHistory,
}

/// One decode per VXM2 pack. Live fragments share all pristine maps except emission.
#[derive(Resource, Default)]
pub struct PbrMaterialBank {
    pub hardware_bc: bool,
    cut: Option<CutMaterials>,
    energy: Option<Variants>,
    pending_shield: Option<(Image, Image)>,
    entries: std::collections::BTreeMap<u8, Option<Variants>>,
    shared: ArmorShared,
}

/// Shared 10-layer CC0 Faction PBR Array + 2D Grime handles loaded once at startup
/// from `assets/packs/faction_pbr.vpak` (`FPBR v1`), or a deterministic 16x16 fallback.
#[derive(Resource, Clone)]
pub struct FactionPbrHandles {
    pub albedo: Handle<Image>,
    pub normal: Handle<Image>,
    pub orm: Handle<Image>,
    pub grime: Handle<Image>,
}

impl FactionPbrHandles {
    pub fn load(images: &mut Assets<Image>, hardware_bc: bool) -> Self {
        Self::from_set(images, render::model::vpak::load_faction_pbr(hardware_bc))
    }

    pub fn fallback(images: &mut Assets<Image>) -> Self {
        Self::from_set(images, render::model::vpak::FactionPbrSet::fallback())
    }

    fn from_set(
        images: &mut Assets<Image>,
        set: render::model::vpak::FactionPbrSet,
    ) -> Self {
        Self {
            albedo: images.add(set.albedo),
            normal: images.add(set.normal),
            orm: images.add(set.orm),
            grime: images.add(set.grime),
        }
    }
}

/// Keep the state machine's original handle while the renderer owns exactly
/// one material component. Diagnostics and molten cuts stay on StandardMaterial.
#[derive(Component)]
pub(super) struct ShellBase(pub MeshMaterial3d<StandardMaterial>);

/// Pooled 3D translucent holographic Fresnel dome entity synced 1:1 with `sim.shields[slot]`.
#[derive(Component)]
pub(super) struct FieldShieldDome(pub usize);

type Armor = render::model::armor_ext::ArmorMaterial;
type Standard = MeshMaterial3d<StandardMaterial>;

const SHIELD_IMPACT_WINDOW: f32 = 0.75;
const SHIELD_IMPACT_HISTORY_CAP: usize = 64;

#[derive(Clone, Copy, PartialEq)]
struct RecordedShieldHit {
    tick: u32,
    shield: usize,
    at: Vec3,
    born: f32,
}

#[derive(Default)]
struct ShieldHitHistory {
    shield_hits: Vec<RecordedShieldHit>,
    last_hit_generation: Option<u64>,
    last_hit_tick: Option<u32>,
}

#[derive(Default)]
pub(super) struct ArmorSyncLocals {
    vehicle_generation: Option<u64>,
    pending_generation_reset: bool,
    max_seen_unit_id: usize,
    shield_positions: Vec<Vec3>,
    unit_damage_revs: Vec<Option<(u64, bool)>>,
    unit_muzzles: Vec<Option<(RangeUnitKind, u64, [f32; 4])>>,
}

#[derive(Default)]
pub(super) struct FieldShieldDomeLocals {
    dome_mesh: Option<Handle<Mesh>>,
    dome_generation: Option<u64>,
    dome_entities: Vec<Entity>,
}

fn record_real_shield_hits(history: &mut ShieldHitHistory, scene: Option<&Scene>, sim_time: f32) {
    let Some(s) = scene else {
        history.shield_hits.clear();
        history.last_hit_generation = None;
        history.last_hit_tick = None;
        return;
    };
    if history.last_hit_generation != Some(s.generation)
        || history.last_hit_tick.is_some_and(|prev| s.sim.tick < prev)
    {
        history.shield_hits.clear();
    }
    history.last_hit_generation = Some(s.generation);
    history.last_hit_tick = Some(s.sim.tick);
    let hit_born = sim_time;
    for hit in &s.sim.shield_hits {
        let at = Vec3::from(hit.at.map(|v| v as f32));
        let already_recorded = history
            .shield_hits
            .iter()
            .any(|r| r.tick == s.sim.tick && r.shield == hit.shield && r.at == at);
        if !already_recorded {
            history.shield_hits.push(RecordedShieldHit {
                tick: s.sim.tick,
                shield: hit.shield,
                at,
                born: hit_born,
            });
        }
    }
    history.shield_hits.retain(|h| {
        let age = sim_time - h.born;
        (0.0..SHIELD_IMPACT_WINDOW).contains(&age)
    });
    if history.shield_hits.len() > SHIELD_IMPACT_HISTORY_CAP {
        let drop_n = history.shield_hits.len() - SHIELD_IMPACT_HISTORY_CAP;
        history.shield_hits.drain(..drop_n);
    }
}

/// Select up to 4 freshest active world-space hits for `Surface::Energy` unit shields (slot 0),
/// plus the single freshest fallback `Vec4` for `ArmorExt::impact`.
fn select_shield_hits_for_energy(
    sim_time: f32,
    hits: &[RecordedShieldHit],
    shield_positions: &[Vec3],
) -> ([Vec4; 4], Vec4) {
    use render::model::armor_ext::SHIELD_IMPACT_IDLE;
    let mut ranked: Vec<(f32, f32, Vec3)> = hits
        .iter()
        .filter_map(|h| {
            let age = sim_time - h.born;
            if !(0.0..SHIELD_IMPACT_WINDOW).contains(&age) {
                return None;
            }
            let dist_sq = if shield_positions.is_empty() {
                0.0
            } else {
                shield_positions
                    .iter()
                    .map(|p| p.distance_squared(h.at))
                    .fold(f32::INFINITY, f32::min)
            };
            Some((age, dist_sq, h.at))
        })
        .collect();
    ranked.sort_by(|a, b| {
        if (a.0 - b.0).abs() > 1e-4 {
            a.0.total_cmp(&b.0)
        } else {
            a.1.total_cmp(&b.1)
        }
    });
    let mut out = [SHIELD_IMPACT_IDLE; 4];
    for (dst, &(age, _, at)) in out.iter_mut().zip(ranked.iter().take(4)) {
        *dst = Vec4::new(at.x, at.y, at.z, age);
    }
    (out, out[0])
}

/// Select up to 4 freshest active hit shockwaves for `FieldShieldDome(shield_index)`,
/// packed in dome local unit direction `(local_dir.xyz, age)`.
fn select_shield_hits_for_dome(
    sim_time: f32,
    hits: &[RecordedShieldHit],
    shield_index: usize,
    dome_pos: Vec3,
) -> [Vec4; 4] {
    use render::model::armor_ext::{SHIELD_IMPACT_IDLE, shield_hit_shockwave};
    let mut ranked: Vec<(f32, Vec3)> = hits
        .iter()
        .filter_map(|h| {
            if h.shield != shield_index {
                return None;
            }
            let age = sim_time - h.born;
            (0.0..SHIELD_IMPACT_WINDOW)
                .contains(&age)
                .then_some((age, h.at))
        })
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = [SHIELD_IMPACT_IDLE; 4];
    for (dst, &(age, at)) in out.iter_mut().zip(ranked.iter().take(4)) {
        *dst = shield_hit_shockwave(at - dome_pos, age);
    }
    out
}

/// Derive biome/mood/moisture-matched lower-hull weathering tint `(dry_rgb, wetness)` for `ArmorExt::weather`.
fn biome_weather_for(
    layout: Option<&modding::range::RangeLayout>,
    mood: render::world_light::Mood,
    has_water: bool,
) -> Vec4 {
    use render::model::armor_ext::DEFAULT_WEATHER;
    use render::world_light::Mood;

    let overcast = mood == Mood::Overcast;
    let Some(map) = layout else {
        return if overcast {
            Vec4::new(0.17, 0.145, 0.11, 0.90)
        } else if has_water {
            Vec4::new(0.28, 0.24, 0.17, 0.50)
        } else {
            DEFAULT_WEATHER
        };
    };

    let zone_has = |needles: &[&str]| -> bool {
        map.zones.iter().any(|z| {
            let lower = z.name.to_lowercase();
            needles.iter().any(|n| lower.contains(n))
        })
    };

    // A low local height datum must not turn woodland mud into volcanic dust.
    let is_volcanic = zone_has(&["базальт", "кальдера", "солончак", "basalt", "caldera", "volcan"]);
    if is_volcanic {
        return if overcast {
            Vec4::new(0.08, 0.08, 0.09, 0.52)
        } else {
            Vec4::new(0.11, 0.105, 0.115, 0.12)
        };
    }

    // Alpine snow/frost maps: `range-alpine-pass.ron` ("Горный перевал", `size.y = 1280`,
    // `ground_level = 272`, `subsoil_material = 6`). Excludes temperate `range-km.ron`
    // ("Три вершины и перевал") and steppe `range-wind-ridge.ron` ("Ветреный хребет", `ground_level = 256`).
    let is_alpine = zone_has(&["горный перевал", "альп", "alpine", "snow"])
        || (!map.authored_surface
            && map.size[1] >= 1280
            && map.ground_level >= 272
            && map.subsoil_material == 6);
    if is_alpine {
        return if overcast {
            Vec4::new(0.62, 0.68, 0.76, 0.38)
        } else {
            Vec4::new(0.70, 0.76, 0.84, 0.14)
        };
    }

    // Arid canyon / quarry / steppe ochre maps: `range-quarries.ron`, `range-ore-junction.ron`,
    // and `range-wind-ridge.ron` (`!authored_surface`, elevated plateau `ground_level >= 240`
    // with carved `canyons`). Excludes temperate `range-km.ron` ("Карьер и земляные укрытия",
    // no canyons, `ground_level <= 80`) and authored temperate maps (`range-proving-ground-v2.ron`,
    // `range-kamenets-km.ron`).
    let is_steppe = !map.authored_surface
        && (zone_has(&[
            "каньонный",
            "рудничный",
            "ветреный хребет",
            "quarry",
            "canyon",
            "desert",
            "steppe",
            "ore",
        ]) || (!map.canyons.is_empty() && map.ground_level >= 240));
    if is_steppe {
        return if overcast {
            Vec4::new(0.34, 0.24, 0.14, 0.58)
        } else {
            Vec4::new(0.49, 0.36, 0.20, 0.08)
        };
    }

    if overcast {
        Vec4::new(0.17, 0.145, 0.11, 0.92)
    } else if has_water {
        Vec4::new(0.28, 0.24, 0.17, 0.52)
    } else {
        DEFAULT_WEATHER
    }
}

/// Extract local muzzle geometry `[muzzle_x, muzzle_y, z_abs, z_half]` from `axis == 0` weapon paths.
fn muzzle_from_paths(
    paths: &[voxel::unit::WeaponPath],
    origin: [f32; 3],
    scale: f32,
) -> Option<[f32; 4]> {
    let mut best_x = None::<f32>;
    let mut y_sum = 0.0f32;
    let mut y_cnt = 0u32;
    let mut abs_z_min = f32::INFINITY;
    let mut abs_z_max = 0.0f32;
    for path in paths {
        if path.axis == 0 && path.max[0] > path.min[0] {
            let x_tip = (f32::from(path.max[0]) - origin[0]) * scale;
            let y_mid =
                ((f32::from(path.min[1]) + f32::from(path.max[1])) * 0.5 - origin[1]) * scale;
            let z0 = (f32::from(path.min[2]) - origin[2]) * scale;
            let z1 = (f32::from(path.max[2]) - origin[2]) * scale;
            let p_abs_min = if z0 <= 0.0 && z1 >= 0.0 {
                0.0
            } else {
                z0.abs().min(z1.abs())
            };
            let p_abs_max = z0.abs().max(z1.abs());
            abs_z_min = abs_z_min.min(p_abs_min);
            abs_z_max = abs_z_max.max(p_abs_max);
            best_x = Some(best_x.map_or(x_tip, |prev| prev.max(x_tip)));
            y_sum += y_mid;
            y_cnt += 1;
        }
    }
    let mx = best_x?;
    let my = y_sum / (y_cnt.max(1) as f32);
    let (z_abs, z_half) = if abs_z_min <= 0.25 {
        (0.0, abs_z_max.max(1.5))
    } else {
        (
            (abs_z_min + abs_z_max) * 0.5,
            ((abs_z_max - abs_z_min) * 0.5).max(1.5),
        )
    };
    Some([mx, my, z_abs, z_half])
}

/// Compute local-space muzzle geometry `[muzzle_x, muzzle_y, z_abs, z_half]` in world decimetres
/// for barrel thermal effects (constrained vertically AND laterally around the barrel axis).
fn compute_unit_muzzle_local(unit: &sim_core::blast::RangeUnit) -> [f32; 4] {
    if unit.articulated_siege() {
        if let Some(seg0) = unit.body.segments.first() {
            let scale = seg0.body.mm as f32 / voxel::unit::WORLD_MM as f32;
            let piv = render::model::pivot_centre(&seg0.attach);
            if let Some(geom) = muzzle_from_paths(seg0.body.weapon_paths(), piv, scale) {
                return geom;
            }
            let mx = (f32::from(seg0.body.vol.nx) - piv[0]) * scale;
            let my = (f32::from(seg0.body.vol.ny) * 0.5 - piv[1]) * scale;
            let z_half = (f32::from(seg0.body.vol.nz) * 0.5 * scale).clamp(1.5, 10.0);
            return [mx, my, 0.0, z_half];
        }
    }
    let centre = render::model::root_centre(&unit.body);
    let scale = unit.body.mm as f32 / voxel::unit::WORLD_MM as f32;
    if let Some(geom) = muzzle_from_paths(unit.body.weapon_paths(), centre, scale) {
        return geom;
    }
    let mx = f32::from(unit.body.vol.nx) * 0.5 * scale;
    let my = ((f32::from(unit.body.turret_y) + f32::from(unit.body.vol.ny)) * 0.5 - centre[1]) * scale;
    [mx, my, 0.0, 3.0]
}

/// Extract up to 4 spatially distinct local-space impact decals from `unit.removed` (penetration
/// bores, `w > 0`) and `unit.dents` (glancing ricochet gouges, `w < 0`), strictly read-only.
/// Each decal is tagged with hull vs turret ownership (`cell[1] >= unit.body.turret_y`) so
/// hull-deck hits never ghost onto rotating turrets and turret hits never ghost onto hull decks,
/// and recoiling split Foundry cannon voxels are excluded from turret-mantlet decals.
fn extract_unit_impact_decals(unit: &sim_core::blast::RangeUnit) -> [Vec4; 4] {
    use render::model::armor_ext::{impact_decal_penetration_owned, impact_decal_ricochet_owned};

    let mut out = [Vec4::ZERO; 4];
    if unit.removed.is_empty() && unit.dents.is_empty() {
        return out;
    }
    let centre = render::model::root_centre(&unit.body);
    let scale = unit.body.mm as f32 / voxel::unit::WORLD_MM as f32;
    let turret_y = unit.body.turret_y;
    let foundry_cannons = unit
        .authored_template()
        .and_then(witness::foundry_cannons);
    let is_split_cannon_cell = |c: [u8; 3]| -> bool {
        turret_y > 0
            && c[1] >= turret_y
            && foundry_cannons
                .is_some_and(|fc| fc.classify(c) != witness::FoundryCannonPart::Turret)
    };
    let to_local = |c: [u8; 3]| -> Vec3 {
        Vec3::new(
            (f32::from(c[0]) + 0.5 - centre[0]) * scale,
            (f32::from(c[1]) + 0.5 - centre[1]) * scale,
            (f32::from(c[2]) + 0.5 - centre[2]) * scale,
        )
    };

    let mut placed = 0usize;
    let mut positions = [Vec3::ZERO; 4];
    let mut owners = [false; 4];
    let far_enough = |pos: Vec3,
                      turret: bool,
                      positions: &[Vec3; 4],
                      owners: &[bool; 4],
                      count: usize,
                      min_sep: f32|
     -> bool {
        let min_sq = min_sep * min_sep;
        (0..count).all(|k| owners[k] != turret || positions[k].distance_squared(pos) >= min_sq)
    };

    // 1. Penetration bores from `unit.removed` (newest-first). Reserve 1 slot if dents also exist.
    let pen_cap = if unit.dents.is_empty() { 4 } else { 3 };
    for &cell in unit.removed.iter().rev() {
        if placed >= pen_cap {
            break;
        }
        if is_split_cannon_cell(cell) {
            continue;
        }
        let is_turret = turret_y > 0 && cell[1] >= turret_y;
        let lp = to_local(cell);
        if !far_enough(lp, is_turret, &positions, &owners, placed, 3.8) {
            continue;
        }
        let cluster = unit
            .removed
            .iter()
            .rev()
            .take(64)
            .filter(|&&other| {
                let dx = i32::from(other[0]) - i32::from(cell[0]);
                let dy = i32::from(other[1]) - i32::from(cell[1]);
                let dz = i32::from(other[2]) - i32::from(cell[2]);
                dx * dx + dy * dy + dz * dz <= 9
            })
            .count();
        let rad = (2.5 + (cluster.min(12) as f32) * 0.18).clamp(2.5, 4.6);
        positions[placed] = lp;
        owners[placed] = is_turret;
        out[placed] = impact_decal_penetration_owned(lp, rad, is_turret);
        placed += 1;
    }

    // 2. Glancing ricochet gouges (and heavy near-penetration dents) from `unit.dents`.
    if placed < 4 && !unit.dents.is_empty() {
        let mut dents: Vec<([u8; 3], u32)> = unit.dents.iter().map(|(&c, &w)| (c, w)).collect();
        dents.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        for (cell, work) in dents {
            if placed >= 4 {
                break;
            }
            if is_split_cannon_cell(cell) {
                continue;
            }
            let is_turret = turret_y > 0 && cell[1] >= turret_y;
            let lp = to_local(cell);
            if !far_enough(lp, is_turret, &positions, &owners, placed, 3.4) {
                continue;
            }
            let work_k = ((work as f32) / 900.0).clamp(0.0, 1.0);
            let rad = 2.4 + work_k * 1.8;
            positions[placed] = lp;
            owners[placed] = is_turret;
            out[placed] = if work >= 1200 {
                impact_decal_penetration_owned(lp, rad * 0.85, is_turret)
            } else {
                impact_decal_ricochet_owned(lp, rad, is_turret)
            };
            placed += 1;
        }
    }

    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArmorBaseKind {
    EnergyPowered,
    Vxm1 { burned: bool },
    Vxm2 { burned: bool },
}

fn classify_base_material(
    handle: &Handle<StandardMaterial>,
    bank: &PbrMaterialBank,
    atlas: Option<&Atlas>,
) -> Option<ArmorBaseKind> {
    if bank.energy.as_ref().is_some_and(|v| v.clean == *handle) {
        return Some(ArmorBaseKind::EnergyPowered);
    }
    if let Some(a) = atlas {
        if *handle == a.clean {
            return Some(ArmorBaseKind::Vxm1 { burned: false });
        }
        if *handle == a.burned {
            return Some(ArmorBaseKind::Vxm1 { burned: true });
        }
    }
    for v in bank.entries.values().flatten() {
        if v.burned == *handle {
            return Some(ArmorBaseKind::Vxm2 { burned: true });
        }
        if v.clean == *handle || v.unpowered == *handle {
            return Some(ArmorBaseKind::Vxm2 { burned: false });
        }
    }
    None
}

fn armor_params_for(kind: ArmorBaseKind, sim_time: f32) -> Vec4 {
    use render::model::armor_ext::DEFAULT_DETAIL_SCALE;
    match kind {
        ArmorBaseKind::EnergyPowered => Vec4::new(0.0, 2.0, 0.0, sim_time),
        ArmorBaseKind::Vxm1 { burned } => Vec4::new(
            if burned { 0.0 } else { 1.0 },
            1.0,
            if burned { 1.0 } else { 0.0 },
            DEFAULT_DETAIL_SCALE,
        ),
        ArmorBaseKind::Vxm2 { burned } => Vec4::new(
            if burned { 0.0 } else { 1.0 },
            0.0,
            if burned { 1.0 } else { 0.0 },
            DEFAULT_DETAIL_SCALE,
        ),
    }
}

/// True for turrets, airborne `SkobaDrone` hulls, suspended legged-walker torsos/pelvises,
/// and elevated child `SegFrame` segments (all segments except ground-contact walker feet and
/// ground-level tread pods/bases), which receive `NO_GROUND_MUD_TAG` so upper turrets,
/// airborne/suspended hulls, and articulated barrels/limbs never get false lower-hull mud.
fn is_elevated_unit_part(
    unit: Option<&sim_core::blast::RangeUnit>,
    segment: Option<usize>,
    turret: bool,
) -> bool {
    if turret {
        return true;
    }
    let Some(seg) = segment else {
        return unit.is_some_and(|u| {
            u.kind == RangeUnitKind::SkobaDrone || !u.body.legs.is_empty()
        });
    };
    if matches!(
        seg,
        witness::FOUNDRY_CANNON_0_SEG..=witness::FOUNDRY_CANNON_1_SEG
            | witness::FOUNDRY_CRAWLER_BORE_SEG..=witness::FOUNDRY_CRAWLER_DRUM_SEG
    ) {
        return true;
    }
    let Some(unit) = unit else {
        return true;
    };
    if unit
        .body
        .legs
        .iter()
        .any(|leg| leg.foot.is_some_and(|f| usize::from(f) == seg))
    {
        return false;
    }
    if unit.body.legs.iter().any(|leg| {
        usize::from(leg.thigh) == seg
            || usize::from(leg.shin) == seg
            || leg.knee_ball.is_some_and(|k| usize::from(k) == seg)
            || leg.ankle_ball.is_some_and(|a| usize::from(a) == seg)
    }) {
        return true;
    }
    // Keep rotating wheels (`Meridian`, `wheel_radius > 0`) and any non-leg child segments on
    // suspension vehicles on `NO_GROUND_MUD_TAG` so spinning wheels never run linear track-scroll
    // or engine-vent warmth in their rotating local frame.
    if unit.body.wheel_radius > 0
        || moving::has_vehicle_suspension(unit.kind, !unit.body.legs.is_empty())
    {
        return true;
    }
    let Some(segment) = unit.body.segments.get(seg) else {
        return true;
    };
    if segment.attach.turret || segment.attach.parent != 0 {
        return true;
    }
    let bottom_y = i32::from(segment.attach.at.1) - i32::from(segment.attach.pivot.1);
    bottom_y > 2
}

/// Local `lp.y` sole floor (`-pivot.y * scale`) for a legged walker's foot segments so
/// `compute_lower_hull_mud` grounds the mud band directly on ground-contact soles (`lp.y <= 0`).
fn walker_foot_base_y(unit: &sim_core::blast::RangeUnit) -> Option<f32> {
    let mut sum = 0.0f32;
    let mut count = 0u32;
    for leg in &unit.body.legs {
        let Some(foot_idx) = leg.foot.map(usize::from) else {
            continue;
        };
        let Some(seg) = unit.body.segments.get(foot_idx) else {
            continue;
        };
        let scale = seg.body.mm as f32 / voxel::unit::WORLD_MM as f32;
        sum += -(f32::from(seg.attach.pivot.1) * scale);
        count += 1;
    }
    (count > 0).then(|| sum / (count as f32))
}

fn is_elevated_gun_part(gun: &Gun, scene: Option<&Scene>) -> bool {
    is_elevated_unit_part(scene.map(|s| &s.sim.gun), gun.segment, gun.turret)
}

#[allow(clippy::too_many_arguments)]
fn build_armor_material(
    base: &StandardMaterial,
    grain: &mut Option<Handle<Image>>,
    fallback_faction: &mut Option<FactionPbrHandles>,
    faction: Option<&FactionPbrHandles>,
    images: &mut Assets<Image>,
    extended: &mut Assets<Armor>,
    params: Vec4,
    impact: Vec4,
    kinematics: Handle<bevy::render::storage::ShaderBuffer>,
    weather: Vec4,
) -> Handle<Armor> {
    use render::model::armor_ext::{ArmorExt, detail_image};
    let grain = grain
        .get_or_insert_with(|| images.add(detail_image()))
        .clone();
    let bank_tex = faction.cloned().unwrap_or_else(|| {
        fallback_faction
            .get_or_insert_with(|| FactionPbrHandles::fallback(images))
            .clone()
    });
    extended.add(Armor {
        base: base.clone(),
        extension: ArmorExt {
            grain,
            params,
            faction_albedo: bank_tex.albedo,
            faction_normal: bank_tex.normal,
            faction_orm: bank_tex.orm,
            faction_grime: bank_tex.grime,
            impact,
            kinematics,
            weather,
        },
    })
}

/// Return the single shared holographic shield `Handle<Armor>` across ALL `FieldShieldDome`s
/// and `Surface::Energy` shields, creating it lazily once on first use.
#[allow(clippy::too_many_arguments)]
fn ensure_shared_shield_armor(
    shared: &mut ArmorShared,
    base_energy: &StandardMaterial,
    faction: Option<&FactionPbrHandles>,
    images: &mut Assets<Image>,
    extended: &mut Assets<Armor>,
    sim_time: f32,
    impact: Vec4,
    kinematics: Handle<bevy::render::storage::ShaderBuffer>,
    weather: Vec4,
) -> Handle<Armor> {
    if let Some(existing) = shared
        .shield_armor
        .as_ref()
        .filter(|h| extended.contains(*h))
    {
        return existing.clone();
    }
    let handle = build_armor_material(
        base_energy,
        &mut shared.grain,
        &mut shared.fallback_faction,
        faction,
        images,
        extended,
        Vec4::new(0.0, 2.0, 0.0, sim_time),
        impact,
        kinematics,
        weather,
    );
    shared.shield_armor = Some(handle.clone());
    handle
}

fn vehicle_impact_changed(prev: Vec4, next: Vec4) -> bool {
    (prev.x - next.x).abs() > 0.02
        || (prev.y - next.y).abs() > 0.01
        || (prev.z - next.z).abs() > 1e-4
        // The sign enables track motion. The magnitude is an exact per-unit
        // colony finish code, independent of motion and the scene generation.
        || prev.w != next.w
}

fn barrel_state_changed(prev: Vec4, next: Vec4) -> bool {
    use render::model::armor_ext::{unpack_barrel_heat_carbon, unpack_barrel_z_band};
    let (ph, pc) = unpack_barrel_heat_carbon(prev.x);
    let (nh, nc) = unpack_barrel_heat_carbon(next.x);
    let (pza, pzh) = unpack_barrel_z_band(prev.y);
    let (nza, nzh) = unpack_barrel_z_band(next.y);
    (ph - nh).abs() > 0.01
        || (pc - nc).abs() > 0.01
        || (pza - nza).abs() > 0.05
        || (pzh - nzh).abs() > 0.05
        || (prev.z - next.z).abs() > 0.05
        || (prev.w - next.w).abs() > 0.05
        || (prev.x == 0.0) != (next.x == 0.0)
        || (ph == 0.0) != (nh == 0.0)
        || (pc == 0.0) != (nc == 0.0)
}

fn slot_vec4_changed(prev: Vec4, next: Vec4, eps: f32) -> bool {
    (prev - next).abs().max_element() > eps
        || (prev.w < 0.0) != (next.w < 0.0)
        || (prev.w == 0.0) != (next.w == 0.0)
}

#[inline]
fn stage_slot(
    slots: &mut [Vec4],
    dirty: &mut Vec<(usize, Vec4)>,
    slot: usize,
    next: Vec4,
    changed: bool,
) {
    if changed {
        if let Some(dst) = slots.get_mut(slot) {
            *dst = next;
            dirty.push((slot, next));
        }
    }
}

fn sync_kinematics_buffer(
    kinematics: &mut Option<Handle<bevy::render::storage::ShaderBuffer>>,
    kinematics_slots: &[Vec4],
    dirty_slots: &[(usize, Vec4)],
    resized_existing: bool,
    storage_buffers: &mut Option<ResMut<Assets<bevy::render::storage::ShaderBuffer>>>,
) -> (Handle<bevy::render::storage::ShaderBuffer>, bool) {
    use bevy::asset::RenderAssetUsages;
    use bevy::render::storage::ShaderBuffer;
    use render::model::armor_ext::{encode_kinematics_bytes, write_kinematics_slot};

    let Some(buffers_ref) = storage_buffers.as_deref() else {
        return (kinematics.clone().unwrap_or_default(), false);
    };
    let missing = kinematics
        .as_ref()
        .is_none_or(|h| !buffers_ref.contains(h));
    if !missing && !resized_existing && dirty_slots.is_empty() {
        return (kinematics.as_ref().unwrap().clone(), false);
    }

    if let Some(buffers) = storage_buffers.as_deref_mut() {
        if missing || resized_existing {
            let h = buffers.add(ShaderBuffer::new(
                &encode_kinematics_bytes(kinematics_slots),
                RenderAssetUsages::default(),
            ));
            *kinematics = Some(h.clone());
            // An evicted buffer also needs all existing materials rebound.
            return (h, true);
        }
        let h = kinematics.as_ref().unwrap().clone();
        if let Some(mut buf) = buffers.get_mut(&h) {
            if let Some(bytes) = buf.data.as_mut() {
                for &(slot, val) in dirty_slots {
                    write_kinematics_slot(bytes, slot, val);
                }
            }
        }
        return (h, false);
    }

    (kinematics.clone().unwrap_or_default(), false)
}

fn desired_witness_mesh_tag(
    w: &Witness,
    kind: ArmorBaseKind,
    scene: Option<&Scene>,
) -> Option<u32> {
    use render::model::armor_ext::{
        NO_GROUND_MUD_TAG, shield_slot_tag, vehicle_cannon_barrel_tag, vehicle_elevated_tag,
        vehicle_foot_tag, vehicle_kinematics_tag, vehicle_siege_barrel_tag,
        vehicle_turret_housing_tag, vehicle_turret_tag,
    };
    if matches!(kind, ArmorBaseKind::EnergyPowered) {
        return Some(shield_slot_tag(0));
    }
    let unit = scene.and_then(|s| s.sim.units.get(w.0));
    // Always inspect child segments (`w.2`) BEFORE turret attachment (`w.3`) so turret-mounted
    // child segments (e.g. `Commander` arms, smoke tubes, scout dishes) whose meshes are centered
    // on `pivot_centre` NEVER receive root-space decals or root-space barrel thermal effects.
    if let Some(seg) = w.2 {
        if seg == 0 && unit.is_some_and(|u| u.articulated_siege()) {
            return Some(vehicle_siege_barrel_tag(w.0));
        }
        if matches!(
            seg,
            witness::FOUNDRY_CANNON_0_SEG..=witness::FOUNDRY_CANNON_1_SEG
        ) {
            return Some(vehicle_cannon_barrel_tag(w.0));
        }
        if w.3 || is_elevated_unit_part(unit, Some(seg), false) {
            return Some(NO_GROUND_MUD_TAG);
        }
        return Some(vehicle_foot_tag(w.0));
    }
    if w.3 {
        // Root turret mesh: omit `TAG_FLAG_BARREL` when the gun barrel lives on a separate mesh
        // (split Foundry cannons, `ArtilleryTurretT3` siege barrel) or arm-mounted walkers
        // (`Commander`, `Walker04`).
        let root_turret_has_barrel = unit.is_none_or(|u| {
            !u.articulated_siege()
                && !matches!(u.kind, RangeUnitKind::Commander | RangeUnitKind::Walker04)
                && u.authored_template()
                    .and_then(witness::foundry_cannons)
                    .is_none()
        });
        return Some(if root_turret_has_barrel {
            vehicle_turret_tag(w.0)
        } else {
            vehicle_turret_housing_tag(w.0)
        });
    }
    if is_elevated_unit_part(unit, None, false) {
        Some(vehicle_elevated_tag(w.0))
    } else {
        Some(vehicle_kinematics_tag(w.0))
    }
}

fn desired_entity_mesh_tag(
    witness: Option<&Witness>,
    frag_surface: Option<&fragments::Surface>,
    gun: Option<&Gun>,
    kind: ArmorBaseKind,
    scene: Option<&Scene>,
) -> Option<u32> {
    use render::model::armor_ext::{NO_GROUND_MUD_TAG, shield_slot_tag};
    if matches!(kind, ArmorBaseKind::EnergyPowered) {
        return Some(shield_slot_tag(0));
    }
    if let Some(w) = witness {
        return desired_witness_mesh_tag(w, kind, scene);
    }
    if frag_surface.is_some() {
        return Some(NO_GROUND_MUD_TAG);
    }
    if let Some(g) = gun {
        if is_elevated_gun_part(g, scene) {
            return Some(NO_GROUND_MUD_TAG);
        }
    }
    None
}

impl ArmorShared {
    #[allow(clippy::too_many_arguments)]
    fn shell(
        &mut self,
        id: AssetId<StandardMaterial>,
        kind: ArmorBaseKind,
        base: &StandardMaterial,
        faction: Option<&FactionPbrHandles>,
        images: &mut Assets<Image>,
        extended: &mut Assets<Armor>,
        buffer: Handle<bevy::render::storage::ShaderBuffer>,
    ) -> Handle<Armor> {
        use render::model::armor_ext::{DEFAULT_WEATHER, SHIELD_IMPACT_IDLE};
        debug_assert!(!matches!(kind, ArmorBaseKind::EnergyPowered));
        let Self { shells, grain, fallback_faction, last_weather, .. } = self;
        shells.entry(id).or_insert_with(|| {
            build_armor_material(
                base,
                grain,
                fallback_faction,
                faction,
                images,
                extended,
                armor_params_for(kind, 0.0),
                SHIELD_IMPACT_IDLE,
                buffer,
                last_weather.unwrap_or(DEFAULT_WEATHER),
            )
        }).clone()
    }
}

impl ArmorShared {
    /// Reserve a single strided table across startup, growth and reuse.
    /// The table never shrinks, even across a scene generation change.
    fn reserve_units(&mut self, units: usize) -> bool {
        use render::model::armor_ext::{
            DEFAULT_KINEMATICS_CAPACITY, UNIT_STRIDE, UNIT_TAG_BASE,
            default_kinematics_slots, resize_kinematics_slots,
        };
        let min = (UNIT_TAG_BASE as usize).saturating_add(units.saturating_mul(UNIT_STRIDE as usize));
        let capacity = min.max(DEFAULT_KINEMATICS_CAPACITY).next_power_of_two();
        if self.kinematics_slots.is_empty() {
            self.kinematics_slots = default_kinematics_slots(capacity);
        } else if capacity > self.kinematics_slots.len() {
            resize_kinematics_slots(&mut self.kinematics_slots, capacity);
            return true;
        }
        false
    }

    fn rebind_armor(
        &self,
        extended: &mut Assets<Armor>,
        buffer: &Handle<bevy::render::storage::ShaderBuffer>,
    ) {
        for h in self.shells.values().chain(self.shield_armor.iter()) {
            if let Some(mut mat) = extended.get_mut(h) {
                mat.extension.kinematics = buffer.clone();
            }
        }
    }
}

/// Publish the first draws and their shared buffer before Bevy drains asset
/// events. Creating either in Last can hide a new hull, wreck or shield for
/// one frame. Leave visibility-dependent animation in Last. The camera
/// plugin orders CheckVisibility *after* AssetEventSystems.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn prepare_shell_changes(
    mut bank: ResMut<PbrMaterialBank>,
    atlas: Option<Res<Atlas>>,
    faction: Option<Res<FactionPbrHandles>>,
    scene: Option<Res<Scene>>,
    materials: Res<Assets<StandardMaterial>>,
    mut extended: ResMut<Assets<Armor>>,
    mut images: ResMut<Assets<Image>>,
    mut storage_buffers: Option<ResMut<Assets<bevy::render::storage::ShaderBuffer>>>,
    changed_ids: Query<&Witness, Changed<Witness>>,
    changes: Query<
        (Option<&Standard>, Option<&ShellBase>, Option<&Witness>),
        (
            Or<(With<Witness>, With<fragments::Surface>, With<Gun>)>,
            Or<(Changed<Standard>, Changed<ShellBase>)>,
        ),
    >,
) {
    use render::model::armor_ext::{DEFAULT_WEATHER, SHIELD_IMPACT_IDLE};

    if storage_buffers.is_none()
        || (bank.entries.is_empty() && bank.energy.is_none() && atlas.is_none())
    {
        return;
    }
    // A changed entity can arrive without a Scene (standalone views),
    // or regain its shell after a diagnostic override. Stable records are
    // already included in the existing capacity.
    let units = changed_ids.iter()
        .chain(changes.iter().filter_map(|(_, _, witness)| witness))
        .fold(scene.as_deref().map_or(0, |s| s.sim.units.len()),
            |n, w| n.max(w.0.saturating_add(1)));
    let shared = &mut bank.shared;
    let resized = shared.reserve_units(units);
    let (buffer, replaced) = sync_kinematics_buffer(
        &mut shared.kinematics, &shared.kinematics_slots, &[], resized, &mut storage_buffers,
    );
    if replaced {
        shared.rebind_armor(&mut extended, &buffer);
    }
    for (plain, shell, _) in &changes {
        let Some(current) = plain.or_else(|| shell.map(|s| &s.0)) else { continue };
        let id = current.0.id();
        if bank.shared.shells.contains_key(&id) { continue; }
        let Some(kind) = classify_base_material(&current.0, &bank, atlas.as_deref()) else { continue };
        let Some(base) = materials.get(&current.0) else { continue };
        if matches!(kind, ArmorBaseKind::EnergyPowered) {
            let time = scene.as_deref()
                .map_or(0.0, |s| fire::timeline::seconds(s.sim.tick, s.visual_fraction()));
            let weather = bank.shared.last_weather.unwrap_or(DEFAULT_WEATHER);
            ensure_shared_shield_armor(
                &mut bank.shared, base, faction.as_deref(), &mut images, &mut extended,
                time, SHIELD_IMPACT_IDLE, buffer.clone(), weather,
            );
        } else {
            bank.shared.shell(id, kind, base, faction.as_deref(), &mut images, &mut extended, buffer.clone());
        }
    }
}

/// Resolve only new draws and material changes, including diagnostic restoration.
/// Wraps `PbrMaterialBank` shells (`VXM2`, `layered_mode = 0.0`), `Atlas` hulls
/// (`VXM1`, `layered_mode = 1.0`, `burned_mode = 0.0 / 1.0`), and `Surface::Energy`
/// `Powered` shields onto `ArmorMaterial` while sharing the single micro-grain image,
/// 4 Shared Faction PBR Bank textures, ONE shared `Handle<Armor>` across all shields
/// (`FieldShieldDome` + `Surface::Energy`), and ONE shared `@binding(109)` `ShaderBuffer`
/// (0 new SSBOs!) carrying:
/// - `slots 2..642`: `128` multi-hit holographic shields (`5 Vec4` each)
/// - `slots 642..`: strided per-unit kinematics + barrel thermal/muzzle + 4 local-space decals.
/// Pooled 3D field shield domes (`sim.shields`) are synced separately in `PostUpdate`
/// via `sync_field_shield_domes` before transform and visibility propagation.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn sync_armor(
    mut commands: Commands,
    mut bank: ResMut<PbrMaterialBank>,
    atlas: Option<Res<Atlas>>,
    faction: Option<Res<FactionPbrHandles>>,
    scene: Option<Res<Scene>>,
    visual: Option<Res<moving::Visual>>,
    mood: Option<Res<render::world_light::Mood>>,
    materials: Res<Assets<StandardMaterial>>,
    mut extended: ResMut<Assets<Armor>>,
    mut images: ResMut<Assets<Image>>,
    mut storage_buffers: Option<ResMut<Assets<bevy::render::storage::ShaderBuffer>>>,
    mut locals: Local<ArmorSyncLocals>,
    changes: Query<
        (
            Entity,
            Option<&Standard>,
            Option<&ShellBase>,
            Option<&Witness>,
            Option<&fragments::Surface>,
            Option<&Gun>,
            Option<&bevy::mesh::MeshTag>,
            Has<bevy::light::NotShadowCaster>,
        ),
        (
            Or<(With<Witness>, With<fragments::Surface>, With<Gun>)>,
            Or<(Changed<Standard>, Changed<ShellBase>)>,
        ),
    >,
    witness_shells: Query<(
        Entity,
        &Witness,
        &ShellBase,
        Option<&Standard>,
        Option<&bevy::mesh::MeshTag>,
    )>,
    (shield_entities, dome_entities, cameras): (
        Query<
            (
                &ShellBase,
                Option<&GlobalTransform>,
                Option<&Transform>,
                Option<&Visibility>,
                Option<&ViewVisibility>,
            ),
            (
                Or<(With<Witness>, With<fragments::Surface>, With<Gun>)>,
                Without<FieldShieldDome>,
            ),
        >,
        Query<(&FieldShieldDome, &Visibility, Option<&ViewVisibility>)>,
        Query<(), With<Camera>>,
    ),
) {
    use render::model::armor_ext::{
        SHIELD_IMPACT_IDLE, SHIELD_TAG_BASE, UNIT_DECAL_SLOTS,
        UNIT_STRIDE, UNIT_TAG_BASE, reset_unit_slots,
        unit_slot_base, vehicle_barrel_slot, vehicle_barrel_state,
        vehicle_decal_slot,
    };

    let current_gen = scene.as_deref().map(|s| s.generation);
    if locals.vehicle_generation != current_gen {
        locals.vehicle_generation = current_gen;
        locals.max_seen_unit_id = 0;
        locals.unit_damage_revs.clear();
        locals.unit_muzzles.clear();
        locals.pending_generation_reset = true;
    }

    if bank.entries.is_empty() && bank.energy.is_none() && atlas.is_none() {
        return;
    }
    let generation_reset = std::mem::take(&mut locals.pending_generation_reset);
    let sim_time = scene
        .as_deref()
        .map_or(0.0, |s| fire::timeline::seconds(s.sim.tick, s.visual_fraction()));
    let active_mood = mood
        .as_deref()
        .copied()
        .unwrap_or(render::world_light::Mood::Golden);
    let has_water = scene
        .as_deref()
        .is_some_and(|s| s.sim.water.chunks().next().is_some());
    let weather = biome_weather_for(
        scene.as_deref().and_then(|s| s.sim.layout.as_ref()),
        active_mood,
        has_water,
    );

    record_real_shield_hits(&mut bank.shared.hits, scene.as_deref(), sim_time);
    let cull_by_view = !cameras.is_empty();
    let mut any_visible_energy_shield = false;
    for (_, vis, view_vis) in &dome_entities {
        if *vis != Visibility::Hidden && (!cull_by_view || view_vis.is_none_or(|vv| vv.get())) {
            any_visible_energy_shield = true;
            break;
        }
    }
    locals.shield_positions.clear();
    if let Some(energy) = bank.energy.as_ref() {
        for (base, gt, tr, vis, view_vis) in &shield_entities {
            if base.0.0 == energy.clean {
                let is_vis = vis.is_none_or(|v| *v != Visibility::Hidden)
                    && (!cull_by_view || view_vis.is_none_or(|vv| vv.get()));
                if is_vis {
                    any_visible_energy_shield = true;
                    if let Some(pos) = gt
                        .filter(|g| g.translation() != Vec3::ZERO)
                        .map(|g| g.translation())
                        .or_else(|| tr.map(|t| t.translation))
                    {
                        locals.shield_positions.push(pos);
                    }
                }
            }
        }
        if any_visible_energy_shield {
            if let Some(s) = scene.as_deref() {
                for sh in &s.sim.shields {
                    if sh.charge > 0 {
                        locals
                            .shield_positions
                            .push(Vec3::from(sh.at.map(|v| v as f32)));
                    }
                }
            }
        }
    }
    let (energy_hits, shield_impact) = select_shield_hits_for_energy(
        sim_time,
        &bank.shared.hits.shield_hits,
        &locals.shield_positions,
    );

    let scene_units = scene.as_deref().map_or(0, |s| s.sim.units.len());
    if scene_units > locals.max_seen_unit_id {
        locals.max_seen_unit_id = scene_units;
    }
    for (_, _, _, witness, ..) in &changes {
        if let Some(w) = witness {
            locals.max_seen_unit_id = locals.max_seen_unit_id.max(w.0.saturating_add(1));
        }
    }
    for (_, w, _, _, _) in &witness_shells {
        locals.max_seen_unit_id = locals.max_seen_unit_id.max(w.0.saturating_add(1));
    }

    let resized_existing = bank.shared.reserve_units(locals.max_seen_unit_id);

    let unit_alive = |uid: usize| -> bool {
        scene
            .as_deref()
            .is_none_or(|s| s.sim.units.get(uid).is_some_and(|u| u.status.alive))
    };

    let max_seen_units = locals.max_seen_unit_id;
    if locals.unit_damage_revs.len() < max_seen_units {
        locals.unit_damage_revs.resize(max_seen_units, None);
    }
    if locals.unit_muzzles.len() < max_seen_units {
        locals.unit_muzzles.resize(max_seen_units, None);
    }

    let (kin_buffer_h, resized_existing) = {
        let ArmorShared {
            ref mut kinematics,
            ref mut kinematics_slots,
            ref mut dirty_slots,
            ..
        } = bank.shared;
        dirty_slots.clear();

        // Sync `Surface::Energy` unit-shield slot 0 (color_charge + 4 hit shockwaves).
        let e_base = SHIELD_TAG_BASE as usize;
        let e_cc = Vec4::ONE;
        if let Some(&prev_cc) = kinematics_slots.get(e_base) {
            let changed = slot_vec4_changed(prev_cc, e_cc, 1e-4);
            stage_slot(kinematics_slots, dirty_slots, e_base, e_cc, changed);
        }
        for (hi, &hit_v) in energy_hits.iter().enumerate() {
            let slot = e_base + 1 + hi;
            if let Some(&prev) = kinematics_slots.get(slot) {
                let changed = slot_vec4_changed(prev, hit_v, 1e-4);
                stage_slot(kinematics_slots, dirty_slots, slot, hit_v, changed);
            }
        }

        if generation_reset {
            let max_units_in_buf = kinematics_slots
                .len()
                .saturating_sub(UNIT_TAG_BASE as usize)
                / (UNIT_STRIDE as usize);
            for uid in 0..max_units_in_buf {
                let Some(base) = unit_slot_base(uid) else {
                    break;
                };
                let mut any_nonzero = kinematics_slots[base] != SHIELD_IMPACT_IDLE;
                if !any_nonzero {
                    any_nonzero = (1..UNIT_STRIDE as usize)
                        .any(|k| kinematics_slots[base + k] != Vec4::ZERO);
                }
                if any_nonzero {
                    reset_unit_slots(kinematics_slots, uid);
                    dirty_slots.push((base, SHIELD_IMPACT_IDLE));
                    for k in 1..UNIT_STRIDE as usize {
                        dirty_slots.push((base + k, Vec4::ZERO));
                    }
                }
            }
        }

        let colony = scene.as_deref().and_then(|s| seizure::Finish::read(&s.sim));
        for uid in 0..locals.max_seen_unit_id {
            let Some(base) = unit_slot_base(uid) else {
                break;
            };
            if base + (UNIT_STRIDE as usize) > kinematics_slots.len() {
                break;
            }
            let alive = unit_alive(uid);
            // +0: vehicle kinematics (or walker sole floor `base_y = -pivot.y * scale` with w = -1)
            let next_kin = if alive {
                let raw = visual
                    .as_deref()
                    .map_or(SHIELD_IMPACT_IDLE, |v| v.vehicle_kinematics(uid));
                if raw.w < 0.0 {
                    if let Some(foot_base_y) = scene
                        .as_deref()
                        .and_then(|s| s.sim.units.get(uid))
                        .and_then(walker_foot_base_y)
                    {
                        Vec4::new(0.0, 0.0, foot_base_y, -1.0)
                    } else {
                        raw
                    }
                } else {
                    raw
                }
            } else {
                SHIELD_IMPACT_IDLE
            };
            let next_kin = match &colony {
                Some(finish) if alive => finish.apply(uid, next_kin),
                _ => next_kin,
            };
            let kin_changed = vehicle_impact_changed(kinematics_slots[base], next_kin);
            stage_slot(kinematics_slots, dirty_slots, base, next_kin, kin_changed);

            // +1: barrel thermal (packed heat/carbon, packed lateral z band, muzzle_x, muzzle_y)
            let (heat, carbon) = if alive {
                visual
                    .as_deref()
                    .map_or((0.0, 0.0), |v| v.barrel_thermal(uid))
            } else {
                (0.0, 0.0)
            };
            let [mx, my, z_abs, z_half] =
                if let Some(unit) = scene.as_deref().and_then(|s| s.sim.units.get(uid)) {
                    let tpl_ptr = unit
                        .authored_template()
                        .map_or(0u64, |t| std::sync::Arc::as_ptr(t) as usize as u64);
                    match locals.unit_muzzles[uid] {
                        Some((k, ptr, cached)) if k == unit.kind && ptr == tpl_ptr => cached,
                        _ => {
                            let computed = compute_unit_muzzle_local(unit);
                            locals.unit_muzzles[uid] = Some((unit.kind, tpl_ptr, computed));
                            computed
                        }
                    }
                } else {
                    [0.0, 0.0, 0.0, 3.0]
                };
            let next_barrel = if heat > 0.0 || carbon > 0.0 {
                vehicle_barrel_state(heat, carbon, mx, my, z_abs, z_half)
            } else {
                Vec4::ZERO
            };
            if let Some(b_slot) = vehicle_barrel_slot(uid) {
                let b_changed = barrel_state_changed(kinematics_slots[b_slot], next_barrel);
                stage_slot(kinematics_slots, dirty_slots, b_slot, next_barrel, b_changed);
            }

            // +2..=+5: up to 4 local-space impact decals (re-extracted only on `unit.revision` change).
            if let Some(unit) = scene.as_deref().and_then(|s| s.sim.units.get(uid)) {
                let rev_key = Some((unit.revision, unit.status.alive));
                if locals.unit_damage_revs[uid] != rev_key {
                    locals.unit_damage_revs[uid] = rev_key;
                    let decals = if unit.status.alive {
                        extract_unit_impact_decals(unit)
                    } else {
                        [Vec4::ZERO; 4]
                    };
                    for (k, &dec) in decals.iter().enumerate() {
                        if let Some(d_slot) = vehicle_decal_slot(uid, k) {
                            let d_changed = slot_vec4_changed(kinematics_slots[d_slot], dec, 1e-4);
                            stage_slot(kinematics_slots, dirty_slots, d_slot, dec, d_changed);
                        }
                    }
                }
            } else {
                locals.unit_damage_revs[uid] = None;
                locals.unit_muzzles[uid] = None;
                for k in 0..UNIT_DECAL_SLOTS {
                    if let Some(d_slot) = vehicle_decal_slot(uid, k) {
                        let d_changed =
                            slot_vec4_changed(kinematics_slots[d_slot], Vec4::ZERO, 1e-4);
                        stage_slot(kinematics_slots, dirty_slots, d_slot, Vec4::ZERO, d_changed);
                    }
                }
            }
        }
        sync_kinematics_buffer(
            kinematics,
            kinematics_slots,
            dirty_slots,
            resized_existing,
            &mut storage_buffers,
        )
    };
    if resized_existing {
        bank.shared.rebind_armor(&mut extended, &kin_buffer_h);
    }
    if bank.shared
        .last_weather
        .is_none_or(|prev| (prev - weather).abs().max_element() > 1e-4)
    {
        bank.shared.last_weather = Some(weather);
        for handle in bank.shared.shells.values() {
            if let Some(mut mat) = extended.get_mut(handle) {
                mat.extension.weather = weather;
            }
        }
    }

    for (entity, plain, source, witness, frag_surface, gun, cur_tag, has_no_shadow) in &changes {
        let Some(current) = plain.or_else(|| source.map(|s| &s.0)) else {
            continue;
        };
        let Some(kind) = classify_base_material(&current.0, &bank, atlas.as_deref()) else {
            if source.is_some() {
                let mut draw = commands.entity(entity);
                draw.remove::<(ShellBase, MeshMaterial3d<Armor>)>()
                    .insert(current.clone());
                if cur_tag.is_some() {
                    draw.remove::<bevy::mesh::MeshTag>();
                }
                if has_no_shadow {
                    draw.remove::<bevy::light::NotShadowCaster>();
                }
            } else if has_no_shadow {
                commands.entity(entity).remove::<bevy::light::NotShadowCaster>();
            }
            continue;
        };
        let Some(base) = materials.get(&current.0) else {
            continue;
        };
        let handle = match kind {
            ArmorBaseKind::EnergyPowered => {
                any_visible_energy_shield = true;
                if let Some(existing) = bank
                    .shared
                    .shield_armor
                    .as_ref()
                    .filter(|h| extended.contains(*h))
                {
                    existing.clone()
                } else {
                    ensure_shared_shield_armor(
                        &mut bank.shared,
                        base,
                        faction.as_deref(),
                        &mut images,
                        &mut extended,
                        sim_time,
                        shield_impact,
                        kin_buffer_h.clone(),
                        weather,
                    )
                }
            }
            ArmorBaseKind::Vxm1 { .. } | ArmorBaseKind::Vxm2 { .. } => bank.shared.shell(
                current.0.id(), kind, base, faction.as_deref(), &mut images, &mut extended,
                kin_buffer_h.clone(),
            ),
        };

        let want_tag =
            desired_entity_mesh_tag(witness, frag_surface, gun, kind, scene.as_deref());
        let mut draw = commands.entity(entity);
        if plain.is_some() {
            draw.remove::<Standard>().insert(ShellBase(current.clone()));
        }
        draw.insert(MeshMaterial3d(handle));
        match want_tag {
            Some(tag) if cur_tag.map(|t| t.0) != Some(tag) => {
                draw.insert(bevy::mesh::MeshTag(tag));
            }
            None if cur_tag.is_some() => {
                draw.remove::<bevy::mesh::MeshTag>();
            }
            _ => {}
        }
        match kind {
            ArmorBaseKind::EnergyPowered => {
                if !has_no_shadow {
                    draw.insert(bevy::light::NotShadowCaster);
                }
            }
            ArmorBaseKind::Vxm1 { .. } | ArmorBaseKind::Vxm2 { .. } => {
                if has_no_shadow {
                    draw.remove::<bevy::light::NotShadowCaster>();
                }
            }
        }
    }

    // Keep Witness MeshTags synchronized without steady-state ECS churn.
    for (entity, w, shell_base, plain, cur_tag) in &witness_shells {
        if plain.is_some() {
            continue;
        }
        let Some(kind) = classify_base_material(&shell_base.0.0, &bank, atlas.as_deref()) else {
            continue;
        };
        let want_tag = desired_witness_mesh_tag(w, kind, scene.as_deref());
        match want_tag {
            Some(tag) if cur_tag.map(|t| t.0) != Some(tag) => {
                commands.entity(entity).insert(bevy::mesh::MeshTag(tag));
            }
            None if cur_tag.is_some() => {
                commands.entity(entity).remove::<bevy::mesh::MeshTag>();
            }
            _ => {}
        }
    }

    // Strictly frozen while paused, idle, or when zero powered energy shields / domes are visible
    // (evaluated in `Last` AFTER `PostUpdate::CheckVisibility` so newly visible domes update on the
    // very same frame without a 1-frame `sim_time` lag and off-screen hits never dirty `Assets<Armor>`).
    if any_visible_energy_shield {
        if let Some(armor_h) = bank.shared.shield_armor.as_ref() {
            let needs_update = extended.get(armor_h).is_some_and(|m| {
                (m.extension.params.w - sim_time).abs() > 1e-6
                    || (m.extension.impact - shield_impact).abs().max_element() > 1e-4
            });
            if needs_update {
                if let Some(mut mat) = extended.get_mut(armor_h) {
                    mat.extension.params.w = sim_time;
                    mat.extension.impact = shield_impact;
                }
            }
        }
    }
}

/// Sync pooled 3D holographic field shield domes (`sim.shields`) in `PostUpdate`
/// BEFORE `TransformSystems::Propagate` and `VisibilitySystems` (`CalculateBounds`,
/// `VisibilityPropagate`, `CheckVisibility`) so dome pose/visibility changes
/// (collapse, restore, F3/metric hide, Workshop drag/resize) land with zero 1-frame lag.
///
/// All `FieldShieldDome`s and `Surface::Energy` shields share ONE `Handle<Armor>`,
/// ONE pinch-free `Sphere::new(1.0).mesh().ico(3)` icosphere, and ONE strided region
/// in `@binding(109)` (`5 Vec4` per shield: `color_charge` + 4 independent hit shockwaves).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn sync_field_shield_domes(
    mut commands: Commands,
    mut bank: ResMut<PbrMaterialBank>,
    faction: Option<Res<FactionPbrHandles>>,
    scene: Option<Res<Scene>>,
    geometry: Option<Res<PolygonModels>>,
    lab: Option<Res<laboratory::Laboratory>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut extended: ResMut<Assets<Armor>>,
    mut images: ResMut<Assets<Image>>,
    mut storage_buffers: Option<ResMut<Assets<bevy::render::storage::ShaderBuffer>>>,
    mut meshes: Option<ResMut<Assets<Mesh>>>,
    mut locals: Local<FieldShieldDomeLocals>,
    (mut domes, cameras): (
        Query<(
            &FieldShieldDome,
            &mut Transform,
            &mut Visibility,
            Option<&bevy::mesh::MeshTag>,
            Option<&ViewVisibility>,
        )>,
        Query<(), With<Camera>>,
    ),
) {
    use render::model::armor_ext::{
        DEFAULT_KINEMATICS_CAPACITY, DEFAULT_SHIELD_COLOR_CHARGE, DEFAULT_WEATHER,
        MAX_SHIELD_SLOTS, SHIELD_IMPACT_IDLE, default_kinematics_slots, field_shield_dome_tag,
        shield_color_charge,
    };

    let has_field_shields = scene.as_deref().is_some_and(|s| !s.sim.shields.is_empty());
    if !has_field_shields && locals.dome_entities.is_empty() {
        return;
    }
    let sim_time = scene
        .as_deref()
        .map_or(0.0, |s| fire::timeline::seconds(s.sim.tick, s.visual_fraction()));
    record_real_shield_hits(&mut bank.shared.hits, scene.as_deref(), sim_time);

    let current_gen = scene.as_deref().map(|s| s.generation);
    let desired_len = scene.as_deref().map_or(0, |s| s.sim.shields.len());
    let reset_domes = locals.dome_generation != current_gen || desired_len == 0;
    if reset_domes {
        for entity in locals.dome_entities.drain(..) {
            commands.entity(entity).despawn();
        }
        locals.dome_generation = current_gen;
    } else if locals.dome_entities.len() > desired_len {
        for entity in locals.dome_entities.drain(desired_len..) {
            commands.entity(entity).despawn();
        }
    }

    if bank.shared.kinematics_slots.is_empty() {
        bank.shared.kinematics_slots = default_kinematics_slots(DEFAULT_KINEMATICS_CAPACITY);
    }

    // Stage per-dome `color_charge` + 4 independent hit shockwaves into `@binding(109)`
    // before buffer creation/flush so initial creation emits zero redundant `Modified` events.
    let capacity = scene
        .as_deref()
        .map_or(1.0, |s| s.sim.shield_tuning().capacity.max(1) as f32);
    let active_domes = desired_len.min(MAX_SHIELD_SLOTS.saturating_sub(1));
    let (kin_h, rebound) = {
        let ArmorShared {
            ref mut kinematics,
            ref mut kinematics_slots,
            ref mut dirty_slots,
            ref hits,
            ..
        } = bank.shared;
        dirty_slots.clear();
        if reset_domes {
            for idx in 0..MAX_SHIELD_SLOTS.saturating_sub(1) {
                let base = field_shield_dome_tag(idx) as usize;
                if base + 5 > kinematics_slots.len() {
                    break;
                }
                let c_changed =
                    slot_vec4_changed(kinematics_slots[base], DEFAULT_SHIELD_COLOR_CHARGE, 1e-4);
                stage_slot(
                    kinematics_slots,
                    dirty_slots,
                    base,
                    DEFAULT_SHIELD_COLOR_CHARGE,
                    c_changed,
                );
                for hi in 0..4 {
                    let h_slot = base + 1 + hi;
                    let h_changed =
                        slot_vec4_changed(kinematics_slots[h_slot], SHIELD_IMPACT_IDLE, 1e-4);
                    stage_slot(
                        kinematics_slots,
                        dirty_slots,
                        h_slot,
                        SHIELD_IMPACT_IDLE,
                        h_changed,
                    );
                }
            }
        }
        if let Some(s) = scene.as_deref() {
            for (idx, sh) in s.sim.shields.iter().take(active_domes).enumerate() {
                let base = field_shield_dome_tag(idx) as usize;
                if base + 5 > kinematics_slots.len() {
                    break;
                }
                let k = (sh.charge as f32 / capacity).clamp(0.0, 1.0);
                let cc = shield_color_charge(k);
                let c_changed = slot_vec4_changed(kinematics_slots[base], cc, 1e-4);
                stage_slot(kinematics_slots, dirty_slots, base, cc, c_changed);
                let dome_pos = Vec3::from(sh.at.map(|v| v as f32));
                let dome_hits =
                    select_shield_hits_for_dome(sim_time, &hits.shield_hits, idx, dome_pos);
                for (hi, &hv) in dome_hits.iter().enumerate() {
                    let h_slot = base + 1 + hi;
                    let h_changed = slot_vec4_changed(kinematics_slots[h_slot], hv, 1e-4);
                    stage_slot(kinematics_slots, dirty_slots, h_slot, hv, h_changed);
                }
            }
        }
        sync_kinematics_buffer(
            kinematics,
            kinematics_slots,
            dirty_slots,
            false,
            &mut storage_buffers,
        )
    };

    if rebound {
        bank.shared.rebind_armor(&mut extended, &kin_h);
    }

    let Some(s) = scene.as_deref() else {
        return;
    };
    if s.sim.shields.is_empty() {
        return;
    }
    let Some(meshes) = meshes.as_deref_mut() else {
        return;
    };
    let diagnostic = geometry.is_some_and(|g| !g.0)
        || lab.as_ref().is_some_and(|l| l.metric_mode() != 0);

    let shared_mat_h = if let Some(existing) = bank
        .shared
        .shield_armor
        .as_ref()
        .filter(|h| extended.contains(*h))
    {
        existing.clone()
    } else {
        let energy_clean = bank.energy_material(PbrState::Powered, &mut images, &mut materials);
        let Some(base_energy) = materials.get(&energy_clean).cloned() else {
            return;
        };
        ensure_shared_shield_armor(
            &mut bank.shared,
            &base_energy,
            faction.as_deref(),
            &mut images,
            &mut extended,
            sim_time,
            SHIELD_IMPACT_IDLE,
            kin_h,
            DEFAULT_WEATHER,
        )
    };

    let cull_by_view = !cameras.is_empty();
    let mut any_visible_dome = false;
    if locals.dome_entities.len() < desired_len {
        let sphere_h = locals
            .dome_mesh
            .get_or_insert_with(|| {
                meshes.add(
                    Sphere::new(1.0)
                        .mesh()
                        .ico(3)
                        .expect("ico(3) holographic shield dome mesh"),
                )
            })
            .clone();

        for idx in locals.dome_entities.len()..desired_len {
            let sh = &s.sim.shields[idx];
            let active = !diagnostic && sh.down == 0 && sh.charge > 0 && sh.radius > 0;
            if active {
                any_visible_dome = true;
            }
            let pos = Vec3::from(sh.at.map(|v| v as f32));
            let scale = (sh.radius.max(1)) as f32;
            let entity = commands
                .spawn((
                    FieldShieldDome(idx),
                    Mesh3d(sphere_h.clone()),
                    MeshMaterial3d(shared_mat_h.clone()),
                    bevy::mesh::MeshTag(field_shield_dome_tag(idx)),
                    Transform::from_translation(pos).with_scale(Vec3::splat(scale)),
                    if active {
                        Visibility::Visible
                    } else {
                        Visibility::Hidden
                    },
                    bevy::light::NotShadowCaster,
                ))
                .id();
            locals.dome_entities.push(entity);
        }
    }

    // Update existing pooled dome transforms, visibilities, and tags without touching `Assets<Armor>`.
    for (dome, mut transform, mut visibility, cur_tag, view_vis) in &mut domes {
        let Some(sh) = s.sim.shields.get(dome.0) else {
            if *visibility != Visibility::Hidden {
                *visibility = Visibility::Hidden;
            }
            continue;
        };
        let active = !diagnostic && sh.down == 0 && sh.charge > 0 && sh.radius > 0;
        let want_vis = if active {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        let just_shown = active && *visibility != Visibility::Visible;
        if *visibility != want_vis {
            *visibility = want_vis;
        }
        if !active {
            continue;
        }
        if just_shown || !cull_by_view || view_vis.is_none_or(|vv| vv.get()) {
            any_visible_dome = true;
        }
        let pos = Vec3::from(sh.at.map(|v| v as f32));
        let scale = Vec3::splat(sh.radius as f32);
        if transform.translation.distance_squared(pos) > 1e-6 {
            transform.translation = pos;
        }
        if transform.scale.distance_squared(scale) > 1e-6 {
            transform.scale = scale;
        }
        let want_tag = field_shield_dome_tag(dome.0);
        if cur_tag.map(|t| t.0) != Some(want_tag) {
            if let Some(&entity) = locals.dome_entities.get(dome.0) {
                commands.entity(entity).insert(bevy::mesh::MeshTag(want_tag));
            }
        }
    }

    // Only touch the 1 shared shield material when at least one active dome is visible
    // and authoritative `sim_time` changed.
    if any_visible_dome {
        let needs_time_update = extended
            .get(&shared_mat_h)
            .is_some_and(|m| (m.extension.params.w - sim_time).abs() > 1e-6);
        if needs_time_update {
            if let Some(mut mat) = extended.get_mut(&shared_mat_h) {
                mat.extension.params.w = sim_time;
            }
        }
    }
}

struct CutMaterials {
    cold: Variants,
    hot: [Handle<StandardMaterial>; 8],
}

impl CutMaterials {
    fn build(
        (albedo, normal, orm, rim): (Image, Image, Image, Image),
        images: &mut Assets<Image>,
        materials: &mut Assets<StandardMaterial>,
    ) -> Self {
        let orm = images.add(orm);
        let live = StandardMaterial {
            base_color_texture: Some(images.add(albedo)),
            normal_map_texture: Some(images.add(normal)),
            metallic_roughness_texture: Some(orm.clone()),
            occlusion_texture: Some(orm),
            metallic: 1.0,
            perceptual_roughness: 1.0,
            emissive: LinearRgba::BLACK,
            ..default()
        };
        let mut cold = live.clone();
        cold.base_color = Color::linear_rgb(0.82, 0.77, 0.72);
        let mask = images.add(rim);
        let hot = std::array::from_fn(|i| {
            let t = i as f32 / 7.0;
            materials.add(StandardMaterial {
                emissive: LinearRgba::rgb(
                    12.0 * (0.45_f32 / 12.0).powf(t),
                    3.6 * (0.03_f32 / 3.6).powf(t),
                    0.55 * (0.002_f32 / 0.55).powf(t),
                ),
                emissive_texture: Some(mask.clone()),
                ..live.clone()
            })
        });
        let clean = materials.add(live);
        CutMaterials {
            cold: Variants { unpowered: clean.clone(), clean, burned: materials.add(cold) },
            hot,
        }
    }
}

fn build_energy_variants(
    (shield_albedo, shield_emissive): (Image, Image),
    images: &mut Assets<Image>,
    materials: &mut Assets<StandardMaterial>,
) -> Variants {
    let albedo = images.add(shield_albedo);
    let emissive = images.add(shield_emissive);
    // Calibrated translucent holographic hex forcefield across Golden (90 klux),
    // Overcast (24 klux), and Dusk (18 klux) with AgX + Additive Bloom (threshold 1.90):
    // - Low-red electric cyan emissive (0.65, 3.45, 5.40) triggers crisp strut bloom
    //   without AgX whiteout on hex intersections at Dusk.
    // - Sapphire optical Fresnel (`reflectance: 0.62`, `perceptual_roughness: 0.14`)
    //   catches jewel-like dome highlights without solid-white sun glare or IBL washout.
    // - Slightly lifted translucent membrane (`alpha: 0.56`) stays legible in daylight
    //   while keeping interior hull armor and reactor cores clearly visible.
    let clean = materials.add(StandardMaterial {
        alpha_mode: AlphaMode::Blend,
        base_color: Color::srgba(0.32, 0.88, 1.0, 0.54),
        base_color_texture: Some(albedo),
        emissive: LinearRgba::rgb(0.65, 3.45, 5.40),
        emissive_texture: Some(emissive),
        cull_mode: None,
        metallic: 0.0,
        perceptual_roughness: 0.14,
        reflectance: 0.62,
        double_sided: true,
        ..default()
    });
    let unpowered = materials.add(StandardMaterial {
        alpha_mode: AlphaMode::Opaque,
        base_color: Color::srgb(0.11, 0.14, 0.18),
        perceptual_roughness: 0.34,
        metallic: 0.28,
        reflectance: 0.55,
        emissive: LinearRgba::BLACK,
        emissive_texture: None,
        cull_mode: None,
        double_sided: true,
        ..default()
    });
    let burned = materials.add(StandardMaterial {
        alpha_mode: AlphaMode::Opaque,
        base_color: Color::srgb(0.07, 0.08, 0.09),
        perceptual_roughness: 0.88,
        metallic: 0.08,
        reflectance: 0.25,
        emissive: LinearRgba::BLACK,
        emissive_texture: None,
        cull_mode: None,
        double_sided: true,
        ..default()
    });
    Variants {
        clean,
        unpowered,
        burned,
    }
}

// Quantize authoritative ticks only. A paused frame, a delayed mesh build
// and switching representations must never restart the cooling curve.
pub(super) fn heat_bucket(born: Option<u32>, tick: u32) -> Option<usize> {
    let elapsed = tick.checked_sub(born?)?;
    let bucket = u64::from(elapsed) * 1000 / (450 * sim_core::TICKS_PER_SECOND as u64);
    (bucket < 8).then_some(bucket as usize)
}

fn burned_tile(tile: &look::Tile) -> look::Tile {
    let drop_top = tile.size > 1 && tile.mips > 1;
    let offset = if drop_top { 4 * (tile.size as usize).pow(2) } else { 0 };
    let mut rgba = tile.rgba[offset..].to_vec();
    for px in rgba.chunks_exact_mut(4) {
        px[1] = px[1].max(200);
        px[2] /= 2;
    }
    look::Tile {
        size: tile.size >> u32::from(drop_top),
        mips: tile.mips - u32::from(drop_top),
        rgba,
    }
}

/// Linear-light 2x2 box downsample for `emissive_qoi` (`NEW-P1-02`, `N09`):
/// halves resolution (`4096 -> 2048`, `2048 -> 1024`, saving 75% VRAM = ~825 MB
/// across the fleet) while preserving exact linear emissive energy for Bloom
/// and zero `.vpak` binary changes.
fn downsample_emissive_half(
    img: render::model::polygon::qoi::QoiImage,
) -> render::model::polygon::qoi::QoiImage {
    if img.width < 2
        || img.height < 2
        || img.width != img.height
        || !img.width.is_power_of_two()
    {
        return img;
    }
    static SRGB_TO_LIN: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let lut = SRGB_TO_LIN.get_or_init(|| {
        std::array::from_fn(|i| {
            let x = i as f32 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    let lin_to_srgb = |x: f32| -> u8 {
        let c = x.clamp(0.0, 1.0);
        let s = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let w = img.width as usize;
    let nw = w / 2;
    let src = &img.rgba;
    let mut dst = vec![0u8; nw * nw * 4];
    for y in 0..nw {
        let row0 = (2 * y) * w;
        let row1 = (2 * y + 1) * w;
        for x in 0..nw {
            let p00 = (row0 + 2 * x) * 4;
            let p10 = (row0 + 2 * x + 1) * 4;
            let p01 = (row1 + 2 * x) * 4;
            let p11 = (row1 + 2 * x + 1) * 4;
            let out = (y * nw + x) * 4;
            let a = (u16::from(src[p00 + 3])
                + u16::from(src[p10 + 3])
                + u16::from(src[p01 + 3])
                + u16::from(src[p11 + 3])
                + 2)
                / 4;
            dst[out + 3] = a as u8;
            // Fast path: 90%+ of fleet emissive maps are pure black [0, 0, 0, 255].
            if (src[p00] | src[p10] | src[p01] | src[p11]
                | src[p00 + 1] | src[p10 + 1] | src[p01 + 1] | src[p11 + 1]
                | src[p00 + 2] | src[p10 + 2] | src[p01 + 2] | src[p11 + 2])
                == 0
            {
                continue;
            }
            for c in 0..3 {
                let avg = 0.25
                    * (lut[src[p00 + c] as usize]
                        + lut[src[p10 + c] as usize]
                        + lut[src[p01 + c] as usize]
                        + lut[src[p11 + c] as usize]);
                dst[out + c] = lin_to_srgb(avg);
            }
        }
    }
    render::model::polygon::qoi::QoiImage {
        width: nw as u32,
        height: nw as u32,
        rgba: dst,
    }
}

struct PreparedMaps {
    albedo: Image,
    normal: Option<Image>,
    orm: Option<Image>,
    burned_orm: Option<Image>,
    emissive: Option<Image>,
}

impl PreparedMaps {
    fn decode(tex: &render::model::polygon::pbr_mesh::PbrTextures) -> Option<Self> {
        use render::model::polygon::qoi::{self, MipMode};
        let image = |raw: &[u8], mode| {
            let tile = qoi::build_tile(qoi::decode(raw)?, mode);
            Some(render::tex::tile_image(tile, mode == MipMode::SrgbColor))
        };
        let optional_emissive = |raw: Option<&[u8]>| match raw {
            Some(data) => {
                let half = downsample_emissive_half(qoi::decode(data)?);
                let tile = qoi::build_tile(half, MipMode::SrgbColor);
                Some(Some(render::tex::tile_image(tile, true)))
            }
            None => Some(None),
        };
        if let Some(burned) = &tex.burned_orm {
            use render::model::polygon::bc;
            let emissive = optional_emissive(tex.emissive_qoi.as_deref())?;
            if tex.has_evicted_ktx2() {
                #[cfg(feature = "foundry")]
                {
                    let blobs = render::model::polygon::foundry::take_or_reload_pbr_ktx2(tex)?;
                    return Some(Self {
                        albedo: bc::decode(&blobs.albedo, true)?,
                        normal: Some(bc::decode(&blobs.normal, false)?),
                        orm: Some(bc::decode(&blobs.orm, false)?),
                        burned_orm: Some(bc::decode(&blobs.burned_orm, false)?),
                        emissive,
                    });
                }
                #[cfg(not(feature = "foundry"))]
                {
                    return None;
                }
            }
            return Some(Self {
                albedo: bc::decode(&tex.albedo, true)?,
                normal: Some(bc::decode(tex.normal.as_ref()?, false)?),
                orm: Some(bc::decode(tex.orm.as_ref()?, false)?),
                burned_orm: Some(bc::decode(burned, false)?),
                emissive,
            });
        }
        let albedo = image(&tex.albedo, MipMode::SrgbColor)?;
        let decode = |raw: Option<&[u8]>| match raw {
            Some(data) => qoi::decode(data).map(Some),
            None => Some(None),
        };
        let (normal, orm) = qoi::normal_orm(
            decode(tex.normal.as_deref())?, decode(tex.orm.as_deref())?,
            tex.roughness_scale, tex.metallic_scale,
        );
        let normal = normal.map(|t| render::tex::tile_image(t, false));
        let burned_orm = orm.as_ref().map(|t| render::tex::tile_image(burned_tile(t), false));
        let orm = orm.map(|t| render::tex::tile_image(t, false));
        let emissive = optional_emissive(tex.emissive_qoi.as_deref())?;
        Some(Self { albedo, normal, orm, burned_orm, emissive })
    }
}

/// Resolve each original template before looking up its lazy Foundry slot.
/// Two bounded workers overlap QOI/mip preparation with renderer startup.
type DecodeWorker = std::thread::JoinHandle<(Vec<(u8, PreparedMaps)>, Option<HeroFxSet>)>;
#[derive(Resource, Default)]
pub struct StudioMaps(Vec<DecodeWorker>);

fn atlas_textures(id: u8) -> Option<&'static render::model::polygon::pbr_mesh::PbrTextures> {
    use render::model::polygon::series::rolling;
    if id == rolling::ATLAS {
        Some(rolling::textures())
    } else {
        render::model::polygon::catalog_pack(id)?.pbr_textures()
    }
}

impl StudioMaps {
    pub fn scene(sim: &BlastRange, requested: Option<u8>) -> Self {
        let mut templates = std::collections::BTreeSet::new();
        let mut ids = Vec::new();
        if let Some(id) = requested {
            ids.push(id);
        }
        if let Some(gun_tpl) = sim.gun.authored_template() {
            if templates.insert(std::sync::Arc::as_ptr(gun_tpl)) {
                if let Some(pack) = render::model::polygon::bound(gun_tpl) {
                    if pack.is_pbr() {
                        ids.push(pack.catalog_index());
                    }
                }
            }
        }
        #[cfg(feature = "foundry")]
        let mut skoba_variants_queued = false;
        for (id, unit) in sim.units.iter().enumerate() {
            if unit.kind.rail_car() && unit.authored_template().is_none() {
                ids.push(render::model::polygon::series::rolling::ATLAS);
                continue;
            }
            let Some(template) = unit.authored_template() else {
                continue;
            };
            if !templates.insert(std::sync::Arc::as_ptr(template)) {
                continue;
            }
            let Some(pack) = unit_names::picture(sim, id) else {
                continue;
            };
            if pack.is_pbr() {
                ids.push(pack.catalog_index());
            }
            // Pre-warm all 3 SkobaDrone forms (default/compact/cargo) off-thread
            // so the first mid-game takeoff or cargo pickup never decodes 2048^2
            // KTX2/Zstd maps synchronously on the main thread.
            #[cfg(feature = "foundry")]
            if !skoba_variants_queued
                && sim_core::blast::foundry::kind_of(template)
                    == Some(RangeUnitKind::SkobaDrone)
            {
                skoba_variants_queued = true;
                for form in 0..=2u8 {
                    let Some(variant_tpl) = sim_core::blast::foundry::skoba_template(form) else {
                        continue;
                    };
                    if !templates.insert(std::sync::Arc::as_ptr(variant_tpl)) {
                        continue;
                    }
                    if let Some(vpack) = render::model::polygon::bound(variant_tpl) {
                        if vpack.is_pbr() {
                            ids.push(vpack.catalog_index());
                        }
                    }
                }
            }
        }
        Self::start(ids)
    }

    fn start(ids: impl IntoIterator<Item = u8>) -> Self {
        let mut batches = [Vec::new(), Vec::new()];
        for (i, id) in ids.into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().enumerate() {
            if let Some(tex) = atlas_textures(id) {
                batches[i & 1].push((id, tex));
            }
        }
        Self(batches.into_iter().filter(|batch| !batch.is_empty()).enumerate().filter_map(|(i, batch)| {
            std::thread::Builder::new().name("scene-pbr".into()).spawn(move || {
                let maps = batch.into_iter()
                    .filter_map(|(id, tex)| Some((id, PreparedMaps::decode(tex)?)))
                    .collect();
                // Load HFX1 v1 (or procedural fallback) once on worker 0 before the first hit.
                (maps, (i == 0).then(vpak::load_hero_fx_compressed))
            }).ok()
        }).collect())
    }

    pub fn finish(&mut self, bank: &mut PbrMaterialBank, images: &mut Assets<Image>, materials: &mut Assets<StandardMaterial>) {
        // Keep a failed spawn/decode out of the cache so the normal synchronous
        // resolution path can retry. A missing slot must not poison the bank.
        for worker in self.0.drain(..) {
            let (packs, hero_fx) = worker.join().unwrap_or_default();
            if let Some(mut hfx) = hero_fx {
                hfx.expand_if_needed(bank.hardware_bc);
                let HeroFxSet {
                    cut_albedo,
                    cut_normal,
                    cut_orm,
                    cut_rim,
                    shield_albedo,
                    shield_emissive,
                    ..
                } = hfx;
                bank.cut.get_or_insert_with(|| {
                    CutMaterials::build(
                        (cut_albedo, cut_normal, cut_orm, cut_rim),
                        images,
                        materials,
                    )
                });
                bank.pending_shield
                    .get_or_insert((shield_albedo, shield_emissive));
            }
            for (id, maps) in packs {
                let Some(tex) = atlas_textures(id) else { continue };
                let hardware_bc = bank.hardware_bc;
                bank.get_or_insert_with(id, PbrState::Powered, || {
                    PbrMaterialBank::publish(tex, maps, images, materials, hardware_bc)
                });
            }
        }
        // Explicit Studio imports must never silently lose their PBR shell.
        // Cache hits cost one lookup. Failed workers get the normal synchronous
        // retry before releasing compressed maps. Do not emit a fake draw trace.
        for slot in render::model::polygon::studio_set::installed() {
            if bank.material(slot.index(), PbrState::Powered, images, materials).is_none() {
                eprintln!(
                    "--studio-models: failed to decode PBR maps for {}/{}/{}",
                    slot.id, slot.variant, slot.scale
                );
                std::process::exit(2);
            }
        }
        #[cfg(feature = "foundry")]
        {
            let _ = render::model::polygon::foundry::release_staged_pbr_ktx2();
        }
    }
}

/// Bundled optional PBR material resources so systems stay well below Bevy's
/// 16-param tuple limit and headless unit tests without `Assets<Image>` still work.
#[derive(bevy::ecs::system::SystemParam)]
pub struct PbrAccess<'w> {
    pub bank: Option<ResMut<'w, PbrMaterialBank>>,
    pub images: Option<ResMut<'w, Assets<Image>>>,
    pub materials: Option<ResMut<'w, Assets<StandardMaterial>>>,
}

impl PbrAccess<'_> {
    pub fn surface(&mut self, surface: Surface, state: PbrState, heat: Option<usize>) -> Option<Handle<StandardMaterial>> {
        self.bank.as_deref_mut()?.surface_at(
            surface, state, heat, self.images.as_deref_mut()?, self.materials.as_deref_mut()?,
        )
    }

    pub fn burned_for(&self, handle: &Handle<StandardMaterial>) -> Option<Handle<StandardMaterial>> {
        self.bank.as_deref()?.burned_for(handle)
    }
}

impl PbrMaterialBank {
    #[cfg(test)]
    pub fn surface(&mut self, surface: Surface, state: PbrState, images: &mut Assets<Image>,
                   materials: &mut Assets<StandardMaterial>) -> Option<Handle<StandardMaterial>> {
        self.surface_at(surface, state, None, images, materials)
    }

    pub fn cooling(&self, current: &Handle<StandardMaterial>, heat: Option<usize>) -> Option<Handle<StandardMaterial>> {
        let cut = self.cut.as_ref()?;
        if !cut.hot.contains(current) && *current != cut.cold.clean {
            return None;
        }
        let next = heat.map_or(&cut.cold.clean, |i| &cut.hot[i]);
        (next != current).then(|| next.clone())
    }

    pub fn surface_at(&mut self, surface: Surface, state: PbrState, heat: Option<usize>, images: &mut Assets<Image>,
                   materials: &mut Assets<StandardMaterial>) -> Option<Handle<StandardMaterial>> {
        let handle = match surface {
            Surface::Finish(_) => None,
            Surface::Shell(id) => self.material(id, state, images, materials),
            Surface::Energy(_) => Some(self.energy_material(state, images, materials)),
            Surface::Cut => {
                if self.cut.is_none() {
                    let HeroFxSet {
                        cut_albedo,
                        cut_normal,
                        cut_orm,
                        cut_rim,
                        shield_albedo,
                        shield_emissive,
                        ..
                    } = vpak::load_hero_fx(self.hardware_bc);
                    self.cut = Some(CutMaterials::build(
                        (cut_albedo, cut_normal, cut_orm, cut_rim),
                        images,
                        materials,
                    ));
                    if self.energy.is_none() {
                        self.pending_shield
                            .get_or_insert((shield_albedo, shield_emissive));
                    }
                }
                let variants = self.cut.as_ref().unwrap();
                Some(match heat {
                    Some(i) if state != PbrState::Burned => variants.hot[i].clone(),
                    _ => variants.cold.select(state),
                })
            }
        }?;
        // Opt-in native capture evidence. Inspect the selected asset, including
        // its emission texture, only after successful VXM2 resolution.
        static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *TRACE.get_or_init(|| std::env::var_os("RTS_VOX_PBR_TRACE").is_some()) {
            // Diagnostics must never turn a valid handle into a Plate fallback.
            let lit = materials.get(&handle).is_some_and(|mat|
                mat.emissive_texture.is_some() && mat.emissive != LinearRgba::BLACK);
            match surface {
                Surface::Shell(id) => eprintln!("STUDIO shell state={state:?} lit={lit} pack={id}"),
                Surface::Energy(id) => eprintln!("STUDIO energy state={state:?} lit={lit} pack={id}"),
                Surface::Cut => eprintln!("STUDIO pbr_cut state={state:?} lit={lit}"),
                Surface::Finish(_) => unreachable!(),
            }
        }
        Some(handle)
    }

    fn energy_material(
        &mut self,
        state: PbrState,
        images: &mut Assets<Image>,
        materials: &mut Assets<StandardMaterial>,
    ) -> Handle<StandardMaterial> {
        let hardware_bc = self.hardware_bc;
        let pending = self.pending_shield.take();
        let variants = self.energy.get_or_insert_with(|| {
            let pair = pending.unwrap_or_else(|| {
                let hfx = vpak::load_hero_fx(hardware_bc);
                (hfx.shield_albedo, hfx.shield_emissive)
            });
            build_energy_variants(pair, images, materials)
        });
        variants.select(state)
    }

    fn get_or_insert_with(
        &mut self,
        pack_index: u8,
        state: PbrState,
        build: impl FnOnce() -> Option<Variants>,
    ) -> Option<Handle<StandardMaterial>> {
        let entry = self.entries.entry(pack_index).or_insert_with(build);
        entry
            .as_ref()
            .map(|v| v.select(state))
    }

    pub fn burned_for(&self, handle: &Handle<StandardMaterial>) -> Option<Handle<StandardMaterial>> {
        if let Some(cut) = &self.cut {
            if cut.hot.contains(handle) { return Some(cut.cold.burned.clone()); }
        }
        self.entries
            .values()
            .flatten()
            .chain(self.cut.iter().map(|cut| &cut.cold))
            .chain(self.energy.iter())
            .find(|v| &v.clean == handle || &v.unpowered == handle)
            .map(|v| v.burned.clone())
    }

    #[cfg(test)]
    pub fn insert_variants(
        &mut self,
        pack_index: u8,
        clean: Handle<StandardMaterial>,
        unpowered: Handle<StandardMaterial>,
        burned: Handle<StandardMaterial>,
    ) {
        self.entries.insert(pack_index, Some(Variants { clean, unpowered, burned }));
    }

    fn material(
        &mut self,
        pack_index: u8,
        state: PbrState,
        images: &mut Assets<Image>,
        materials: &mut Assets<StandardMaterial>,
    ) -> Option<Handle<StandardMaterial>> {
        let hardware_bc = self.hardware_bc;
        self.get_or_insert_with(pack_index, state, || {
            let tex = atlas_textures(pack_index)?;
            Self::publish(tex, PreparedMaps::decode(tex)?, images, materials, hardware_bc)
        })
    }

    #[cfg(test)]
    fn build_variants(
        tex: &render::model::polygon::pbr_mesh::PbrTextures,
        images: &mut Assets<Image>,
        materials: &mut Assets<StandardMaterial>,
    ) -> Option<Variants> {
        Self::publish(tex, PreparedMaps::decode(tex)?, images, materials, false)
    }

    fn publish(
        tex: &render::model::polygon::pbr_mesh::PbrTextures,
        mut prepared: PreparedMaps,
        images: &mut Assets<Image>,
        materials: &mut Assets<StandardMaterial>,
        hardware_bc: bool,
    ) -> Option<Variants> {
        if tex.burned_orm.is_some() && !hardware_bc {
            use render::model::vpak::expand_bc_software_capped;
            expand_bc_software_capped(&mut prepared.albedo);
            for map in [&mut prepared.normal, &mut prepared.orm, &mut prepared.burned_orm].into_iter().flatten() {
                expand_bc_software_capped(map);
            }
        }
        let albedo = images.add(prepared.albedo);
        let normal = prepared.normal.map(|img| images.add(img));
        let orm = prepared.orm.map(|img| images.add(img));
        let burned_orm = prepared.burned_orm.map(|img| images.add(img));
        let emissive_tex = prepared.emissive.map(|img| images.add(img));
        let peak = if emissive_tex.is_some() {
            tex.emissive_strength
        } else {
            0.0
        };
        let live = StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(albedo),
            metallic: tex.metallic_scale,
            perceptual_roughness: tex.roughness_scale,
            metallic_roughness_texture: orm.clone(),
            occlusion_texture: orm,
            normal_map_texture: normal,
            emissive: LinearRgba::rgb(peak, peak, peak),
            emissive_texture: emissive_tex,
            ..default()
        };
        let mut charred = live.clone();
        charred.emissive = LinearRgba::BLACK;
        charred.emissive_texture = None;
        let unpowered = materials.add(charred.clone());
        charred.base_color = Color::linear_rgb(0.58, 0.53, 0.49);
        if let Some(burned_orm) = burned_orm {
            charred.metallic_roughness_texture = Some(burned_orm.clone());
            charred.occlusion_texture = Some(burned_orm);
            charred.perceptual_roughness = 1.0;
            charred.metallic = tex.metallic_scale.clamp(0.0, 1.0);
        } else {
            charred.perceptual_roughness = 0.85;
            charred.metallic = (tex.metallic_scale * 0.45).clamp(0.0, 1.0);
        }
        let burned = materials.add(charred);
        let clean = materials.add(live);
        Some(Variants { clean, unpowered, burned })
    }
}

impl Atlas {
    pub fn from_materials(
        images: &mut Assets<Image>,
        materials: &mut Assets<StandardMaterial>,
        bank: &[Handle<StandardMaterial>; look::FINISHES],
    ) -> Self {
        let sources = bank.each_ref().map(|h| materials.get(h).unwrap());
        let build = |channel: fn(&StandardMaterial) -> Option<&Handle<Image>>, slot: Channel| {
            let tiles = sources.map(|m| images.get(channel(m).unwrap()).unwrap());
            let pixels = tiles.map(|t| t.data.as_deref().unwrap());
            atlas_image(join(&pixels, slot), matches!(slot, Channel::Colour))
        };
        let colour = build(|m| m.base_color_texture.as_ref(), Channel::Colour);
        let props = build(|m| m.metallic_roughness_texture.as_ref(), Channel::Props);
        let normal = build(|m| m.normal_map_texture.as_ref(), Channel::Normal);
        // Use the same UVs with one texel per finish and no interpolation.
        let glows = look::FINISH_ALL.map(look::finish_glow);
        let peak = glows.iter().flatten().copied().fold(1_f32, f32::max);
        let mut rgba = vec![0u8; SIDE * COLUMNS * 4];
        for (i, g) in glows.into_iter().enumerate() {
            let at = (i / SIDE * COLUMNS + i % SIDE) * 4;
            let c = &mut rgba[at..at + 4];
            c[..3].copy_from_slice(&g.map(|v| (v / peak * 255.).round() as u8));
            c[3] = 255;
        }
        let mut glow = atlas_image(
            look::Tile {
                size: SIDE as u32,
                mips: 1,
                rgba,
            },
            false,
        );
        glow.sampler = bevy::image::ImageSampler::nearest();
        let props = images.add(props);
        let live = StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: Some(images.add(colour)),
            metallic: 1.,
            perceptual_roughness: 1.,
            metallic_roughness_texture: Some(props.clone()),
            occlusion_texture: Some(props),
            normal_map_texture: Some(images.add(normal)),
            emissive: LinearRgba::rgb(peak, peak, peak),
            emissive_texture: Some(images.add(glow)),
            ..default()
        };
        let burned = materials.add(wreck::cool(live.clone()));
        let clean = materials.add(live);
        Self { clean, burned }
    }
}

// The last (16th) tile carries four ceramic patterns, sharing the same
// draw and mip chain as the other fifteen finishes. Packed offline as
// luminance (sRGB), tangent normal X, Y, one triplet per mip texel.
const CERAMIC: &[u8; WIDTH * WIDTH * 4 - 1] =
    include_bytes!("../../../../../data/asset-studio/foundry/ceramic.tile");

#[derive(Clone, Copy)]
enum Channel {
    Colour,
    Normal,
    Props,
}

impl Channel {
    fn panel(self, texel: &[u8]) -> [u8; 4] {
        let c = texel[0];
        let (x, y) = (texel[texel.len() - 2], texel[texel.len() - 1]);
        match self {
            Self::Colour if texel.len() == 5 => [c, texel[1], texel[2], 255],
            Self::Colour => [c, c, c, 255],
            Self::Normal => {
                let v = Vec2::new(f32::from(x), f32::from(y)) / 127.5 - Vec2::ONE;
                let nz = (1. - v.length_squared()).max(0.).sqrt();
                [x, y, (127.5 * (1. + nz)).round() as u8, 255]
            }
            Self::Props => [255, 104, 108, 255],
        }
    }
}

// Stopping the atlas at 7×4 gives each finish its own last mip. Building the
// mips first is essential: downsampling the finished sheet mixes neighbours.
fn join(tiles: &[&[u8]; look::FINISHES], slot: Channel) -> look::Tile {
    let source = look::TILE as usize;
    const { assert!(look::FINISHES + 1 == SIDE * SIDE && WIDTH <= look::TILE as usize) };
    let mut panel_start = 0;
    let mut mip_offset = 0;
    let mut offset = 0;
    let mut w = source;
    while w > WIDTH {
        offset += 4 * w * w;
        w /= 2;
    }
    let mut rgba = Vec::with_capacity(SIDE * COLUMNS * PIXELS * 4);
    let mut mips = 0;
    while w > 0 {
        for y in 0..SIDE {
            for row in 0..w {
                let start = offset + row * w * 4;
                for x in 0..SIDE {
                    if let Some(tile) = tiles.get(y * SIDE + x) {
                        rgba.extend_from_slice(&tile[start..start + 4 * w]);
                    } else {
                        let end = panel_start + 3 * w;
                        for pixel in CERAMIC[panel_start..end].chunks_exact(3) {
                            rgba.extend_from_slice(&slot.panel(pixel));
                        }
                        panel_start = end;
                    }
                }
                for x in 0..COLUMNS - SIDE {
                    let tile = if x < 2 { y * 2 + x } else { 8 + y % 2 };
                    let i = tile * PIXELS + mip_offset + row * w;
                    for p in LIVERY[5 * i..5 * (i + w)].chunks_exact(5) {
                        rgba.extend_from_slice(&slot.panel(p));
                    }
                }
            }
        }
        mip_offset += w * w;
        offset += w * w * 4;
        w /= 2;
        mips += 1;
    }
    debug_assert_eq!(panel_start, CERAMIC.len());
    look::Tile {
        size: (WIDTH * SIDE) as u32,
        mips,
        rgba,
    }
}

/// The per-finish streams already know the final size. Reserve once so an
/// impact does not repeatedly grow six large buffers.
pub fn buffer<'a>(parts: impl Iterator<Item = &'a MeshBuf>) -> MeshBuf {
    let (verts, indices) = parts.fold((0, 0), |(v, i), b| (v + b.pos.len(), i + b.idx.len()));
    MeshBuf {
        pos: Vec::with_capacity(verts),
        nrm: Vec::with_capacity(verts),
        uv: Vec::with_capacity(verts),
        tan: Vec::with_capacity(verts),
        col: Vec::with_capacity(verts),
        idx: Vec::with_capacity(indices),
        ..default()
    }
}

/// Append vertex streams without rebuilding any triangles or recalculating UVs.
pub fn append(dst: &mut MeshBuf, src: &mut MeshBuf) {
    let offset = dst.pos.len() as u32;
    dst.pos.append(&mut src.pos);
    dst.nrm.append(&mut src.nrm);
    dst.uv.append(&mut src.uv);
    dst.tan.append(&mut src.tan);
    dst.col.append(&mut src.col);
    dst.idx.extend(src.idx.drain(..).map(|k| k + offset));
}

pub fn into_mesh(mut b: MeshBuf) -> Mesh {
    for uv in &mut b.uv {
        uv[0] *= SIDE as f32 / COLUMNS as f32;
    }
    into_pbr_mesh(b)
}

/// Build a Bevy `Mesh` preserving authored 0..1 UVs (for `VXM2` PBR models).
pub fn into_pbr_mesh(b: MeshBuf) -> Mesh {
    // The optional ray scene can encounter this surface long after its
    // initial upload. Only retain triangle data when a consumer needs it.
    let usage = if render::gas::water_rays::requested() {
        RenderAssetUsages::default()
    } else {
        RenderAssetUsages::RENDER_WORLD
    };
    Mesh::new(
        PrimitiveTopology::TriangleList,
        usage,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, b.pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, b.nrm)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, b.col)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, b.uv)
    .with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, b.tan)
    .with_inserted_indices(Indices::U32(b.idx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn armor_ext_fragment_switches_without_duplicate_draws_and_reuses_grain() {
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<Assets<Armor>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<PbrMaterialBank>()
            .add_systems(Last, sync_armor);
        let mut bases = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
        let [live, off, burned, diagnostic] = std::array::from_fn(|_| bases.add(StandardMaterial::default()));
        app.world_mut().resource_mut::<PbrMaterialBank>()
            .insert_variants(1, live.clone(), off.clone(), burned.clone());
        let id = app.world_mut().spawn((fragments::Surface, MeshMaterial3d(live.clone()))).id();
        for (expected, is_burned) in [
            (live, false),
            (off, false),
            (diagnostic.clone(), false),
            (burned, true),
        ] {
            app.world_mut().entity_mut(id).insert(MeshMaterial3d(expected.clone()));
            app.update();
            let entity = app.world().entity(id);
            if expected == diagnostic {
                assert!(!entity.contains::<MeshMaterial3d<Armor>>());
                assert!(!entity.contains::<ShellBase>());
                assert_eq!(entity.get::<Standard>().unwrap().0, expected);
            } else {
                assert!(!entity.contains::<Standard>());
                assert_eq!(entity.get::<ShellBase>().unwrap().0.0, expected);
                let armor_h = &entity.get::<MeshMaterial3d<Armor>>().unwrap().0;
                let params = app
                    .world()
                    .resource::<Assets<Armor>>()
                    .get(armor_h)
                    .unwrap()
                    .extension
                    .params;
                assert_eq!(params.x, if is_burned { 0.0 } else { 1.0 });
                assert_eq!(params.y, 0.0);
                assert_eq!(params.z, if is_burned { 1.0 } else { 0.0 });
            }
        }
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 3);
        // 1 shared micro-grain image + 4 shared Faction PBR Bank textures (albedo, normal, orm, grime).
        assert_eq!(app.world().resource::<Assets<Image>>().len(), 5);
    }

    #[test]
    fn new_shells_and_shared_buffer_publish_together_at_boot_resize_and_recovery() {
        use bevy::asset::{AssetEvent, AssetEventSystems};
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{DEFAULT_KINEMATICS_CAPACITY, UNIT_STRIDE, UNIT_TAG_BASE};

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .add_systems(PostUpdate, prepare_shell_changes.before(AssetEventSystems))
            .add_systems(Last, sync_armor);
        let [clean, off, wreck, shield, faded, spent] = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| mats.add(StandardMaterial::default()))
        };
        {
            let mut bank = app.world_mut().resource_mut::<PbrMaterialBank>();
            bank.insert_variants(1, clean.clone(), off, wreck.clone());
            bank.energy = Some(Variants { clean: shield.clone(), unpowered: faded, burned: spent });
        }
        let spawn = |app: &mut App, index, h: Handle<StandardMaterial>| app.world_mut().spawn((
            Witness(index, Transform::IDENTITY, None, false),
            MeshMaterial3d(h),
        )).id();
        let binding = |app: &App, id: Entity| {
            let h = &app.world().get::<MeshMaterial3d<Armor>>(id).unwrap().0;
            let mat = app.world().resource::<Assets<Armor>>().get(h).unwrap();
            (h.id(), mat.extension.kinematics.id())
        };
        let mut mats = app.world().resource::<Messages<AssetEvent<Armor>>>().get_cursor_current();
        let mut bufs = app.world().resource::<Messages<AssetEvent<ShaderBuffer>>>().get_cursor_current();
        let mut new_buffers = |app: &App| {
            bufs.read(app.world().resource::<Messages<AssetEvent<ShaderBuffer>>>())
                .filter_map(|e| match e { AssetEvent::Added { id } => Some(*id), _ => None })
                .collect::<Vec<_>>()
        };
        let hull = spawn(&mut app, 0, clean);
        let energy = spawn(&mut app, 0, shield);
        app.update();
        let (a, first) = binding(&app, hull);
        let (b, shared) = binding(&app, energy);
        assert_ne!(a, b);
        assert_eq!(first, shared);
        assert_eq!(new_buffers(&app), [first]);
        let added = mats.read(app.world().resource::<Messages<AssetEvent<Armor>>>())
            .filter_map(|e| match e { AssetEvent::Added { id } => Some(*id), _ => None })
            .collect::<Vec<_>>();
        assert_eq!(added.len(), 2);
        assert!(added.contains(&a) && added.contains(&b));

        // A previously unseen material lands on the growth frame.
        let uid = (DEFAULT_KINEMATICS_CAPACITY - UNIT_TAG_BASE as usize) / UNIT_STRIDE as usize;
        let dead = spawn(&mut app, uid, wreck);
        app.update();
        let (c, grown) = binding(&app, dead);
        assert_ne!(grown, first);
        assert_eq!(new_buffers(&app), [grown]);
        assert_eq!(binding(&app, hull), (a, grown));
        assert_eq!(binding(&app, energy), (b, grown));
        let changes = mats.read(app.world().resource::<Messages<AssetEvent<Armor>>>())
            .copied().collect::<Vec<_>>();
        assert!(changes.iter().any(|e| matches!(e, AssetEvent::Added { id } if *id == c)));
        for old in [a, b] {
            assert!(changes.iter().any(|e| matches!(e, AssetEvent::Modified { id } if *id == old)));
        }

        // Recreate a lost asset even if no entity changes its material.
        assert!(app.world_mut().resource_mut::<Assets<ShaderBuffer>>().remove(grown).is_some());
        app.update();
        let (same, restored) = binding(&app, dead);
        assert_eq!(same, c);
        assert_ne!(restored, grown);
        assert_eq!(new_buffers(&app), [restored]);
        assert_eq!(binding(&app, hull), (a, restored));
        assert_eq!(binding(&app, energy), (b, restored));
        app.update();
        assert!(new_buffers(&app).is_empty());
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 3);
    }

    #[test]
    fn first_wreck_has_a_material_event_in_the_same_frame_without_unused_variants() {
        use bevy::asset::{AssetEvent, AssetEventSystems};
        use bevy::render::storage::ShaderBuffer;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .add_systems(PostUpdate, prepare_shell_changes.before(AssetEventSystems))
            .add_systems(Last, sync_armor);
        let [clean, off, dead] = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| mats.add(StandardMaterial::default()))
        };
        app.world_mut().resource_mut::<PbrMaterialBank>()
            .insert_variants(1, clean.clone(), off, dead.clone());
        let spawn = |app: &mut App, index| app.world_mut().spawn((
            Witness(index, Transform::IDENTITY, None, false),
            MeshMaterial3d(clean.clone()),
        )).id();
        let one = spawn(&mut app, 0);
        let two = spawn(&mut app, 1);
        app.update();
        app.update();
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 1);
        let events = |app: &App| app.world().resource::<Messages<AssetEvent<Armor>>>().get_cursor_current();
        let mut seen = events(&app);
        let kill = |app: &mut App, id: Entity| {
            app.world_mut().entity_mut(id).get_mut::<ShellBase>().unwrap().0.0 = dead.clone();
            app.update();
            app.world().get::<MeshMaterial3d<Armor>>(id).unwrap().0.id()
        };
        let burned = kill(&mut app, one);
        assert!(seen.read(app.world().resource::<Messages<AssetEvent<Armor>>>())
            .any(|e| matches!(e, AssetEvent::Added { id } if *id == burned)));
        assert_eq!(kill(&mut app, two), burned);
        assert!(!seen.read(app.world().resource::<Messages<AssetEvent<Armor>>>())
            .any(|e| matches!(e, AssetEvent::Added { .. })));
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 2);
    }

    #[test]
    fn sync_armor_wraps_vxm1_atlas_with_layered_faction_pbr_and_restores_diagnostics() {
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<Assets<Armor>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<PbrMaterialBank>()
            .add_systems(Last, sync_armor);

        let faction = {
            let mut imgs = app.world_mut().resource_mut::<Assets<Image>>();
            FactionPbrHandles::fallback(&mut imgs)
        };
        app.insert_resource(faction);

        let [clean, burned, diagnostic] = {
            let mut bases = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| bases.add(StandardMaterial::default()))
        };
        app.insert_resource(Atlas {
            clean: clean.clone(),
            burned: burned.clone(),
        });

        let id = app
            .world_mut()
            .spawn((fragments::Surface, MeshMaterial3d(clean.clone())))
            .id();
        app.update();
        let clean_armor = {
            let e = app.world().entity(id);
            assert!(!e.contains::<Standard>());
            assert_eq!(e.get::<ShellBase>().unwrap().0.0, clean);
            e.get::<MeshMaterial3d<Armor>>().unwrap().0.clone()
        };
        let clean_ext = &app.world().resource::<Assets<Armor>>().get(&clean_armor).unwrap().extension;
        assert_eq!(clean_ext.params.x, 1.0); // cavity enabled
        assert_eq!(clean_ext.params.y, 1.0); // layered_mode = VXM1
        assert_eq!(clean_ext.params.z, 0.0); // live
        assert!((clean_ext.params.w - render::model::armor_ext::DEFAULT_DETAIL_SCALE).abs() < 1e-6);

        // Switch to burned VXM1 Atlas -> layered_mode = 1.0, burned_mode = 1.0, cavity = 0.0.
        app.world_mut().entity_mut(id).insert(MeshMaterial3d(burned.clone()));
        app.update();
        let burned_armor = {
            let e = app.world().entity(id);
            assert!(!e.contains::<Standard>());
            assert_eq!(e.get::<ShellBase>().unwrap().0.0, burned);
            e.get::<MeshMaterial3d<Armor>>().unwrap().0.clone()
        };
        let burned_ext = &app.world().resource::<Assets<Armor>>().get(&burned_armor).unwrap().extension;
        assert_eq!(burned_ext.params.x, 0.0);
        assert_eq!(burned_ext.params.y, 1.0);
        assert_eq!(burned_ext.params.z, 1.0);

        // Switch to diagnostic / F3 / Plate fallback -> cleanly restores StandardMaterial!
        app.world_mut().entity_mut(id).insert(MeshMaterial3d(diagnostic.clone()));
        app.update();
        let e = app.world().entity(id);
        assert!(!e.contains::<MeshMaterial3d<Armor>>());
        assert!(!e.contains::<ShellBase>());
        assert_eq!(e.get::<Standard>().unwrap().0, diagnostic);
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 2);
        assert_eq!(app.world().resource::<Assets<Image>>().len(), 5);
    }

    #[test]
    fn final_texel_of_each_painted_panel_comes_from_its_own_mip_pyramid() {
        let w = look::TILE as usize;
        let zeros = vec![0; ((4 * w * w - 1) / 3) * 4];
        let t = join(&[zeros.as_slice(); look::FINISHES], Channel::Colour);
        assert_eq!(t.size, (SIDE * WIDTH) as u32);
        assert_eq!(t.rgba.len(), PIXELS * SIDE * COLUMNS * 4);
        let last = &t.rgba[t.rgba.len() - SIDE * COLUMNS * 4..];
        for index in 0..10 {
            let (x, y) = if index < 8 {
                (SIDE + index % 2, index / 2)
            } else {
                (SIDE + 2, index - 8)
            };
            let source = ((index + 1) * PIXELS - 1) * 5;
            let at = (y * COLUMNS + x) * 4;
            assert_eq!(last[at..at + 3], LIVERY[source..source + 3]);
        }
    }

    #[test]
    fn atlas_wires_shared_orm_occlusion_and_preserves_cavity_ao() {
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let bank = render::unit_surface::materials_of(look::Look::Diorama, &mut images, &mut materials);
        let atlas = Atlas::from_materials(&mut images, &mut materials, &bank);
        let clean = materials.get(&atlas.clean).unwrap();
        assert!(clean.occlusion_texture.is_some());
        assert_eq!(clean.occlusion_texture, clean.metallic_roughness_texture);
        let burned = materials.get(&atlas.burned).unwrap();
        assert_eq!(burned.occlusion_texture, clean.occlusion_texture);
        let orm = images.get(clean.occlusion_texture.as_ref().unwrap()).unwrap();
        let data = orm.data.as_deref().unwrap();
        // Top-left Plate tile (256x256 within 7x4 atlas) must carry real micro-AO cavities.
        let mut min_r = 255u8;
        let stride = WIDTH * COLUMNS * 4;
        for y in 0..WIDTH {
            for x in 0..WIDTH {
                min_r = min_r.min(data[y * stride + x * 4]);
            }
        }
        assert!(min_r < 200, "atlas Plate ORM missing micro-AO cavities: min_r={min_r}");
    }

    #[test]
    fn pbr_material_bank_decodes_qoi_and_wires_pbr_bloom_and_burned() {
        use render::model::polygon::pbr_mesh::PbrTextures;
        use render::model::polygon::qoi;
        // Minimal valid 16x16 QOI via simple RUN encoding (62*4 + 8 = 256 pixels)
        let make_solid_qoi = |rgba: [u8; 4]| -> Box<[u8]> {
            let mut out = Vec::new();
            out.extend_from_slice(b"qoif");
            out.extend_from_slice(&16u32.to_be_bytes());
            out.extend_from_slice(&16u32.to_be_bytes());
            out.push(4);
            out.push(0);
            out.push(0xFF);
            out.extend_from_slice(&rgba);
            // Remaining 255 pixels: 4 runs of 62 (248) + 1 run of 7 = 255
            for _ in 0..4 {
                out.push(0xC0 | 61);
            }
            out.push(0xC0 | 6);
            out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
            assert!(qoi::decode(&out).is_some());
            out.into_boxed_slice()
        };
        let tex = PbrTextures {
            burned_orm: None,
            albedo: make_solid_qoi([140, 155, 175, 255]),
            normal: Some(make_solid_qoi([128, 128, 255, 255])),
            orm: Some(make_solid_qoi([210, 95, 200, 255])),
            emissive_qoi: Some(make_solid_qoi([0, 220, 255, 255])),
            emissive_strength: 5.0,
            roughness_scale: 1.0,
            metallic_scale: 1.0,
        };
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let Variants { clean: clean_h, unpowered, burned: burned_h } =
            PbrMaterialBank::build_variants(&tex, &mut images, &mut materials).expect("build variants");
        let clean = materials.get(&clean_h).unwrap();
        assert!(clean.base_color_texture.is_some());
        assert!(clean.normal_map_texture.is_some());
        assert!(clean.metallic_roughness_texture.is_some());
        assert_eq!(clean.occlusion_texture, clean.metallic_roughness_texture);
        assert!(clean.emissive_texture.is_some());
        assert!((clean.emissive.red - 5.0).abs() < 1e-4);

        let detached = materials.get(&unpowered).unwrap();
        assert_eq!(detached.base_color, clean.base_color);
        assert_eq!(detached.base_color_texture, clean.base_color_texture);
        assert_eq!(detached.normal_map_texture, clean.normal_map_texture);
        assert_eq!(detached.metallic_roughness_texture, clean.metallic_roughness_texture);
        assert_eq!(detached.occlusion_texture, clean.occlusion_texture);
        assert_eq!(detached.perceptual_roughness, clean.perceptual_roughness);
        assert_eq!(detached.metallic, clean.metallic);
        assert_eq!(detached.emissive, LinearRgba::BLACK);
        assert!(detached.emissive_texture.is_none());
        let burned = materials.get(&burned_h).unwrap();
        assert_ne!(burned.base_color, detached.base_color);
        assert!(burned.emissive_texture.is_none());
        assert_eq!(burned.emissive, LinearRgba::BLACK);
        assert!(burned.metallic_roughness_texture.is_some());
        assert!(burned.normal_map_texture.is_some());
        assert_ne!(
            burned.metallic_roughness_texture, clean.metallic_roughness_texture,
            "burned material must use dedicated matte burned ORM texture"
        );
        assert_eq!(burned.occlusion_texture, burned.metallic_roughness_texture);

        // R7: Verify burned ORM has G >= 200 (matte) and B == 200/2 == 100 (dulled metal).
        let burned_orm_img = images
            .get(burned.metallic_roughness_texture.as_ref().unwrap())
            .unwrap();
        assert_eq!(burned_orm_img.texture_descriptor.size.width, 8);
        assert_eq!(burned_orm_img.texture_descriptor.mip_level_count, 4);
        let burned_orm_data = burned_orm_img.data.as_deref().unwrap();
        for px in burned_orm_data.chunks_exact(4) {
            assert_eq!(px[0], 210, "AO channel preserved");
            assert!(px[1] >= 200, "burned ORM roughness G must be >= 200, got {}", px[1]);
            assert_eq!(px[2], 100, "burned ORM metallic B must be halved");
        }

        // R7: Without ORM texture, burned material falls back to matte perceptual_roughness=0.85.
        let mut tex_no_orm = PbrTextures {
            burned_orm: None,
            albedo: make_solid_qoi([140, 155, 175, 255]),
            normal: None,
            orm: None,
            emissive_qoi: None,
            emissive_strength: 0.0,
            roughness_scale: 0.3,
            metallic_scale: 0.8,
        };
        let Variants { burned: burned_no_orm_h, .. } =
            PbrMaterialBank::build_variants(&tex_no_orm, &mut images, &mut materials).unwrap();
        let burned_no_orm = materials.get(&burned_no_orm_h).unwrap();
        assert!((burned_no_orm.perceptual_roughness - 0.85).abs() < 1e-6);
        assert!((burned_no_orm.metallic - 0.36).abs() < 1e-6);

        // R4: Failed decode is cached as None and never re-invoked on subsequent requests.
        tex_no_orm.normal = Some(b"corrupt".to_vec().into());
        let before = images.len();
        assert!(PbrMaterialBank::build_variants(&tex_no_orm, &mut images, &mut materials).is_none());
        assert_eq!(images.len(), before, "failed optional map published partial assets");
        tex_no_orm.albedo = b"corrupt".to_vec().into_boxed_slice();
        let mut bank = PbrMaterialBank::default();
        let mut attempts = 0usize;
        for _ in 0..3 {
            let res = bank.get_or_insert_with(77, PbrState::Powered, || {
                attempts += 1;
                PbrMaterialBank::build_variants(&tex_no_orm, &mut images, &mut materials)
            });
            assert!(res.is_none());
        }
        assert_eq!(attempts, 1, "failed PBR decode must be cached and not retried");

        // R7: burned_for maps clean PBR handle -> burned PBR handle immediately.
        bank.insert_variants(88, clean_h.clone(), unpowered.clone(), burned_h.clone());
        assert_eq!(bank.burned_for(&unpowered), Some(burned_h.clone()));
        assert_eq!(bank.burned_for(&clean_h), Some(burned_h.clone()));
        assert_eq!(bank.burned_for(&burned_h), None);
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn fleet_materials_load_once_per_pack_without_studio_or_atlas() {
        use modding::range::RangeUnitKind;
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let mut bank = PbrMaterialBank::default();
        StudioMaps::start(None).finish(&mut bank, &mut images, &mut materials);
        assert!(bank.entries.is_empty() && images.is_empty());
        let pbr_kinds: Vec<_> = RangeUnitKind::ALL
            .into_iter()
            .filter(|&kind| {
                sim_core::blast::foundry::template(kind)
                    .and_then(render::model::polygon::bound)
                    .is_some_and(|pack| pack.is_pbr())
            })
            .collect();
        for kind in RangeUnitKind::ALL.into_iter().filter(|k| k.fleet_tank()) {
            assert!(
                pbr_kinds.contains(&kind),
                "fleet hero {kind:?} must remain a VXM2 PBR pack"
            );
        }
        let packs: Vec<_> = pbr_kinds
            .iter()
            .map(|&kind| {
                let template = sim_core::blast::foundry::template(kind).unwrap();
                render::model::polygon::bound(template).unwrap().catalog_index()
            })
            .collect();
        let n = packs.len();
        bank.hardware_bc = true;
        let mut warm = StudioMaps::start(packs.iter().chain(&packs).copied());
        assert_eq!(warm.0.len(), 2);
        warm.finish(&mut bank, &mut images, &mut materials);
        assert_eq!(bank.entries.len(), n);
        for kind in pbr_kinds {
            let template = sim_core::blast::foundry::template(kind).unwrap();
            let pack = render::model::polygon::bound(template).unwrap();
            let shell = Surface::Shell(pack.catalog_index());
            let live = bank.surface(shell, PbrState::Powered, &mut images, &mut materials).unwrap();
            let count = images.len();
            let cold = bank.surface(shell, PbrState::Unpowered, &mut images, &mut materials).unwrap();
            let dead = bank.surface(shell, PbrState::Burned, &mut images, &mut materials).unwrap();
            assert_eq!(bank.burned_for(&live), Some(dead.clone()));
            assert_eq!(bank.burned_for(&cold), Some(dead.clone()));
            assert_eq!(bank.surface(shell, PbrState::Powered, &mut images, &mut materials), Some(live.clone()));
            assert_eq!(count, images.len());
            let tex = pack.pbr_textures().unwrap();
            assert_eq!(
                materials.get(&live).unwrap().emissive_texture.is_some(),
                tex.emissive_qoi.is_some(),
                "{kind:?}"
            );
            let albedo_handle = materials.get(&live).unwrap().base_color_texture.as_ref().unwrap();
            let albedo_side = images.get(albedo_handle).unwrap().texture_descriptor.size.width;
            if let (Some(em_handle), Some(em_raw)) = (
                materials.get(&live).unwrap().emissive_texture.as_ref(),
                tex.emissive_qoi.as_deref(),
            ) {
                let (raw_em_side, _) = render::model::polygon::qoi::validate_header(em_raw).unwrap();
                let em_img = images.get(em_handle).unwrap();
                assert_eq!(
                    em_img.texture_descriptor.size.width,
                    raw_em_side / 2,
                    "emissive must upload at 0.5x resolution (-75% VRAM) for {kind:?}"
                );
                assert_eq!(
                    em_img.texture_descriptor.size.height,
                    raw_em_side / 2,
                    "{kind:?}"
                );
            }
            let orm = materials.get(&dead).unwrap().metallic_roughness_texture.as_ref().unwrap();
            let burned = images.get(orm).unwrap();
            if tex.burned_orm.is_some() {
                match albedo_side {
                    2048 => {
                        assert_eq!(burned.texture_descriptor.size.width, 1024, "{kind:?}");
                        assert_eq!(burned.texture_descriptor.mip_level_count, 11, "{kind:?}");
                        assert_eq!(burned.data.as_ref().unwrap().len(), 1_398_128, "{kind:?}");
                    }
                    4096 => {
                        assert_eq!(burned.texture_descriptor.size.width, 2048, "{kind:?}");
                        assert_eq!(burned.texture_descriptor.mip_level_count, 12, "{kind:?}");
                        assert_eq!(burned.data.as_ref().unwrap().len(), 5_592_432, "{kind:?}");
                    }
                    other => panic!("unexpected VXM2 v2/v3 albedo side {other} for {kind:?}"),
                }
            } else {
                assert_eq!(burned.texture_descriptor.size.width, 1024);
                assert_eq!(burned.texture_descriptor.mip_level_count, 11);
                assert_eq!(burned.data.as_ref().unwrap().len(), 5_592_404);
            }
            for handle in [cold, dead] {
                assert!(materials.get(&handle).unwrap().emissive_texture.is_none());
            }
        }
        assert_eq!(bank.entries.len(), n);
        // `n` shell packs (three states, five images each), plus exactly
        // one shared cut (two cold states and eight hot, four images).
        assert_eq!((materials.len(), images.len()), (n * 3 + 10, n * 5 + 4));
        let hot = bank.cut.as_ref().unwrap().hot[0].clone();
        assert_eq!(bank.surface_at(Surface::Cut, PbrState::Unpowered, Some(0),
            &mut images, &mut materials), Some(hot));
        assert_eq!((materials.len(), images.len()), (n * 3 + 10, n * 5 + 4));
    }

    #[test]
    fn detached_shell_loses_power_before_owner_death() {
        let mut bank = PbrMaterialBank::default();
        let mut mats = Assets::<StandardMaterial>::default();
        let mut images = Assets::<Image>::default();
        let [lit, off, cold] = std::array::from_fn(|_| mats.add(StandardMaterial::default()));
        bank.insert_variants(7, lit.clone(), off.clone(), cold.clone());
        let mut shell = |state| bank.surface(Surface::Shell(7), state, &mut images, &mut mats).unwrap();
        assert_eq!(shell(PbrState::attached(false)), lit);
        assert_eq!(shell(PbrState::detached(false)), off);
        assert_eq!(shell(PbrState::detached(true)), cold);
        assert_eq!(shell(PbrState::attached(true)), cold);
        assert_eq!(bank.burned_for(&off), Some(cold));
    }

    #[test]
    fn pbr_access_resolves_materials_and_burned_swap_when_atlas_is_absent() {
        use render::model::polygon::pbr_mesh::PbrTextures;

        let make_solid_qoi = |rgba: [u8; 4]| -> Box<[u8]> {
            let mut out = Vec::new();
            out.extend_from_slice(b"qoif");
            out.extend_from_slice(&16u32.to_be_bytes());
            out.extend_from_slice(&16u32.to_be_bytes());
            out.push(4);
            out.push(0);
            out.push(0xFF);
            out.extend_from_slice(&rgba);
            for _ in 0..4 {
                out.push(0xC0 | 61);
            }
            out.push(0xC0 | 6);
            out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
            out.into_boxed_slice()
        };

        let mut app = App::new();
        app.insert_resource(Assets::<Image>::default());
        app.insert_resource(Assets::<StandardMaterial>::default());
        // Deliberately do NOT insert `Atlas` (simulates RTS_VOX_MODEL_ATLAS=off).
        app.insert_resource(PbrMaterialBank::default());

        let tex = PbrTextures {
            burned_orm: None,
            albedo: make_solid_qoi([180, 180, 180, 255]),
            normal: None,
            orm: Some(make_solid_qoi([255, 80, 180, 255])),
            emissive_qoi: Some(make_solid_qoi([0, 200, 255, 255])),
            emissive_strength: 6.0,
            roughness_scale: 1.0,
            metallic_scale: 1.0,
        };
        let Variants { clean: clean_h, burned: burned_h, .. } = {
            let w = app.world_mut();
            let mut images = w.remove_resource::<Assets<Image>>().unwrap();
            let mut materials = w.remove_resource::<Assets<StandardMaterial>>().unwrap();
            let pair = PbrMaterialBank::build_variants(&tex, &mut images, &mut materials).unwrap();
            w.insert_resource(images);
            w.insert_resource(materials);
            w.resource_mut::<PbrMaterialBank>()
                .entries
                .insert(42, Some(pair.clone()));
            pair
        };

        #[derive(Resource, Default)]
        struct ProbeResult {
            atlas_present: bool,
            clean: Option<Handle<StandardMaterial>>,
            burned: Option<Handle<StandardMaterial>>,
            swapped: Option<Handle<StandardMaterial>>,
        }
        app.insert_resource(ProbeResult::default());
        app.add_systems(
            Update,
            |atlas: Option<Res<Atlas>>,
             mut pbr: PbrAccess,
             mut res: ResMut<ProbeResult>| {
                res.atlas_present = atlas.is_some();
                res.clean = pbr.surface(Surface::Shell(42), PbrState::attached(false), None);
                res.burned = pbr.surface(Surface::Shell(42), PbrState::attached(true), None);
                res.swapped = res.clean.as_ref().and_then(|h| pbr.burned_for(h));
            },
        );
        app.update();
        let res = app.world().resource::<ProbeResult>();
        assert!(!res.atlas_present, "Atlas resource must be absent");
        assert_eq!(res.clean, Some(clean_h));
        assert_eq!(res.burned, Some(burned_h.clone()));
        assert_eq!(res.swapped, Some(burned_h));
    }
    #[test]
    fn cooling_is_tick_locked_shared_and_never_relit_after_death() {
        let mut bank = PbrMaterialBank::default();
        let mut images = Assets::default();
        let mut mats = Assets::default();
        assert_eq!(heat_bucket(None, 0), None);
        let start = 25;
        let mut select = |state, tick| bank.surface_at(Surface::Cut, state,
            heat_bucket(Some(start), tick), &mut images, &mut mats).unwrap();
        let fresh = select(PbrState::Powered, start);
        assert_eq!(select(PbrState::Unpowered, start), fresh);
        let paused = select(PbrState::Unpowered, start + 14);
        assert_eq!(select(PbrState::Unpowered, start + 14), paused);
        assert_ne!(fresh, paused);
        let burned = select(PbrState::Burned, start);
        let cold = select(PbrState::Powered, start + 4 * sim_core::TICKS_PER_SECOND as u32);
        assert_eq!(bank.burned_for(&paused), Some(burned.clone()));
        assert_eq!(bank.cooling(&paused, None), Some(cold.clone()));
        assert_eq!(bank.cooling(&cold, None), None);
        // Repeated hits on an alive unit re-ignite a cooled clean scar immediately,
        // whereas burned dead wreckage never re-lights.
        assert_eq!(bank.cooling(&cold, Some(0)), Some(fresh.clone()));
        assert_eq!(bank.cooling(&burned, Some(0)), None);
        assert_eq!(images.len(), 4);
        assert_eq!(mats.len(), 10);
        let hot = &bank.cut.as_ref().unwrap().hot;
        for pair in hot.windows(2) {
            let a = mats.get(&pair[0]).unwrap();
            let b = mats.get(&pair[1]).unwrap();
            assert!(a.emissive.red > b.emissive.red);
            assert_eq!(a.emissive_texture, b.emissive_texture);
        }
        for h in [burned, cold] {
            assert!(mats.get(&h).unwrap().emissive_texture.is_none());
        }
    }

    #[test]
    fn cut_pair_is_shared_unpowered_and_swaps_on_death() {
        let mut bank=PbrMaterialBank::default();
        let mut images=Assets::default();
        let mut mats=Assets::default();
        let a=bank.surface(Surface::Cut,PbrState::Powered,&mut images,&mut mats).unwrap();
        let b=bank.surface(Surface::Cut,PbrState::Burned,&mut images,&mut mats).unwrap();
        assert_eq!(bank.burned_for(&a),Some(b.clone()));
        assert_eq!(bank.surface(Surface::Cut,PbrState::Powered,&mut images,&mut mats),Some(a.clone()));
        assert_eq!(images.len(),4);
        for h in [a,b] {
            let m=mats.get(&h).unwrap();
            assert!(m.emissive_texture.is_none());
            assert_eq!(m.emissive,LinearRgba::BLACK);
            assert!(m.normal_map_texture.is_some());
        }
    }

    #[test]
    fn energy_surface_uses_holographic_armor_ext_and_freezes_when_paused() {
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<Assets<Armor>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<PbrMaterialBank>()
            .add_systems(Last, sync_armor);

        let (powered, unpowered, burned, shell_live) = {
            let w = app.world_mut();
            let mut bank = w.remove_resource::<PbrMaterialBank>().unwrap();
            let mut images = w.remove_resource::<Assets<Image>>().unwrap();
            let mut mats = w.remove_resource::<Assets<StandardMaterial>>().unwrap();
            let p = bank
                .surface(Surface::Energy(1), PbrState::Powered, &mut images, &mut mats)
                .unwrap();
            let u = bank
                .surface(Surface::Energy(1), PbrState::Unpowered, &mut images, &mut mats)
                .unwrap();
            let b = bank
                .surface(Surface::Energy(2), PbrState::Burned, &mut images, &mut mats)
                .unwrap();
            let [s_live, s_off, s_dead] =
                std::array::from_fn(|_| mats.add(StandardMaterial::default()));
            bank.insert_variants(9, s_live.clone(), s_off, s_dead);
            assert_eq!(images.len(), 2, "shield albedo + emissive uploaded once");
            assert_eq!(mats.len(), 6, "3 energy variants + 3 shell variants");
            assert_eq!(bank.burned_for(&p), Some(b.clone()));
            assert_eq!(bank.burned_for(&u), Some(b.clone()));
            assert_eq!(bank.burned_for(&b), None);

            let pm = mats.get(&p).unwrap();
            assert_eq!(pm.alpha_mode, AlphaMode::Blend);
            assert!(pm.base_color_texture.is_some());
            assert!(pm.emissive_texture.is_some());
            assert!(
                (4.0..=6.5).contains(&pm.emissive.blue)
                    && pm.emissive.green > pm.emissive.red * 3.0
                    && pm.emissive.blue > pm.emissive.green,
                "energy emissive must stay jewel cyan above bloom threshold without AgX whiteout: {:?}",
                pm.emissive
            );
            assert!((0.10..=0.20).contains(&pm.perceptual_roughness));
            assert!((0.50..=0.75).contains(&pm.reflectance));
            assert_eq!(pm.metallic, 0.0);
            assert!(pm.cull_mode.is_none());
            assert!(pm.double_sided);

            let um = mats.get(&u).unwrap();
            let bm = mats.get(&b).unwrap();
            for dm in [um, bm] {
                assert_eq!(dm.alpha_mode, AlphaMode::Opaque);
                assert_eq!(dm.emissive, LinearRgba::BLACK);
                assert!(dm.emissive_texture.is_none());
                assert!(dm.cull_mode.is_none());
                assert!(dm.double_sided);
            }
            assert!(
                bm.perceptual_roughness > um.perceptual_roughness,
                "burned shield wreck must be more matte than unpowered emitter"
            );

            w.insert_resource(bank);
            w.insert_resource(images);
            w.insert_resource(mats);
            (p, u, b, s_live)
        };

        // Insert a Scene so sync_armor drives holographic ArmorExt params.w from sim time.
        let mut sim = BlastRange::new(config(false, false));
        sim.tick = 15;
        let scene = Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        };
        let t_paused = fire::timeline::seconds(15, scene.visual_fraction());
        app.insert_resource(scene);

        // Powered Surface::Energy wraps onto holographic ArmorMaterial (layered_mode == 2.0, AlphaMode::Blend).
        let id = app
            .world_mut()
            .spawn((fragments::Surface, MeshMaterial3d(powered.clone())))
            .id();
        app.update();
        let armor_handle = {
            let e = app.world().entity(id);
            assert!(
                !e.contains::<Standard>(),
                "wrapped powered shield must not carry duplicate StandardMaterial"
            );
            assert_eq!(e.get::<ShellBase>().unwrap().0.0, powered);
            let ah = e.get::<MeshMaterial3d<Armor>>().unwrap().0.clone();
            let am = app.world().resource::<Assets<Armor>>().get(&ah).unwrap();
            assert_eq!(am.base.alpha_mode, AlphaMode::Blend);
            assert_eq!(am.extension.params.x, 0.0);
            assert_eq!(am.extension.params.y, 2.0);
            assert_eq!(am.extension.params.z, 0.0);
            assert!((am.extension.params.w - t_paused).abs() < 1e-5);
            ah
        };

        // While paused (unchanged sim_time), subsequent updates MUST NOT mutate Assets<Armor>.
        let tick_after_first = app
            .world()
            .get_resource_ref::<Assets<Armor>>()
            .unwrap()
            .last_changed();
        app.update();
        let tick_after_paused = app
            .world()
            .get_resource_ref::<Assets<Armor>>()
            .unwrap()
            .last_changed();
        assert_eq!(
            tick_after_paused, tick_after_first,
            "paused frame with unchanged sim_time must not mutate Assets<Armor>"
        );

        // Advancing authoritative simulation time updates params.w cleanly.
        let t_later = {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.tick = 45;
            fire::timeline::seconds(s.sim.tick, s.visual_fraction())
        };
        assert!(t_later > t_paused);
        app.update();
        let tick_after_advance = app
            .world()
            .get_resource_ref::<Assets<Armor>>()
            .unwrap()
            .last_changed();
        assert_ne!(
            tick_after_advance, tick_after_paused,
            "advancing sim_time must update holographic ArmorExt params.w"
        );
        {
            let am = app.world().resource::<Assets<Armor>>().get(&armor_handle).unwrap();
            assert!((am.extension.params.w - t_later).abs() < 1e-5);
        }

        // Unpowered, Burned, and diagnostic overrides strip ArmorMaterial and stay static StandardMaterial.
        for static_mat in [unpowered, burned] {
            app.world_mut()
                .entity_mut(id)
                .insert(MeshMaterial3d(static_mat.clone()));
            app.update();
            let e = app.world().entity(id);
            assert!(
                !e.contains::<MeshMaterial3d<Armor>>(),
                "Unpowered/Burned shield must remain static opaque StandardMaterial"
            );
            assert!(!e.contains::<ShellBase>());
            assert_eq!(e.get::<Standard>().unwrap().0, static_mat);
        }

        // Returning from opaque VXM2 shell back to Powered shield reuses the cached holographic Armor handle.
        app.world_mut()
            .entity_mut(id)
            .insert(MeshMaterial3d(shell_live));
        app.update();
        assert!(app.world().entity(id).contains::<MeshMaterial3d<Armor>>());

        app.world_mut()
            .entity_mut(id)
            .insert(MeshMaterial3d(powered));
        app.update();
        assert_eq!(
            app.world().entity(id).get::<MeshMaterial3d<Armor>>().unwrap().0,
            armor_handle
        );
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 2);
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn skoba_multiform_vxm2_registers_distinct_materials_and_prewarms_all_three_forms() {
        use render::model::polygon::foundry::{variant_index, VARIANT_INDEX_BASE};
        use render::model::polygon::pbr_mesh::PbrTextures;
        use std::collections::BTreeSet;

        let idx0 = variant_index(RangeUnitKind::SkobaDrone, 0).expect("Skoba form 0 index");
        let idx1 = variant_index(RangeUnitKind::SkobaDrone, 1).expect("Skoba compact index");
        let idx2 = variant_index(RangeUnitKind::SkobaDrone, 2).expect("Skoba cargo index");
        assert_eq!(idx1, VARIANT_INDEX_BASE);
        assert_eq!(idx2, VARIANT_INDEX_BASE + 1);
        assert_eq!([idx0, idx1, idx2].into_iter().collect::<BTreeSet<_>>().len(), 3);

        // 1. PbrMaterialBank isolates 3 distinct VXM2 texture/material sets for forms 0/1/2,
        //    maps burned_for independently per form, and sync_armor wraps all 3 onto distinct
        //    ArmorMaterial handles while sharing the single grain + 4 faction PBR bank images.
        let make_solid_qoi = |rgba: [u8; 4]| -> Box<[u8]> {
            let mut out = Vec::new();
            out.extend_from_slice(b"qoif");
            out.extend_from_slice(&16u32.to_be_bytes());
            out.extend_from_slice(&16u32.to_be_bytes());
            out.push(4);
            out.push(0);
            out.push(0xFF);
            out.extend_from_slice(&rgba);
            for _ in 0..4 {
                out.push(0xC0 | 61);
            }
            out.push(0xC0 | 6);
            out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
            out.into_boxed_slice()
        };
        let make_tex = |rgb: [u8; 3], peak: f32| PbrTextures {
            burned_orm: None,
            albedo: make_solid_qoi([rgb[0], rgb[1], rgb[2], 255]),
            normal: Some(make_solid_qoi([128, 128, 255, 255])),
            orm: Some(make_solid_qoi([220, 110, 180, 255])),
            emissive_qoi: Some(make_solid_qoi([0, 220, 255, 255])),
            emissive_strength: peak,
            roughness_scale: 1.0,
            metallic_scale: 1.0,
        };
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<Assets<Armor>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<PbrMaterialBank>()
            .add_systems(Last, sync_armor);

        let form_handles: Vec<_> = [
            (idx0, [130, 150, 175], 3.0f32),
            (idx1, [160, 130, 175], 4.5f32),
            (idx2, [175, 155, 125], 6.0f32),
        ]
        .into_iter()
        .map(|(pack_id, rgb, peak)| {
            let tex = make_tex(rgb, peak);
            let w = app.world_mut();
            let mut images = w.remove_resource::<Assets<Image>>().unwrap();
            let mut mats = w.remove_resource::<Assets<StandardMaterial>>().unwrap();
            let variants = PbrMaterialBank::build_variants(&tex, &mut images, &mut mats)
                .expect("build Skoba variant PBR materials");
            w.insert_resource(images);
            w.insert_resource(mats);
            w.resource_mut::<PbrMaterialBank>()
                .insert_variants(
                    pack_id,
                    variants.clean.clone(),
                    variants.unpowered.clone(),
                    variants.burned.clone(),
                );
            (pack_id, variants)
        })
        .collect();

        {
            let w = app.world_mut();
            let mut bank = w.remove_resource::<PbrMaterialBank>().unwrap();
            let mut images = w.remove_resource::<Assets<Image>>().unwrap();
            let mut mats = w.remove_resource::<Assets<StandardMaterial>>().unwrap();
            let mut clean_ids = BTreeSet::new();
            let mut burned_ids = BTreeSet::new();
            for (pack_id, v) in &form_handles {
                let got_clean = bank
                    .surface(Surface::Shell(*pack_id), PbrState::Powered, &mut images, &mut mats)
                    .unwrap();
                let got_off = bank
                    .surface(Surface::Shell(*pack_id), PbrState::Unpowered, &mut images, &mut mats)
                    .unwrap();
                let got_burned = bank
                    .surface(Surface::Shell(*pack_id), PbrState::Burned, &mut images, &mut mats)
                    .unwrap();
                assert_eq!(got_clean, v.clean);
                assert_eq!(got_off, v.unpowered);
                assert_eq!(got_burned, v.burned);
                assert_eq!(bank.burned_for(&got_clean), Some(got_burned.clone()));
                assert_eq!(bank.burned_for(&got_off), Some(got_burned.clone()));
                assert_eq!(bank.burned_for(&got_burned), None);
                assert!(clean_ids.insert(got_clean.id()));
                assert!(burned_ids.insert(got_burned.id()));
            }
            w.insert_resource(bank);
            w.insert_resource(images);
            w.insert_resource(mats);
        }

        // Switching a Witness entity through form 0 -> compact -> cargo -> burned updates
        // ShellBase + ArmorMaterial cleanly on every form transition.
        let witness_entity = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, false),
                MeshMaterial3d(form_handles[0].1.clean.clone()),
            ))
            .id();
        let mut armor_ids = Vec::new();
        for (_, v) in &form_handles {
            app.world_mut()
                .entity_mut(witness_entity)
                .insert(MeshMaterial3d(v.clean.clone()));
            app.update();
            let e = app.world().entity(witness_entity);
            assert_eq!(e.get::<ShellBase>().unwrap().0.0, v.clean);
            armor_ids.push(e.get::<MeshMaterial3d<Armor>>().unwrap().0.id());
        }
        assert_eq!(armor_ids.iter().copied().collect::<BTreeSet<_>>().len(), 3);

        // Burn cargo form -> burned_mode = 1.0, cavity = 0.0.
        app.world_mut()
            .entity_mut(witness_entity)
            .insert(MeshMaterial3d(form_handles[2].1.burned.clone()));
        app.update();
        let burned_armor = app
            .world()
            .entity(witness_entity)
            .get::<MeshMaterial3d<Armor>>()
            .unwrap()
            .0
            .clone();
        let params = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&burned_armor)
            .unwrap()
            .extension
            .params;
        assert_eq!(params.x, 0.0);
        assert_eq!(params.y, 0.0);
        assert_eq!(params.z, 1.0);

        // 2. StudioMaps::scene with a single form-0 SkobaDrone binds and pre-warms ALL 3 forms
        //    (so every PBR form is registered in PbrMaterialBank without main-thread hitching).
        let mut sim = BlastRange::new(scaled_config(true, false, 1000));
        sim.units = vec![sim_core::blast::RangeUnit::of_kind(
            RangeUnitKind::SkobaDrone,
            [200, 30, 200],
        )];
        let mut warm = StudioMaps::scene(&sim, None);
        let mut bank2 = PbrMaterialBank {
            hardware_bc: true,
            ..default()
        };
        let mut images2 = Assets::<Image>::default();
        let mut mats2 = Assets::<StandardMaterial>::default();
        warm.finish(&mut bank2, &mut images2, &mut mats2);
        for form in 0..=2u8 {
            let tpl = sim_core::blast::foundry::skoba_template(form).expect("Skoba template");
            let pack = render::model::polygon::bound(tpl).expect("Skoba pack bound");
            assert!(
                render::model::polygon::catalog_pack(pack.catalog_index()).is_some(),
                "Skoba form {form} must be registered in catalog_pack"
            );
            if pack.is_pbr() {
                assert!(
                    bank2.entries.contains_key(&pack.catalog_index()),
                    "StudioMaps::scene must pre-warm PBR Skoba form {form} (pack={})",
                    pack.catalog_index()
                );
            }
        }
    }

    #[test]
    fn shield_impact_ripple_propagates_freezes_on_pause_and_resets_when_idle() {
        let mut app = App::new();
        app.init_resource::<Assets<Image>>()
            .init_resource::<Assets<Armor>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<PbrMaterialBank>()
            .init_resource::<fire::Effects>()
            .add_systems(Last, sync_armor);

        let powered = {
            let w = app.world_mut();
            let mut bank = w.remove_resource::<PbrMaterialBank>().unwrap();
            let mut images = w.remove_resource::<Assets<Image>>().unwrap();
            let mut mats = w.remove_resource::<Assets<StandardMaterial>>().unwrap();
            let p = bank
                .surface(Surface::Energy(1), PbrState::Powered, &mut images, &mut mats)
                .unwrap();
            w.insert_resource(bank);
            w.insert_resource(images);
            w.insert_resource(mats);
            p
        };

        let mut sim = BlastRange::new(config(false, false));
        sim.tick = 31; // 1.0s at 30 TPS
        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });

        // Spawn a powered holographic shield entity at (120, 20, 120).
        let shield_pos = Vec3::new(120.0, 20.0, 120.0);
        let id = app
            .world_mut()
            .spawn((
                fragments::Surface,
                MeshMaterial3d(powered.clone()),
                Transform::from_translation(shield_pos),
            ))
            .id();
        app.update();
        let armor_h = app
            .world()
            .entity(id)
            .get::<MeshMaterial3d<Armor>>()
            .unwrap()
            .0
            .clone();

        // 1. Idle state: impact.w < 0.0 and zero Assets<Armor> mutation on repeated idle frames.
        assert!(
            app.world()
                .resource::<Assets<Armor>>()
                .get(&armor_h)
                .unwrap()
                .extension
                .impact
                .w
                < 0.0
        );
        let tick_idle = app
            .world()
            .get_resource_ref::<Assets<Armor>>()
            .unwrap()
            .last_changed();
        app.update();
        assert_eq!(
            app.world()
                .get_resource_ref::<Assets<Armor>>()
                .unwrap()
                .last_changed(),
            tick_idle,
            "idle frame must not mutate Assets<Armor>"
        );

        // 2. Allied Kind::Muzzle and unrelated Kind::Blast in fire::Effects MUST NEVER
        //    false-trigger a shield impact ripple (`P0-06` / `C07`).
        let t_now = {
            let s = app.world().resource::<Scene>();
            fire::timeline::seconds(s.sim.tick, s.visual_fraction())
        };
        let near_hit = Vec3::new(124.0, 21.0, 118.0);
        let far_hit = Vec3::new(400.0, 20.0, 400.0);
        {
            let mut fx = app.world_mut().resource_mut::<fire::Effects>();
            fx.timeline.push(
                fire::timeline::Kind::Blast,
                1,
                near_hit,
                Vec3::Y,
                16.0,
                t_now - 0.05,
            );
            fx.timeline.push(
                fire::timeline::Kind::Muzzle,
                2,
                shield_pos,
                Vec3::X,
                1.0,
                t_now - 0.02,
            );
        }
        app.update();
        assert!(
            app.world()
                .resource::<Assets<Armor>>()
                .get(&armor_h)
                .unwrap()
                .extension
                .impact
                .w
                < 0.0,
            "allied muzzle and unrelated blast events must NOT trigger shield impact ripples"
        );

        // 3. Authoritative `sim.shield_hits` triggers the exact ripple at hit.at,
        //    preferring the hit closest to our active shield when tied on tick.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.shield_hits.push(sim_core::blast::ShieldHit {
                shield: 1,
                at: [far_hit.x as i32, far_hit.y as i32, far_hit.z as i32],
                drained: 50,
                collapsed: false,
            });
            s.sim.shield_hits.push(sim_core::blast::ShieldHit {
                shield: 0,
                at: [near_hit.x as i32, near_hit.y as i32, near_hit.z as i32],
                drained: 50,
                collapsed: false,
            });
        }
        app.update();
        let imp = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_h)
            .unwrap()
            .extension
            .impact;
        assert!(
            (imp.truncate() - near_hit).length() < 1e-4,
            "expected near ShieldHit {near_hit:?}, got {imp:?}"
        );
        assert!(
            imp.w.abs() < 1e-4,
            "expected age ~0.0s on hit tick, got {}",
            imp.w
        );

        // 4. Advance 2 ticks with empty transient `sim.shield_hits`: recorded hit stays active and ages smoothly.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.shield_hits.clear();
            s.sim.tick += 2; // +0.10s at 20 TPS
        }
        app.update();
        let aged_imp = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_h)
            .unwrap()
            .extension
            .impact;
        assert!((aged_imp.truncate() - near_hit).length() < 1e-4);
        let expected_dt = 2.0 / sim_core::TICKS_PER_SECOND as f32;
        assert!(
            (aged_imp.w - expected_dt).abs() < 1e-3,
            "expected aged ripple ~{expected_dt}s, got {}",
            aged_imp.w
        );

        // 5. Pause freeze: unchanged sim_time must keep exact impact and NEVER mutate Assets<Armor>.
        let tick_paused = app
            .world()
            .get_resource_ref::<Assets<Armor>>()
            .unwrap()
            .last_changed();
        app.update();
        assert_eq!(
            app.world()
                .get_resource_ref::<Assets<Armor>>()
                .unwrap()
                .last_changed(),
            tick_paused,
            "paused frame during active ripple must not mutate Assets<Armor>"
        );

        // 6. Advance sim_time past the 0.75s active window -> impact cleanly resets to idle (< 0.0).
        app.world_mut().resource_mut::<Scene>().sim.tick += 30; // +1.0s
        app.update();
        let reset_imp = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_h)
            .unwrap()
            .extension
            .impact;
        assert!(
            reset_imp.w < 0.0,
            "expired impact must reset to idle (< 0.0), got {reset_imp:?}"
        );
        let tick_after_reset = app
            .world()
            .get_resource_ref::<Assets<Armor>>()
            .unwrap()
            .last_changed();
        app.update();
        assert_eq!(
            app.world()
                .get_resource_ref::<Assets<Armor>>()
                .unwrap()
                .last_changed(),
            tick_after_reset,
            "subsequent idle frame after reset must not mutate Assets<Armor>"
        );
    }

    #[test]
    fn field_shield_domes_pool_per_shield_ripples_lifecycle_and_reset() {
        use bevy::mesh::MeshTag;
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{
            field_shield_dome_tag, read_kinematics_slot, shield_color_charge,
        };

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::transform::TransformPlugin,
            bevy::camera::visibility::VisibilityPlugin,
        ))
        .init_resource::<Assets<Image>>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<bevy::mesh::skinning::SkinnedMeshInverseBindposes>>()
        .init_resource::<Assets<Armor>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<Assets<ShaderBuffer>>()
        .init_resource::<PbrMaterialBank>()
        .insert_resource(PolygonModels(true))
        .add_systems(
            PostUpdate,
            sync_field_shield_domes
                .before(bevy::transform::TransformSystems::Propagate)
                .before(bevy::camera::visibility::VisibilitySystems::CalculateBounds)
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                .before(bevy::camera::visibility::VisibilitySystems::CheckVisibility),
        );

        let mut sim = BlastRange::new(config(false, false));
        sim.tick = 20;
        let cap = sim.shield_tuning().capacity.max(1);
        sim.shields = vec![
            sim_core::blast::RangeShield {
                at: [120, 20, 120],
                radius: 48,
                charge: cap,
                down: 0,
                hits: 0,
                allied: None,
                owner_unit: None,
            },
            sim_core::blast::RangeShield {
                at: [340, 24, 280],
                radius: 64,
                charge: cap,
                down: 0,
                hits: 0,
                allied: None,
                owner_unit: None,
            },
        ];
        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });

        let snapshot = |app: &mut App| -> Vec<(
            usize,
            Entity,
            Handle<Armor>,
            Transform,
            GlobalTransform,
            Visibility,
            InheritedVisibility,
            Option<u32>,
            Handle<Mesh>,
        )> {
            let mut q = app.world_mut().query::<(
                Entity,
                &FieldShieldDome,
                &MeshMaterial3d<Armor>,
                &Transform,
                &GlobalTransform,
                &Visibility,
                &InheritedVisibility,
                Option<&MeshTag>,
                &Mesh3d,
            )>();
            let mut rows: Vec<_> = q
                .iter(app.world())
                .map(|(e, d, m, t, gt, v, iv, tag, mesh)| {
                    (d.0, e, m.0.clone(), *t, *gt, *v, *iv, tag.map(|x| x.0), mesh.0.clone())
                })
                .collect();
            rows.sort_by_key(|r| r.0);
            rows
        };

        // 1. Both domes share ONE single `Handle<Armor>` (layered_mode = 2.0) and ONE `ico(3)`
        //    icosphere mesh, indexed via strided `MeshTag` into `@binding(109)`!
        app.update();
        let rows = snapshot(&mut app);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].2.id(),
            rows[1].2.id(),
            "all field shield domes must collapse onto 1 shared Handle<Armor>"
        );
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 1);
        assert_eq!(rows[0].7, Some(field_shield_dome_tag(0)));
        assert_eq!(rows[1].7, Some(field_shield_dome_tag(1)));
        assert_eq!(rows[0].8.id(), rows[1].8.id());
        // Verify icosphere `ico(3)`: 162 vertices (`10*(3+1)^2 + 2`), 320 triangles (960 indices).
        {
            let mesh = app.world().resource::<Assets<Mesh>>().get(&rows[0].8).unwrap();
            assert_eq!(mesh.count_vertices(), 162, "dome mesh must be Sphere::ico(3)");
            assert_eq!(mesh.indices().unwrap().len(), 960);
        }
        assert_eq!(rows[0].5, Visibility::Visible);
        assert_eq!(rows[1].5, Visibility::Visible);
        assert!(rows[0].6.get(), "Shield 0 InheritedVisibility must propagate on spawn frame");
        assert!(rows[1].6.get(), "Shield 1 InheritedVisibility must propagate on spawn frame");
        assert!((rows[0].3.scale.x - 48.0).abs() < 1e-3);
        assert!((rows[1].3.scale.x - 64.0).abs() < 1e-3);
        assert!(
            (rows[0].4.translation() - Vec3::new(120.0, 20.0, 120.0)).length() < 1e-3,
            "Shield 0 GlobalTransform must match spawn translation on same frame, got {:?}",
            rows[0].4.translation()
        );
        assert!(
            (rows[1].4.to_scale_rotation_translation().0.x - 64.0).abs() < 1e-3,
            "Shield 1 GlobalTransform scale must match spawn radius on same frame"
        );
        let kin_h = {
            let armor_assets = app.world().resource::<Assets<Armor>>();
            let am = armor_assets.get(&rows[0].2).unwrap();
            assert_eq!(am.extension.params.y, 2.0);
            assert_eq!(am.base.alpha_mode, AlphaMode::Blend);
            assert!(am.extension.impact.w < 0.0);
            am.extension.kinematics.clone()
        };

        // 2. Paused frame with unchanged sim_time must NOT mutate Assets<Armor> OR Assets<ShaderBuffer>.
        let changed_before = app
            .world()
            .get_resource_ref::<Assets<Armor>>()
            .unwrap()
            .last_changed();
        let buf_changed_before = app
            .world()
            .get_resource_ref::<Assets<ShaderBuffer>>()
            .unwrap()
            .last_changed();
        app.update();
        assert_eq!(
            app.world()
                .get_resource_ref::<Assets<Armor>>()
                .unwrap()
                .last_changed(),
            changed_before,
            "paused frame must not mutate field shield dome Armor assets"
        );
        assert_eq!(
            app.world()
                .get_resource_ref::<Assets<ShaderBuffer>>()
                .unwrap()
                .last_changed(),
            buf_changed_before,
            "paused frame must not mutate field shield ShaderBuffer"
        );

        // 3. 4 simultaneous independent hits on Shield 0 populate all 4 shockwave slots in
        //    `@binding(109)` in local dome direction while Shield 1 stays completely idle!
        let hits0 = [
            [168, 20, 120], // +X
            [120, 68, 120], // +Y
            [120, 20, 168], // +Z
            [72, 20, 120],  // -X
        ];
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.tick += 1;
            s.sim.shields[0].charge = cap / 2;
            for at in hits0 {
                s.sim.shield_hits.push(sim_core::blast::ShieldHit {
                    shield: 0,
                    at,
                    drained: 20,
                    collapsed: false,
                });
            }
        }
        app.update();
        {
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
            let s0 = field_shield_dome_tag(0) as usize;
            let s1 = field_shield_dome_tag(1) as usize;
            let cc0 = read_kinematics_slot(bytes, s0).unwrap();
            let expected_cc0 = shield_color_charge((cap / 2) as f32 / cap as f32);
            assert!((cc0 - expected_cc0).abs().max_element() < 1e-4);
            let mut active_dirs = Vec::new();
            for hi in 0..4 {
                let wave = read_kinematics_slot(bytes, s0 + 1 + hi).unwrap();
                assert!(
                    wave.w >= 0.0 && wave.w < 1e-3,
                    "Shield 0 shockwave {hi} must be active at age ~0, got {wave:?}"
                );
                assert!((wave.truncate().length() - 1.0).abs() < 1e-3);
                active_dirs.push(wave.truncate());
                let idle1 = read_kinematics_slot(bytes, s1 + 1 + hi).unwrap();
                assert!(
                    idle1.w < 0.0,
                    "Shield 1 shockwave {hi} must stay idle when only Shield 0 is hit, got {idle1:?}"
                );
            }
            for expected_dir in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X] {
                assert!(
                    active_dirs.iter().any(|d| d.dot(expected_dir) > 0.99),
                    "missing local hit dir {expected_dir:?} in {active_dirs:?}"
                );
            }
        }

        // 3b. Moving & resizing Shield 0 (Workshop drag/resize) updates GlobalTransform on the SAME frame (zero 1-frame lag).
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.shields[0].at = [180, 26, 150];
            s.sim.shields[0].radius = 72;
        }
        app.update();
        let moved_rows = snapshot(&mut app);
        assert!(
            (moved_rows[0].4.translation() - Vec3::new(180.0, 26.0, 150.0)).length() < 1e-3,
            "Shield 0 GlobalTransform must update on same frame as drag, got {:?}",
            moved_rows[0].4.translation()
        );
        assert!(
            (moved_rows[0].4.to_scale_rotation_translation().0.x - 72.0).abs() < 1e-3,
            "Shield 0 GlobalTransform scale must update on same frame as resize"
        );

        // 4. Collapsing Shield 0 (`down > 0`) or draining Shield 1 (`charge == 0`) hides domes
        //    and propagates InheritedVisibility == false on the SAME frame (zero 1-frame lag).
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.shield_hits.clear();
            s.sim.shields[0].down = 25;
            s.sim.shields[1].charge = 0;
        }
        app.update();
        let down_rows = snapshot(&mut app);
        assert_eq!(down_rows[0].5, Visibility::Hidden);
        assert_eq!(down_rows[1].5, Visibility::Hidden);
        assert!(!down_rows[0].6.get(), "collapsed Shield 0 InheritedVisibility must hide on same frame");
        assert!(!down_rows[1].6.get(), "drained Shield 1 InheritedVisibility must hide on same frame");

        // Restoring Shield 0 brings it back visible on the SAME frame; F3 hides it on the SAME frame.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.sim.shields[0].down = 0;
        }
        app.update();
        let restored = snapshot(&mut app);
        assert_eq!(restored[0].5, Visibility::Visible);
        assert!(restored[0].6.get(), "restored Shield 0 InheritedVisibility must show on same frame");

        app.world_mut().resource_mut::<PolygonModels>().0 = false;
        app.update();
        let f3_rows = snapshot(&mut app);
        assert_eq!(f3_rows[0].5, Visibility::Hidden);
        assert!(!f3_rows[0].6.get(), "F3 hide must propagate InheritedVisibility == false on same frame");
        app.world_mut().resource_mut::<PolygonModels>().0 = true;

        // 5. Scene reset (`generation += 1`) cleanly despawns stale domes and respawns only new shields.
        {
            let mut s = app.world_mut().resource_mut::<Scene>();
            s.generation += 1;
            s.sim.shields.clear();
        }
        app.update();
        assert!(
            snapshot(&mut app).is_empty(),
            "scene reset with empty shields must despawn all field shield domes"
        );
    }

    #[test]
    fn emissive_half_res_linear_box_filter_and_sw_bc_mip1_cap() {
        use bevy::{
            asset::RenderAssetUsages,
            render::render_resource::{Extent3d, TextureDimension, TextureFormat},
        };
        use render::model::polygon::pbr_mesh::PbrTextures;

        // Build a valid 32x32 QOI stream where every 2x2 quad has 1 bright red pixel
        // [255, 0, 0, 255] and 3 pure black pixels [0, 0, 0, 255].
        // A linear-light box filter produces linear 0.25 -> sRGB ~137 (NOT gamma-crushed 64).
        let make_qoi_rgba = |side: u32, rgba: &[u8]| -> Box<[u8]> {
            let mut out = Vec::with_capacity(14 + rgba.len() * 2 + 8);
            out.extend_from_slice(b"qoif");
            out.extend_from_slice(&side.to_be_bytes());
            out.extend_from_slice(&side.to_be_bytes());
            out.push(4);
            out.push(0);
            for px in rgba.chunks_exact(4) {
                out.push(0xFF);
                out.extend_from_slice(px);
            }
            out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
            out.into_boxed_slice()
        };

        let side = 32usize;
        let mut em_rgba = vec![0u8; side * side * 4];
        let mut solid_rgba = vec![0u8; side * side * 4];
        for y in 0..side {
            for x in 0..side {
                let at = (y * side + x) * 4;
                solid_rgba[at..at + 4].copy_from_slice(&[140, 150, 160, 255]);
                if x % 2 == 0 && y % 2 == 0 {
                    em_rgba[at..at + 4].copy_from_slice(&[255, 0, 0, 255]);
                } else {
                    em_rgba[at..at + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
        let tex = PbrTextures {
            burned_orm: None,
            albedo: make_qoi_rgba(side as u32, &solid_rgba),
            normal: None,
            orm: None,
            emissive_qoi: Some(make_qoi_rgba(side as u32, &em_rgba)),
            emissive_strength: 4.0,
            roughness_scale: 1.0,
            metallic_scale: 1.0,
        };
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let variants = PbrMaterialBank::build_variants(&tex, &mut images, &mut materials)
            .expect("build variants with 0.5x emissive");
        let clean = materials.get(&variants.clean).unwrap();
        let albedo_img = images.get(clean.base_color_texture.as_ref().unwrap()).unwrap();
        let em_img = images.get(clean.emissive_texture.as_ref().unwrap()).unwrap();

        assert_eq!(albedo_img.width(), 32);
        assert_eq!(em_img.width(), 16, "emissive must downsample 0.5x (32 -> 16)");
        assert_eq!(em_img.height(), 16);
        assert_eq!(em_img.texture_descriptor.mip_level_count, 5);
        assert_eq!(
            em_img.texture_descriptor.format,
            TextureFormat::Rgba8UnormSrgb
        );
        let full_bytes = ((4 * side * side - 1) / 3) * 4;
        let half_bytes = ((4 * (side / 2) * (side / 2) - 1) / 3) * 4;
        assert_eq!(em_img.data.as_ref().unwrap().len(), half_bytes);
        assert!(
            half_bytes * 4 <= full_bytes,
            "0.5x emissive mip chain must save >= 75% VRAM: half={half_bytes}, full={full_bytes}"
        );
        // Verify sRGB-safe linear box filter energy: lin_to_srgb(0.25) == 137.
        let em_px0 = &em_img.data.as_ref().unwrap()[0..4];
        assert!(
            (135..=139).contains(&em_px0[0]) && em_px0[1] == 0 && em_px0[2] == 0 && em_px0[3] == 255,
            "expected linear-averaged sRGB ~137 red, got {em_px0:?}"
        );

        // Software-BC mip-1 cap (`N09`): synthetic 64x64 BC7_SRGB & BC5_UNORM textures
        // must drop mip 0 before CPU expansion (64 -> 32, mips 7 -> 6, -75% RGBA8 bytes).
        let make_bc_image = |format: TextureFormat, bc_side: u32, block: [u8; 16]| -> Image {
            let mips = bc_side.ilog2() + 1;
            let mut data = Vec::new();
            for lvl in 0..mips {
                let s = (bc_side as usize >> lvl).max(4);
                let nblocks = (s / 4) * (s / 4);
                for _ in 0..nblocks {
                    data.extend_from_slice(&block);
                }
            }
            let mut img = Image::new_uninit(
                Extent3d {
                    width: bc_side,
                    height: bc_side,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                format,
                RenderAssetUsages::RENDER_WORLD,
            );
            img.texture_descriptor.mip_level_count = mips;
            img.data = Some(data);
            img
        };

        let mut bc7_block = [0u8; 16];
        bc7_block[0] = 0x40; // Mode 6
        let mut bc5_block = [128u8; 16];
        bc5_block[2..8].fill(0);
        bc5_block[10..16].fill(0);

        let mut bc7_img = make_bc_image(TextureFormat::Bc7RgbaUnormSrgb, 64, bc7_block);
        let mut bc5_img = make_bc_image(TextureFormat::Bc5RgUnorm, 64, bc5_block);
        vpak::expand_bc_software_capped(&mut bc7_img);
        vpak::expand_bc_software_capped(&mut bc5_img);

        let uncapped_64_rgba = ((4 * 64 * 64 - 1) / 3) * 4;
        let capped_32_rgba = ((4 * 32 * 32 - 1) / 3) * 4;
        assert_eq!(bc7_img.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
        assert_eq!(bc7_img.width(), 32);
        assert_eq!(bc7_img.height(), 32);
        assert_eq!(bc7_img.texture_descriptor.mip_level_count, 6);
        assert_eq!(bc7_img.data.as_ref().unwrap().len(), capped_32_rgba);
        assert!(capped_32_rgba * 4 <= uncapped_64_rgba);

        assert_eq!(bc5_img.texture_descriptor.format, TextureFormat::Rgba8Unorm);
        assert_eq!(bc5_img.width(), 32);
        assert_eq!(bc5_img.height(), 32);
        assert_eq!(bc5_img.texture_descriptor.mip_level_count, 6);
        assert_eq!(bc5_img.data.as_ref().unwrap().len(), capped_32_rgba);
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn fleet_hero_sw_bc_mip1_cap_and_half_res_emissive_save_75_percent_vram() {
        use modding::range::RangeUnitKind;

        let tpl = sim_core::blast::foundry::template(RangeUnitKind::Tank).expect("Tank template");
        let pack = render::model::polygon::bound(tpl).expect("Tank VXM2 pack");
        let tex = pack.pbr_textures().expect("Tank PBR textures");
        assert!(tex.burned_orm.is_some(), "Tank must be VXM2 v2/v3 BC pack");

        let mut images_hw = Assets::<Image>::default();
        let mut mats_hw = Assets::<StandardMaterial>::default();
        let hw = PbrMaterialBank::publish(
            tex,
            PreparedMaps::decode(tex).expect("decode HW"),
            &mut images_hw,
            &mut mats_hw,
            true,
        )
        .expect("publish HW");

        let mut images_sw = Assets::<Image>::default();
        let mut mats_sw = Assets::<StandardMaterial>::default();
        let sw = PbrMaterialBank::publish(
            tex,
            PreparedMaps::decode(tex).expect("decode SW"),
            &mut images_sw,
            &mut mats_sw,
            false,
        )
        .expect("publish SW");

        let hw_clean = mats_hw.get(&hw.clean).unwrap();
        let sw_clean = mats_sw.get(&sw.clean).unwrap();
        let hw_albedo = images_hw
            .get(hw_clean.base_color_texture.as_ref().unwrap())
            .unwrap();
        let sw_albedo = images_sw
            .get(sw_clean.base_color_texture.as_ref().unwrap())
            .unwrap();
        let hw_side = hw_albedo.width();
        assert_eq!(
            sw_albedo.width(),
            hw_side / 2,
            "SW BC must cap Tank albedo from {hw_side} to {}",
            hw_side / 2
        );
        assert_eq!(
            sw_albedo.texture_descriptor.mip_level_count,
            hw_albedo.texture_descriptor.mip_level_count - 1
        );
        if let (Some(em_h), Some(em_raw)) = (
            hw_clean.emissive_texture.as_ref(),
            tex.emissive_qoi.as_deref(),
        ) {
            let (raw_em_side, _) = render::model::polygon::qoi::validate_header(em_raw).unwrap();
            let em_img = images_hw.get(em_h).unwrap();
            assert_eq!(em_img.width(), raw_em_side / 2);
        }
    }

    #[test]
    fn sync_armor_pools_live_vehicle_kinematics_zero_churn_freezes_on_pause_and_gates_turrets() {
        use bevy::mesh::MeshTag;
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{
            NO_GROUND_MUD_IMPACT, NO_GROUND_MUD_TAG, SHIELD_IMPACT_IDLE, read_kinematics_slot,
            vehicle_kinematics_tag,
        };

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .init_resource::<moving::Visual>()
            .add_systems(Last, sync_armor);

        let clean = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let unpowered = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let burned = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        app.world_mut().resource_mut::<PbrMaterialBank>().insert_variants(
            1,
            clean.clone(),
            unpowered,
            burned.clone(),
        );

        // Build a live Scene containing unit 0 (Tank) and unit 1 (Strider walker with legs & feet).
        let mut sim = BlastRange::new(config(false, false));
        sim.units.clear();
        sim.units
            .push(sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Tank, [120, 20, 120]));
        sim.units.push(sim_core::blast::RangeUnit::of_kind(
            RangeUnitKind::Strider,
            [180, 20, 120],
        ));
        let walker_thigh = usize::from(sim.units[1].body.legs[0].thigh);
        let walker_foot = usize::from(sim.units[1].body.legs[0].foot.expect("strider foot"));
        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });

        // Drive live vehicle kinematics for unit 0 (Tank); walker unit 1 remains inactive.
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, true, 12.5, 0.45);

        let hull = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let turret = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, true),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let cannon = app
            .world_mut()
            .spawn((
                Witness(
                    0,
                    Transform::IDENTITY,
                    Some(witness::FOUNDRY_CANNON_0_SEG),
                    true,
                ),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let walker_limb = app
            .world_mut()
            .spawn((
                Witness(1, Transform::IDENTITY, Some(walker_thigh), false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let walker_foot_e = app
            .world_mut()
            .spawn((
                Witness(1, Transform::IDENTITY, Some(walker_foot), false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();

        app.update();

        let hull_h = app.world().get::<MeshMaterial3d<Armor>>(hull).unwrap().0.clone();
        let turret_h = app.world().get::<MeshMaterial3d<Armor>>(turret).unwrap().0.clone();
        let cannon_h = app.world().get::<MeshMaterial3d<Armor>>(cannon).unwrap().0.clone();
        let limb_h = app
            .world()
            .get::<MeshMaterial3d<Armor>>(walker_limb)
            .unwrap()
            .0
            .clone();
        let foot_h = app
            .world()
            .get::<MeshMaterial3d<Armor>>(walker_foot_e)
            .unwrap()
            .0
            .clone();

        // 1. ALL parts of the same archetype (hull, turret, cannon, elevated walker thigh,
        //    ground-contact walker foot) now share ONE single `Handle<Armor>` for full GPU
        //    instancing / MDI batching, routed per-instance via `MeshTag` + `ShaderBuffer`!
        assert_eq!(hull_h.id(), turret_h.id());
        assert_eq!(hull_h.id(), cannon_h.id());
        assert_eq!(hull_h.id(), limb_h.id());
        assert_eq!(hull_h.id(), foot_h.id());
        assert_eq!(
            app.world().resource::<Assets<Armor>>().len(),
            1,
            "all parts sharing `clean` must collapse onto 1 shared Handle<Armor>"
        );
        assert_eq!(
            app.world().get::<MeshTag>(hull).map(|t| t.0),
            Some(vehicle_kinematics_tag(0))
        );
        assert_eq!(
            app.world().get::<MeshTag>(turret).map(|t| t.0),
            Some(render::model::armor_ext::vehicle_turret_tag(0))
        );
        assert_eq!(
            app.world().get::<MeshTag>(cannon).map(|t| t.0),
            Some(render::model::armor_ext::vehicle_cannon_barrel_tag(0))
        );
        assert_eq!(
            app.world().get::<MeshTag>(walker_limb).map(|t| t.0),
            Some(NO_GROUND_MUD_TAG)
        );
        assert_eq!(
            app.world().get::<MeshTag>(walker_foot_e).map(|t| t.0),
            Some(render::model::armor_ext::vehicle_foot_tag(1))
        );
        let expected_strider_foot_base_y =
            walker_foot_base_y(&app.world().resource::<Scene>().sim.units[1])
                .expect("strider foot base_y");
        assert!(expected_strider_foot_base_y <= 0.0);
        let kin_h = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&hull_h)
            .unwrap()
            .extension
            .kinematics
            .clone();
        {
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
            assert_eq!(
                read_kinematics_slot(bytes, NO_GROUND_MUD_TAG as usize),
                Some(NO_GROUND_MUD_IMPACT)
            );
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(0) as usize),
                Some(Vec4::new(12.5, 0.45, 0.0, 1.0))
            );
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(1) as usize),
                Some(Vec4::new(0.0, 0.0, expected_strider_foot_base_y, -1.0))
            );
        }

        // 2. Paused / sub-threshold deltas MUST NOT mutate `Assets<Armor>` OR `Assets<ShaderBuffer>`!
        app.world_mut()
            .resource_mut::<Messages<AssetEvent<Armor>>>()
            .clear();
        app.world_mut()
            .resource_mut::<Messages<AssetEvent<ShaderBuffer>>>()
            .clear();
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, true, 12.51, 0.455); // |Δx|=0.01 <= 0.02, |Δy|=0.005 <= 0.01
        app.update();
        assert_eq!(
            app.world().get::<MeshMaterial3d<Armor>>(hull).unwrap().0.id(),
            hull_h.id(),
            "shared archetype Armor handle must not churn"
        );
        let armor_mod_paused = app
            .world()
            .resource::<Messages<AssetEvent<Armor>>>()
            .iter_current_update_messages()
            .filter(|ev| matches!(ev, AssetEvent::Modified { .. }))
            .count();
        let buf_mod_paused = app
            .world()
            .resource::<Messages<AssetEvent<ShaderBuffer>>>()
            .iter_current_update_messages()
            .filter(|ev| matches!(ev, AssetEvent::Modified { .. }))
            .count();
        assert_eq!(
            armor_mod_paused, 0,
            "sub-threshold / paused frame must perform zero Assets<Armor> mutations"
        );
        assert_eq!(
            buf_mod_paused, 0,
            "sub-threshold / paused frame must perform zero Assets<ShaderBuffer> mutations"
        );

        // 3. Real travel / load-heat delta updates the vehicle's `ShaderBuffer` slot in-place
        //    with ZERO `Assets<Armor>` mutations and ZERO handle churn!
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, true, 14.25, 0.72);
        app.update();
        assert_eq!(
            app.world().get::<MeshMaterial3d<Armor>>(hull).unwrap().0.id(),
            hull_h.id(),
            "in-place kinematics update must keep the exact shared archetype handle"
        );
        assert_eq!(
            app.world()
                .resource::<Messages<AssetEvent<Armor>>>()
                .iter_current_update_messages()
                .filter(|ev| matches!(ev, AssetEvent::Modified { .. }))
                .count(),
            0,
            "ShaderBuffer kinematics update must never mutate or rebind Assets<Armor>"
        );
        {
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(0) as usize),
                Some(Vec4::new(14.25, 0.72, 0.0, 1.0))
            );
        }

        // 4. Unit death resets the vehicle's `ShaderBuffer` slot to `SHIELD_IMPACT_IDLE` without churn.
        app.world_mut().resource_mut::<Scene>().sim.units[0].status.alive = false;
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, false, 14.25, 0.0);
        app.update();
        assert_eq!(
            app.world().get::<MeshMaterial3d<Armor>>(hull).unwrap().0.id(),
            foot_h.id(),
            "dead hull still shares the archetype handle until witness switches to burned"
        );
        {
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(0) as usize),
                Some(SHIELD_IMPACT_IDLE)
            );
        }

        // 5. Generation change resets live vehicle slots cleanly while keeping the 1 shared handle.
        app.world_mut().resource_mut::<Scene>().sim.units[0].status.alive = true;
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, true, 3.0, 0.3);
        app.update();
        {
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(0) as usize),
                Some(Vec4::new(3.0, 0.3, 0.0, 1.0))
            );
        }
        app.world_mut().entity_mut(hull).despawn();
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, false, 0.0, 0.0);
        app.world_mut().resource_mut::<Scene>().generation = 2;
        app.update();
        {
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(0) as usize),
                Some(SHIELD_IMPACT_IDLE),
                "generation change must reset kinematics slot back to idle"
            );
        }
        assert_eq!(app.world().resource::<Assets<Armor>>().len(), 1);
    }

    #[test]
    fn sync_armor_collapses_5000_live_moving_vehicles_onto_single_archetype_handle() {
        use bevy::mesh::MeshTag;
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{read_kinematics_slot, vehicle_kinematics_tag};

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .init_resource::<moving::Visual>()
            .add_systems(Last, sync_armor);

        let [clean, unpowered, burned] = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| mats.add(StandardMaterial::default()))
        };
        app.world_mut()
            .resource_mut::<PbrMaterialBank>()
            .insert_variants(1, clean.clone(), unpowered, burned);

        const FLEET_COUNT: usize = 5000;
        let mut hulls = Vec::with_capacity(FLEET_COUNT);
        let mut turrets = Vec::with_capacity(FLEET_COUNT);
        for uid in 0..FLEET_COUNT {
            app.world_mut()
                .resource_mut::<moving::Visual>()
                .set_test_vehicle_kinematics(uid, true, (uid as f32) * 0.5 + 1.0, ((uid % 100) as f32) * 0.01);
            hulls.push(
                app.world_mut()
                    .spawn((
                        Witness(uid, Transform::IDENTITY, None, false),
                        MeshMaterial3d(clean.clone()),
                    ))
                    .id(),
            );
            turrets.push(
                app.world_mut()
                    .spawn((
                        Witness(uid, Transform::IDENTITY, None, true),
                        MeshMaterial3d(clean.clone()),
                    ))
                    .id(),
            );
        }

        app.update();

        assert_eq!(
            app.world().resource::<Assets<Armor>>().len(),
            1,
            "5,000 moving vehicles + 5,000 turrets (10,000 meshes) must share 1 Handle<Armor>"
        );
        let shared_id = app.world().get::<MeshMaterial3d<Armor>>(hulls[0]).unwrap().0.id();
        let kin_h = app
            .world()
            .resource::<Assets<Armor>>()
            .get(shared_id)
            .unwrap()
            .extension
            .kinematics
            .clone();
        let buffers = app.world().resource::<Assets<ShaderBuffer>>();
        let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
        for &uid in &[0usize, 17, 1024, 2999, 4999] {
            assert_eq!(
                app.world().get::<MeshMaterial3d<Armor>>(hulls[uid]).unwrap().0.id(),
                shared_id
            );
            assert_eq!(
                app.world().get::<MeshMaterial3d<Armor>>(turrets[uid]).unwrap().0.id(),
                shared_id
            );
            assert_eq!(
                app.world().get::<MeshTag>(hulls[uid]).map(|t| t.0),
                Some(vehicle_kinematics_tag(uid))
            );
            assert_eq!(
                app.world().get::<MeshTag>(turrets[uid]).map(|t| t.0),
                Some(render::model::armor_ext::vehicle_turret_tag(uid))
            );
            let slot_val =
                read_kinematics_slot(bytes, vehicle_kinematics_tag(uid) as usize).unwrap();
            assert!((slot_val.x - ((uid as f32) * 0.5 + 1.0)).abs() < 1e-5);
            assert!((slot_val.y - ((uid % 100) as f32) * 0.01).abs() < 1e-5);
            assert_eq!(slot_val.w, 1.0);
        }
    }

    #[test]
    fn sync_armor_capacity_growth_allocates_new_kinematics_buffer_handle_and_rebinds_materials() {
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{
            DEFAULT_KINEMATICS_CAPACITY, NO_GROUND_MUD_IMPACT, NO_GROUND_MUD_TAG,
            read_kinematics_slot, vehicle_kinematics_tag,
        };

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .init_resource::<moving::Visual>()
            .add_systems(Last, sync_armor);

        let [clean_a, unpowered_a, burned_a, clean_b, unpowered_b, burned_b] = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| mats.add(StandardMaterial::default()))
        };
        {
            let mut bank = app.world_mut().resource_mut::<PbrMaterialBank>();
            bank.insert_variants(1, clean_a.clone(), unpowered_a, burned_a);
            bank.insert_variants(2, clean_b.clone(), unpowered_b, burned_b);
        }

        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, true, 9.5, 0.35);
        let e0 = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, false),
                MeshMaterial3d(clean_a),
            ))
            .id();
        let e1 = app
            .world_mut()
            .spawn((
                Witness(1, Transform::IDENTITY, None, true),
                MeshMaterial3d(clean_b),
            ))
            .id();
        app.update();

        let armor_a = app.world().get::<MeshMaterial3d<Armor>>(e0).unwrap().0.clone();
        let armor_b = app.world().get::<MeshMaterial3d<Armor>>(e1).unwrap().0.clone();
        let initial_kin_h = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_a)
            .unwrap()
            .extension
            .kinematics
            .clone();
        assert_eq!(
            app.world()
                .resource::<Assets<Armor>>()
                .get(&armor_b)
                .unwrap()
                .extension
                .kinematics
                .id(),
            initial_kin_h.id()
        );
        assert_eq!(
            app.world()
                .resource::<Assets<ShaderBuffer>>()
                .get(&initial_kin_h)
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .len(),
            DEFAULT_KINEMATICS_CAPACITY * 16
        );

        // Spawn the first unit whose strided record exceeds `DEFAULT_KINEMATICS_CAPACITY`
        // (`UNIT_TAG_BASE + (grow_uid + 1) * UNIT_STRIDE > 8192`) to trigger doubling to 16,384 slots.
        let grow_uid = (DEFAULT_KINEMATICS_CAPACITY
            - render::model::armor_ext::UNIT_TAG_BASE as usize)
            / render::model::armor_ext::UNIT_STRIDE as usize;
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(grow_uid, true, 77.25, 0.85);
        let base_mat = app.world().get::<ShellBase>(e0).unwrap().0.0.clone();
        let _e_grow = app
            .world_mut()
            .spawn((
                Witness(grow_uid, Transform::IDENTITY, None, false),
                MeshMaterial3d(base_mat),
            ))
            .id();
        app.update();

        let grown_kin_a = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_a)
            .unwrap()
            .extension
            .kinematics
            .clone();
        let grown_kin_b = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_b)
            .unwrap()
            .extension
            .kinematics
            .clone();
        assert_ne!(
            grown_kin_a.id(),
            initial_kin_h.id(),
            "capacity growth must allocate a fresh Handle<ShaderBuffer> so Bevy rebinds the new wgpu::Buffer"
        );
        assert_eq!(
            grown_kin_a.id(),
            grown_kin_b.id(),
            "every shared ArmorMaterial must rebind to the new kinematics buffer handle"
        );
        {
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&grown_kin_a).unwrap().data.as_deref().unwrap();
            assert_eq!(bytes.len(), DEFAULT_KINEMATICS_CAPACITY * 2 * 16);
            assert_eq!(
                read_kinematics_slot(bytes, NO_GROUND_MUD_TAG as usize),
                Some(NO_GROUND_MUD_IMPACT)
            );
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(0) as usize),
                Some(Vec4::new(9.5, 0.35, 0.0, 1.0))
            );
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(grow_uid) as usize),
                Some(Vec4::new(77.25, 0.85, 0.0, 1.0))
            );
        }

        // Steady-state frame after growth must not reallocate again.
        app.update();
        assert_eq!(
            app.world()
                .resource::<Assets<Armor>>()
                .get(&armor_a)
                .unwrap()
                .extension
                .kinematics
                .id(),
            grown_kin_a.id()
        );
    }

    #[test]
    fn sync_armor_gates_ground_mud_on_skoba_walkers_fragments_and_guns_and_toggles_energy_shadow_caster() {
        use bevy::light::NotShadowCaster;
        use bevy::mesh::MeshTag;
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{NO_GROUND_MUD_TAG, vehicle_kinematics_tag};

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .init_resource::<moving::Visual>()
            .add_systems(Last, sync_armor);

        let [clean, unpowered, burned, energy_clean, energy_unpowered, energy_burned] = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| mats.add(StandardMaterial::default()))
        };
        {
            let mut bank = app.world_mut().resource_mut::<PbrMaterialBank>();
            bank.insert_variants(1, clean.clone(), unpowered.clone(), burned.clone());
            bank.energy = Some(Variants {
                clean: energy_clean.clone(),
                unpowered: energy_unpowered.clone(),
                burned: energy_burned.clone(),
            });
        }

        let mut sim = BlastRange::new(config(false, false));
        sim.units.clear();
        sim.units.push(sim_core::blast::RangeUnit::of_kind(
            RangeUnitKind::Tank,
            [100, 20, 100],
        ));
        sim.units.push(sim_core::blast::RangeUnit::of_kind(
            RangeUnitKind::SkobaDrone,
            [140, 50, 100],
        ));
        sim.units.push(sim_core::blast::RangeUnit::of_kind(
            RangeUnitKind::Strider,
            [180, 20, 100],
        ));
        let walker_foot = usize::from(sim.units[2].body.legs[0].foot.expect("strider foot"));
        sim.gun = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Tank, [60, 20, 100]);
        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });

        let tank_hull = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let skoba_hull = app
            .world_mut()
            .spawn((
                Witness(1, Transform::IDENTITY, None, false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let walker_torso = app
            .world_mut()
            .spawn((
                Witness(2, Transform::IDENTITY, None, false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let walker_foot_e = app
            .world_mut()
            .spawn((
                Witness(2, Transform::IDENTITY, Some(walker_foot), false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let frag_debris = app
            .world_mut()
            .spawn((
                fragments::Surface,
                MeshMaterial3d(unpowered),
            ))
            .id();
        let gun_hull = app
            .world_mut()
            .spawn((
                Gun {
                    base: Transform::IDENTITY,
                    turret: false,
                    segment: None,
                },
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let gun_turret = app
            .world_mut()
            .spawn((
                Gun {
                    base: Transform::IDENTITY,
                    turret: true,
                    segment: None,
                },
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        let gun_limb = app
            .world_mut()
            .spawn((
                Gun {
                    base: Transform::IDENTITY,
                    turret: false,
                    segment: Some(99),
                },
                MeshMaterial3d(clean),
            ))
            .id();
        let energy_shield = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, false),
                MeshMaterial3d(energy_clean.clone()),
            ))
            .id();

        app.update();

        // Grounded Tank hull + Walker foot keep per-vehicle mud/kinematics tags;
        // airborne SkobaDrone hull & suspended walker torso receive TAG_FLAG_ELEVATED
        // (suppressing ground mud while preserving root-local impact decals); detached
        // fragments::Surface and elevated Gun turret/segment receive NO_GROUND_MUD_TAG!
        assert_eq!(
            app.world().get::<MeshTag>(tank_hull).map(|t| t.0),
            Some(vehicle_kinematics_tag(0))
        );
        assert_eq!(
            app.world().get::<MeshTag>(skoba_hull).map(|t| t.0),
            Some(render::model::armor_ext::vehicle_elevated_tag(1)),
            "airborne SkobaDrone hull must receive TAG_FLAG_ELEVATED"
        );
        assert_eq!(
            app.world().get::<MeshTag>(walker_torso).map(|t| t.0),
            Some(render::model::armor_ext::vehicle_elevated_tag(2)),
            "suspended legged-walker root torso must receive TAG_FLAG_ELEVATED"
        );
        assert_eq!(
            app.world().get::<MeshTag>(walker_foot_e).map(|t| t.0),
            Some(render::model::armor_ext::vehicle_foot_tag(2))
        );
        assert_eq!(
            app.world().get::<MeshTag>(frag_debris).map(|t| t.0),
            Some(NO_GROUND_MUD_TAG),
            "detached fragments::Surface debris must receive NO_GROUND_MUD_TAG"
        );
        assert_eq!(
            app.world().get::<MeshTag>(gun_hull).map(|t| t.0),
            None,
            "grounded Tank Gun root hull stays on slot 0 grounded mud"
        );
        assert_eq!(
            app.world().get::<MeshTag>(gun_turret).map(|t| t.0),
            Some(NO_GROUND_MUD_TAG),
            "elevated Gun turret must receive NO_GROUND_MUD_TAG"
        );
        assert_eq!(
            app.world().get::<MeshTag>(gun_limb).map(|t| t.0),
            Some(NO_GROUND_MUD_TAG),
            "elevated Gun segment must receive NO_GROUND_MUD_TAG"
        );

        // EnergyPowered must carry NotShadowCaster and shield slot 0 MeshTag, while opaque parts cast shadows.
        assert!(app.world().get::<NotShadowCaster>(energy_shield).is_some());
        assert_eq!(
            app.world().get::<MeshTag>(energy_shield).map(|t| t.0),
            Some(render::model::armor_ext::shield_slot_tag(0))
        );
        assert!(app.world().get::<NotShadowCaster>(tank_hull).is_none());
        assert!(app.world().get::<NotShadowCaster>(frag_debris).is_none());

        // Transitioning EnergyPowered -> opaque Unpowered/Burned removes NotShadowCaster cleanly.
        app.world_mut()
            .entity_mut(energy_shield)
            .insert(ShellBase(MeshMaterial3d(energy_unpowered)));
        app.update();
        assert!(
            app.world().get::<NotShadowCaster>(energy_shield).is_none(),
            "opaque unpowered energy emitter shell must cast shadows again"
        );
        assert!(app.world().get::<MeshMaterial3d<StandardMaterial>>(energy_shield).is_some());

        app.world_mut()
            .entity_mut(energy_shield)
            .insert(MeshMaterial3d(energy_burned));
        app.update();
        assert!(app.world().get::<NotShadowCaster>(energy_shield).is_none());

        // Restoring Powered Energy re-inserts NotShadowCaster.
        app.world_mut()
            .entity_mut(energy_shield)
            .insert(MeshMaterial3d(energy_clean));
        app.update();
        assert!(app.world().get::<NotShadowCaster>(energy_shield).is_some());
    }

    #[test]
    fn shared_shield_material_unifies_field_domes_and_energy_surfaces() {
        use bevy::mesh::MeshTag;
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{field_shield_dome_tag, shield_slot_tag};

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::transform::TransformPlugin,
            bevy::camera::visibility::VisibilityPlugin,
        ))
        .init_resource::<Assets<Image>>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<bevy::mesh::skinning::SkinnedMeshInverseBindposes>>()
        .init_resource::<Assets<Armor>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<Assets<ShaderBuffer>>()
        .init_resource::<PbrMaterialBank>()
        .insert_resource(PolygonModels(true))
        .add_systems(PostUpdate, sync_field_shield_domes)
        .add_systems(Last, sync_armor);

        let energy_clean = {
            let w = app.world_mut();
            let mut bank = w.remove_resource::<PbrMaterialBank>().unwrap();
            let mut images = w.remove_resource::<Assets<Image>>().unwrap();
            let mut mats = w.remove_resource::<Assets<StandardMaterial>>().unwrap();
            let h = bank
                .surface(Surface::Energy(1), PbrState::Powered, &mut images, &mut mats)
                .unwrap();
            w.insert_resource(bank);
            w.insert_resource(images);
            w.insert_resource(mats);
            h
        };

        let mut sim = BlastRange::new(config(false, false));
        let cap = sim.shield_tuning().capacity.max(1);
        sim.shields = (0..3)
            .map(|i| sim_core::blast::RangeShield {
                at: [100 + i as i32 * 80, 20, 100],
                radius: 40,
                charge: cap,
                down: 0,
                hits: 0,
                allied: None,
                owner_unit: None,
            })
            .collect();
        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });

        let unit_shield_a = app
            .world_mut()
            .spawn((
                fragments::Surface,
                MeshMaterial3d(energy_clean.clone()),
                Transform::from_xyz(50.0, 20.0, 50.0),
            ))
            .id();
        let unit_shield_b = app
            .world_mut()
            .spawn((
                fragments::Surface,
                MeshMaterial3d(energy_clean),
                Transform::from_xyz(70.0, 20.0, 50.0),
            ))
            .id();

        app.update();

        assert_eq!(
            app.world().resource::<Assets<Armor>>().len(),
            1,
            "all FieldShieldDomes AND Surface::Energy shields must share 1 Handle<Armor>"
        );
        assert_eq!(
            app.world().resource::<Assets<ShaderBuffer>>().len(),
            1,
            "all shields must share 1 @binding(109) ShaderBuffer (0 new SSBOs)"
        );
        let shared_id = app
            .world()
            .get::<MeshMaterial3d<Armor>>(unit_shield_a)
            .unwrap()
            .0
            .id();
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<Armor>>(unit_shield_b)
                .unwrap()
                .0
                .id(),
            shared_id
        );
        assert_eq!(
            app.world().get::<MeshTag>(unit_shield_a).map(|t| t.0),
            Some(shield_slot_tag(0))
        );
        let mut q = app
            .world_mut()
            .query::<(&FieldShieldDome, &MeshMaterial3d<Armor>, &MeshTag)>();
        let mut dome_count = 0usize;
        for (dome, mat, tag) in q.iter(app.world()) {
            assert_eq!(mat.0.id(), shared_id);
            assert_eq!(tag.0, field_shield_dome_tag(dome.0));
            dome_count += 1;
        }
        assert_eq!(dome_count, 3);
    }

    #[test]
    fn local_space_unit_impact_decals_and_barrel_thermal_pack_into_binding_109() {
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{
            read_kinematics_slot, vehicle_barrel_slot, vehicle_decal_slot,
        };

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .init_resource::<moving::Visual>()
            .add_systems(Last, sync_armor);

        let [clean, off, burned] = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| mats.add(StandardMaterial::default()))
        };
        app.world_mut()
            .resource_mut::<PbrMaterialBank>()
            .insert_variants(1, clean.clone(), off, burned);

        let mut sim = BlastRange::new(config(false, false));
        sim.units.clear();
        let mut tank = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Tank, [120, 20, 120]);
        tank.removed.push([12, 8, 10]);
        tank.removed.push([28, 18, 12]); // turret penetration
        tank.dents.insert([6, 6, 4], 240); // glancing ricochet gouge
        tank.dents.insert([20, 10, 16], 180); // second glancing ricochet gouge
        tank.revision = 7;
        let expected_muzzle = compute_unit_muzzle_local(&tank);
        sim.units.push(tank);

        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_barrel_thermal(0, 0.72, 0.58);

        let hull = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, false),
                MeshMaterial3d(clean),
            ))
            .id();

        app.update();

        let armor_h = app.world().get::<MeshMaterial3d<Armor>>(hull).unwrap().0.clone();
        let kin_h = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_h)
            .unwrap()
            .extension
            .kinematics
            .clone();
        {
            use render::model::armor_ext::{
                impact_decal_is_turret, unpack_barrel_heat_carbon, unpack_barrel_z_band,
            };
            let buffers = app.world().resource::<Assets<ShaderBuffer>>();
            let bytes = buffers.get(&kin_h).unwrap().data.as_deref().unwrap();
            let barrel = read_kinematics_slot(bytes, vehicle_barrel_slot(0).unwrap()).unwrap();
            let (bh, bc) = unpack_barrel_heat_carbon(barrel.x);
            let (bza, bzh) = unpack_barrel_z_band(barrel.y);
            assert!((bh - 0.72).abs() < 0.005);
            assert!((bc - 0.58).abs() < 0.005);
            assert!((bza - expected_muzzle[2]).abs() < 0.26);
            assert!((bzh - expected_muzzle[3]).abs() < 0.26);
            assert!((barrel.z - expected_muzzle[0]).abs() < 1e-3);
            assert!((barrel.w - expected_muzzle[1]).abs() < 1e-3);

            let mut pen_count = 0usize;
            let mut ricochet_count = 0usize;
            let mut turret_decals = 0usize;
            let mut hull_decals = 0usize;
            for k in 0..4 {
                let d = read_kinematics_slot(bytes, vehicle_decal_slot(0, k).unwrap()).unwrap();
                if d.w > 0.0 {
                    pen_count += 1;
                } else if d.w < 0.0 {
                    ricochet_count += 1;
                }
                if d.w.abs() > 0.001 {
                    if impact_decal_is_turret(d.w) {
                        turret_decals += 1;
                    } else {
                        hull_decals += 1;
                    }
                }
            }
            assert_eq!(pen_count, 2, "expected 2 penetration bores (w > 0)");
            assert_eq!(ricochet_count, 2, "expected 2 glancing ricochet gouges (w < 0)");
            assert!(
                turret_decals >= 1 && hull_decals >= 1,
                "hull and turret hits must carry distinct ownership tags: hull={hull_decals} turret={turret_decals}"
            );
        }

        // Steady-state frame with unchanged revision & barrel heat emits ZERO ShaderBuffer modifications.
        app.world_mut()
            .resource_mut::<Messages<AssetEvent<ShaderBuffer>>>()
            .clear();
        app.update();
        let mods = app
            .world()
            .resource::<Messages<AssetEvent<ShaderBuffer>>>()
            .iter_current_update_messages()
            .filter(|ev| matches!(ev, AssetEvent::Modified { .. }))
            .count();
        assert_eq!(mods, 0, "unchanged decals/barrel must not churn ShaderBuffer");
    }

    #[test]
    fn biome_weathering_matches_all_real_range_maps_and_overcast_wet_mud() {
        use render::model::armor_ext::DEFAULT_WEATHER;
        use render::world_light::Mood;

        let is_volcanic = |w: Vec4| w.x < 0.16 && w.y < 0.16 && w.z < 0.16;
        let is_alpine = |w: Vec4| w.z > w.x && w.x > 0.60;
        let is_steppe = |w: Vec4| w.x > 0.44 && w.x > w.y && w.y > w.z && w.w < 0.15;
        let is_temperate = |w: Vec4| (w - DEFAULT_WEATHER).abs().max_element() < 1e-4;

        // Check all 9 battle_maps::FIELDS entries (with battle ground_level adjustment):
        let km_battle = battle_maps::FIELDS[0].layout().unwrap(); // range-km.ron (ground_level = 80)
        let kamenets = battle_maps::FIELDS[1].layout().unwrap(); // range-kamenets-km.ron
        let alpine = battle_maps::FIELDS[2].layout().unwrap(); // range-alpine-pass.ron
        let quarries = battle_maps::FIELDS[3].layout().unwrap(); // range-quarries.ron
        let ore_junction = battle_maps::FIELDS[4].layout().unwrap(); // range-ore-junction.ron
        let wind_ridge = battle_maps::FIELDS[5].layout().unwrap(); // range-wind-ridge.ron
        let basalt = battle_maps::FIELDS[6].layout().unwrap(); // range-basalt-rift.ron
        let caldera = battle_maps::FIELDS[7].layout().unwrap(); // range-caldera.ron
        let pg = battle_maps::FIELDS[8].layout().unwrap(); // range-proving-ground-v2.ron

        // Also check raw `data/range-km.ron` (ground_level = 16) and smaller range fixtures:
        let km_raw = modding::range::RangeLayout::from_ron(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/range-km.ron"
        )))
        .unwrap();
        let crawler_field = modding::range::RangeLayout::from_ron(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/range-crawler-field.ron"
        )))
        .unwrap();

        // P1-3: `range-km.ron` ("Лесной полигон", both ground_level = 16 and 80) MUST be Temperate!
        let w_km_raw = biome_weather_for(Some(&km_raw), Mood::Golden, false);
        let w_km_battle = biome_weather_for(Some(&km_battle), Mood::Golden, false);
        assert!(
            is_temperate(w_km_raw) && is_temperate(w_km_battle),
            "range-km.ron must resolve to Temperate (not Volcanic/Alpine/Steppe): raw={w_km_raw:?} battle={w_km_battle:?}"
        );
        assert!(
            is_temperate(biome_weather_for(Some(&kamenets), Mood::Golden, false)),
            "range-kamenets-km.ron must resolve to Temperate"
        );
        assert!(
            is_temperate(biome_weather_for(Some(&pg), Mood::Golden, false)),
            "range-proving-ground-v2.ron must resolve to Temperate"
        );
        assert!(
            is_temperate(biome_weather_for(Some(&crawler_field), Mood::Golden, false)),
            "range-crawler-field.ron must resolve to Temperate"
        );

        let mut authored_lowland = km_battle.clone();
        authored_lowland.forest_regions = Some(Vec::new());
        assert!(is_temperate(biome_weather_for(Some(&authored_lowland), Mood::Golden, false)));

        // Volcanic: Basalt Rift + Caldera
        let w_basalt = biome_weather_for(Some(&basalt), Mood::Golden, false);
        let w_caldera = biome_weather_for(Some(&caldera), Mood::Golden, false);
        assert!(
            is_volcanic(w_basalt) && is_volcanic(w_caldera),
            "Volcanic maps must get dark basalt soot: basalt={w_basalt:?} caldera={w_caldera:?}"
        );

        // Alpine: Alpine Pass
        let w_alpine = biome_weather_for(Some(&alpine), Mood::Golden, false);
        assert!(
            is_alpine(w_alpine),
            "Alpine Pass must get cool bright frost/snow dust: {w_alpine:?}"
        );

        // Steppe/Ochre: Quarries + Ore Junction + Wind Ridge
        for (label, layout) in [
            ("range-quarries.ron", &quarries),
            ("range-ore-junction.ron", &ore_junction),
            ("range-wind-ridge.ron", &wind_ridge),
        ] {
            let w = biome_weather_for(Some(layout), Mood::Golden, false);
            assert!(
                is_steppe(w),
                "{label} must get warm dry steppe/ochre dust: {w:?}"
            );
        }

        // Overcast wet shoreline produces dark glossy wet mud.
        let w_pg_golden = biome_weather_for(Some(&pg), Mood::Golden, false);
        let w_pg_overcast = biome_weather_for(Some(&pg), Mood::Overcast, true);
        assert!(
            w_pg_overcast.w > 0.85 && w_pg_overcast.x < w_pg_golden.x,
            "Overcast wet shoreline must produce dark glossy wet mud: overcast={w_pg_overcast:?}"
        );
    }

    #[test]
    fn wave_a3_p1_fixes_mesh_tags_barrels_wheels_and_hull_turret_decal_isolation() {
        use render::model::armor_ext::{
            NO_GROUND_MUD_TAG, TAG_FLAG_BARREL, TAG_FLAG_ELEVATED, TAG_FLAG_NO_DECALS,
            TAG_FLAG_TURRET, impact_decal_is_turret, vehicle_cannon_barrel_tag,
            vehicle_elevated_tag, vehicle_foot_tag, vehicle_kinematics_tag,
            vehicle_siege_barrel_tag, vehicle_turret_housing_tag, vehicle_turret_tag,
        };

        let mut sim = BlastRange::new(config(false, false));
        sim.units.clear();
        // 0: Tank (hull + turret + optional turret-attached child segment like smoke tube)
        let mut tank = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Tank, [100, 20, 100]);
        let tank_turret_y = tank.body.turret_y;
        assert!(tank_turret_y > 0);
        tank.removed.push([10, tank_turret_y.saturating_sub(2), 8]); // hull deck hit
        tank.removed.push([12, tank_turret_y + 2, 8]); // turret hit
        tank.dents.insert([6, 4, 6], 200); // hull ricochet
        tank.dents.insert([16, tank_turret_y + 1, 9], 220); // turret ricochet
        let tank_decals = extract_unit_impact_decals(&tank);
        assert!(
            tank_decals.iter().any(|d| d.w > 0.0 && !impact_decal_is_turret(d.w)),
            "hull penetration must NOT carry turret ownership bias"
        );
        assert!(
            tank_decals.iter().any(|d| d.w > 0.0 && impact_decal_is_turret(d.w)),
            "turret penetration must carry turret ownership bias"
        );
        assert!(
            tank_decals.iter().any(|d| d.w < 0.0 && !impact_decal_is_turret(d.w)),
            "hull ricochet must NOT carry turret ownership bias"
        );
        assert!(
            tank_decals.iter().any(|d| d.w < 0.0 && impact_decal_is_turret(d.w)),
            "turret ricochet must carry turret ownership bias"
        );

        // 1: Commander (walker with turret-mounted arm segments + feet)
        let commander =
            sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Commander, [140, 20, 100]);
        // 2: Walker04
        let walker04 =
            sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Walker04, [180, 20, 100]);
        // 3: ArtilleryTurretT3 (articulated siege barrel at seg 0)
        let siege =
            sim_core::blast::RangeUnit::of_kind(RangeUnitKind::ArtilleryTurretT3, [220, 20, 100]);
        // 4: Meridian (wheeled suspension vehicle with rotating wheel segments 0..3)
        let meridian =
            sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Meridian, [260, 20, 100]);
        // 5: Fumarole (wide turret with centered barrel -> tight lateral z_half!)
        let fumarole =
            sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Fumarole, [300, 20, 100]);
        // 6: Strider (twin barrels -> symmetric lateral z_abs!)
        let strider = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Strider, [340, 20, 100]);
        // 7: EclipseT1 (split Foundry cannons when foundry feature enabled)
        let eclipse =
            sim_core::blast::RangeUnit::of_kind(RangeUnitKind::EclipseT1, [380, 20, 100]);

        let cmd_foot = usize::from(commander.body.legs[0].foot.expect("commander foot"));
        let cmd_arm_seg = commander
            .body
            .segments
            .iter()
            .position(|s| s.attach.turret)
            .unwrap_or(10);
        let meridian_wheel_count = meridian.body.segments.len();
        let fumarole_muzzle = compute_unit_muzzle_local(&fumarole);
        let strider_muzzle = compute_unit_muzzle_local(&strider);
        let has_eclipse_split = eclipse
            .authored_template()
            .and_then(witness::foundry_cannons)
            .is_some();

        // P1-4: Wide turrets must have tight lateral z_half (far smaller than turret half-width).
        let fumarole_half_w =
            f32::from(fumarole.body.vol.nz) * 0.5 * (fumarole.body.mm as f32 / voxel::unit::WORLD_MM as f32);
        assert!(
            fumarole_muzzle[3] < fumarole_half_w * 0.35,
            "Fumarole barrel z_half ({}) must stay strictly narrower than turret cheek half-width ({})",
            fumarole_muzzle[3],
            fumarole_half_w
        );
        assert!(
            strider_muzzle[2] >= 0.0 && strider_muzzle[3] <= 6.0,
            "Strider barrel lateral band must stay tightly bounded: {strider_muzzle:?}"
        );

        // P1-6: Walker foot sole base_y must be <= 0.0 (covering ground-contact sole lp.y <= 0).
        assert!(
            walker_foot_base_y(&commander).is_some_and(|y| y < 0.0),
            "Commander foot base_y must shift below ankle pivot to cover soles"
        );
        assert!(
            walker_foot_base_y(&walker04).is_some_and(|y| y < 0.0),
            "Walker04 foot base_y must shift below ankle pivot to cover soles"
        );

        sim.units = vec![
            tank, commander, walker04, siege, meridian, fumarole, strider, eclipse,
        ];
        let scene = Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        };
        let vxm1 = ArmorBaseKind::Vxm1 { burned: false };

        // P1-1: Tank hull vs turret vs recoiling Foundry cannon tags partition decals cleanly.
        let tank_hull_tag = desired_witness_mesh_tag(
            &Witness(0, Transform::IDENTITY, None, false),
            vxm1,
            Some(&scene),
        )
        .unwrap();
        let tank_turret_tag = desired_witness_mesh_tag(
            &Witness(0, Transform::IDENTITY, None, true),
            vxm1,
            Some(&scene),
        )
        .unwrap();
        let tank_cannon_tag = desired_witness_mesh_tag(
            &Witness(0, Transform::IDENTITY, Some(witness::FOUNDRY_CANNON_0_SEG), true),
            vxm1,
            Some(&scene),
        )
        .unwrap();
        assert_eq!(tank_hull_tag, vehicle_kinematics_tag(0));
        assert_eq!(tank_hull_tag & TAG_FLAG_TURRET, 0);
        assert_eq!(tank_turret_tag, vehicle_turret_tag(0));
        assert_ne!(tank_turret_tag & TAG_FLAG_TURRET, 0);
        assert_eq!(tank_cannon_tag, vehicle_cannon_barrel_tag(0));
        assert_ne!(tank_cannon_tag & TAG_FLAG_NO_DECALS, 0);
        assert_ne!(tank_cannon_tag & TAG_FLAG_BARREL, 0);

        // P1-2: Turret-mounted child segments (Commander arms, Tank smoke tubes) MUST get NO_GROUND_MUD_TAG!
        assert_eq!(
            desired_witness_mesh_tag(
                &Witness(1, Transform::IDENTITY, Some(cmd_arm_seg), true),
                vxm1,
                Some(&scene),
            ),
            Some(NO_GROUND_MUD_TAG),
            "Commander turret-mounted arm segment must NOT get vehicle_turret_tag"
        );
        assert_eq!(
            desired_witness_mesh_tag(
                &Witness(0, Transform::IDENTITY, Some(0), true),
                vxm1,
                Some(&scene),
            ),
            Some(NO_GROUND_MUD_TAG),
            "Tank turret-mounted child accessory must NOT get vehicle_turret_tag"
        );

        // P1-4: Commander & Walker04 root torsos/turrets MUST NOT get TAG_FLAG_BARREL!
        let cmd_root_hull = desired_witness_mesh_tag(
            &Witness(1, Transform::IDENTITY, None, false),
            vxm1,
            Some(&scene),
        )
        .unwrap();
        let cmd_root_turret = desired_witness_mesh_tag(
            &Witness(1, Transform::IDENTITY, None, true),
            vxm1,
            Some(&scene),
        )
        .unwrap();
        let w04_root_turret = desired_witness_mesh_tag(
            &Witness(2, Transform::IDENTITY, None, true),
            vxm1,
            Some(&scene),
        )
        .unwrap();
        assert_eq!(cmd_root_hull, vehicle_elevated_tag(1));
        assert_eq!(cmd_root_hull & TAG_FLAG_BARREL, 0);
        assert_eq!(cmd_root_turret, vehicle_turret_housing_tag(1));
        assert_eq!(cmd_root_turret & TAG_FLAG_BARREL, 0);
        assert_eq!(w04_root_turret & TAG_FLAG_BARREL, 0);
        assert_eq!(
            desired_witness_mesh_tag(
                &Witness(1, Transform::IDENTITY, Some(cmd_foot), false),
                vxm1,
                Some(&scene),
            ),
            Some(vehicle_foot_tag(1))
        );

        // P1-4: ArtilleryTurretT3 omits TAG_FLAG_BARREL from root turret, placing it ONLY on seg 0!
        if scene.sim.units[3].articulated_siege() {
            let siege_root_turret = desired_witness_mesh_tag(
                &Witness(3, Transform::IDENTITY, None, true),
                vxm1,
                Some(&scene),
            )
            .unwrap();
            let siege_barrel = desired_witness_mesh_tag(
                &Witness(3, Transform::IDENTITY, Some(0), true),
                vxm1,
                Some(&scene),
            )
            .unwrap();
            assert_eq!(siege_root_turret, vehicle_turret_housing_tag(3));
            assert_eq!(siege_root_turret & TAG_FLAG_BARREL, 0);
            assert_eq!(siege_barrel, vehicle_siege_barrel_tag(3));
            assert_ne!(siege_barrel & TAG_FLAG_BARREL, 0);
        }

        // P1-4: Split-cannon Foundry units omit TAG_FLAG_BARREL from root turret housing!
        if has_eclipse_split {
            let eclipse_turret = desired_witness_mesh_tag(
                &Witness(7, Transform::IDENTITY, None, true),
                vxm1,
                Some(&scene),
            )
            .unwrap();
            let eclipse_c0 = desired_witness_mesh_tag(
                &Witness(7, Transform::IDENTITY, Some(witness::FOUNDRY_CANNON_0_SEG), true),
                vxm1,
                Some(&scene),
            )
            .unwrap();
            assert_eq!(eclipse_turret, vehicle_turret_housing_tag(7));
            assert_eq!(eclipse_turret & TAG_FLAG_BARREL, 0);
            assert_eq!(eclipse_c0, vehicle_cannon_barrel_tag(7));
            assert_ne!(eclipse_c0 & TAG_FLAG_BARREL, 0);
            assert_ne!(eclipse_c0 & TAG_FLAG_NO_DECALS, 0);
            assert_ne!(eclipse_c0 & TAG_FLAG_ELEVATED, 0);
        }

        // P1-6: Meridian spinning wheel segments MUST stay on NO_GROUND_MUD_TAG!
        for wheel_seg in 0..meridian_wheel_count {
            assert_eq!(
                desired_witness_mesh_tag(
                    &Witness(4, Transform::IDENTITY, Some(wheel_seg), false),
                    vxm1,
                    Some(&scene),
                ),
                Some(NO_GROUND_MUD_TAG),
                "Meridian spinning wheel seg {wheel_seg} must stay on NO_GROUND_MUD_TAG"
            );
        }
    }

    #[test]
    fn wave_a3_p2_fixes_generation_reset_early_return_unit_truncation_and_dome_overflow() {
        use bevy::mesh::MeshTag;
        use bevy::render::storage::ShaderBuffer;
        use render::model::armor_ext::{
            MAX_SHIELD_SLOTS, SHIELD_DOME_OVERFLOW_TAG, SHIELD_IMPACT_IDLE, field_shield_dome_tag,
            read_kinematics_slot, vehicle_decal_slot, vehicle_kinematics_tag,
        };

        // --- Part 1 (P2-1): generation_reset preserved across empty-bank early return AND unit truncation ---
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_asset::<Armor>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .init_resource::<moving::Visual>()
            .add_systems(Last, sync_armor);

        let [clean, off, burned] = {
            let mut mats = app.world_mut().resource_mut::<Assets<StandardMaterial>>();
            std::array::from_fn(|_| mats.add(StandardMaterial::default()))
        };
        app.world_mut()
            .resource_mut::<PbrMaterialBank>()
            .insert_variants(1, clean.clone(), off.clone(), burned.clone());

        let mut sim = BlastRange::new(config(false, false));
        sim.units.clear();
        let mut tank0 = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Tank, [120, 20, 120]);
        tank0.removed.push([10, 6, 8]);
        tank0.revision = 5;
        let mut tank1 = sim_core::blast::RangeUnit::of_kind(RangeUnitKind::Tank, [180, 20, 120]);
        tank1.removed.push([12, 6, 8]);
        tank1.dents.insert([8, 6, 6], 250);
        tank1.revision = 9;
        sim.units.push(tank0);
        sim.units.push(tank1);

        app.insert_resource(Scene {
            sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: false,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });
        let e0 = app
            .world_mut()
            .spawn((
                Witness(0, Transform::IDENTITY, None, false),
                MeshMaterial3d(clean.clone()),
            ))
            .id();
        app.update();

        let kin_h = app
            .world()
            .resource::<Assets<Armor>>()
            .get(&app.world().get::<MeshMaterial3d<Armor>>(e0).unwrap().0)
            .unwrap()
            .extension
            .kinematics
            .clone();
        {
            let bytes = app
                .world()
                .resource::<Assets<ShaderBuffer>>()
                .get(&kin_h)
                .unwrap()
                .data
                .as_deref()
                .unwrap();
            assert_ne!(
                read_kinematics_slot(bytes, vehicle_decal_slot(1, 0).unwrap()).unwrap(),
                Vec4::ZERO,
                "unit 1 must have populated decal before truncation"
            );
        }

        // Truncate `sim.units` within the SAME generation (1): unit 1's decal slots MUST be zeroed!
        app.world_mut().resource_mut::<Scene>().sim.units.truncate(1);
        app.update();
        {
            let bytes = app
                .world()
                .resource::<Assets<ShaderBuffer>>()
                .get(&kin_h)
                .unwrap()
                .data
                .as_deref()
                .unwrap();
            for k in 0..4 {
                assert_eq!(
                    read_kinematics_slot(bytes, vehicle_decal_slot(1, k).unwrap()),
                    Some(Vec4::ZERO),
                    "truncating sim.units must clear stale decal slot {k}"
                );
            }
        }

        // Empty bank during generation bump (1 -> 2), then repopulate bank on next frame:
        // pending `generation_reset` MUST NOT be swallowed and must wipe unit 0's stale slots!
        app.world_mut()
            .resource_mut::<moving::Visual>()
            .set_test_vehicle_kinematics(0, true, 44.0, 0.8);
        app.update();
        {
            let mut bank = app.world_mut().resource_mut::<PbrMaterialBank>();
            bank.entries.clear();
            bank.energy = None;
        }
        app.world_mut().resource_mut::<Scene>().generation = 2;
        app.world_mut().resource_mut::<Scene>().sim.units.clear();
        app.world_mut().entity_mut(e0).despawn();
        app.update(); // early return with empty bank!
        app.world_mut()
            .resource_mut::<PbrMaterialBank>()
            .insert_variants(1, clean, off, burned);
        app.update(); // bank repopulated -> pending_generation_reset executes!
        {
            let bytes = app
                .world()
                .resource::<Assets<ShaderBuffer>>()
                .get(&kin_h)
                .unwrap()
                .data
                .as_deref()
                .unwrap();
            assert_eq!(
                read_kinematics_slot(bytes, vehicle_kinematics_tag(0) as usize),
                Some(SHIELD_IMPACT_IDLE),
                "generation_reset must still wipe kinematics after empty-bank early return"
            );
            for k in 0..4 {
                assert_eq!(
                    read_kinematics_slot(bytes, vehicle_decal_slot(0, k).unwrap()),
                    Some(Vec4::ZERO),
                    "generation_reset must still wipe decal slot {k} after empty-bank early return"
                );
            }
        }

        // --- Part 2 (P2-3): > 127 domes map overflow domes to SHIELD_DOME_OVERFLOW_TAG ---
        let mut dome_app = App::new();
        dome_app
            .add_plugins((
                MinimalPlugins,
                bevy::transform::TransformPlugin,
                bevy::camera::visibility::VisibilityPlugin,
            ))
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<bevy::mesh::skinning::SkinnedMeshInverseBindposes>>()
            .init_resource::<Assets<Armor>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<ShaderBuffer>>()
            .init_resource::<PbrMaterialBank>()
            .insert_resource(PolygonModels(true))
            .add_systems(PostUpdate, sync_field_shield_domes);

        let mut dome_sim = BlastRange::new(config(false, false));
        let cap = dome_sim.shield_tuning().capacity.max(1);
        let dome_total = MAX_SHIELD_SLOTS + 2; // 130 domes: 0..127 slotted, 127..130 overflow
        dome_sim.shields = (0..dome_total)
            .map(|i| sim_core::blast::RangeShield {
                at: [100 + (i as i32) * 10, 20, 100],
                radius: 20,
                charge: cap,
                down: 0,
                hits: 0,
                allied: None,
                owner_unit: None,
            })
            .collect();
        dome_app.insert_resource(Scene {
            sim: dome_sim,
            generation: 1,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });
        dome_app.update();

        let mut q = dome_app.world_mut().query::<(&FieldShieldDome, &MeshTag)>();
        let mut seen = 0usize;
        let last_active_tag = field_shield_dome_tag(MAX_SHIELD_SLOTS - 2);
        for (dome, tag) in q.iter(dome_app.world()) {
            seen += 1;
            if dome.0 < MAX_SHIELD_SLOTS - 1 {
                assert_eq!(tag.0, field_shield_dome_tag(dome.0));
                assert_ne!(tag.0, SHIELD_DOME_OVERFLOW_TAG);
            } else {
                assert_eq!(
                    tag.0, SHIELD_DOME_OVERFLOW_TAG,
                    "overflow dome {} must use SHIELD_DOME_OVERFLOW_TAG",
                    dome.0
                );
                assert_ne!(
                    tag.0, last_active_tag,
                    "overflow dome {} must NEVER alias last active dome slot",
                    dome.0
                );
            }
        }
        assert_eq!(seen, dome_total);
    }

    #[test]
    fn offscreen_shield_dome_hits_do_not_dirty_armor_and_onscreen_updates_same_frame() {
        use bevy::render::storage::ShaderBuffer;

        let mut dome_app = App::new();
        dome_app
            .add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Mesh>()
            .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>()
            .init_asset::<Armor>()
            .init_asset::<StandardMaterial>()
            .init_asset::<ShaderBuffer>()
            .init_resource::<PbrMaterialBank>()
            .insert_resource(PolygonModels(true))
            .add_systems(PostUpdate, sync_field_shield_domes)
            .add_systems(Last, sync_armor);

        let mut dome_sim = BlastRange::new(config(false, false));
        let cap = dome_sim.shield_tuning().capacity.max(1);
        dome_sim.shields = vec![sim_core::blast::RangeShield {
            at: [100, 20, 100],
            radius: 20,
            charge: cap,
            down: 0,
            hits: 0,
            allied: None,
            owner_unit: None,
        }];
        dome_app.insert_resource(Scene {
            sim: dome_sim,
            generation: 1,
            energy: true,
            anni: false,
            paused: false,
            frame: 0,
            finish: 600,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 0,
            camera_sweep: false,
            patrol: 1,
            previous_shell: None,
            fps: 60.0,
            step_us: 0,
            flame: 0,
            realtime: true,
            live_elapsed: 0.0,
            last_capture: 0,
            layout_file: None,
            power: 1000,
            uncovered: false,
            unit_override: None,
            skip_delta: false,
            notice: String::new(),
        });
        dome_app.world_mut().spawn(Camera::default());
        dome_app.update();

        let dome0 = dome_app
            .world_mut()
            .query::<(Entity, &FieldShieldDome)>()
            .iter(dome_app.world())
            .find(|(_, d)| d.0 == 0)
            .map(|(e, _)| e)
            .unwrap();
        dome_app
            .world_mut()
            .entity_mut(dome0)
            .insert(ViewVisibility::HIDDEN);
        dome_app.update();
        dome_app
            .world_mut()
            .resource_mut::<Messages<AssetEvent<Armor>>>()
            .clear();

        // Off-screen dome hit while culled (`ViewVisibility::HIDDEN`) must emit ZERO `AssetEvent::Modified<Armor>`.
        {
            let mut sc = dome_app.world_mut().resource_mut::<Scene>();
            sc.sim.tick += 5;
            sc.sim.shields[0].charge = sc.sim.shields[0].charge.saturating_sub(50);
            sc.sim.shields[0].hits += 1;
        }
        dome_app.update();
        let offscreen_mod_count = dome_app
            .world()
            .resource::<Messages<AssetEvent<Armor>>>()
            .get_cursor()
            .read(dome_app.world().resource::<Messages<AssetEvent<Armor>>>())
            .filter(|ev| matches!(ev, AssetEvent::Modified { .. }))
            .count();
        assert_eq!(
            offscreen_mod_count, 0,
            "off-screen shield dome hits must not fire AssetEvent::Modified<Armor>"
        );

        // Simulate `PostUpdate::CheckVisibility` marking dome 0 visible BEFORE `Last::sync_armor`:
        // `params.w` must update on that exact same frame with zero 1-frame lag.
        {
            let mut sc = dome_app.world_mut().resource_mut::<Scene>();
            sc.sim.tick += 5;
        }
        let expected_t = {
            let s = dome_app.world().resource::<Scene>();
            fire::timeline::seconds(s.sim.tick, s.visual_fraction())
        };
        dome_app.world_mut().run_schedule(PostUpdate);
        dome_app
            .world_mut()
            .entity_mut(dome0)
            .remove::<ViewVisibility>();
        dome_app.world_mut().run_schedule(Last);
        let armor_h = dome_app
            .world()
            .resource::<PbrMaterialBank>()
            .shared
            .shield_armor
            .clone()
            .unwrap();
        let actual_t = dome_app
            .world()
            .resource::<Assets<Armor>>()
            .get(&armor_h)
            .unwrap()
            .extension
            .params
            .w;
        assert!(
            (actual_t - expected_t).abs() < 1e-5,
            "newly visible dome must update params.w on the very same frame in Last::sync_armor (got {actual_t}, expected {expected_t})"
        );
    }
}
