//! Forest canopy for the mid-ground, the horizon and vertically clipped hills.
//! Every tree has a physical root. Interactive world-kit trees replace these
//! grouped silhouettes while their cells are owned by the active window.
use super::*;
use bevy::render::storage::ShaderBuffer;
use render::{gas::canopy::CanopyGrid, world_props::instances::{grove_variation, pine_variation}};
use sim_core::blast::road_contains;
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[path = "range_woods/whorl.rs"]
mod whorl;

#[cfg(test)]
#[path = "range_woods/fringe_tests.rs"]
mod fringe_tests;

const TILE: i32 = 448;
use super::world_bindings::tree_preview::pines;
#[cfg(test)]
const PINES: &[u8] = include_bytes!("../../../../../data/asset-studio/world/range-pines.rgba");

/// True when `b[0..4]` form a hand-planted 4-block tree (`mat=5` slender upright trunk
/// topped by 3 stacked `mat=4` foliage crown tiers centered over the trunk).
/// Strictly rejects wooden houses, barn roofs, bridges, and window glazing.
pub(super) fn is_planted_tree_quad(b: &[modding::range::RangeBlock]) -> bool {
    if b.len() < 4 || b[0].material != 5 || b[1..4].iter().any(|p| p.material != 4) {
        return false;
    }
    let trunk = &b[0];
    let tw_x = trunk.max[0] - trunk.min[0];
    let tw_y = trunk.max[1] - trunk.min[1];
    let tw_z = trunk.max[2] - trunk.min[2];
    if !(1..=16).contains(&tw_x) || !(1..=16).contains(&tw_z) || tw_y < 6 {
        return false;
    }
    let cx = (trunk.min[0] + trunk.max[0]) / 2;
    let cz = (trunk.min[2] + trunk.max[2]) / 2;
    let mut prev_min_y = trunk.min[1];
    for (tier, crown) in b[1..4].iter().enumerate() {
        let cw_x = crown.max[0] - crown.min[0];
        let cw_z = crown.max[2] - crown.min[2];
        if cw_x <= tw_x && cw_z <= tw_z {
            return false;
        }
        if tier == 0 && crown.min[1] < trunk.min[1] + 2 {
            return false;
        }
        if crown.min[1] < prev_min_y {
            return false;
        }
        if cx < crown.min[0] || cx > crown.max[0] || cz < crown.min[2] || cz > crown.max[2] {
            return false;
        }
        prev_min_y = crown.min[1];
    }
    true
}

/// Return starting indices of every 4-block hand-planted tree in `map.blocks`.
/// On Proving Ground v2 uses the authoritative `world-kit/1` owner table; on all
/// other maps matches strict 4-block tree geometry so timber houses/bridges are never
/// misclassified as tree stems.
pub(super) fn planted_tree_indices(map: &RangeLayout) -> Vec<usize> {
    let mut out = Vec::new();
    if let Some(kit) = world_bindings::proving_ground_kit(map) {
        let kinds = kit.kinds.as_slice();
        let mut i = 0;
        while i + 4 <= map.blocks.len().min(kinds.len()) {
            let b = &map.blocks[i..i + 4];
            let names = &kinds[i..i + 4];
            if names.iter().all(|k| k == "pine")
                && b[0].material == 5
                && b[1..4].iter().all(|p| p.material == 4)
            {
                out.push(i);
                i += 4;
            } else {
                i += 1;
            }
        }
        return out;
    }
    let mut i = 0;
    while i + 4 <= map.blocks.len() {
        if is_planted_tree_quad(&map.blocks[i..i + 4]) {
            out.push(i);
            i += 4;
        } else {
            i += 1;
        }
    }
    out
}

// The root on a photographed or generated silhouette is rarely centred.
// Measure it once in the last narrow strip of each actual atlas tile.
// Rotating three cards around the tile centre instead produces split trunks.
fn root_pivots() -> &'static [Vec2; 8] {
    static ROOTS: std::sync::OnceLock<[Vec2; 8]> = std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        let atlas = pines();
        std::array::from_fn(|tile| {
            let alpha = |x: usize, y: usize| {
                let at = (tile / 4 * 512 + y) * 1024 + tile % 4 * 256 + x;
                atlas[at * 4 + 3] > 106
            };
            let row = (0usize..512)
                .rev()
                .find(|&y| (0..256).any(|x| alpha(x, y)))
                .expect("pine atlas has an empty tile");
            let (mut sum, mut count) = (0usize, 0usize);
            for y in row.saturating_sub(12)..=row {
                for x in 0..256 {
                    if alpha(x, y) {
                        sum += x;
                        count += 1;
                    }
                }
            }
            let u = (sum as f32 / count as f32 + 0.5) / 256.;
            Vec2::new((u - 0.008) / 0.984, (row as f32 + 0.5) / 512.)
        })
    })
}

#[derive(Clone, Copy)]
struct Tree {
    key: [i32; 2],
    root: [i32; 3],
    height: i32,
    stem_height: Option<i32>,
    seed: u32,
    is_standing: bool,
    visible: bool,
    elevated: Option<[Entity; 2]>,
    planted_width: Option<f32>,
    spread: f32,
}

// The 1024 px atlas has four columns of independent trees. At level 7
// each silhouette still has a calibrated 2 x 4 footprint. At 8 it only
// has one column and from 9 on a single texel includes several trees.
// Bound just the Woods sampler. Forward, depth and directional passes
// continue to use the same coverage mask and linear mip interpolation.
fn keep_crown_charts(atlas: &mut Image) {
    if let bevy::image::ImageSampler::Descriptor(sampler) = &mut atlas.sampler {
        const LAST: u32 = (1024_u32 / (4 * 2)).ilog2();
        sampler.lod_max_clamp = sampler.lod_max_clamp.min(LAST as f32);
    }
}

enum CrownSite<'a> {
    Stock,
    Planted(f32),
    Scattered(f32, bool),
    Exterior(&'a render::ground_survey::GroundSurvey, f32),
}

// Fraction of alpha-tested crown area in the lower half of a chart
// distinguishes long fir skirts (2/4/7) from the open bole of an old
// pine (0/1/3/5). Keep aggregate cover close to the old uniform choice.
fn stand_chart(root: Vec3, island: u32) -> u32 {
    const CHARTS: [[u32; 8]; 3] = [
        [0, 1, 1, 2, 4, 6, 6, 0],
        [2, 2, 2, 4, 4, 4, 7, 7],
        [0, 1, 3, 3, 3, 5, 5, 5],
    ];
    CHARTS[world_bindings::conifer_form(root)][island as usize]
}

// Most pages hold at most 16 x 16 roots. Preserve large, densely
// hand-planted pages without narrowing a single out-of-range index.
fn crown_page(geometry: grass::TileGeometry) -> Mesh {
    use bevy::mesh::Indices;
    let mut mesh = geometry.into_mesh();
    if let Some(indices) = mesh.indices_mut() {
        if let Indices::U32(wide) = indices {
            if let Ok(narrow) = wide.iter().copied().map(u16::try_from).collect::<Result<Vec<_>, _>>() {
                *indices = Indices::U16(narrow);
            }
        }
    }
    mesh
}

impl Tree {
    fn standing(&self, sim: &BlastRange) -> bool {
        let [x, y, z] = self.root;
        let mat = |h| sim_core::blast::material(&sim.world, [x, y + h, z]);
        let stem = if let Some(s) = self.stem_height {
            s.max(1)
        } else if self.key[0] < 0 {
            (self.height * 4 / 10).max(1)
        } else {
            (self.height - 4).max(1)
        };
        mat(stem - 1) == 5 && (0..stem - 1).all(|offset| mat(offset) == 5)
    }

    fn emit(&self, geo: &mut grass::TileGeometry, scattered: bool, match_species: bool) {
        let site = match self.planted_width {
            Some(width) => CrownSite::Planted(width),
            None if scattered => CrownSite::Scattered(self.spread, match_species),
            None => CrownSite::Stock,
        };
        Self::silhouette(geo, self.root, self.height, self.seed, site)
    }

    fn silhouette(
        geo: &mut grass::TileGeometry,
        [x, y, z]: [i32; 3],
        height: i32,
        seed: u32,
        site: CrownSite<'_>,
    ) {
        let var = if matches!(site, CrownSite::Scattered(..)) {
            grove_variation(x, z)
        } else {
            pine_variation(x, z)
        };
        // Authored trunks already use the box centre in spawn_elevated_tree
        // and eval_planted_tree_standing. Only lattice roots use cell centres.
        let centre = if matches!(site, CrownSite::Planted(_)) { 0. } else { 0.5 };
        let px = x as f32 + centre + var.jitter_xz.x;
        let pz = z as f32 + centre + var.jitter_xz.y;
        let (floor, spread, tint) = match site {
            CrownSite::Exterior(surface, wet) => {
                let Some((h, _)) = surface.exterior_surface(px,pz) else {return;};
                let tint = Vec3::new(0.87,0.83,0.58).lerp(Vec3::new(0.54,0.73,0.65),wet);
                (h,1.08+0.29*wet,tint)
            },
            CrownSite::Planted(_) | CrownSite::Scattered(..) | CrownSite::Stock => {
                (y as f32, 1., Vec3::new(0.68, 0.79, 0.69))
            }
        };
        let base = Vec3::new(px,floor + var.base_sink - 0.65,pz);
        let (width, height) = match site {
            CrownSite::Scattered(scale, _) => {
                let (w, h) = range_fringes::crown::forest_card(height, scale, &var);
                let gain = range_fringes::crown::crown_gain(x, z, scale);
                (w * scale * gain, h)
            }
            CrownSite::Planted(w) => {
                // Preserve the authored crown diameter, including Studio scale.
                // The mature height limit is shared with planted_species.
                let (_, h) = range_fringes::crown::dimensions(height, 1., &var);
                (w * var.width_scale, h)
            }
            _ => range_fringes::crown::dimensions(height, spread, &var),
        };
        let rot = var.rest_rotation();
        let island = (seed >> 18) & 7;
        let tile = if matches!(site, CrownSite::Scattered(_, true)) {
            stand_chart(base, island)
        } else {
            island
        };
        let pivot = root_pivots()[tile as usize];
        let tone = if matches!(site, CrownSite::Scattered(..)) {
            // Match the interactive needles at the same jittered root. The
            // existing grove age field varies the tint across a stand without
            // assigning independent brightness jumps to adjacent silhouettes.
            use render::world_props::pack::{foliage_tone_index, FOLIAGE_TONE_TINTS};
            let slot = foliage_tone_index(px.floor() as i32, pz.floor() as i32);
            let needles = Vec3::from_array(FOLIAGE_TONE_TINTS[slot]);
            let age = ((var.height_scale - 0.72) / 0.56).clamp(0., 1.);
            // Compensate for the atlas palette mean. Old conifers keep a
            // cooler underside and young clusters a little more yellow.
            let young = Vec3::new(0.695, 0.790, 0.672);
            let old = Vec3::new(0.595, 0.702, 0.768);
            needles * young.lerp(old, age)
        } else {
            tint * (0.66 + (seed & 255) as f32 * (0.50 / 255.))
        };
        let vertex = |geo: &mut grass::TileGeometry, local: Vec3, normal: Vec3, t: f32, u: f32, v: f32| {
            let world_pos = base + rot * local;
            let above_ground = (world_pos.y - floor).max(0.0);
            geo.positions.push(world_pos.to_array());
            geo.normals.push((rot * normal.normalize()).to_array());
            geo.colors
                .push((tone * (0.62 + 0.57 * t)).extend(1.).to_array());
            geo.uvs.push([
                ((tile % 4) as f32 + 0.008 + u * 0.984) * 0.25,
                ((tile / 4) as f32 + 0.004 + v * (pivot.y - 0.004)) * 0.5,
            ]);
            geo.uvs_b.push([above_ground, height.max(1.0)]);
        };
        // Keep the external forest at twelve vertices / six faces. Trade one
        // vertical plane for a folded pair of branches. A pair of crossed
        // uprights needs a little more span to preserve low-angle coverage.
        let outside = matches!(site, CrownSite::Exterior(..));
        // A/B at fixed placement, coverage and camera on optimized dev clients.
        static REFERENCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let reference = cfg!(debug_assertions) && outside && *REFERENCE.get_or_init(|| {
            let old = std::env::var("RTS_VOX_UPRIGHT_REFERENCE").as_deref() == Ok("1");
            println!("FOREST_REFERENCE upright={old}");
            old
        });
        let exterior = outside && !reference;
        let n = if exterior { 2 } else { 3 };
        let width = if reference {
            width
        } else if let CrownSite::Exterior(surface, _) = site {
            // Constrain the whole envelope, including an off-centre atlas
            // pivot, to remain outside the playable rectangle at rest.
            let bounds = Vec2::from_array(surface.size.map(|d| d as f32));
            let room = base.xz().distance(base.xz().clamp(Vec2::ZERO, bounds))
                - (rot * Vec3::Y).xz().length() * height;
            let envelope = (1.10 * 1.10 * pivot.x.max(1. - pivot.x)).max(0.62);
            width.min(((room - 0.25) / envelope).max(0.01))
        } else {
            width
        };
        let upright = if exterior { width * 1.10 } else { width };
        for i in 0..n {
            let angle = (i as f32) * std::f32::consts::PI / (n as f32);
            let dir = Vec3::new(angle.sin(), 0., angle.cos());
            let j = geo.positions.len() as u32;
            let mut add = |u: f32, v: f32| {
                let t = 1. - v;
                let side = dir * (u - pivot.x);
                let local = (side * upright * (1.1 - 0.20 * t)) + Vec3::Y * height * t;
                // All sheets share one radial crown. Keep sky light at
                // the skirt, then turn the tips towards the sky. The
                // foliage fragment still owns backlight and occlusion.
                let normal = Vec3::Y * (0.62 + t * 0.52) + side * 1.74;
                vertex(geo, local, normal, t, u, v);
            };
            add(0., 1.);
            add(1., 1.);
            add(1., 0.);
            add(0., 0.);
            geo.indices.extend([j, j + 1, j + 2, j, j + 2, j + 3]);
        }
        if reference {
            return;
        }
        // At map scale the three upright silhouettes converge to lines
        // above the tree. Fold an irregular patch of the same needles
        // across the whorl inside the crown. Each vertex receives the
        // same wind coordinates as the vertical branches at that height.
        let j = geo.positions.len() as u32;
        let turn = (seed.rotate_left(13) & 255) as f32 * (std::f32::consts::FRAC_PI_2 / 256.);
        let cap = whorl::for_chart(tile as usize, pivot.x, exterior || matches!(site, CrownSite::Scattered(..)));
        if exterior {
            // Share the high diagonal in both position and UV. Extend the
            // sample beyond the needle quartiles so twig tips end in air,
            // instead of slicing a straight edge through the dense centre.
            let upper = (cap.peak.y - 0.16).max(0.03);
            let lower = cap.tip(0., 1., 0., 0.95).2.y.clamp(0.64, 0.97);
            let (s, c) = turn.sin_cos();
            let axis = Vec3::new(s, 0., c);
            let across = Vec3::new(c, 0., -s);
            for (arm, drop, u, v) in [
                (axis * 0.98, 0.03, 0.03, upper),
                (across * 1.04, 0.14, 0.03, lower),
                (-axis * 0.94, 0.02, 0.97, lower),
                (-across * 1.01, 0.09, 0.97, upper),
            ] {
                let t = cap.height - drop;
                let local = arm * (cap.radius * width) + Vec3::Y * (t * height);
                vertex(geo, local, Vec3::Y + arm * 0.81, t, u, v);
            }
            geo.indices.extend([j, j + 1, j + 2, j, j + 2, j + 3]);
        } else {
            vertex(geo, Vec3::Y * (cap.height * height), Vec3::Y, cap.height, cap.peak.x, cap.peak.y);
            // Adjacent faces share their UV edge. Flip the twig fan and
            // vary its reach so tips follow the gaps of the source tree.
            let whorl = [
                (0.380, 0.88,  0.320, 0.744),
                (0.470, 1.08, -0.290, 0.709),
                (0.410, 0.97,  0.348, 0.674),
                (0.335, 1.17, -0.283, 0.744),
            ];
            for (k, (t, reach, u, v)) in whorl.into_iter().enumerate() {
                let (x, z) = (turn + k as f32 * std::f32::consts::FRAC_PI_2).sin_cos();
                let (t, reach, uv) = cap.tip(t, reach, u, v);
                let arm = Vec3::new(x, 0., z) * reach;
                let local = arm * (cap.radius * width) + Vec3::Y * (t * height);
                vertex(geo, local, Vec3::Y + arm * 0.81, t, uv.x, uv.y);
            }
            for k in 0..4 {
                geo.indices.extend([j, j + 1 + k, j + 1 + (k + 1) % 4]);
            }
        }
    }
}

#[derive(Default)]
struct Tile {
    trees: Vec<Tree>,
    entity: Option<Entity>,
}

type EditStamp = (
    usize,
    Option<(u32, u32, u32, u16)>,
    Option<(u32, u32, u32, u16)>,
    Option<(u32, u32, u32, u16)>,
);

fn edit_stamp(edits: &[voxel::Edit]) -> EditStamp {
    let key = |e: &voxel::Edit| (e.x, e.y, e.z, e.mat);
    (
        edits.len(),
        edits.first().map(key),
        edits.get(edits.len() / 2).map(key),
        edits.last().map(key),
    )
}

/// Only grouped, planted crowns. Grass and distant backdrop sprites use
/// the same shader but must not be added to the physical grove twice.
#[derive(Component)]
pub(super) struct CrownPage;

#[derive(Default)]
pub(super) struct Woods {
    fringe: range_fringes::Patches,
    generation: Option<u64>,
    canopy: Option<Handle<grass::FoliageMaterial>>,
    tiles: BTreeMap<[i32; 2], Tile>,
    elevated_tiles: BTreeSet<[i32; 2]>,
    near_cells: HashSet<[i32; 2]>,
    match_species: bool,
    bindings_active: bool,
    canopy_steps: u8,
    built_initial: bool,
    revision: u64,
    tick: u32,
    removed: usize,
    last_edits: EditStamp,
    last_world_mutation_epoch: u64,
    last_terrain_revision: u64,
    last_window: TerrainWindow,
}

fn tile(x: i32, z: i32) -> [i32; 2] {
    [x.div_euclid(TILE), z.div_euclid(TILE)]
}

/// A material edit can touch a crown whose trunk belongs to the next
/// page. Only the immediately adjacent pages can own one of these voxels.
fn mark_forest_edit(dirty: &mut HashSet<[i32; 2]>, x: i32, z: i32, scattered: bool) {
    let r = if scattered { modding::range::TreeSite::REACH as i32 } else { 0 };
    let a = tile(x-r, z-r);
    let b = tile(x+r, z+r);
    for j in a[1]..=b[1] {
        for i in a[0]..=b[0] {
            dirty.insert([i, j]);
        }
    }
}

/// Keep ownership after a tree falls. Its 17 horizontal chords are
/// disjoint from all other crowns before the coarse GPU mask is packed.
fn paint_scattered_tree(
    x: i32, z: i32,
    paint: &mut impl FnMut([i32; 2], [i32; 2], u16, bool),
) {
    paint([x-1, z-1], [x+2, z+2], 5, true);
    for dz in -8..=8 {
        let half = (80_i32 - dz*dz).isqrt();
        paint([x-half, z+dz], [x+half+1, z+dz+1], 4, true);
    }
}

/// Stock windows can contain planted voxels even when the automatic
/// density test would skip a cell. In those layouts inspect the mask
/// directly at the legacy trunk position.
pub(super) fn stock_pine(cx: i32, cz: i32) -> (i32, i32, u32) {
    let seed = (cx as u32).wrapping_mul(73_856_093) ^ (cz as u32).wrapping_mul(19_349_663);
    (cx * 28 + 8 + (seed % 11) as i32, cz * 28 + 8 + ((seed >> 7) % 11) as i32, seed)
}

/// Select whole trees in a stable world order. The crown and trunk
/// change hands together. An interactive stump never takes this path.
fn use_silhouette([cx, cz]: [i32; 2], steps: u8) -> bool {
    if steps == 0 || cx < 0 || cz < 0 {
        return false;
    }
    let seed = (cx as u32).rotate_left(16) ^ cz as u32 ^ 0x66cc_8faf;
    range_landscape::hash(seed) % u32::from(streaming::CANOPY_STEPS) < u32::from(steps)
}

fn tile_of_tree_key([kx, kz]: [i32; 2]) -> [i32; 2] {
    if kx < 0 || kz < 0 {
        tile(-kx, -kz)
    } else {
        [kx.div_euclid(TILE / 28), kz.div_euclid(TILE / 28)]
    }
}

fn window_pages(w: TerrainWindow, padding: i32) -> impl Iterator<Item = [i32; 2]> {
    let span = |axis: usize| {
        let lo = w.origin[axis] - padding;
        let hi = w.origin[axis] + w.dims[axis] as i32 + padding;
        if hi <= lo {
            0..=-1
        } else {
            lo.div_euclid(TILE)..=(hi - 1).div_euclid(TILE)
        }
    };
    let z_range = span(2);
    span(0).flat_map(move |tx| z_range.clone().map(move |tz| [tx, tz]))
}

/// Revisit the old detailed tiles as well as the new footprint. Cells
/// entering or leaving a prop slot can sit outside both windows after a cut.
fn candidate_tiles<T>(
    tiles: &BTreeMap<[i32; 2], T>,
    detailed: &BTreeSet<[i32; 2]>,
    dirty: &HashSet<[i32; 2]>,
    previous: &HashSet<[i32; 2]>,
    next: Option<&HashSet<[i32; 2]>>,
    window: TerrainWindow,
    full_sweep: bool,
) -> Vec<[i32; 2]> {
    if full_sweep {
        return tiles.keys().copied().collect();
    }
    let mut pages = BTreeSet::new();
    if let Some(next) = next {
        pages.extend(detailed.iter().copied());
        pages.extend(window_pages(window, 128));
        pages.extend(
            next.symmetric_difference(previous)
                .copied()
                .map(tile_of_tree_key),
        );
    }
    pages.extend(dirty.iter().copied());
    pages.into_iter().filter(|p| tiles.contains_key(p)).collect()
}

/// Precomputed AABB acceleration for `sim-core::RangeTerrain::tree_cell` exclusions
/// (`road_at(..., 10)`, `canyon_floor`, `canyon_ramp_height`, clear/unit/firing-lane boxes).
struct TreeExclusions {
    roads: Vec<([i32; 2], [i32; 2], i128, [i32; 2], [i32; 2])>,
    canyons: Vec<(usize, [i32; 2], [i32; 2])>,
    necks: Vec<(usize, [i32; 2], [i32; 2])>,
    ramps: Vec<(usize, [i32; 2], [i32; 2])>,
}

impl TreeExclusions {
    fn new(map: &RangeLayout) -> Self {
        let mut roads = Vec::new();
        for road in &map.roads {
            let rad_i32 = road.width / 2 + 10;
            let rad = i128::from(rad_i32);
            for seg in road.points.windows(2) {
                let (a, b) = (seg[0], seg[1]);
                let lo = [a[0].min(b[0]) - rad_i32, a[1].min(b[1]) - rad_i32];
                let hi = [a[0].max(b[0]) + rad_i32, a[1].max(b[1]) + rad_i32];
                roads.push((a, b, rad, lo, hi));
            }
        }
        let canyons = map
            .canyons
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let (lo, hi) = c.bounds();
                (i, lo, hi)
            })
            .collect();
        let necks = map
            .necks
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let (lo, hi) = n.bounds();
                (i, lo, hi)
            })
            .collect();
        let ramps = map
            .canyon_ramps
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let (lo, hi) = r.bounds();
                (i, lo, hi)
            })
            .collect();
        Self {
            roads,
            canyons,
            necks,
            ramps,
        }
    }

    fn road_at(&self, x: u32, z: u32) -> bool {
        let (xi, zi) = (x as i32, z as i32);
        self.roads.iter().any(|&(a, b, rad, lo, hi)| {
            if a != b && (xi < lo[0] || xi > hi[0] || zi < lo[1] || zi > hi[1]) {
                return false;
            }
            road_contains(x, z, a, b, rad)
        })
    }

    fn canyon_floor(&self, map: &RangeLayout, x: i32, z: i32) -> Option<i32> {
        if self.necks.iter().any(|&(i, lo, hi)| {
            x >= lo[0] && x < hi[0] && z >= lo[1] && z < hi[1] && map.necks[i].contains(x, z)
        }) {
            return None;
        }
        let mut floor: Option<i32> = None;
        for &(i, lo, hi) in &self.canyons {
            if x < lo[0] || x >= hi[0] || z < lo[1] || z >= hi[1] {
                continue;
            }
            if let Some(cf) = map.canyons[i].floor(x, z, map.ground_level) {
                floor = Some(floor.map_or(cf, |old| old.min(cf)));
            }
        }
        floor
    }

    fn canyon_ramp_height(&self, map: &RangeLayout, x: i32, z: i32) -> Option<i32> {
        let mut top: Option<i32> = None;
        for &(i, lo, hi) in &self.ramps {
            if x < lo[0] || x >= hi[0] || z < lo[1] || z >= hi[1] {
                continue;
            }
            if let Some(rh) = map.canyon_ramps[i].height(x, z) {
                top = Some(top.map_or(rh, |old| old.max(rh)));
            }
        }
        top
    }

    /// Exact match for `sim-core::RangeTerrain::tree_cell` exclusion predicates
    /// (`extended = true` whenever `sim.layout.is_some()`).
    fn excluded(&self, map: &RangeLayout, tx: u32, tz: u32) -> bool {
        let (xi, zi) = (tx as i32, tz as i32);
        if (xi >= map.clear_min[0] - 10
            && xi < map.clear_max[0] + 10
            && zi >= map.clear_min[1] - 10
            && zi < map.clear_max[1] + 10)
            || ((328..425).contains(&tx) && (273..332).contains(&tz))
            || (tx < 448 && (298..=386).contains(&tz))
        {
            return true;
        }
        self.road_at(tx, tz)
            || self.canyon_floor(map, xi, zi).is_some()
            || self.canyon_ramp_height(map, xi, zi).is_some()
    }
}

impl Woods {
    fn seed(&mut self, sim: &BlastRange, grid: &mut CanopyGrid) {
        let Some(map) = sim.layout.as_ref() else {
            return;
        };
        // Do not depend on which representation happens to be resident
        // when a page is rebuilt. Studio subsets can lack fir/veteran LODs.
        self.match_species = map.scattered_forest && world_bindings::proving_ground(map);
        *grid = CanopyGrid::new(map.size);
        self.seed_with_paint(sim, |lo, hi, mat, covered| {
            grid.paint(lo, hi, mat, covered);
        });
    }

    fn seed_with_paint(
        &mut self,
        sim: &BlastRange,
        mut paint: impl FnMut([i32; 2], [i32; 2], u16, bool),
    ) {
        let Some(map) = sim.layout.as_ref() else {
            return;
        };
        let mut plant = |t: Tree| {
            let [x, _, z] = t.root;
            debug_assert_eq!(tile_of_tree_key(t.key), tile(x, z));
            if t.standing(sim) {
                self.tiles.entry(tile(x, z)).or_default().trees.push(t);
            }
        };
        let exclusions = TreeExclusions::new(map);
        // Share the candidate and thinning decisions across all levels
        // of detail. A root always stays in its own 2.8 m habitat cell.
        for cz in 0..map.size[2].div_ceil(28) {
            for cx in 0..map.size[0].div_ceil(28) {
                let Some(site) = modding::range::TreeSite::in_cell(Some(map), cx, cz) else {
                    continue;
                };
                let (x, z, seed, height) = (site.x, site.z, site.seed, site.height);
                let (xi, zi) = (x as i32, z as i32);
                if exclusions.excluded(map, x, z) {
                    continue;
                }
                let Some(y) = sim.world.soil_height(x, z) else {
                    continue;
                };
                if map.scattered_forest {
                    paint_scattered_tree(xi, zi, &mut paint);
                } else {
                    let (a, b) = (cx as i32 * 28, cz as i32 * 28);
                    for material in [4, 5] {
                        paint([a, b], [a + 28, b + 28], material, true);
                    }
                }
                plant(Tree {
                    key: [cx as i32, cz as i32],
                    root: [xi, y as i32, zi],
                    height: height as i32,
                    stem_height: None,
                    seed,
                    is_standing: true,
                    visible: false,
                    elevated: None,
                    spread: range_fringes::crown::stand_spread(map, xi, zi),
                    planted_width: None,
                });
            }
        }
        // Hand-planted trees have four owned blocks rather than a lattice cell.
        let mut planted = vec![false; map.blocks.len()];
        for i in planted_tree_indices(map) {
            let b = &map.blocks[i..i + 4];
            planted[i..i + 4].fill(true);
            let x = (b[0].min[0] + b[0].max[0]) / 2;
            let z = (b[0].min[2] + b[0].max[2]) / 2;
            let y = b[0].min[1];
            let exposed_stem = (b[1].min[1].min(b[0].max[1]) - y).max(1);
            plant(Tree {
                key: [-x, -z],
                root: [x, y, z],
                height: b[3].max[1] - y,
                stem_height: Some(exposed_stem),
                seed: (i as u32).wrapping_mul(73_856_093),
                is_standing: true,
                visible: false,
                elevated: None,
                spread: 1.,
                planted_width: Some((b[1].max[0] - b[1].min[0]) as f32),
            });
        }
        // Physical material 4 is also glazing, and timber buildings use 5.
        // Authored non-tree blocks take priority over the procedural forest.
        for own in [true, false] {
            for (b, &tree) in map.blocks.iter().zip(&planted) {
                if tree == own {
                    paint([b.min[0], b.min[2]], [b.max[0], b.max[2]], b.material, own);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn publish(
    mut commands: Commands,
    scene: Res<Scene>,
    mut gas: ResMut<GasInput>,
    batch: Res<world_bindings::Batch>,
    mut plant_visibility: Query<&mut Visibility, With<world_bindings::Plant>>,
    streaming: Res<streaming::Streaming>,
    camera: Query<&Projection, With<GasCamera>>,
    mut woods: Local<Woods>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<grass::FoliageMaterial>>,
    mut foliage: Option<ResMut<grass::FoliageShared>>,
    mut buffers: Option<ResMut<Assets<ShaderBuffer>>>,
    mut images: ResMut<Assets<Image>>,
) {
    let woods = &mut *woods;
    let active = gas.params.world_quality.x > 0.5;
    let generation = active.then_some(scene.generation);
    let reset = generation != woods.generation || scene.sim.tick < woods.tick;
    if reset {
        for t in woods.tiles.values() {
            for pair in t.trees.iter().filter_map(|tree| tree.elevated) {
                for entity in pair {
                    commands.entity(entity).despawn();
                }
            }
            if let Some(entity) = t.entity {
                commands.entity(entity).despawn();
            }
        }
        woods.tiles.clear();
        woods.elevated_tiles.clear();
        woods.near_cells.clear();
        woods.built_initial = false;
        woods.generation = generation;
        let mut grid = CanopyGrid::default();
        if active {
            woods.seed(&scene.sim, &mut grid);
        }
        gas.canopy = grid;
    }
    if !active {
        woods.fringe.clear(&mut commands);
        gas.fringe_light = None;
        return;
    }
    let canopy = woods.canopy.get_or_insert_with(|| {
        let mut atlas = render::tex::tile_image(
            render::look::Tile {
                size: 1024,
                mips: 11,
                rgba: grass::atlas_mips(pines(), 0.42),
            },
            true,
        );
        keep_crown_charts(&mut atlas);
        if render::gas::water_rays::requested() {
            atlas.asset_usage |= bevy::asset::RenderAssetUsages::MAIN_WORLD;
        }
        let tex = images.add(atlas);
        let base = StandardMaterial {
            base_color_texture: Some(tex),
            reflectance: 0.08,
            perceptual_roughness: 1.0,
            alpha_mode: AlphaMode::Mask(0.42),
            cull_mode: None,
            ..default()
        };
        grass::make_foliage_material(
            grass::FoliageLayer::Woods,
            base,
            scene.sim.layout.as_ref(),
            &gas,
            foliage.as_deref_mut(),
            &mut materials,
            buffers.as_deref_mut(),
        )
    });
    woods.fringe.sync(range_fringes::Layer::Trees,&gas,&camera,&mut commands,&mut meshes,canopy,
        |geo,site|Tree::silhouette(geo,site.base,site.size.round() as i32,site.seed,
            gas.ground_survey.as_deref().map_or(CrownSite::Stock, |s| CrownSite::Exterior(s, site.moisture))));
    gas.fringe_light.clone_from(&woods.fringe.light);
    let edits = scene.sim.world.edits();
    let stamp = edit_stamp(edits);
    let world_epoch = scene.sim.world.mutation_epoch();
    let damaged = scene.sim.removed != woods.removed;
    let current = woods.tick == scene.sim.tick;
    let edits_flushed = !reset && current && stamp != woods.last_edits && !edits.is_empty();
    let revision_flushed = !reset
        && world_epoch != woods.last_world_mutation_epoch
        && gas.terrain_revision != woods.last_terrain_revision
        && gas.window == woods.last_window;
    let paused_edit = edits_flushed || revision_flushed || (!reset && world_epoch != woods.last_world_mutation_epoch);
    let cut = streaming.rebase_lod(gas.window);
    // Zooming out can suspend an empty mask without incrementing prop_revision.
    // Revisit old elevated pages even while the scene is paused, in both directions.
    let bindings_active = !streaming.props_suspended && batch.active_in(scene.generation);
    let scattered = scene.sim.layout.as_ref().is_some_and(|map| map.scattered_forest);
    let steps = if scattered && bindings_active { streaming.canopy_steps } else { 0 };
    let changed = reset || cut || woods.revision != gas.prop_revision
        || woods.bindings_active != bindings_active || woods.canopy_steps != steps;
    woods.bindings_active = bindings_active;
    if !changed && !damaged && !paused_edit && current {
        woods.last_edits = stamp;
        woods.last_world_mutation_epoch = world_epoch;
        woods.last_terrain_revision = gas.terrain_revision;
        woods.last_window = gas.window;
        return;
    }
    let missed = scene.sim.tick > woods.tick.saturating_add(1);
    woods.tick = scene.sim.tick;
    woods.removed = scene.sim.removed;
    woods.revision = gas.prop_revision;
    woods.last_edits = stamp;
    woods.last_world_mutation_epoch = world_epoch;
    woods.last_terrain_revision = gas.terrain_revision;
    woods.last_window = gas.window;
    if !changed && !damaged && !paused_edit && edits.is_empty() {
        return;
    }
    let mut dirty = HashSet::new();
    let scattered = scene.sim.layout.as_ref().is_some_and(|map| map.scattered_forest);
    if !current || edits_flushed {
        for pos in edits {
            mark_forest_edit(&mut dirty, pos.x as i32, pos.z as i32, scattered);
        }
    }
    if revision_flushed
        && dirty.is_empty()
        && gas.distant_edits.is_empty()
        && gas.window.dims[0] > 0
    {
        let dirty_words: usize = gas.terrain_dirty.iter().map(|r| r.len()).sum();
        if !gas.terrain_dirty.is_empty() && dirty_words <= 8192 {
            let w = gas.window;
            for span in &gas.terrain_dirty {
                for word_idx in span.clone() {
                    let p0 = w.position(word_idx * 8);
                    mark_forest_edit(&mut dirty, p0[0], p0[2], scattered);
                    mark_forest_edit(&mut dirty, p0[0] + 7, p0[2], scattered);
                }
            }
        }
    }
    let full_damage_scan = (damaged || paused_edit) && (missed || dirty.is_empty());
    let full_sweep = !woods.built_initial || full_damage_scan;
    let mut owner_changed = false;
    let near = (changed || full_sweep).then(|| {
        if !bindings_active {
            return HashSet::new();
        }
        let switching = steps != 0 || woods.canopy_steps != 0;
        batch.tree_cells().filter_map(|(key, pair)| {
            let Some(pair) = pair.filter(|_| switching) else { return Some(key) };
            // A surviving slot can extend outside the seed bounds or
            // belong to a clipped stem. Keep it until a live card exists.
            let card = use_silhouette(key, steps)
                && woods.tiles.get(&tile_of_tree_key(key)).is_some_and(|page| {
                    page.trees.iter().any(|tree| tree.key == key && tree.is_standing)
                });
            let next = if card { Visibility::Hidden } else { Visibility::Inherited };
            for entity in pair {
                if let Ok(mut visibility) = plant_visibility.get_mut(entity) {
                    if *visibility != next {
                        *visibility = next;
                        owner_changed = true;
                    }
                }
            }
            (!card).then_some(key)
        }).collect()
    });
    if owner_changed {
        world_bindings::refresh_plant_budget();
    }
    woods.canopy_steps = steps;
    let mut budget = if bindings_active && steps < streaming::CANOPY_STEPS {
        batch.elevated_budget()
    } else { 0 };
    if !changed && !full_sweep {
        let reserved: usize = woods
            .elevated_tiles
            .iter()
            .filter(|coord| !dirty.contains(*coord))
            .filter_map(|coord| woods.tiles.get(coord))
            .flat_map(|tile| &tile.trees)
            .filter(|tree| tree.elevated.is_some())
            .count();
        budget = budget.saturating_sub(reserved);
    }
    let candidates = candidate_tiles(
        &woods.tiles,
        &woods.elevated_tiles,
        &dirty,
        &woods.near_cells,
        near.as_ref(),
        batch.window(),
        full_sweep,
    );
    if let Some(near_set) = near {
        woods.near_cells = near_set;
    }
    woods.built_initial = true;

    for coord in candidates {
        let Some(t) = woods.tiles.get_mut(&coord) else {
            continue;
        };
        let check = dirty.contains(&coord) || full_damage_scan;
        let mut rebuild = false;
        let mut tile_has_elevated = false;
        for tree in &mut t.trees {
            if check && tree.is_standing {
                tree.is_standing = tree.standing(&scene.sim);
            }
            let visible = !woods.near_cells.contains(&tree.key) && tree.is_standing;
            let was_card = tree.visible && tree.elevated.is_none();
            let [x, _, z] = tree.root;
            let detailed = visible && budget > 0 && !use_silhouette(tree.key, steps)
                && batch.elevated_tree(x, z, !cut && tree.elevated.is_some());
            budget -= usize::from(detailed);
            tile_has_elevated |= detailed;
            if detailed && tree.elevated.is_none() {
                tree.elevated = Some(batch.spawn_elevated_tree(
                    &mut commands,
                    tree.root,
                    tree.height,
                    tree.planted_width,
                    scattered.then_some(tree.spread),
                ));
            } else if !detailed {
                if let Some(pair) = tree.elevated.take() {
                    for entity in pair {
                        commands.entity(entity).despawn();
                    }
                }
            }
            tree.visible = visible;
            rebuild |= was_card != (visible && !detailed);
        }
        if tile_has_elevated {
            woods.elevated_tiles.insert(coord);
        } else {
            woods.elevated_tiles.remove(&coord);
        }
        if !rebuild {
            continue;
        }
        let mut geo = grass::TileGeometry::default();
        for tree in t.trees.iter().filter(|t| t.visible && t.elevated.is_none()) {
            tree.emit(&mut geo, scattered, woods.match_species);
        }
        if let Some(old) = t.entity.take() {
            commands.entity(old).despawn();
        }
        if !geo.indices.is_empty() {
            let proof = reflectors::forest_proof::CrownSet::capture(&geo.positions, false);
            let mut cards = crown_page(geo);
            if render::gas::water_rays::requested() {
                cards.asset_usage |= bevy::asset::RenderAssetUsages::MAIN_WORLD;
            }
            let mut entity = commands.spawn((
                CrownPage,
                Mesh3d(meshes.add(cards)),
                MeshMaterial3d(canopy.clone()),
                Transform::IDENTITY,
            ));
            if let Some(proof) = proof { entity.insert(proof); }
            t.entity = Some(entity.id());
        }
    }
}

#[cfg(test)]
pub(super) fn canopy_fixture() -> RangeLayout {
    let mut layout =
        RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
    layout.procedural_relief = false;
    layout.forest_regions = Some(vec![modding::range::RangeForest {
        min: [64, 64],
        max: [224, 224],
        density: 100,
        fade_at_edge: false,
        habitat: String::new(),
        tree_height: Some([24, 30]),
    }]);
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_candidate_tiles_match_full_sweep_across_pans_cuts_budget_and_edits() {
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct SimTree {
            key: [i32; 2],
            root: [i32; 3],
            standing: bool,
            visible: bool,
            elevated: bool,
        }

        let mut ref_tiles: BTreeMap<[i32; 2], Vec<SimTree>> = BTreeMap::new();
        for cz in 0..96i32 {
            for cx in 0..96i32 {
                if ((cx * 17 + cz * 31) % 3) == 0 {
                    continue;
                }
                let x = cx * 28 + 12;
                let z = cz * 28 + 14;
                let key = if (cx + cz) % 19 == 0 { [-x, -z] } else { [cx, cz] };
                assert_eq!(tile_of_tree_key(key), tile(x, z));
                ref_tiles.entry(tile(x, z)).or_default().push(SimTree {
                    key,
                    root: [x, 32, z],
                    standing: true,
                    visible: false,
                    elevated: false,
                });
            }
        }
        let mut inc_tiles = ref_tiles.clone();
        let mut elevated_tiles: BTreeSet<[i32; 2]> = BTreeSet::new();
        let mut near_cells: HashSet<[i32; 2]> = HashSet::new();
        let mut built_initial = false;

        let elevated_in_win = |w: TerrainWindow, x: i32, z: i32, prev: bool| -> bool {
            let margin = if prev { 128 } else { 64 };
            [x, z].into_iter().zip([0, 2]).all(|(p, axis)| {
                let start = w.origin[axis];
                p >= start - margin && p < start + w.dims[axis] as i32 + margin
            })
        };

        let steps = [
            // (origin_xz, changed, cut, budget, felled_xz)
            ([0, 0], true, true, 40usize, None),
            ([256, 128], true, false, 40, None),
            ([256, 128], false, false, 40, Some([320, 210])),
            ([1024, 1024], true, true, 25, None),
            ([1152, 1024], true, false, 60, Some([1200, 1100])),
            ([1152, 1024], false, false, 60, Some([1350, 1320])),
            ([400, 1600], true, false, 50, None),
        ];

        for (step_idx, &(origin_xz, changed, cut, total_budget, felled)) in steps.iter().enumerate() {
            let win = TerrainWindow {
                origin: [origin_xz[0], 0, origin_xz[1]],
                dims: [512, 128, 512],
            };
            let mut dirty = HashSet::new();
            if let Some([fx, fz]) = felled {
                let c = tile(fx, fz);
                dirty.insert(c);
                for map in [&mut ref_tiles, &mut inc_tiles] {
                    if let Some(list) = map.get_mut(&c) {
                        for tr in list.iter_mut().take(2) {
                            tr.standing = false;
                        }
                    }
                }
            }
            let near: HashSet<[i32; 2]> = ref_tiles
                .values()
                .flatten()
                .filter(|tr| {
                    tr.root[0] >= win.origin[0]
                        && tr.root[0] < win.origin[0] + 256
                        && tr.root[2] >= win.origin[2]
                        && tr.root[2] < win.origin[2] + 256
                })
                .map(|tr| tr.key)
                .collect();

            // 1. Reference full sweep
            {
                let eff_near = if changed || !built_initial { &near } else { &near_cells };
                let mut budget = total_budget;
                if !changed && built_initial {
                    let reserved = ref_tiles
                        .iter()
                        .filter(|(coord, _)| !dirty.contains(*coord))
                        .flat_map(|(_, list)| list.iter())
                        .filter(|tr| tr.elevated)
                        .count();
                    budget = budget.saturating_sub(reserved);
                }
                for (&coord, list) in &mut ref_tiles {
                    let check = dirty.contains(&coord);
                    if !changed && built_initial && !check {
                        continue;
                    }
                    for tr in list {
                        let visible = !eff_near.contains(&tr.key)
                            && ((!check && tr.visible) || tr.standing);
                        let detailed = visible
                            && budget > 0
                            && elevated_in_win(win, tr.root[0], tr.root[2], !cut && tr.elevated);
                        budget -= usize::from(detailed);
                        tr.visible = visible;
                        tr.elevated = detailed;
                    }
                }
            }

            // 2. Incremental candidate sweep
            {
                let full_sweep = !built_initial;
                let mut budget = total_budget;
                if !changed && !full_sweep {
                    let reserved: usize = elevated_tiles
                        .iter()
                        .filter(|coord| !dirty.contains(*coord))
                        .filter_map(|coord| inc_tiles.get(coord))
                        .flat_map(|list| list.iter())
                        .filter(|tr| tr.elevated)
                        .count();
                    budget = budget.saturating_sub(reserved);
                }
                let candidates = candidate_tiles(
                    &inc_tiles,
                    &elevated_tiles,
                    &dirty,
                    &near_cells,
                    (changed || full_sweep).then_some(&near),
                    win,
                    full_sweep,
                );
                if !full_sweep {
                    assert!(candidates.len() < inc_tiles.len() / 2);
                }
                if changed || full_sweep {
                    near_cells = near;
                }
                built_initial = true;
                for coord in candidates {
                    let list = inc_tiles.get_mut(&coord).unwrap();
                    let mut has_elev = false;
                    for tr in list {
                        let visible = !near_cells.contains(&tr.key) && tr.standing;
                        let detailed = visible
                            && budget > 0
                            && elevated_in_win(win, tr.root[0], tr.root[2], !cut && tr.elevated);
                        budget -= usize::from(detailed);
                        has_elev |= detailed;
                        tr.visible = visible;
                        tr.elevated = detailed;
                    }
                    if has_elev {
                        elevated_tiles.insert(coord);
                    } else {
                        elevated_tiles.remove(&coord);
                    }
                }
            }

            assert_eq!(inc_tiles, ref_tiles, "mismatch at step {step_idx}");
        }
    }

    #[test]
    fn canopy_spread_follows_each_stem_across_silhouettes_and_leaves_plantings_alone() {
        let t = Tree {
            key: [2025 / 28, 3122 / 28],
            root: [2025, 272, 3122],
            height: 65,
            stem_height: None,
            seed: 1 << 18,
            is_standing: true,
            visible: true,
            elevated: None,
            planted_width: None,
            spread: 1.,
        };
        let draw = |tree: Tree| {
            let mut geo = grass::TileGeometry::default();
            tree.emit(&mut geo, true, false);
            geo
        };
        let span = |g: &grass::TileGeometry| {
            Vec3::from_array(g.positions[1]).distance(Vec3::from_array(g.positions[0]))
        };
        let neutral = draw(t);
        for spread in [0.79, 1.0842, 1.23] {
            let g = draw(Tree { spread, ..t });
            let [x, _, z] = t.root;
            let gain = range_fringes::crown::crown_gain(x, z, spread);
            assert!((span(&g) - span(&neutral) * spread * gain).abs() < 0.002);
            let pivot = root_pivots()[(t.seed >> 18 & 7) as usize].x;
            for j in [0, 4, 8] {
                let root = |geo: &grass::TileGeometry| {
                    Vec3::from_array(geo.positions[j])
                        .lerp(Vec3::from_array(geo.positions[j + 1]), pivot)
                };
                assert!(root(&g).distance(root(&neutral)) < 0.002);
            }
            assert_eq!(g.indices, neutral.indices);
            assert_eq!(g.uvs, neutral.uvs);
            let planted = Tree { planted_width: Some(23.), ..t };
            assert_eq!(draw(planted).positions, draw(Tree { spread, ..planted }).positions);
        }
    }

    #[test]
    fn canopy_planted_cards_share_the_mesh_centre_and_authored_width() {
        for i in 0..8 {
            let (x, z) = (421 + i as i32 * 27, 362);
            let v = pine_variation(x, z);
            let pivot = root_pivots()[i].x;
            let tree = Tree {
                key: [-x, -z],
                root: [x, 80, z],
                height: 56,
                stem_height: Some(22),
                seed: (i as u32) << 18,
                is_standing: true,
                visible: true,
                elevated: None,
                planted_width: None,
                spread: 0.79,
            };
            for width in [12., 30., 60.] {
                let t = Tree { planted_width: Some(width), ..tree };
                for scattered in [false, true] {
                    let mut geo = grass::TileGeometry::default();
                    t.emit(&mut geo, scattered, false);
                    assert_eq!(geo.triangle_count(), 10);
                    let measured = reflectors::forest_proof::CrownSet::measure(&geo.positions, false);
                    assert_eq!(measured.unwrap().len(), 1);
                    for j in [0, 4, 8] {
                        let a = Vec3::from_array(geo.positions[j]);
                        let b = Vec3::from_array(geo.positions[j + 1]);
                        let centre = a.lerp(b, pivot);
                        assert!((centre.x - (x as f32 + v.jitter_xz.x)).abs() < 0.001);
                        assert!((centre.z - (z as f32 + v.jitter_xz.y)).abs() < 0.001);
                        assert!((a.distance(b) - 1.1 * width * v.width_scale).abs() < 0.001);
                    }
                }
            }
        }
    }

    #[test]
    fn canopy_scattered_needle_tone_follows_the_root_not_the_atlas_seed() {
        let draw = |seed| {
            let mut g = grass::TileGeometry::default();
            Tree::silhouette(&mut g, [2025, 272, 3122], 65, seed, CrownSite::Scattered(1., true));
            g
        };
        // Same atlas island, pivot and jittered anchor. Vary just the eight
        // low bits that previously selected a second unrelated brightness.
        let a = draw(1 << 18);
        let b = draw((1 << 18) | 255);
        assert_eq!(a.positions, b.positions);
        assert_eq!(a.indices, b.indices);
        assert_eq!(a.uvs, b.uvs);
        assert_eq!(a.colors, b.colors);
        assert!(a.colors.iter().all(|c| c[3] == 1. && c[..3].iter().all(|&v| v > 0. && v < 1.)));
    }

    #[test]
    fn canopy_height_retains_tall_scattered_pines_at_the_mesh_handoff() {
        // A 6.5 m tree on the proving ground reaches 8.32 m in its stand.
        // Measure the crown along its own tilted stem.
        let mut tree = Tree {
            key: [2025 / 28, 3122 / 28],
            root: [2025, 272, 3122],
            height: 65,
            stem_height: None,
            seed: 1 << 18,
            is_standing: true,
            visible: true,
            elevated: None,
            planted_width: None,
            spread: 1.,
        };
        let var = grove_variation(2025, 3122);
        let single = pine_variation(2025, 3122);
        assert!(tree.height as f32 * single.height_scale > 70.);
        let up = var.rest_rotation() * Vec3::Y;
        let length = |t: &Tree, scattered| {
            let mut geo = grass::TileGeometry::default();
            t.emit(&mut geo, scattered, false);
            let d = Vec3::from_array(geo.positions[3]) - Vec3::from_array(geo.positions[0]);
            let height = d.dot(up);
            assert!((geo.uvs_b[3][1] - height).abs() < 0.002);
            height
        };
        let target = tree.height as f32 * var.height_scale;
        assert!(target > 83.);
        assert!((length(&tree, true) - 0.65 - target).abs() < 0.002);
        let edge = Tree { spread: 0.78, ..tree };
        let edge_h = tree.height as f32 * range_fringes::crown::stand_height(var.height_scale, 0.78);
        assert!((length(&edge, true) - 0.65 - edge_h).abs() < 0.002);
        assert!(edge_h > tree.height as f32 && edge_h < target);
        assert_eq!(length(&edge, false), length(&tree, false));
        assert!((length(&tree, false) - 70.).abs() < 0.002);
        tree.planted_width = Some(21.);
        assert!((length(&tree, true) - 70.).abs() < 0.002);
        tree.planted_width = None;
        tree.height = 35;
        assert!((length(&tree, true) - 0.65 - 35. * var.height_scale).abs() < 0.002);
        assert!((length(&tree, false) - 0.65 - 35. * single.height_scale).abs() < 0.002);
        tree.planted_width = Some(21.);
        assert_eq!(length(&tree, true), length(&tree, false));
    }

    #[test]
    fn canopy_habitat_ray_cutouts_keep_face_count_and_payload_for_one_tree() {
        use render::gas::water_rays::{Coating, Object, Surface};
        let read = |spread| {
            let mut geo = grass::TileGeometry::default();
            Tree::silhouette(
                &mut geo, [2025, 272, 3122], 65, 1 << 18,
                CrownSite::Scattered(spread, true),
            );
            let mesh = crown_page(geo);
            assert_eq!(Surface::face_capacity(&mesh), Some(10));
            let shape = Surface::read_cutout(
                &mesh, 0.42, |_| Coating::diffuse(Vec3::ONE),
                |uv| {
                    let texel = (uv * 1024.).as_uvec2();
                    let i = (texel.y * 1024 + texel.x) as usize;
                    PINES[i * 4 + 3] as f32 / 255.
                },
            ).unwrap();
            assert!(Object::new(shape.clone(), &GlobalTransform::IDENTITY, Vec3::ONE).is_some());
            (shape.len(), shape.payload_bytes())
        };
        let neutral = read(1.);
        assert_eq!(read(0.78), neutral);
        assert_eq!(read(1.0842), neutral);
    }

    #[test]
    fn canopy_compact_indices_keep_every_triangle_and_fall_back_before_wrapping() {
        use bevy::mesh::Indices;
        let mut g = grass::TileGeometry::default();
        Tree::silhouette(&mut g, [2025, 272, 3122], 65, 3 << 18, CrownSite::Scattered(1., true));
        let expected = g.indices.clone();
        let mesh = crown_page(g);
        let Some(Indices::U16(compact)) = mesh.indices() else { panic!() };
        assert_eq!(compact.iter().copied().map(u32::from).collect::<Vec<_>>(), expected);
        let mut large = grass::TileGeometry::default();
        large.positions.resize(65_537, [0.; 3]);
        large.indices = vec![0, 65_535, 65_536];
        assert!(matches!(crown_page(large).indices(), Some(Indices::U32(v)) if v == &[0, 65_535, 65_536]));
    }

    #[test]
    fn canopy_chart_tracks_the_same_species_across_zoom_and_preserves_mean_cover() {
        let mut roots = [None; 3];
        for i in 0..160 {
            let root = Vec3::new(i as f32 * 28. + 0.5, 0., 72.5);
            roots[world_bindings::conifer_form(root)] = Some(root);
        }
        let mut lower = [0_f32; 8];
        let mut total = [0_f32; 8];
        for (pos, pixel) in PINES[..1024*1024*4].chunks_exact(4).enumerate() {
            let index = (pos / 1024 / 512)*4 + (pos % 1024)/256;
            if pixel[3] >= 108 {
                total[index] += 1.;
                if pos / 1024 % 512 >= 256 {
                    lower[index] += 1.;
                }
            }
        }
        let mut cover = 0.;
        let mut skirt = [0.; 3];
        for (species, root) in roots.into_iter().enumerate() {
            let root = root.unwrap();
            for island in 0..8 {
                let chart = stand_chart(root, island);
                assert_eq!(chart, stand_chart(root + Vec3::Y*62., island));
                let tile = chart as usize;
                cover += total[tile] * [0.46, 0.32, 0.22][species];
                skirt[species] += lower[tile] / total[tile];
                let mut geo = grass::TileGeometry::default();
                Tree::silhouette(&mut geo, [root.x as i32, 70, root.z as i32], 52,
                    island << 18, CrownSite::Scattered(1., true));
                for uv in &geo.uvs {
                    assert_eq!((uv[0]*4.) as u32 + 4*((uv[1]*2.) as u32), chart);
                }
                let at = |j: usize| Vec3::from_array(geo.positions[j])
                    .lerp(Vec3::from_array(geo.positions[j+1]), root_pivots()[tile].x);
                assert!(at(0).distance(at(4)) < 0.002 && at(0).distance(at(8)) < 0.002);
            }
        }
        assert!(skirt[1] > skirt[0] && skirt[0] > skirt[2]);
        let ratio = cover / total.iter().sum::<f32>();
        assert!((0.98..1.02).contains(&ratio), "mean cover ratio {ratio}");
    }

    #[test]
    fn canopy_sampler_stops_at_the_last_calibrated_two_column_chart() {
        use bevy::image::ImageSampler;
        let mut atlas = Image::default();
        atlas.sampler = ImageSampler::Descriptor(Default::default());
        keep_crown_charts(&mut atlas);
        let ImageSampler::Descriptor(sampler) = &mut atlas.sampler else { panic!() };
        assert_eq!(sampler.lod_min_clamp, 0.);
        assert_eq!(sampler.lod_max_clamp, 7.);
        let side = 1024 >> sampler.lod_max_clamp as u32;
        assert_eq!((side / 4, side / 2), (2, 4));
        sampler.lod_max_clamp = 6.;
        keep_crown_charts(&mut atlas);
        let ImageSampler::Descriptor(sampler) = &atlas.sampler else { panic!() };
        assert_eq!(sampler.lod_max_clamp, 6.);
    }

    #[test]
    fn canopy_atlas_and_mesh_agree() {
        assert_eq!(PINES.len(), 5_592_404);
        let mut batch = grass::TileGeometry::default();
        for i in 0..8 {
            let tree = Tree {
                key: [21, 5],
                root: [600, 272, 151],
                height: 34,
                stem_height: None,
                seed: i << 18,
                is_standing: true,
                visible: true,
                elevated: None,
                planted_width: None,
                spread: 1.,
            };
            let offset = batch.positions.len();
            tree.emit(&mut batch, false, false);
            let pivot = root_pivots()[i as usize];
            assert!((0.37..0.61).contains(&pivot.x) && (0.90..1.0).contains(&pivot.y));
            let base = |j| {
                Vec3::from_array(batch.positions[offset + j])
                    .lerp(Vec3::from_array(batch.positions[offset + j + 1]), pivot.x)
            };
            assert!(base(0).distance(base(4)) < 0.001 && base(0).distance(base(8)) < 0.001);
            for j in [0, 4, 8] {
                let normal = |k: usize| Vec3::from_array(batch.normals[offset + j + k]);
                let skirt = normal(0).dot(normal(1));
                let tip = normal(2).dot(normal(3));
                assert!(skirt < 0.15 && skirt + 0.28 < tip);
                // The edge directions may be tilted by pine_variation.
                // Measure them in the tree's own frame, not world up.
                let y = pine_variation(600, 151).rest_rotation() * Vec3::Y;
                assert!((0..4).all(|k| normal(k).dot(y) > 0.47));
            }
            // The folded branch whorl must face up, stay on its own
            // atlas island and shake in phase with the upright cards.
            let up = pine_variation(600, 151).rest_rotation() * Vec3::Y;
            let peak = Vec3::from_array(batch.positions[offset + 12]);
            let mut projected = 0.;
            for k in 0..4 {
                let r = offset + 13 + k;
                let b = Vec3::from_array(batch.positions[r]) - peak;
                let c = Vec3::from_array(batch.positions[offset + 13 + ((k + 1) % 4)]) - peak;
                let area = b.cross(c).dot(up) * 0.5;
                assert!(area > 0. && b.dot(up) < -6.);
                projected += area;
                assert_eq!(batch.uvs_b[r][1], batch.uvs_b[offset][1]);
                let uv = batch.uvs[r];
                assert_eq!((uv[0] * 4.) as u32 + 4 * (uv[1] * 2.) as u32, i);
            }
            assert!(projected > 30.);
        }
        assert_eq!(batch.triangle_count(), 80);
        assert!(batch.uvs.iter().flatten().all(|v| *v > 0. && *v < 1.));
        assert!(batch
            .normals
            .iter()
            .all(|&n| (Vec3::from_array(n).length_squared() - 1.).abs() < 1e-5));
    }

    #[test]
    fn scattered_forest_edits_across_pages_and_paints_only_the_crown() {
        let mut dirty = HashSet::new();
        mark_forest_edit(&mut dirty, TILE+6, 2*TILE-2, true);
        assert_eq!(dirty, HashSet::from([[0,1],[0,2],[1,1],[1,2]]));
        let mut cells = HashSet::new();
        paint_scattered_tree(41, 41, &mut |lo, hi, mat, covered| {
            assert!(covered);
            for z in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    assert!(cells.insert((x, z, mat)));
                }
            }
        });
        for i in -10i32..=10 {
            for j in -10i32..=10 {
                assert_eq!(cells.contains(&(41+i,41+j,4)), i*i+j*j < 81);
                assert_eq!(cells.contains(&(41+i,41+j,5)), i.abs() <= 1 && j.abs() <= 1);
            }
        }
        assert!(!cells.contains(&(34,34,4)));
    }

    #[test]
    fn scattered_forest_fells_only_the_edited_tree_while_paused() {
        check_paused_felling(true);
    }

    #[test]
    fn paused_terrain_edit_fells_canopy_trees_without_tick_advance() {
        check_paused_felling(false);
    }

    fn paused_forest(scattered: bool) -> (App, Vec<[i32; 3]>) {
        let mut layout = super::canopy_fixture();
        layout.scattered_forest = scattered;
        if scattered {
            layout.forest_regions.as_mut().unwrap()[0].habitat = "f".repeat(36);
        }
        let sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let mut probe_woods = Woods::default();
        probe_woods.seed(&sim, &mut CanopyGrid::default());
        let roots: Vec<[i32; 3]> = probe_woods
            .tiles
            .values()
            .flat_map(|t| t.trees.iter().map(|tree| tree.root))
            .collect();
        assert!(!roots.is_empty(), "expected standing forest trees");

        let scene = Scene {
            sim,
            generation: 3,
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
        };
        let mut gas = GasInput::default();
        gas.params.world_quality.x = 1.0;
        gas.params.world_quality.z = 1.0; // Non-PG modern map quality now activates range_woods!

        let mut app = App::new();
        app.insert_resource(scene)
            .insert_resource(gas)
            .init_resource::<world_bindings::Batch>()
            .init_resource::<streaming::Streaming>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<grass::FoliageMaterial>>()
            .init_resource::<Assets<ShaderBuffer>>()
            .init_resource::<Assets<Image>>()
            .add_systems(Update, publish);

        (app, roots)
    }

    #[test]
    fn paused_zoom_replaces_mesh_pairs_with_cards_and_restores_them_without_a_mask_change() {
        let (mut app, roots) = paused_forest(true);
        let window = TerrainWindow { origin: [0, 900, 0], dims: [1280, 192, 1280] };
        let batch = |generation| world_bindings::Batch::canopy_fixture(window, generation);
        let revision = app.world().resource::<GasInput>().prop_revision;
        let mut check = |suspended, generation, detailed| {
            app.world_mut().resource_mut::<streaming::Streaming>().props_suspended = suspended;
            app.insert_resource(batch(generation));
            app.update();
            let world = app.world_mut();
            assert_eq!(world.resource::<GasInput>().prop_revision, revision);
            assert_eq!(world.resource::<Scene>().sim.tick, 0);
            let mut query = world.query::<(&Mesh3d, Has<world_bindings::Plant>)>();
            let meshes = world.resource::<Assets<Mesh>>();
            let mut parts = 0;
            let mut cards = 0;
            for (handle, plant) in query.iter(world) {
                if plant {
                    parts += 1;
                } else if let Some(mesh) = meshes.get(&handle.0) {
                    cards += mesh.indices().unwrap().len();
                }
            }
            assert_eq!(parts, if detailed { 2 * roots.len() } else { 0 });
            assert_eq!(cards, if detailed { 0 } else { 30 * roots.len() });
        };
        check(false, Some(3), true);
        check(true, Some(3), false);
        check(true, None, false);
        check(false, None, false);
        check(false, Some(2), false);
        check(false, Some(3), true);
        check(false, None, false);
        check(false, Some(3), true);
    }

    #[test]
    fn canopy_zoom_keeps_each_elevated_tree_on_exactly_one_representation() {
        let (mut app, roots) = paused_forest(true);
        let window = TerrainWindow { origin: [0, 900, 0], dims: [1280, 192, 1280] };
        app.insert_resource(world_bindings::Batch::canopy_fixture(window, Some(3)));
        for step in [0, 8, 16, 24, 32, 24, 16, 8, 0] {
            app.world_mut().resource_mut::<streaming::Streaming>().canopy_steps = step;
            app.update();
            let world = app.world_mut();
            let mut q = world.query::<(&Mesh3d, Has<world_bindings::Plant>)>();
            let meshes = world.resource::<Assets<Mesh>>();
            let mut parts = 0;
            let mut indices = 0;
            for (mesh, plant) in q.iter(world) {
                if plant { parts += 1; }
                else { indices += meshes.get(&mesh.0).unwrap().indices().unwrap().len(); }
            }
            let cards = roots.iter()
                .filter(|&&[x, _, z]| use_silhouette([x/28, z/28], step)).count();
            assert_eq!(indices, 30 * cards);
            assert_eq!(parts, 2 * (roots.len() - cards));
        }
    }

    fn check_paused_felling(scattered: bool) {
        let (mut app, roots) = paused_forest(scattered);
        let total_indices = |app: &mut App| -> usize {
            let world = app.world_mut();
            let mut q = world.query::<(&Mesh3d, Has<bevy::light::NotShadowCaster>)>();
            let handles: Vec<_> = q
                .iter(world)
                .map(|(m, not_shadow)| {
                    // Trap 2 (#113): range_woods MUST keep CSM shadow casting!
                    assert!(
                        !not_shadow,
                        "range_woods canopy tiles must NOT carry NotShadowCaster"
                    );
                    m.0.clone()
                })
                .collect();
            let meshes = world.resource::<Assets<Mesh>>();
            handles
                .iter()
                .filter_map(|h| meshes.get(h))
                .filter_map(|m| m.indices())
                .map(|i| i.len())
                .sum()
        };

        app.update();
        let before = total_indices(&mut app);
        assert_eq!(before, roots.len() * 30);

        // Fell one tree trunk while paused (`sim.tick == 0`, `sim.removed == 0`).
        let [rx, ry, rz] = roots[0];
        {
            let mut scene = app.world_mut().resource_mut::<Scene>();
            scene
                .sim
                .world
                .queue_edit(voxel::Edit::dig(rx as u32, ry as u32, rz as u32));
            let st = scene.sim.world.flush();
            assert_eq!(st.applied, 1);
            assert_eq!(scene.sim.tick, 0);
        }
        app.update();
        let after = total_indices(&mut app);
        assert_eq!(
            after,
            (roots.len() - 1) * 30,
            "paused trunk edit must immediately remove felled canopy silhouette"
        );
    }

    #[test]
    fn woods_supports_forest_regions_none_and_non_pg_four_block_planted_trees() {
        // 1. `forest_regions: None` (`km`, `caldera`, stock range) uses `!seed.is_multiple_of(5)`.
        let mut none_layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        none_layout.procedural_relief = false;
        none_layout.course = None;
        none_layout.gun_point = true;
        none_layout.forest_regions = None;
        none_layout.blocks.clear();
        none_layout.units.clear();
        none_layout.clear_min = [64, 64];
        none_layout.clear_max = [256, 256];
        none_layout.gun = [128, none_layout.ground_level, 128];
        none_layout.target = [192, none_layout.ground_level, 128];
        let sim_none = BlastRange::with_layout(config(false, false), none_layout).unwrap();
        let mut woods_none = Woods::default();
        woods_none.seed(&sim_none, &mut CanopyGrid::default());
        let none_count: usize = woods_none.tiles.values().map(|t| t.trees.len()).sum();
        assert!(
            none_count > 10,
            "forest_regions=None must seed procedural trees, got {none_count}"
        );

        // 2. Non-PG 4-block hand-planted trees (`kamenets-km`) are detected & standing,
        //    while non-tree `mat=5` wooden roofs/buildings (`alpine-pass`, `kamenets-km`) are rejected!
        let pg = RangeLayout::from_ron(include_str!(
            "../../../../../data/range-proving-ground-v2.ron"
        ))
        .unwrap();
        assert_eq!(planted_tree_indices(&pg).len(), 64);

        let kamenets =
            RangeLayout::from_ron(include_str!("../../../../../data/range-kamenets-km.ron"))
                .unwrap();
        assert_eq!(
            planted_tree_indices(&kamenets).len(),
            12,
            "kamenets-km must detect all 12 4-block trees and reject all 58 timber building blocks"
        );

        let alpine =
            RangeLayout::from_ron(include_str!("../../../../../data/range-alpine-pass.ron"))
                .unwrap();
        assert_eq!(
            planted_tree_indices(&alpine).len(),
            0,
            "alpine-pass timber roofs (42 mat=5 blocks) must never match 4-block trees"
        );

        // Verify a Kamenets-style overlapping-crown 4-block tree is standing & masked in CanopyGrid.
        let mut planted_layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        planted_layout.procedural_relief = false;
        planted_layout.course = None;
        planted_layout.gun_point = true;
        planted_layout.forest_regions = Some(Vec::new());
        planted_layout.blocks.clear();
        planted_layout.units.clear();
        let gl = planted_layout.ground_level;
        planted_layout.gun = [128, gl, 128];
        planted_layout.target = [192, gl, 128];
        // 4-block tree matching Kamenets geometry (crown starts 2 voxels above base)
        planted_layout.blocks.extend([
            modding::range::RangeBlock {
                min: [200, gl, 200],
                max: [210, gl + 16, 210],
                material: 5,
            },
            modding::range::RangeBlock {
                min: [170, gl + 2, 170],
                max: [240, gl + 8, 240],
                material: 4,
            },
            modding::range::RangeBlock {
                min: [180, gl + 8, 180],
                max: [230, gl + 14, 230],
                material: 4,
            },
            modding::range::RangeBlock {
                min: [190, gl + 14, 190],
                max: [220, gl + 20, 220],
                material: 4,
            },
            // Wooden house (wide mat=5 block) that must NOT be treated as a tree.
            modding::range::RangeBlock {
                min: [300, gl, 300],
                max: [380, gl + 30, 380],
                material: 5,
            },
        ]);
        let sim_planted = BlastRange::with_layout(config(false, false), planted_layout).unwrap();
        let mut woods_p = Woods::default();
        let mut grid_p = CanopyGrid::default();
        woods_p.seed(&sim_planted, &mut grid_p);
        let p_trees: Vec<_> = woods_p
            .tiles
            .values()
            .flat_map(|t| t.trees.iter())
            .collect();
        assert_eq!(p_trees.len(), 1, "expected exactly 1 standing 4-block planted tree");
        assert_eq!(p_trees[0].root, [205, gl, 205]);
    }

    #[test]
    fn woods_seed_matches_sim_core_exclusions_before_painting_canopy_grid() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../data/range-cover.ron")).unwrap();
        layout.size = [1024, 192, 1024];
        layout.ground_level = 48;
        layout.procedural_relief = false;
        layout.course = None;
        layout.gun_point = true;
        layout.forest_regions = None;
        layout.blocks.clear();
        layout.units.clear();
        layout.clear_min = [64, 64];
        layout.clear_max = [160, 160];
        layout.gun = [100, 48, 100];
        layout.target = [140, 48, 100];
        // Add a road, a canyon, and a canyon ramp across the procedural forest.
        layout.roads = vec![modding::range::RangeRoad {
            width: 24,
            points: vec![[500, 100], [500, 900]],
        }];
        layout.canyons = vec![modding::range::RangeCanyon {
            depth: 32,
            terrace: 16,
            seed: 1,
            points: vec![[700, 200, 40], [700, 800, 40]],
        }];
        layout.canyon_ramps = vec![modding::range::RangeCanyonRamp {
            points: vec![[700, 480, 30, 16], [860, 480, 30, 48]],
        }];

        let exclusions = TreeExclusions::new(&layout);
        let sim = BlastRange::with_layout(config(false, false), layout.clone()).unwrap();
        let mut woods = Woods::default();
        let mut painted_cells: std::collections::BTreeSet<[i32; 2]> = Default::default();
        woods.seed_with_paint(&sim, |lo, _hi, mat, covered| {
            if covered && matches!(mat, 4 | 5) {
                painted_cells.insert([lo[0] / 28, lo[1] / 28]);
            }
        });

        // Verify EVERY excluded procedural lattice cell (road margin 10, canyon floor,
        // canyon ramp, clear box, unit-tree box, firing-lane box) is NOT painted in CanopyGrid
        // and has no standing trunk in `sim.world`!
        let mut checked_excluded = 0usize;
        let mut checked_included = 0usize;
        for cz in 0..layout.size[2].div_ceil(28) {
            for cx in 0..layout.size[0].div_ceil(28) {
                let seed = cx.wrapping_mul(73_856_093) ^ cz.wrapping_mul(19_349_663);
                if seed.is_multiple_of(5) {
                    continue;
                }
                let x = cx * 28 + 8 + seed % 11;
                let z = cz * 28 + 8 + (seed >> 7) % 11;
                if x >= layout.size[0] || z >= layout.size[2] {
                    continue;
                }
                let cell = [cx as i32, cz as i32];
                if exclusions.excluded(&layout, x, z) {
                    checked_excluded += 1;
                    assert!(
                        !painted_cells.contains(&cell),
                        "excluded cell ({cx},{cz}) at ({x},{z}) must not be painted in CanopyGrid"
                    );
                    if let Some(y) = sim.world.soil_height(x, z) {
                        assert_ne!(
                            sim_core::blast::material(&sim.world, [x as i32, y as i32, z as i32]),
                            5,
                            "excluded cell ({cx},{cz}) at ({x},{z}) should not have a sim-core trunk"
                        );
                    }
                } else {
                    checked_included += 1;
                    assert!(
                        painted_cells.contains(&cell),
                        "admitted cell ({cx},{cz}) at ({x},{z}) must be painted in CanopyGrid"
                    );
                }
            }
        }
        assert!(checked_excluded > 40, "expected >= 40 excluded cells, got {checked_excluded}");
        assert!(checked_included > 100, "expected >= 100 admitted cells, got {checked_included}");
        // Verify Tree::silhouette emits matching per-vertex `uvs_b` heights.
        let mut geo = grass::TileGeometry::default();
        Tree::silhouette(&mut geo, [600, 48, 600], 19, 1 << 18, CrownSite::Stock);
        assert_eq!(geo.uvs_b.len(), geo.positions.len());
        assert!(geo.uvs_b.iter().any(|uv| uv[0] == 0.0));
        assert!(geo.uvs_b.iter().any(|uv| uv[0] > 14.0 && uv[0] < 24.0));
    }
}

#[cfg(test)]
#[path = "range_woods_survey.rs"]
mod survey;
