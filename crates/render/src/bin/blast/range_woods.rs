//! Forest canopy for the mid-ground, the horizon and vertically clipped hills.
//! Every tree has a physical root. Interactive world-kit trees replace these
//! grouped silhouettes while their cells are owned by the active window.
use super::*;
use render::{gas::canopy::CanopyGrid, world_props::instances::pine_variation};
use std::collections::{BTreeMap, HashSet};

const TILE: i32 = 448;
const PINES: &[u8] = include_bytes!("../../../../../data/asset-studio/world/range-pines.rgba");

// The root on a photographed or generated silhouette is rarely centred.
// Measure it once in the last narrow strip of each actual atlas tile.
// Rotating three cards around the tile centre instead produces split trunks.
fn root_pivots() -> &'static [Vec2; 8] {
    static ROOTS: std::sync::OnceLock<[Vec2; 8]> = std::sync::OnceLock::new();
    ROOTS.get_or_init(|| {
        std::array::from_fn(|tile| {
            let alpha = |x: usize, y: usize| {
                let at = (tile / 4 * 512 + y) * 1024 + tile % 4 * 256 + x;
                PINES[at * 4 + 3] > 106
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
    seed: u32,
    visible: bool,
    elevated: Option<[Entity; 2]>,
    planted_width: Option<f32>,
}

impl Tree {
    fn standing(&self, sim: &BlastRange) -> bool {
        let [x, y, z] = self.root;
        let mat = |h| sim_core::blast::material(&sim.world, [x, y + h, z]);
        let stem = if self.key[0] < 0 {
            self.height * 4 / 10
        } else {
            self.height - 4
        };
        mat(stem - 1) == 5 && (0..stem - 1).all(|offset| mat(offset) == 5)
    }

    fn emit(&self, geo: &mut grass::TileGeometry) {
        Self::silhouette(geo,self.root,self.height,self.seed,None)
    }

    fn silhouette(geo:&mut grass::TileGeometry, [x,y,z]:[i32;3], height:i32, seed:u32,
        outside:Option<(&render::ground_survey::GroundSurvey,f32)>) {
        let var = pine_variation(x, z);
        let px = x as f32 + 0.5 + var.jitter_xz.x;
        let pz = z as f32 + 0.5 + var.jitter_xz.y;
        let (floor, spread, tint) = match outside {
            Some((surface, wet)) => {
                let Some((h, _)) = surface.exterior_surface(px,pz) else {return;};
                let tint = Vec3::new(0.87,0.83,0.58).lerp(Vec3::new(0.54,0.73,0.65),wet);
                (h,1.08+0.29*wet,tint)
            },
            None => (y as f32,1.,Vec3::new(0.68,0.79,0.69)),
        };
        let base = Vec3::new(px,floor + var.base_sink - 0.65,pz);
        let width = (height as f32 * 0.61).min(28.) * var.width_scale * spread;
        let height = (height as f32 * var.height_scale + 0.65).min(70.);
        let rot = var.rest_rotation();
        let tile = (seed >> 18) & 7;
        let pivot = root_pivots()[tile as usize];
        let tone = 0.66 + (seed & 255) as f32 * (0.50 / 255.);
        let tone = tint * tone;
        let n = 3;
        for i in 0..n {
            let angle = (i as f32) * std::f32::consts::PI / (n as f32);
            let dir = Vec3::new(angle.sin(), 0., angle.cos());
            let j = geo.positions.len() as u32;
            let mut add = |u: f32, v: f32| {
                let t = 1. - v;
                let side = dir * (u - pivot.x);
                let local = (side * width * (1.1 - 0.20 * t)) + Vec3::Y * height * t;
                // The three intersecting sheets represent one crown. Keep
                // the backlit edge out of the near-horizontal GGX lobe.
                let normal = Vec3::Y * (0.84 + t * 0.64) + side * 0.82;
                geo.positions.push((base + rot * local).to_array());
                geo.normals.push((rot * normal.normalize()).to_array());
                geo.colors
                    .push((tone * (0.62 + 0.57 * t)).extend(1.).to_array());
                geo.uvs.push([
                    ((tile % 4) as f32 + 0.008 + u * 0.984) * 0.25,
                    ((tile / 4) as f32 + 0.004 + v * (pivot.y - 0.004)) * 0.5,
                ]);
            };
            add(0., 1.);
            add(1., 1.);
            add(1., 0.);
            add(0., 0.);
            geo.indices.extend([j, j + 1, j + 2, j, j + 2, j + 3]);
        }
    }
}

#[derive(Default)]
struct Tile {
    trees: Vec<Tree>,
    entity: Option<Entity>,
}

#[derive(Default)]
pub(super) struct Woods {
    fringe: range_fringes::Patches,
    generation: Option<u64>,
    canopy: Option<Handle<StandardMaterial>>,
    tiles: BTreeMap<[i32; 2], Tile>,
    revision: u64,
    tick: u32,
    removed: usize,
}

fn tile(x: i32, z: i32) -> [i32; 2] {
    [x / TILE, z / TILE]
}

impl Woods {
    fn seed(&mut self, sim: &BlastRange, grid: &mut CanopyGrid) {
        let Some(map) = sim.layout.as_ref() else {
            return;
        };
        let Some(regions) = map.forest_regions.as_ref() else {
            return;
        };
        *grid = CanopyGrid::new(map.size);
        let mut plant = |t: Tree| {
            let [x, _, z] = t.root;
            if t.standing(sim) {
                self.tiles.entry(tile(x, z)).or_default().trees.push(t);
            }
        };
        // Same immutable 2.8 m lattice as the terrain generator. A material
        // probe also rejects clearings, cut roads and trees lost in saves.
        for cz in 0..map.size[2].div_ceil(28) {
            for cx in 0..map.size[0].div_ceil(28) {
                let seed = cx.wrapping_mul(73_856_093) ^ cz.wrapping_mul(19_349_663);
                let x = cx * 28 + 8 + seed % 11;
                let z = cz * 28 + 8 + (seed >> 7) % 11;
                let Some(height) =
                    modding::range::RangeForest::height_at(regions, x as i32, z as i32, seed)
                else {
                    continue;
                };
                let Some(y) = sim.world.soil_height(x, z) else {
                    continue;
                };
                let (a, b) = (cx as i32 * 28, cz as i32 * 28);
                // The generator confines both crown and trunk to their
                // lattice cell. Retain ownership across felling and reload.
                for material in [4, 5] {
                    grid.paint([a, b], [a + 28, b + 28], material, true);
                }
                plant(Tree {
                    key: [cx as i32, cz as i32],
                    root: [x as i32, y as i32, z as i32],
                    height: height as i32,
                    seed,
                    visible: false,
                    elevated: None,
                    planted_width: None,
                });
            }
        }
        // Hand-planted trees have four owned blocks rather than a lattice cell.
        let kinds = world_bindings::proving_ground_kit(map)
            .map(|kit| kit.kinds.as_slice())
            .unwrap_or_default();
        let mut planted = vec![false; map.blocks.len()];
        for (i, (b, names)) in map.blocks.windows(4).zip(kinds.windows(4)).enumerate() {
            if names.iter().any(|k| k != "pine")
                || b[0].material != 5
                || b[1..].iter().any(|p| p.material != 4)
            {
                continue;
            }
            planted[i..i + 4].fill(true);
            let x = (b[0].min[0] + b[0].max[0]) / 2;
            let z = (b[0].min[2] + b[0].max[2]) / 2;
            let y = b[0].min[1];
            plant(Tree {
                key: [-x, -z],
                root: [x, y, z],
                height: b[3].max[1] - y,
                seed: (i as u32).wrapping_mul(73_856_093),
                visible: false,
                elevated: None,
                planted_width: Some((b[1].max[0] - b[1].min[0]) as f32),
            });
        }
        // Physical material 4 is also glazing, and timber buildings use 5.
        // Authored non-tree blocks take priority over the procedural forest.
        for own in [true, false] {
            for (b, &tree) in map.blocks.iter().zip(&planted) {
                if tree == own {
                    grid.paint([b.min[0], b.min[2]], [b.max[0], b.max[2]], b.material, own);
                }
            }
        }
    }
}

pub(super) fn publish(
    mut commands: Commands,
    scene: Res<Scene>,
    mut gas: ResMut<GasInput>,
    batch: Res<world_bindings::Batch>,
    streaming: Res<streaming::Streaming>,
    camera: Query<&Projection, With<GasCamera>>,
    mut woods: Local<Woods>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let woods = &mut *woods;
    let active = gas.params.world_quality.z > 1.5;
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
        woods.generation = generation;
        let mut grid = CanopyGrid::default();
        if active {
            woods.seed(&scene.sim, &mut grid);
        }
        gas.canopy = grid;
    }
    if !active {
        woods.fringe.clear(&mut commands);
        return;
    }
    let canopy = woods.canopy.get_or_insert_with(|| {
        let tex = images.add(render::tex::tile_image(
            render::look::Tile {
                size: 1024,
                mips: 11,
                rgba: PINES.to_vec(),
            },
            true,
        ));
        materials.add(StandardMaterial {
            base_color_texture: Some(tex),
            reflectance: 0.08,
            perceptual_roughness: 1.0,
            alpha_mode: AlphaMode::Mask(0.42),
            cull_mode: None,
            ..default()
        })
    });
    woods.fringe.sync(range_fringes::Layer::Trees,&gas,&camera,&mut commands,&mut meshes,canopy,
        |geo,site|Tree::silhouette(geo,site.base,site.size.round() as i32,site.seed,
            gas.ground_survey.as_deref().map(|s|(s,site.moisture))));
    let damaged = scene.sim.removed != woods.removed;
    let cut = streaming.rebase_lod(gas.window);
    let changed = reset || cut || woods.revision != gas.prop_revision;
    if !changed && !damaged && woods.tick == scene.sim.tick {
        return;
    }
    let missed = scene.sim.tick > woods.tick.saturating_add(1);
    woods.tick = scene.sim.tick;
    woods.removed = scene.sim.removed;
    woods.revision = gas.prop_revision;
    let edits = scene.sim.world.edits();
    if !changed && !damaged && edits.is_empty() {
        return;
    }
    let dirty: HashSet<_> = edits
        .iter()
        .map(|pos| tile(pos.x as i32, pos.z as i32))
        .collect();
    let near: HashSet<_> = batch.tree_cells().collect();
    let mut budget = batch.elevated_budget();
    if !changed {
        let reserved = woods
            .tiles
            .iter()
            .filter(|(coord, _)| {
                !dirty.contains(*coord) && !(damaged && (missed || dirty.is_empty()))
            })
            .flat_map(|(_, tile)| &tile.trees)
            .filter(|tree| tree.elevated.is_some())
            .count();
        budget = budget.saturating_sub(reserved);
    }
    for (&coord, t) in &mut woods.tiles {
        let check = dirty.contains(&coord) || (damaged && (missed || dirty.is_empty()));
        if !changed && !check {
            continue;
        }
        let mut rebuild = false;
        for tree in &mut t.trees {
            let visible = !near.contains(&tree.key)
                && ((!check && tree.visible) || tree.standing(&scene.sim));
            let was_card = tree.visible && tree.elevated.is_none();
            let [x, _, z] = tree.root;
            let detailed =
                visible && budget > 0 && batch.elevated_tree(x, z, !cut && tree.elevated.is_some());
            budget -= usize::from(detailed);
            if detailed && tree.elevated.is_none() {
                tree.elevated = Some(batch.spawn_elevated_tree(
                    &mut commands,
                    tree.root,
                    tree.height,
                    tree.planted_width,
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
        if !rebuild {
            continue;
        }
        let mut geo = grass::TileGeometry::default();
        for tree in t.trees.iter().filter(|t| t.visible && t.elevated.is_none()) {
            tree.emit(&mut geo);
        }
        if let Some(old) = t.entity.take() {
            commands.entity(old).despawn();
        }
        if !geo.indices.is_empty() {
            t.entity = Some(
                commands
                    .spawn((
                        Mesh3d(meshes.add(geo.into_mesh())),
                        MeshMaterial3d(canopy.clone()),
                        Transform::IDENTITY,
                    ))
                    .id(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canopy_atlas_and_mesh_agree() {
        assert_eq!(PINES.len(), 5_592_404);
        let mut batch = grass::TileGeometry::default();
        for i in 0..8 {
            let tree = Tree {
                key: [21, 5],
                root: [600, 272, 151],
                height: 34,
                seed: i << 18,
                visible: true,
                elevated: None,
                planted_width: None,
            };
            let offset = batch.positions.len();
            tree.emit(&mut batch);
            let pivot = root_pivots()[i as usize];
            assert!((0.37..0.61).contains(&pivot.x) && (0.90..1.0).contains(&pivot.y));
            let base = |j| {
                Vec3::from_array(batch.positions[offset + j])
                    .lerp(Vec3::from_array(batch.positions[offset + j + 1]), pivot.x)
            };
            assert!(base(0).distance(base(4)) < 0.001 && base(0).distance(base(8)) < 0.001);
        }
        assert_eq!(batch.triangle_count(), 48);
        assert!(batch.uvs.iter().flatten().all(|v| *v > 0. && *v < 1.));
        assert!(batch
            .normals
            .iter()
            .all(|&n| (Vec3::from_array(n).length_squared() - 1.).abs() < 1e-5));
    }
}

#[cfg(test)]
#[path = "range_woods_survey.rs"]
mod survey;
