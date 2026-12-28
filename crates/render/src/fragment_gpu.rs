//! V3-Lite GPU-driven debris fragment instancer, 5-view compute culler, and 200 Hz smooth motion.
//!
//! Pure presentation layer (`docs/13-gpu.md` render mode): reads authoritative
//! `sim_core::burst::Fragment` state without writing back to the simulation.

use crate::gas::{shadows, GasCamera, GasInput, GasSystems, WorldSky};
use crate::geom::MeshBuf;
use bevy::core_pipeline::core_3d::main_opaque_pass_3d;
use bevy::core_pipeline::deferred::node::late_deferred_prepass;
use bevy::core_pipeline::prepass::{
    PreviousViewData, ViewPrepassTextures, MOTION_VECTOR_PREPASS_FORMAT, NORMAL_PREPASS_FORMAT,
};
use bevy::core_pipeline::{Core3d, Core3dSystems};
use bevy::pbr::{
    generate::RenderEnvironmentMap, resources::AtmosphereTextures, ExtractedAtmosphere,
    ExtractedDirectionalLight, GpuLights, LightEntity, LightMeta, ShadowSamplers, ShadowView,
    ViewLightEntities, ViewLightsUniformOffset, ViewShadowBindings,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::texture::FallbackImage;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::ExtractComponentPlugin;
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_resource::binding_types::*;
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::view::{ExtractedView, ViewDepthTexture, ViewTarget};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;
use std::borrow::Cow;
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    Arc,
};

pub const MESHLET_TRIANGLES: usize = 16;
pub const MESHLET_VERTICES: usize = MESHLET_TRIANGLES * 3;
pub const INITIAL_SLOTS_CAPACITY: usize = 65_536;
const INITIAL_ACTIVE_CAPACITY: usize = 4_096;
const INITIAL_MESH_INFOS_CAPACITY: usize = 4_096;
const INITIAL_MESH_VERTICES_CAPACITY: usize = 4_096 * MESHLET_VERTICES;
const INITIAL_PALETTE_CAPACITY: usize = 1_024;
const MAX_VIEWS: usize = 5;

/// Persistent 48-byte GPU fragment slot (`3 x 16 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuFragmentSlot {
    /// `pos_curr.xyz` in world units, `w` = uniform `scale` (`<= 0.0` = free/retired slot).
    pub pos_scale: [f32; 4],
    /// Unit quaternion `[x, y, z, w]`.
    pub rot_curr: [f32; 4],
    /// `[mesh_id, colour_id | (material << 16), active_idx, radius_f32.to_bits()]`.
    pub meta: [u32; 4],
}

impl Default for GpuFragmentSlot {
    fn default() -> Self {
        Self::FREE
    }
}

impl GpuFragmentSlot {
    pub const FREE: Self = Self {
        pos_scale: [0.0, 0.0, 0.0, 0.0],
        rot_curr: [0.0, 0.0, 0.0, 1.0],
        meta: [0, 0, u32::MAX, 0],
    };

    #[inline]
    pub fn is_live(&self) -> bool {
        self.pos_scale[3] > 0.0
    }

    #[inline]
    pub fn mesh_id(&self) -> u32 {
        self.meta[0]
    }

    #[inline]
    pub fn lod0_mesh_id(&self) -> u32 {
        self.meta[0]
    }

    #[inline]
    pub fn colour_id(&self) -> u16 {
        (self.meta[1] & 0xFFFF) as u16
    }

    #[inline]
    pub fn material(&self) -> u16 {
        (self.meta[1] >> 16) as u16
    }

    #[inline]
    pub fn active_idx(&self) -> u32 {
        self.meta[2]
    }

    #[inline]
    pub fn radius(&self) -> f32 {
        f32::from_bits(self.meta[3])
    }

    #[inline]
    pub fn to_words(self) -> [u32; 12] {
        [
            self.pos_scale[0].to_bits(),
            self.pos_scale[1].to_bits(),
            self.pos_scale[2].to_bits(),
            self.pos_scale[3].to_bits(),
            self.rot_curr[0].to_bits(),
            self.rot_curr[1].to_bits(),
            self.rot_curr[2].to_bits(),
            self.rot_curr[3].to_bits(),
            self.meta[0],
            self.meta[1],
            self.meta[2],
            self.meta[3],
        ]
    }
}

/// Compact 32-byte sub-tick interpolation delta for flying or landing fragments (`2 x 16 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuActiveMotion {
    /// `xyz` = `(pos_curr_f64 - pos_prev_f64) as Vec3`; shader evaluates `pos_curr - delta_pos * (1 - alpha)`.
    pub delta_pos: [f32; 4],
    /// Pre-aligned previous unit quaternion (`dot(rot_prev, rot_curr) >= 0.0`).
    pub rot_prev: [f32; 4],
}

impl GpuActiveMotion {
    #[inline]
    pub fn to_raw(self) -> [[f32; 4]; 2] {
        [self.delta_pos, self.rot_prev]
    }
}

/// Expanded 32-byte meshlet vertex (`2 x 16 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuMeshVertex {
    /// `xyz` = local vertex position, `w` = per-shard brightness multiplier (`shade`).
    pub pos_shade: [f32; 4],
    /// `xyz` = local unit normal, `w` = padding.
    pub normal_pad: [f32; 4],
}

impl GpuMeshVertex {
    pub const DEGENERATE: Self = Self {
        pos_shade: [0.0, 0.0, 0.0, 0.0],
        normal_pad: [0.0, 1.0, 0.0, 0.0],
    };

    #[inline]
    pub fn to_raw(self) -> [[f32; 4]; 2] {
        [self.pos_shade, self.normal_pad]
    }
}

/// Exact 12-triangle outward-facing AABB bounding box mesh (`lo..hi`) for `LOD1`.
pub fn aabb_box_to_mesh(lo: [f32; 3], hi: [f32; 3]) -> MeshBuf {
    let mut out = MeshBuf::default();
    out.pos.reserve(24);
    out.nrm.reserve(24);
    out.col.reserve(24);
    out.idx.reserve(36);
    for axis in 0..3 {
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        for positive in [false, true] {
            let mut normal = Vec3::ZERO;
            normal[axis] = if positive { 1.0 } else { -1.0 };
            let fixed = if positive { hi[axis] } else { lo[axis] };
            let corners = [
                (lo[u], lo[v]),
                (hi[u], lo[v]),
                (hi[u], hi[v]),
                (lo[u], hi[v]),
            ]
            .map(|(cu, cv)| {
                let mut p = [0.0f32; 3];
                p[axis] = fixed;
                p[u] = cu;
                p[v] = cv;
                Vec3::from(p)
            });
            let base = out.pos.len() as u32;
            for c in corners {
                out.pos.push(c.to_array());
                out.nrm.push(normal.to_array());
                out.col.push([1.0; 4]);
            }
            if (corners[1] - corners[0])
                .cross(corners[2] - corners[0])
                .dot(normal)
                > 0.0
            {
                out.idx
                    .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
            } else {
                out.idx
                    .extend([base, base + 2, base + 1, base, base + 3, base + 2]);
            }
        }
    }
    out
}

fn shape_aabb(shape: u64, side: u8) -> ([f32; 3], [f32; 3]) {
    let side_i = i32::from(side.clamp(1, 4));
    let centre = sim_core::burst::shape_centre(shape, side_i as u8);
    let centre = [centre.x, centre.y, centre.z].map(|v| v.to_f64_lossy() as f32);
    let mut min_c = [side_i; 3];
    let mut max_c = [0i32; 3];
    let mut any = false;
    for i in 0..side_i.pow(3) {
        if shape & (1u64 << i) != 0 {
            let c = [i % side_i, (i / side_i) % side_i, i / (side_i * side_i)];
            for a in 0..3 {
                min_c[a] = min_c[a].min(c[a]);
                max_c[a] = max_c[a].max(c[a] + 1);
            }
            any = true;
        }
    }
    if !any {
        return ([-0.49; 3], [0.49; 3]);
    }
    let box_lo = std::array::from_fn(|a| min_c[a] as f32 + 0.01 - 0.5 - centre[a]);
    let box_hi = std::array::from_fn(|a| max_c[a] as f32 - 0.01 - 0.5 - centre[a]);
    (box_lo, box_hi)
}

#[inline]
fn quantize_aabb(lo: [f32; 3], hi: [f32; 3]) -> [i16; 6] {
    [
        (lo[0] * 32.0).round() as i16,
        (lo[1] * 32.0).round() as i16,
        (lo[2] * 32.0).round() as i16,
        (hi[0] * 32.0).round() as i16,
        (hi[1] * 32.0).round() as i16,
        (hi[2] * 32.0).round() as i16,
    ]
}

/// Shared meshlet repository holding fixed 48-vertex meshlets (`16` triangles each).
///
/// Strictly append-only (`vertices` and `infos`) so `ExtractResource` and `prepare_fragments`
/// copy and upload only newly registered tail slices (`0` prefix re-copies).
pub struct MegaMesh {
    vertices: Vec<GpuMeshVertex>,
    /// `[lod0_first_meshlet, lod0_meshlet_count, lod0_tri_count, lod1_first_meshlet]` per 32-bit `mesh_id`.
    infos: Vec<[u32; 4]>,
    rubble_ids: [u32; 16],
    rubble_radii: [f32; 16],
    /// Non-cube organic debris variants (`17..=64`):
    /// - `0..8`: conifer foliage tufts (`side=4`, variant `17..=24`)
    /// - `8..16`: wood splinters (`side=4`, variant `25..=32`)
    /// - `16..24`: conifer foliage tufts (`side=1`, variant `33..=40`)
    /// - `24..32`: wood splinters (`side=1`, variant `41..=48`)
    /// - `32..40`: conifer foliage tufts (`side=2`, variant `49..=56`)
    /// - `40..48`: wood splinters (`side=2`, variant `57..=64`)
    organic_ids: [u32; 48],
    organic_radii: [f32; 48],
    /// Deterministic chipped irregular single-voxel debris shard variants (`65..=70`).
    shard_ids: [u32; 6],
    shard_radii: [f32; 6],
    // Solid prisms of equal dimensions share the same local origin.
    clods: HashMap<([u8; 3], u8), (u32, f32)>,
    shapes: HashMap<(u64, u8), (u32, f32)>,
    lod1_boxes: HashMap<[i16; 6], u32>,
}

impl Default for MegaMesh {
    fn default() -> Self {
        Self::new()
    }
}

impl MegaMesh {
    pub fn new() -> Self {
        let mut me = Self {
            vertices: Vec::with_capacity(64 * MESHLET_VERTICES),
            infos: Vec::with_capacity(96),
            rubble_ids: [0; 16],
            rubble_radii: [0.0; 16],
            organic_ids: [0; 48],
            organic_radii: [0.0; 48],
            shard_ids: [0; 6],
            shard_radii: [0.0; 6],
            clods: HashMap::default(),
            shapes: HashMap::default(),
            lod1_boxes: HashMap::default(),
        };
        let (box4_id, box4_r) = me.register_shape_inner(u64::MAX, 4);
        let box4_first_meshlet = me.infos[box4_id as usize][0];
        me.shapes.insert((u64::MAX, 4), (box4_id, box4_r));

        for variant in 0..16u8 {
            let buf = crate::model::rubble_pile_to_mesh(variant, [1.0; 4]);
            let (first_meshlet, meshlet_count, tri_count, radius) = me.append_raw_meshlets(&buf);
            let id = me.push_mesh_info(first_meshlet, meshlet_count, tri_count, box4_first_meshlet);
            me.rubble_ids[variant as usize] = id;
            me.rubble_radii[variant as usize] = radius;
        }
        let single = me.register_shape_inner(1, 1);
        me.shapes.insert((1, 1), single);
        let single_2 = me.register_shape_inner(1, 2);
        me.shapes.insert((1, 2), single_2);
        let lod1_box1 = me.infos[single.0 as usize][0];
        let lod1_box2 = me.infos[single_2.0 as usize][0];
        let specs = [
            (0usize, false, 1.95f32, box4_first_meshlet),
            (8usize, true, 1.95f32, box4_first_meshlet),
            (16usize, false, 0.56f32, lod1_box1),
            (24usize, true, 0.56f32, lod1_box1),
            (32usize, false, 1.05f32, lod1_box2),
            (40usize, true, 1.05f32, lod1_box2),
        ];
        for (base, is_wood, half_extent, lod1_first) in specs {
            for i in 0..8u8 {
                let buf = if is_wood {
                    crate::model::wood_splinter_to_mesh(i, half_extent, [1.0; 4])
                } else {
                    crate::model::foliage_tuft_to_mesh(i, half_extent, [1.0; 4])
                };
                let (first_meshlet, meshlet_count, tri_count, radius) = me.append_raw_meshlets(&buf);
                let id = me.push_mesh_info(first_meshlet, meshlet_count, tri_count, lod1_first);
                me.organic_ids[base + i as usize] = id;
                me.organic_radii[base + i as usize] = radius;
            }
        }
        for i in 0..crate::model::DEBRIS_SHARD_VARIANTS {
            let buf = crate::model::debris_shard_to_mesh(i, [1.0; 4]);
            let (first_meshlet, meshlet_count, tri_count, radius) = me.append_raw_meshlets(&buf);
            let id = me.push_mesh_info(first_meshlet, meshlet_count, tri_count, lod1_box1);
            me.shard_ids[i as usize] = id;
            me.shard_radii[i as usize] = radius;
        }
        me
    }

    fn append_raw_meshlets(&mut self, buf: &MeshBuf) -> (u32, u32, u32, f32) {
        let tri_count = buf.idx.len() / 3;
        let meshlet_count = tri_count.div_ceil(MESHLET_TRIANGLES).max(1);
        assert!(
            meshlet_count <= 127,
            "fragment shape exceeded 7-bit local meshlet budget: {meshlet_count}"
        );
        let first_meshlet = u32::try_from(self.vertices.len() / MESHLET_VERTICES)
            .expect("MegaMesh meshlet index u32 overflow");
        let mut max_r_sq = 0.0f32;
        for tri in buf.idx.chunks_exact(3) {
            for &vi in tri {
                let vi = vi as usize;
                let p = buf.pos[vi];
                max_r_sq = max_r_sq.max(p[0] * p[0] + p[1] * p[1] + p[2] * p[2]);
                let shade = buf.col.get(vi).map_or(1.0, |c| c[0]);
                let n = buf.nrm[vi];
                self.vertices.push(GpuMeshVertex {
                    pos_shade: [p[0], p[1], p[2], shade],
                    normal_pad: [n[0], n[1], n[2], 0.0],
                });
            }
        }
        let target_verts = (first_meshlet as usize + meshlet_count) * MESHLET_VERTICES;
        self.vertices.resize(target_verts, GpuMeshVertex::DEGENERATE);
        (
            first_meshlet,
            meshlet_count as u32,
            tri_count as u32,
            max_r_sq.sqrt(),
        )
    }

    #[inline]
    fn push_mesh_info(
        &mut self,
        first_meshlet: u32,
        meshlet_count: u32,
        tri_count: u32,
        lod1_first_meshlet: u32,
    ) -> u32 {
        let id = u32::try_from(self.infos.len()).expect("MegaMesh u32 overflow");
        self.infos
            .push([first_meshlet, meshlet_count, tri_count, lod1_first_meshlet]);
        id
    }

    fn ensure_lod1_meshlet(&mut self, lo: [f32; 3], hi: [f32; 3]) -> u32 {
        let q_key = quantize_aabb(lo, hi);
        if let Some(&first_meshlet) = self.lod1_boxes.get(&q_key) {
            return first_meshlet;
        }
        let lod1_buf = aabb_box_to_mesh(lo, hi);
        let (first_meshlet, meshlet_count, _, _) = self.append_raw_meshlets(&lod1_buf);
        debug_assert_eq!(meshlet_count, 1);
        self.lod1_boxes.insert(q_key, first_meshlet);
        first_meshlet
    }

    fn register_shape_inner(&mut self, shape: u64, side: u8) -> (u32, f32) {
        let side = side.clamp(1, 4);
        let lod0_buf = if shape == 0 {
            aabb_box_to_mesh([-0.49; 3], [0.49; 3])
        } else {
            crate::model::fragment_to_mesh(shape, side, [1.0; 4])
        };
        let (first_meshlet, meshlet_count, tri_count, radius) = self.append_raw_meshlets(&lod0_buf);
        let lod1_first_meshlet = if lod0_buf.idx.len() == 36 {
            let (lo, hi) = if shape == 0 {
                ([-0.49; 3], [0.49; 3])
            } else {
                shape_aabb(shape, side)
            };
            self.lod1_boxes
                .entry(quantize_aabb(lo, hi))
                .or_insert(first_meshlet);
            first_meshlet
        } else {
            let (lo, hi) = shape_aabb(shape, side);
            self.ensure_lod1_meshlet(lo, hi)
        };
        let id = self.push_mesh_info(first_meshlet, meshlet_count, tri_count, lod1_first_meshlet);
        (id, radius)
    }

    /// Returns `(mesh_id, local_bounding_radius)` for a fragment shape (`LOD1` is embedded in `mesh_infos[mesh_id].w`).
    pub fn ensure_shape(&mut self, shape: u64, side: u8, rubble_variant: u8) -> (u32, f32) {
        if (1..=16).contains(&rubble_variant) {
            let idx = (rubble_variant - 1) as usize;
            return (self.rubble_ids[idx], self.rubble_radii[idx]);
        }
        if (17..=64).contains(&rubble_variant) {
            let idx = (rubble_variant - 17) as usize;
            return (self.organic_ids[idx], self.organic_radii[idx]);
        }
        if (65..=70).contains(&rubble_variant) {
            let idx = (rubble_variant - 65) as usize;
            return (self.shard_ids[idx], self.shard_radii[idx]);
        }
        use crate::model::clod::{clod_span, clod_to_mesh, CLOD_FORMS, FIRST_CLOD};
        if (FIRST_CLOD..FIRST_CLOD + CLOD_FORMS).contains(&rubble_variant) {
            if let Some(span) = clod_span(shape, side) {
                let key = (span, rubble_variant);
                if let Some(&known) = self.clods.get(&key) {
                    return known;
                }
                let buf = clod_to_mesh(span, rubble_variant - FIRST_CLOD, [1.0; 4]);
                let (start, groups, triangles, radius) = self.append_raw_meshlets(&buf);
                let (lo, hi) = shape_aabb(shape, side);
                let fallback = self.ensure_lod1_meshlet(lo, hi);
                let id = self.push_mesh_info(start, groups, triangles, fallback);
                self.clods.insert(key, (id, radius));
                return (id, radius);
            }
        }
        let key = (shape, side.clamp(1, 4));
        if let Some(&entry) = self.shapes.get(&key) {
            return entry;
        }
        let entry = self.register_shape_inner(key.0, key.1);
        self.shapes.insert(key, entry);
        entry
    }

    #[inline]
    pub fn vertices(&self) -> &[GpuMeshVertex] {
        &self.vertices
    }

    #[inline]
    pub fn infos(&self) -> &[[u32; 4]] {
        &self.infos
    }

    #[inline]
    pub fn mesh_vertices(&self, mesh_id: u32) -> &[GpuMeshVertex] {
        let info = self.infos[mesh_id as usize];
        let start = info[0] as usize * MESHLET_VERTICES;
        let len = info[1] as usize * MESHLET_VERTICES;
        &self.vertices[start..start + len]
    }

    #[inline]
    pub fn lod1_vertices(&self, mesh_id: u32) -> &[GpuMeshVertex] {
        let info = self.infos[mesh_id as usize];
        let start = info[3] as usize * MESHLET_VERTICES;
        &self.vertices[start..start + MESHLET_VERTICES]
    }

    #[inline]
    pub fn mesh_triangle_count(&self, mesh_id: u32) -> usize {
        self.infos[mesh_id as usize][2] as usize
    }

    #[inline]
    pub fn lod1_box_count(&self) -> usize {
        self.lod1_boxes.len()
    }
}

/// Deduplicated linear RGB palette with a fourth finish channel. In opaque
/// rendering a zero marks unpainted earth eligible for the shared texture.
pub struct PaletteTable {
    colours: Vec<[f32; 4]>,
    lookup: HashMap<[u32; 4], u16>,
}

impl Default for PaletteTable {
    fn default() -> Self {
        Self::new()
    }
}

impl PaletteTable {
    pub fn new() -> Self {
        let mut lookup = HashMap::default();
        let white = [1.0f32; 4];
        lookup.insert(white.map(f32::to_bits), 0);
        Self {
            colours: vec![white],
            lookup,
        }
    }

    pub fn intern(&mut self, colour: [f32; 4]) -> u16 {
        let key = if self.colours.len() < 48_000 {
            colour.map(f32::to_bits)
        } else {
            // Bounded 4-4-4-2 fallback (`16 * 16 * 16 * 4 = 16,384` buckets max, fitting
            // strictly inside `48,000 + 16,384 = 64,384 <= u16::MAX` even on extreme heatmaps).
            let r = (colour[0].clamp(0.0, 4.0) * 3.75).round() as u32;
            let g = (colour[1].clamp(0.0, 4.0) * 3.75).round() as u32;
            let b = (colour[2].clamp(0.0, 4.0) * 3.75).round() as u32;
            let a = (colour[3].clamp(0.0, 1.0) * 3.0).round() as u32;
            [0x8000_0000 | r, g, b, a]
        };
        if let Some(&id) = self.lookup.get(&key) {
            return id;
        }
        if self.colours.len() > usize::from(u16::MAX) {
            return u16::MAX;
        }
        let id = self.colours.len() as u16;
        self.colours.push(colour);
        self.lookup.insert(key, id);
        id
    }

    #[inline]
    pub fn colours(&self) -> &[[f32; 4]] {
        &self.colours
    }
}

/// Main-world GPU fragment state & pipelined-safe delta journal.
#[derive(Resource)]
pub struct FragmentGpuInput {
    pub uploaded_revision: Arc<AtomicU64>,
    uploaded_active_revision: Arc<AtomicU64>,
    uploaded_infos_len: Arc<AtomicUsize>,
    uploaded_verts_len: Arc<AtomicUsize>,
    uploaded_palette_len: Arc<AtomicUsize>,
    revision: u64,
    full_resync_revision: u64,
    synced_capacity: usize,
    high_water: u32,
    cpu_mirror: Vec<GpuFragmentSlot>,
    /// `(revision, slot_idx, GpuFragmentSlot)` retained while `revision > uploaded_revision.load(Acquire)`.
    patches: Vec<(u64, u32, GpuFragmentSlot)>,
    patch_pos_of_slot: Vec<u32>,
    active_motion: Vec<GpuActiveMotion>,
    active_revision: u64,
    pub mega_mesh: MegaMesh,
    pub palette: PaletteTable,
    pub alpha: f32,
    pub metric_mode: u8,
}

impl Default for FragmentGpuInput {
    fn default() -> Self {
        Self {
            uploaded_revision: Arc::new(AtomicU64::new(0)),
            uploaded_active_revision: Arc::new(AtomicU64::new(0)),
            uploaded_infos_len: Arc::new(AtomicUsize::new(0)),
            uploaded_verts_len: Arc::new(AtomicUsize::new(0)),
            uploaded_palette_len: Arc::new(AtomicUsize::new(0)),
            revision: 1,
            full_resync_revision: 1,
            synced_capacity: INITIAL_SLOTS_CAPACITY,
            high_water: 0,
            cpu_mirror: Vec::new(),
            patches: Vec::new(),
            patch_pos_of_slot: Vec::new(),
            active_motion: Vec::new(),
            active_revision: 1,
            mega_mesh: MegaMesh::new(),
            palette: PaletteTable::new(),
            alpha: 1.0,
            metric_mode: 0,
        }
    }
}

impl FragmentGpuInput {
    /// Drain acknowledged patches (`<= uploaded_revision`) and advance revision for a tick sync.
    pub fn begin_sync(&mut self) {
        let ack = self.uploaded_revision.load(Ordering::Acquire);
        if self.full_resync_revision > ack {
            self.patches.clear();
        } else if !self.patches.is_empty() {
            let mut write = 0usize;
            for read in 0..self.patches.len() {
                let (rev, slot_idx, slot) = self.patches[read];
                if rev > ack {
                    if write != read {
                        self.patches[write] = (rev, slot_idx, slot);
                    }
                    if let Some(pos) = self.patch_pos_of_slot.get_mut(slot_idx as usize) {
                        *pos = write as u32;
                    }
                    write += 1;
                } else if let Some(pos) = self.patch_pos_of_slot.get_mut(slot_idx as usize) {
                    *pos = u32::MAX;
                }
            }
            self.patches.truncate(write);
        }
        self.revision += 1;
    }

    /// Reset all slots on world generation reset, shrinking oversized peak allocations.
    pub fn clear_slots(&mut self) {
        self.begin_sync();
        for &(_, slot_idx, _) in &self.patches {
            if let Some(pos) = self.patch_pos_of_slot.get_mut(slot_idx as usize) {
                *pos = u32::MAX;
            }
        }
        self.patches.clear();
        if self.patches.capacity() > INITIAL_ACTIVE_CAPACITY {
            self.patches.shrink_to(INITIAL_ACTIVE_CAPACITY);
        }
        self.cpu_mirror.clear();
        if self.cpu_mirror.capacity() > INITIAL_SLOTS_CAPACITY {
            self.cpu_mirror.shrink_to(INITIAL_SLOTS_CAPACITY);
        }
        self.patch_pos_of_slot.clear();
        if self.patch_pos_of_slot.capacity() > INITIAL_SLOTS_CAPACITY {
            self.patch_pos_of_slot.shrink_to(INITIAL_SLOTS_CAPACITY);
        }
        self.synced_capacity = INITIAL_SLOTS_CAPACITY;
        self.high_water = 0;
        self.full_resync_revision = self.revision;
        self.active_motion.clear();
        if self.active_motion.capacity() > INITIAL_ACTIVE_CAPACITY {
            self.active_motion.shrink_to(INITIAL_ACTIVE_CAPACITY);
        }
        self.active_revision += 1;
    }

    /// Update one persistent GPU slot, coalescing duplicate per-slot patches across lagging frames.
    pub fn set_slot(&mut self, slot_idx: u32, slot: GpuFragmentSlot) {
        let idx = slot_idx as usize;
        if idx >= self.cpu_mirror.len() {
            let next_len = idx + 1;
            self.cpu_mirror.resize(next_len, GpuFragmentSlot::FREE);
            self.patch_pos_of_slot.resize(next_len, u32::MAX);
        }
        if slot_idx + 1 > self.high_water {
            self.high_water = slot_idx + 1;
            if self.high_water as usize > self.synced_capacity {
                self.synced_capacity = (self.high_water as usize)
                    .max(INITIAL_SLOTS_CAPACITY)
                    .next_power_of_two();
                self.promote_full_resync();
            }
        }
        if self.cpu_mirror[idx] == slot {
            return;
        }
        self.cpu_mirror[idx] = slot;
        let ack = self.uploaded_revision.load(Ordering::Acquire);
        if self.full_resync_revision > ack {
            return;
        }
        let existing = self.patch_pos_of_slot[idx];
        if existing != u32::MAX {
            self.patches[existing as usize] = (self.revision, slot_idx, slot);
            return;
        }
        let pos = self.patches.len() as u32;
        self.patches.push((self.revision, slot_idx, slot));
        self.patch_pos_of_slot[idx] = pos;
        if self.patches.len() > (self.high_water as usize / 2).max(4096) {
            self.promote_full_resync();
        }
    }

    pub fn promote_full_resync(&mut self) {
        for &(_, slot_idx, _) in &self.patches {
            if let Some(pos) = self.patch_pos_of_slot.get_mut(slot_idx as usize) {
                *pos = u32::MAX;
            }
        }
        self.patches.clear();
        self.full_resync_revision = self.revision;
    }

    pub fn set_active_motion(&mut self, mut motion: Vec<GpuActiveMotion>) {
        if self.active_motion == motion {
            return;
        }
        std::mem::swap(&mut self.active_motion, &mut motion);
        self.active_revision += 1;
    }

    pub fn set_active_motion_slice(&mut self, motion: &[GpuActiveMotion]) {
        if self.active_motion.as_slice() == motion {
            return;
        }
        self.active_motion.clear();
        self.active_motion.extend_from_slice(motion);
        self.active_revision += 1;
    }

    #[inline]
    pub fn set_frame_params(&mut self, alpha: f32, metric_mode: u8) {
        self.alpha = alpha;
        self.metric_mode = metric_mode;
    }

    #[inline]
    pub fn high_water(&self) -> u32 {
        self.high_water
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    #[inline]
    pub fn cpu_mirror(&self) -> &[GpuFragmentSlot] {
        &self.cpu_mirror[..self.high_water as usize]
    }

    #[inline]
    pub fn active_motion(&self) -> &[GpuActiveMotion] {
        &self.active_motion
    }

    #[inline]
    pub fn pending_patches(&self) -> &[(u64, u32, GpuFragmentSlot)] {
        &self.patches
    }

    /// Read-only sample of fast-flying GPU debris fragments for continuous VFX smoke/ember
    /// trail emission. Never mutates simulation state or fragment slots.
    pub fn sample_flying_trails(
        &self,
        frame_phase: u32,
        max_emitters: usize,
        min_speed_per_tick: f32,
        out: &mut Vec<FlyingFragmentTrail>,
    ) {
        out.clear();
        let len = (self.high_water as usize).min(self.cpu_mirror.len());
        if len == 0 || max_emitters == 0 || self.active_motion.is_empty() {
            return;
        }
        let min_sq = min_speed_per_tick * min_speed_per_tick;
        let alpha_back = 1.0 - self.alpha.clamp(0.0, 1.0);
        let tps = sim_core::TICKS_PER_SECOND as f32;
        let start = ((frame_phase as usize).wrapping_mul(17)) % len;
        let mut stride = (len / (max_emitters * 8).max(1)).max(1);
        // Ensure `stride` is coprime to `len` so stepping `cursor` visits `len` unique
        // slots without wrapping onto duplicates when `max_probes <= len`.
        while stride < len && usize_gcd(stride, len) != 1 {
            stride += 1;
        }
        if stride >= len {
            stride = 1;
        }
        let max_probes = len.min(max_emitters * 32);
        let mut cursor = start;
        for _ in 0..max_probes {
            if out.len() >= max_emitters {
                break;
            }
            let slot = self.cpu_mirror[cursor];
            if slot.is_live() {
                let active_idx = slot.active_idx() as usize;
                if let Some(motion) = self.active_motion.get(active_idx) {
                    let delta = Vec3::new(
                        motion.delta_pos[0],
                        motion.delta_pos[1],
                        motion.delta_pos[2],
                    );
                    if delta.length_squared() >= min_sq {
                        let curr = Vec3::new(
                            slot.pos_scale[0],
                            slot.pos_scale[1],
                            slot.pos_scale[2],
                        );
                        let pos = curr - delta * alpha_back;
                        out.push(FlyingFragmentTrail {
                            pos,
                            vel: delta * tps,
                            radius: (slot.radius() * slot.pos_scale[3]).max(0.25),
                            material: slot.material(),
                            slot_idx: cursor as u32,
                        });
                    }
                }
            }
            cursor += stride;
            if cursor >= len {
                cursor -= len;
            }
        }
    }
}

/// Read-only flying debris trail emitter descriptor sampled from [`FragmentGpuInput`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlyingFragmentTrail {
    pub pos: Vec3,
    pub vel: Vec3,
    pub radius: f32,
    pub material: u16,
    pub slot_idx: u32,
}

#[inline]
const fn usize_gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

enum ExtractedSlotsUpload {
    None,
    Full {
        capacity: usize,
        words: Vec<[u32; 12]>,
    },
    Patches {
        capacity: usize,
        indices: Vec<u32>,
        words: Vec<[u32; 12]>,
    },
}

struct ExtractedMeshTail {
    start_info: usize,
    infos: Vec<[u32; 4]>,
    start_vert: usize,
    verts: Vec<[[f32; 4]; 2]>,
}

struct ExtractedPaletteTail {
    start_colour: usize,
    colours: Vec<[f32; 4]>,
}

#[derive(Resource)]
struct ExtractedFragmentGpu {
    uploaded_revision: Arc<AtomicU64>,
    uploaded_active_revision: Arc<AtomicU64>,
    uploaded_infos_len: Arc<AtomicUsize>,
    uploaded_verts_len: Arc<AtomicUsize>,
    uploaded_palette_len: Arc<AtomicUsize>,
    revision: u64,
    active_revision: u64,
    high_water: u32,
    alpha: f32,
    metric_mode: u8,
    slots_upload: ExtractedSlotsUpload,
    active_upload: Option<Vec<[[f32; 4]; 2]>>,
    mesh_upload: Option<ExtractedMeshTail>,
    palette_upload: Option<ExtractedPaletteTail>,
}

impl ExtractResource for ExtractedFragmentGpu {
    type Source = FragmentGpuInput;

    fn extract_resource(source: &FragmentGpuInput) -> Self {
        let ack_slots = source.uploaded_revision.load(Ordering::Acquire);
        let slots_upload = if source.revision > ack_slots {
            if source.full_resync_revision > ack_slots {
                let words = source.cpu_mirror[..source.high_water as usize]
                    .iter()
                    .copied()
                    .map(GpuFragmentSlot::to_words)
                    .collect();
                ExtractedSlotsUpload::Full {
                    capacity: source.synced_capacity.max(INITIAL_SLOTS_CAPACITY),
                    words,
                }
            } else {
                let mut indices = Vec::with_capacity(source.patches.len());
                let mut words = Vec::with_capacity(source.patches.len());
                for &(rev, idx, slot) in &source.patches {
                    if rev > ack_slots {
                        indices.push(idx);
                        words.push(slot.to_words());
                    }
                }
                if indices.is_empty() {
                    ExtractedSlotsUpload::None
                } else {
                    ExtractedSlotsUpload::Patches {
                        capacity: source.synced_capacity.max(INITIAL_SLOTS_CAPACITY),
                        indices,
                        words,
                    }
                }
            }
        } else {
            ExtractedSlotsUpload::None
        };

        let ack_active = source.uploaded_active_revision.load(Ordering::Acquire);
        let active_upload = (source.active_revision > ack_active).then(|| {
            source
                .active_motion
                .iter()
                .copied()
                .map(GpuActiveMotion::to_raw)
                .collect()
        });

        let ack_infos = source.uploaded_infos_len.load(Ordering::Acquire);
        let ack_verts = source.uploaded_verts_len.load(Ordering::Acquire);
        let cur_infos = source.mega_mesh.infos.len();
        let cur_verts = source.mega_mesh.vertices.len();
        let mesh_upload = (cur_infos > ack_infos || cur_verts > ack_verts).then(|| {
            let start_info = ack_infos.min(cur_infos);
            let infos = source.mega_mesh.infos[start_info..].to_vec();
            let start_vert = ack_verts.min(cur_verts);
            let verts = source.mega_mesh.vertices[start_vert..]
                .iter()
                .copied()
                .map(GpuMeshVertex::to_raw)
                .collect();
            ExtractedMeshTail {
                start_info,
                infos,
                start_vert,
                verts,
            }
        });

        let ack_pal = source.uploaded_palette_len.load(Ordering::Acquire);
        let cur_pal = source.palette.colours.len();
        let palette_upload = (cur_pal > ack_pal).then(|| {
            let start_colour = ack_pal.min(cur_pal);
            let colours = source.palette.colours[start_colour..].to_vec();
            ExtractedPaletteTail {
                start_colour,
                colours,
            }
        });

        Self {
            uploaded_revision: source.uploaded_revision.clone(),
            uploaded_active_revision: source.uploaded_active_revision.clone(),
            uploaded_infos_len: source.uploaded_infos_len.clone(),
            uploaded_verts_len: source.uploaded_verts_len.clone(),
            uploaded_palette_len: source.uploaded_palette_len.clone(),
            revision: source.revision,
            active_revision: source.active_revision,
            high_water: source.high_water,
            alpha: source.alpha,
            metric_mode: source.metric_mode,
            slots_upload,
            active_upload,
            mesh_upload,
            palette_upload,
        }
    }
}

fn le_u32_bytes(words: &[u32]) -> Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        Cow::Borrowed(bytemuck::cast_slice(words))
    }
    #[cfg(target_endian = "big")]
    {
        Cow::Owned(words.iter().flat_map(|v| v.to_le_bytes()).collect())
    }
}

fn le_slot_bytes(words: &[[u32; 12]]) -> Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        Cow::Borrowed(bytemuck::cast_slice(words))
    }
    #[cfg(target_endian = "big")]
    {
        Cow::Owned(
            words
                .iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
        )
    }
}

fn le_uvec4_bytes(words: &[[u32; 4]]) -> Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        Cow::Borrowed(bytemuck::cast_slice(words))
    }
    #[cfg(target_endian = "big")]
    {
        Cow::Owned(
            words
                .iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
        )
    }
}

fn le_vec4_bytes(vecs: &[[f32; 4]]) -> Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        Cow::Borrowed(bytemuck::cast_slice(vecs))
    }
    #[cfg(target_endian = "big")]
    {
        Cow::Owned(
            vecs.iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
        )
    }
}

fn le_pair_vec4_bytes(pairs: &[[[f32; 4]; 2]]) -> Cow<'_, [u8]> {
    #[cfg(target_endian = "little")]
    {
        Cow::Borrowed(bytemuck::cast_slice(pairs))
    }
    #[cfg(target_endian = "big")]
    {
        Cow::Owned(
            pairs
                .iter()
                .flatten()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect(),
        )
    }
}

const SHADE_HEADER_WGSL: &str = r#"
struct FragmentShadeParams {
    world_from_clip: mat4x4<f32>,
    clip_from_world: mat4x4<f32>,
    camera: vec4<f32>,  // xyz = position, w = vertical projection scale
    viewport: vec4<f32>,
    sun: vec4<f32>,
    sky: vec4<f32>,
    key_rgb: vec4<f32>,
    look: vec4<f32>,
    section: vec4<f32>,
    world_quality: vec4<f32>,
    sky_sh: array<vec4<f32>, 7>,
    scene_sky: WorldSky,
};

@group(0) @binding(0) var<uniform> p: FragmentShadeParams;
"#;

pub(crate) fn shade_shader_source() -> String {
    format!(
        "{SHADE_HEADER_WGSL}\n{}\n{}\n{}\n{}",
        bevy::pbr::SurfaceLighting::shader_source(),
        include_str!("world_irradiance.wgsl"),
        shadows::source(include_str!("mesh_shadows.wgsl")),
        crate::gas::world_shader_source("fragment_shade.wgsl", include_str!("fragment_shade.wgsl"))
    )
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ShaderSlot {
    pos_scale: Vec4,
    rot_curr: Vec4,
    meta: UVec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ShaderMotion {
    delta_pos: Vec4,
    rot_prev: Vec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ShaderMeshVertex {
    pos_shade: Vec4,
    normal_pad: Vec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct ShaderIndirectArgs {
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct FragmentCullUniform {
    main_clip_from_world: Mat4,
    main_planes: [Vec4; 6],
    cascade_clip_from_world: [Mat4; 4],
    cascade_scales: [Vec4; 4],
    params: Vec4,
    section: Vec4,
    counts: UVec4,
}

#[derive(Clone, Copy, Default, ShaderType)]
struct FragmentViewUniform {
    clip_from_world: Mat4,
    unjittered_clip_from_world: Mat4,
    prev_clip_from_world: Mat4,
    params: Vec4,
    section: Vec4,
}

#[derive(Clone, Copy, ShaderType)]
struct FragmentShadeParams {
    world_from_clip: Mat4,
    clip_from_world: Mat4,
    camera: Vec4,
    viewport: Vec4,
    sun: Vec4,
    sky: Vec4,
    key_rgb: Vec4,
    look: Vec4,
    section: Vec4,
    world_quality: Vec4,
    sky_sh: [Vec4; 7],
    scene_sky: WorldSky,
}

struct FragmentShadeSpecializer;

#[derive(Clone, Copy, PartialEq, Eq, Hash, SpecializerKey)]
struct ShadeKey {
    format: TextureFormat,
}

impl Specializer<RenderPipeline> for FragmentShadeSpecializer {
    type Key = ShadeKey;
    fn specialize(
        &self,
        key: ShadeKey,
        d: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<ShadeKey>, BevyError> {
        d.fragment_mut()?.set_target(
            0,
            ColorTargetState {
                format: key.format,
                blend: None,
                write_mask: ColorWrites::ALL,
            },
        );
        Ok(key)
    }
}

#[derive(Resource)]
struct FragmentShaders {
    upload: Handle<Shader>,
    cull: Handle<Shader>,
    prepass: Handle<Shader>,
    shade: Handle<Shader>,
}

#[derive(Component, Clone, Copy)]
struct FragmentViewDraw {
    shade_pipeline: CachedRenderPipelineId,
    cull_offset: u32,
    shade_offset: u32,
    prepass_offset: u32,
    cascade_count: u32,
    cascade_offsets: [u32; 4],
    sun_light_entity: Option<Entity>,
    base_array_layer: u32,
}

#[derive(Resource)]
struct FragmentGpuPipeline {
    upload_layout: BindGroupLayoutDescriptor,
    cull_layout: BindGroupLayoutDescriptor,
    geom_layout: BindGroupLayoutDescriptor,
    shade_layout: BindGroupLayoutDescriptor,
    scatter_pipeline: CachedComputePipelineId,
    cull_pipeline: CachedComputePipelineId,
    clamp_pipeline: CachedComputePipelineId,
    prepass_pipeline: CachedRenderPipelineId,
    prepass_motion_pipeline: CachedRenderPipelineId,
    shadow_pipeline: CachedRenderPipelineId,
    shade_variants: Variants<RenderPipeline, FragmentShadeSpecializer>,

    slots_buf: Buffer,
    slots_capacity: usize,
    active_motion_buf: Buffer,
    active_capacity: usize,
    mesh_infos_buf: Buffer,
    mesh_infos_capacity: usize,
    mesh_vertices_buf: Buffer,
    mesh_vertices_capacity: usize,
    palette_buf: Buffer,
    palette_capacity: usize,
    indirect_buf: Buffer,
    indirect_init_buf: Buffer,
    visible_meshlets_buf: Buffer,
    slice_capacity: u32,
    patch_indices_buf: Buffer,
    patch_indices_capacity: usize,
    patch_values_buf: Buffer,
    patch_values_capacity: usize,

    cull_uniforms: DynamicUniformBuffer<FragmentCullUniform>,
    view_uniforms: DynamicUniformBuffer<FragmentViewUniform>,
    shade_uniforms: DynamicUniformBuffer<FragmentShadeParams>,
    cached_upload_group: Option<([BufferId; 3], BindGroup)>,
    cached_cull_group: Option<([BufferId; 6], BindGroup)>,
    cached_geom_group: Option<([BufferId; 6], BindGroup)>,
    sky_filter: Sampler,
    cached_shade_group: std::sync::Mutex<Option<([BufferId; 8], [TextureViewId; 8], [SamplerId; 2], BindGroup)>>,

    slots_revision: u64,
    active_revision: u64,
    prev_active_revision: u64,
    prev_alpha: f32,
    gpu_infos_len: usize,
    gpu_verts_len: usize,
    gpu_palette_len: usize,
    high_water: u32,
}

pub struct FragmentGpuPlugin;

impl Plugin for FragmentGpuPlugin {
    fn build(&self, app: &mut App) {
        let mut shaders = app.world_mut().resource_mut::<Assets<Shader>>();
        let upload = shaders.add(Shader::from_wgsl(
            include_str!("fragment_upload.wgsl"),
            "render/src/fragment_upload.wgsl",
        ));
        let cull = shaders.add(Shader::from_wgsl(
            include_str!("fragment_cull.wgsl"),
            "render/src/fragment_cull.wgsl",
        ));
        let prepass = shaders.add(Shader::from_wgsl(
            include_str!("fragment_prepass.wgsl"),
            "render/src/fragment_prepass.wgsl",
        ));
        let shade = shaders.add(Shader::from_wgsl(
            shade_shader_source(),
            "render/src/fragment_shade.wgsl",
        ));

        app.init_resource::<FragmentGpuInput>()
            .add_plugins(ExtractResourcePlugin::<ExtractedFragmentGpu>::default());
        if !app.is_plugin_added::<ExtractComponentPlugin<GasCamera>>() {
            app.add_plugins(ExtractComponentPlugin::<GasCamera>::default());
        }

        let Some(r) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        r.insert_resource(FragmentShaders {
            upload,
            cull,
            prepass,
            shade,
        })
        .add_systems(RenderStartup, init_fragment_gpu)
        .add_systems(
            Render,
            prepare_fragments.in_set(RenderSystems::PrepareBindGroups),
        )
        .add_systems(
            Core3d,
            fragments_cull_and_prepass
                .in_set(Core3dSystems::Prepass)
                .after(late_deferred_prepass)
                .before(GasSystems::TerrainPrepass),
        )
        .add_systems(
            Core3d,
            fragments_shadow
                .in_set(Core3dSystems::MainPass)
                .before(GasSystems::ShadeTerrain)
                .before(main_opaque_pass_3d),
        )
        .add_systems(
            Core3d,
            fragments_shade
                .in_set(Core3dSystems::MainPass)
                // Bevy's private render_sky runs after opaque. Write debris
                // against prepass depth before both, just like terrain.
                .after(GasSystems::CastTerrain)
                .before(main_opaque_pass_3d),
        );
    }
}

fn make_indirect_init_words(slice_capacity: u32) -> [u32; MAX_VIEWS * 4] {
    let mut words = [0u32; MAX_VIEWS * 4];
    for v in 0..MAX_VIEWS {
        words[v * 4] = MESHLET_VERTICES as u32;
        words[v * 4 + 1] = 0;
        words[v * 4 + 2] = 0;
        words[v * 4 + 3] = (v as u32).saturating_mul(slice_capacity);
    }
    words
}

fn slice_capacity_for_slots(slots_capacity: usize) -> u32 {
    ((slots_capacity * 3).clamp(196_608, 2_097_152)) as u32
}

fn fragment_shade_layout() -> BindGroupLayoutDescriptor {
    let sky_sample = TextureSampleType::Float { filterable: true };
    BindGroupLayoutDescriptor::new(
        "fragment shade",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX,
            (
                (
                    0,
                    uniform_buffer::<FragmentShadeParams>(true)
                        .visibility(ShaderStages::VERTEX_FRAGMENT),
                ),
                (1, storage_buffer_read_only::<Vec<ShaderSlot>>(false)),
                (2, storage_buffer_read_only::<Vec<ShaderMotion>>(false)),
                (3, storage_buffer_read_only::<Vec<UVec4>>(false)),
                (4, storage_buffer_read_only::<Vec<ShaderMeshVertex>>(false)),
                (5, storage_buffer_read_only::<Vec<Vec4>>(false)),
                (6, storage_buffer_read_only::<Vec<u32>>(false)),
                (
                    9,
                    texture_2d_array(TextureSampleType::Depth).visibility(ShaderStages::FRAGMENT),
                ),
                (
                    10,
                    sampler(SamplerBindingType::Comparison).visibility(ShaderStages::FRAGMENT),
                ),
                (
                    11,
                    uniform_buffer::<GpuLights>(true).visibility(ShaderStages::FRAGMENT),
                ),
                (
                    16,
                    texture_2d(TextureSampleType::Float { filterable: false })
                        .visibility(ShaderStages::FRAGMENT),
                ),
                (
                    24,
                    texture_2d_array(sky_sample).visibility(ShaderStages::FRAGMENT),
                ),
                (
                    28,
                    sampler(SamplerBindingType::Filtering).visibility(ShaderStages::FRAGMENT),
                ),
                (35, texture_2d(sky_sample).visibility(ShaderStages::FRAGMENT)),
                (
                    36,
                    texture_cube(sky_sample).visibility(ShaderStages::FRAGMENT),
                ),
                (
                    37,
                    sampler(SamplerBindingType::Filtering).visibility(ShaderStages::FRAGMENT),
                ),
                (
                    39,
                    texture_2d_array(TextureSampleType::Float { filterable: false })
                        .visibility(ShaderStages::FRAGMENT),
                ),
                (40, texture_2d(sky_sample).visibility(ShaderStages::FRAGMENT)),
                (50, texture_cube(sky_sample).visibility(ShaderStages::FRAGMENT)),
            ),
        ),
    )
}

fn init_fragment_gpu(
    mut commands: Commands,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    shaders: Res<FragmentShaders>,
) {
    let upload_layout = BindGroupLayoutDescriptor::new(
        "fragment scatter upload",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                storage_buffer_read_only::<Vec<u32>>(false),
                storage_buffer_read_only::<Vec<ShaderSlot>>(false),
                storage_buffer::<Vec<ShaderSlot>>(false),
            ),
        ),
    );
    let scatter_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("fragment scatter upload".into()),
        layout: vec![upload_layout.clone()],
        shader: shaders.upload.clone(),
        entry_point: Some("scatter_patches".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let cull_layout = BindGroupLayoutDescriptor::new(
        "fragment 5-view cull",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::COMPUTE,
            (
                uniform_buffer::<FragmentCullUniform>(true),
                storage_buffer_read_only::<Vec<ShaderSlot>>(false),
                storage_buffer_read_only::<Vec<ShaderMotion>>(false),
                storage_buffer_read_only::<Vec<UVec4>>(false),
                storage_buffer::<Vec<ShaderIndirectArgs>>(false),
                storage_buffer::<Vec<u32>>(false),
            ),
        ),
    );
    let cull_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("fragment 5-view cull".into()),
        layout: vec![cull_layout.clone()],
        shader: shaders.cull.clone(),
        entry_point: Some("cull_fragments".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });
    let clamp_pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor {
        label: Some("fragment clamp indirect".into()),
        layout: vec![cull_layout.clone()],
        shader: shaders.cull.clone(),
        entry_point: Some("clamp_indirect".into()),
        zero_initialize_workgroup_memory: true,
        ..default()
    });

    let geom_layout = BindGroupLayoutDescriptor::new(
        "fragment prepass and shadow",
        &BindGroupLayoutEntries::with_indices(
            ShaderStages::VERTEX,
            (
                (
                    0,
                    uniform_buffer::<FragmentViewUniform>(true)
                        .visibility(ShaderStages::VERTEX_FRAGMENT),
                ),
                (1, storage_buffer_read_only::<Vec<ShaderSlot>>(false)),
                (2, storage_buffer_read_only::<Vec<ShaderMotion>>(false)),
                (3, storage_buffer_read_only::<Vec<UVec4>>(false)),
                (4, storage_buffer_read_only::<Vec<ShaderMeshVertex>>(false)),
                (5, storage_buffer_read_only::<Vec<u32>>(false)),
            ),
        ),
    );
    let prepass_desc = RenderPipelineDescriptor {
        label: Some("fragment depth and normal prepass".into()),
        layout: vec![geom_layout.clone()],
        vertex: VertexState {
            shader: shaders.prepass.clone(),
            entry_point: Some("vs_prepass".into()),
            buffers: vec![],
            ..default()
        },
        fragment: Some(FragmentState {
            shader: shaders.prepass.clone(),
            entry_point: Some("fs_prepass".into()),
            targets: vec![Some(ColorTargetState {
                format: NORMAL_PREPASS_FORMAT,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        primitive: PrimitiveState {
            cull_mode: Some(Face::Back),
            ..default()
        },
        depth_stencil: Some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::GreaterEqual),
            stencil: default(),
            bias: default(),
        }),
        ..default()
    };
    let prepass_pipeline = cache.queue_render_pipeline(prepass_desc.clone());
    let mut prepass_motion_desc = prepass_desc;
    prepass_motion_desc.label = Some("fragment depth normal and motion prepass".into());
    if let Some(fs) = prepass_motion_desc.fragment.as_mut() {
        fs.entry_point = Some("fs_prepass_motion".into());
        fs.targets.push(Some(ColorTargetState {
            format: MOTION_VECTOR_PREPASS_FORMAT,
            blend: None,
            write_mask: ColorWrites::RED | ColorWrites::GREEN,
        }));
    }
    let prepass_motion_pipeline = cache.queue_render_pipeline(prepass_motion_desc);
    let shadow_pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("fragment directional shadow".into()),
        layout: vec![geom_layout.clone()],
        vertex: VertexState {
            shader: shaders.prepass.clone(),
            entry_point: Some("vs_shadow".into()),
            buffers: vec![],
            ..default()
        },
        fragment: None,
        primitive: PrimitiveState {
            cull_mode: Some(Face::Back),
            ..default()
        },
        depth_stencil: Some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::GreaterEqual),
            stencil: default(),
            bias: DepthBiasState {
                constant: -2,
                slope_scale: -1.2,
                clamp: 0.0,
            },
        }),
        ..default()
    });

    let shade_layout = fragment_shade_layout();
    let shade_desc = RenderPipelineDescriptor {
        label: Some("fragment zero-overdraw shade".into()),
        layout: vec![shade_layout.clone()],
        vertex: VertexState {
            shader: shaders.shade.clone(),
            entry_point: Some("vs_shade".into()),
            buffers: vec![],
            ..default()
        },
        fragment: Some(FragmentState {
            shader: shaders.shade.clone(),
            entry_point: Some("fs_shade".into()),
            targets: vec![Some(ColorTargetState {
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        primitive: PrimitiveState {
            cull_mode: Some(Face::Back),
            ..default()
        },
        depth_stencil: Some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(CompareFunction::GreaterEqual),
            stencil: default(),
            bias: default(),
        }),
        ..default()
    };

    let slots_capacity = INITIAL_SLOTS_CAPACITY;
    let slots_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment gpu slots"),
        size: (slots_capacity * 48) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let active_capacity = INITIAL_ACTIVE_CAPACITY;
    let active_motion_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment active motion"),
        size: (active_capacity * 32) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mesh_infos_capacity = INITIAL_MESH_INFOS_CAPACITY;
    let mesh_infos_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment mesh infos"),
        size: (mesh_infos_capacity * 16) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mesh_vertices_capacity = INITIAL_MESH_VERTICES_CAPACITY;
    let mesh_vertices_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment mega mesh vertices"),
        size: (mesh_vertices_capacity * 32) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let palette_capacity = INITIAL_PALETTE_CAPACITY;
    let palette_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment palette"),
        size: (palette_capacity * 16) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });

    let slice_capacity = slice_capacity_for_slots(slots_capacity);
    let indirect_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment draw indirect args"),
        size: (MAX_VIEWS * 16) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::INDIRECT | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let indirect_init_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment indirect init template"),
        size: (MAX_VIEWS * 16) as u64,
        usage: BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let init_words = make_indirect_init_words(slice_capacity);
    queue.write_buffer(&indirect_init_buf, 0, le_u32_bytes(&init_words).as_ref());

    let visible_meshlets_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment visible meshlets"),
        size: u64::from(slice_capacity) * MAX_VIEWS as u64 * 4,
        usage: BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let patch_indices_capacity = 4_096usize;
    let patch_indices_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment patch indices"),
        size: (patch_indices_capacity * 4) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let patch_values_capacity = 4_096usize;
    let patch_values_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment patch values"),
        size: (patch_values_capacity * 48) as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    commands.insert_resource(FragmentGpuPipeline {
        upload_layout,
        cull_layout,
        geom_layout,
        shade_layout,
        scatter_pipeline,
        cull_pipeline,
        clamp_pipeline,
        prepass_pipeline,
        prepass_motion_pipeline,
        shadow_pipeline,
        shade_variants: Variants::new(FragmentShadeSpecializer, shade_desc),
        slots_buf,
        slots_capacity,
        active_motion_buf,
        active_capacity,
        mesh_infos_buf,
        mesh_infos_capacity,
        mesh_vertices_buf,
        mesh_vertices_capacity,
        palette_buf,
        palette_capacity,
        indirect_buf,
        indirect_init_buf,
        visible_meshlets_buf,
        slice_capacity,
        patch_indices_buf,
        patch_indices_capacity,
        patch_values_buf,
        patch_values_capacity,
        cull_uniforms: DynamicUniformBuffer::default(),
        view_uniforms: DynamicUniformBuffer::default(),
        shade_uniforms: DynamicUniformBuffer::default(),
        cached_upload_group: None,
        cached_cull_group: None,
        cached_geom_group: None,
        sky_filter: WorldSky::sampler(&device),
        cached_shade_group: std::sync::Mutex::new(None),
        slots_revision: 0,
        active_revision: 0,
        prev_active_revision: 0,
        prev_alpha: 1.0,
        gpu_infos_len: 0,
        gpu_verts_len: 0,
        gpu_palette_len: 0,
        high_water: 0,
    });
}

fn extract_frustum_planes(clip_from_world: Mat4) -> [Vec4; 6] {
    let r0 = clip_from_world.row(0);
    let r1 = clip_from_world.row(1);
    let r2 = clip_from_world.row(2);
    let r3 = clip_from_world.row(3);
    let norm = |p: Vec4| -> Vec4 {
        let len = p.truncate().length();
        if len > 1e-8 {
            p / len
        } else {
            Vec4::new(0.0, 0.0, 0.0, 1.0)
        }
    };
    [
        norm(r3 + r0), // left: w + x >= 0
        norm(r3 - r0), // right: w - x >= 0
        norm(r3 + r1), // bottom: w + y >= 0
        norm(r3 - r1), // top: w - y >= 0
        norm(r3 - r2), // reverse-Z near: w - z >= 0
        norm(r2),      // reverse-Z far: z >= 0
    ]
}

fn resize_visibility_buffers(
    pipeline: &mut FragmentGpuPipeline,
    device: &RenderDevice,
    queue: &RenderQueue,
    slots_capacity: usize,
) {
    let wanted = slice_capacity_for_slots(slots_capacity);
    if wanted == pipeline.slice_capacity {
        return;
    }
    pipeline.slice_capacity = wanted;
    pipeline.visible_meshlets_buf = device.create_buffer(&BufferDescriptor {
        label: Some("fragment visible meshlets"),
        size: u64::from(wanted) * MAX_VIEWS as u64 * 4,
        usage: BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let init_words = make_indirect_init_words(wanted);
    queue.write_buffer(
        &pipeline.indirect_init_buf,
        0,
        le_u32_bytes(&init_words).as_ref(),
    );
}

pub(crate) fn compute_prev_alpha_eff(
    prev_active_revision: u64,
    active_revision: u64,
    prev_alpha: f32,
    curr_alpha: f32,
) -> f32 {
    let curr = curr_alpha.clamp(0.0, 1.0);
    let prev = prev_alpha.clamp(0.0, 1.0);
    if prev_active_revision == 0 {
        curr
    } else if prev_active_revision == active_revision {
        prev
    } else if active_revision == prev_active_revision.wrapping_add(1) {
        // Preserve prior frame's remaining `(1.0 - prev_alpha)` travel before the tick
        // boundary so linear position extrapolation keeps full velocity `(curr + 1 - prev) * delta_pos`.
        prev - 1.0
    } else {
        0.0
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_fragments(
    mut commands: Commands,
    mut pipeline: ResMut<FragmentGpuPipeline>,
    input: Res<ExtractedFragmentGpu>,
    gas: Option<Res<GasInput>>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    cache: Res<PipelineCache>,
    views: Query<(
        Entity,
        &ExtractedView,
        Option<&PreviousViewData>,
        Option<&ViewLightEntities>,
        Option<&bevy::render::camera::TemporalJitter>,
        &ExtractedCamera,
        Option<&ExtractedAtmosphere>,
        Option<&AtmosphereTextures>,
        Option<&RenderEnvironmentMap>,
    ), With<GasCamera>>,
    dir_lights: Query<(Entity, &ExtractedDirectionalLight)>,
    light_entities: Query<&LightEntity>,
) -> Result<(), BevyError> {
    // 1. Append-only tail upload for MegaMesh (`0` full-buffer re-uploads).
    if let Some(tail) = &input.mesh_upload {
        let end_info = tail.start_info + tail.infos.len();
        let end_vert = tail.start_vert + tail.verts.len();
        let need_infos = !tail.infos.is_empty() && end_info > pipeline.gpu_infos_len;
        let need_verts = !tail.verts.is_empty() && end_vert > pipeline.gpu_verts_len;
        if need_infos || need_verts {
            let mut grow_enc: Option<CommandEncoder> = None;
            if need_infos && end_info > pipeline.mesh_infos_capacity {
                let prefix_bytes = (tail.start_info.min(pipeline.gpu_infos_len) * 16) as u64;
                pipeline.mesh_infos_capacity =
                    end_info.next_power_of_two().max(INITIAL_MESH_INFOS_CAPACITY);
                let new_buf = device.create_buffer(&BufferDescriptor {
                    label: Some("fragment mesh infos"),
                    size: (pipeline.mesh_infos_capacity * 16) as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let old_buf = std::mem::replace(&mut pipeline.mesh_infos_buf, new_buf);
                if prefix_bytes > 0 {
                    let enc = grow_enc.get_or_insert_with(|| {
                        device.create_command_encoder(&CommandEncoderDescriptor {
                            label: Some("fragment mega mesh grow copy"),
                        })
                    });
                    enc.copy_buffer_to_buffer(
                        &old_buf,
                        0,
                        &pipeline.mesh_infos_buf,
                        0,
                        prefix_bytes,
                    );
                }
            }
            if need_verts && end_vert > pipeline.mesh_vertices_capacity {
                let prefix_bytes = (tail.start_vert.min(pipeline.gpu_verts_len) * 32) as u64;
                pipeline.mesh_vertices_capacity = end_vert
                    .next_power_of_two()
                    .max(INITIAL_MESH_VERTICES_CAPACITY);
                let new_buf = device.create_buffer(&BufferDescriptor {
                    label: Some("fragment mega mesh vertices"),
                    size: (pipeline.mesh_vertices_capacity * 32) as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let old_buf = std::mem::replace(&mut pipeline.mesh_vertices_buf, new_buf);
                if prefix_bytes > 0 {
                    let enc = grow_enc.get_or_insert_with(|| {
                        device.create_command_encoder(&CommandEncoderDescriptor {
                            label: Some("fragment mega mesh grow copy"),
                        })
                    });
                    enc.copy_buffer_to_buffer(
                        &old_buf,
                        0,
                        &pipeline.mesh_vertices_buf,
                        0,
                        prefix_bytes,
                    );
                }
            }
            if let Some(enc) = grow_enc {
                queue.submit([enc.finish()]);
            }
            if need_infos {
                queue.write_buffer(
                    &pipeline.mesh_infos_buf,
                    (tail.start_info * 16) as u64,
                    le_uvec4_bytes(&tail.infos).as_ref(),
                );
                pipeline.gpu_infos_len = end_info;
                input.uploaded_infos_len.store(end_info, Ordering::Release);
            }
            if need_verts {
                queue.write_buffer(
                    &pipeline.mesh_vertices_buf,
                    (tail.start_vert * 32) as u64,
                    le_pair_vec4_bytes(&tail.verts).as_ref(),
                );
                pipeline.gpu_verts_len = end_vert;
                input.uploaded_verts_len.store(end_vert, Ordering::Release);
            }
        }
    }

    // 2. Append-only tail upload for Palette.
    if let Some(tail) = &input.palette_upload {
        let end_pal = tail.start_colour + tail.colours.len();
        if !tail.colours.is_empty() && end_pal > pipeline.gpu_palette_len {
            if end_pal > pipeline.palette_capacity {
                let prefix_bytes = (tail.start_colour.min(pipeline.gpu_palette_len) * 16) as u64;
                pipeline.palette_capacity =
                    end_pal.next_power_of_two().max(INITIAL_PALETTE_CAPACITY);
                let new_buf = device.create_buffer(&BufferDescriptor {
                    label: Some("fragment palette"),
                    size: (pipeline.palette_capacity * 16) as u64,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let old_buf = std::mem::replace(&mut pipeline.palette_buf, new_buf);
                if prefix_bytes > 0 {
                    let mut enc = device.create_command_encoder(&CommandEncoderDescriptor {
                        label: Some("fragment palette grow copy"),
                    });
                    enc.copy_buffer_to_buffer(&old_buf, 0, &pipeline.palette_buf, 0, prefix_bytes);
                    queue.submit([enc.finish()]);
                }
            }
            queue.write_buffer(
                &pipeline.palette_buf,
                (tail.start_colour * 16) as u64,
                le_vec4_bytes(&tail.colours).as_ref(),
            );
            pipeline.gpu_palette_len = end_pal;
            input.uploaded_palette_len.store(end_pal, Ordering::Release);
        }
    }

    // Gate Steps 3–4 + `high_water` atomically when `scatter_pipeline` is still compiling
    // and a large patch batch (>2048) must wait, preventing `active_motion_buf`, `slots_buf`,
    // and `high_water` from desynchronizing or dropping a grow copy.
    let slots_can_apply = if pipeline.slots_revision != input.revision {
        match &input.slots_upload {
            ExtractedSlotsUpload::Patches { indices, .. } => {
                cache.get_compute_pipeline(pipeline.scatter_pipeline).is_some()
                    || indices.len() <= 2048
            }
            _ => true,
        }
    } else {
        true
    };

    if slots_can_apply {
        // 3. Upload ActiveMotion if changed.
        if pipeline.active_revision != input.active_revision {
            if let Some(active) = &input.active_upload {
                let want_active_cap = active.len().next_power_of_two().max(INITIAL_ACTIVE_CAPACITY);
                if want_active_cap > pipeline.active_capacity
                    || (active.is_empty() && pipeline.active_capacity > INITIAL_ACTIVE_CAPACITY)
                {
                    pipeline.active_capacity = want_active_cap;
                    pipeline.active_motion_buf = device.create_buffer(&BufferDescriptor {
                        label: Some("fragment active motion"),
                        size: (pipeline.active_capacity * 32) as u64,
                        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                }
                if !active.is_empty() {
                    queue.write_buffer(
                        &pipeline.active_motion_buf,
                        0,
                        le_pair_vec4_bytes(active).as_ref(),
                    );
                }
                pipeline.active_revision = input.active_revision;
                input
                    .uploaded_active_revision
                    .store(input.active_revision, Ordering::Release);
            }
        }

        // 4. Upload Slots (full resync on resize/reset, or delta scatter compute pass).
        if pipeline.slots_revision != input.revision {
            match &input.slots_upload {
                ExtractedSlotsUpload::None => {
                    pipeline.slots_revision = input.revision;
                    input
                        .uploaded_revision
                        .store(input.revision, Ordering::Release);
                }
                ExtractedSlotsUpload::Full { capacity, words } => {
                    let want_cap = (*capacity)
                        .max(words.len())
                        .max(INITIAL_SLOTS_CAPACITY)
                        .next_power_of_two();
                    let shrink_reset =
                        words.is_empty() && want_cap == INITIAL_SLOTS_CAPACITY && pipeline.slots_capacity > INITIAL_SLOTS_CAPACITY;
                    if want_cap > pipeline.slots_capacity || shrink_reset {
                        pipeline.slots_capacity = want_cap;
                        pipeline.slots_buf = device.create_buffer(&BufferDescriptor {
                            label: Some("fragment gpu slots"),
                            size: (want_cap * 48) as u64,
                            usage: BufferUsages::STORAGE
                                | BufferUsages::COPY_DST
                                | BufferUsages::COPY_SRC,
                            mapped_at_creation: false,
                        });
                        pipeline.cached_upload_group = None;
                        resize_visibility_buffers(&mut pipeline, &device, &queue, want_cap);
                    }
                    if !words.is_empty() {
                        queue.write_buffer(
                            &pipeline.slots_buf,
                            0,
                            le_slot_bytes(words).as_ref(),
                        );
                    }
                    pipeline.slots_revision = input.revision;
                    input
                        .uploaded_revision
                        .store(input.revision, Ordering::Release);
                }
                ExtractedSlotsUpload::Patches {
                    capacity,
                    indices,
                    words,
                } => {
                    let want_cap = (*capacity)
                        .max(input.high_water as usize)
                        .max(INITIAL_SLOTS_CAPACITY)
                        .next_power_of_two();
                    if want_cap > pipeline.slots_capacity {
                        let old_bytes = (pipeline.slots_capacity * 48) as u64;
                        let new_buf = device.create_buffer(&BufferDescriptor {
                            label: Some("fragment gpu slots"),
                            size: (want_cap * 48) as u64,
                            usage: BufferUsages::STORAGE
                                | BufferUsages::COPY_DST
                                | BufferUsages::COPY_SRC,
                            mapped_at_creation: false,
                        });
                        let old_buf = std::mem::replace(&mut pipeline.slots_buf, new_buf);
                        pipeline.slots_capacity = want_cap;
                        pipeline.cached_upload_group = None;
                        resize_visibility_buffers(&mut pipeline, &device, &queue, want_cap);
                        let mut enc = device.create_command_encoder(&CommandEncoderDescriptor {
                            label: Some("fragment slots grow copy"),
                        });
                        enc.copy_buffer_to_buffer(
                            &old_buf,
                            0,
                            &pipeline.slots_buf,
                            0,
                            old_bytes,
                        );
                        queue.submit([enc.finish()]);
                    }

                    if let Some(scatter) = cache.get_compute_pipeline(pipeline.scatter_pipeline) {
                        let need_idx_words = indices.len().saturating_add(1).max(2);
                        if need_idx_words > pipeline.patch_indices_capacity {
                            let next_cap = need_idx_words.next_power_of_two().max(4_096);
                            pipeline.patch_indices_buf = device.create_buffer(&BufferDescriptor {
                                label: Some("fragment patch indices"),
                                size: (next_cap * 4) as u64,
                                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            });
                            pipeline.patch_indices_capacity = next_cap;
                        }
                        let need_val_slots = words.len().max(1);
                        if need_val_slots > pipeline.patch_values_capacity {
                            let next_cap = need_val_slots.next_power_of_two().max(4_096);
                            pipeline.patch_values_buf = device.create_buffer(&BufferDescriptor {
                                label: Some("fragment patch values"),
                                size: (next_cap * 48) as u64,
                                usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            });
                            pipeline.patch_values_capacity = next_cap;
                        }
                        let count_word = (indices.len() as u32).to_le_bytes();
                        let idx_bytes = le_u32_bytes(indices);
                        let slot_bytes = le_slot_bytes(words);
                        queue.write_buffer(&pipeline.patch_indices_buf, 0, &count_word);
                        if !idx_bytes.is_empty() {
                            queue.write_buffer(&pipeline.patch_indices_buf, 4, idx_bytes.as_ref());
                        }
                        if !slot_bytes.is_empty() {
                            queue.write_buffer(&pipeline.patch_values_buf, 0, slot_bytes.as_ref());
                        }

                        let upload_ids = [
                            pipeline.patch_indices_buf.id(),
                            pipeline.patch_values_buf.id(),
                            pipeline.slots_buf.id(),
                        ];
                        if pipeline
                            .cached_upload_group
                            .as_ref()
                            .is_none_or(|(ids, _)| *ids != upload_ids)
                        {
                            let bg = device.create_bind_group(
                                "fragment scatter upload",
                                &cache.get_bind_group_layout(&pipeline.upload_layout),
                                &BindGroupEntries::sequential((
                                    pipeline.patch_indices_buf.as_entire_binding(),
                                    pipeline.patch_values_buf.as_entire_binding(),
                                    pipeline.slots_buf.as_entire_binding(),
                                )),
                            );
                            pipeline.cached_upload_group = Some((upload_ids, bg));
                        }
                        let (_, group) = pipeline.cached_upload_group.as_ref().expect("upload bg");
                        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
                            label: Some("fragment scatter upload"),
                        });
                        {
                            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                                label: Some("fragment scatter upload"),
                                timestamp_writes: None,
                            });
                            pass.set_pipeline(scatter);
                            pass.set_bind_group(0, group, &[]);
                            let groups = (indices.len() as u32).div_ceil(64);
                            if groups > 0 {
                                pass.dispatch_workgroups(
                                    groups.min(65535),
                                    groups.div_ceil(65535).max(1),
                                    1,
                                );
                            }
                        }
                        queue.submit([encoder.finish()]);
                    } else {
                        debug_assert!(indices.len() <= 2048);
                        for (&dst, slot_words) in indices.iter().zip(words) {
                            queue.write_buffer(
                                &pipeline.slots_buf,
                                u64::from(dst) * 48,
                                le_u32_bytes(slot_words).as_ref(),
                            );
                        }
                    }
                    pipeline.slots_revision = input.revision;
                    input
                        .uploaded_revision
                        .store(input.revision, Ordering::Release);
                }
            }
        }
        pipeline.high_water = input.high_water;
    }

    // 5. Prepare per-view Cull, Prepass, Shadow, and Shade dynamic uniforms + pipeline specialization.
    pipeline.cull_uniforms.clear();
    pipeline.view_uniforms.clear();
    pipeline.shade_uniforms.clear();

    let gas_params = gas.as_ref().map(|g| &g.params);
    let sun_vec = gas_params.map_or(Vec4::new(-0.55, 0.6, -0.55, 1.8), |p| p.sun);
    let sun_dir = sun_vec.truncate().normalize_or_zero();
    let sky_vec = gas_params.map_or(Vec4::new(0.075, 0.105, 0.145, 0.00065), |p| p.sky);
    let section_vec = gas_params.map_or(Vec4::ZERO, |p| p.section);
    let units_per_metre = 1000.0 / f32::from(voxel::unit::WORLD_MM);
    let min_far_cascade_radius = 0.30 * units_per_metre;
    // A single 100 mm cube has an 87 mm bounding radius. Ignore its
    // detached shadow even on paused frames without interpolation data.
    let chip_radius = 0.095 * units_per_metre;

    let prev_alpha_eff = compute_prev_alpha_eff(
        pipeline.prev_active_revision,
        input.active_revision,
        pipeline.prev_alpha,
        input.alpha,
    );

    for (
        view_entity,
        view,
        prev_view,
        maybe_view_lights,
        jitter,
        camera,
        atmosphere,
        luts,
        environment,
    ) in &views
    {
        let sampled = crate::gas::temporal::sampled_projection(view, jitter);
        let world_from_clip = view.world_from_view.to_matrix() * sampled.inverse();
        let clip_from_world = if jitter.is_some() {
            world_from_clip.inverse()
        } else {
            view.clip_from_world.unwrap_or_else(|| world_from_clip.inverse())
        };
        let view_from_world = view.world_from_view.to_matrix().inverse();
        let unjittered_clip_from_world = view.clip_from_view * view_from_world;
        let prev_clip_from_world = prev_view.map_or(unjittered_clip_from_world, |prev| {
            if prev.view_from_world == view_from_world && prev.clip_from_view == view.clip_from_view {
                unjittered_clip_from_world
            } else {
                prev.clip_from_world
            }
        });
        let is_ortho = if view.clip_from_view.w_axis.w.abs() > 0.5 {
            1.0
        } else {
            0.0
        };
        let viewport_h = view.viewport.w.max(1) as f32;
        let proj_px_scale = 0.5 * viewport_h * view.clip_from_view.y_axis.y.abs();

        // Match the sun directional light (shadow-enabled directional light matching sun_dir).
        let mut chosen_sun: Option<(Entity, &ExtractedDirectionalLight, u32)> = None;
        let mut dir_base_layer = 0u32;
        for (l_entity, d_light) in &dir_lights {
            if !d_light.shadow_maps_enabled {
                continue;
            }
            let count = d_light
                .cascades
                .get(&view_entity)
                .map_or(0, |c| c.len().min(4) as u32);
            let light_to_sun = Vec3::from(d_light.transform.back());
            if chosen_sun.is_none()
                && count > 0
                && (sun_dir.length_squared() < 0.1 || light_to_sun.dot(sun_dir) > 0.95)
            {
                chosen_sun = Some((l_entity, d_light, dir_base_layer));
            }
            dir_base_layer += count;
        }
        if chosen_sun.is_none() {
            let mut base = 0u32;
            for (l_entity, d_light) in &dir_lights {
                if !d_light.shadow_maps_enabled {
                    continue;
                }
                let count = d_light
                    .cascades
                    .get(&view_entity)
                    .map_or(0, |c| c.len().min(4) as u32);
                if count > 0 {
                    chosen_sun = Some((l_entity, d_light, base));
                    break;
                }
                base += count;
            }
        }
        // Also verify base layer index against ViewLightEntities ordering when available.
        if let (Some((sun_e, _, ref mut base_layer)), Some(v_lights)) =
            (&mut chosen_sun, maybe_view_lights)
        {
            let mut idx = 0u32;
            for &vl in &v_lights.lights {
                if let Ok(LightEntity::Directional {
                    light_entity,
                    cascade_index,
                }) = light_entities.get(vl)
                {
                    if *light_entity == *sun_e && *cascade_index == 0 {
                        *base_layer = idx;
                        break;
                    }
                    idx += 1;
                }
            }
        }

        let mut cascade_mats = [Mat4::IDENTITY; 4];
        let mut cascade_scales = [Vec4::ZERO; 4];
        let mut cascade_count = 0u32;
        let mut sun_light_entity = None;
        let mut base_array_layer = 0u32;

        if let Some((sun_e, d_light, base_layer)) = chosen_sun {
            sun_light_entity = Some(sun_e);
            base_array_layer = base_layer;
            if let Some(cascades) = d_light.cascades.get(&view_entity) {
                cascade_count = cascades.len().min(4) as u32;
                for (i, c) in cascades.iter().take(4).enumerate() {
                    cascade_mats[i] = c.clip_from_world;
                    let sx = c.clip_from_world.row(0).truncate().length();
                    let sy = c.clip_from_world.row(1).truncate().length();
                    let sz = c.clip_from_world.row(2).truncate().length();
                    cascade_scales[i] = Vec4::new(sx, sy, sz, c.texel_size);
                }
            }
        }

        let slice_capacity = pipeline.slice_capacity;
        let high_water = pipeline.high_water;
        let cull_offset = pipeline.cull_uniforms.push(&FragmentCullUniform {
            main_clip_from_world: clip_from_world,
            main_planes: extract_frustum_planes(clip_from_world),
            cascade_clip_from_world: cascade_mats,
            cascade_scales,
            params: Vec4::new(
                input.alpha,
                proj_px_scale,
                min_far_cascade_radius,
                chip_radius,
            ),
            section: section_vec,
            counts: UVec4::new(
                high_water,
                cascade_count,
                slice_capacity,
                0,
            ),
        });

        let prepass_offset = pipeline.view_uniforms.push(&FragmentViewUniform {
            clip_from_world,
            unjittered_clip_from_world,
            prev_clip_from_world,
            params: Vec4::new(input.alpha, prev_alpha_eff, 0.0, 0.0),
            section: section_vec,
        });

        let mut cascade_offsets = [0u32; 4];
        for i in 0..4 {
            cascade_offsets[i] = pipeline.view_uniforms.push(&FragmentViewUniform {
                clip_from_world: cascade_mats[i],
                unjittered_clip_from_world: cascade_mats[i],
                prev_clip_from_world: cascade_mats[i],
                params: Vec4::new(input.alpha, input.alpha, 1.0, 0.0),
                section: Vec4::ZERO,
            });
        }

        let shade_params = FragmentShadeParams {
            world_from_clip,
            clip_from_world,
            camera: view.world_from_view.translation().extend(sampled.y_axis.y),
            viewport: view.viewport.as_vec4(),
            sun: sun_vec,
            sky: sky_vec,
            key_rgb: gas_params.map_or(Vec4::ONE, |p| p.key_rgb),
            look: Vec4::new(
                gas_params.map_or(1.0, |p| p.look.x),
                f32::from(input.metric_mode),
                input.alpha,
                is_ortho,
            ),
            section: section_vec,
            world_quality: gas_params.map_or(Vec4::ZERO, |p| p.world_quality),
            sky_sh: gas_params.map_or([Vec4::ZERO; 7], |p| p.sky_sh),
            scene_sky: {
                let sky = WorldSky::from_view(
                    camera.exposure,
                    atmosphere.filter(|_| luts.is_some()),
                    environment,
                );
                gas_params.map_or(sky, |p| sky.with_cloud_pivot(p))
            },
        };
        let shade_offset = pipeline.shade_uniforms.push(&shade_params);

        let shade_pipeline = pipeline.shade_variants.specialize(
            &cache,
            ShadeKey {
                format: view.target_format,
            },
        )?;

        commands.entity(view_entity).insert(FragmentViewDraw {
            shade_pipeline,
            cull_offset,
            shade_offset,
            prepass_offset,
            cascade_count,
            cascade_offsets,
            sun_light_entity,
            base_array_layer,
        });
    }

    pipeline.prev_alpha = input.alpha;
    pipeline.prev_active_revision = input.active_revision;

    pipeline.cull_uniforms.write_buffer(&device, &queue);
    pipeline.view_uniforms.write_buffer(&device, &queue);
    pipeline.shade_uniforms.write_buffer(&device, &queue);

    if let (Some(cull_buf), Some(cull_binding)) = (
        pipeline.cull_uniforms.buffer(),
        pipeline.cull_uniforms.binding(),
    ) {
        let key = [
            cull_buf.id(),
            pipeline.slots_buf.id(),
            pipeline.active_motion_buf.id(),
            pipeline.mesh_infos_buf.id(),
            pipeline.indirect_buf.id(),
            pipeline.visible_meshlets_buf.id(),
        ];
        if pipeline
            .cached_cull_group
            .as_ref()
            .is_none_or(|(old_key, _)| *old_key != key)
        {
            let group = device.create_bind_group(
                "fragment 5-view cull",
                &cache.get_bind_group_layout(&pipeline.cull_layout),
                &BindGroupEntries::sequential((
                    cull_binding,
                    pipeline.slots_buf.as_entire_binding(),
                    pipeline.active_motion_buf.as_entire_binding(),
                    pipeline.mesh_infos_buf.as_entire_binding(),
                    pipeline.indirect_buf.as_entire_binding(),
                    pipeline.visible_meshlets_buf.as_entire_binding(),
                )),
            );
            pipeline.cached_cull_group = Some((key, group));
        }
    }

    if let (Some(view_buf), Some(view_binding)) = (
        pipeline.view_uniforms.buffer(),
        pipeline.view_uniforms.binding(),
    ) {
        let key = [
            view_buf.id(),
            pipeline.slots_buf.id(),
            pipeline.active_motion_buf.id(),
            pipeline.mesh_infos_buf.id(),
            pipeline.mesh_vertices_buf.id(),
            pipeline.visible_meshlets_buf.id(),
        ];
        if pipeline
            .cached_geom_group
            .as_ref()
            .is_none_or(|(old_key, _)| *old_key != key)
        {
            let group = device.create_bind_group(
                "fragment prepass and shadow",
                &cache.get_bind_group_layout(&pipeline.geom_layout),
                &BindGroupEntries::sequential((
                    view_binding,
                    pipeline.slots_buf.as_entire_binding(),
                    pipeline.active_motion_buf.as_entire_binding(),
                    pipeline.mesh_infos_buf.as_entire_binding(),
                    pipeline.mesh_vertices_buf.as_entire_binding(),
                    pipeline.visible_meshlets_buf.as_entire_binding(),
                )),
            );
            pipeline.cached_geom_group = Some((key, group));
        }
    }

    Ok(())
}

/// Pass 1: 5-view compute cull + main camera Depth/Normal prepass before `terrain_prepass`.
fn fragments_cull_and_prepass(
    view: ViewQuery<
        (&ViewDepthTexture, &ViewPrepassTextures, &FragmentViewDraw),
        With<GasCamera>,
    >,
    pipeline: Res<FragmentGpuPipeline>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    if pipeline.high_water == 0 {
        return;
    }
    let (depth, prepass, draw_info) = view.into_inner();
    let (
        Some(cull_pipe),
        Some(clamp_pipe),
        Some(prepass_pipe),
        Some(normals),
        Some((_, cull_group)),
        Some((_, geom_group)),
    ) = (
        cache.get_compute_pipeline(pipeline.cull_pipeline),
        cache.get_compute_pipeline(pipeline.clamp_pipeline),
        cache.get_render_pipeline(pipeline.prepass_pipeline),
        prepass.normal.as_ref(),
        pipeline.cached_cull_group.as_ref(),
        pipeline.cached_geom_group.as_ref(),
    )
    else {
        return;
    };

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();

    let cull_span = diagnostics.time_span(ctx.command_encoder(), "fragments-cull");
    ctx.command_encoder().copy_buffer_to_buffer(
        &pipeline.indirect_init_buf,
        0,
        &pipeline.indirect_buf,
        0,
        (MAX_VIEWS * 16) as u64,
    );
    {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("fragment 5-view cull"),
                timestamp_writes: None,
            });
        pass.set_pipeline(cull_pipe);
        pass.set_bind_group(0, cull_group, &[draw_info.cull_offset]);
        let groups = pipeline.high_water.div_ceil(64);
        pass.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535).max(1), 1);
    }
    {
        let mut pass = ctx
            .command_encoder()
            .begin_compute_pass(&ComputePassDescriptor {
                label: Some("fragment clamp indirect"),
                timestamp_writes: None,
            });
        pass.set_pipeline(clamp_pipe);
        pass.set_bind_group(0, cull_group, &[draw_info.cull_offset]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    cull_span.end(ctx.command_encoder());

    let prepass_span = diagnostics.time_span(ctx.command_encoder(), "fragments-prepass");
    {
        let motion_view = prepass
            .motion_vectors
            .as_ref()
            .map(|t| &t.texture.default_view);
        let motion_pipe = motion_view
            .and_then(|_| cache.get_render_pipeline(pipeline.prepass_motion_pipeline));
        let active_pipe = motion_pipe.unwrap_or(prepass_pipe);
        fn make_att(view: &TextureView) -> RenderPassColorAttachment<'_> {
            RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            }
        }
        let color_attachments_two = [
            Some(make_att(&normals.texture.default_view)),
            motion_view.map(make_att),
        ];
        let color_attachments_one = [Some(make_att(&normals.texture.default_view))];
        let color_attachments: &[Option<RenderPassColorAttachment>] = if motion_pipe.is_some() {
            &color_attachments_two
        } else {
            &color_attachments_one
        };
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("fragment depth and normals"),
                color_attachments,
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: depth.view(),
                    depth_ops: Some(Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(active_pipe);
        pass.set_bind_group(0, geom_group, &[draw_info.prepass_offset]);
        pass.draw_indirect(&pipeline.indirect_buf, 0);
    }
    prepass_span.end(ctx.command_encoder());
}

/// Pass 2: Directional shadow cascade depth rendering before `shade_terrain` & `main_opaque_pass_3d`.
fn fragments_shadow(
    view: ViewQuery<
        (&ViewShadowBindings, Option<&ViewLightEntities>, &FragmentViewDraw),
        With<GasCamera>,
    >,
    shadow_views: Query<(&ShadowView, &LightEntity)>,
    pipeline: Res<FragmentGpuPipeline>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    if pipeline.high_water == 0 {
        return;
    }
    let (shadows, maybe_view_lights, draw_info) = view.into_inner();
    if draw_info.cascade_count == 0 {
        return;
    }
    let (Some(shadow_pipe), Some((_, geom_group))) = (
        cache.get_render_pipeline(pipeline.shadow_pipeline),
        pipeline.cached_geom_group.as_ref(),
    ) else {
        return;
    };

    let mut matched_views: [Option<&ShadowView>; 4] = [None; 4];
    if let (Some(sun_e), Some(v_lights)) = (draw_info.sun_light_entity, maybe_view_lights) {
        for &vl in &v_lights.lights {
            if let Ok((sv, LightEntity::Directional { light_entity, cascade_index })) =
                shadow_views.get(vl)
            {
                if *light_entity == sun_e && *cascade_index < 4 {
                    matched_views[*cascade_index] = Some(sv);
                }
            }
        }
    }

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "fragments-shadow");

    for c in 0..(draw_info.cascade_count.min(4) as usize) {
        let indirect_offset = ((1 + c) * 16) as u64;
        if let Some(sv) = matched_views[c] {
            let depth_attachment = sv.depth_attachment.get_attachment(StoreOp::Store);
            let mut pass = ctx
                .command_encoder()
                .begin_render_pass(&RenderPassDescriptor {
                    label: Some("fragment shadow cascade"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(depth_attachment),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            pass.set_pipeline(shadow_pipe);
            pass.set_bind_group(0, geom_group, &[draw_info.cascade_offsets[c]]);
            pass.draw_indirect(&pipeline.indirect_buf, indirect_offset);
        } else {
            let layer_view = shadows
                .directional_light_depth_texture
                .create_view(&TextureViewDescriptor {
                    label: Some("fragment shadow cascade fallback view"),
                    format: None,
                    dimension: Some(TextureViewDimension::D2),
                    usage: None,
                    aspect: TextureAspect::DepthOnly,
                    base_mip_level: 0,
                    mip_level_count: None,
                    base_array_layer: draw_info.base_array_layer + c as u32,
                    array_layer_count: Some(1),
                });
            let mut pass = ctx
                .command_encoder()
                .begin_render_pass(&RenderPassDescriptor {
                    label: Some("fragment shadow cascade"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: &layer_view,
                        depth_ops: Some(Operations {
                            // Preserve Bevy casters even if view matching failed.
                            load: LoadOp::Load,
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            pass.set_pipeline(shadow_pipe);
            pass.set_bind_group(0, geom_group, &[draw_info.cascade_offsets[c]]);
            pass.draw_indirect(&pipeline.indirect_buf, indirect_offset);
        }
    }
    span.end(ctx.command_encoder());
}

/// Pass 3: Zero-overdraw opaque colour shading pass before `main_opaque_pass_3d`.
fn fragments_shade(
    view: ViewQuery<
        (
            &ViewTarget,
            &ViewDepthTexture,
            &ViewShadowBindings,
            &ViewLightsUniformOffset,
            &FragmentViewDraw,
            Option<&AtmosphereTextures>,
            Option<&RenderEnvironmentMap>,
            Option<&crate::gas::hiz::ViewPrelightAo>,
            Option<&bevy::pbr::SurfaceLighting>,
        ),
        With<GasCamera>,
    >,
    pipeline: Res<FragmentGpuPipeline>,
    cache: Res<PipelineCache>,
    lights: Res<LightMeta>,
    samplers: Res<ShadowSamplers>,
    fallback: Res<FallbackImage>,
    pbr: Option<Res<crate::gas::terrain_pbr::TerrainPbrGpu>>,
    clouds: Option<Res<crate::gas::clouds::Deck>>,
    mut ctx: RenderContext,
) {
    if pipeline.high_water == 0 {
        return;
    }
    let (target, depth, shadows, lights_offset, draw_info, luts, environment, prelight_ao, surface) =
        view.into_inner();
    let (
        Some(shade_pipe),
        Some(shade_buf),
        Some(shade_binding),
        Some(lights_buf),
        Some(lights_binding),
    ) = (
        cache.get_render_pipeline(draw_info.shade_pipeline),
        pipeline.shade_uniforms.buffer(),
        pipeline.shade_uniforms.binding(),
        lights.view_gpu_lights.buffer(),
        lights.view_gpu_lights.binding(),
    )
    else {
        return;
    };

    let buf_key = [
        shade_buf.id(),
        pipeline.slots_buf.id(),
        pipeline.active_motion_buf.id(),
        pipeline.mesh_infos_buf.id(),
        pipeline.mesh_vertices_buf.id(),
        pipeline.palette_buf.id(),
        pipeline.visible_meshlets_buf.id(),
        lights_buf.id(),
    ];
    let transmission = luts.map_or(&fallback.d2.texture_view, |v| &v.transmittance_lut.default_view);
    let irradiance = environment.map_or(&fallback.cube.texture_view, |v| &v.diffuse_map.texture_view);
    let radiance = environment.map_or(&fallback.cube.texture_view, |v| &v.specular_map.texture_view);
    // Standalone fragment viewers may omit GasPlugin and the shared PBR pack.
    // The fallback has one layer, so the shader keeps the original palette.
    let colour = pbr.as_ref().map_or(&fallback.d2_array.texture_view, |v| &v.albedo_h_view);
    let tiling = pbr.as_ref().map_or(&pipeline.sky_filter, |v| &v.sampler);
    let solar = clouds.as_ref().map_or(&fallback.d2.texture_view, |deck| &deck.0);
    let prelight_ao_view = prelight_ao
        .filter(|ao| ao.prelight_ao_valid)
        .map_or(&fallback.d2.texture_view, |ao| &ao.prelight_ao_view);
    // GasSystems::ShadeTerrain resolves the field before CastTerrain.
    // The single-layer fallback cannot accidentally expose a previous view.
    let incident = surface.map_or(&fallback.d2_array.texture_view, |field| &field.0);
    let tex_id = [
        shadows.directional_light_depth_texture_view.id(),
        prelight_ao_view.id(),
        transmission.id(),
        irradiance.id(),
        colour.id(),
        incident.id(),
        solar.id(),
        radiance.id(),
    ];
    let samp_id = [samplers.directional_light_comparison_sampler.id(), tiling.id()];

    let group = {
        let mut guard = pipeline
            .cached_shade_group
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, _, hit)) = guard.as_ref().filter(|(bufs, tex, sampler, _)| {
            *bufs == buf_key && *tex == tex_id && *sampler == samp_id
        }) {
            hit.clone()
        } else {
            let bg = ctx.render_device().create_bind_group(
                "fragment shade",
                &cache.get_bind_group_layout(&pipeline.shade_layout),
                &BindGroupEntries::with_indices((
                    (0, shade_binding),
                    (1, pipeline.slots_buf.as_entire_binding()),
                    (2, pipeline.active_motion_buf.as_entire_binding()),
                    (3, pipeline.mesh_infos_buf.as_entire_binding()),
                    (4, pipeline.mesh_vertices_buf.as_entire_binding()),
                    (5, pipeline.palette_buf.as_entire_binding()),
                    (6, pipeline.visible_meshlets_buf.as_entire_binding()),
                    (9, &shadows.directional_light_depth_texture_view),
                    (10, &samplers.directional_light_comparison_sampler),
                    (11, lights_binding),
                    (16, prelight_ao_view),
                    (24, colour),
                    (28, tiling),
                    (35, transmission),
                    (36, irradiance),
                    (37, &pipeline.sky_filter),
                    (39, incident),
                    (40, solar),
                    (50, radiance),
                )),
            );
            *guard = Some((buf_key, tex_id, samp_id, bg.clone()));
            bg
        }
    };

    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(ctx.command_encoder(), "fragments-shade");
    {
        let mut pass = ctx
            .command_encoder()
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("fragment zero-overdraw shade"),
                color_attachments: &[Some(target.get_color_attachment())],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: depth.view(),
                    depth_ops: Some(Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(shade_pipe);
        pass.set_bind_group(0, &group, &[draw_info.shade_offset, lights_offset.offset]);
        pass.draw_indirect(&pipeline.indirect_buf, 0);
    }
    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::shader::{ShaderCache, ValidateShader};

    #[test]
    fn gpu_struct_layouts_match_wgsl_strides() {
        assert_eq!(std::mem::size_of::<GpuFragmentSlot>(), 48);
        assert_eq!(std::mem::size_of::<[u32; 12]>(), 48);
        assert_eq!(std::mem::size_of::<GpuActiveMotion>(), 32);
        assert_eq!(std::mem::size_of::<[[f32; 4]; 2]>(), 32);
        assert_eq!(std::mem::size_of::<GpuMeshVertex>(), 32);
        assert_eq!(ShaderSlot::min_size().get(), 48);
        assert_eq!(ShaderMotion::min_size().get(), 32);
        assert_eq!(ShaderMeshVertex::min_size().get(), 32);
        assert_eq!(ShaderIndirectArgs::min_size().get(), 16);
        assert_eq!(FragmentViewUniform::min_size().get(), 224);
    }

    #[test]
    fn fragment_shade_layout_respects_stage_binding_budgets_and_binds_prelight_ao() {
        let layout = fragment_shade_layout();
        let sampled_textures = layout
            .entries
            .iter()
            .filter(|e| matches!(e.ty, BindingType::Texture { .. }))
            .count();
        let storage_buffers = layout
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.ty,
                    BindingType::Buffer {
                        ty: BufferBindingType::Storage { .. },
                        ..
                    }
                )
            })
            .count();
        assert_eq!(sampled_textures, 8, "fragment_shade sampled textures");
        let probe = layout.entries.iter().find(|e| e.binding == 50).unwrap();
        assert!(matches!(
            probe.ty,
            BindingType::Texture {
                view_dimension: TextureViewDimension::Cube,
                sample_type: TextureSampleType::Float { filterable: true },
                multisampled: false,
            }
        ));
        let incident = layout.entries.iter().find(|e| e.binding == 39).unwrap();
        assert_eq!(incident.visibility, ShaderStages::FRAGMENT);
        assert!(matches!(
            incident.ty,
            BindingType::Texture {
                view_dimension: TextureViewDimension::D2Array,
                sample_type: TextureSampleType::Float { filterable: false },
                multisampled: false,
            }
        ));
        assert!(sampled_textures <= 16);
        assert_eq!(storage_buffers, 6, "fragment_shade storage buffers");
        assert!(storage_buffers <= 8);
        assert!(
            layout.entries.iter().any(|e| e.binding == 16),
            "prelight_ao_contact binding 16 must be present in fragment_shade"
        );
    }

    #[test]
    fn debris_and_armor_share_the_receiver_without_relighting_emission() {
        let combined = shade_shader_source();
        assert_eq!(combined.matches("fn local_incident(").count(), 1);
        let source = bevy::pbr::SurfaceLighting::shader_source();
        assert!(combined.contains(source));
        assert!(source.contains("textureNumLayers(field)<4u"));
        assert!(source.contains("marker.x != -1."));
        let shade = include_str!("fragment_shade.wgsl");
        let (before, after) = shade.split_once("let incident = local_incident(").unwrap();
        assert!(before.contains("if metric_mode > 0u"));
        assert!(after.contains("p.world_from_clip, clip_w, p.camera.w, 1.)"));
        assert!(after.contains("min(visibility,incident.sun)"));
        assert!(after.contains("ambient * incident.sky + incident.bounce"));
        assert!(after.contains("env_sky * (1.-saturate(glossy.w)) + glossy.rgb"));
        let (_, emission) = after.split_once("lit += molten_blackbody(").unwrap();
        assert!(!emission.contains("incident."));
        let pre = include_str!("fragment_prepass.wgsl");
        assert_eq!(pre.matches("vec3<f32>(0.5), in.band)").count(), 2);
        assert!(pre.contains("m == 3u || m == 9u || m == 10u"));
        // Strength 0 always returns the old receiver. For a fully matched
        // sample only the reflected fraction replaces the probe, once.
        for weight in [0_f32, 0.3, 0.95, 1.] {
            for cover in [0_f32, 0.25, 0.5, 1.] {
                let probe = Vec3::new(0.44, 0.73, 1.4);
                let radiance = Vec3::new(4.2, 0.6, 0.21);
                let premul = radiance * cover;
                let lit = probe * (1. - weight * cover) + weight * premul;
                assert!((lit - probe.lerp(radiance, weight * cover)).length() < 1e-6);
            }
        }
    }

    #[test]
    fn prev_alpha_rollover_preserves_full_frame_velocity_without_clamping_position() {
        // Initial frame: zero false motion.
        assert_eq!(compute_prev_alpha_eff(0, 1, 1.0, 0.25), 0.25);
        // Intra-tick frame at 60 FPS / 20 Hz sim: delta_alpha = 0.58 - 0.25 = 0.33.
        let intra = compute_prev_alpha_eff(5, 5, 0.25, 0.58);
        assert!((0.58 - intra - 0.33).abs() < 1e-6);
        // Sim-tick rollover: prev_alpha = 0.91 -> curr_alpha = 0.24 => travel = 0.24 + 0.09 = 0.33.
        let rollover = compute_prev_alpha_eff(5, 6, 0.91, 0.24);
        assert!((rollover - (-0.09)).abs() < 1e-6);
        assert!(
            ((0.24 - rollover) - 0.33).abs() < 1e-6,
            "rollover must preserve full (alpha + 1 - prev_alpha) travel, got {}",
            0.24 - rollover
        );
        // Multi-tick jump / clear+respawn: does not extrapolate across unrelated ticks.
        assert_eq!(compute_prev_alpha_eff(5, 7, 0.91, 0.24), 0.0);
    }

    #[test]
    fn all_fragment_wgsl_shaders_are_self_contained_and_validate_cleanly_in_naga() {
        let sources = [
            ("fragment_upload.wgsl", include_str!("fragment_upload.wgsl").to_string()),
            ("fragment_cull.wgsl", include_str!("fragment_cull.wgsl").to_string()),
            ("fragment_prepass.wgsl", include_str!("fragment_prepass.wgsl").to_string()),
            ("fragment_shade.wgsl", shade_shader_source()),
        ];

        let mut cache = ShaderCache::<(), ()>::new(
            (),
            WgpuFeatures::empty(),
            DownlevelFlags::all(),
            |_, _, _| Ok(()),
        );

        let prepass_src = include_str!("fragment_prepass.wgsl");
        assert!(!prepass_src.contains('%'), "fragment_prepass.wgsl must not use %");
        assert!(
            prepass_src.contains("fn fs_prepass_motion")
                && prepass_src.contains("prev_clip_from_world")
                && prepass_src.contains("unjittered_clip_from_world")
                && prepass_src.contains("let prev_rot_t = clamp(prev_alpha, 0.0, 1.0);"),
            "fragment_prepass.wgsl must output debris motion vectors with clamped rotation mix"
        );
        let shade_src = include_str!("fragment_shade.wgsl");
        assert!(!shade_src.contains("pow(n_dot_h, 18.0)"), "legacy Phong removed");
        assert!(shade_src.contains("d_ggx") && shade_src.contains("vis_ggx"));
        assert!(shade_src.contains("molten_blackbody("));
        assert!(
            shade_src.contains("prelight_ao_contact")
                && shade_src.contains("oct_decode_bent(")
                && !shade_src.contains("gtao_multibounce(")
                && !shade_src.contains("lagarde_spec_occ(")
                && !shade_src.contains("* contact_sun"),
            "fragment_shade.wgsl must use prelight_ao_contact for bent-normal IBL without duplicating occlusion.wgsl darkening"
        );
        assert!(!shade_src.contains('%'), "fragment_shade.wgsl must not use %");
        assert!(
            shade_src.contains("let n_dot_v = clamp(dot(normal, view_dir), 0.001, 1.0);"),
            "n_dot_v must clamp both ends so pow(1.0 - n_dot_v, 5.0) cannot produce NaN"
        );
        assert!(
            shade_src.contains("let ridge0 = max(1.0 - abs(n0 * 2.0 - 1.0), 0.0);")
                && shade_src.contains("let ridge1 = max(1.0 - abs(n1 * 2.0 - 1.0), 0.0);"),
            "molten_blackbody ridge bases must clamp non-negative before pow()"
        );

        for (i, (name, src)) in sources.iter().enumerate() {
            assert!(!src.contains("#import"), "{name} contains forbidden #import");
            assert!(!src.contains("#ifdef"), "{name} contains forbidden #ifdef");
            assert!(!src.contains("#ifndef"), "{name} contains forbidden #ifndef");
            assert!(!src.contains('$'), "{name} contains unsubstituted placeholder");

            let id = AssetId::<Shader>::Uuid {
                uuid: bevy::asset::uuid::Uuid::from_u128(0x7280_0000_u128 + i as u128),
            };
            let mut shader = Shader::from_wgsl(src.clone(), *name);
            shader.validate_shader = ValidateShader::Enabled;
            cache.set_shader(id, shader);
            cache
                .get(i, id, &[])
                .unwrap_or_else(|err| panic!("{name} failed naga validation: {err:?}"));
        }
    }

    #[test]
    fn mega_mesh_packs_heterogeneous_shapes_into_48_vertex_meshlets_and_valid_lod1_boxes() {
        let mut mega = MegaMesh::new();
        assert_eq!(mega.vertices().len() % MESHLET_VERTICES, 0);

        for variant in 1..=16u8 {
            let (mesh_id, r) = mega.ensure_shape(u64::MAX, 4, variant);
            assert_eq!(mega.mesh_triangle_count(mesh_id), 44);
            assert_eq!(mega.mesh_vertices(mesh_id).len(), 3 * MESHLET_VERTICES);
            assert_eq!(mega.lod1_vertices(mesh_id).len(), MESHLET_VERTICES);
            assert!((r - (3.0f32 * 1.99 * 1.99).sqrt()).abs() < 1e-3);
        }

        // Non-convex L-shape bitmask registers distinct LOD0 and exact AABB LOD1 in info.w.
        let shape = 1u64 | (1 << 1) | (1 << 4);
        let (mesh_id, _) = mega.ensure_shape(shape, 4, 0);
        let info = mega.infos()[mesh_id as usize];
        assert_ne!(info[0], info[3], "non-convex shape must use distinct LOD1 meshlet");
        let lod1_verts = mega.lod1_vertices(mesh_id);
        for tri in lod1_verts[..36].chunks_exact(3) {
            let a = Vec3::from([tri[0].pos_shade[0], tri[0].pos_shade[1], tri[0].pos_shade[2]]);
            let b = Vec3::from([tri[1].pos_shade[0], tri[1].pos_shade[1], tri[1].pos_shade[2]]);
            let c = Vec3::from([tri[2].pos_shade[0], tri[2].pos_shade[1], tri[2].pos_shade[2]]);
            let n = Vec3::from([tri[0].normal_pad[0], tri[0].normal_pad[1], tri[0].normal_pad[2]]);
            assert!((b - a).cross(c - a).dot(n) > 0.0, "inverted LOD1 face winding");
        }
    }

    #[test]
    fn mega_mesh_incremental_tail_extraction_copies_zero_prefix_and_handles_over_65536_shapes_without_overflow() {
        let mut input = FragmentGpuInput::default();
        let base_infos = input.mega_mesh.infos().len();
        let base_verts = input.mega_mesh.vertices().len();
        let base_pal = input.palette.colours().len();

        // 1. Initial extract captures [0..base].
        let e1 = ExtractedFragmentGpu::extract_resource(&input);
        let tail1 = e1.mesh_upload.as_ref().expect("initial mesh upload");
        assert_eq!(tail1.start_info, 0);
        assert_eq!(tail1.infos.len(), base_infos);
        assert_eq!(tail1.start_vert, 0);
        assert_eq!(tail1.verts.len(), base_verts);
        let pal1 = e1.palette_upload.as_ref().expect("initial palette upload");
        assert_eq!(pal1.start_colour, 0);
        assert_eq!(pal1.colours.len(), base_pal);

        e1.uploaded_infos_len.store(base_infos, Ordering::Release);
        e1.uploaded_verts_len.store(base_verts, Ordering::Release);
        e1.uploaded_palette_len.store(base_pal, Ordering::Release);

        // 2. No-op frame extracts None (0 bytes copied).
        let e2 = ExtractedFragmentGpu::extract_resource(&input);
        assert!(e2.mesh_upload.is_none());
        assert!(e2.palette_upload.is_none());

        // 3. Register 5 new shapes and 2 colours -> extracts ONLY the 5-entry tail (`0` prefix copy).
        for mask in [3u64, 7, 15, 31, 63] {
            input.mega_mesh.ensure_shape(mask, 4, 0);
        }
        input.palette.intern([0.2, 0.4, 0.8, 1.0]);
        input.palette.intern([0.9, 0.3, 0.1, 1.0]);

        let e3 = ExtractedFragmentGpu::extract_resource(&input);
        let tail3 = e3.mesh_upload.as_ref().expect("incremental mesh tail");
        assert_eq!(tail3.start_info, base_infos, "prefix infos were re-copied");
        assert_eq!(tail3.infos.len(), 5, "LOD1 must not allocate extra mesh_infos entries");
        assert_eq!(tail3.start_vert, base_verts, "prefix vertices were re-copied");
        assert_eq!(
            tail3.start_vert + tail3.verts.len(),
            input.mega_mesh.vertices().len()
        );
        let pal3 = e3.palette_upload.as_ref().expect("incremental palette tail");
        assert_eq!(pal3.start_colour, base_pal);
        assert_eq!(pal3.colours.len(), 2);

        let ack_infos_3 = tail3.start_info + tail3.infos.len();
        let ack_verts_3 = tail3.start_vert + tail3.verts.len();
        e3.uploaded_infos_len.store(ack_infos_3, Ordering::Release);
        e3.uploaded_verts_len.store(ack_verts_3, Ordering::Release);

        // 4. Register > 65,536 distinct 4x4x4 shapes without u16 overflow and verify LOD1 deduplication.
        let mut last_id = 0u32;
        for shape in 100u64..70_200u64 {
            let (id, _) = input.mega_mesh.ensure_shape(shape, 4, 0);
            last_id = id;
        }
        assert!(
            last_id > u32::from(u16::MAX),
            "expected > 65,535 32-bit mesh_id, got {last_id}"
        );
        assert!(
            input.mega_mesh.lod1_box_count() < 4_096,
            "LOD1 AABB deduplication failed: {} boxes for 70k shapes",
            input.mega_mesh.lod1_box_count()
        );

        let mut slot = GpuFragmentSlot::FREE;
        slot.pos_scale = [1.0, 2.0, 3.0, 1.0];
        slot.meta[0] = last_id;
        assert_eq!(slot.mesh_id(), last_id);
        assert_eq!(slot.to_words()[8], last_id);

        let e4 = ExtractedFragmentGpu::extract_resource(&input);
        let tail4 = e4.mesh_upload.as_ref().expect("70k tail upload");
        assert_eq!(tail4.start_info, ack_infos_3);
        assert_eq!(tail4.start_vert, ack_verts_3);
        assert_eq!(
            tail4.start_info + tail4.infos.len(),
            input.mega_mesh.infos().len()
        );
    }

    #[test]
    fn pipelined_delta_journal_retains_unacknowledged_edits_coalesces_slots_and_drains_cleanly() {
        let mut input = FragmentGpuInput::default();
        // Acknowledge initial empty resync.
        let first = ExtractedFragmentGpu::extract_resource(&input);
        assert!(matches!(first.slots_upload, ExtractedSlotsUpload::Full { .. }));
        first.uploaded_revision.store(first.revision, Ordering::Release);

        // Revision 2: write slots 3 and 7.
        input.begin_sync();
        let mut s3 = GpuFragmentSlot::FREE;
        s3.pos_scale = [1.0, 2.0, 3.0, 1.0];
        let mut s7 = GpuFragmentSlot::FREE;
        s7.pos_scale = [4.0, 5.0, 6.0, 1.0];
        input.set_slot(3, s3);
        input.set_slot(7, s7);
        assert_eq!(input.pending_patches().len(), 2);

        // Pipelined lag: RenderWorld has NOT acknowledged revision 2 yet!
        // Revision 3: modify slot 3 again and add slot 9.
        input.begin_sync();
        s3.pos_scale[0] = 10.0;
        let mut s9 = GpuFragmentSlot::FREE;
        s9.pos_scale = [9.0, 9.0, 9.0, 1.0];
        input.set_slot(3, s3);
        input.set_slot(9, s9);

        // Slot 3 was coalesced in-place; slots 7 and 9 are also retained (total 3 unique slots!).
        assert_eq!(input.pending_patches().len(), 3);
        let extracted = ExtractedFragmentGpu::extract_resource(&input);
        match &extracted.slots_upload {
            ExtractedSlotsUpload::Patches { indices, words, .. } => {
                assert_eq!(indices, &[3, 7, 9]);
                assert_eq!(f32::from_bits(words[0][0]), 10.0);
                assert_eq!(f32::from_bits(words[1][0]), 4.0);
                assert_eq!(f32::from_bits(words[2][0]), 9.0);
            }
            _ => panic!("expected sparse patches upload"),
        }

        // RenderWorld acknowledges revision 3 directly (skipping exact == 2!).
        // Both revision 2 and revision 3 patches must drain (`<= uploaded`, never `==`).
        extracted
            .uploaded_revision
            .store(extracted.revision, Ordering::Release);
        input.begin_sync();
        assert!(input.pending_patches().is_empty());
    }

    #[test]
    fn palette_table_never_wraps_u16_past_65536_and_clear_slots_shrinks_peak_buffers() {
        let mut palette = PaletteTable::new();
        for i in 0..80_000u32 {
            let f = i as f32 * (1.0 / 20_000.0);
            let id = palette.intern([f, f * 0.7, 4.0 - f, (i % 17) as f32 * (1.0 / 16.0)]);
            assert_ne!(id, 0, "palette intern wrapped u16 to white slot 0 at i={i}");
        }
        assert!(
            palette.colours().len() <= usize::from(u16::MAX) + 1,
            "palette exceeded u16 capacity: {}",
            palette.colours().len()
        );

        let mut input = FragmentGpuInput::default();
        let mut s = GpuFragmentSlot::FREE;
        s.pos_scale = [1.0, 2.0, 3.0, 1.0];
        input.set_slot(200_000, s);
        assert!(input.cpu_mirror.capacity() >= 200_001);
        input.clear_slots();
        assert_eq!(input.high_water(), 0);
        assert!(input.cpu_mirror.capacity() <= INITIAL_SLOTS_CAPACITY * 2);
    }

    #[test]
    fn sample_flying_trails_reads_fast_active_fragments_without_mutation() {
        let mut input = FragmentGpuInput::default();
        let mut resting = GpuFragmentSlot::FREE;
        resting.pos_scale = [10.0, 20.0, 30.0, 1.0];
        resting.meta = [0, 3u32 << 16, u32::MAX, 1.0f32.to_bits()];
        input.set_slot(0, resting);

        let mut slow = GpuFragmentSlot::FREE;
        slow.pos_scale = [40.0, 25.0, 50.0, 1.0];
        slow.meta = [0, 3u32 << 16, 0, 1.0f32.to_bits()];
        input.set_slot(1, slow);

        let mut fast = GpuFragmentSlot::FREE;
        fast.pos_scale = [80.0, 35.0, 90.0, 1.5];
        fast.meta = [0, 13u32 << 16, 1, 1.2f32.to_bits()];
        input.set_slot(2, fast);

        input.set_active_motion(vec![
            GpuActiveMotion {
                delta_pos: [0.05, 0.0, 0.0, 0.0],
                rot_prev: [0.0, 0.0, 0.0, 1.0],
            },
            GpuActiveMotion {
                delta_pos: [2.0, 1.0, -0.5, 0.0],
                rot_prev: [0.0, 0.0, 0.0, 1.0],
            },
        ]);
        input.set_frame_params(0.5, 0);

        let mut trails = Vec::new();
        input.sample_flying_trails(0, 8, 0.35, &mut trails);
        assert_eq!(trails.len(), 1);
        assert_eq!(trails[0].slot_idx, 2);
        assert_eq!(trails[0].material, 13);
        assert!((trails[0].pos - Vec3::new(79.0, 34.5, 90.25)).length() < 1e-4);
        assert!((trails[0].radius - 1.8).abs() < 1e-4);
    }

    #[test]
    fn sample_flying_trails_coprime_stride_never_emits_duplicate_slots() {
        for &(len, max_emitters) in &[
            (1024usize, 64usize),
            (1536, 64),
            (2048, 64),
            (512, 32),
            (1000, 64),
            (7, 8),
        ] {
            let mut input = FragmentGpuInput::default();
            // Populate sparse fast fragments across even indices so non-coprime stride=2 would wrap & duplicate.
            let mut active = Vec::new();
            for i in 0..len {
                let mut slot = GpuFragmentSlot::FREE;
                slot.pos_scale = [i as f32, 30.0, 0.0, 1.0];
                if i % 32 == 0 {
                    let aidx = active.len() as u32;
                    slot.meta = [0, 13u32 << 16, aidx, 1.0f32.to_bits()];
                    active.push(GpuActiveMotion {
                        delta_pos: [1.5, 0.5, 0.0, 0.0],
                        rot_prev: [0.0, 0.0, 0.0, 1.0],
                    });
                } else {
                    slot.meta = [0, 3u32 << 16, u32::MAX, 1.0f32.to_bits()];
                }
                input.set_slot(i as u32, slot);
            }
            input.set_active_motion(active);
            input.set_frame_params(1.0, 0);

            let mut trails = Vec::new();
            for phase in 0..4u32 {
                input.sample_flying_trails(phase, max_emitters, 0.35, &mut trails);
                let mut seen = std::collections::HashSet::new();
                for tr in &trails {
                    assert!(
                        seen.insert(tr.slot_idx),
                        "duplicate slot_idx {} for len={len}, max_emitters={max_emitters}, phase={phase}",
                        tr.slot_idx
                    );
                }
            }
        }
    }
}
