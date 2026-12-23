//! Small, supported stones grouped by 12.8 m of terrain. The mesh belongs
//! to the render tile. Each stone still belongs to one destructible column.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

type Key = [i32; 2];
const PITCH: i32 = 128;

fn tile(x: i32, z: i32) -> Key {
    [x.div_euclid(PITCH), z.div_euclid(PITCH)]
}

#[derive(Default)]
struct Tile {
    anchors: Vec<Placement>,
    entity: Option<Entity>,
}

impl Tile {
    fn prune(&mut self, alive: &impl Fn([i32; 3]) -> bool) -> bool {
        let n = self.anchors.len();
        self.anchors.retain(|p| alive(p.anchor));
        self.anchors.len() < n
    }

    fn mesh(&self, palette: &talus::Palette) -> Option<Mesh> {
        let stone = |p: &Placement| palette.chip(p.pose, p.tone);
        let mut pieces = self.anchors.iter().map(stone);
        let mut merged = pieces.next()?;
        for part in pieces {
            merged.merge(&part).expect("common gravel layout");
        }
        Some(merged)
    }

    fn upload(
        &mut self,
        palette: &talus::Palette,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
    ) {
        if let Some(id) = self.entity.take() {
            commands.entity(id).despawn();
        }
        let Some(merged) = self.mesh(palette) else {
            return;
        };
        self.entity = Some(
            commands
                .spawn((
                    Mesh3d(meshes.add(merged)),
                    MeshMaterial3d(palette.material.clone()),
                    Transform::IDENTITY,
                ))
                .id(),
        );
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
        self.tiles.entry(tile(x, z)).or_default().anchors.push(rock);
        true
    }

    pub(super) fn clear(&mut self, commands: &mut Commands) {
        for t in self.tiles.values() {
            if let Some(id) = t.entity {
                commands.entity(id).despawn();
            }
        }
        self.tiles.clear();
    }

    fn changed(&mut self, sim: &BlastRange, full: bool) -> Vec<Key> {
        let edits = sim.world.edits();
        // On a cut or a long list, checking the recorded supports is cheaper
        // than indexing all edits and also covers skipped simulation ticks.
        let all = full || edits.is_empty() || edits.len() > 2048;
        let mut dirty = BTreeSet::new();
        if !all {
            for e in edits {
                dirty.insert(tile(e.x as i32, e.z as i32));
            }
        }
        let mut updates = Vec::new();
        for (&key, patch) in &mut self.tiles {
            if (all || dirty.contains(&key)) && patch.prune(&|p| natural(sim, p)) {
                updates.push(key);
            }
        }
        updates
    }

    pub(super) fn publish(
        &mut self,
        palette: &talus::Palette,
        sim: &BlastRange,
        reset: bool,
        missed: bool,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
    ) {
        if reset {
            for t in self.tiles.values_mut() {
                t.upload(palette, commands, meshes);
            }
        } else {
            for key in self.changed(sim, missed) {
                let t = self.tiles.get_mut(&key).unwrap();
                t.upload(palette, commands, meshes);
                if t.anchors.is_empty() {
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
    #[ignore = "loads the kilometre map and digs below real visual anchors"]
    fn independent_anchors_survive_a_local_cut() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/range-proving-ground-v2.ron");
        let layout = read_layout(path.to_str()).unwrap().unwrap();
        let mut sim = BlastRange::with_layout(config(false, false), layout).unwrap();
        let survey = world_quality::built_in();
        let lib = Library::load(
            &mut Assets::default(),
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
            "GRAVEL pieces={n} meshes={} other={other} max_tile={}",
            field.tiles.len(),
            t.anchors.len()
        );
        let mut bytes = 0;
        let mut vertices = 0;
        for tile in field.tiles.values() {
            let m = tile.mesh(&lib.debris).unwrap();
            let indices = m.indices().unwrap();
            assert_eq!(indices.len(), 3 * 128 * tile.anchors.len());
            assert!(indices.iter().all(|i| i < m.count_vertices()));
            bytes += (m.get_vertex_size() as usize) * m.count_vertices()
                + m.get_index_buffer_bytes().unwrap().len();
            vertices += m.count_vertices();
        }
        println!(
            "GRAVEL vertices={vertices} triangles={} bytes={bytes}",
            n * 128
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
