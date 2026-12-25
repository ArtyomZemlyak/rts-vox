//! Small, supported stones grouped spatially by 12.8 m of terrain for O(1)
//! crater-dig pruning while sharing one canonical indexed `"talus"` prototype
//! `Mesh` across all Bevy 0.19 hardware-instanced gravel chips.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

type Key = [i32; 2];
const PITCH: i32 = 128;

fn tile(x: i32, z: i32) -> Key {
    [x.div_euclid(PITCH), z.div_euclid(PITCH)]
}

#[derive(Clone, Copy)]
struct GravelStone {
    anchor: [i32; 3],
    pose: Transform,
    tone: usize,
    entity: Option<Entity>,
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
            let ok = alive(stone.anchor);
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

    fn spawn_all(&mut self, palette: &talus::Palette, commands: &mut Commands) {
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
                Visibility::Inherited,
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
    pub(super) fn take(&mut self, rock: Placement) -> bool {
        if rock.kind < 2 || rock.pose.scale.x >= 12. {
            return false;
        }
        let [x, _, z] = rock.anchor;
        self.tiles
            .entry(tile(x, z))
            .or_default()
            .anchors
            .push(GravelStone {
                anchor: rock.anchor,
                pose: rock.pose,
                tone: rock.tone,
                entity: None,
            });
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

    fn prune_changed(
        &mut self,
        sim: &BlastRange,
        full: bool,
        mut on_remove: impl FnMut(Entity),
    ) -> Vec<Key> {
        let edits = sim.world.edits();
        // On a cut or a long list, checking the recorded supports is cheaper
        // than indexing all edits and also covers skipped simulation ticks.
        let all = full || edits.is_empty() || edits.len() > 2048;
        let mut updates = Vec::new();
        if all {
            for (&key, patch) in &mut self.tiles {
                if patch.prune_with(&|p| natural(sim, p), &mut on_remove) {
                    updates.push(key);
                }
            }
        } else {
            let mut dirty = BTreeSet::new();
            for e in edits {
                dirty.insert(tile(e.x as i32, e.z as i32));
            }
            for key in dirty {
                if let Some(patch) = self.tiles.get_mut(&key) {
                    if patch.prune_with(&|p| natural(sim, p), &mut on_remove) {
                        updates.push(key);
                    }
                }
            }
        }
        updates
    }

    #[cfg(test)]
    fn changed(&mut self, sim: &BlastRange, full: bool) -> Vec<Key> {
        self.prune_changed(sim, full, |_| {})
    }

    pub(super) fn publish(
        &mut self,
        palette: &talus::Palette,
        sim: &BlastRange,
        reset: bool,
        missed: bool,
        commands: &mut Commands,
    ) {
        if reset {
            for t in self.tiles.values_mut() {
                t.spawn_all(palette, commands);
            }
        } else {
            for key in self.prune_changed(sim, missed, |id| commands.entity(id).despawn()) {
                if self.tiles.get(&key).is_some_and(|t| t.anchors.is_empty()) {
                    self.tiles.remove(&key);
                }
            }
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
        for id in [id_40, id_52, id_64, id_160] {
            assert_eq!(app.world().get::<Mesh3d>(id).unwrap().0.id(), proto_id);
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
        place(&sim, &survey, &lib.profiles, |rock| {
            if !field.take(rock) {
                other += 1;
            }
        });
        let count = |f: &Gravel| f.tiles.values().map(|t| t.anchors.len()).sum::<usize>();
        let n = count(&field);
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
        let [x, y, z] = t.anchors[0].anchor;
        let same = t.anchors.iter().filter(|a| a.anchor == [x, y, z]).count();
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
