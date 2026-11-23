//! Bounded terrain residency for the interactive game. The world remains authoritative.
use crate::geom::{chunk_at, class_bufs, quads_to_mesh_painted, MeshBuf, Painter};
use crate::{look, stream, ChunkGrid, V3};
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::PrimitiveTopology;
use meshing::layer::{Fill, MeshLayer};
use std::collections::{btree_map::Entry, BTreeMap, BTreeSet, VecDeque};

/// Horizontal super-cluster span in meshing chunks (`4 × ny × 4`).
pub const CLUSTER_XZ: u32 = 4;

#[derive(Component)]
pub struct TerrainChunk(pub usize);

#[derive(Default)]
struct ClusterArt {
    members: BTreeSet<usize>,
    meshes: [Option<Handle<Mesh>>; look::CLASSES],
    entities: [Option<Entity>; look::CLASSES],
}

pub struct TerrainScene {
    pub grid: ChunkGrid,
    pub settings: stream::Stream,
    mesh: MeshLayer,
    chunks: BTreeMap<usize, [MeshBuf; look::CLASSES]>,
    clusters: BTreeMap<usize, ClusterArt>,
    free_bufs: Vec<[MeshBuf; look::CLASSES]>,
    state: Vec<u8>, // 0 unseen, 1 air, 2 solid, 3 queued, 4 resident
    probe: VecDeque<u32>,
    build: VecDeque<usize>,
    redraw: BTreeSet<usize>,
    centre: Option<(i32, i32)>,
    cluster_bufs: [MeshBuf; look::CLASSES],
    painter: Painter,
}

impl TerrainScene {
    pub fn new(world: &voxel::World, settings: stream::Stream) -> Self {
        let mesh = MeshLayer::new(world, meshing::Opts::default());
        let (nx, ny, nz) = mesh.dims();
        let grid = ChunkGrid {
            nx,
            ny,
            nz,
            cs: meshing::CS as u32,
        };
        Self {
            grid,
            settings,
            mesh,
            chunks: BTreeMap::new(),
            clusters: BTreeMap::new(),
            free_bufs: Vec::new(),
            state: vec![0; grid.len()],
            probe: VecDeque::new(),
            build: VecDeque::new(),
            redraw: BTreeSet::new(),
            centre: None,
            cluster_bufs: class_bufs(),
            painter: Painter::default(),
        }
    }

    pub fn resident(&self) -> usize {
        self.chunks.len()
    }

    pub fn resident_clusters(&self) -> usize {
        self.clusters.len()
    }

    pub fn pending(&self) -> usize {
        self.probe.len() + self.build.len() + self.redraw.len()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        world: &voxel::World,
        edits: &[voxel::Edit],
        target: V3,
        materials: &[Handle<StandardMaterial>; look::CLASSES],
        meshes: &mut Assets<Mesh>,
        commands: &mut Commands,
    ) {
        let grid = self.grid;
        self.mesh
            .apply_where(world, edits, |i| self.chunks.contains_key(&i));
        for &id in self.mesh.dirty() {
            let i = id as usize;
            if self.chunks.contains_key(&i) {
                self.redraw.insert(i);
            } else if self.state[i] == 1 || self.state[i] == 2 {
                self.state[i] = 0;
                self.probe.push_back(stream::column(
                    &grid,
                    id % grid.nx,
                    id / (grid.nx * grid.ny),
                ));
            }
        }
        let centre = (
            (target.x / grid.cs as f32).floor() as i32,
            (target.z / grid.cs as f32).floor() as i32,
        );
        if self.centre != Some(centre) {
            self.centre = Some(centre);
            self.probe.clear();
            for i in self.build.drain(..) {
                if self.state[i] == 3 {
                    self.state[i] = 0;
                }
            }
            let mut columns = Vec::new();
            stream::ring(
                &grid,
                target,
                self.settings.build_radius as f32,
                &mut columns,
            );
            self.probe.extend(columns);
        }
        let mut probes = self.settings.probe_per_frame as i32;
        while probes > 0 {
            let Some(column) = self.probe.pop_front() else {
                break;
            };
            if !stream::within(&grid, column, target, self.settings.build_radius as f32) {
                continue;
            }
            let (cx, cz) = stream::column_at(&grid, column);
            for cy in (0..grid.ny).rev() {
                let i = grid.index(cx, cy, cz);
                if self.state[i] == 2 {
                    break;
                }
                if self.state[i] != 0 {
                    continue;
                }
                probes -= 1;
                match self.mesh.probe(world, i) {
                    Fill::Air => self.state[i] = 1,
                    Fill::Rock => {
                        self.state[i] = 2;
                        break;
                    }
                    Fill::Mixed => {
                        self.state[i] = 3;
                        self.build.push_back(i);
                    }
                }
            }
        }
        let mut dirty_clusters = BTreeSet::new();
        let mut budget = self.settings.build_per_frame;
        while budget > 0 {
            let (i, changed) = if let Some(i) = self.redraw.pop_first() {
                (i, true)
            } else if let Some(i) = self.build.pop_front() {
                (i, false)
            } else {
                break;
            };
            let column = stream::column(&grid, i as u32 % grid.nx, i as u32 / (grid.nx * grid.ny));
            if !stream::within(&grid, column, target, self.settings.keep_radius as f32) {
                if !changed {
                    self.state[i] = 0;
                }
                continue;
            }
            budget -= 1;
            let quads = if changed {
                self.mesh.quads(i)
            } else {
                self.mesh.scratch_quads(world, i).to_vec()
            };
            let sub = match self.chunks.entry(i) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    entry.insert(self.free_bufs.pop().unwrap_or_else(class_bufs))
                }
            };
            for b in sub.iter_mut() {
                b.clear();
            }
            let mut cursor = voxel::World::mat_cursor();
            quads_to_mesh_painted(
                &quads,
                chunk_local_origin(&grid, i),
                chunk_at(i, grid.nx, grid.ny),
                |x, y, z| world.material_cached(&mut cursor, x, y, z),
                &mut self.painter,
                sub,
            );
            let cid = cluster_of(&grid, i);
            self.clusters.entry(cid).or_default().members.insert(i);
            dirty_clusters.insert(cid);
            self.state[i] = 4;
        }
        let stale: Vec<usize> = self
            .chunks
            .keys()
            .copied()
            .filter(|&i| {
                let column =
                    stream::column(&grid, i as u32 % grid.nx, i as u32 / (grid.nx * grid.ny));
                !stream::within(&grid, column, target, self.settings.keep_radius as f32)
            })
            .take(self.settings.free_per_frame as usize)
            .collect();
        for i in stale {
            if let Some(mut sub) = self.chunks.remove(&i) {
                for b in &mut sub {
                    b.clear();
                }
                self.free_bufs.push(sub);
                let cid = cluster_of(&grid, i);
                if let Some(cluster) = self.clusters.get_mut(&cid) {
                    cluster.members.remove(&i);
                }
                dirty_clusters.insert(cid);
            }
            self.mesh.forget(i);
            self.redraw.remove(&i);
            self.state[i] = 0;
        }
        let Self {
            chunks,
            clusters,
            cluster_bufs,
            ..
        } = self;
        for cid in dirty_clusters {
            let empty_cluster = if let Some(cluster) = clusters.get_mut(&cid) {
                concat_cluster_bufs(&cluster.members, chunks, cluster_bufs);
                let origin = cluster_origin(&grid, cid);
                for (class, dst) in cluster_bufs.iter().enumerate() {
                    if dst.is_empty() {
                        if let Some(e) = cluster.entities[class].take() {
                            commands.entity(e).despawn();
                        }
                        if let Some(h) = cluster.meshes[class].take() {
                            meshes.remove(h.id());
                        }
                        continue;
                    }
                    let reused = cluster.entities[class].is_some()
                        && cluster.meshes[class]
                            .as_ref()
                            .and_then(|h| meshes.get_mut(h))
                            .map(|mut mesh| {
                                update_mesh_in_place(&mut mesh, dst);
                            })
                            .is_some();
                    if !reused {
                        if let Some(e) = cluster.entities[class].take() {
                            commands.entity(e).despawn();
                        }
                        if let Some(old_h) = cluster.meshes[class].take() {
                            meshes.remove(old_h.id());
                        }
                        let h = meshes.add(mesh_from(dst));
                        cluster.entities[class] = Some(
                            commands
                                .spawn((
                                    Mesh3d(h.clone()),
                                    MeshMaterial3d(materials[class].clone()),
                                    Transform::from_xyz(origin[0], origin[1], origin[2]),
                                ))
                                .id(),
                        );
                        cluster.meshes[class] = Some(h);
                    }
                }
                cluster.members.is_empty()
            } else {
                false
            };
            if empty_cluster {
                clusters.remove(&cid);
            }
        }
    }
}

#[inline]
fn cluster_nx(grid: &ChunkGrid) -> u32 {
    grid.nx.div_ceil(CLUSTER_XZ).max(1)
}

#[inline]
fn cluster_of(grid: &ChunkGrid, chunk: usize) -> usize {
    let (cx, _, cz) = grid.coords(chunk);
    ((cz / CLUSTER_XZ) * cluster_nx(grid) + (cx / CLUSTER_XZ)) as usize
}

#[inline]
fn cluster_origin(grid: &ChunkGrid, cluster: usize) -> [f32; 3] {
    let cnx = cluster_nx(grid);
    let kx = (cluster as u32) % cnx;
    let kz = (cluster as u32) / cnx;
    let s = (CLUSTER_XZ * grid.cs) as f32;
    [kx as f32 * s, 0.0, kz as f32 * s]
}

#[inline]
fn chunk_local_origin(grid: &ChunkGrid, chunk: usize) -> [f32; 3] {
    let (cx, cy, cz) = grid.coords(chunk);
    let s = grid.cs as f32;
    [
        (cx % CLUSTER_XZ) as f32 * s,
        cy as f32 * s,
        (cz % CLUSTER_XZ) as f32 * s,
    ]
}

fn concat_cluster_bufs(
    members: &BTreeSet<usize>,
    chunks: &BTreeMap<usize, [MeshBuf; look::CLASSES]>,
    out: &mut [MeshBuf; look::CLASSES],
) {
    for (class, dst) in out.iter_mut().enumerate() {
        dst.clear();
        let mut verts = 0usize;
        let mut indices = 0usize;
        for &chunk_idx in members {
            if let Some(sub) = chunks.get(&chunk_idx) {
                verts += sub[class].pos.len();
                indices += sub[class].idx.len();
            }
        }
        if indices == 0 {
            continue;
        }
        dst.pos.reserve(verts);
        dst.nrm.reserve(verts);
        dst.col.reserve(verts);
        dst.uv.reserve(verts);
        dst.tan.reserve(verts);
        dst.idx.reserve(indices);
        for &chunk_idx in members {
            let Some(sub) = chunks.get(&chunk_idx) else {
                continue;
            };
            let src = &sub[class];
            if src.is_empty() {
                continue;
            }
            let base = dst.pos.len() as u32;
            dst.pos.extend_from_slice(&src.pos);
            dst.nrm.extend_from_slice(&src.nrm);
            dst.col.extend_from_slice(&src.col);
            dst.uv.extend_from_slice(&src.uv);
            dst.tan.extend_from_slice(&src.tan);
            dst.idx.extend(src.idx.iter().map(|&ix| ix + base));
        }
    }
}

fn mesh_from(b: &MeshBuf) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, b.pos.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, b.nrm.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, b.col.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, b.uv.clone())
    .with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, b.tan.clone())
    .with_inserted_indices(Indices::U32(b.idx.clone()))
}

fn update_mesh_in_place(mesh: &mut Mesh, b: &MeshBuf) {
    let Ok(Some(VertexAttributeValues::Float32x3(pos))) =
        mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_POSITION)
    else {
        *mesh = mesh_from(b);
        return;
    };
    pos.clear();
    pos.extend_from_slice(&b.pos);
    if let Ok(Some(VertexAttributeValues::Float32x3(nrm))) =
        mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_NORMAL)
    {
        nrm.clear();
        nrm.extend_from_slice(&b.nrm);
    } else {
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, b.nrm.clone());
    }
    if let Ok(Some(VertexAttributeValues::Float32x4(col))) =
        mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_COLOR)
    {
        col.clear();
        col.extend_from_slice(&b.col);
    } else {
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, b.col.clone());
    }
    if let Ok(Some(VertexAttributeValues::Float32x2(uv))) =
        mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_UV_0)
    {
        uv.clear();
        uv.extend_from_slice(&b.uv);
    } else {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, b.uv.clone());
    }
    if let Ok(Some(VertexAttributeValues::Float32x4(tan))) =
        mesh.try_attribute_mut_option(Mesh::ATTRIBUTE_TANGENT)
    {
        tan.clear();
        tan.extend_from_slice(&b.tan);
    } else {
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, b.tan.clone());
    }
    if let Ok(Some(Indices::U32(idx))) = mesh.try_indices_mut_option() {
        idx.clear();
        idx.extend_from_slice(&b.idx);
    } else {
        mesh.insert_indices(Indices::U32(b.idx.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::chunk_origin;

    struct Flat;
    impl voxel::Generator for Flat {
        fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
            if y < 24 {
                1
            } else {
                0
            }
        }
    }

    fn run_frame(
        scene: &mut TerrainScene,
        world: &voxel::World,
        target: V3,
        edits: &[voxel::Edit],
        materials: &[Handle<StandardMaterial>; look::CLASSES],
        ecs: &mut bevy::prelude::World,
        meshes: &mut Assets<Mesh>,
    ) {
        let mut queue = bevy::ecs::world::CommandQueue::default();
        {
            let mut commands = Commands::new(&mut queue, ecs);
            scene.update(world, edits, target, materials, meshes, &mut commands);
        }
        queue.apply(ecs);
    }

    fn unclustered_totals(
        world: &voxel::World,
        grid: &ChunkGrid,
        indices: impl IntoIterator<Item = usize>,
    ) -> ([usize; look::CLASSES], [usize; look::CLASSES]) {
        let mut layer = MeshLayer::new(world, meshing::Opts::default());
        let mut painter = Painter::default();
        let mut bufs = class_bufs();
        let mut verts = [0usize; look::CLASSES];
        let mut idxs = [0usize; look::CLASSES];
        for i in indices {
            let quads = layer.scratch_quads(world, i).to_vec();
            if quads.is_empty() {
                continue;
            }
            for b in &mut bufs {
                b.clear();
            }
            let mut cursor = voxel::World::mat_cursor();
            quads_to_mesh_painted(
                &quads,
                chunk_origin(i, grid.nx, grid.ny),
                chunk_at(i, grid.nx, grid.ny),
                |x, y, z| world.material_cached(&mut cursor, x, y, z),
                &mut painter,
                &mut bufs,
            );
            for c in 0..look::CLASSES {
                verts[c] += bufs[c].pos.len();
                idxs[c] += bufs[c].idx.len();
            }
        }
        (verts, idxs)
    }

    #[test]
    fn streaming_defers_work_and_rebuilds_edits_after_returning() {
        let mut world = voxel::World::new(384, 128, 384, 4096, Box::new(Flat));
        let settings = stream::Stream {
            build_radius: 80,
            keep_radius: 100,
            probe_per_frame: 20,
            build_per_frame: 2,
            free_per_frame: 2,
        };
        let mut scene = TerrainScene::new(&world, settings);
        let mut ecs = bevy::prelude::World::new();
        let mut meshes = Assets::<Mesh>::default();
        let materials = std::array::from_fn(|_| Handle::<StandardMaterial>::default());
        let a = V3::new(40.0, 30.0, 40.0);
        run_frame(&mut scene, &world, a, &[], &materials, &mut ecs, &mut meshes);
        assert!(scene.resident() <= 2);
        assert!(scene.pending() > 0);
        for _ in 0..40 {
            run_frame(&mut scene, &world, a, &[], &materials, &mut ecs, &mut meshes);
        }
        assert_eq!(scene.pending(), 0);
        let first: Vec<_> = scene.chunks.keys().copied().collect();
        assert!(first.len() > 2);
        let b = V3::new(340.0, 30.0, 340.0);
        for _ in 0..40 {
            run_frame(&mut scene, &world, b, &[], &materials, &mut ecs, &mut meshes);
        }
        assert!(first.iter().all(|i| !scene.chunks.contains_key(i)));
        world.queue_dig(35, 23, 35);
        world.flush();
        run_frame(
            &mut scene,
            &world,
            b,
            world.edits(),
            &materials,
            &mut ecs,
            &mut meshes,
        );
        assert_eq!(
            scene.mesh.live_chunks(),
            0,
            "off-screen edit allocated a resident mesher"
        );
        for _ in 0..40 {
            run_frame(&mut scene, &world, a, &[], &materials, &mut ecs, &mut meshes);
        }
        let i = scene.grid.index(0, 0, 0);
        assert!(scene.chunks.contains_key(&i));
        let expected = scene.mesh.scratch_quads(&world, i).to_vec();
        assert!(expected.len() > 6, "the returned chunk lost the crater");
        let chunk_verts: usize = scene.chunks[&i].iter().map(|b| b.pos.len()).sum();
        assert!(chunk_verts > 24);
        let cid = cluster_of(&scene.grid, i);
        let uploaded: usize = scene.clusters[&cid]
            .meshes
            .iter()
            .flatten()
            .map(|h| meshes.get(h).unwrap().count_vertices())
            .sum();
        assert!(uploaded >= chunk_verts);
    }

    #[test]
    fn super_clusters_cap_entities_on_8x2x8_grid_and_match_unclustered_geometry() {
        struct Layered8x2x8;
        impl voxel::Generator for Layered8x2x8 {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                let top = 58 + ((x / 8 + z / 8) % 10);
                if y >= top {
                    0
                } else if (x / 16 + z / 16).is_multiple_of(5) && y + 3 >= top {
                    17
                } else if y + 4 >= top {
                    1
                } else {
                    2
                }
            }
        }

        let cs = meshing::CS as u32;
        let (wx, wy, wz) = (8 * cs, 2 * cs, 8 * cs);
        let world = voxel::World::new(wx, wy, wz, 4096, Box::new(Layered8x2x8));
        let settings = stream::Stream {
            build_radius: wx * 2,
            keep_radius: wx * 3,
            probe_per_frame: 256,
            build_per_frame: 256,
            free_per_frame: 64,
        };
        let mut scene = TerrainScene::new(&world, settings);
        assert_eq!((scene.grid.nx, scene.grid.ny, scene.grid.nz), (8, 2, 8));

        let mut ecs = bevy::prelude::World::new();
        let mut meshes = Assets::<Mesh>::default();
        let mut std_mats = Assets::<StandardMaterial>::default();
        let materials = std::array::from_fn(|_| std_mats.add(StandardMaterial::default()));
        let centre = V3::new(wx as f32 * 0.5, wy as f32 * 0.5, wz as f32 * 0.5);
        for _ in 0..8 {
            run_frame(
                &mut scene,
                &world,
                centre,
                &[],
                &materials,
                &mut ecs,
                &mut meshes,
            );
            if scene.pending() == 0 {
                break;
            }
        }
        assert_eq!(scene.pending(), 0);
        assert_eq!(scene.resident(), 128, "all 8x2x8 mixed chunks must reside");
        assert_eq!(scene.resident_clusters(), 4, "8x2x8 chunks form 2x2 clusters");

        let entity_count = ecs.query::<&Mesh3d>().iter(&ecs).count();
        assert!(
            entity_count <= 4 * look::CLASSES,
            "expected <= 12 clustered entities instead of up to 384, got {entity_count}"
        );
        assert_eq!(entity_count, 12);
        assert_eq!(meshes.len(), 12);

        let (want_verts, want_idxs) = unclustered_totals(&world, &scene.grid, 0..scene.grid.len());
        let mut got_verts = [0usize; look::CLASSES];
        let mut got_idxs = [0usize; look::CLASSES];
        for (mesh3d, mat3d) in ecs
            .query::<(&Mesh3d, &MeshMaterial3d<StandardMaterial>)>()
            .iter(&ecs)
        {
            let class = materials.iter().position(|m| *m == mat3d.0).unwrap();
            let mesh = meshes.get(&mesh3d.0).unwrap();
            let v = mesh.count_vertices();
            let Indices::U32(idx) = mesh.indices().unwrap() else {
                panic!("expected U32 indices");
            };
            assert!(idx.iter().all(|&ix| (ix as usize) < v));
            got_verts[class] += v;
            got_idxs[class] += idx.len();
        }
        assert_eq!(got_verts, want_verts);
        assert_eq!(got_idxs, want_idxs);
    }

    #[test]
    fn voxel_edits_mutate_cluster_meshes_in_place_without_entity_or_handle_churn() {
        struct PocketTerrain;
        impl voxel::Generator for PocketTerrain {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if (20..22).contains(&x) && (22..24).contains(&y) && (20..22).contains(&z) {
                    17
                } else if (40..44).contains(&x) && (24..27).contains(&y) && (40..44).contains(&z) {
                    2
                } else if y < 20 {
                    2
                } else if y < 24 {
                    1
                } else {
                    0
                }
            }
        }

        let cs = meshing::CS as u32;
        let (wx, wy, wz) = (4 * cs, 2 * cs, 4 * cs);
        let mut world = voxel::World::new(wx, wy, wz, 4096, Box::new(PocketTerrain));
        let settings = stream::Stream {
            build_radius: wx * 2,
            keep_radius: wx * 3,
            probe_per_frame: 128,
            build_per_frame: 128,
            free_per_frame: 32,
        };
        let mut scene = TerrainScene::new(&world, settings);
        let mut ecs = bevy::prelude::World::new();
        let mut meshes = Assets::<Mesh>::default();
        let materials = std::array::from_fn(|_| Handle::<StandardMaterial>::default());
        let centre = V3::new(wx as f32 * 0.5, 24.0, wz as f32 * 0.5);
        for _ in 0..8 {
            run_frame(
                &mut scene,
                &world,
                centre,
                &[],
                &materials,
                &mut ecs,
                &mut meshes,
            );
            if scene.pending() == 0 {
                break;
            }
        }
        assert_eq!(scene.pending(), 0);
        assert_eq!(scene.resident(), 16);
        assert_eq!(scene.resident_clusters(), 1);

        let entities_before = scene.clusters[&0].entities;
        let ids_before = scene.clusters[&0]
            .meshes
            .each_ref()
            .map(|h| h.as_ref().map(Handle::id));
        for class in 0..look::CLASSES {
            assert!(entities_before[class].is_some(), "missing entity for class {class}");
            assert!(ids_before[class].is_some(), "missing mesh handle for class {class}");
        }

        for &(dx, dy, dz) in &[(10u32, 23u32, 10u32), (10, 19, 10), (11, 23, 10)] {
            let emitted_before = scene.painter.emitted;
            world.queue_dig(dx, dy, dz);
            world.flush();
            run_frame(
                &mut scene,
                &world,
                centre,
                world.edits(),
                &materials,
                &mut ecs,
                &mut meshes,
            );
            assert_eq!(scene.pending(), 0);
            // Only the single edited chunk allocates an incremental mesher and repaints;
            // the other 15 chunks in the cluster stay cached.
            assert_eq!(scene.mesh.live_chunks(), 1);
            assert!(scene.painter.emitted > emitted_before);
            assert!(scene.painter.emitted - emitted_before < 128);

            assert_eq!(scene.clusters[&0].entities, entities_before);
            let ids_now = scene.clusters[&0]
                .meshes
                .each_ref()
                .map(|h| h.as_ref().map(Handle::id));
            assert_eq!(ids_now, ids_before);

            let (want_verts, want_idxs) =
                unclustered_totals(&world, &scene.grid, scene.chunks.keys().copied());
            for class in 0..look::CLASSES {
                let h = scene.clusters[&0].meshes[class].as_ref().unwrap();
                let mesh = meshes.get(h).unwrap();
                assert_eq!(mesh.count_vertices(), want_verts[class]);
                assert_eq!(mesh.indices().unwrap().len(), want_idxs[class]);
                let e = scene.clusters[&0].entities[class].unwrap();
                assert_eq!(ecs.entity(e).get::<Mesh3d>().unwrap().0.id(), h.id());
            }
        }

        // Dig out the entire isolated Ore pocket: Class::Ore becomes completely empty,
        // despawning its entity and removing its Mesh asset (Bevy 0.19 empty slab rule),
        // while Soil and Rock keep their exact Entity and AssetId<Mesh>.
        let ore = look::Class::Ore as usize;
        let ore_entity = entities_before[ore].unwrap();
        let ore_id = ids_before[ore].unwrap();
        for x in 20..22 {
            for y in 22..24 {
                for z in 20..22 {
                    world.queue_dig(x, y, z);
                }
            }
        }
        world.flush();
        run_frame(
            &mut scene,
            &world,
            centre,
            world.edits(),
            &materials,
            &mut ecs,
            &mut meshes,
        );
        assert!(scene.clusters[&0].entities[ore].is_none());
        assert!(scene.clusters[&0].meshes[ore].is_none());
        assert!(ecs.get_entity(ore_entity).is_err());
        assert!(meshes.get(ore_id).is_none());

        for class in [look::Class::Soil as usize, look::Class::Rock as usize] {
            assert_eq!(scene.clusters[&0].entities[class], entities_before[class]);
            assert_eq!(
                scene.clusters[&0].meshes[class].as_ref().map(Handle::id),
                ids_before[class]
            );
        }
    }

    #[test]
    #[ignore = "manual R&D micro-benchmark"]
    fn bench_super_cluster_entity_reduction_and_in_place_edit_latency() {
        use std::time::Instant;

        struct MixedRelief;
        impl voxel::Generator for MixedRelief {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                let top = 54 + ((x / 8 + z / 8) % 12);
                if y >= top {
                    0
                } else if (x / 16 + z / 16).is_multiple_of(5) && y + 3 >= top {
                    17
                } else if y + 4 >= top {
                    1
                } else {
                    2
                }
            }
        }

        let cs = meshing::CS as u32;
        for grid_xz in [8u32, 16u32] {
            let (wx, wy, wz) = (grid_xz * cs, 2 * cs, grid_xz * cs);
            let mut world = voxel::World::new(wx, wy, wz, 8192, Box::new(MixedRelief));
            let settings = stream::Stream {
                build_radius: wx * 2,
                keep_radius: wx * 3,
                probe_per_frame: 2048,
                build_per_frame: 2048,
                free_per_frame: 256,
            };
            let mut scene = TerrainScene::new(&world, settings);
            let mut ecs = bevy::prelude::World::new();
            let mut meshes = Assets::<Mesh>::default();
            let mut std_mats = Assets::<StandardMaterial>::default();
            let materials = std::array::from_fn(|_| std_mats.add(StandardMaterial::default()));
            let centre = V3::new(wx as f32 * 0.5, wy as f32 * 0.5, wz as f32 * 0.5);
            for _ in 0..8 {
                run_frame(&mut scene, &world, centre, &[], &materials, &mut ecs, &mut meshes);
                if scene.pending() == 0 {
                    break;
                }
            }
            assert_eq!(scene.pending(), 0);
            let resident_chunks = scene.resident();
            let resident_clusters = scene.resident_clusters();
            let entities = ecs.query::<&Mesh3d>().iter(&ecs).count();
            let unclustered_max = resident_chunks * look::CLASSES;

            // Measure 64 sequential single-chunk edits in place, verifying zero entity/handle churn.
            let snap_entities: Vec<_> = scene.clusters.values().map(|c| c.entities).collect();
            let snap_ids: Vec<_> = scene
                .clusters
                .values()
                .map(|c| c.meshes.each_ref().map(|h| h.as_ref().map(Handle::id)))
                .collect();
            let mut samples_us = Vec::with_capacity(64);
            for step in 0..64u32 {
                let dx = 18 + (step % 8);
                let dz = 18 + (step / 8);
                let top = 54 + ((dx / 8 + dz / 8) % 12);
                world.queue_dig(dx, top - 1, dz);
                world.flush();
                let t0 = Instant::now();
                run_frame(
                    &mut scene,
                    &world,
                    centre,
                    world.edits(),
                    &materials,
                    &mut ecs,
                    &mut meshes,
                );
                samples_us.push(t0.elapsed().as_secs_f64() * 1e6);
            }
            let after_entities: Vec<_> = scene.clusters.values().map(|c| c.entities).collect();
            let after_ids: Vec<_> = scene
                .clusters
                .values()
                .map(|c| c.meshes.each_ref().map(|h| h.as_ref().map(Handle::id)))
                .collect();
            assert_eq!(snap_entities, after_entities, "entity churn during in-place edits");
            assert_eq!(snap_ids, after_ids, "handle churn during in-place edits");
            samples_us.sort_by(f64::total_cmp);
            let median_us = samples_us[samples_us.len() / 2];
            let mean_us = samples_us.iter().sum::<f64>() / samples_us.len() as f64;
            println!(
                "BENCH terrain_scene {grid_xz}x2x{grid_xz}: resident_chunks={resident_chunks} clusters={resident_clusters} clustered_entities={entities} unclustered_max_entities={unclustered_max} reduction={:.2}x edit_median_us={median_us:.2} edit_mean_us={mean_us:.2} entity_churn=0 handle_churn=0",
                unclustered_max as f64 / entities as f64
            );
        }
    }
}
