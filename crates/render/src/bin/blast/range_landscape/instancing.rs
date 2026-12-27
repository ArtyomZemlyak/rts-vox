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
use bevy::camera::visibility::{NoAutoAabb, NoCpuCulling};
use bevy::light::NotShadowCaster;
use bevy::mesh::Indices;
#[cfg(test)]
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
#[cfg(test)]
use bevy::render::batching::gpu_preprocessing::PreprocessWorkItem;

/// Per-instance GPU transform/input record size (`MeshInputUniform`: 96 bytes).
#[cfg(test)]
pub(super) const GPU_INSTANCE_INPUT_BYTES: usize =
    std::mem::size_of::<bevy::pbr::MeshInputUniform>();

/// Per-instance GPU frustum-culling AABB record size (`MeshCullingData`: 32 bytes).
#[cfg(test)]
pub(super) const GPU_INSTANCE_CULL_BYTES: usize =
    std::mem::size_of::<bevy::pbr::MeshCullingData>();

/// Shared view-independent GPU buffer bytes per hardware-instanced stone (`96 + 32 = 128` bytes).
#[cfg(test)]
pub(super) const GPU_INSTANCE_STRIDE_BYTES: usize =
    GPU_INSTANCE_INPUT_BYTES + GPU_INSTANCE_CULL_BYTES;

/// Per-view GPU output uniform record size (`MeshUniform`: 176 bytes).
#[cfg(test)]
pub(super) const GPU_VIEW_UNIFORM_BYTES: usize =
    std::mem::size_of::<bevy::pbr::MeshUniform>();

/// Per-view GPU compute preprocess work-item size (`PreprocessWorkItem`: 8 bytes).
#[cfg(test)]
pub(super) const GPU_VIEW_WORK_ITEM_BYTES: usize = std::mem::size_of::<PreprocessWorkItem>();

/// Additional GPU buffer bytes per active view (`176 + 8 = 184` bytes).
#[cfg(test)]
pub(super) const GPU_VIEW_INSTANCE_BYTES: usize =
    GPU_VIEW_UNIFORM_BYTES + GPU_VIEW_WORK_ITEM_BYTES;

/// Directional CSM cascade views configured by `presentation` (`4` cascades).
#[cfg(test)]
pub(super) const CSM_SHADOW_VIEWS: usize = 4;

/// Total GPU instance buffer bytes including Bevy 0.19's `184 B` per active view
/// (`176 B MeshUniform + 8 B PreprocessWorkItem`).
///
/// Stones tagged with [`NotShadowCaster`] participate only in the `1` main camera
/// view (`128 + 184 = 312 B`), whereas shadow-casting blocks can expand into up
/// to `1 + csm_views` active views (`128 + 5 * 184 = 1,048 B` worst case).
#[inline]
#[cfg(test)]
pub(super) const fn instance_vram_bytes(
    non_shadow_instances: usize,
    shadow_caster_instances: usize,
    csm_views: usize,
) -> usize {
    let non_shadow_per = GPU_INSTANCE_STRIDE_BYTES + GPU_VIEW_INSTANCE_BYTES;
    let shadow_per = GPU_INSTANCE_STRIDE_BYTES + (1 + csm_views) * GPU_VIEW_INSTANCE_BYTES;
    non_shadow_instances * non_shadow_per + shadow_caster_instances * shadow_per
}

/// Marker component for hardware-instanced destructible gravel stones (`gravel.rs`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GravelInstance;

/// Marker component for hardware-instanced exterior scree/talus stones (`talus.rs`).
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TalusInstance;

/// Canonical indexed rock prototype mesh with precomputed local [`Aabb`] and
/// test-only GPU vertex + index buffer accounting.
#[derive(Clone, Debug)]
pub(super) struct PrototypeMesh {
    pub(super) handle: Handle<Mesh>,
    pub(super) aabb: Aabb,
    #[cfg(test)]
    pub(super) vertex_count: usize,
    #[cfg(test)]
    pub(super) index_count: usize,
    #[cfg(test)]
    pub(super) gpu_bytes: usize,
}

/// Bevy's vertex weld emits 32-bit triangle indices. Keep larger scans intact
/// if even one vertex cannot be addressed with 16 bits.
fn compact_indices(indices: &mut Indices) {
    let Indices::U32(wide) = indices else {
        return;
    };
    if let Ok(short) = wide
        .iter()
        .copied()
        .map(u16::try_from)
        .collect::<Result<Vec<_>, _>>()
    {
        *indices = Indices::U16(short);
    }
}

#[test]
fn narrow_rock_indices_preserve_order_and_fall_back_without_wrapping() {
    let mut small = Indices::U32(vec![65_535, 0, 3, 0, 3, 0]);
    compact_indices(&mut small);
    assert!(matches!(&small, Indices::U16(v) if v == &[65_535, 0, 3, 0, 3, 0]));
    compact_indices(&mut small);
    assert_eq!(small.iter().collect::<Vec<_>>(), [65_535, 0, 3, 0, 3, 0]);

    let mut large = Indices::U32(vec![1, 0, 65_536]);
    compact_indices(&mut large);
    assert!(matches!(large, Indices::U32(ref v) if v == &[1, 0, 65_536]));
}

/// Convert an unindexed rock scan into an indexed `Mesh` with smooth shared-vertex
/// MikkTSpace tangents while preserving UV chart cuts and normal splits.
pub(super) fn index_rock_mesh(mut mesh: Mesh) -> Mesh {
    mesh.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
    mesh.merge_duplicate_vertices().expect("unindexed rock scan");
    mesh.generate_tangents().expect("rock UVs");
    compact_indices(mesh.indices_mut().expect("welded rock has indices"));
    mesh
}

/// Exact GPU vertex-buffer + index-buffer byte size of `mesh`.
#[cfg(test)]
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
    assert_eq!(
        matches!(indices, Indices::U16(_)),
        indices.iter().all(|i| u16::try_from(i).is_ok())
    );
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
    /// Index `raw_mesh`, rebuild smooth MikkTSpace tangents, compute and cache its
    /// exact local [`Aabb`] (`mesh.final_aabb`) and register it
    /// once in `Assets<Mesh>`.
    pub(super) fn register(meshes: &mut Assets<Mesh>, raw_mesh: Mesh) -> Self {
        let mut mesh = index_rock_mesh(raw_mesh);
        let aabb = mesh.compute_aabb().expect("rock prototype positions");
        mesh.final_aabb = Some(aabb.into());
        #[cfg(test)]
        let vertex_count = mesh.count_vertices();
        #[cfg(test)]
        let index_count = mesh.indices().map_or(vertex_count, |idx| idx.len());
        #[cfg(test)]
        let gpu_bytes = mesh_gpu_bytes(&mesh);
        let handle = meshes.add(mesh);
        Self {
            handle,
            aabb,
            #[cfg(test)]
            vertex_count,
            #[cfg(test)]
            index_count,
            #[cfg(test)]
            gpu_bytes,
        }
    }
}

/// Spawn a single hardware-instanced stone entity sharing `proto.handle` and
/// `material` with precomputed local [`Aabb`], [`NoAutoAabb`], and
/// [`GlobalTransform`].
///
/// Small non-shadow-casting pebbles and exterior chips (`!cast_shadows`) also
/// receive [`NotShadowCaster`] and [`NoCpuCulling`] so Bevy skips all main-world
/// CPU camera/CSM OBB frustum loops and delegates culling exclusively to GPU
/// `mesh_preprocess.wgsl` without 4× CSM `MeshUniform` expansion. Shadow-casting
/// blocks (`cast_shadows`) keep CPU directional-light visibility (`intersect_near = false`)
/// so off-screen cascade casters are never clipped by cascade near planes.
#[inline]
pub(super) fn spawn_stone_instance<M: Component>(
    commands: &mut Commands,
    proto: &PrototypeMesh,
    material: Handle<StandardMaterial>,
    pose: Transform,
    visibility: Visibility,
    cast_shadows: bool,
    marker: M,
) -> Entity {
    if cast_shadows {
        commands
            .spawn((
                marker,
                Mesh3d(proto.handle.clone()),
                MeshMaterial3d(material),
                pose,
                GlobalTransform::from(pose),
                proto.aabb,
                NoAutoAabb,
                visibility,
            ))
            .id()
    } else {
        commands
            .spawn((
                marker,
                Mesh3d(proto.handle.clone()),
                MeshMaterial3d(material),
                pose,
                GlobalTransform::from(pose),
                proto.aabb,
                NoAutoAabb,
                NotShadowCaster,
                NoCpuCulling,
                visibility,
            ))
            .id()
    }
}
