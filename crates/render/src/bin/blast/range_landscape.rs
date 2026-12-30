//! Surface dressing for the escarpments and deposits on the proving ground.
//! The collision surface and gameplay remain the deformable heightfield.
//! A scar that takes out an anchor also takes its visual relief with it.
use super::*;
use render::ground_survey::GroundSurvey;
use render::world_props::pack;

#[path = "range_landscape/beds.rs"]
mod beds;
#[path = "range_landscape/cutbanks.rs"]
mod cutbanks;
#[path = "range_landscape/foreland.rs"]
mod foreland;
#[path = "range_landscape/gravel.rs"]
mod gravel;
#[path = "range_landscape/instancing.rs"]
mod instancing;
#[path = "range_landscape/rim.rs"]
mod rim;
#[path = "range_landscape/scan_normals.rs"]
mod scan_normals;
#[path = "range_landscape/scarp.rs"]
mod scarp;
#[path = "range_landscape/siting.rs"]
mod siting;
#[path = "range_landscape/strata.rs"]
mod strata;
#[path = "range_landscape/talus.rs"]
mod talus;
#[path = "range_landscape/weathered.rs"]
mod weathered;
#[path = "range_landscape/wall.rs"]
mod wall;

const STONE: &[u8] = include_bytes!("../../../../../data/asset-studio/world/range-rocks.bin");
const DIFFUSE: &[u8] =
    include_bytes!("../../../../../data/asset-studio/world/range-rocks-diff.rgba");
const NORMAL: &[u8] =
    include_bytes!("../../../../../data/asset-studio/world/range-rocks-nor_gl.rgba");
const ORM: &[u8] = include_bytes!("../../../../../data/asset-studio/world/range-rocks-arm.rgba");

struct Stone {
    entity: Entity,
    footing: Footing,
    anchor: [i32; 3],
    kind: usize,
    near_radius_sq: f32,
    fine: bool,
}

struct Library {
    profiles: [rim::Profile; 2],
    shapes: [[instancing::PrototypeMesh; 2]; 4],
    debris: talus::Palette,
    materials: [Handle<StandardMaterial>; 6],
}

impl Library {
    fn load(
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        images: &mut Assets<Image>,
    ) -> Self {
        let mut entries = pack::decode(STONE).expect("baked range outcrops");
        // Prepare the two open scans before either the support model or the
        // indexed render prototypes are derived from them. Closed stones,
        // gravel, talus and world-kit meshes are separate assets.
        if wall::enabled() {
            wall::shape(&mut entries);
        }
        if strata::trial().tint {
            strata::tint(&mut entries, DIFFUSE);
        }
        if std::env::var("RTS_RIM_NORMALS").as_deref() == Ok("1") {
            scan_normals::prepare(&mut entries);
        }
        let profiles = std::array::from_fn(|kind| rim::Profile::load(&entries, kind));
        let talus_chip = instancing::PrototypeMesh::register(
            meshes,
            entries.remove("talus").expect("low detail scree").mesh,
        );
        let shapes: [[instancing::PrototypeMesh; 2]; 4] = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let name = format!("outcrop_{i}_{j}");
                instancing::PrototypeMesh::register(
                    meshes,
                    entries.remove(&name).expect("rock mesh").mesh,
                )
            })
        });
        let mut add = |rgba: &[u8], srgb| {
            images.add(render::tex::tile_image(
                render::look::Tile {
                    size: 1024,
                    mips: 11,
                    rgba: rgba.to_vec(),
                },
                srgb,
            ))
        };
        let albedo = add(DIFFUSE, true);
        let normal = add(NORMAL, false);
        let orm = add(ORM, false);
        let colors = [
            [0.91, 0.68, 0.54],
            [0.82, 0.59, 0.48],
            [0.88, 0.77, 0.65],
            [0.81, 0.71, 0.62],
            // Iron-depleted split faces, and dark rubble with a damp patina.
            [0.76, 0.69, 0.61],
            [0.57, 0.52, 0.43],
        ]
        .map(|[r, g, b]| Color::srgb(r, g, b));
        let mut stone = |base_color| {
            materials.add(StandardMaterial {
                base_color,
                base_color_texture: Some(albedo.clone()),
                normal_map_texture: Some(normal.clone()),
                metallic_roughness_texture: Some(orm.clone()),
                occlusion_texture: Some(orm.clone()),
                perceptual_roughness: 1.0,
                reflectance: 0.32,
                ..default()
            })
        };
        let materials = colors.map(&mut stone);
        let chips = [talus_chip, shapes[2][1].clone(), shapes[3][1].clone()];
        let debris = talus::Palette::new(chips, materials.clone());
        Self {
            profiles,
            shapes,
            materials,
            debris,
        }
    }

    /// Update the 6 shared geological rock-tone `StandardMaterial` colors in-place
    /// to match the active map's biome while keeping `Assets<StandardMaterial>` at 6 entries.
    fn apply_biome(&self, biome: grass::BiomeKind, materials: &mut Assets<StandardMaterial>) {
        let palette = biome.rock_palette_srgb();
        for (handle, [r, g, b]) in self.materials.iter().zip(palette) {
            if let Some(mut mat) = materials.get_mut(handle) {
                mat.base_color = Color::srgb(r, g, b);
            }
        }
    }
}

type EditStamp = (usize, u64);

fn edit_stamp(edits: &[voxel::Edit]) -> EditStamp {
    if edits.is_empty() {
        return (0, 0);
    }
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for e in edits {
        for word in [e.x as u64, e.y as u64, e.z as u64, e.mat as u64] {
            h = (h ^ word).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    (edits.len(), h)
}

#[derive(Default)]
pub(super) struct Landscape {
    generation: Option<u64>,
    installed_survey: Option<Arc<GroundSurvey>>,
    visible: bool,
    library: Option<Library>,
    rocks: Vec<Stone>,
    apron: talus::Debris,
    gravel: gravel::Gravel,
    removed: usize,
    tick: u32,
    last_edits: EditStamp,
    last_terrain_revision: u64,
    last_window: TerrainWindow,
}

pub(super) fn hash(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^ (h >> 16)
}

pub(super) fn roll(seed: u32, salt: u32) -> f32 {
    (hash(seed ^ salt) >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[derive(Clone, Copy)]
struct Placement {
    anchor: [i32; 3],
    pose: Transform,
    kind: usize,
    tone: usize,
}

// The same eight points used by seat_boulder in both closed meshes.
const FOOTPRINT: [(f32, f32); 8] = [
    (-0.30, 0.),
    (0.30, 0.),
    (0., -0.31),
    (0., 0.31),
    (-0.21, -0.19),
    (-0.21, 0.19),
    (0.21, -0.19),
    (0.21, 0.19),
];

/// Large rocks can cross a 12.8 m tile boundary by much more than the
/// gravel margin. Retain the buried support voxels, matching each original
/// landing site, independently of camera distance.
struct Footing {
    contacts: [[i32; 3]; 8],
    crosses_tile: bool,
}

impl Footing {
    fn new(sim: &BlastRange, rock: &Placement, profiles: &[rim::Profile; 2]) -> Self {
        let local = if let Some(profile) = profiles.get(rock.kind) {
            profile.contacts
        } else {
            FOOTPRINT.map(|(u, v)| Vec3::new(u, -0.13, v))
        };
        let contacts = local.map(|sample| {
            let p = rock.pose.transform_point(sample).floor().as_ivec3();
            // The authored surface sets the original landing height even
            // when loading after a blast. A neighbouring hill crest may be
            // higher than the buried foot and a loose mound may be lower.
            let cap = ground(sim, p.x, p.z) - 1;
            [p.x, p.y.min(cap).max(0), p.z]
        });
        let tile = gravel::tile(rock.anchor[0], rock.anchor[2]);
        let crosses_tile = contacts.iter().any(|&[x, _, z]| gravel::tile(x, z) != tile);
        Self { contacts, crosses_tile }
    }

    fn intact(&self, sim: &BlastRange) -> bool {
        self.contacts.iter().all(|&[x, y, z]| {
            sim.world.solid(x as u32, y as u32, z as u32)
        })
    }

    fn touched(&self, [x, _, z]: [i32; 3], tiles: &std::collections::BTreeSet<gravel::Key>) -> bool {
        tiles.contains(&gravel::tile(x, z))
            || (self.crosses_tile && self.contacts.iter().any(|&[a, _, b]| {
                tiles.contains(&gravel::tile(a, b))
            }))
    }
}

fn natural(sim: &BlastRange, [x, y, z]: [i32; 3]) -> bool {
    matches!(
        sim_core::blast::material(&sim.world, [x, y - 1, z]),
        1 | 6 | 7 | 8 | 10
    ) && matches!(
        sim_core::blast::material(&sim.world, [x, y, z]),
        0 | 4 | 5 | modding::water::MATERIAL
    )
}

pub(super) fn ground(sim: &BlastRange, x: i32, z: i32) -> i32 {
    sim.world.soil_height(x as u32, z as u32).unwrap_or(0) as i32
}

pub(super) fn downhill(sim: &BlastRange, x: i32, z: i32, r: i32) -> Vec2 {
    Vec2::new(
        (ground(sim, x - r, z) - ground(sim, x + r, z)) as f32,
        (ground(sim, x, z - r) - ground(sim, x, z + r)) as f32,
    ) / (2 * r) as f32
}

// Sample a transect from the road towards the old quarry. A shelf is
// the actual break in slope, not a row of props at a fixed elevation.
#[derive(Clone, Copy, Debug)]
struct Break {
    toe: i32,
    face: i32,
    rise: f32,
}

fn slope_break(mut elevation: impl FnMut(i32) -> i32) -> Option<Break> {
    let line: [i32; 42] = std::array::from_fn(|i| elevation(103 + 5 * i as i32));
    let rise = |i: usize| line[i + 2] - line[i - 2];
    let edge = (4..38).max_by_key(|&i| rise(i))?;
    if rise(edge) < 10 {
        return None;
    }
    let foot = (3..edge).rev().find(|&i| rise(i) < 7).unwrap_or(3);
    Some(Break {
        toe: 103 + 5 * foot as i32,
        face: 103 + 5 * edge as i32,
        rise: rise(edge) as f32 / 20.,
    })
}

// Closed boulders are normalized to a unit box before packing. Test a
// footprint inside both scans, in the tilted local frame. Deep ledges
// which would expose a slab's underside are unsuitable for loose rubble.
fn seat_boulder(pose: &mut Transform, elevation: impl FnMut(i32, i32) -> i32) -> bool {
    pose.scale.x < 4. || seat_contacts(pose, elevation)
}

fn seat_contacts(pose: &mut Transform, mut elevation: impl FnMut(i32, i32) -> i32) -> bool {
    let h = pose.scale.y;
    let mut sink = 0.0f32;
    for (u, v) in FOOTPRINT {
        let base = pose.transform_point(Vec3::new(u, -0.13, v));
        let floor = elevation(base.x.floor() as i32, base.z.floor() as i32);
        sink = sink.max(base.y - floor as f32 + 0.45);
    }
    if sink > 0.28 * h + 0.4 {
        return false;
    }
    pose.translation.y -= sink;
    true
}

fn rockfall_size(i: u32, key: u32, size: f32) -> (f32, f32) {
    let fraction = roll(key, 24);
    let scale = roll(key, 30);
    let (progress, proportion) = match i {
        0 => (0.50 + 0.42 * fraction, 1.0),
        1..=4 => (0.24 + 0.72 * fraction, 0.38 + 0.44 * scale),
        5..=15 => (fraction, 0.19 + 0.41 * scale * scale),
        _ => (fraction * fraction, 0.09 + 0.27 * scale * scale),
    };
    (progress, (size * proportion).max(1.7))
}

fn road_cut(sim: &BlastRange, fields: &GroundSurvey, mut emit: impl FnMut(Placement)) {
    let along = Vec2::splat(std::f32::consts::FRAC_1_SQRT_2);
    let toward = along.perp();
    let centre = Vec2::splat(3760.);
    let place = |s: f32, t: f32| (centre + along * s + toward * t).round().as_ivec2();
    let point = |s, t| {
        let a = place(s, t);
        ground(sim, a.x, a.y)
    };
    for station in (-448i32..382).step_by(18) {
        let seed = hash((station + 1584) as u32 * 24583);
        let r = |k| roll(seed, k);
        let s = station as f32 + 12. * r(1);
        let Some(profile) = slope_break(|t| point(s, t as f32)) else {
            continue;
        };
        let fractured = (profile.rise - 0.45).clamp(0.15, 1.);
        if r(20) > 0.40 + 0.53 * fractured {
            continue;
        }
        // Use the entire runout between the face and the flattening toe.
        // On a broad scree apron those lines can be several metres apart.
        // The first few plates outlast the smaller chips on the slope.
        let size = 9. + (6. + 10. * fractured) * r(21);
        let total = 31 + seed % 29;
        let width = (profile.face - profile.toe) as f32;
        for i in 0..total {
            let key = hash(seed ^ (i + 301));
            let (runout, length) = rockfall_size(i, key, size);
            let across = s + (roll(key, 25) - 0.5) * (13. + runout * (24. + 18. * r(28)));
            let dist = profile.face as f32 - 4. - runout * (width + 9. + 14. * r(23))
                + (roll(key, 22) - 0.5) * 11.;
            if dist < 99. + 0.55 * length {
                continue;
            }
            let [x, z] = place(across, dist).to_array();
            let y = ground(sim, x, z);
            let anchor = [x, y, z];
            if fields.filtered(x, z, 1, 0) * 144. - 64. < length * 0.72 + 11.
                || !natural(sim, anchor)
            {
                continue;
            }
            let slope = downhill(sim, x, z, (length * 0.31).max(4.) as i32);
            if slope.length_squared() > 0.87 {
                continue;
            }
            let normal = Vec3::new(slope.x, 1., slope.y).normalize();
            let rotation = Quat::from_rotation_arc(Vec3::Y, normal)
                * Quat::from_euler(
                    EulerRot::YXZ,
                    roll(key, 31) * std::f32::consts::TAU,
                    roll(key, 32) * 0.37 - 0.14,
                    roll(key, 33) * 0.45 - 0.18,
                );
            let h = length * (0.36 + 0.32 * roll(key, 34));
            let mut pose = Transform {
                translation: Vec3::new(x as f32 + 0.5, y as f32 - h * 0.18, z as f32 + 0.5),
                rotation,
                scale: Vec3::new(length, h, length * (0.53 + 0.4 * roll(key, 35))),
            };
            if !seat_boulder(&mut pose, |u, v| ground(sim, u, v)) {
                continue;
            }
            emit(Placement {
                anchor,
                pose,
                kind: 2 + (key as usize & 1),
                tone: if roll(key, 44) < 0.77 { (key as usize >> 1) & 1 } else { 2 + (key as usize & 1) },
            });
        }
    }
}

/// True when `(x, z)` sits inside a cleared/leveled deployment zone or firing apron
/// where procedural non-PG rocks must stay clear of buildings and unit spawn lanes.
fn in_cleared_zone(layout: Option<&RangeLayout>, x: i32, z: i32) -> bool {
    let Some(layout) = layout else {
        return false;
    };
    if x >= layout.clear_min[0]
        && x < layout.clear_max[0]
        && z >= layout.clear_min[1]
        && z < layout.clear_max[1]
    {
        return true;
    }
    layout
        .zones
        .iter()
        .any(|zone| zone.level.is_some() && zone.contains([x, z], 0))
}

fn gcd_usize(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

fn coprime_near(n: usize, target: usize) -> usize {
    if n <= 1 {
        return 1;
    }
    let start = target.clamp(1, n - 1);
    for delta in 0..n {
        let cand = (start + delta) % n;
        if cand > 0 && gcd_usize(cand, n) == 1 {
            return cand;
        }
    }
    1
}

/// Deterministic 2D coprime permutation parameters over `[0..nx) × [0..nz)` so any prefix
/// visits North/South/East/West quadrants uniformly without scanline cutoff bands.
fn grid_permutation_params(nx: usize, nz: usize) -> (usize, usize, usize) {
    let total = nx * nz;
    let sx = coprime_near(nx, ((nx as f64) * 0.618_033_988_7) as usize);
    let sz = coprime_near(nz, ((nz as f64) * 0.381_966_011_3) as usize);
    let target = ((total as f64) * 0.618_033_988_7) as usize;
    let mut stride = coprime_near(total, target);
    if nx > 4 && total > 1 {
        let lo = nx / 4;
        let hi = nx - lo;
        for delta in 0..total {
            let cand = (target + delta) % total;
            if cand > 0 && gcd_usize(cand, total) == 1 {
                let rem = cand % nx;
                if rem >= lo && rem <= hi {
                    stride = cand;
                    break;
                }
            }
        }
    }
    (stride, sx, sz)
}

#[inline]
fn permuted_grid_index(
    k: usize,
    nx: usize,
    nz: usize,
    stride: usize,
    sx: usize,
    sz: usize,
) -> (usize, usize) {
    let total = (nx * nz) as u64;
    let p = ((k as u64 * stride as u64) % total) as usize;
    let gx = (((p % nx) as u64 * sx as u64) % nx as u64) as usize;
    let gz = (((p / nx) as u64 * sz as u64) % nz as u64) as usize;
    (gx, gz)
}

// Temporary capture switch. Stone materials are installed once, before
// either LOD can be seen. RTS_RIM_TONE=0 keeps the previous assignment.
fn rim_tone_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("RTS_RIM_TONE").as_deref() != Ok("0"))
}

// Match the geological survey used by range_ground. Sky openness alone
// cannot distinguish an iron-rich exposure from a pale broken surface.
fn ledge_tone(oxidation: f32, openness: f32) -> usize {
    if openness < 0.46 {
        5 // sheltered damp crevice
    } else if openness < 0.75 {
        4 // weathered split
    } else if oxidation > 0.64 {
        1 // warm stratum, shared threshold with the adjacent rock
    } else {
        3 // exposed, iron-depleted face
    }
}

/// Same fresh-fracture and runout terms as weathered::scatter, scored
/// within the existing quotas rather than emitting a second set of stones.
fn transported_stone(sample: Option<[u8; 4]>) -> (f32, f32) {
    let [face, fresh, blocks, silt] = sample.unwrap_or_default().map(|v| f32::from(v) / 255.);
    (fresh * (0.6 + 0.4 * face), blocks * (1. - 0.52 * silt))
}

// Auto surveys carry the fitted mound surface and the ordinary rock mask.
// Channel 23 can strengthen that mask, but is not a placement prerequisite.
fn linked_outcrops(layers: u32, layout: Option<&RangeLayout>) -> bool {
    layers >= render::ground_survey::SCREE_LAYERS
        || layout.is_some_and(|map| map.rockbed.is_some())
}

// A frame 11 m wide can occupy most of a small hill. Use the short
// dimension of the supporting outcrop, not the width of the battlefield.
// Separate two exposed lips even where the nominal child would be too small.
fn massif_spacing(map: Option<&RangeLayout>) -> i32 {
    let Some(map) = map else { return 58 };
    let width = map.mounds.iter().map(minor_span).filter(|&s| s >= 96).min();
    let size = map.size[0].max(map.size[2]) as i32;
    width.map_or(58, |s| (s / 4).max(size / 120).clamp(36, 58))
}

fn minor_span(m: &modding::range::RangeMound) -> i32 {
    (m.max[0] - m.min[0]).min(m.max[2] - m.min[2])
}

fn local_span(map: &RangeLayout, x: i32, z: i32) -> Option<f32> {
    map.mounds.iter().filter(|m| {
        x >= m.min[0] && x < m.max[0] && z >= m.min[2] && z < m.max[2]
    }).map(minor_span).min().map(|n| (n as f32 * 0.29).clamp(38., 102.))
}

/// Survey-driven cliff outcrop, talus skirt, and scree-fan rock placement for all non-PG maps.
/// Uses map-relative elevation (`sim.ground_level()`), separate cliff vs scree budgets, per-tile
/// quotas, and 2D coprime grid permutations so 1 km² rocky maps receive uniform coverage across
/// all four quadrants without North-to-South scanline starvation.
fn place_survey_rocks(
    sim: &BlastRange,
    fields: &GroundSurvey,
    stone: &mut impl FnMut(i32, i32, f32, u32, bool) -> Option<Transform>,
) {
    const MAX_SURVEY_STONES: usize = 12_000;
    const MAX_CLIFF_STONES: usize = 5_000;
    const QUOTA_TILE: i32 = 512;
    let [w, d] = fields.size.map(|v| v as i32);
    if w < 96 || d < 96 {
        return;
    }
    let layout = sim.layout.as_ref();
    let linked = linked_outcrops(fields.layers(), layout);
    let base_y = sim.ground_level();
    let volcanic_low = base_y <= 96
        && matches!(
            grass::classify_biome(layout),
            grass::BiomeKind::VolcanicBasalt | grass::BiomeKind::VolcanicCaldera
        );
    let tiles_x = ((w + QUOTA_TILE - 1) / QUOTA_TILE).max(1) as usize;
    let tiles_z = ((d + QUOTA_TILE - 1) / QUOTA_TILE).max(1) as usize;
    let tile_count = (tiles_x * tiles_z).max(1);

    let mut try_stone = |emitted: &mut usize,
                         budget: usize,
                         tile_counts: &mut [u16],
                         tile_cap: u16,
                         x: i32,
                         z: i32,
                         length: f32,
                         seed: u32,
                         face: bool|
     -> Option<Transform> {
        if *emitted >= budget
            || x < 8
            || z < 8
            || x >= w - 8
            || z >= d - 8
            || in_cleared_zone(layout, x, z)
            || grass::on_layout_road(layout, x, z)
            || grass::on_rail_corridor(sim, x, z)
            || fields.channel(x, z, 5, 2) > 0.08
            || fields.service_wear(x, z) > 0.16
        {
            return None;
        }
        let ti = ((z / QUOTA_TILE) as usize) * tiles_x + (x / QUOTA_TILE) as usize;
        if tile_counts[ti] >= tile_cap {
            return None;
        }
        let road_clear = fields.channel(x, z, 1, 0) * 144.0 - 64.0;
        if road_clear < length * 0.65 + 4.0 {
            return None;
        }
        if let Some(pose) = stone(x, z, length, seed, face) {
            *emitted += 1;
            tile_counts[ti] = tile_counts[ti].saturating_add(1);
            Some(pose)
        } else {
            None
        }
    };

    // 1. Steep cliff, canyon-wall, peak, and volcanic-rift rock faces + cliff-foot talus skirts.
    //    Bounded by its own `MAX_CLIFF_STONES` budget, per-tile quota, and 2D coprime permutation.
    let fractured = layout.filter(|map| map.rockbed.is_some_and(|bed| bed.massifs));
    let cliff_step = massif_spacing(fractured);
    let cliff_nx = (((w - 48) + cliff_step - 1) / cliff_step).max(0) as usize;
    let cliff_nz = (((d - 48) + cliff_step - 1) / cliff_step).max(0) as usize;
    let mut cliff_emitted = 0usize;
    let mut cliff_tiles = vec![0u16; tile_count];
    let cliff_tile_cap = ((MAX_CLIFF_STONES / tile_count) * 4)
        .max(80)
        .min(u16::MAX as usize) as u16;
    if cliff_nx > 0 && cliff_nz > 0 {
        let (stride, sx, sz) = grid_permutation_params(cliff_nx, cliff_nz);
        for k in 0..(cliff_nx * cliff_nz) {
            if cliff_emitted >= MAX_CLIFF_STONES {
                break;
            }
            let (gx, gz) = permuted_grid_index(k, cliff_nx, cliff_nz, stride, sx, sz);
            let x0 = 24 + gx as i32 * cliff_step;
            let z0 = 24 + gz as i32 * cliff_step;
            let seed = hash((x0 as u32).wrapping_mul(65536) ^ (z0 as u32) ^ 0x41a7_3c19);
            let r = |i| roll(seed, i);
            let x = x0 + (r(1) * (cliff_step - 4) as f32) as i32;
            let z = z0 + (r(2) * (cliff_step - 4) as f32) as i32;
            let rock = fields.channel(x, z, 2, 1);
            let (fracture, _) = transported_stone(fields.cell(x, z, render::ground_survey::SCREE_LAYERS - 1));
            let rock = rock.max(fracture);
            if rock < 0.34 {
                continue;
            }
            let cliff = downhill(sim, x, z, 20);
            let slope = cliff.length();
            if slope < 0.24 {
                continue;
            }
            let down = cliff / slope;
            let local = fractured.and_then(|map| local_span(map, x, z));
            if slope > 0.48 && rock > 0.42 && r(20) < 0.88 {
                let span = local.map_or_else(
                    || 44.0 + 70.0 * r(24),
                    |cap| 31. + (cap - 31.) * (0.24 + 0.76 * r(24)),
                );
                let parent = try_stone(
                    &mut cliff_emitted,
                    MAX_CLIFF_STONES,
                    &mut cliff_tiles,
                    cliff_tile_cap,
                    x,
                    z,
                    span,
                    seed,
                    true,
                );
                let child = span * (0.42 + 0.30 * r(34));
                // Profile::exposed requires at least 31 dm after fitting.
                let child = if linked { child.max(31.) } else { child };
                // A ledge splits across the fall line. Keep the two lips
                // overlapping, outside the exclusion radius of their cores.
                let joint = parent.filter(|_| linked && layout.is_some() && strata::trial().joints);
                let step = if let Some(pose) = joint {
                    strata::neighbour(pose, child, r(33))
                } else if linked {
                    siting::along_strike(down, span, child, r(33))
                } else {
                    down.perp() * span * (r(33) - 0.5)
                };
                let (a, b) = (x + step.x as i32, z + step.y as i32);
                if !linked
                    || (a >= 8 && b >= 8 && a < w - 8 && b < d - 8
                        && downhill(sim, a, b, 14).dot(down) > 0.44
                        && fields.channel(a, b, 2, 1).max(
                            fields.channel(a, b, render::ground_survey::SCREE_LAYERS - 1, 0),
                        ) > 0.32)
                {
                    let _ = try_stone(
                        &mut cliff_emitted,
                        MAX_CLIFF_STONES,
                        &mut cliff_tiles,
                        cliff_tile_cap,
                        a,
                        b,
                        child,
                        if joint.is_some() {
                            // Along a shared joint, cross a broad plate with a thinner seam.
                            (hash(seed ^ 220) & !1) | ((seed ^ 1) & 1)
                        } else {
                            hash(seed ^ 220)
                        },
                        true,
                    );
                }
            }
            // Trace fall line down to the shelf/toe for natural talus boulder skirts.
            let mut centre = Vec2::new(x as f32, z as f32);
            if slope > 0.50 {
                for _ in 0..8 {
                    let grad = downhill(sim, centre.x as i32, centre.y as i32, 10);
                    if grad.length_squared() < 0.24 {
                        break;
                    }
                    centre += 10.0 * grad.normalize();
                }
            }
            let (fx, fz) = (centre.x as i32, centre.y as i32);
            let foot_slope = downhill(sim, fx, fz, 11).length();
            if foot_slope <= 0.72
                && r(21) < 0.24 + 0.38 * rock + 0.22 * slope.min(1.0)
            {
                let size = local.map_or_else(
                    || 8.5 + 30.0 * r(32).powi(2),
                    |cap| 5.0 + cap * 0.32 * r(32).powi(2),
                );
                let _ = try_stone(
                    &mut cliff_emitted,
                    MAX_CLIFF_STONES,
                    &mut cliff_tiles,
                    cliff_tile_cap,
                    fx,
                    fz,
                    size,
                    hash(seed ^ 71),
                    false,
                );
                for i in 0..(3 + seed % 5) {
                    let dist = size * (0.28 + r(78 + i) * 0.96);
                    let across = size * (r(110 + i) - 0.5) * 1.6;
                    let a = fx + (down.x * dist - down.y * across) as i32;
                    let b = fz + (down.y * dist + down.x * across) as i32;
                    let _ = try_stone(
                        &mut cliff_emitted,
                        MAX_CLIFF_STONES,
                        &mut cliff_tiles,
                        cliff_tile_cap,
                        a,
                        b,
                        (size * (0.11 + r(160 + i).powi(2) * 0.42)).max(2.1),
                        hash(seed ^ i ^ 41),
                        false,
                    );
                }
            }
        }
    }

    // 2. Survey scree fans, rocky shorelines, and footslope angular gravel clusters.
    //    Always receives `>= 7,000` guaranteed stones (`MAX_SURVEY_STONES - cliff_emitted`)
    //    distributed uniformly via 2D coprime permutation and independent per-tile quotas.
    let scree_budget = MAX_SURVEY_STONES.saturating_sub(cliff_emitted);
    let scree_step = 42i32;
    let scree_nx = (((w - 48) + scree_step - 1) / scree_step).max(0) as usize;
    let scree_nz = (((d - 48) + scree_step - 1) / scree_step).max(0) as usize;
    let mut scree_emitted = 0usize;
    let mut scree_tiles = vec![0u16; tile_count];
    let scree_tile_cap = ((scree_budget / tile_count) * 4)
        .max(112)
        .min(u16::MAX as usize) as u16;
    if scree_nx > 0 && scree_nz > 0 {
        let (stride, sx, sz) = grid_permutation_params(scree_nx, scree_nz);
        for k in 0..(scree_nx * scree_nz) {
            if scree_emitted >= scree_budget {
                break;
            }
            let (gx, gz) = permuted_grid_index(k, scree_nx, scree_nz, stride, sx, sz);
            let x0 = 24 + gx as i32 * scree_step;
            let z0 = 24 + gz as i32 * scree_step;
            let key = hash((x0 as u32).wrapping_mul(65536) ^ (z0 as u32) ^ 0x9191_5d37);
            let r = |i| roll(key, i);
            let x = x0 + (r(1) * scree_step as f32) as i32;
            let z = z0 + (r(2) * scree_step as f32) as i32;
            let (_, coarse) = transported_stone(fields.cell(x, z, render::ground_survey::SCREE_LAYERS - 1));
            let scree = fields.channel(x, z, 4, 1).max(coarse);
            let rock = fields.channel(x, z, 2, 1);
            let fringe = fields.channel(x, z, 4, 2);
            let y = ground(sim, x, z);
            let rel_elev = (y - base_y).abs();
            let rocky_shelf = (volcanic_low && rock > 0.48) || (rel_elev >= 16 && rock > 0.36);
            let supply = scree.max(rock * 0.72).max(fringe * rock * 0.95);
            if (supply < 0.22 && !rocky_shelf) || r(3) > 0.08 + 0.42 * supply {
                continue;
            }
            let fall = downhill(sim, x, z, 20)
                .try_normalize()
                .unwrap_or_else(|| Vec2::from_angle(r(11) * std::f32::consts::TAU));
            let span = (6.0 + 18.0 * supply) * (0.38 + 0.72 * r(7).powi(2));
            let count = 3 + key % 5;
            for j in 0..count {
                let travel = if j == 0 { 0.0 } else { r(40 + j).sqrt() };
                let at = fall * (travel - 0.20) * 28.0
                    + fall.perp() * (r(70 + j) - 0.5) * (6.0 + 32.0 * travel);
                let a = x + at.x as i32;
                let b = z + at.y as i32;
                let size = if j == 0 {
                    span
                } else {
                    (span * (0.14 + r(100 + j).powi(2) * 0.58) * (1.0 - 0.35 * travel)).max(2.0)
                };
                let _ = try_stone(
                    &mut scree_emitted,
                    scree_budget,
                    &mut scree_tiles,
                    scree_tile_cap,
                    a,
                    b,
                    size,
                    hash(key ^ (j + 311)),
                    false,
                );
            }
        }
    }
}

// A closed boulder models an outcrop, even when its parent mound spans
// an entire hill. Keep the physical silhouette of large mounds visible.
// RangeMound's squared ellipse loses height as 2*r²-r⁴ near the crest.
// Reduce pitch and roll with the radius since the tangent there is flatter.
fn mound_outcrop(size: Vec3, short_side: u32) -> (Vec3, f32) {
    let limit = 64.0_f32.min(short_side as f32 * 0.10);
    let fraction = (limit / size.max_element()).min(1.);
    let mut crest = size * fraction;
    crest.y *= (2. * fraction).min(1.);
    (crest, fraction)
}

fn mound_pose(
    [x, top, z]: [i32; 3],
    size: Vec3,
    seed: u32,
    short_side: u32,
    structural: bool,
    elevation: impl FnMut(i32, i32) -> i32,
) -> Option<Transform> {
    let yaw = (roll(seed, 1) - 0.5) * 1.33
        + if seed & 1 == 1 {
            std::f32::consts::PI
        } else {
            0.
        };
    // Keep the widest ring of each scan in contact with the
    // ground on both sides, including the low water-facing edge.
    let sign = if seed & 2 == 0 { 1. } else { -1. };
    let roll_x = sign * (0.12 + roll(seed, 2) * 0.23);
    let roll_z = (roll(seed, 3) - 0.5) * 0.47;
    let (crest, fraction) = mound_outcrop(size, short_side);
    let mut pose = Transform {
        translation: Vec3::new(x as f32 + 0.5, top as f32 - 0.52 * crest.y, z as f32 + 0.5),
        rotation: Quat::from_euler(EulerRot::YXZ, yaw, roll_x * fraction, roll_z * fraction),
        scale: crest * Vec3::new(0.97, 1.08, 0.88),
    };
    if (fraction < 1. || structural) && (crest.y < 1. || !seat_boulder(&mut pose, elevation)) {
        return None;
    }
    Some(pose)
}

fn place(
    sim: &BlastRange,
    fields: &GroundSurvey,
    profiles: &[rim::Profile; 2],
    pg_authored: bool,
    mut emit: impl FnMut(Placement),
) {
    if pg_authored {
        road_cut(sim, fields, &mut emit);
    }
    let independent = sim.layout.as_ref().filter(|_| !pg_authored);
    let weathering = fields.layers() >= render::ground_survey::SCREE_LAYERS;
    let linked = linked_outcrops(fields.layers(), independent);
    let clearance = independent.map(|map| (map, siting::Clearance::new(sim, map)));
    let clear = |pose: &Transform, extent: Vec3| {
        clearance.as_ref().is_none_or(|(map, sites)| {
            // Leave the implicit woodland of legacy sandboxes unchanged.
            let stems = linked || map.scattered_forest || map.forest_regions.is_some();
            sites.clear(map, pose, extent, stems)
        })
    };
    // The small elliptical rock mounds around the eastern pool (PG) or quarry
    // outcrops (`range-quarries.ron`) have real collision. Fit a closed scan
    // to each one, keyed to its own destructible crest.
    if let Some(layout) = &sim.layout {
        for &idx in &layout.rock_mounds {
            let Some(mound) = layout.mounds.get(idx as usize) else {
                continue;
            };
            let [x, _, z] = std::array::from_fn(|i| (mound.min[i] + mound.max[i]) / 2);
            // Preserve the physical skyline. A closed scan centred on
            // every large summit reads as a repeated cap, even when buried.
            if independent.is_some()
                && layout.rockbed.is_some_and(|bed| bed.massifs)
                && minor_span(mound) >= 96
            {
                continue;
            }
            let top = mound.max[1];
            let anchor = [x, top, z];
            if ground(sim, x, z) != top || !natural(sim, anchor) {
                continue;
            }
            let seed = hash((x as u32) ^ (z as u32).rotate_left(16));
            let size = Vec3::from_array(std::array::from_fn(|i| {
                (mound.max[i] - mound.min[i]) as f32
            }));
            let short_side = layout.size[0].min(layout.size[2]);
            let Some(pose) = mound_pose(anchor, size, seed, short_side, layout.rockbed.is_some(), |u, v| {
                ground(sim, u, v)
            }) else {
                continue;
            };
            if !clear(&pose, Vec3::splat(0.5))
                || (independent.is_some() && grass::is_water_submerged(sim, x, top, z))
            {
                continue;
            }
            emit(Placement {
                anchor,
                pose,
                kind: 2 + ((seed >> 5) & 1) as usize,
                tone: [3, 4, 5, 5][(seed >> 11) as usize % 4],
            });
        }
    }
    #[derive(PartialEq)]
    enum Site {
        Loose,
        Outcrop,
        Headland,
        Weathered,
    }
    let area_tone = rim_tone_enabled() && fields.layers() > 8;
    let mut cover = weathered::Cover::default();
    let joints = linked && independent.is_some() && strata::trial().joints;
    let mut fit = |x: i32, z: i32, length: f32, seed: u32, face: bool, site: Site| -> Option<Transform> {
        if site == Site::Weathered && !cover.clear(x, z, length) {
            return None;
        }
        let y = ground(sim, x, z);
        let anchor = [x, y, z];
        if y < 1 || !natural(sim, anchor) {
            return None;
        }
        if independent.is_some() && grass::is_water_submerged(sim, x, y, z) {
            return None;
        }
        let r = |i| roll(seed, i);
        let slope = downhill(sim, x, z, (length * 0.26).clamp(3., 25.) as i32);
        let steep = slope.length();
        let kind = (if face { 0 } else { 2 }) + (seed as usize & 1);
        let mut centre = Vec3::new(x as f32 + 0.5, y as f32, z as f32 + 0.5);
        let (rotation, scale) = if face {
            let floor = |p: Vec3| ground(sim, p.x.floor() as i32, p.z.floor() as i32) as f32;
            if joints {
                let dip = strata::dip(kind, steep, seed);
                profiles[kind].ledge_dip(&mut centre, slope, length, seed, dip, floor)?
            } else {
                profiles[kind].ledge(&mut centre, slope, length, seed, kind, floor)?
            }
        } else {
            // Loose stone comes to rest on shelves or at the foot of the wall.
            // High-angle faces are occupied by the bedrock mesh alone.
            if steep > 0.78 || (length > 32. && steep > 0.52) {
                return None;
            }
            let up = Vec3::new(slope.x, 1., slope.y).normalize();
            let tilt = Quat::from_rotation_arc(Vec3::Y, Vec3::Y.lerp(up, 0.70).normalize());
            let h = length * (0.28 + 0.29 * r(2));
            let size = Vec3::new(length, h, length * (0.48 + 0.51 * r(4)));
            centre.y -= h * (r(3) * 0.11 + 0.065) + length * steep * 0.048;
            let turn = Quat::from_euler(
                EulerRot::YXZ,
                r(1) * std::f32::consts::TAU,
                r(8) * 0.55 - 0.27,
                r(9) * 0.34 - 0.17,
            );
            (tilt * turn, size)
        };
        let margin = fields.channel(x, z, 4, 2);
        let tone = if face && matches!(site, Site::Headland | Site::Weathered) {
            ledge_tone(fields.filtered(x, z, 5, 3), fields.filtered(x, z, 8, 3))
        } else if !face && r(169) < 0.16 + 0.53 * margin {
            4 + (hash(seed ^ 202) % 2) as usize
        } else if fields.channel(x, z, 5, 3) > 0.64 {
            (hash(seed) % 2) as usize
        } else {
            2 + (hash(seed) % 2) as usize
        };
        let mut pose = Transform {
            translation: centre,
            rotation,
            scale,
        };
        // A visible edge breaks the skyline. A flush plate merely adds a
        // draw call and risks fighting the terrain when viewed along strike.
        if site != Site::Loose && face {
            let profile = &profiles[kind];
            let floor = |p: Vec3| ground(sim, p.x.floor() as i32, p.z.floor() as i32) as f32;
            if site == Site::Weathered && !weathered::seat(&mut pose, profile.lips, floor) {
                return None;
            }
            if !profile.exposed(pose.translation, rotation, scale, floor)
                || (pg_authored && sim.layout.as_ref().is_some_and(|map| {
                    !cutbanks::clear_of_roads(map, pose.translation, rotation, scale * profile.extent)
                }))
            {
                return None;
            }
        }
        if !face {
            let floor = |u, v| ground(sim, u, v);
            // On a stepped face even a small loose stone can cross a joint.
            let seated = if independent.is_some_and(|m| m.rockbed.is_some_and(|b| b.massifs)) {
                seat_contacts(&mut pose, floor)
            } else {
                seat_boulder(&mut pose, floor)
            };
            if !seated {
                return None;
            }
        }
        // Fit first. Both open LODs share a conservative extent, while
        // the closed boulders and crest stones use a centred unit box.
        let extent = profiles.get(kind).map_or(Vec3::splat(0.5), |p| p.extent);
        if !clear(&pose, extent) {
            return None;
        }
        if linked {
            let width = if joints && face { strata::reserve(pose.scale.x) } else { length };
            cover.mark(x, z, width);
        }
        // Open faces all share the same scan basis, including hand-placed
        // ledges, headlands, road cuts and the independent survey pass.
        // Only the final fitted footprint is relevant. Never move a lip.
        let tone = if area_tone && face {
            profiles[kind].tone(fields, &pose).unwrap_or(tone)
        } else {
            tone
        };
        emit(Placement {
            anchor,
            pose,
            kind,
            tone,
        });
        Some(pose)
    };
    if let Some(map) = sim.layout.as_ref().filter(|_| pg_authored) {
        let open = |x, z| {
            !in_cleared_zone(Some(map), x, z)
                && !grass::on_layout_road(Some(map), x, z)
                && !grass::on_rail_corridor(sim, x, z)
        };
        let mut place_bed = |x, z, size, seed, face, site| {
            open(x, z)
                && beds::intact(map, x, z, ground(sim, x, z))
                && fit(x, z, size, seed, face, site).is_some()
        };
        beds::scatter(fields, sim.ground_level(), |x, z, size, seed, face| {
            place_bed(x, z, size, seed, face, Site::Outcrop)
        });
        beds::headland(fields, map, |x, z, size, seed, face| {
            place_bed(x, z, size, seed, face, Site::Headland)
        });
        cutbanks::scatter(fields, map, |x, z, size, seed, face| {
            open(x, z)
                && cutbanks::bed_y(map, x, z) == Some(ground(sim, x, z))
                && fit(x, z, size, seed, face, Site::Outcrop).is_some()
        });
    }
    if !pg_authored {
        place_survey_rocks(sim, fields, &mut |x, z, length, seed, face| {
            let site = if face && linked { Site::Weathered } else { Site::Loose };
            fit(x, z, length, seed, face, site)
        });
        return;
    }
    let mut stone = |x, z, length, seed, face| fit(x, z, length, seed, face, Site::Loose).is_some();
    // The cleft on the west wall and the low northern bench are
    // exposed to the water. Overlap the broken beds along their strike.
    for (x, z, span) in [
        (3170, 4355, 66.),
        (3163, 4338, 59.),
        (3190, 4388, 44.),
        (3194, 4318, 32.),
        (3204, 4286, 64.),
        (3213, 4299, 28.),
        (3166, 4354, 48.),
        (3175, 4358, 33.),
        (3220, 4310, 46.),
        (3206, 4324, 32.),
        (3246, 4306, 53.),
        (3243, 4265, 70.),
        (3247, 4251, 44.),
        (3245, 4364, 43.),
        (3356, 4548, 49.),
        (3385, 4542, 63.),
        (3406, 4538, 52.),
        (3426, 4518, 46.),
        (3446, 4505, 64.),
        (3466, 4496, 34.),
        (3483, 4509, 43.),
        (3519, 4531, 48.),
        (3569, 4482, 44.),
    ] {
        let seed = hash(x as u32 * 1871 + z as u32);
        stone(x, z, span, seed, true);
        stone(x + 7, z - 5, span * 0.66, hash(seed), true);
    }
    for (x0, z0, x1, z1) in [(2640, 3760, 3880, 4920), (4470, 4220, 6810, 5060)] {
        for z0 in (z0..z1).step_by(43) {
            for x0 in (x0..x1).step_by(46) {
                let seed = hash(x0 as u32 ^ (z0 as u32 * 65536));
                let x = x0 + (seed % 43) as i32;
                let z = z0 + ((seed >> 8) % 41) as i32;
                if (5200..5850).contains(&x) && z < 4330 {
                    continue;
                }
                let y = ground(sim, x, z);
                let cliff = downhill(sim, x, z, 20);
                let slope = cliff.length();
                if y < 311 || slope < 0.115 {
                    continue;
                }
                let r = |i| roll(seed, i);
                let down = cliff.normalize();
                if slope > 0.50 && r(20) < 0.96 {
                    let span = 57. + 81. * r(24);
                    stone(x, z, span, seed, true);
                    let step = down.perp() * span * (r(33) - 0.5);
                    stone(
                        x + step.x as i32,
                        z + step.y as i32,
                        span * (0.39 + 0.33 * r(34)),
                        hash(seed ^ 220),
                        true,
                    );
                }
                // Follow the fall line until the slope eases. Stalled
                // stones make a skirt of debris instead of studs on the rock.
                let mut centre = Vec2::new(x as f32, z as f32);
                if slope > 0.55 {
                    for _ in 0..10 {
                        let grad = downhill(sim, centre.x as i32, centre.y as i32, 10);
                        if grad.length_squared() < 0.28 {
                            break;
                        }
                        centre += 10. * grad.normalize();
                    }
                }
                let (x, z) = (centre.x as i32, centre.y as i32);
                let slope = downhill(sim, x, z, 11).length();
                if slope > 0.73
                    || ground(sim, x, z) <= 308
                    || ((5180..5860).contains(&x) && z < 4310)
                    || r(21) > 0.32 + 0.36 * slope + 0.26 * cliff.length().min(1.0)
                {
                    continue;
                }
                let size = 9. + 36. * r(32).powi(2);
                stone(x, z, size, hash(seed), false);
                for i in 0..(5 + seed % 6) {
                    let dist = size * (0.26 + r(78 + i) * 0.94);
                    let across = size * (r(110 + i) - 0.5) * 1.7;
                    let a = x + (down.x * dist - down.y * across) as i32;
                    let b = z + (down.y * dist + down.x * across) as i32;
                    if ground(sim, a, b) > 298 && !((5180..5860).contains(&a) && b < 4310) {
                        stone(
                            a,
                            b,
                            size * (0.09 + r(160 + i).powi(2) * 0.41),
                            hash(seed ^ i ^ 41),
                            false,
                        );
                    }
                }
            }
        }
    }
    // Follow the deposited mass, including pockets midway down a cliff.
    // The survey already excludes deep water and graded roads. Recheck
    // individual pebbles against the live substrate at their own anchors.
    for (x0, z0, x1, z1) in [(2610, 3720, 3950, 4860), (4470, 4220, 6810, 5060)] {
        for u in (x0..x1).step_by(23) {
            for v in (z0..z1).step_by(23) {
                let key = hash(u as u32 * 65536 + v as u32 + 9191);
                let r = |i| roll(key, i);
                let x = u + (23. * r(1)) as i32;
                let z = v + (23. * r(2)) as i32;
                let mass = fields.channel(x, z, 4, 1);
                if mass < 0.23 + 0.68 * r(3) || fields.channel(x, z, 1, 0) < 0.58 {
                    continue;
                }
                // Follow the steep wall behind the deposit. Use a random
                // rotation only for detached deposits on a flat terrace.
                let fall = downhill(sim, x, z, 26)
                    .try_normalize()
                    .unwrap_or_else(|| Vec2::from_angle(r(11) * std::f32::consts::TAU));
                let span = (14. + 24. * mass) * (0.32 + 0.81 * r(7).powi(2));
                for k in 0..(5 + key % 6) {
                    let travel = if k == 0 { 0. } else { r(40 + k).sqrt() };
                    let at = fall * (travel - 0.23) * 36.
                        + fall.perp() * (r(70 + k) - 0.5) * (7. + 44. * travel);
                    let a = x + at.x as i32;
                    let b = z + at.y as i32;
                    let size = if k == 0 {
                        span
                    } else {
                        span * (0.13 + r(100 + k).powi(2) * 0.61) * (1. - 0.38 * travel)
                    };
                    let clear = fields.channel(a, b, 1, 0) * 144. - 64.;
                    if clear < size * 0.71
                        || fields.channel(a, b, 4, 2) > 0.95
                        || ground(sim, a, b) < 282
                        || ((5180..5860).contains(&a) && b < 4310)
                    {
                        continue;
                    }
                    stone(a, b, size, hash(key ^ (k + 311)), false);
                }
            }
        }
    }
    // Continue the road cuts above the valley. The wide open scans are
    // reserved for the steepest parts, with small closed stones below.
    for (x0, z0, x1, z1) in [
        (1460, 3260, 2670, 6740),
        (2540, 4940, 7100, 7700),
        (3630, 4100, 4580, 4920),
        (3650, 3020, 4560, 3720),
    ] {
        for z0 in (z0..z1).step_by(93) {
            for x0 in (x0..x1).step_by(86) {
                let seed = hash(x0 as u32 * 65536 + z0 as u32);
                let x = x0 + (seed % 85) as i32;
                let z = z0 + ((seed >> 13) % 91) as i32;
                let y = ground(sim, x, z);
                if y < 350 || fields.channel(x, z, 1, 0) < 0.79 {
                    continue;
                }
                let fall = downhill(sim, x, z, 27);
                if fall.length_squared() > 0.36 {
                    let span = 78. + 102. * roll(seed, 451);
                    stone(x, z, span, seed, true);
                    let step = fall.normalize().perp() * span * (roll(seed, 77) - 0.5);
                    stone(
                        x + step.x as i32,
                        z + step.y as i32,
                        span * 0.52,
                        hash(seed ^ 125),
                        true,
                    );
                } else if fields.channel(x, z, 4, 1) > 0.26 {
                    stone(x, z, 19. + 29. * roll(seed, 9), seed, false);
                }
            }
        }
    }
    // A fan of angular gravel follows each hollow. Leave the hard
    // running surface, foundations and firing lanes clear.
    for (x0, z0, x1, z1, spacing) in [
        (2230, 3080, 4540, 5750, 48),
        (3090, 4100, 3760, 4540, 18),
        (3820, 3080, 4330, 3730, 32),
        (4780, 3670, 5100, 3940, 22),
        (4340, 4720, 6890, 6310, 69),
    ] {
        for z0 in (z0..z1).step_by(spacing) {
            for x0 in (x0..x1).step_by(spacing) {
                let seed = hash(x0 as u32 * 65536 + z0 as u32 + 1319);
                let r = |i| roll(seed, i);
                let x = x0 + (r(1) * spacing as f32) as i32;
                let z = z0 + (r(2) * spacing as f32) as i32;
                let shore = fields.channel(x, z, 4, 2);
                let debris = fields.channel(x, z, 4, 1);
                let verge = fields.channel(x, z, 1, 0);
                if verge < 0.44 || r(7) > 0.062 + 0.29 * debris + 0.41 * shore {
                    continue;
                }
                let direction = r(8) * std::f32::consts::TAU;
                let axis = Vec2::from_angle(direction);
                let size = 3.8 + (8.5 + debris * 10.0 + shore * 5.0) * r(9).powi(2);
                let count = 3 + seed % 6;
                for i in 0..count {
                    let length = if i == 0 {
                        size
                    } else {
                        size * (0.14 + 0.66 * r(11 + i).powi(3))
                    };
                    let spread = axis * ((r(24 + i) - 0.5) * size * 4.8)
                        + axis.perp() * ((r(48 + i) - 0.5) * size * 2.7);
                    let a = x + spread.x as i32;
                    let b = z + spread.y as i32;
                    let edge = (fields.channel(a, b, 1, 0) * 144.0 - 64.0).max(0.);
                    if edge < length * 0.67
                        || ground(sim, a, b) < 255
                        || grass::on_layout_road(sim.layout.as_ref(), a, b)
                        || grass::on_rail_corridor(sim, a, b)
                    {
                        continue;
                    }
                    stone(a, b, length, hash(seed ^ (i + 621)), false);
                }
            }
        }
    }
    // Loose scree along the firing berms. Sizes stay below the height
    // of a tyre, keeping the top of each bank and the lanes readable.
    for z in (3730..4270).step_by(19) {
        for x in (5250..5870).step_by(24) {
            let seed = hash(x as u32 * 65536 + z as u32);
            if roll(seed, 1) > 0.21 || !range_scrub::disturbed_bank(x, z) {
                continue;
            }
            for i in 0..(2 + seed % 5) {
                let key = hash(seed ^ i);
                let px = x + (roll(key, 10) * 31.0 - 15.0) as i32;
                let pz = z + (roll(key, 11) * 64.0 - 32.0) as i32;
                if range_scrub::disturbed_bank(px, pz) && ground(sim, px, pz) > 273 {
                    stone(px, pz, 2.1 + 8.7 * roll(key, 12).powi(2), key, false);
                }
            }
        }
    }
    let map_size = [sim.size()[0] as i32, sim.size()[2] as i32];
    foreland::scatter_in(
        map_size,
        |x, z| (ground(sim, x, z) - sim.ground_level(), downhill(sim, x, z, 10)),
        |x, z, size, seed, face| {
            let _ = stone(x, z, size, seed, face);
        },
    );
    // A few asymmetric spits, not a continuous necklace around the water.
    for (x, z, scale) in [
        (3321, 4314, 26),
        (3359, 4250, 13),
        (3470, 4414, 17),
        (3550, 4357, 31),
        (3579, 4286, 20),
        (3338, 4376, 29),
        (3276, 4244, 19),
        (3623, 4210, 12),
        (4917, 3776, 13),
        (5009, 3798, 10),
        (4941, 3857, 13),
        (5019, 3836, 8),
    ] {
        let seed = hash(x as u32 + z as u32 * 10000);
        for i in 0..21 {
            let r = |n| roll(hash(seed ^ i), n);
            let a = (r(2) - 0.5) * scale as f32 * 3.0;
            let b = (r(3) - 0.5) * scale as f32 * 1.4;
            let length = if i == 0 {
                scale as f32
            } else {
                scale as f32 * (0.065 + 0.61 * r(4).powi(3))
            };
            stone(
                x + a as i32,
                z + (b + a * 0.4) as i32,
                length,
                hash(seed ^ i),
                false,
            );
        }
    }
    if let Some(map) = sim.layout.as_ref().filter(|_| weathering) {
        weathered::scatter(fields, map, |x, z, width, seed, face| {
            if !in_cleared_zone(Some(map), x, z)
                && !grass::on_layout_road(Some(map), x, z)
                && !grass::on_rail_corridor(sim, x, z)
                && beds::intact(map, x, z, ground(sim, x, z))
            {
                let _ = fit(x, z, width, seed, face, Site::Weathered);
            }
        });
    }
}

pub(super) fn publish(
    mut commands: Commands,
    scene: Res<Scene>,
    gas: Res<GasInput>,
    mood: Option<Res<render::world_light::Mood>>,
    streaming: Res<streaming::Streaming>,
    camera: Query<(&Transform, &Projection), With<GasCamera>>,
    mut state: Local<Landscape>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let mut cut = streaming.rebase_lod(gas.window);
    let legacy = (gas.params.world_quality.z <= 0.5 && gas.params.world_quality.x <= 0.5)
        || mood.as_deref() == Some(&render::world_light::Mood::Legacy);
    let survey = gas.ground_survey.as_ref().filter(|_| !legacy);
    let visible = survey.is_some()
        && gas.params.world_quality.x > 0.5
        && gas.params.look.y == 0.0
        && gas.params.section.truncate().length_squared() < 0.5;
    // Metric overlays change the shading tier, not the location of a bed.
    let pg_authored = survey.is_some_and(|pack| world_quality::reference_terrain(pack));
    let state = &mut *state;
    // Mirror `range_fringes::Patches::sync`: keep boulders, gravel, and talus
    // installed when `world_quality::publish` drops `world_quality.x` to `0.0`
    // on metric overlays (`look.y != 0.0`) or laboratory section cuts, tearing
    // down only on `scene.generation` / `GroundSurvey` change, rewind, or `Mood::Legacy`.
    let teardown = state.generation.is_some()
        && (state.generation != Some(scene.generation)
            || scene.sim.tick < state.tick
            || survey.is_none_or(|s| {
                !state
                    .installed_survey
                    .as_ref()
                    .is_some_and(|old| Arc::ptr_eq(old, s))
            }));
    if teardown {
        state.gravel.clear(&mut commands);
        for stone in state.rocks.drain(..) {
            commands.entity(stone.entity).despawn();
        }
        state.apron.clear(&mut commands);
        state.generation = None;
        state.installed_survey = None;
        state.visible = false;
    }
    let install = state.generation.is_none() && visible;
    let missed =
        !install && state.generation.is_some() && scene.sim.tick > state.tick.saturating_add(1);
    let damage = scene.sim.removed != state.removed;
    if install {
        let fields = survey.unwrap();
        state.generation = Some(scene.generation);
        state.installed_survey = Some(Arc::clone(fields));
        state.visible = true;
        let lib = state
            .library
            .get_or_insert_with(|| Library::load(&mut meshes, &mut materials, &mut images));
        lib.apply_biome(
            grass::classify_biome(scene.sim.layout.as_ref()),
            &mut materials,
        );
        let reflection_tint = render::gas::water_rays::requested().then(|| {
            // The rock atlas contains the complete 1024..1 mip chain.
            let px = &DIFFUSE[DIFFUSE.len() - 4..];
            let avg = Color::srgb_u8(px[0], px[1], px[2]).to_linear();
            Vec3::new(avg.red, avg.green, avg.blue)
        });
        place(&scene.sim, fields, &lib.profiles, pg_authored, |rock| {
            if state.gravel.take_on(&scene.sim, rock) {
                return;
            }
            let footing = Footing::new(&scene.sim, &rock, &lib.profiles);
            if !footing.intact(&scene.sim) {
                return;
            }
            let shape = &lib.shapes[rock.kind][1];
            let entity = commands
                .spawn((
                    Mesh3d(shape.handle.clone()),
                    MeshMaterial3d(lib.materials[rock.tone].clone()),
                    rock.pose,
                    GlobalTransform::from(rock.pose),
                    shape.aabb,
                    bevy::camera::visibility::NoAutoAabb,
                    Visibility::Inherited,
                ))
                .id();
            if let Some(rgb) = reflection_tint {
                commands.entity(entity).insert(super::reflectors::BankRock(rgb));
            }
            state.rocks.push(Stone {
                entity,
                footing,
                anchor: rock.anchor,
                kind: rock.kind,
                near_radius_sq: (rock.pose.scale.x * 12.).clamp(95., 980.).powi(2),
                fine: false,
            });
        });
        state.removed = scene.sim.removed;
        state
            .gravel
            .spawn_all(&lib.debris, Visibility::Inherited, &mut commands);
        cut = true;
    } else if state.generation.is_some() && visible != state.visible {
        state.visible = visible;
        let vis = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        for stone in &state.rocks {
            commands.entity(stone.entity).insert(vis);
        }
        state.gravel.set_visibility(vis, &mut commands);
        if visible {
            cut = true;
        }
    }
    // The edit stream covers only the latest tick. An earlier terrain
    // change may already be gone when the renderer catches up.
    let edits = scene.sim.world.edits();
    let stamp = edit_stamp(edits);
    let current = scene.sim.tick == state.tick;
    let edits_flushed = !install && current && stamp != state.last_edits && !edits.is_empty();
    let revision_flushed = !install
        && gas.terrain_revision != state.last_terrain_revision
        && gas.window == state.last_window;
    let paused_edit = edits_flushed || revision_flushed;
    let edited = !current && !edits.is_empty();
    if !install && state.generation.is_some() && (missed || damage || edited || paused_edit) {
        state.removed = scene.sim.removed;
        let scope = gravel::dirty_scope(edits, missed, &gas.terrain_dirty, gas.window);
        if scope != gravel::DirtyScope::None {
            state.gravel.prune_scope(&scene.sim, &scope, &mut commands);
            state.rocks.retain(|rock| {
                if let gravel::DirtyScope::Tiles(ref dirty) = scope {
                    if !rock.footing.touched(rock.anchor, dirty) {
                        return true;
                    }
                }
                let alive = natural(&scene.sim, rock.anchor) && rock.footing.intact(&scene.sim);
                if !alive {
                    commands.entity(rock.entity).despawn();
                }
                alive
            });
        }
    }
    state.apron.sync(&mut commands, state.library.as_ref(), &gas);
    state.tick = scene.sim.tick;
    state.last_edits = stamp;
    state.last_terrain_revision = gas.terrain_revision;
    state.last_window = gas.window;
    if !visible {
        return;
    }
    let Some((pose, projection)) = camera.iter().next() else {
        return;
    };
    let lib = state.library.as_ref().unwrap();
    let eye = pose.translation;
    let focus = eye
        + *pose.forward()
            * ((scene.sim.ground_level() as f32 - eye.y) / pose.forward().y.min(-0.01)).max(0.);
    let ortho = matches!(projection, Projection::Orthographic(_));
    for rock in &mut state.rocks {
        let origin = Vec3::from_array(rock.anchor.map(|i| i as f32));
        let distance_sq = if ortho {
            origin.distance_squared(focus) + 360. * 360.
        } else {
            origin.distance_squared(eye)
        };
        let fine = distance_sq < rock.near_radius_sq * if rock.fine && !cut { 1.21 } else { 1.0 };
        if fine != rock.fine {
            rock.fine = fine;
            let shape = &lib.shapes[rock.kind][usize::from(!fine)];
            commands.entity(rock.entity).insert((
                Mesh3d(shape.handle.clone()),
                shape.aabb,
                bevy::camera::visibility::NoAutoAabb,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn massif_small_chips_cannot_bridge_an_unsupported_lip() {
        let mut pose = Transform {
            translation: Vec3::new(8.5, 32., 8.5),
            scale: Vec3::new(3., 1.2, 2.),
            ..default()
        };
        assert!(!seat_contacts(&mut pose, |x, _| if x >= 9 { 27 } else { 32 }));
        assert!(seat_contacts(&mut pose, |_, _| 32));
        assert!(pose.translation.y <= 32.);
    }

    #[test]
    fn massif_uses_local_ledge_scale_and_bounds_survey_work() {
        let mut map = modding::map_studio::plain(512, 48).unwrap();
        assert_eq!(massif_spacing(None), 58);
        map.mounds = vec![modding::range::RangeMound {
            min: [70, 48, 90], max: [221, 134, 412],
        }];
        assert_eq!(massif_spacing(Some(&map)), 37);
        assert_eq!(local_span(&map, 221, 91), None);
        assert!((local_span(&map, 120, 190).unwrap() - 43.79).abs() < 0.01);
        map.size[0] = 10_000;
        assert_eq!(massif_spacing(Some(&map)), 58);
    }

    #[test]
    fn rockbed_links_auto_survey_faces_without_an_extra_layer() {
        use render::ground_survey::{LAYERS, SCREE_LAYERS};
        let mut map = RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        assert!(!linked_outcrops(LAYERS, Some(&map)));
        assert!(linked_outcrops(SCREE_LAYERS, Some(&map)));
        map.rockbed = Some(modding::range::Rockbed::new(7));
        assert!(linked_outcrops(LAYERS, Some(&map)));
        assert_eq!(transported_stone(None), (0., 0.));
        let size = Vec3::new(28., 12., 28.);
        let place = |structural, floor| {
            mound_pose([80, 112, 80], size, 73, 320, structural, |_, _| floor)
        };
        assert!(place(false, 78).is_some());
        assert!(place(true, 78).is_none());
        assert!(place(true, 112).is_some());
    }

    #[test]
    fn mound_outcrop_preserves_small_rocks_and_sits_on_large_crests() {
        let small = Vec3::new(36., 10., 36.);
        assert_eq!(mound_outcrop(small, 640), (small, 1.));
        let size = Vec3::new(212., 79., 272.);
        let (stone, ratio) = mound_outcrop(size, 640);
        assert!((stone.z - 64.).abs() < 0.001);
        assert!(stone.y > 8. && stone.y < 9.);
        assert!(ratio < 0.25);
        assert!(mound_outcrop(size, 320).0.max_element() <= 32.001);
        let mound = modding::range::RangeMound {
            min: [428, 48, 0],
            max: [640, 127, 272],
        };
        let seed = hash(534 ^ 136_u32.rotate_left(16));
        let pose = mound_pose([534, 127, 136], size, seed, 640, false, |x, z| {
            mound.height(x, z).unwrap_or(48)
        }).unwrap();
        for (u, v) in FOOTPRINT {
            let p = pose.transform_point(Vec3::new(u, -0.13, v));
            let h = mound.height(p.x.floor() as i32, p.z.floor() as i32).unwrap();
            assert!(p.y <= h as f32 - 0.44);
        }
    }

    #[test]
    fn ledge_tone_reads_oxidation_before_assigning_a_rust_face() {
        assert_eq!(ledge_tone(0.12, 0.94), 3);
        assert_eq!(ledge_tone(0.85, 0.94), 1);
        assert_eq!(ledge_tone(0.85, 0.64), 4);
        assert_eq!(ledge_tone(0.12, 0.30), 5);
    }

    #[test]
    fn large_plates_reach_the_apron_and_fines_cluster_near_the_face() {
        let mut sums = [0.; 2];
        for i in 0..256 {
            let key = hash(i);
            let (far, plate) = rockfall_size(0, key, 18.);
            let (near, grit) = rockfall_size(19, key, 18.);
            assert!(far >= 0.50 && far <= 1. && (0.0..=1.0).contains(&near));
            assert!(grit >= 1.7 && grit < plate);
            sums[0] += far;
            sums[1] += near;
        }
        assert!(sums[0] > sums[1] * 1.75);
    }

    #[test]
    fn toe_follows_the_local_profile_and_rejects_flat_or_reversed_slopes() {
        assert!(slope_break(|_| 513).is_none());
        assert!(slope_break(|x| 900 - x).is_none());
        let cut = |offset: i32| slope_break(|x| 23 + 2 * (x - offset).clamp(0, 39)).unwrap();
        let lower = cut(153);
        let higher = cut(198);
        assert!(lower.toe < lower.face && lower.rise == 2.);
        assert_eq!(higher.toe - lower.toe, 45);
        assert_eq!(higher.face - lower.face, 45);
        let raised = slope_break(|x| 723 + 2 * (x - 153).clamp(0, 39)).unwrap();
        assert_eq!((raised.toe, raised.face), (lower.toe, lower.face));
    }

    #[test]
    fn loose_stones_rest_on_a_shelf_and_skip_unsupported_edges() {
        let shape = Transform {
            translation: Vec3::new(22.5, 30., 34.5),
            scale: Vec3::new(20., 8., 10.),
            ..default()
        };
        let mut flat = shape;
        assert!(seat_boulder(&mut flat, |_, _| 30));
        assert_eq!(flat.translation.y, 30.);
        let mut low = shape;
        assert!(seat_boulder(&mut low, |x, _| if x < 20 { 28 } else { 30 }));
        assert!((28.0..29.0).contains(&low.translation.y));
        assert!(!seat_boulder(&mut low, |x, _| if x > 26 { 18 } else { 30 }));
        let mut tilted = shape;
        tilted.rotation = Quat::from_rotation_z(0.25);
        assert!(seat_boulder(&mut tilted, |x, _| 30 + (x - 22) / 4));
        assert!(!seat_boulder(&mut tilted, |_, z| if z < 32 {
            17
        } else {
            30
        }));
    }

    #[test]
    fn range_outcrops_have_two_real_lods_and_complete_mips() {
        let lib = pack::decode(STONE).unwrap();
        assert_eq!(lib.len(), 9);
        assert_eq!(lib["talus"].mesh.count_vertices(), 384);
        for i in 0..4 {
            let high = &lib[&format!("outcrop_{i}_0")].mesh;
            let low = &lib[&format!("outcrop_{i}_1")].mesh;
            assert!(low.count_vertices() * 3 < high.count_vertices());
            assert!(high.count_vertices() <= 15000);
        }
        for image in [NORMAL, DIFFUSE, ORM] {
            assert_eq!(
                image.len(),
                (0..=10).map(|lod| 4usize << (2 * lod)).sum::<usize>()
            );
        }
    }

    #[test]
    fn paused_terrain_dig_and_put_prune_boulders_and_gravel_immediately() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        layout.course = None;
        layout.authored_surface = true;
        layout.blocks.clear();
        layout.units.clear();
        layout.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights: vec![layout.ground_level; 40 * 40],
            materials: vec![0; 40 * 40],
            interpolated: false,
            relief: Vec::new(),
        });
        // Place 3 large rock mounds (one crosses x=128) and 2 small gravel mounds
        // at `z < 100` (outside `foreland::scatter`).
        layout.mounds = vec![
            modding::range::RangeMound {
                min: [80, 16, 60],
                max: [100, 26, 80],
            },
            modding::range::RangeMound {
                min: [200, 16, 60],
                max: [220, 26, 80],
            },
            modding::range::RangeMound {
                min: [340, 16, 60],
                max: [350, 24, 70],
            },
            modding::range::RangeMound {
                min: [360, 16, 60],
                max: [370, 24, 70],
            },
            modding::range::RangeMound {
                min: [109, 16, 52],
                max: [145, 26, 88],
            },
        ];
        layout.rock_mounds = vec![0, 1, 2, 3, 4];
        let survey = Arc::new(render::auto_survey::synthesize(&layout).unwrap());
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        let mut gas = GasInput::default();
        gas.ground_survey = Some(survey);
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 2.0;

        let mut app = App::new();
        app.insert_resource(Scene {
            sim,
            generation: 5,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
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
        })
        .insert_resource(gas)
        .init_resource::<streaming::Streaming>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<Assets<Image>>()
        .add_systems(Update, publish);

        let count_scene_meshes = |app: &mut App| -> (usize, usize) {
            let world = app.world_mut();
            let mut q = world.query::<(&Mesh3d, Option<&instancing::GravelInstance>)>();
            let items: Vec<_> = q
                .iter(world)
                .map(|(m, g)| (m.0.clone(), g.is_some()))
                .collect();
            let meshes = world.resource::<Assets<Mesh>>();
            assert_eq!(
                meshes.len(),
                9,
                "only the 9 canonical prototype meshes may reside in Assets<Mesh>"
            );
            let mut boulders = 0usize;
            let mut gravel_indices = 0usize;
            let mut gravel_mesh_id = None;
            for (h, is_gravel) in items {
                if is_gravel {
                    assert_eq!(*gravel_mesh_id.get_or_insert(h.id()), h.id());
                    if let Some(idx) = meshes.get(&h).and_then(|m| m.indices()) {
                        gravel_indices += idx.len();
                    }
                } else {
                    boulders += 1;
                }
            }
            (boulders, gravel_indices)
        };

        app.update();
        let (boulders_0, gravel_0) = count_scene_meshes(&mut app);
        assert_eq!(boulders_0, 3, "expected 3 3D boulder entities");
        assert_eq!(gravel_0, 2 * 384, "expected 2 hardware-instanced gravel chips (384 indices each)");

        // Open a cut under the widest shoulder of the third boulder. Its
        // centre (127) lies outside the gravel halo (x >= 132). Leave
        // that centre AND its nearest neighbour intact, even on reload.
        let (x, y, z) = {
            let world = app.world_mut();
            let mut query = world.query_filtered::<&Transform, With<Mesh3d>>();
            let pose = query.iter(world).find(|p| p.translation.x.floor() == 127.).unwrap();
            let p = FOOTPRINT
                .map(|(u, v)| pose.transform_point(Vec3::new(u, -0.13, v)).floor().as_ivec3())
                .into_iter()
                .max_by_key(|p| p.x)
                .unwrap();
            assert!(p.x >= 132);
            let scene = world.resource::<Scene>();
            (p.x, p.y.min(ground(&scene.sim, p.x, p.z) - 1), p.z)
        };
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(x as u32, y as u32, z as u32));
            assert_eq!(scene.sim.world.flush().applied, 1);
            assert!(natural(&scene.sim, [127, 26, 70]));
        }
        app.update();
        assert_eq!(count_scene_meshes(&mut app), (2, 2 * 384));
        app.world_mut().resource_mut::<Scene>().generation += 1;
        app.update();
        assert_eq!(count_scene_meshes(&mut app), (2, 2 * 384));

        // 1. Paused `Edit::dig` under boulder 0 `(90, 25, 70)` and gravel 2 `(345, 23, 65)` (`tick == 0`, `removed == 0`).
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(90, 25, 70));
            scene.sim.world.queue_edit(voxel::Edit::dig(345, 23, 65));
            assert_eq!(scene.sim.world.flush().applied, 2);
            assert_eq!(scene.sim.tick, 0);
            assert_eq!(scene.sim.removed, 0);
        }
        app.update();
        assert_eq!(
            count_scene_meshes(&mut app),
            (1, 384),
            "paused Edit::dig must immediately prune floating boulder and gravel chip"
        );

        // 2. Paused `Edit::put` burying boulder 1 `(210, 26, 70)` and gravel 3 `(365, 24, 65)`.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::put(210, 26, 70, 7));
            scene.sim.world.queue_edit(voxel::Edit::put(365, 24, 65, 7));
            assert_eq!(scene.sim.world.flush().applied, 2);
            assert_eq!(scene.sim.tick, 0);
        }
        app.update();
        assert_eq!(
            count_scene_meshes(&mut app),
            (0, 0),
            "paused Edit::put must immediately prune buried boulder and gravel chip"
        );

        // 3. Unpausing on a tick without new edits (`edits()` flushed empty, `tick` advances) keeps them pruned.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.paused = false;
            scene.sim.world.flush();
            scene.sim.tick = 1;
            assert!(scene.sim.world.edits().is_empty());
        }
        app.update();
        assert_eq!(count_scene_meshes(&mut app), (0, 0));
    }

    #[test]
    fn gpu_instancing_cuts_proving_ground_gravel_and_talus_vram_under_three_mib() {
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let lib = Library::load(&mut meshes, &mut materials, &mut Assets::default());

        assert_eq!(meshes.len(), 9, "expected exactly 9 canonical rock prototype meshes");
        assert_eq!(materials.len(), 6, "expected exactly 6 shared rock tone materials");
        assert_eq!(instancing::GPU_INSTANCE_INPUT_BYTES, 96);
        assert_eq!(instancing::GPU_INSTANCE_CULL_BYTES, 32);
        assert_eq!(instancing::GPU_INSTANCE_STRIDE_BYTES, 128);
        assert_eq!(instancing::GPU_VIEW_UNIFORM_BYTES, 176);
        assert_eq!(instancing::GPU_VIEW_WORK_ITEM_BYTES, 8);
        assert_eq!(instancing::GPU_VIEW_INSTANCE_BYTES, 184);

        // Validate every single canonical prototype mesh (`talus` + 8 `outcrop_{0..4}_{0..2}`)
        // has indexed topology, valid indices, finite MikkTSpace tangents, positive AABB,
        // and cached `mesh.final_aabb` (`P1-1`).
        let chip_mesh = meshes.get(&lib.debris.chip_prototype().handle).unwrap();
        let mut all_9_proto_bytes = lib.debris.chip_prototype().gpu_bytes;
        instancing::assert_valid_indexed_tangent_space(chip_mesh);
        assert_eq!(
            chip_mesh.final_aabb,
            Some(lib.debris.chip_prototype().aabb.into())
        );
        for row in &lib.shapes {
            for proto in row {
                let mesh = meshes.get(&proto.handle).unwrap();
                instancing::assert_valid_indexed_tangent_space(mesh);
                assert!(proto.aabb.half_extents.min_element() > 0.0);
                assert_eq!(mesh.final_aabb, Some(proto.aabb.into()));
                all_9_proto_bytes += proto.gpu_bytes;
            }
        }

        // Exterior scree comes from the survey. Gravel uses the full map,
        // including live supports and road cuts. Measured on 01751f2230b0d4ac
        // via place() with the same predicate as gravel::take_on.
        let survey = world_quality::built_in();
        let mut talus_stones = 0usize;
        let mut talus_chips = 0usize;
        let mut talus_blocks = 0usize;
        let mut legacy_talus_bytes = 0usize;
        talus::scatter(&survey, |piece| {
            talus_stones += 1;
            if piece.kind == 0 {
                talus_chips += 1;
            } else {
                talus_blocks += 1;
            }
            let proto = &lib.debris.shapes[piece.kind];
            legacy_talus_bytes += proto.vertex_count * 64 + proto.index_count * 4;
        });
        assert_eq!(talus_stones, talus::PROVING_GROUND_SCREE);
        assert!(talus_chips > 0 && talus_blocks > 0);

        use gravel::PROVING_GROUND_GRAVEL_STONES;
        let chip = lib.debris.chip_prototype();
        let legacy_gravel_bytes =
            PROVING_GROUND_GRAVEL_STONES * (chip.vertex_count * 64 + chip.index_count * 4);
        assert_eq!(legacy_gravel_bytes, 109_895_616);
        let legacy_total_bytes = legacy_gravel_bytes + legacy_talus_bytes;

        let debris_unique_proto_bytes: usize = lib.debris.shapes.iter().map(|p| p.gpu_bytes).sum();
        let gravel_instance_bytes =
            PROVING_GROUND_GRAVEL_STONES * instancing::GPU_INSTANCE_STRIDE_BYTES;
        let talus_instance_bytes = talus_stones * instancing::GPU_INSTANCE_STRIDE_BYTES;
        let total_instance_bytes = gravel_instance_bytes + talus_instance_bytes;
        let gravel_talus_total_bytes = debris_unique_proto_bytes + total_instance_bytes;
        let full_landscape_total_bytes = all_9_proto_bytes + total_instance_bytes
            + scarp::MAX_SHELVES * instancing::GPU_INSTANCE_STRIDE_BYTES;

        // Honest per-view VRAM accounting (`128 B` shared + `184 B` per active view):
        // `NotShadowCaster` restricts all gravel pebbles and `piece.kind == 0`
        // talus chips to the main camera. Large blocks and exterior shelves
        // may also be drawn once per CSM cascade.
        let honest_view_instance_bytes = instancing::instance_vram_bytes(
            PROVING_GROUND_GRAVEL_STONES + talus_chips,
            talus_blocks + scarp::MAX_SHELVES,
            instancing::CSM_SHADOW_VIEWS,
        );
        let honest_full_landscape_vram_bytes = all_9_proto_bytes + honest_view_instance_bytes;

        eprintln!(
            "VRAM_REPORT legacy_gravel={legacy_gravel_bytes} B legacy_talus={legacy_talus_bytes} B legacy_total={legacy_total_bytes} B | \
             talus_chip_proto={} B debris_3_protos={debris_unique_proto_bytes} B all_9_protos={all_9_proto_bytes} B | \
             gravel_instances={gravel_instance_bytes} B talus_instances={talus_instance_bytes} B | \
             gravel_talus_total={gravel_talus_total_bytes} B full_landscape_base={full_landscape_total_bytes} B honest_with_views={honest_full_landscape_vram_bytes} B",
            chip.gpu_bytes,
        );

        assert!(legacy_total_bytes > 140 * 1024 * 1024);
        assert!(
            gravel_talus_total_bytes < 2 * 1024 * 1024,
            "gravel + talus prototypes + base GPU instance buffers must stay < 2 MiB, got {gravel_talus_total_bytes} B"
        );
        assert!(
            full_landscape_total_bytes < 3 * 1024 * 1024,
            "all 9 rock prototypes + base GPU instance buffers must stay < 3 MiB, got {full_landscape_total_bytes} B"
        );
        assert!(
            honest_full_landscape_vram_bytes < 6 * 1024 * 1024,
            "honest total VRAM including 184 B/view MeshUniform+PreprocessWorkItem must stay < 6 MiB, got {honest_full_landscape_vram_bytes} B"
        );
    }

    fn test_scene(sim: BlastRange, generation: u64) -> Scene {
        Scene {
            sim,
            generation,
            energy: false,
            anni: false,
            paused: true,
            frame: 0,
            finish: 10,
            out: None,
            all_frames: false,
            wait: 0,
            captured: 0,
            acc: 0.0,
            present_alpha: None,
            repeat: false,
            view: 1,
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
        }
    }

    #[test]
    fn boulders_and_gravel_carry_p1_1_culling_components_and_keep_no_auto_aabb_across_lod_swaps() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        layout.course = None;
        layout.authored_surface = true;
        layout.blocks.clear();
        layout.units.clear();
        layout.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [32, 32],
            heights: vec![layout.ground_level; 32 * 32],
            materials: vec![0; 32 * 32],
            interpolated: false,
            relief: Vec::new(),
        });
        layout.mounds = vec![
            modding::range::RangeMound {
                min: [80, 16, 60],
                max: [100, 26, 80],
            },
            modding::range::RangeMound {
                min: [200, 16, 60],
                max: [208, 22, 68],
            },
        ];
        layout.rock_mounds = vec![0, 1];
        let survey = Arc::new(render::auto_survey::synthesize(&layout).unwrap());
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        let mut gas = GasInput::default();
        gas.ground_survey = Some(survey);
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 2.0;

        let mut app = App::new();
        app.insert_resource(test_scene(sim, 1))
            .insert_resource(gas)
            .init_resource::<streaming::Streaming>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, publish);

        // Spawn `GasCamera` far from `(90, 26, 70)` first so boulder starts at coarse LOD1.
        let cam = app
            .world_mut()
            .spawn((
                GasCamera,
                Transform::from_xyz(2000.0, 400.0, 2000.0).looking_at(Vec3::ZERO, Vec3::Y),
                Projection::Perspective(PerspectiveProjection::default()),
            ))
            .id();

        app.update();

        let (boulder_id, coarse_mesh_id, gravel_id) = {
            let world = app.world_mut();
            let mut q = world.query::<(
                Entity,
                &Mesh3d,
                Option<&instancing::GravelInstance>,
                Has<bevy::camera::visibility::NoAutoAabb>,
                Has<bevy::light::NotShadowCaster>,
                Has<bevy::camera::visibility::NoCpuCulling>,
            )>();
            let mut boulder = None;
            let mut gravel = None;
            for (id, mesh, is_gravel, no_auto, not_shadow, no_cpu_cull) in q.iter(world) {
                assert!(no_auto, "every stone/boulder entity must carry NoAutoAabb");
                if is_gravel.is_some() {
                    assert!(not_shadow, "gravel pebble must carry NotShadowCaster");
                    assert!(no_cpu_cull, "gravel pebble must carry NoCpuCulling");
                    gravel = Some(id);
                } else {
                    assert!(!not_shadow, "large boulder outcrop must keep shadow casting");
                    assert!(!no_cpu_cull, "large shadow-casting boulder keeps CPU CSM culling");
                    boulder = Some((id, mesh.0.id()));
                }
            }
            let (b_id, b_mesh) = boulder.expect("expected 1 boulder");
            (b_id, b_mesh, gravel.expect("expected 1 gravel"))
        };

        // Move camera within `near_radius` of `(90, 26, 70)` to force LOD1 -> LOD0 swap.
        app.world_mut()
            .entity_mut(cam)
            .insert(Transform::from_xyz(95.0, 40.0, 80.0).looking_at(Vec3::new(90.0, 26.0, 70.0), Vec3::Y));
        app.update();

        let fine_mesh_id = app.world().get::<Mesh3d>(boulder_id).unwrap().0.id();
        assert_ne!(
            fine_mesh_id, coarse_mesh_id,
            "camera approach must swap boulder to fine LOD0 mesh"
        );
        assert!(
            app.world()
                .get::<bevy::camera::visibility::NoAutoAabb>(boulder_id)
                .is_some(),
            "boulder LOD0 swap must preserve NoAutoAabb"
        );

        // Move camera back out to force LOD0 -> LOD1 swap.
        app.world_mut()
            .entity_mut(cam)
            .insert(Transform::from_xyz(2000.0, 400.0, 2000.0).looking_at(Vec3::ZERO, Vec3::Y));
        app.update();
        assert_eq!(
            app.world().get::<Mesh3d>(boulder_id).unwrap().0.id(),
            coarse_mesh_id
        );
        assert!(
            app.world()
                .get::<bevy::camera::visibility::NoAutoAabb>(boulder_id)
                .is_some()
        );
        assert!(app.world().get_entity(gravel_id).is_ok());
    }

    #[test]
    fn metric_overlay_and_section_cut_drop_world_quality_z_without_respawning_or_seeding_crater_rocks() {
        use std::collections::BTreeSet;

        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        layout.course = None;
        layout.authored_surface = true;
        layout.blocks.clear();
        layout.units.clear();
        // Build a compact `40 × 40` cell (`640 × 640` voxel) terrain with a sloped sandstone
        // ridge in `128..=272` (clear of default range unit spawn around `320`) so
        // `foreland::scatter` places REAL procedural boulders and gravel evaluated against
        // live `ground(&scene.sim, x, z)`.
        let base = layout.ground_level;
        let mut heights = vec![base; 40 * 40];
        for cz in 0..40_i32 {
            for cx in 0..40_i32 {
                let wx = cx * 16;
                let wz = cz * 16;
                if (128..=272).contains(&wx) && (128..=272).contains(&wz) {
                    let peak_dist = ((wx - 192).abs().max((wz - 192).abs())) as i32;
                    let rise = ((80 - peak_dist).max(0) * 11) / 16;
                    heights[(cz * 40 + cx) as usize] = base + rise;
                }
            }
        }
        layout.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights,
            materials: vec![0; 40 * 40],
            interpolated: true,
            relief: Vec::new(),
        });
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        // Use the built-in survey (`exterior.is_some()` && `layers() >= 14`) so exterior
        // scree and ledges run alongside playable boulders and gravel.
        let mut gas = GasInput::default();
        gas.ground_survey = Some(Arc::clone(world_quality::built_in()));

        // Exact mirror of `world_quality::publish` (`world_quality.rs:205-239`) for a
        // Proving Ground session: drops `world_quality.x = 0.0` and `world_quality.z = 1.0`
        // whenever `look.y != 0.0` or `section` is active, and `0.0` on `Mood::Legacy`.
        fn simulate_world_quality_publish(
            mood: Res<render::world_light::Mood>,
            mut gas: ResMut<GasInput>,
        ) {
            let p = &mut gas.params;
            let modern = *mood != render::world_light::Mood::Legacy;
            p.world_quality.x =
                if modern && p.look.y == 0.0 && p.section.truncate().length_squared() < 0.5 {
                    1.0
                } else {
                    0.0
                };
            p.world_quality.z = if !modern {
                0.0
            } else if p.world_quality.x > 0.5 {
                2.0
            } else {
                1.0
            };
        }

        let mut app = App::new();
        app.insert_resource(test_scene(sim, 7))
            .insert_resource(render::world_light::Mood::Golden)
            .insert_resource(gas)
            .init_resource::<streaming::Streaming>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, (simulate_world_quality_publish, publish).chain());

        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().params.world_quality.z,
            2.0
        );

        type Snapshot = (
            BTreeSet<Entity>,
            BTreeSet<Entity>,
            (BTreeSet<Entity>, BTreeSet<Entity>),
            Vec<(Entity, Vec3)>,
        );
        let snapshot = |app: &mut App, expected_vis: Visibility| -> Snapshot {
            let world = app.world_mut();
            let mut q = world.query::<(
                Entity,
                &Transform,
                &Visibility,
                Has<instancing::GravelInstance>,
                Has<instancing::TalusInstance>,
                Has<scarp::ShelfInstance>,
            )>();
            let mut boulders = BTreeSet::new();
            let mut gravel = BTreeSet::new();
            let mut talus = BTreeSet::new();
            let mut playable_positions = Vec::new();
            let mut shelves = BTreeSet::new();
            for (id, tf, vis, is_gravel, is_talus, is_shelf) in q.iter(world) {
                assert_eq!(*vis, expected_vis);
                if is_shelf {
                    shelves.insert(id);
                } else if is_talus {
                    talus.insert(id);
                } else if is_gravel {
                    gravel.insert(id);
                    playable_positions.push((id, tf.translation));
                } else {
                    boulders.insert(id);
                    playable_positions.push((id, tf.translation));
                }
            }
            (boulders, gravel, (talus, shelves), playable_positions)
        };

        let (boulders_init, gravel_init, talus_init, positions_init) =
            snapshot(&mut app, Visibility::Inherited);
        assert!(
            !boulders_init.is_empty() && !gravel_init.is_empty(),
            "expected procedural foreland boulders ({}) and gravel ({})",
            boulders_init.len(),
            gravel_init.len(),
        );
        assert_eq!(talus_init.0.len(), talus::PROVING_GROUND_SCREE);
        assert!((64..=scarp::MAX_SHELVES).contains(&talus_init.1.len()));

        // Pick one procedural boulder and one procedural gravel stone, and blast a shallow
        // 3-voxel-deep crater across both so the crater floor is still natural soil (`mat = 1`)
        // at a lower height `y - 3` (where re-running `place()` would spawn new crater rocks!).
        let boulder_victim = *boulders_init.iter().next().unwrap();
        let gravel_victim = *gravel_init.iter().next().unwrap();
        let boulder_pos = positions_init
            .iter()
            .find(|(id, _)| *id == boulder_victim)
            .unwrap()
            .1;
        let gravel_pos = positions_init
            .iter()
            .find(|(id, _)| *id == gravel_victim)
            .unwrap()
            .1;
        let crater_centers = [
            [boulder_pos.x.floor() as i32, gravel_pos.z.floor() as i32],
            [boulder_pos.x.floor() as i32, boulder_pos.z.floor() as i32],
            [gravel_pos.x.floor() as i32, gravel_pos.z.floor() as i32],
        ];
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            for [cx, cz] in [crater_centers[1], crater_centers[2]] {
                for dz in -2..=2 {
                    for dx in -2..=2 {
                        let (x, z) = (cx + dx, cz + dz);
                        let top = ground(&scene.sim, x, z);
                        for dy in 1..=3 {
                            if top - dy > 1 {
                                scene
                                    .sim
                                    .world
                                    .queue_edit(voxel::Edit::dig(x as u32, (top - dy) as u32, z as u32));
                            }
                        }
                    }
                }
            }
            assert!(scene.sim.world.flush().applied > 0);
            scene.sim.tick = 1;
        }
        app.update();

        // Advance to tick 2 with empty `edits()` so crater edits are in history.
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.flush();
            scene.sim.tick = 2;
            assert!(scene.sim.world.edits().is_empty());
        }
        app.update();

        let (boulders_post_blast, gravel_post_blast, talus_post_blast, _) =
            snapshot(&mut app, Visibility::Inherited);
        assert!(
            !boulders_post_blast.contains(&boulder_victim),
            "blasted boulder must be pruned"
        );
        assert!(
            !gravel_post_blast.contains(&gravel_victim),
            "blasted gravel chip must be pruned"
        );
        assert_eq!(talus_post_blast, talus_init);

        let in_blasted_crater = |p: Vec3| -> bool {
            for [cx, cz] in [crater_centers[1], crater_centers[2]] {
                let (x, z) = (p.x.floor() as i32, p.z.floor() as i32);
                if (x - cx).abs() <= 1 && (z - cz).abs() <= 1 {
                    return true;
                }
            }
            false
        };

        // 1. Toggle metric overlay ON (`look.y = 1.0` -> `world_quality.z` drops to `1.0`):
        // zero entities despawned, all surviving boulders/gravel/talus become `Visibility::Hidden`.
        app.world_mut().resource_mut::<GasInput>().params.look.y = 1.0;
        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().params.world_quality.z,
            1.0,
            "world_quality::publish drops world_quality.z to 1.0 during metric overlay"
        );
        let (b_overlay, g_overlay, t_overlay, _) = snapshot(&mut app, Visibility::Hidden);
        assert_eq!(b_overlay, boulders_post_blast);
        assert_eq!(g_overlay, gravel_post_blast);
        assert_eq!(t_overlay, talus_post_blast);

        // 2. Toggle metric overlay OFF (`look.y = 0.0` -> `world_quality.z` returns to `2.0`):
        // zero entities respawned and zero new rocks appear inside blasted craters!
        app.world_mut().resource_mut::<GasInput>().params.look.y = 0.0;
        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().params.world_quality.z,
            2.0
        );
        let (b_after_overlay, g_after_overlay, t_after_overlay, pos_after_overlay) =
            snapshot(&mut app, Visibility::Inherited);
        assert_eq!(b_after_overlay, boulders_post_blast);
        assert_eq!(g_after_overlay, gravel_post_blast);
        assert_eq!(t_after_overlay, talus_post_blast);
        assert!(
            pos_after_overlay.iter().all(|(_, p)| !in_blasted_crater(*p)),
            "zero rocks may appear inside blasted craters after metric-overlay toggle"
        );

        // 3. Toggle laboratory section cut ON & OFF (`section.truncate().length_squared() == 1.0 >= 0.5`):
        // `world_quality.z` again drops to `1.0`, preserving exact Entity IDs and crater emptiness.
        app.world_mut().resource_mut::<GasInput>().params.section =
            Vec4::new(1.0, 0.0, 0.0, -200.0);
        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().params.world_quality.z,
            1.0
        );
        let (b_sec, g_sec, t_sec, _) = snapshot(&mut app, Visibility::Hidden);
        assert_eq!(b_sec, boulders_post_blast);
        assert_eq!(g_sec, gravel_post_blast);
        assert_eq!(t_sec, talus_post_blast);

        app.world_mut().resource_mut::<GasInput>().params.section = Vec4::ZERO;
        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().params.world_quality.z,
            2.0
        );
        let (b_after_sec, g_after_sec, t_after_sec, pos_after_sec) =
            snapshot(&mut app, Visibility::Inherited);
        assert_eq!(b_after_sec, boulders_post_blast);
        assert_eq!(g_after_sec, gravel_post_blast);
        assert_eq!(t_after_sec, talus_post_blast);
        assert!(pos_after_sec.iter().all(|(_, p)| !in_blasted_crater(*p)));

        // 4. Switching to `Mood::Legacy` (`world_quality.z = 0.0`) tears down all rocks cleanly.
        *app.world_mut().resource_mut::<render::world_light::Mood>() =
            render::world_light::Mood::Legacy;
        app.update();
        assert_eq!(
            app.world().resource::<GasInput>().params.world_quality.z,
            0.0
        );
        let (b_leg, g_leg, t_leg, _) = snapshot(&mut app, Visibility::Inherited);
        assert!(b_leg.is_empty() && g_leg.is_empty());
        assert!(t_leg.0.is_empty() && t_leg.1.is_empty());
    }

    #[test]
    fn unit_armor_hits_narrow_via_terrain_dirty_and_paused_interior_edit_batches_do_not_collide() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.procedural_relief = false;
        layout.course = None;
        layout.authored_surface = true;
        layout.blocks.clear();
        layout.units.clear();
        layout.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights: vec![layout.ground_level; 40 * 40],
            materials: vec![0; 40 * 40],
            interpolated: false,
            relief: Vec::new(),
        });
        layout.mounds = vec![
            modding::range::RangeMound {
                min: [80, 16, 60],
                max: [100, 26, 80],
            },
            modding::range::RangeMound {
                min: [340, 16, 60],
                max: [350, 24, 70],
            },
        ];
        layout.rock_mounds = vec![0, 1];
        let survey = Arc::new(render::auto_survey::synthesize(&layout).unwrap());
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        let window = TerrainWindow {
            origin: [0, 0, 0],
            dims: [512, 64, 512],
        };
        let mut gas = GasInput::default();
        gas.ground_survey = Some(survey);
        gas.window = window;
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 2.0;

        let mut app = App::new();
        app.insert_resource(test_scene(sim, 9))
            .insert_resource(gas)
            .init_resource::<streaming::Streaming>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, publish);

        app.update();

        let count_rocks = |app: &mut App| -> (usize, usize) {
            let world = app.world_mut();
            let mut q = world.query::<(&Mesh3d, Has<instancing::GravelInstance>)>();
            let mut b = 0;
            let mut g = 0;
            for (_, is_gravel) in q.iter(world) {
                if is_gravel {
                    g += 1;
                } else {
                    b += 1;
                }
            }
            (b, g)
        };
        assert_eq!(count_rocks(&mut app), (1, 1));

        // 1. P2-1: Simulate a unit-armor hit on tick 1 (`removed` + `terrain_revision` bump,
        // `sim.world.edits()` empty, `gas.terrain_dirty` empty). Even if we secretly dig under
        // boulder `(90, 25, 70)` and flush `edits()` empty WITHOUT publishing `terrain_dirty`,
        // `publish` must skip pruning completely (`!missed && edits.is_empty() && terrain_dirty.is_empty()`).
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene.sim.world.queue_edit(voxel::Edit::dig(90, 25, 70));
            assert_eq!(scene.sim.world.flush().applied, 1);
            scene.sim.world.flush();
            assert!(scene.sim.world.edits().is_empty());
            scene.sim.tick = 1;
            scene.sim.removed += 12;
        }
        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            gas.publish_terrain(std::iter::empty());
            assert!(gas.terrain_dirty.is_empty());
        }
        app.update();
        assert_eq!(
            count_rocks(&mut app),
            (1, 1),
            "empty edits + empty terrain_dirty on non-missed tick must skip full-map pruning"
        );

        // 2. P2-1 narrowed `gas.terrain_dirty`: publish a `terrain_dirty` span in an UNRELATED
        // tile `[3, 3]` (`x = 450, z = 450`) -> boulder in tile `[0, 0]` is NOT scanned; then
        // publish the `terrain_dirty` word covering `(90, 25, 70)` -> boulder in tile `[0, 0]` prunes!
        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            let unrelated_word = window.index([450, 16, 450]).unwrap() / 8;
            gas.publish_terrain([unrelated_word..unrelated_word + 1]);
        }
        app.update();
        assert_eq!(
            count_rocks(&mut app),
            (1, 1),
            "narrowed terrain_dirty in tile [3, 3] must not scan tile [0, 0]"
        );

        {
            let mut gas = app.world_mut().resource_mut::<GasInput>();
            let boulder_word = window.index([90, 25, 70]).unwrap() / 8;
            gas.publish_terrain([boulder_word..boulder_word + 1]);
        }
        app.update();
        assert_eq!(
            count_rocks(&mut app),
            (0, 1),
            "narrowed terrain_dirty covering (90, 25, 70) must prune dug boulder"
        );

        // 3. P2-2 full-slice `edit_stamp`: two back-to-back paused `flush()` batches sharing
        // identical `(len = 5, first, mid, last)` and differing ONLY at interior index `1`
        // (`(345, 23, 65)`, under gravel mound 1) must not collide!
        let batch_a = [
            voxel::Edit::put(10, 20, 10, 7),
            voxel::Edit::put(12, 20, 10, 7),
            voxel::Edit::put(14, 20, 10, 7),
            voxel::Edit::put(16, 20, 10, 7),
            voxel::Edit::put(18, 20, 10, 7),
        ];
        let batch_b = [
            voxel::Edit::put(10, 20, 10, 7),
            voxel::Edit::dig(345, 23, 65),
            voxel::Edit::put(14, 20, 10, 7),
            voxel::Edit::put(16, 20, 10, 7),
            voxel::Edit::put(18, 20, 10, 7),
        ];
        assert_ne!(edit_stamp(&batch_a), edit_stamp(&batch_b));
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            for e in batch_a {
                scene.sim.world.queue_edit(e);
            }
            scene.sim.world.flush();
        }
        app.update();
        assert_eq!(count_rocks(&mut app), (0, 1));

        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            for e in batch_b {
                scene.sim.world.queue_edit(e);
            }
            scene.sim.world.flush();
        }
        app.update();
        assert_eq!(
            count_rocks(&mut app),
            (0, 0),
            "paused batch differing only at interior index 1 must immediately prune dug gravel"
        );
    }

    #[test]
    fn non_pg_survey_placement_populates_basalt_rift_ground_80_and_alpine_pass_with_biome_tints() {
        // 1. Basalt Rift-style low-altitude map (`ground_level = 80`, well below PG's old `y < 311` cutoff!)
        let mut basalt =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        basalt.size = [640, 512, 640];
        basalt.ground_level = 80;
        basalt.procedural_relief = false;
        basalt.course = None;
        basalt.gun_point = true;
        basalt.authored_surface = true;
        basalt.forest_regions = Some(Vec::new());
        basalt.blocks.clear();
        basalt.units.clear();
        basalt.clear_min = [0, 0];
        basalt.clear_max = [160, 160];
        basalt.gun = [100, 80, 100];
        basalt.target = [140, 80, 100];
        let mut heights = vec![80i32; 40 * 40];
        let mut mats = vec![0u16; 40 * 40];
        for cz in 0..40_i32 {
            for cx in 0..40_i32 {
                let wx = cx * 16;
                let wz = cz * 16;
                if (200..=520).contains(&wx) && (200..=520).contains(&wz) {
                    let dist = (wx - 360).abs().max((wz - 360).abs());
                    let rise = ((160 - dist).max(0) * 10) / 16;
                    heights[(cz * 40 + cx) as usize] = 80 + rise;
                    if rise > 12 {
                        mats[(cz * 40 + cx) as usize] = 6;
                    }
                }
            }
        }
        basalt.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights: heights.clone(),
            materials: mats.clone(),
            interpolated: true,
            relief: Vec::new(),
        });
        // A low valley with authored woodland shares the same datum.
        // The explicit geological hint selects the volcanic palette.
        assert_eq!(
            grass::classify_biome(Some(&basalt)),
            grass::BiomeKind::TemperateLimestone
        );
        basalt.zones.push(modding::range::RangeZone {
            name: "Базальтовый склон".into(),
            min: [0, 0],
            max: [160, 160],
            spawn: basalt.gun,
            target: basalt.target,
            level: None,
            scenario: None,
        });
        assert_eq!(
            grass::classify_biome(Some(&basalt)),
            grass::BiomeKind::VolcanicBasalt
        );
        let basalt_survey = Arc::new(render::auto_survey::synthesize(&basalt).unwrap());
        let basalt_sim = BlastRange::with_layout(config(false, false), basalt).unwrap();

        let mut gas = GasInput::default();
        gas.ground_survey = Some(basalt_survey);
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 1.0; // Non-PG modern map quality!

        let mut app = App::new();
        app.insert_resource(test_scene(basalt_sim, 1))
            .insert_resource(gas)
            .init_resource::<streaming::Streaming>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, publish);
        app.update();

        let (basalt_rocks, basalt_gravel) = {
            let world = app.world_mut();
            let mut q = world.query::<(&Transform, Has<instancing::GravelInstance>)>();
            let (mut r, mut g) = (0usize, 0usize);
            for (tf, is_gravel) in q.iter(world) {
                assert!(
                    tf.translation.y < 250.0,
                    "Basalt Rift rocks must anchor at low altitude ~80..180, got y={}",
                    tf.translation.y
                );
                if is_gravel {
                    g += 1;
                } else {
                    r += 1;
                }
            }
            (r, g)
        };
        assert!(
            basalt_rocks > 0 && basalt_gravel > 0,
            "Basalt Rift (ground=80, world_quality.z=1.0) must spawn survey rocks ({basalt_rocks}) & gravel ({basalt_gravel})"
        );
        assert_eq!(
            app.world().resource::<Assets<StandardMaterial>>().len(),
            6,
            "biome tint updates must keep exactly 6 shared rock materials"
        );
        let dark_basalt = app
            .world()
            .resource::<Assets<StandardMaterial>>()
            .iter()
            .all(|(_, m)| m.base_color.to_srgba().red <= 0.45);
        assert!(dark_basalt, "VolcanicBasalt rock palette must use dark volcanic charcoal tints");

        // 2. Switch generation to an Alpine Pass-style map (`size.y = 1280`): materials retint in-place.
        let mut alpine =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        alpine.size = [640, 1280, 640];
        alpine.ground_level = 272;
        alpine.subsoil_material = 6;
        alpine.procedural_relief = false;
        alpine.course = None;
        alpine.gun_point = true;
        alpine.authored_surface = true;
        alpine.forest_regions = Some(Vec::new());
        alpine.blocks.clear();
        alpine.units.clear();
        alpine.clear_min = [0, 0];
        alpine.clear_max = [160, 160];
        alpine.gun = [100, 272, 100];
        alpine.target = [140, 272, 100];
        alpine.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [40, 40],
            heights: heights.iter().map(|&h| h + 192).collect(),
            materials: mats,
            interpolated: true,
            relief: Vec::new(),
        });
        assert_eq!(
            grass::classify_biome(Some(&alpine)),
            grass::BiomeKind::AlpineGranite
        );
        let alpine_survey = Arc::new(render::auto_survey::synthesize(&alpine).unwrap());
        let alpine_sim = BlastRange::with_layout(config(false, false), alpine).unwrap();
        *app.world_mut().resource_mut::<Scene>() = test_scene(alpine_sim, 2);
        app.world_mut().resource_mut::<GasInput>().ground_survey = Some(alpine_survey);
        app.update();

        assert_eq!(
            app.world().resource::<Assets<StandardMaterial>>().len(),
            6,
            "switching biomes must reuse the 6 shared rock materials in-place"
        );
        let cool_granite = app
            .world()
            .resource::<Assets<StandardMaterial>>()
            .iter()
            .all(|(_, m)| {
                let s = m.base_color.to_srgba();
                s.blue >= s.red
            });
        assert!(cool_granite, "AlpineGranite rock palette must use cool granite/slate tints");
    }

    #[test]
    fn transported_deposits_separate_fracture_from_coarse_talus() {
        assert_eq!(transported_stone(None), (0., 0.));
        assert_eq!(transported_stone(Some([255, 255, 0, 0])), (1., 0.));
        assert_eq!(transported_stone(Some([0, 0, 255, 0])), (0., 1.));
        let fine = transported_stone(Some([0, 0, 255, 255]));
        assert_eq!(fine.0, 0.);
        assert!((fine.1 - 0.48).abs() < 1.0e-5_f32);
    }

    #[test]
    fn place_survey_rocks_covers_all_four_quadrants_uniformly_under_budget_cap() {
        // 1. Verify 2D coprime grid permutation is a true bijection AND uniformly covers
        //    all 4 quadrants even on a small 10% prefix of a 1 km² (`238×238`) scree grid.
        let (nx, nz) = (238usize, 238usize);
        let (stride, sx, sz) = grid_permutation_params(nx, nz);
        let mut seen = vec![false; nx * nz];
        let mut prefix_quads = [0usize; 4];
        let prefix_len = (nx * nz) / 10;
        for k in 0..(nx * nz) {
            let (gx, gz) = permuted_grid_index(k, nx, nz, stride, sx, sz);
            let slot = gz * nx + gx;
            assert!(!seen[slot], "duplicate cell ({gx},{gz}) at k={k}");
            seen[slot] = true;
            if k < prefix_len {
                let q = usize::from(gx >= nx / 2) + 2 * usize::from(gz >= nz / 2);
                prefix_quads[q] += 1;
            }
        }
        assert!(seen.into_iter().all(|v| v));
        for (qi, &cnt) in prefix_quads.iter().enumerate() {
            let expected = prefix_len / 4;
            assert!(
                cnt > expected * 8 / 10 && cnt < expected * 12 / 10,
                "10% prefix quadrant {qi} unbalanced: {cnt} vs ~{expected}"
            );
        }

        // 2. Run `place_survey_rocks` on a uniformly rocky 3,072×3,072 map with steep ridges
        //    across all four quadrants so BOTH cliff and scree saturate the 12,000 cap.
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.size = [3072, 512, 3072];
        layout.ground_level = 80;
        layout.procedural_relief = false;
        layout.course = None;
        layout.gun_point = true;
        layout.authored_surface = true;
        layout.forest_regions = Some(Vec::new());
        layout.blocks.clear();
        layout.units.clear();
        layout.zones.clear();
        layout.roads.clear();
        layout.clear_min = [0, 0];
        layout.clear_max = [16, 16];
        layout.gun = [64, 80, 64];
        layout.target = [96, 80, 64];
        let (gw, gh) = (192usize, 192usize); // 192 * 16 = 3072
        let mut heights = vec![80i32; gw * gh];
        let mut mats = vec![6u16; gw * gh];
        for cz in 0..gh {
            for cx in 0..gw {
                // Periodic steep rocky ridges across the entire map (north, south, east, west).
                let wave = (((cx % 12) as i32 - 6).abs() + ((cz % 12) as i32 - 6).abs()) * 7;
                heights[cz * gw + cx] = 80 + wave;
                mats[cz * gw + cx] = 6;
            }
        }
        layout.heightfield = Some(modding::range::RangeHeightfield {
            origin: [0, 0],
            cell: 16,
            size: [gw as u32, gh as u32],
            heights,
            materials: mats,
            interpolated: true,
            relief: Vec::new(),
        });
        let survey = render::auto_survey::synthesize(&layout).unwrap();
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        let mut total = 0usize;
        let mut faces = 0usize;
        let mut non_faces = 0usize;
        let mut quads = [0usize; 4];
        let mut face_quads = [0usize; 4];
        place_survey_rocks(&sim, &survey, &mut |x, z, length, _seed, face| {
            total += 1;
            let q = usize::from(x >= 1536) + 2 * usize::from(z >= 1536);
            quads[q] += 1;
            if face {
                faces += 1;
                face_quads[q] += 1;
            } else {
                non_faces += 1;
            }
            Some(Transform::from_scale(Vec3::splat(length)))
        });

        assert_eq!(total, 12_000, "test fixture must saturate the 12,000 survey stone cap");
        assert!(faces > 500, "cliff pass must emit cliff faces, got {faces}");
        assert!(non_faces > 5_000, "scree pass must retain its own budget, got {non_faces}");
        let south_total = quads[2] + quads[3];
        let north_total = quads[0] + quads[1];
        assert!(
            south_total >= 4_500 && north_total >= 4_500,
            "southern half must never be starved: north={north_total} south={south_total} quads={quads:?}"
        );
        for (qi, &cnt) in quads.iter().enumerate() {
            assert!(
                cnt >= 2_000,
                "quadrant {qi} starved under 12,000 cap: quads={quads:?}"
            );
            assert!(
                face_quads[qi] >= 100,
                "cliff faces in quadrant {qi} starved: face_quads={face_quads:?}"
            );
        }
    }
}
