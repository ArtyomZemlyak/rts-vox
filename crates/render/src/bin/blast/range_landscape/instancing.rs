//! Canonical prototype meshes and hardware GPU instancing helpers for
//! `range_landscape` (`gravel.rs`, `talus.rs`, and `outcrop` boulders).
//!
//! Deduplicates thousands of CPU-transformed/merged stone meshes into shared
//! indexed prototype `Mesh` assets + 6 shared `StandardMaterial` tone handles
//! so Bevy 0.19's GPU `MeshInputUniform` + `BinnedRenderPhase` Multi-Draw
//! Indirect pipeline hardware-instances them with full `StandardMaterial` PBR,
//! directional + `terrain_cast` shadows, prepass depth/normals, `Aabb` frustum
//! culling, and `WorldSky` lighting intact.
use bevy::camera::primitives::{Aabb, MeshAabb};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;

/// Per-instance GPU transform/input record size (`MeshInputUniform`: 96 bytes).
pub(super) const GPU_INSTANCE_INPUT_BYTES: usize =
    std::mem::size_of::<bevy::pbr::MeshInputUniform>();

/// Per-instance GPU frustum-culling AABB record size (`MeshCullingData`: 32 bytes).
pub(super) const GPU_INSTANCE_CULL_BYTES: usize =
    std::mem::size_of::<bevy::pbr::MeshCullingData>();

/// Total GPU buffer bytes per hardware-instanced stone (`96 + 32 = 128` bytes).
pub(super) const GPU_INSTANCE_STRIDE_BYTES: usize =
    GPU_INSTANCE_INPUT_BYTES + GPU_INSTANCE_CULL_BYTES;

/// Marker component for hardware-instanced destructible gravel stones (`gravel.rs`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GravelInstance;

/// Marker component for hardware-instanced exterior scree/talus stones (`talus.rs`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TalusInstance;

/// Canonical indexed rock prototype mesh with precomputed local [`Aabb`] and
/// exact GPU vertex + index buffer byte footprint.
#[derive(Clone, Debug)]
pub(super) struct PrototypeMesh {
    pub(super) handle: Handle<Mesh>,
    pub(super) aabb: Aabb,
    pub(super) vertex_count: usize,
    pub(super) index_count: usize,
    pub(super) gpu_bytes: usize,
}

/// Convert an unindexed rock scan into an indexed `Mesh` with smooth shared-vertex
/// MikkTSpace tangents while preserving UV chart cuts and normal splits.
pub(super) fn index_rock_mesh(mut mesh: Mesh) -> Mesh {
    mesh.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
    mesh.merge_duplicate_vertices().expect("unindexed rock scan");
    mesh.generate_tangents().expect("rock UVs");
    mesh
}

/// Exact GPU vertex-buffer + index-buffer byte size of `mesh`.
pub(super) fn mesh_gpu_bytes(mesh: &Mesh) -> usize {
    (mesh.get_vertex_size() as usize) * mesh.count_vertices()
        + mesh.get_index_buffer_bytes().map_or(0, <[u8]>::len)
}

/// Verify that `mesh` is indexed, all indices are in bounds, and all MikkTSpace
/// tangent frames are finite.
#[cfg(test)]
pub(super) fn assert_valid_indexed_tangent_space(mesh: &Mesh) {
    let vertex_count = mesh.count_vertices();
    assert!(vertex_count > 0, "prototype mesh has zero vertices");
    let indices = mesh.indices().expect("indexed rock prototype");
    assert!(indices.len() >= 3 && indices.len().is_multiple_of(3));
    assert!(indices.iter().all(|i| i < vertex_count));
    let Some(VertexAttributeValues::Float32x4(tangents)) =
        mesh.attribute(Mesh::ATTRIBUTE_TANGENT)
    else {
        panic!("missing rock prototype tangent frame");
    };
    assert_eq!(tangents.len(), vertex_count);
    assert!(
        tangents.iter().all(|v| Vec4::from_array(*v).is_finite()),
        "non-finite tangent in rock prototype"
    );
}

impl PrototypeMesh {
    /// Index `raw_mesh`, rebuild smooth MikkTSpace tangents, compute its exact
    /// local [`Aabb`] and GPU byte size, and register it once in `Assets<Mesh>`.
    pub(super) fn register(meshes: &mut Assets<Mesh>, raw_mesh: Mesh) -> Self {
        let mesh = index_rock_mesh(raw_mesh);
        let aabb = mesh.compute_aabb().expect("rock prototype positions");
        let vertex_count = mesh.count_vertices();
        let index_count = mesh.indices().map_or(vertex_count, |idx| idx.len());
        let gpu_bytes = mesh_gpu_bytes(&mesh);
        let handle = meshes.add(mesh);
        Self {
            handle,
            aabb,
            vertex_count,
            index_count,
            gpu_bytes,
        }
    }
}

/// Spawn a single hardware-instanced stone entity sharing `proto.handle` and
/// `material` with precomputed local `Aabb` and `GlobalTransform`.
#[inline]
pub(super) fn spawn_stone_instance<M: Component>(
    commands: &mut Commands,
    proto: &PrototypeMesh,
    material: Handle<StandardMaterial>,
    pose: Transform,
    visibility: Visibility,
    marker: M,
) -> Entity {
    commands
        .spawn((
            marker,
            Mesh3d(proto.handle.clone()),
            MeshMaterial3d(material),
            pose,
            GlobalTransform::from(pose),
            proto.aabb,
            visibility,
        ))
        .id()
}
