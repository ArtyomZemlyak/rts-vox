//! Small, supported stones grouped spatially by 12.8 m of terrain for O(1)
//! crater-dig pruning while sharing one canonical indexed `"talus"` prototype
//! `Mesh` across all Bevy 0.19 hardware-instanced gravel chips.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

pub(super) type Key = [i32; 2];
const PITCH: i32 = 128;
// Sampled on Proving Ground 01751f2230b0d4ac. The full-world anchor
// test checks the same count used by the fast GPU budget test.
#[cfg(test)]
pub(super) const PROVING_GROUND_GRAVEL_STONES: usize = 11_223;
/// Maximum horizontal reach (`±0.31 * 11.99 < 4` voxels) of a gravel slab across a tile edge.
const BORDER_OVERHANG: i32 = 4;
/// Outer footprint sample points matching `seat_boulder` (`range_landscape.rs:215-218`).
const FOOTPRINT_CORNERS: [(f32, f32); 4] = [(-0.30, 0.0), (0.30, 0.0), (0.0, -0.31), (0.0, 0.31)];

#[inline]
pub(super) fn tile(x: i32, z: i32) -> Key {
    [x.div_euclid(PITCH), z.div_euclid(PITCH)]
}

/// Insert `tile(x, z)` and any adjacent tile(s) within `±4` voxels of a `128`-voxel
/// tile boundary so craters in a neighboring tile re-evaluate border-straddling slabs.
#[inline]
pub(super) fn mark_dirty_tiles(dirty: &mut BTreeSet<Key>, x: i32, z: i32) {
    let tx0 = (x - BORDER_OVERHANG).div_euclid(PITCH);
    let tx1 = (x + BORDER_OVERHANG).div_euclid(PITCH);
    let tz0 = (z - BORDER_OVERHANG).div_euclid(PITCH);
    let tz1 = (z + BORDER_OVERHANG).div_euclid(PITCH);
    for tx in tx0..=tx1 {
        for tz in tz0..=tz1 {
            dirty.insert([tx, tz]);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DirtyScope {
    None,
    Tiles(BTreeSet<Key>),
    All,
}

/// Compute the minimal set of `128×128` tiles requiring support checks:
/// - Skips pruning completely (`DirtyScope::None`) when `!missed && edits.is_empty() && terrain_dirty.is_empty()`.
/// - Narrows `dirty` from `edits` (with `±4` border overhang) when `1..=2048` edits exist.
/// - When `!missed && edits.is_empty()`, narrows `dirty` from `gas.terrain_dirty` word spans
///   (mirroring `range_woods` / `range_scrub`) instead of scanning all map tiles on unit-armor hits.
pub(super) fn dirty_scope(
    edits: &[voxel::Edit],
    missed: bool,
    terrain_dirty: &[Range<usize>],
    window: TerrainWindow,
) -> DirtyScope {
    if !missed && edits.is_empty() && terrain_dirty.is_empty() {
        return DirtyScope::None;
    }
    if missed || edits.len() > 2048 {
        return DirtyScope::All;
    }
    let mut dirty = BTreeSet::new();
    if !edits.is_empty() {
        for e in edits {
            mark_dirty_tiles(&mut dirty, e.x as i32, e.z as i32);
        }
        return DirtyScope::Tiles(dirty);
    }
    let dirty_words: usize = terrain_dirty.iter().map(Range::len).sum();
    if dirty_words == 0 {
        return DirtyScope::None;
    }
    if window.dims.contains(&0) || dirty_words > 8192 {
        return DirtyScope::All;
    }
    for span in terrain_dirty {
        for word_idx in span.clone() {
            let p0 = window.position(word_idx * 8);
            let p1 = window.position(word_idx * 8 + 7);
            mark_dirty_tiles(&mut dirty, p0[0], p0[2]);
            mark_dirty_tiles(&mut dirty, p1[0], p1[2]);
        }
    }
    DirtyScope::Tiles(dirty)
}

#[derive(Clone, Copy)]
struct GravelStone {
    anchor: [i32; 3],
    corners: [Option<[i32; 3]>; 4],
    pose: Transform,
    tone: usize,
    entity: Option<Entity>,
}

fn slab_corners(
    rock: &Placement,
    mut corner_y: impl FnMut(i32, i32) -> Option<i32>,
) -> [Option<[i32; 3]>; 4] {
    if rock.pose.scale.x < 4.0
        || (rock.pose.translation.x - rock.anchor[0] as f32).abs() > 4.0
        || (rock.pose.translation.z - rock.anchor[2] as f32).abs() > 4.0
    {
        return [None; 4];
    }
    FOOTPRINT_CORNERS.map(|(u, v)| {
        let base = rock.pose.transform_point(Vec3::new(u, -0.13, v));
        let (cx, cz) = (base.x.floor() as i32, base.z.floor() as i32);
        let cy = corner_y(cx, cz)?;
        let pt = [cx, cy, cz];
        (pt != rock.anchor).then_some(pt)
    })
}

#[derive(Default)]
struct Tile {
    anchors: Vec<GravelStone>,
}

impl Tile {
    fn prune_with(
        &mut self,
        alive: &impl Fn([i32; 3]) -> bool,
        on_remove: &mut impl FnMut(Entity),
    ) -> bool {
        let n = self.anchors.len();
        self.anchors.retain(|stone| {
            let ok = alive(stone.anchor)
                && stone
                    .corners
                    .iter()
                    .flatten()
                    .all(|&corner| alive(corner));
            if !ok {
                if let Some(id) = stone.entity {
                    on_remove(id);
                }
            }
            ok
        });
        self.anchors.len() < n
    }

    #[cfg(test)]
    fn prune(&mut self, alive: &impl Fn([i32; 3]) -> bool) -> bool {
        self.prune_with(alive, &mut |_| {})
    }

    fn spawn_all(
        &mut self,
        palette: &talus::Palette,
        visibility: Visibility,
        commands: &mut Commands,
    ) {
        let proto = palette.chip_prototype();
        for stone in &mut self.anchors {
            if let Some(id) = stone.entity.take() {
                commands.entity(id).despawn();
            }
            stone.entity = Some(instancing::spawn_stone_instance(
                commands,
                proto,
                palette.material(stone.tone),
                stone.pose,
                visibility,
                false,
                instancing::GravelInstance,
            ));
        }
    }
}

#[derive(Default)]
pub(super) struct Gravel {
    tiles: BTreeMap<Key, Tile>,
}

impl Gravel {
    fn insert_stone(&mut self, rock: Placement, corners: [Option<[i32; 3]>; 4]) {
        let [x, _, z] = rock.anchor;
        self.tiles
            .entry(tile(x, z))
            .or_default()
            .anchors
            .push(GravelStone {
                anchor: rock.anchor,
                corners,
                pose: rock.pose,
                tone: rock.tone,
                entity: None,
            });
    }

    /// Record a small stone (`kind >= 2 && scale.x < 12.0`) against live `BlastRange`
    /// terrain, capturing its 4 outer footprint corner supports when `scale.x >= 4.0`.
    pub(super) fn take_on(&mut self, sim: &BlastRange, rock: Placement) -> bool {
        if rock.kind < 2 || rock.pose.scale.x >= 12. {
            return false;
        }
        let corners = slab_corners(&rock, |cx, cz| {
            let cy = ground(sim, cx, cz);
            natural(sim, [cx, cy, cz]).then_some(cy)
        });
        self.insert_stone(rock, corners);
        true
    }

    #[cfg(test)]
    pub(super) fn take(&mut self, rock: Placement) -> bool {
        if rock.kind < 2 || rock.pose.scale.x >= 12. {
            return false;
        }
        let corners = slab_corners(&rock, |_, _| Some(rock.anchor[1]));
        self.insert_stone(rock, corners);
        true
    }

    pub(super) fn clear(&mut self, commands: &mut Commands) {
        for t in self.tiles.values() {
            for stone in &t.anchors {
                if let Some(id) = stone.entity {
                    commands.entity(id).despawn();
                }
            }
        }
        self.tiles.clear();
    }

    pub(super) fn set_visibility(&self, visibility: Visibility, commands: &mut Commands) {
        for t in self.tiles.values() {
            for stone in &t.anchors {
                if let Some(id) = stone.entity {
                    commands.entity(id).insert(visibility);
                }
            }
        }
    }

    pub(super) fn spawn_all(
        &mut self,
        palette: &talus::Palette,
        visibility: Visibility,
        commands: &mut Commands,
    ) {
        for t in self.tiles.values_mut() {
            t.spawn_all(palette, visibility, commands);
        }
    }

    fn prune_with_scope(
        &mut self,
        sim: &BlastRange,
        scope: &DirtyScope,
        mut on_remove: impl FnMut(Entity),
    ) -> Vec<Key> {
        let mut updates = Vec::new();
        match scope {
            DirtyScope::None => {}
            DirtyScope::All => {
                for (&key, patch) in &mut self.tiles {
                    if patch.prune_with(&|p| natural(sim, p), &mut on_remove) {
                        updates.push(key);
                    }
                }
            }
            DirtyScope::Tiles(dirty) => {
                for key in dirty {
                    if let Some(patch) = self.tiles.get_mut(key) {
                        if patch.prune_with(&|p| natural(sim, p), &mut on_remove) {
                            updates.push(*key);
                        }
                    }
                }
            }
        }
        updates
    }

    pub(super) fn prune_scope(
        &mut self,
        sim: &BlastRange,
        scope: &DirtyScope,
        commands: &mut Commands,
    ) {
        for key in self.prune_with_scope(sim, scope, |id| commands.entity(id).despawn()) {
            if self.tiles.get(&key).is_some_and(|t| t.anchors.is_empty()) {
                self.tiles.remove(&key);
            }
        }
    }

    #[cfg(test)]
    fn changed(&mut self, sim: &BlastRange, missed: bool) -> Vec<Key> {
        let scope = dirty_scope(sim.world.edits(), missed, &[], TerrainWindow::default());
        self.prune_with_scope(sim, &scope, |_| {})
    }

    #[cfg(test)]
    pub(super) fn publish(
        &mut self,
        palette: &talus::Palette,
        sim: &BlastRange,
        reset: bool,
        missed: bool,
        commands: &mut Commands,
    ) {
        if reset {
            self.spawn_all(palette, Visibility::Inherited, commands);
        } else {
            let scope = dirty_scope(sim.world.edits(), missed, &[], TerrainWindow::default());
            self.prune_scope(sim, &scope, commands);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn piece(x: i32, size: f32, kind: usize) -> Placement {
        Placement {
            anchor: [x, 22, 305],
            pose: Transform::from_scale(Vec3::splat(size)),
            tone: 1,
            kind,
        }
    }

    #[test]
    fn one_missing_support_preserves_neighbours_and_excludes_large_or_open_scans() {
        let mut field = Gravel::default();
        for x in 126..130 {
            assert!(field.take(piece(x, 8., 2)));
        }
        assert!(!field.take(piece(128, 12., 3)));
        assert!(!field.take(piece(128, 6., 1)));
        assert_eq!(field.tiles.len(), 2);
        for (&key, t) in field.tiles.iter_mut() {
            assert_eq!(t.prune(&|p| p[0] != 127), key == tile(127, 305));
            assert!(!t.prune(&|p| p[0] != 127));
        }
        assert_eq!(field.tiles[&tile(127, 305)].anchors.len(), 1);
        assert_eq!(field.tiles[&tile(128, 305)].anchors.len(), 2);
    }

    #[test]
    fn crater_dig_despawns_only_dug_stone_without_rebuilding_surviving_neighbours() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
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
        let y = layout.ground_level;
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>();
        let lib = {
            let world = app.world_mut();
            world.resource_scope(|world, mut meshes: Mut<Assets<Mesh>>| {
                world.resource_scope(|world, mut materials: Mut<Assets<StandardMaterial>>| {
                    let mut images = world.resource_mut::<Assets<Image>>();
                    Library::load(&mut meshes, &mut materials, &mut images)
                })
            })
        };
        assert_eq!(app.world().resource::<Assets<Mesh>>().len(), 9);

        let mut field = Gravel::default();
        // Three stones inside tile `[0, 0]` (`x, z < 128`) and one in tile `[1, 0]` (`x >= 128`).
        for (i, x) in [40, 52, 64, 160].into_iter().enumerate() {
            assert!(field.take(Placement {
                anchor: [x, y, 48],
                pose: Transform {
                    translation: Vec3::new(x as f32 + 0.5, y as f32, 48.5),
                    rotation: Quat::from_rotation_y(i as f32 * 0.7),
                    scale: Vec3::new(6.0, 3.0, 4.5),
                },
                kind: 2 + (i & 1),
                tone: i % 6,
            }));
        }

        {
            let mut commands = app.world_mut().commands();
            field.publish(&lib.debris, &sim, true, false, &mut commands);
        }
        app.world_mut().flush();
        assert_eq!(app.world().resource::<Assets<Mesh>>().len(), 9);

        let id_40 = field.tiles[&tile(40, 48)].anchors[0].entity.unwrap();
        let id_52 = field.tiles[&tile(52, 48)].anchors[1].entity.unwrap();
        let id_64 = field.tiles[&tile(64, 48)].anchors[2].entity.unwrap();
        let id_160 = field.tiles[&tile(160, 48)].anchors[0].entity.unwrap();
        let proto_id = lib.debris.chip_prototype().handle.id();
        {
            let meshes = app.world().resource::<Assets<Mesh>>();
            let proto_mesh = meshes.get(&lib.debris.chip_prototype().handle).unwrap();
            assert_eq!(
                proto_mesh.final_aabb,
                Some(lib.debris.chip_prototype().aabb.into())
            );
        }
        for id in [id_40, id_52, id_64, id_160] {
            assert_eq!(app.world().get::<Mesh3d>(id).unwrap().0.id(), proto_id);
            assert!(
                app.world()
                    .get::<bevy::camera::visibility::NoAutoAabb>(id)
                    .is_some(),
                "gravel instance must carry NoAutoAabb"
            );
            assert!(
                app.world().get::<bevy::light::NotShadowCaster>(id).is_some(),
                "gravel pebble must carry NotShadowCaster"
            );
            assert!(
                app.world()
                    .get::<bevy::camera::visibility::NoCpuCulling>(id)
                    .is_some(),
                "gravel pebble must carry NoCpuCulling"
            );
        }

        // Dig under stone `(52, y, 48)` only: neighbours `40` and `64` in the SAME tile
        // must keep their exact `Entity` IDs (zero tile mesh rebuild / zero neighbour respawn).
        sim.world.queue_dig(52, (y - 1) as u32, 48);
        assert_eq!(sim.world.flush().applied, 1);
        {
            let mut commands = app.world_mut().commands();
            field.publish(&lib.debris, &sim, false, false, &mut commands);
        }
        app.world_mut().flush();

        assert!(app.world().get_entity(id_52).is_err(), "dug stone must despawn");
        assert!(app.world().get_entity(id_40).is_ok(), "neighbour 40 must survive untouched");
        assert!(app.world().get_entity(id_64).is_ok(), "neighbour 64 must survive untouched");
        assert!(app.world().get_entity(id_160).is_ok(), "other tile 160 must survive untouched");
        assert_eq!(field.tiles[&tile(40, 48)].anchors[0].entity, Some(id_40));
        assert_eq!(field.tiles[&tile(40, 48)].anchors[1].entity, Some(id_64));
        assert_eq!(app.world().resource::<Assets<Mesh>>().len(), 9);
    }

    #[test]
    fn border_straddling_slabs_prune_on_adjacent_tile_dig_or_put_and_dirty_scope_skips_armor_hits() {
        let mut layout =
            RangeLayout::from_ron(include_str!("../../../../../../data/range-cover.ron")).unwrap();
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
        let y = layout.ground_level;
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();

        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>();
        let lib = {
            let world = app.world_mut();
            world.resource_scope(|world, mut meshes: Mut<Assets<Mesh>>| {
                world.resource_scope(|world, mut materials: Mut<Assets<StandardMaterial>>| {
                    let mut images = world.resource_mut::<Assets<Image>>();
                    Library::load(&mut meshes, &mut materials, &mut images)
                })
            })
        };

        let mut field = Gravel::default();
        // 1.1 m slab (`scale.x = 11.0 >= 4.0`) anchored at `x = 128` in tile `[1, 0]`;
        // its `-X` footprint corner reaches `128.5 - 0.30 * 11.0 = 125.2 -> x = 125` in tile `[0, 0]`.
        assert!(field.take_on(
            &sim,
            Placement {
                anchor: [128, y, 64],
                pose: Transform {
                    translation: Vec3::new(128.5, y as f32, 64.5),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::new(11.0, 4.0, 8.0),
                },
                kind: 2,
                tone: 0,
            },
        ));
        // Second border-straddling slab at `z = 96` (tested for partial `Edit::put` burial).
        assert!(field.take_on(
            &sim,
            Placement {
                anchor: [128, y, 96],
                pose: Transform {
                    translation: Vec3::new(128.5, y as f32, 96.5),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::new(11.0, 4.0, 8.0),
                },
                kind: 3,
                tone: 1,
            },
        ));
        // Small pebble (`scale.x = 3.0 < 4.0`) at `x = 128, z = 48` (center anchor only).
        assert!(field.take_on(
            &sim,
            Placement {
                anchor: [128, y, 48],
                pose: Transform {
                    translation: Vec3::new(128.5, y as f32, 48.5),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::new(3.0, 1.5, 2.5),
                },
                kind: 2,
                tone: 2,
            },
        ));
        // Unrelated stone in tile `[2, 2]` (`x = 300, z = 300`).
        assert!(field.take_on(
            &sim,
            Placement {
                anchor: [300, y, 300],
                pose: Transform {
                    translation: Vec3::new(300.5, y as f32, 300.5),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::new(6.0, 3.0, 5.0),
                },
                kind: 2,
                tone: 3,
            },
        ));

        {
            let mut commands = app.world_mut().commands();
            field.spawn_all(&lib.debris, Visibility::Inherited, &mut commands);
        }
        app.world_mut().flush();

        let id_dig_slab = field.tiles[&tile(128, 64)].anchors[0].entity.unwrap();
        let id_put_slab = field.tiles[&tile(128, 96)].anchors[1].entity.unwrap();
        let id_small = field.tiles[&tile(128, 48)].anchors[2].entity.unwrap();
        let id_far = field.tiles[&tile(300, 300)].anchors[0].entity.unwrap();

        // P2-1: Empty `edits` + empty `terrain_dirty` + `!missed` skips pruning completely.
        assert_eq!(
            dirty_scope(&[], false, &[], TerrainWindow::default()),
            DirtyScope::None
        );

        // P2-2a: Crater dig in tile `[0, 0]` at `(125, y - 1, 64)` (`125 % 128 >= 124`, within 4 voxels
        // of tile edge) marks tile `[1, 0]` dirty and despawns the cantilevered slab at `x = 128`.
        sim.world.queue_dig(125, (y - 1) as u32, 64);
        assert_eq!(sim.world.flush().applied, 1);
        let scope = dirty_scope(sim.world.edits(), false, &[], TerrainWindow::default());
        assert_eq!(
            scope,
            DirtyScope::Tiles(BTreeSet::from([tile(0, 64), tile(128, 64)]))
        );
        {
            let mut commands = app.world_mut().commands();
            field.prune_scope(&sim, &scope, &mut commands);
        }
        app.world_mut().flush();
        assert!(
            app.world().get_entity(id_dig_slab).is_err(),
            "undercut border-straddling slab must despawn"
        );
        assert!(app.world().get_entity(id_put_slab).is_ok());
        assert!(app.world().get_entity(id_small).is_ok());
        assert!(app.world().get_entity(id_far).is_ok());

        // P2-2b + P2-1: Bury the overhanging `-X` corner `(125, y, 96)` in tile `[0, 0]` via `Edit::put`,
        // then clear `sim.world.edits()` and pass only the narrowed `gas.terrain_dirty` word span!
        sim.world.queue_edit(voxel::Edit::put(125, y as u32, 96, 7));
        assert_eq!(sim.world.flush().applied, 1);
        sim.world.flush();
        assert!(sim.world.edits().is_empty());

        let window = TerrainWindow {
            origin: [0, 0, 0],
            dims: [256, 64, 256],
        };
        let word_idx = window.index([125, y, 96]).unwrap() / 8;
        let narrowed = dirty_scope(
            sim.world.edits(),
            false,
            std::slice::from_ref(&(word_idx..word_idx + 1)),
            window,
        );
        let DirtyScope::Tiles(ref dirty_tiles) = narrowed else {
            panic!("expected narrowed DirtyScope::Tiles, got {narrowed:?}");
        };
        assert!(dirty_tiles.contains(&tile(0, 96)));
        assert!(dirty_tiles.contains(&tile(128, 96)));
        assert!(!dirty_tiles.contains(&tile(300, 300)));

        {
            let mut commands = app.world_mut().commands();
            field.prune_scope(&sim, &narrowed, &mut commands);
        }
        app.world_mut().flush();
        assert!(
            app.world().get_entity(id_put_slab).is_err(),
            "half-buried border-straddling slab must despawn via narrowed terrain_dirty"
        );
        assert!(app.world().get_entity(id_small).is_ok());
        assert!(app.world().get_entity(id_far).is_ok());
    }

    #[test]
    #[ignore = "loads the kilometre map and digs below real visual anchors"]
    fn independent_anchors_survive_a_local_cut() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/range-proving-ground-v2.ron");
        let layout = read_layout(path.to_str()).unwrap().unwrap();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let survey = world_quality::built_in();
        let mut meshes = Assets::default();
        let lib = Library::load(
            &mut meshes,
            &mut Assets::default(),
            &mut Assets::default(),
        );
        let mut field = Gravel::default();
        let mut other = 0;
        place(&sim, &survey, &lib.profiles, true, |rock| {
            if !field.take_on(&sim, rock) {
                other += 1;
            }
        });
        let count = |f: &Gravel| f.tiles.values().map(|t| t.anchors.len()).sum::<usize>();
        let n = count(&field);
        assert_eq!(n, PROVING_GROUND_GRAVEL_STONES, "recheck the gravel GPU budget");
        let (&key, t) = field
            .tiles
            .iter()
            .max_by_key(|(_, t)| t.anchors.len())
            .unwrap();
        println!(
            "GRAVEL pieces={n} tiles={} other={other} max_tile={}",
            field.tiles.len(),
            t.anchors.len()
        );
        let proto = lib.debris.chip_prototype();
        let mesh = meshes.get(&proto.handle).unwrap();
        instancing::assert_valid_indexed_tangent_space(mesh);
        assert_eq!(proto.index_count, 3 * 128);
        let legacy_bytes = n * (proto.vertex_count * 64 + proto.index_count * 4);
        let instance_bytes = n * instancing::GPU_INSTANCE_STRIDE_BYTES;
        let total_bytes = proto.gpu_bytes + instance_bytes;
        println!(
            "GRAVEL proto_vertices={} triangles={} legacy_bytes={legacy_bytes} proto_bytes={} instance_bytes={instance_bytes} total_bytes={total_bytes}",
            proto.vertex_count,
            n * 128,
            proto.gpu_bytes,
        );
        assert!(
            total_bytes < 2 * 1024 * 1024,
            "instanced gravel VRAM must stay under 2 MiB, got {total_bytes} B"
        );
        let [x, y, z] = t
            .anchors
            .iter()
            .find(|a| {
                (4..PITCH - 4).contains(&a.anchor[0].rem_euclid(PITCH))
                    && (4..PITCH - 4).contains(&a.anchor[2].rem_euclid(PITCH))
            })
            .unwrap_or(&t.anchors[0])
            .anchor;
        let same = field
            .tiles
            .values()
            .flat_map(|t| &t.anchors)
            .filter(|a| a.anchor == [x, y, z] || a.corners.contains(&Some([x, y, z])))
            .count();
        sim.world.queue_dig(x as u32, (y - 1) as u32, z as u32);
        assert_eq!(sim.world.flush().applied, 1);
        assert_eq!(field.changed(&sim, false), vec![key]);
        assert_eq!(count(&field), n - same);
        assert!(field.changed(&sim, true).is_empty());
        let [x, y, z] = field.tiles[&key].anchors[0].anchor;
        sim.world.queue_dig(x as u32, (y - 1) as u32, z as u32);
        assert_eq!(sim.world.flush().applied, 1);
        // Replace the edit stream to simulate a tick missed by the renderer.
        sim.world.flush();
        assert_eq!(field.changed(&sim, true), vec![key]);
        assert!(field
            .tiles
            .values()
            .flat_map(|t| &t.anchors)
            .all(|p| natural(&sim, p.anchor)));
    }
}
