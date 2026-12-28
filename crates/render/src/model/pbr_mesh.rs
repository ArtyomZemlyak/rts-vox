//! VXM2 Textured AAA PBR + Voxel-Cuttable Mesh format.
//!
//! Coexists cleanly alongside Classic Voxels, Legacy VXP, and Foundry VXM1:
//! - Arbitrary smooth/hard-surface triangulated meshes (no convex-solid restriction)
//! - Full per-vertex smooth normals, UV0, and tangents
//! - Embedded QOI (v1) or KTX2/Zstd BC + QOI emission (v2) textures (Albedo, Normal, ORM, Emissive + HDR Bloom)
//! - Exact voxel ownership per triangle (Studio RON physics) + automatic charred-steel
//!   scar caps when voxels are blasted away, plus `F3` voxel-cell inspection.
use super::qoi;
use super::{Cell, Pack, Reader, Rigid, UnitBody, MAX_BYTES, MISSING, OUTSIDE};
use crate::model::pbr_cut::{self, Surface};
use crate::{geom::MeshBuf, look};
use bevy::math::Vec3;
use std::collections::HashMap;

pub const MAGIC: &[u8; 4] = b"VXM2";
/// Finish channel base for VXM2 PBR meshes (`CHANNEL + 1 = FINISHES + 1`).
pub const PBR_FINISH_BASE: usize = look::FINISHES + 1;
/// Per-pack vertex/triangle budgets (separately tracked for CSR and v3 intact streams).
/// Sized for 25-31 frame articulated walkers (`Spider` 25f, `Walker04` 31f) while
/// `MAX_BYTES` (64 MiB) and per-frame remaining-byte checks cap actual allocations.
const MAX_VERTS: usize = 750_000;
const MAX_TRIS: usize = 750_000;
/// Total decoded texture pixel budget across all 4 maps (`4 * 2048 * 2048`).
const MAX_TEX_PIXELS: usize = 16_777_216;
const MAX_EMISSIVE_STRENGTH: f32 = 24.0;
const TEAM_TINT_FLAG: u8 = 1;
/// Bit 1 of `PbrTri.flags`: routes translucent holographic energy forcefield triangles
/// into `Surface::Energy` (keeping `Surface::Shell` strictly opaque).
pub const ENERGY_SHIELD_FLAG: u8 = 2;
/// Vertices emitted per exposed breach face (1 recessed bulkhead + 4 torn-armor lip quads).
const SCAR_FACE_VERTS: usize = 20;
pub(super) const SCAR_FACE_QUADS: usize = 5;

pub struct PbrTextures {
    /// Present only on v2. First three slots then carry KTX2, in the same order as v1.
    pub burned_orm: Option<Box<[u8]>>,
    pub albedo: Box<[u8]>,
    pub normal: Option<Box<[u8]>>,
    pub orm: Option<Box<[u8]>>,
    pub emissive_qoi: Option<Box<[u8]>>,
    pub emissive_strength: f32,
    pub roughness_scale: f32,
    pub metallic_scale: f32,
}

pub struct EvictedPbrKtx2 {
    pub albedo: Box<[u8]>,
    pub normal: Box<[u8]>,
    pub orm: Box<[u8]>,
    pub burned_orm: Box<[u8]>,
}

impl EvictedPbrKtx2 {
    pub fn byte_len(&self) -> usize {
        self.albedo.len() + self.normal.len() + self.orm.len() + self.burned_orm.len()
    }
}

impl PbrTextures {
    /// True when this VXM2 v2/v3 BC/KTX2 pack released its multi-megabyte KTX2 blobs
    /// from permanent `OnceLock<Pack>` heap storage after validation/upload.
    pub fn has_evicted_ktx2(&self) -> bool {
        self.burned_orm.is_some() && self.albedo.is_empty()
    }

    /// Resident CPU heap bytes currently occupied by BC/KTX2 texture blobs on this struct.
    pub fn resident_ktx2_bytes(&self) -> usize {
        if self.burned_orm.is_none() {
            return 0;
        }
        self.albedo.len()
            + self.normal.as_ref().map_or(0, |b| b.len())
            + self.orm.as_ref().map_or(0, |b| b.len())
            + self.burned_orm.as_ref().map_or(0, |b| b.len())
    }

    pub(super) fn take_ktx2_blobs(&mut self) -> Option<EvictedPbrKtx2> {
        self.burned_orm.as_ref()?;
        if self.albedo.is_empty() {
            return None;
        }
        let albedo = std::mem::take(&mut self.albedo);
        let normal = self.normal.replace(Box::new([]))?;
        let orm = self.orm.replace(Box::new([]))?;
        let burned_orm = self.burned_orm.replace(Box::new([]))?;
        Some(EvictedPbrKtx2 {
            albedo,
            normal,
            orm,
            burned_orm,
        })
    }
}

#[derive(Clone, Copy)]
pub struct PbrVertex {
    pub pos: [f32; 3],
    pub nrm: [f32; 3],
    pub uv: [f32; 2],
    pub tan: [f32; 4],
}

#[derive(Clone, Copy)]
pub struct PbrTri {
    pub v: [u32; 3],
    pub owner: u16,
    pub layer: u8,
    pub flags: u8,
}

#[derive(Clone, Copy)]
pub struct IntactTri {
    pub v: [u32; 3],
    pub layer: u8,
    pub flags: u8,
}

pub struct IntactGroup {
    pub vertices: Box<[PbrVertex]>,
    pub tris: Box<[IntactTri]>,
}

pub struct PbrGroup {
    depth: Box<[u8]>,
    pub vertices: Box<[PbrVertex]>,
    pub tris: Box<[PbrTri]>,
    /// Dense 3D lookup `[x + nx * (y + ny * z)] -> owner index` (`OUTSIDE` if empty).
    pub cell_grid: Box<[u16]>,
    /// CSR offsets into `tris` sorted by `owner`: triangles of `owner` live at
    /// `tris[owner_offsets[owner] as usize..owner_offsets[owner + 1] as usize]`.
    pub owner_offsets: Box<[u32]>,
    /// Optional unsliced intact fast-path mesh present on `VXM2 v3` frames.
    pub intact: Option<IntactGroup>,
}

pub struct PbrPack {
    pub textures: PbrTextures,
    pub groups: Vec<PbrGroup>,
}

fn read_f32(r: &mut Reader<'_>) -> Option<f32> {
    let val = f32::from_le_bytes(r.take(4)?.try_into().ok()?);
    val.is_finite().then_some(val)
}

fn read_label(r: &mut Reader<'_>) -> Option<Box<str>> {
    let n = usize::from(r.byte()?);
    let name = std::str::from_utf8(r.take(n)?).ok()?;
    if name.trim().is_empty() || name.chars().count() > 24 || name.chars().any(char::is_control) {
        return None;
    }
    Some(Box::<str>::from(name))
}

fn read_qoi_blob(
    r: &mut Reader<'_>,
    required: bool,
    total_pixels: &mut usize,
) -> Option<Option<Box<[u8]>>> {
    let len = r.number()?;
    if len == 0 {
        return (!required).then_some(None);
    }
    let slice = r.take(len)?;
    let (w, h) = qoi::validate_stream(slice)?;
    let px = (w as usize).checked_mul(h as usize)?;
    *total_pixels = total_pixels.checked_add(px)?;
    if *total_pixels > MAX_TEX_PIXELS {
        return None;
    }
    Some(Some(slice.into()))
}

#[derive(Default)]
struct Budget {
    volume: usize,
    vertices: usize,
    triangles: usize,
}

fn read_pbr_vertex(r: &mut Reader<'_>, bounds: [f32; 3]) -> Option<PbrVertex> {
    let pos = [read_f32(r)?, read_f32(r)?, read_f32(r)?];
    let nrm = [read_f32(r)?, read_f32(r)?, read_f32(r)?];
    let uv = [read_f32(r)?, read_f32(r)?];
    let tan = [read_f32(r)?, read_f32(r)?, read_f32(r)?, read_f32(r)?];
    for a in 0..3 {
        if !(-0.001..=bounds[a]).contains(&pos[a]) {
            return None;
        }
    }
    let nrm_len_sq = nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2];
    if !(0.98..=1.02).contains(&nrm_len_sq) {
        return None;
    }
    let tan_len_sq = tan[0] * tan[0] + tan[1] * tan[1] + tan[2] * tan[2];
    if !(0.98..=1.02).contains(&tan_len_sq)
        || tan[3].abs() != 1.0
        || Vec3::from(nrm).dot(Vec3::new(tan[0], tan[1], tan[2])).abs() >= 0.01
        || uv.iter().any(|v| v.abs() > 65536.0)
    {
        return None;
    }
    Some(PbrVertex { pos, nrm, uv, tan })
}

fn parse_intact_frame(
    r: &mut Reader<'_>,
    size: Cell,
    split: u8,
    budget: &mut Budget,
) -> Option<Option<IntactGroup>> {
    let vert_count = r.number()?;
    let tri_count = r.number()?;
    if vert_count == 0 {
        return (tri_count == 0).then_some(None);
    }
    budget.vertices = budget.vertices.checked_add(vert_count)?;
    budget.triangles = budget.triangles.checked_add(tri_count)?;
    let vert_bytes = vert_count.checked_mul(48)?;
    if vert_count < 3
        || tri_count == 0
        || budget.vertices > MAX_VERTS
        || budget.triangles > MAX_TRIS
        || vert_bytes > r.data.len() - r.at
    {
        return None;
    }
    let bounds = size.map(|d| f32::from(d) + 0.001);
    let mut vertices = Vec::with_capacity(vert_count);
    for _ in 0..vert_count {
        vertices.push(read_pbr_vertex(r, bounds)?);
    }
    let tri_bytes = tri_count.checked_mul(14)?;
    if tri_bytes > r.data.len() - r.at {
        return None;
    }
    let max_layer = u8::from(split != 0);
    let split_f = f32::from(split);
    let mut tris = Vec::with_capacity(tri_count);
    for _ in 0..tri_count {
        let v0 = r.number()? as u32;
        let v1 = r.number()? as u32;
        let v2 = r.number()? as u32;
        let layer = r.byte()?;
        let flags = r.byte()?;
        if (v0 as usize) >= vert_count
            || (v1 as usize) >= vert_count
            || (v2 as usize) >= vert_count
            || layer > max_layer
            || (flags & !(TEAM_TINT_FLAG | ENERGY_SHIELD_FLAG)) != 0
        {
            return None;
        }
        let points = [v0, v1, v2].map(|i| Vec3::from(vertices[i as usize].pos));
        if split != 0 {
            if layer == 0 {
                if points.iter().any(|p| p.y > split_f + 0.001) {
                    return None;
                }
            } else if points.iter().any(|p| p.y < split_f - 0.001) {
                return None;
            }
        }
        let [a, b, c] = points.map(|p| p.as_dvec3());
        if (b - a).cross(c - a).length_squared() < 4e-16 {
            return None;
        }
        tris.push(IntactTri {
            v: [v0, v1, v2],
            layer,
            flags,
        });
    }
    Some(Some(IntactGroup {
        vertices: vertices.into_boxed_slice(),
        tris: tris.into_boxed_slice(),
    }))
}

fn parse_frame(
    r: &mut Reader<'_>,
    size: Cell,
    split: u8,
    budget: &mut Budget,
) -> Option<(Rigid, PbrGroup)> {
    let [nx, ny, nz] = size.map(usize::from);
    let volume = nx.checked_mul(ny)?.checked_mul(nz)?;
    budget.volume = budget.volume.checked_add(volume)?;
    // Per-pack voxel volume budget (`96^3 = 884,736`) accommodates large Foundry
    // structures such as `PowerPlantT3` `[80, 76, 80]` and `KilFactoryT1` `[80, 26, 60]`.
    if size.iter().any(|&axis| axis > 128) || budget.volume > 96 * 96 * 96 {
        return None;
    }
    let count = r.short()?;
    if count == 0 || count == OUTSIDE || usize::from(count) > volume {
        return None;
    }
    let cell_count = usize::from(count);
    let mut cells = Vec::with_capacity(cell_count);
    let mut lookup = Vec::with_capacity(cell_count);
    let mut cell_grid = vec![OUTSIDE; volume];
    let mut frame_cells = [0usize; 2];
    for id in 0..count {
        let i = r.number()?;
        let code = r.byte()?;
        let finish = code >> 4;
        let role = code & 15;
        if i >= volume
            || cell_grid[i] != OUTSIDE
            || finish == 0
            || usize::from(finish) > look::FINISHES
            || !matches!(role, 1..=5)
        {
            return None;
        }
        cell_grid[i] = id;
        let p = [(i % nx) as u8, (i / nx % ny) as u8, (i / (nx * ny)) as u8];
        frame_cells[usize::from(p[1] < split)] += 1;
        cells.push((p, code));
        lookup.push((p, id));
    }
    lookup.sort_unstable();

    let vert_count = r.number()?;
    budget.vertices = budget.vertices.checked_add(vert_count)?;
    let vert_bytes = vert_count.checked_mul(48)?;
    if vert_count < 3 || budget.vertices > MAX_VERTS || vert_bytes > r.data.len() - r.at {
        return None;
    }
    let bounds = size.map(|d| f32::from(d) + 0.001);
    let mut vertices = Vec::with_capacity(vert_count);
    for _ in 0..vert_count {
        vertices.push(read_pbr_vertex(r, bounds)?);
    }

    let tri_count = r.number()?;
    budget.triangles = budget.triangles.checked_add(tri_count)?;
    let tri_bytes = tri_count.checked_mul(16)?;
    if tri_count == 0 || budget.triangles > MAX_TRIS || tri_bytes > r.data.len() - r.at {
        return None;
    }
    let mut raw_tris = Vec::with_capacity(tri_count);
    let mut owner_counts = vec![0u32; cell_count];
    for _ in 0..tri_count {
        let v0 = r.number()? as u32;
        let v1 = r.number()? as u32;
        let v2 = r.number()? as u32;
        let owner = r.short()?;
        let layer = r.byte()?;
        let flags = r.byte()?;
        if (v0 as usize) >= vert_count
            || (v1 as usize) >= vert_count
            || (v2 as usize) >= vert_count
            || owner >= count
            || (flags & !(TEAM_TINT_FLAG | ENERGY_SHIELD_FLAG)) != 0
        {
            return None;
        }
        let expected_layer = u8::from(split != 0 && cells[usize::from(owner)].0[1] >= split);
        if layer != expected_layer {
            return None;
        }
        let origin = Vec3::from(cells[usize::from(owner)].0.map(f32::from));
        let points = [v0, v1, v2].map(|i| Vec3::from(vertices[i as usize].pos));
        if points.iter().any(|&p| {
            let local = p - origin;
            local.min_element() < -0.001 || local.max_element() > 1.001
        }) {
            return None;
        }
        let [a, b, c] = points.map(|p| p.as_dvec3());
        if (b - a).cross(c - a).length_squared() < 4e-16 {
            return None;
        }
        owner_counts[usize::from(owner)] += 1;
        raw_tris.push(PbrTri {
            v: [v0, v1, v2],
            owner,
            layer,
            flags,
        });
    }

    let mut owner_offsets = vec![0u32; cell_count + 1];
    for i in 0..cell_count {
        owner_offsets[i + 1] = owner_offsets[i] + owner_counts[i];
    }
    let mut cursor = owner_offsets[..cell_count].to_vec();
    let mut tris = vec![
        PbrTri {
            v: [0; 3],
            owner: 0,
            layer: 0,
            flags: 0,
        };
        tri_count
    ];
    for tri in raw_tris {
        let slot = &mut cursor[usize::from(tri.owner)];
        tris[*slot as usize] = tri;
        *slot += 1;
    }

    let neighbours = cells
        .iter()
        .map(|&(p, _)| {
            super::super::SIDES.map(|(_, axis, positive)| {
                let mut q = p;
                q[axis] = if positive {
                    match q[axis].checked_add(1) {
                        Some(v) if v < size[axis] => v,
                        _ => return OUTSIDE,
                    }
                } else {
                    match q[axis].checked_sub(1) {
                        Some(v) => v,
                        None => return OUTSIDE,
                    }
                };
                cell_grid[usize::from(q[0]) + nx * (usize::from(q[1]) + ny * usize::from(q[2]))]
            })
        })
        .collect();

    let rigid = Rigid {
        origin: size,
        frame_cells,
        neighbours,
        lookup,
        incident: Vec::new(),
        cells,
        solids: Vec::new(),
    };
    // Two bounded waves from the original surface, independent of role codes.
    let mut depth = vec![2; rigid.cells.len()];
    for (i, near) in rigid.neighbours.iter().enumerate() {
        if near.iter().any(|&j| {
            j == OUTSIDE || (rigid.cells[i].0[1] < split) != (rigid.cells[j as usize].0[1] < split)
        }) {
            depth[i] = 0;
        }
    }
    for (i, near) in rigid.neighbours.iter().enumerate() {
        if depth[i] != 0 && near.iter().any(|&j| depth[j as usize] == 0) {
            depth[i] = 1;
        }
    }
    let group = PbrGroup {
        depth: depth.into_boxed_slice(),
        vertices: vertices.into_boxed_slice(),
        tris: tris.into_boxed_slice(),
        cell_grid: cell_grid.into_boxed_slice(),
        owner_offsets: owner_offsets.into_boxed_slice(),
        intact: None,
    };
    Some((rigid, group))
}

pub(super) fn parse(bytes: &[u8], index: u8) -> Option<Pack> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    let mut r = Reader { data: bytes, at: 0 };
    if r.take(4)? != MAGIC {
        return None;
    }
    let version = r.byte()?;
    if !matches!(version, 1 | 2 | 3) {
        return None;
    }
    let flags = r.byte()?;
    let mm = r.short()?;
    let turret_y = r.byte()?;
    let frame_count = r.byte()?;
    if !matches!(mm, 100 | 200 | 250 | 300 | 400 | 500) || frame_count == 0 || flags & !1 != 0 {
        return None;
    }
    let emissive_strength = read_f32(&mut r)?;
    let roughness_scale = read_f32(&mut r)?;
    let metallic_scale = read_f32(&mut r)?;
    if !(0.0..=MAX_EMISSIVE_STRENGTH).contains(&emissive_strength)
        || !(0.0..=2.0).contains(&roughness_scale)
        || !(0.0..=2.0).contains(&metallic_scale)
    {
        return None;
    }
    let title = read_label(&mut r)?;
    let callsign = read_label(&mut r)?;

    let mut total_tex_pixels = 0usize;
    let block = |r: &mut Reader<'_>, vk, side| {
        let len = r.number()?;
        let data = r.take(len)?;
        super::bc::valid(data, vk, side)?;
        Some(Box::<[u8]>::from(data))
    };
    let (albedo, normal, orm, emissive_qoi, burned_orm) = if version >= 2 {
        let a_len = r.number()?;
        let a_data = r.take(a_len)?;
        let side = u32::from_le_bytes(a_data.get(20..24)?.try_into().ok()?);
        if !matches!(side, 2048 | 4096) {
            return None;
        }
        super::bc::valid(a_data, 146, side)?;
        let a = Box::<[u8]>::from(a_data);
        let n = block(&mut r, 141, side)?;
        let o = block(&mut r, 145, side)?;
        let e = read_qoi_blob(&mut r, true, &mut total_tex_pixels)??;
        if total_tex_pixels != 256 * 256 {
            return None;
        }
        let cold = block(&mut r, 145, side / 2)?;
        (a, Some(n), Some(o), Some(e), Some(cold))
    } else {
        (read_qoi_blob(&mut r, true, &mut total_tex_pixels)??,
         read_qoi_blob(&mut r, false, &mut total_tex_pixels)?,
         read_qoi_blob(&mut r, false, &mut total_tex_pixels)?,
         read_qoi_blob(&mut r, false, &mut total_tex_pixels)?, None)
    };

    if (flags & 1 != 0) != emissive_qoi.is_some() {
        return None;
    }
    let mut budget = Budget::default();
    let mut size = [0u8; 3];
    let mut groups = Vec::with_capacity(usize::from(frame_count));
    let mut pbr_groups = Vec::with_capacity(usize::from(frame_count));
    for frame in 0..usize::from(frame_count) {
        let dims: Cell = r.take(3)?.try_into().ok()?;
        if dims.contains(&0) {
            return None;
        }
        if frame == 0 {
            size = dims;
            if turret_y != 0 && turret_y >= dims[1] {
                return None;
            }
        }
        let split = if frame == 0 { turret_y } else { 0 };
        let (rigid, pg) = parse_frame(&mut r, dims, split, &mut budget)?;
        groups.push(rigid);
        pbr_groups.push(pg);
    }
    if version == 3 {
        let mut intact_budget = Budget::default();
        for frame in 0..usize::from(frame_count) {
            let dims = groups[frame].origin;
            let split = if frame == 0 { turret_y } else { 0 };
            pbr_groups[frame].intact =
                parse_intact_frame(&mut r, dims, split, &mut intact_budget)?;
        }
    }
    if r.at != bytes.len() {
        return None;
    }

    Some(Pack {
        index,
        turret_y,
        paint: None,
        team_paint: [0; look::FINISHES],
        size,
        mm,
        title,
        callsign,
        groups,
        // Keep only the 4-byte magic marker so `foundry::is_foundry` recognizes
        // VXM2 without duplicating the full 16 MiB raw file alongside `PbrPack`.
        data: MAGIC.as_slice().into(),
        pbr: Some(PbrPack {
            textures: PbrTextures {
                albedo,
                normal,
                orm,
                emissive_qoi,
                burned_orm,
                emissive_strength,
                roughness_scale,
                metallic_scale,
            },
            groups: pbr_groups,
        }),
    })
}

/// Stream-parse only the validated KTX2 texture blobs from the front of a VXM2 v2/v3
/// stream without re-parsing any trailing mesh frames (used for on-demand KTX2 reload
/// after permanent CPU heap blobs have been released).
pub(super) fn parse_vxm2_ktx2_blobs(bytes: &[u8]) -> Option<EvictedPbrKtx2> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    let mut r = Reader { data: bytes, at: 0 };
    if r.take(4)? != MAGIC {
        return None;
    }
    let version = r.byte()?;
    if !matches!(version, 2 | 3) {
        return None;
    }
    let flags = r.byte()?;
    let mm = r.short()?;
    let _turret_y = r.byte()?;
    let frame_count = r.byte()?;
    if !matches!(mm, 100 | 200 | 250 | 300 | 400 | 500) || frame_count == 0 || flags & !1 != 0 {
        return None;
    }
    let emissive_strength = read_f32(&mut r)?;
    let roughness_scale = read_f32(&mut r)?;
    let metallic_scale = read_f32(&mut r)?;
    if !(0.0..=MAX_EMISSIVE_STRENGTH).contains(&emissive_strength)
        || !(0.0..=2.0).contains(&roughness_scale)
        || !(0.0..=2.0).contains(&metallic_scale)
    {
        return None;
    }
    let _title = read_label(&mut r)?;
    let _callsign = read_label(&mut r)?;

    let block = |r: &mut Reader<'_>, vk, side| {
        let len = r.number()?;
        let data = r.take(len)?;
        super::bc::valid(data, vk, side)?;
        Some(Box::<[u8]>::from(data))
    };
    let a_len = r.number()?;
    let a_data = r.take(a_len)?;
    let side = u32::from_le_bytes(a_data.get(20..24)?.try_into().ok()?);
    if !matches!(side, 2048 | 4096) {
        return None;
    }
    super::bc::valid(a_data, 146, side)?;
    let albedo = Box::<[u8]>::from(a_data);
    let normal = block(&mut r, 141, side)?;
    let orm = block(&mut r, 145, side)?;
    let mut total_tex_pixels = 0usize;
    let _emissive = read_qoi_blob(&mut r, true, &mut total_tex_pixels)??;
    if total_tex_pixels != 256 * 256 {
        return None;
    }
    let burned_orm = block(&mut r, 145, side / 2)?;
    Some(EvictedPbrKtx2 {
        albedo,
        normal,
        orm,
        burned_orm,
    })
}

pub(super) fn matches(pack: &Pack, body: &UnitBody) -> bool {
    if pack.pbr.is_none()
        || body.mm != pack.mm
        || body.turret_y != pack.turret_y
        || pack.size != [body.vol.nx, body.vol.ny, body.vol.nz]
        || body.segments.len() + 1 != pack.groups.len()
    {
        return false;
    }
    for (i, rigid) in pack.groups.iter().enumerate() {
        let part = if i == 0 {
            body
        } else {
            let seg = &body.segments[i - 1].body;
            if seg.turret_y != 0 {
                return false;
            }
            seg
        };
        let v = &part.vol;
        if part.mm != pack.mm
            || rigid.origin != [v.nx, v.ny, v.nz]
            || part.solid_count() as usize != rigid.cells.len()
        {
            return false;
        }
        for &(p, code) in &rigid.cells {
            if p[0] >= v.nx || p[1] >= v.ny || p[2] >= v.nz {
                return false;
            }
            let [x, y, z] = p.map(usize::from);
            if !v.get(x, y, z)
                || part.finish_at(x, y, z) != code >> 4
                || part.part_at(x, y, z) as u8 + 1 != code & 15
                || part.cut_at(x, y, z) != 0
            {
                return false;
            }
        }
    }
    true
}

/// Select one of 4 role/depth UV quadrants `(q_u, q_v)` in the `HFX1` Interior Cut Atlas:
/// - TL `(0.0, 0.0)`: Outer laminated armor (`role == 1` [Armour] && `depth <= 1`)
/// - TR `(0.5, 0.0)`: Machinery / propulsion / weapon (`role == 3` [Engine] || `role == 4` [Weapon])
/// - BL `(0.0, 0.5)`: Power core / sensors (`role == 2` [Core] || `role == 5` [Sensor])
/// - BR `(0.5, 0.5)`: Deep interior hull skeleton (`depth >= 2`)
#[inline]
pub(crate) fn cut_uv_quadrant(role: u8, depth: u8) -> (f32, f32) {
    match role {
        3 | 4 => (0.5, 0.0),
        2 | 5 => (0.0, 0.5),
        1 if depth <= 1 => (0.0, 0.0),
        _ => (0.5, 0.5),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_scar_quad(
    buf: &mut MeshBuf,
    cell: Cell,
    side_idx: usize,
    pivot: Vec3,
    col: [f32; 4],
    mm: u16,
    role: u8,
    depth: u8,
) {
    // 20mm recessed bulkhead at 200mm pitch (0.10 cell inward along `-n_vec`) with
    // 4 beveled torn-armor lip skirt quads inset 0.06 in u/v, strictly inside `[0..1]`.
    const RECESS: f32 = 0.10;
    const INSET: f32 = 0.06;
    const QUAD_PAD: f32 = 0.02;
    const QUAD_SPAN: f32 = 0.46;
    const LIP_SCORCH: [f32; 3] = [0.42, 0.36, 0.32];

    let (n, axis, positive) = super::super::SIDES[side_idx];
    let u_axis = (axis + if positive { 1 } else { 2 }) % 3;
    let v_axis = (axis + if positive { 2 } else { 1 }) % 3;
    let a_vec = Vec3::AXES[axis];
    let u_vec = Vec3::AXES[u_axis];
    let v_vec = Vec3::AXES[v_axis];
    let n_vec = Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32);
    let n_arr = n_vec.to_array();

    // Outer boundary sits on the surviving cell's exact `[0..1]` face so adjacent
    // perpendicular cuts and shell rim vertices share their outer edge.
    let mut origin = Vec3::from_array(cell.map(f32::from));
    if positive {
        origin += a_vec;
    }

    let (q_u, q_v) = cut_uv_quadrant(role, depth);
    // Keep physical texture density (~0.8m across each quadrant) while clamping
    // strictly inside `[q_u + 0.02 .. q_u + 0.48]` for zero cross-quadrant mip bleed.
    let tiles = (800 / usize::from(mm).max(100)).clamp(2, 8);
    let cu = (usize::from(cell[u_axis]) % tiles) as f32;
    let cv = (usize::from(cell[v_axis]) % tiles) as f32;
    let step = QUAD_SPAN / tiles as f32;
    let uv_at = |lu: f32, lv: f32| -> [f32; 2] {
        [
            q_u + QUAD_PAD + (cu + lu) * step,
            q_v + QUAD_PAD + (cv + lv) * step,
        ]
    };

    let o0 = origin;
    let o1 = origin + u_vec;
    let o2 = origin + u_vec + v_vec;
    let o3 = origin + v_vec;

    let inner_origin = origin - n_vec * RECESS;
    let i0 = inner_origin + u_vec * INSET + v_vec * INSET;
    let i1 = inner_origin + u_vec * (1.0 - INSET) + v_vec * INSET;
    let i2 = inner_origin + u_vec * (1.0 - INSET) + v_vec * (1.0 - INSET);
    let i3 = inner_origin + u_vec * INSET + v_vec * (1.0 - INSET);

    let uv_o = [
        uv_at(0.0, 0.0),
        uv_at(1.0, 0.0),
        uv_at(1.0, 1.0),
        uv_at(0.0, 1.0),
    ];
    let uv_i = [
        uv_at(INSET, INSET),
        uv_at(1.0 - INSET, INSET),
        uv_at(1.0 - INSET, 1.0 - INSET),
        uv_at(INSET, 1.0 - INSET),
    ];

    let outer_col = [
        col[0] * LIP_SCORCH[0],
        col[1] * LIP_SCORCH[1],
        col[2] * LIP_SCORCH[2],
        col[3],
    ];

    let push_quad = |buf: &mut MeshBuf,
                     pts: [Vec3; 4],
                     uvs: [[f32; 2]; 4],
                     cols: [[f32; 4]; 4],
                     nrm_override: Option<Vec3>,
                     tan_axis_override: Option<Vec3>| {
        let e1 = pts[1] - pts[0];
        let e2 = pts[3] - pts[0];
        let qn = nrm_override.unwrap_or_else(|| e1.cross(e2).normalize());
        let du1 = uvs[1][0] - uvs[0][0];
        let dv1 = uvs[1][1] - uvs[0][1];
        let du2 = uvs[3][0] - uvs[0][0];
        let dv2 = uvs[3][1] - uvs[0][1];
        let det = du1 * dv2 - dv1 * du2;
        let (tu, handedness) = if let Some(override_tu) = tan_axis_override {
            let h = if qn.cross(override_tu).dot(e2) > 0.0 {
                -1.0
            } else {
                1.0
            };
            (override_tu, h)
        } else if det.abs() > 1e-12 {
            let inv_det = 1.0 / det;
            let dp_du = (e1 * dv2 - e2 * dv1) * inv_det;
            let dp_dv = (e2 * du1 - e1 * du2) * inv_det;
            let tu_proj = (dp_du - qn * qn.dot(dp_du)).normalize_or_zero();
            let tu_unit = if tu_proj.length_squared() > 0.5 {
                tu_proj
            } else {
                e1.normalize()
            };
            let h = if qn.cross(tu_unit).dot(dp_dv) > 0.0 {
                -1.0
            } else {
                1.0
            };
            (tu_unit, h)
        } else {
            let tu_unit = e1.normalize();
            let h = if qn.cross(tu_unit).dot(e2) > 0.0 {
                -1.0
            } else {
                1.0
            };
            (tu_unit, h)
        };
        let qn_arr = qn.to_array();
        let tan = tu.extend(handedness).to_array();
        let base = buf.pos.len() as u32;
        for k in 0..4 {
            buf.pos.push((pts[k] - pivot).to_array());
            buf.nrm.push(qn_arr);
            buf.uv.push(uvs[k]);
            buf.tan.push(tan);
            buf.col.push(cols[k]);
        }
        buf.idx
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    };

    // Quad 0: recessed interior bulkhead (`-0.10` along `n_vec`, inset `0.06` in u/v).
    let _ = n_arr;
    push_quad(
        buf,
        [i0, i1, i2, i3],
        uv_i,
        [col; 4],
        Some(n_vec),
        Some(u_vec),
    );

    // Quads 1..=4: 4 beveled torn-armor lip skirts sloping from outer boundary (`0.0`)
    // down to the recessed interior bulkhead (`-0.10`).
    let outer = [o0, o1, o2, o3];
    let inner = [i0, i1, i2, i3];
    for edge in 0..4 {
        let next = (edge + 1) & 3;
        push_quad(
            buf,
            [outer[edge], outer[next], inner[next], inner[edge]],
            [uv_o[edge], uv_o[next], uv_i[next], uv_i[edge]],
            [outer_col, outer_col, col, col],
            None,
            None,
        );
    }
}

#[derive(Default)]
struct Scratch {
    state: Vec<f32>,
    touched: Vec<usize>,
    masks: Vec<u8>,
    sparse: HashMap<u32, u32>,
    dense_remap: Vec<u32>,
    dense_touched: Vec<usize>,
    energy_remap: HashMap<u32, u32>,
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = Default::default();
}

impl Scratch {
    // Take ownership so a reentrant callback never borrows a worker's live state.
    fn acquire(len: usize) -> Self {
        let mut s = SCRATCH.with(|slot| slot.take());
        if s.state.len() < len {
            s.state.resize(len, MISSING);
            s.masks.resize(len, 0);
        }
        s
    }
    fn release(mut self) {
        for i in self.touched.drain(..) {
            self.state[i] = MISSING;
            self.masks[i] = 0;
        }
        for i in self.dense_touched.drain(..) {
            self.dense_remap[i] = u32::MAX;
        }
        self.sparse.clear();
        self.energy_remap.clear();
        SCRATCH.with(|slot| slot.replace(self));
    }
}

fn open_mask(rigid: &Rigid, i: usize, split: u8, present: impl Fn(usize) -> bool) -> u8 {
    let lower = rigid.cells[i].0[1] < split;
    let mut mask = 0;
    for (side, &j) in rigid.neighbours[i].iter().enumerate() {
        if j != OUTSIDE && (rigid.cells[j as usize].0[1] < split) == lower && !present(j as usize) {
            mask |= 1 << side;
        }
    }
    mask
}

impl PbrGroup {
    fn rim(&self, pos: [f32; 3], lower: bool, split: u8, size: Cell, masks: &[u8]) -> f32 {
        const WIDTH: f32 = 0.45;
        let [nx, ny, _] = size.map(usize::from);
        let range = |a: usize| {
            (pos[a] - WIDTH).floor() as usize
                ..=((pos[a] + WIDTH) as usize).min(size[a] as usize - 1)
        };
        let mut best = WIDTH * WIDTH;
        for z in range(2) {
            for y in range(1) {
                if (y < split as usize) != lower {
                    continue;
                }
                for x in range(0) {
                    let owner = self.cell_grid[x + nx * (y + ny * z)];
                    if owner == OUTSIDE {
                        continue;
                    }
                    let mut sides = masks[owner as usize];
                    while sides != 0 {
                        let side = sides.trailing_zeros() as usize;
                        sides &= sides - 1;
                        let (_, axis, positive) = super::super::SIDES[side];
                        let local = Vec3::from(pos) - Vec3::new(x as f32, y as f32, z as f32);
                        let mut nearest = local.clamp(Vec3::ZERO, Vec3::ONE);
                        nearest[axis] = if positive { 1. } else { 0. };
                        best = best.min(local.distance_squared(nearest));
                    }
                }
            }
        }
        let t = (best.sqrt() / WIDTH).min(1.);
        1. - t * t * (3. - 2. * t)
    }
}

fn intact_tri_cell(
    tri: &IntactTri,
    vertices: &[PbrVertex],
    split: u8,
    size: Cell,
    cell_grid: &[u16],
) -> Cell {
    let [nx, ny, nz] = size.map(usize::from);
    let want_lower = split != 0 && tri.layer == 0;
    let p0 = Vec3::from(vertices[tri.v[0] as usize].pos);
    let p1 = Vec3::from(vertices[tri.v[1] as usize].pos);
    let p2 = Vec3::from(vertices[tri.v[2] as usize].pos);
    let cen = (p0 + p1 + p2) * (1.0 / 3.0);
    let fnrm = (p1 - p0).cross(p2 - p0).normalize_or_zero();
    let probe = |pt: Vec3| -> Option<Cell> {
        let x = pt.x.floor() as i32;
        let y = pt.y.floor() as i32;
        let z = pt.z.floor() as i32;
        if x < 0 || y < 0 || z < 0 || x >= nx as i32 || y >= ny as i32 || z >= nz as i32 {
            return None;
        }
        let c = [x as u8, y as u8, z as u8];
        if split != 0 && (c[1] < split) != want_lower {
            return None;
        }
        let owner = cell_grid[x as usize + nx * (y as usize + ny * z as usize)];
        (owner != OUTSIDE).then_some(c)
    };
    for pt in [
        cen - fnrm * 0.02,
        cen,
        (p0 + cen) * 0.5 - fnrm * 0.02,
        (p1 + cen) * 0.5 - fnrm * 0.02,
        (p2 + cen) * 0.5 - fnrm * 0.02,
    ] {
        if let Some(c) = probe(pt) {
            return c;
        }
    }
    let cx = (cen.x.floor() as i32).clamp(0, nx as i32 - 1);
    let cy = (cen.y.floor() as i32).clamp(0, ny as i32 - 1);
    let cz = (cen.z.floor() as i32).clamp(0, nz as i32 - 1);
    let mut best: Option<(f32, Cell)> = None;
    for dz in -1..=1 {
        let z = cz + dz;
        if z < 0 || z >= nz as i32 {
            continue;
        }
        for dy in -1..=1 {
            let y = cy + dy;
            if y < 0 || y >= ny as i32 {
                continue;
            }
            if split != 0 && ((y as u8) < split) != want_lower {
                continue;
            }
            for dx in -1..=1 {
                let x = cx + dx;
                if x < 0 || x >= nx as i32 {
                    continue;
                }
                if cell_grid[x as usize + nx * (y as usize + ny * z as usize)] == OUTSIDE {
                    continue;
                }
                let center = Vec3::new(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5);
                let dsq = center.distance_squared(cen);
                if best.is_none_or(|(bd, _)| dsq < bd) {
                    best = Some((dsq, [x as u8, y as u8, z as u8]));
                }
            }
        }
    }
    best.map_or([cx as u8, cy as u8, cz as u8], |(_, c)| c)
}

#[inline]
fn pos_key(p: [f32; 3]) -> [u32; 3] {
    p.map(|v| if v == 0.0 { 0 } else { v.to_bits() })
}

enum VertexRemap {
    Dense {
        table: Vec<u32>,
        touched: Vec<usize>,
        stride: usize,
    },
    Sparse(HashMap<u32, u32>),
}

impl VertexRemap {
    #[inline]
    fn get_or_insert_with(
        &mut self,
        vi: u32,
        below_split: bool,
        team_tinted: bool,
        insert: impl FnOnce() -> u32,
    ) -> u32 {
        match self {
            Self::Dense {
                table,
                touched,
                stride,
            } => {
                let sub = if *stride == 4 {
                    (usize::from(below_split) << 1) | usize::from(team_tinted)
                } else {
                    usize::from(team_tinted)
                };
                let idx = (vi as usize) * *stride + sub;
                let cur = table[idx];
                if cur != u32::MAX {
                    return cur;
                }
                let val = insert();
                table[idx] = val;
                touched.push(idx);
                val
            }
            Self::Sparse(map) => {
                let key = (vi << 2) | (u32::from(below_split) << 1) | u32::from(team_tinted);
                if let Some(&cur) = map.get(&key) {
                    return cur;
                }
                let val = insert();
                map.insert(key, val);
                val
            }
        }
    }
}

impl Pack {
    pub fn is_pbr(&self) -> bool {
        self.pbr.is_some()
    }

    pub fn pbr_textures(&self) -> Option<&PbrTextures> {
        self.pbr.as_ref().map(|p| &p.textures)
    }

    /// CSR work for a loose section, or all attached groups of a whole wreck.
    pub fn pbr_section_triangles(&self, segment: Option<u8>, selected: Option<&[Cell]>) -> usize {
        let Some(pbr) = &self.pbr else { return 0 };
        let idx = segment.map_or(0, |s| usize::from(s) + 1);
        let Some(group) = pbr.groups.get(idx) else {
            return 0;
        };
        let Some(cells) = selected else {
            return if segment.is_none() {
                pbr.groups.iter().map(|g| g.tris.len()).sum()
            } else {
                group.tris.len()
            };
        };
        let [nx, ny, nz] = self.groups[idx].origin.map(usize::from);
        cells
            .iter()
            .map(|p| {
                let [x, y, z] = p.map(usize::from);
                if x >= nx || y >= ny || z >= nz {
                    return 0;
                }
                let owner = group.cell_grid[x + nx * (y + ny * z)];
                if owner == OUTSIDE {
                    return 0;
                }
                let i = usize::from(owner);
                (group.owner_offsets[i + 1] - group.owner_offsets[i]) as usize
            })
            .sum()
    }

    /// Conservative shell vertices, exact cut count, including owners with no triangles.
    pub fn pbr_section_bytes(
        &self,
        segment: Option<u8>,
        cells: &[Cell],
        body: Option<&UnitBody>,
    ) -> usize {
        let Some(pbr) = &self.pbr else { return 0 };
        let first = segment.map_or(0, |s| s as usize + 1);
        let mut bytes = 0;
        for (frame, group) in pbr.groups.iter().enumerate() {
            if frame != first && !(first == 0 && body.is_some()) {
                continue;
            }
            let rigid = &self.groups[frame];
            let split = if frame == 0 { self.turret_y } else { 0 };
            let mut s = Scratch::acquire(rigid.cells.len());
            if let Some(b) = body {
                let part = if frame == first {
                    Some(b)
                } else {
                    b.segments.get(frame - 1).map(|p| &p.body)
                };
                if let Some(part) = part {
                    for (i, &([x, y, z], _)) in rigid.cells.iter().enumerate() {
                        if x < part.vol.nx
                            && y < part.vol.ny
                            && z < part.vol.nz
                            && part.vol.get(x.into(), y.into(), z.into())
                        {
                            s.state[i] = 0.;
                            s.touched.push(i);
                        }
                    }
                }
            } else {
                let [nx, ny, nz] = rigid.origin.map(usize::from);
                for p in cells {
                    let [x, y, z] = p.map(usize::from);
                    if x >= nx || y >= ny || z >= nz {
                        continue;
                    }
                    let i = group.cell_grid[x + nx * (y + ny * z)];
                    if i != OUTSIDE && s.state[i as usize] < 0. {
                        s.state[i as usize] = 0.;
                        s.touched.push(i as usize);
                    }
                }
            }
            for &i in &s.touched {
                let cuts = open_mask(rigid, i, split, |j| s.state[j] >= 0.).count_ones();
                bytes += 204 * (group.owner_offsets[i + 1] - group.owner_offsets[i]) as usize
                    + 280 * SCAR_FACE_QUADS * cuts as usize;
            }
            s.release();
        }
        bytes
    }

    /// The batches share the same pivot, scale, and rigid transform.
    pub fn pbr_surfaces(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        present: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
        selected: Option<&[Cell]>,
    ) -> impl Iterator<Item = (Surface, MeshBuf)> {
        let (mut shell, mut energy, mut cut) =
            (MeshBuf::default(), MeshBuf::default(), MeshBuf::default());
        self.emit_pbr(
            segment,
            pivot,
            tint,
            &mut shell,
            &mut energy,
            &mut cut,
            present,
            dent,
            selected,
            true,
            false,
            |_| true,
        );
        [
            (Surface::Shell(self.catalog_index()), shell),
            (Surface::Energy(self.catalog_index()), energy),
            (Surface::Cut, cut),
        ]
        .into_iter()
        .filter(|(_, b)| !b.is_empty())
    }

    /// Partitioned VXM2 surface emitter for articulated sub-parts that share one
    /// voxel volume (e.g. Foundry cannon barrels recoiling inside a turret mantlet).
    /// Marks all `present` cells as occupied so internal joint seams never emit
    /// fake `Surface::Cut` scars, while emitting only triangles and real blast
    /// cuts belonging to `partition(cell) == want`.
    #[allow(clippy::too_many_arguments)]
    pub fn pbr_surfaces_partitioned_by(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        present: impl Fn(Cell) -> bool,
        partition: impl Fn(Cell) -> u8,
        want: u8,
        dent: impl Fn(Cell) -> f32,
    ) -> impl Iterator<Item = (Surface, MeshBuf)> {
        let (mut shell, mut energy, mut cut) =
            (MeshBuf::default(), MeshBuf::default(), MeshBuf::default());
        self.emit_pbr(
            segment,
            pivot,
            tint,
            &mut shell,
            &mut energy,
            &mut cut,
            present,
            dent,
            None,
            true,
            true,
            |cell| partition(cell) == want,
        );
        [
            (Surface::Shell(self.catalog_index()), shell),
            (Surface::Energy(self.catalog_index()), energy),
            (Surface::Cut, cut),
        ]
        .into_iter()
        .filter(|(_, b)| !b.is_empty())
    }

    /// Single-pass multi-partition VXM2 surface emitter for articulated sub-parts
    /// sharing one voxel volume (`part_count` in `1..=4`, e.g. `[Turret, Cannon0, Cannon1]`
    /// or `[Hull, Drum, Mast, Bore]`), scanning `rigid.cells` and `intact.tris` / CSR
    /// owners once and reusing thread-local `Scratch` remap storage without repeated
    /// `vec![u32::MAX; ...]` or `HashMap` allocations across sub-parts.
    #[allow(clippy::too_many_arguments)]
    pub fn pbr_surfaces_partitioned_multi(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        present: impl Fn(Cell) -> bool,
        partition: impl Fn(Cell) -> u8,
        part_count: usize,
        want_mask: u8,
        dent: impl Fn(Cell) -> f32,
    ) -> [Vec<(Surface, MeshBuf)>; 4] {
        let mut out: [Vec<(Surface, MeshBuf)>; 4] = std::array::from_fn(|_| Vec::new());
        let k_count = part_count.clamp(1, 4);
        let active_mask = want_mask & (((1u16 << k_count) - 1) as u8);
        if active_mask == 0 {
            return out;
        }
        let Some(pbr) = &self.pbr else {
            return out;
        };
        let group_idx = segment.map_or(0, |s| s.saturating_add(1));
        let Some(rigid) = self.groups.get(group_idx) else {
            return out;
        };
        let pgroup = &pbr.groups[group_idx];
        let split = if segment.is_none() { self.turret_y } else { 0 };
        let pivot_v = Vec3::from(pivot);
        let [nx_u8, ny_u8, nz_u8] = rigid.origin;
        let [nx, ny, _] = rigid.origin.map(usize::from);
        let grid = &pgroup.cell_grid;

        let mut present_cells = [0usize; 2];
        let mut any_dented = false;
        let mut scratch = Scratch::acquire(rigid.cells.len());
        {
            let Scratch {
                state,
                touched: sel_owners,
                ..
            } = &mut scratch;
            for (i, &(p, _)) in rigid.cells.iter().enumerate() {
                if state[i] == MISSING && present(p) {
                    let d = dent(p).clamp(0., 1.);
                    any_dented |= d > 0.;
                    state[i] = d;
                    present_cells[usize::from(p[1] < split)] += 1;
                    sel_owners.push(i);
                }
            }
        }

        let pristine =
            (0..2).all(|i| present_cells[i] == 0 || present_cells[i] == rigid.frame_cells[i]);
        let peak = tint.into_iter().fold(0.001_f32, f32::max);
        let team_srgb = tint.map(|v| {
            let c = (v / peak).clamp(0.0, 1.0);
            let p = c * (0.45 + 0.55 * c);
            0.20 + 0.80 * p
        });
        let team_col = look::to_linear(team_srgb);

        let mut pbr_bufs: [MeshBuf; 4] = std::array::from_fn(|_| MeshBuf::default());
        let mut energy_bufs: [MeshBuf; 4] = std::array::from_fn(|_| MeshBuf::default());
        let mut scar_bufs: [MeshBuf; 4] = std::array::from_fn(|_| MeshBuf::default());

        if let Some(intact) = &pgroup.intact {
            let any_present = present_cells[0] > 0 || present_cells[1] > 0;
            if !any_dented && pristine && any_present {
                let emit_layer = if split == 0 {
                    [present_cells[0] > 0, false]
                } else {
                    [present_cells[1] > 0, present_cells[0] > 0]
                };
                let both_layers = emit_layer[0] && emit_layer[1];
                let stride = if both_layers { 4 } else { 2 };
                let needed = intact.vertices.len() * k_count * stride;
                if scratch.dense_remap.len() < needed {
                    scratch.dense_remap.resize(needed, u32::MAX);
                }
                let Scratch {
                    dense_remap,
                    dense_touched,
                    energy_remap,
                    ..
                } = &mut scratch;

                for tri in intact.tris.iter() {
                    if !emit_layer[usize::from(tri.layer)] {
                        continue;
                    }
                    let cell =
                        intact_tri_cell(tri, &intact.vertices, split, rigid.origin, grid);
                    let part = usize::from(partition(cell));
                    if part >= k_count || (active_mask & (1u8 << part)) == 0 {
                        continue;
                    }
                    let below_split = split != 0 && tri.layer == 0;
                    let team_tinted = (tri.flags & TEAM_TINT_FLAG) != 0;
                    let base_col = if team_tinted {
                        team_col
                    } else {
                        [1.0, 1.0, 1.0, 1.0]
                    };
                    if (tri.flags & ENERGY_SHIELD_FLAG) != 0 {
                        let ebuf = &mut energy_bufs[part];
                        let mut out_tri = [0u32; 3];
                        for (corner, &vi) in tri.v.iter().enumerate() {
                            let key = (vi << 4)
                                | ((part as u32) << 2)
                                | (u32::from(below_split) << 1)
                                | u32::from(team_tinted);
                            let slot = energy_remap.entry(key).or_insert(u32::MAX);
                            if *slot != u32::MAX {
                                out_tri[corner] = *slot;
                                continue;
                            }
                            let v = intact.vertices[vi as usize];
                            let emitted_idx = ebuf.pos.len() as u32;
                            ebuf.pos.push((Vec3::from(v.pos) - pivot_v).to_array());
                            ebuf.nrm.push(v.nrm);
                            ebuf.uv.push(v.uv);
                            ebuf.tan.push(v.tan);
                            ebuf.col.push(base_col);
                            *slot = emitted_idx;
                            out_tri[corner] = emitted_idx;
                        }
                        ebuf.idx.extend_from_slice(&out_tri);
                        continue;
                    }
                    let pbuf = &mut pbr_bufs[part];
                    let mut out_tri = [0u32; 3];
                    for (corner, &vi) in tri.v.iter().enumerate() {
                        let sub = if stride == 4 {
                            (usize::from(below_split) << 1) | usize::from(team_tinted)
                        } else {
                            usize::from(team_tinted)
                        };
                        let idx = ((vi as usize) * k_count + part) * stride + sub;
                        let cur = dense_remap[idx];
                        if cur != u32::MAX {
                            out_tri[corner] = cur;
                            continue;
                        }
                        let v = intact.vertices[vi as usize];
                        let emitted_idx = pbuf.pos.len() as u32;
                        pbuf.pos.push((Vec3::from(v.pos) - pivot_v).to_array());
                        pbuf.nrm.push(v.nrm);
                        pbuf.uv.push(v.uv);
                        pbuf.tan.push(v.tan);
                        pbuf.col.push(base_col);
                        dense_remap[idx] = emitted_idx;
                        dense_touched.push(idx);
                        out_tri[corner] = emitted_idx;
                    }
                    pbuf.idx.extend_from_slice(&out_tri);
                }
                scratch.release();
                let cat = self.catalog_index();
                for p in 0..k_count {
                    if (active_mask & (1u8 << p)) == 0 {
                        continue;
                    }
                    let sbuf = std::mem::take(&mut pbr_bufs[p]);
                    let ebuf = std::mem::take(&mut energy_bufs[p]);
                    if !sbuf.is_empty() {
                        out[p].push((Surface::Shell(cat), sbuf));
                    }
                    if !ebuf.is_empty() {
                        out[p].push((Surface::Energy(cat), ebuf));
                    }
                }
                return out;
            }
        }

        // CSR damaged/dented single-pass multi-partition fallback.
        {
            let Scratch {
                state,
                touched: sel_owners,
                masks,
                dense_remap,
                dense_touched,
                energy_remap,
                ..
            } = &mut scratch;

            if !pristine {
                let mut corners: [HashMap<(Cell, bool), (u32, u32)>; 4] =
                    std::array::from_fn(|_| HashMap::new());
                let mut keys: [Vec<(Cell, bool)>; 4] = std::array::from_fn(|_| Vec::new());
                for &i in sel_owners.iter() {
                    let mask = open_mask(rigid, i, split, |j| state[j] >= 0.);
                    masks[i] = mask;
                    if mask == 0 {
                        continue;
                    }
                    let (cell, code) = rigid.cells[i];
                    let part = usize::from(partition(cell));
                    if part >= k_count || (active_mask & (1u8 << part)) == 0 {
                        continue;
                    }
                    let role = code & 15;
                    let depth = pgroup.depth[i];
                    let weight = 82 + 5 * mask.count_ones() - 9 * u32::from(depth);
                    let sbuf = &mut scar_bufs[part];
                    for side in 0..6 {
                        if mask & (1 << side) == 0 {
                            continue;
                        }
                        let base = sbuf.pos.len();
                        emit_scar_quad(sbuf, cell, side, pivot_v, [1.; 4], self.mm, role, depth);
                        for &p in &sbuf.pos[base..] {
                            let key = (
                                (Vec3::from(p) + pivot_v)
                                    .to_array()
                                    .map(|x| x.round() as u8),
                                cell[1] < split,
                            );
                            let entry = corners[part].entry(key).or_default();
                            entry.0 += weight;
                            entry.1 += 1;
                            keys[part].push(key);
                        }
                    }
                }
                for p in 0..k_count {
                    if (active_mask & (1u8 << p)) == 0 {
                        continue;
                    }
                    for (col, key) in scar_bufs[p].col.iter_mut().zip(&keys[p]) {
                        let (sum, count) = corners[p][key];
                        let v = sum as f32 / (100 * count) as f32;
                        *col = [col[0] * v, col[1] * v, col[2] * v, 1.];
                    }
                }
            }

            let smooth_vertex_dent = |pos: [f32; 3], below_split: bool, fallback: f32| -> f32 {
                if !any_dented {
                    return 0.0;
                }
                let mut sum = 0.0f32;
                let mut count = 0u32;
                let probe = |v: f32, lim: u8| -> (u8, u8) {
                    let max_c = f32::from(lim.saturating_sub(1));
                    let lo = (v - 0.06).floor().clamp(0.0, max_c) as u8;
                    let hi = (v + 0.06).floor().clamp(0.0, max_c) as u8;
                    (lo, hi)
                };
                let (x0, x1) = probe(pos[0], nx_u8);
                let (y0, y1) = probe(pos[1], ny_u8);
                let (z0, z1) = probe(pos[2], nz_u8);
                for x in x0..=x1 {
                    for y in y0..=y1 {
                        if split != 0 && (y < split) != below_split {
                            continue;
                        }
                        for z in z0..=z1 {
                            let owner =
                                grid[usize::from(x) + nx * (usize::from(y) + ny * usize::from(z))];
                            if owner != OUTSIDE {
                                let sd = state[usize::from(owner)];
                                if sd >= 0.0 {
                                    sum += sd;
                                    count += 1;
                                }
                            }
                        }
                    }
                }
                if count > 0 {
                    sum / (count as f32)
                } else {
                    fallback
                }
            };

            let both_layers = present_cells[0] > 0 && present_cells[1] > 0;
            let stride = if both_layers { 4 } else { 2 };
            let needed = pgroup.vertices.len() * k_count * stride;
            if dense_remap.len() < needed {
                dense_remap.resize(needed, u32::MAX);
            }
            let mut dented_verts: [Vec<(usize, ([u32; 3], bool))>; 4] =
                std::array::from_fn(|_| Vec::new());
            let mut dent_shared: [HashMap<([u32; 3], bool), (Vec3, f32)>; 4] =
                std::array::from_fn(|_| HashMap::new());
            let mut rims = HashMap::new();

            for &owner_idx in sel_owners.iter() {
                let d = state[owner_idx];
                if d < 0.0 {
                    continue;
                }
                let cell = rigid.cells[owner_idx].0;
                let part = usize::from(partition(cell));
                if part >= k_count || (active_mask & (1u8 << part)) == 0 {
                    continue;
                }
                let tri_start = pgroup.owner_offsets[owner_idx] as usize;
                let tri_end = pgroup.owner_offsets[owner_idx + 1] as usize;
                if tri_start == tri_end {
                    continue;
                }
                let below_split = cell[1] < split;
                for tri in &pgroup.tris[tri_start..tri_end] {
                    let team_tinted = (tri.flags & TEAM_TINT_FLAG) != 0;
                    let base_col = if team_tinted {
                        team_col
                    } else {
                        [1.0, 1.0, 1.0, 1.0]
                    };
                    if (tri.flags & ENERGY_SHIELD_FLAG) != 0 {
                        let ebuf = &mut energy_bufs[part];
                        let mut out_tri = [0u32; 3];
                        for (corner, &vi) in tri.v.iter().enumerate() {
                            let key = (vi << 4)
                                | ((part as u32) << 2)
                                | (u32::from(below_split) << 1)
                                | u32::from(team_tinted);
                            let slot = energy_remap.entry(key).or_insert(u32::MAX);
                            if *slot != u32::MAX {
                                out_tri[corner] = *slot;
                                continue;
                            }
                            let v = pgroup.vertices[vi as usize];
                            let emitted_idx = ebuf.pos.len() as u32;
                            ebuf.pos.push((Vec3::from(v.pos) - pivot_v).to_array());
                            ebuf.nrm.push(v.nrm);
                            ebuf.uv.push(v.uv);
                            ebuf.tan.push(v.tan);
                            ebuf.col.push(base_col);
                            *slot = emitted_idx;
                            out_tri[corner] = emitted_idx;
                        }
                        ebuf.idx.extend_from_slice(&out_tri);
                        continue;
                    }
                    let pbuf = &mut pbr_bufs[part];
                    let mut out_tri = [0u32; 3];
                    for (corner, &vi) in tri.v.iter().enumerate() {
                        let sub = if stride == 4 {
                            (usize::from(below_split) << 1) | usize::from(team_tinted)
                        } else {
                            usize::from(team_tinted)
                        };
                        let idx = ((vi as usize) * k_count + part) * stride + sub;
                        let cur = dense_remap[idx];
                        if cur != u32::MAX {
                            out_tri[corner] = cur;
                            continue;
                        }
                        let v = pgroup.vertices[vi as usize];
                        let rim = if pristine {
                            0.
                        } else {
                            *rims
                                .entry((pos_key(v.pos), below_split))
                                .or_insert_with(|| {
                                    pgroup.rim(v.pos, below_split, split, rigid.origin, masks)
                                })
                        };
                        let vd = smooth_vertex_dent(v.pos, below_split, d) * (1. - rim);
                        let pos = (Vec3::from(v.pos) - pivot_v).to_array();
                        let mut col = if vd > 0.0 {
                            [
                                base_col[0] * (1.0 - 0.42 * vd),
                                base_col[1] * (1.0 - 0.46 * vd),
                                base_col[2] * (1.0 - 0.50 * vd),
                                1.0,
                            ]
                        } else {
                            base_col
                        };
                        let emitted_idx = pbuf.pos.len() as u32;
                        pbuf.pos.push(pos);
                        pbuf.nrm.push(v.nrm);
                        pbuf.uv.push(v.uv);
                        pbuf.tan.push(v.tan);
                        if rim > 0. {
                            pbr_cut::scorch(&mut col, rim);
                            let i = emitted_idx as usize;
                            pbuf.scars.push((i..i + 1, rim));
                        }
                        pbuf.col.push(col);
                        if vd > 0.0 {
                            let key = (pos_key(v.pos), below_split);
                            let entry = dent_shared[part].entry(key).or_insert((Vec3::ZERO, 0.0));
                            entry.0 += Vec3::from(v.nrm);
                            entry.1 = entry.1.max(vd);
                            dented_verts[part].push((emitted_idx as usize, key));
                        }
                        dense_remap[idx] = emitted_idx;
                        dense_touched.push(idx);
                        out_tri[corner] = emitted_idx;
                    }
                    pbuf.idx.extend_from_slice(&out_tri);
                }
            }
            for p in 0..k_count {
                for (idx, key) in &dented_verts[p] {
                    let (n_sum, strength) = dent_shared[p][key];
                    let delta = n_sum.normalize_or_zero() * (strength * 0.055);
                    pbr_bufs[p].pos[*idx] = (Vec3::from(pbr_bufs[p].pos[*idx]) - delta).to_array();
                }
            }
        }
        scratch.release();

        let cat = self.catalog_index();
        for p in 0..k_count {
            if (active_mask & (1u8 << p)) == 0 {
                continue;
            }
            let sbuf = std::mem::take(&mut pbr_bufs[p]);
            let ebuf = std::mem::take(&mut energy_bufs[p]);
            let cbuf = std::mem::take(&mut scar_bufs[p]);
            if !sbuf.is_empty() {
                out[p].push((Surface::Shell(cat), sbuf));
            }
            if !ebuf.is_empty() {
                out[p].push((Surface::Energy(cat), ebuf));
            }
            if !cbuf.is_empty() {
                out[p].push((Surface::Cut, cbuf));
            }
        }
        out
    }

    /// Compatibility adapter for callers that still expect tagged scar spans.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_pbr(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        shell: &mut MeshBuf,
        scars: &mut MeshBuf,
        present: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
        selected: Option<&[Cell]>,
    ) {
        let start = scars.pos.len();
        let mut energy = MeshBuf::default();
        self.emit_pbr(
            segment,
            pivot,
            tint,
            shell,
            &mut energy,
            scars,
            present,
            dent,
            selected,
            false,
            false,
            |_| true,
        );
        for i in (start..scars.pos.len()).step_by(SCAR_FACE_VERTS) {
            scars.scars.push((i..i + SCAR_FACE_VERTS, 0.));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_pbr(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        pbr_buf: &mut MeshBuf,
        energy_buf: &mut MeshBuf,
        scar_buf: &mut MeshBuf,
        present: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
        selected: Option<&[Cell]>,
        record_rims: bool,
        partitioned: bool,
        want_cell: impl Fn(Cell) -> bool,
    ) {
        let Some(pbr) = &self.pbr else {
            return;
        };
        let group_idx = segment.map_or(0, |s| s.saturating_add(1));
        let Some(rigid) = self.groups.get(group_idx) else {
            return;
        };
        let pgroup = &pbr.groups[group_idx];
        let split = if segment.is_none() { self.turret_y } else { 0 };
        let pivot_v = Vec3::from(pivot);
        let [nx_u8, ny_u8, nz_u8] = rigid.origin;
        let [nx, ny, nz] = rigid.origin.map(usize::from);
        let grid = &pgroup.cell_grid;

        let mut present_cells = [0usize; 2];
        let mut any_dented = false;
        let mut scratch = Scratch::acquire(rigid.cells.len());
        {
            let Scratch {
                state,
                touched: sel_owners,
                ..
            } = &mut scratch;
            let mut mark = |idx: usize, p: Cell| {
                if state[idx] == MISSING && present(p) {
                    let d = dent(p).clamp(0., 1.);
                    any_dented |= d > 0.;
                    state[idx] = d;
                    present_cells[usize::from(p[1] < split)] += 1;
                    sel_owners.push(idx);
                }
            };
            if let Some(sel) = selected {
                for &p in sel {
                    let [x, y, z] = p.map(usize::from);
                    if x < nx && y < ny && z < nz {
                        let owner = grid[x + nx * (y + ny * z)];
                        if owner != OUTSIDE {
                            mark(owner as usize, p);
                        }
                    }
                }
            } else {
                for (i, &(p, _)) in rigid.cells.iter().enumerate() {
                    mark(i, p);
                }
            }
        }

        let pristine =
            (0..2).all(|i| present_cells[i] == 0 || present_cells[i] == rigid.frame_cells[i]);

        // Vivid linear team accent multiplier for triangles flagged `team_tintable`
        // (matches `polygon.rs::team_colours` contrast on neutral light-silver panels).
        let peak = tint.into_iter().fold(0.001_f32, f32::max);
        let team_srgb = tint.map(|v| {
            let c = (v / peak).clamp(0.0, 1.0);
            let p = c * (0.45 + 0.55 * c);
            0.20 + 0.80 * p
        });
        let team_col = look::to_linear(team_srgb);

        // VXM2 v3 unsliced intact fast-path: emit directly from `IntactGroup` when all
        // cells of the requested layer(s) are present with zero denting and no fragment
        // selection; seamlessly falls back to CSR owner-sliced + torn-lip breach on hit.
        if let Some(intact) = &pgroup.intact {
            let any_present = present_cells[0] > 0 || present_cells[1] > 0;
            if selected.is_none() && !any_dented && pristine && any_present {
                let emit_layer = if split == 0 {
                    [present_cells[0] > 0, false]
                } else {
                    [present_cells[1] > 0, present_cells[0] > 0]
                };
                let both_layers = emit_layer[0] && emit_layer[1];
                let stride = if both_layers { 4 } else { 2 };
                let needed = intact.vertices.len() * stride;
                if scratch.dense_remap.len() < needed {
                    scratch.dense_remap.resize(needed, u32::MAX);
                }
                {
                    let Scratch {
                        dense_remap,
                        dense_touched,
                        energy_remap,
                        ..
                    } = &mut scratch;
                    for tri in intact.tris.iter() {
                        if !emit_layer[usize::from(tri.layer)] {
                            continue;
                        }
                        if partitioned {
                            let cell = intact_tri_cell(
                                tri,
                                &intact.vertices,
                                split,
                                rigid.origin,
                                grid,
                            );
                            if !want_cell(cell) {
                                continue;
                            }
                        }
                        let below_split = split != 0 && tri.layer == 0;
                        let team_tinted = (tri.flags & TEAM_TINT_FLAG) != 0;
                        let base_col = if team_tinted {
                            team_col
                        } else {
                            [1.0, 1.0, 1.0, 1.0]
                        };
                        if (tri.flags & ENERGY_SHIELD_FLAG) != 0 {
                            let mut out_tri = [0u32; 3];
                            for (corner, &vi) in tri.v.iter().enumerate() {
                                let key = (vi << 2)
                                    | (u32::from(below_split) << 1)
                                    | u32::from(team_tinted);
                                let slot = energy_remap.entry(key).or_insert(u32::MAX);
                                if *slot != u32::MAX {
                                    out_tri[corner] = *slot;
                                    continue;
                                }
                                let v = intact.vertices[vi as usize];
                                let emitted_idx = energy_buf.pos.len() as u32;
                                energy_buf.pos.push((Vec3::from(v.pos) - pivot_v).to_array());
                                energy_buf.nrm.push(v.nrm);
                                energy_buf.uv.push(v.uv);
                                energy_buf.tan.push(v.tan);
                                energy_buf.col.push(base_col);
                                *slot = emitted_idx;
                                out_tri[corner] = emitted_idx;
                            }
                            energy_buf.idx.extend_from_slice(&out_tri);
                            continue;
                        }
                        let mut out_tri = [0u32; 3];
                        for (corner, &vi) in tri.v.iter().enumerate() {
                            let sub = if stride == 4 {
                                (usize::from(below_split) << 1) | usize::from(team_tinted)
                            } else {
                                usize::from(team_tinted)
                            };
                            let idx = (vi as usize) * stride + sub;
                            let cur = dense_remap[idx];
                            if cur != u32::MAX {
                                out_tri[corner] = cur;
                                continue;
                            }
                            let v = intact.vertices[vi as usize];
                            let emitted_idx = pbr_buf.pos.len() as u32;
                            pbr_buf.pos.push((Vec3::from(v.pos) - pivot_v).to_array());
                            pbr_buf.nrm.push(v.nrm);
                            pbr_buf.uv.push(v.uv);
                            pbr_buf.tan.push(v.tan);
                            pbr_buf.col.push(base_col);
                            dense_remap[idx] = emitted_idx;
                            dense_touched.push(idx);
                            out_tri[corner] = emitted_idx;
                        }
                        pbr_buf.idx.extend_from_slice(&out_tri);
                    }
                }
                scratch.release();
                return;
            }
        }

        let mut dented_verts: Vec<(usize, ([u32; 3], bool))> = Vec::new();
        let mut dent_shared: HashMap<([u32; 3], bool), (Vec3, f32)> = HashMap::new();
        {
            let Scratch {
                state,
                touched: sel_owners,
                masks,
                sparse,
                dense_remap,
                dense_touched,
                energy_remap,
            } = &mut scratch;

            if !pristine {
                // Sum integer weights on original lattice corners. All incident
                // faces in one layer receive exactly the same modulation.
                let mut corners = HashMap::<(Cell, bool), (u32, u32)>::new();
                let start = scar_buf.pos.len();
                let mut keys = Vec::new();
                for &i in sel_owners.iter() {
                    let mask = open_mask(rigid, i, split, |j| state[j] >= 0.);
                    masks[i] = mask;
                    let (cell, code) = rigid.cells[i];
                    if mask == 0 || (partitioned && !want_cell(cell)) {
                        continue;
                    }
                    let role = code & 15;
                    let depth = pgroup.depth[i];
                    let weight = 82 + 5 * mask.count_ones() - 9 * u32::from(depth);
                    for side in 0..6 {
                        if mask & (1 << side) == 0 {
                            continue;
                        }
                        let base = scar_buf.pos.len();
                        emit_scar_quad(scar_buf, cell, side, pivot_v, [1.; 4], self.mm, role, depth);
                        for &p in &scar_buf.pos[base..] {
                            let key = (
                                (Vec3::from(p) + pivot_v)
                                    .to_array()
                                    .map(|x| x.round() as u8),
                                cell[1] < split,
                            );
                            let entry = corners.entry(key).or_default();
                            entry.0 += weight;
                            entry.1 += 1;
                            keys.push(key);
                        }
                    }
                }
                for (col, key) in scar_buf.col[start..].iter_mut().zip(keys) {
                    let (sum, count) = corners[&key];
                    let v = sum as f32 / (100 * count) as f32;
                    *col = [col[0] * v, col[1] * v, col[2] * v, 1.];
                }
            }

            // Smooth O(1) spatial dent lookup so vertices lying on sliced voxel-plane
            // seams share identical displacement and scorch shading across adjacent
            // triangles without binary searches.
            let smooth_vertex_dent = |pos: [f32; 3], below_split: bool, fallback: f32| -> f32 {
                if !any_dented {
                    return 0.0;
                }
                let mut sum = 0.0f32;
                let mut count = 0u32;
                let probe = |v: f32, lim: u8| -> (u8, u8) {
                    let max_c = f32::from(lim.saturating_sub(1));
                    let lo = (v - 0.06).floor().clamp(0.0, max_c) as u8;
                    let hi = (v + 0.06).floor().clamp(0.0, max_c) as u8;
                    (lo, hi)
                };
                let (x0, x1) = probe(pos[0], nx_u8);
                let (y0, y1) = probe(pos[1], ny_u8);
                let (z0, z1) = probe(pos[2], nz_u8);
                for x in x0..=x1 {
                    for y in y0..=y1 {
                        if split != 0 && (y < split) != below_split {
                            continue;
                        }
                        for z in z0..=z1 {
                            let owner =
                                grid[usize::from(x) + nx * (usize::from(y) + ny * usize::from(z))];
                            if owner != OUTSIDE {
                                let sd = state[usize::from(owner)];
                                if sd >= 0.0 {
                                    sum += sd;
                                    count += 1;
                                }
                            }
                        }
                    }
                }
                if count > 0 {
                    sum / (count as f32)
                } else {
                    fallback
                }
            };

            let both_layers = present_cells[0] > 0 && present_cells[1] > 0;
            let mut remap = if selected.is_some() || partitioned {
                VertexRemap::Sparse(std::mem::take(sparse))
            } else {
                let stride = if both_layers { 4 } else { 2 };
                let needed = pgroup.vertices.len() * stride;
                if dense_remap.len() < needed {
                    dense_remap.resize(needed, u32::MAX);
                }
                VertexRemap::Dense {
                    table: std::mem::take(dense_remap),
                    touched: std::mem::take(dense_touched),
                    stride,
                }
            };

            let mut rims = HashMap::new();
            let mut emit_owner = |owner_idx: usize| {
                let d = state[owner_idx];
                if d < 0.0 {
                    return;
                }
                let tri_start = pgroup.owner_offsets[owner_idx] as usize;
                let tri_end = pgroup.owner_offsets[owner_idx + 1] as usize;
                if tri_start == tri_end {
                    return;
                }
                let below_split = rigid.cells[owner_idx].0[1] < split;
                for tri in &pgroup.tris[tri_start..tri_end] {
                    let team_tinted = (tri.flags & TEAM_TINT_FLAG) != 0;
                    let base_col = if team_tinted {
                        team_col
                    } else {
                        [1.0, 1.0, 1.0, 1.0]
                    };
                    if (tri.flags & ENERGY_SHIELD_FLAG) != 0 {
                        let mut out_tri = [0u32; 3];
                        for (corner, &vi) in tri.v.iter().enumerate() {
                            let key =
                                (vi << 2) | (u32::from(below_split) << 1) | u32::from(team_tinted);
                            let slot = energy_remap.entry(key).or_insert(u32::MAX);
                            if *slot != u32::MAX {
                                out_tri[corner] = *slot;
                                continue;
                            }
                            let v = pgroup.vertices[vi as usize];
                            let emitted_idx = energy_buf.pos.len() as u32;
                            energy_buf.pos.push((Vec3::from(v.pos) - pivot_v).to_array());
                            energy_buf.nrm.push(v.nrm);
                            energy_buf.uv.push(v.uv);
                            energy_buf.tan.push(v.tan);
                            energy_buf.col.push(base_col);
                            *slot = emitted_idx;
                            out_tri[corner] = emitted_idx;
                        }
                        energy_buf.idx.extend_from_slice(&out_tri);
                        continue;
                    }
                    let mut out_tri = [0u32; 3];
                    for (corner, &vi) in tri.v.iter().enumerate() {
                        out_tri[corner] =
                            remap.get_or_insert_with(vi, below_split, team_tinted, || {
                                let v = pgroup.vertices[vi as usize];
                                let rim = if pristine || !record_rims {
                                    0.
                                } else {
                                    *rims.entry((pos_key(v.pos), below_split)).or_insert_with(
                                        || pgroup.rim(v.pos, below_split, split, rigid.origin, masks),
                                    )
                                };
                                let vd = smooth_vertex_dent(v.pos, below_split, d) * (1. - rim);
                                let pos = (Vec3::from(v.pos) - pivot_v).to_array();
                                let mut col = if vd > 0.0 {
                                    [
                                        base_col[0] * (1.0 - 0.42 * vd),
                                        base_col[1] * (1.0 - 0.46 * vd),
                                        base_col[2] * (1.0 - 0.50 * vd),
                                        1.0,
                                    ]
                                } else {
                                    base_col
                                };
                                let emitted_idx = pbr_buf.pos.len() as u32;
                                pbr_buf.pos.push(pos);
                                pbr_buf.nrm.push(v.nrm);
                                pbr_buf.uv.push(v.uv);
                                pbr_buf.tan.push(v.tan);
                                if rim > 0. {
                                    pbr_cut::scorch(&mut col, rim);
                                    if record_rims {
                                        let i = emitted_idx as usize;
                                        pbr_buf.scars.push((i..i + 1, rim));
                                    }
                                }
                                pbr_buf.col.push(col);
                                if vd > 0.0 {
                                    let key = (pos_key(v.pos), below_split);
                                    let entry =
                                        dent_shared.entry(key).or_insert((Vec3::ZERO, 0.0));
                                    entry.0 += Vec3::from(v.nrm);
                                    entry.1 = entry.1.max(vd);
                                    dented_verts.push((emitted_idx as usize, key));
                                }
                                emitted_idx
                            });
                    }
                    pbr_buf.idx.extend_from_slice(&out_tri);
                }
            };

            for &i in sel_owners.iter() {
                if !partitioned || want_cell(rigid.cells[i].0) {
                    emit_owner(i);
                }
            }
            match remap {
                VertexRemap::Sparse(map) => *sparse = map,
                VertexRemap::Dense { table, touched, .. } => {
                    *dense_remap = table;
                    *dense_touched = touched;
                }
            }
        }
        scratch.release();

        // Displace coincident dented positions along their shared averaged
        // normal so hard-edge split vertices never crack open under blast denting.
        for (idx, key) in dented_verts {
            let (n_sum, strength) = dent_shared[&key];
            let delta = n_sum.normalize_or_zero() * (strength * 0.055);
            pbr_buf.pos[idx] = (Vec3::from(pbr_buf.pos[idx]) - delta).to_array();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::polygon::View;

    struct TestVxm2Opts {
        mm: u16,
        turret_y: u8,
        emissive_strength: f32,
        albedo: Vec<u8>,
        normal: Vec<u8>,
        orm: Vec<u8>,
        emissive: Vec<u8>,
        verts: Vec<PbrVertex>,
        tris: Vec<([u32; 3], u16, u8, u8)>,
    }

    impl Default for TestVxm2Opts {
        fn default() -> Self {
            Self {
                mm: 200,
                turret_y: 1,
                emissive_strength: 4.5,
                albedo: qoi::encode_rgba(16, 16, &[140, 150, 165, 255].repeat(256)),
                normal: qoi::encode_rgba(16, 16, &[128, 128, 255, 255].repeat(256)),
                orm: qoi::encode_rgba(16, 16, &[220, 120, 180, 255].repeat(256)),
                emissive: qoi::encode_rgba(16, 16, &[0, 210, 255, 255].repeat(256)),
                verts: vec![
                    PbrVertex {
                        pos: [0.0, 1.0, 0.0],
                        nrm: [0.0, 0.0, 1.0],
                        uv: [0.0, 0.0],
                        tan: [1.0, 0.0, 0.0, 1.0],
                    },
                    PbrVertex {
                        pos: [0.0, 0.0, 0.0],
                        nrm: [0.0, 0.0, 1.0],
                        uv: [1.0, 0.0],
                        tan: [1.0, 0.0, 0.0, 1.0],
                    },
                    PbrVertex {
                        pos: [1.0, 1.0, 0.0],
                        nrm: [0.0, 0.0, 1.0],
                        uv: [1.0, 1.0],
                        tan: [1.0, 0.0, 0.0, 1.0],
                    },
                    PbrVertex {
                        pos: [0.0, 2.0, 0.0],
                        nrm: [0.0, 0.0, 1.0],
                        uv: [0.0, 1.0],
                        tan: [1.0, 0.0, 0.0, 1.0],
                    },
                ],
                tris: vec![([0, 1, 2], 0, 0, 0), ([0, 2, 3], 2, 1, 0)],
            }
        }
    }

    fn build_custom_vxm2(opts: &TestVxm2Opts) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(1); // version
        out.push(1); // flags: has_emissive
        out.extend_from_slice(&opts.mm.to_le_bytes());
        out.push(opts.turret_y);
        out.push(1); // frame_count
        out.extend_from_slice(&opts.emissive_strength.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes()); // roughness_scale
        out.extend_from_slice(&1.0f32.to_le_bytes()); // metallic_scale
        let title = b"Behemoth T-3000";
        out.push(title.len() as u8);
        out.extend_from_slice(title);
        let call = b"BHM-3K";
        out.push(call.len() as u8);
        out.extend_from_slice(call);

        for blob in [&opts.albedo, &opts.normal, &opts.orm, &opts.emissive] {
            out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
            out.extend_from_slice(blob);
        }

        // Frame 0: 2x2x1 (cells (0,0,0), (1,0,0), (0,1,0), (1,1,0))
        out.extend_from_slice(&[2u8, 2, 1]);
        out.extend_from_slice(&4u16.to_le_bytes());
        for y in 0..2u32 {
            for x in 0..2u32 {
                let idx = y * 2 + x;
                out.extend_from_slice(&idx.to_le_bytes());
                out.push((1u8 << 4) | 1u8); // finish=1, role=armour
            }
        }
        out.extend_from_slice(&(opts.verts.len() as u32).to_le_bytes());
        for v in &opts.verts {
            for f in v.pos {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.nrm {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.uv {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.tan {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        out.extend_from_slice(&(opts.tris.len() as u32).to_le_bytes());
        for &(v, owner, layer, flags) in &opts.tris {
            for vi in v {
                out.extend_from_slice(&vi.to_le_bytes());
            }
            out.extend_from_slice(&owner.to_le_bytes());
            out.push(layer);
            out.push(flags);
        }
        out
    }

    fn build_test_vxm2(turret_y: u8) -> Vec<u8> {
        let mut opts = TestVxm2Opts {
            turret_y,
            ..Default::default()
        };
        opts.tris = vec![
            ([0, 1, 2], 0, 0, 0),
            ([0, 2, 3], 2, u8::from(turret_y > 0), 0),
        ];
        build_custom_vxm2(&opts)
    }

    fn make_solid_qoi(dim: u32) -> Vec<u8> {
        let total = (dim as usize) * (dim as usize);
        let mut out = Vec::with_capacity(14 + total / 62 + 16);
        out.extend_from_slice(b"qoif");
        out.extend_from_slice(&dim.to_be_bytes());
        out.extend_from_slice(&dim.to_be_bytes());
        out.push(4);
        out.push(0);
        out.push(0xFF);
        out.extend_from_slice(&[128, 128, 128, 255]);
        let mut rem = total - 1;
        while rem > 0 {
            let chunk = rem.min(62);
            out.push(0xC0 | ((chunk - 1) as u8));
            rem -= chunk;
        }
        out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        out
    }

    #[test]
    fn vxm2_parses_draws_pristine_damaged_scars_and_cells_view() {
        let bytes = build_test_vxm2(1);
        let pack = Pack::parse(bytes.into_boxed_slice()).expect("valid VXM2 must parse");
        assert!(pack.is_pbr());
        let tex = pack.pbr_textures().unwrap();
        assert_eq!(tex.emissive_strength, 4.5);
        assert!(tex.normal.is_some());
        assert!(tex.orm.is_some());
        assert!(tex.emissive_qoi.is_some());

        // Pristine lower layer (y < 1) emits tri 0 and zero scars.
        let mut pbr_buf = MeshBuf::default();
        let mut scar_buf = MeshBuf::default();
        pack.draw_pbr(
            None,
            [1.0, 0.0, 0.5],
            [0.2; 3],
            &mut pbr_buf,
            &mut scar_buf,
            |p| p[1] == 0,
            |_| 0.0,
            None,
        );
        assert_eq!(pbr_buf.idx.len(), 3);
        assert!(scar_buf.idx.is_empty());

        // Damaged lower layer: cell (1,0,0) blasted away -> tri 0 remains + 1 exposed steel scar cap on +X of (0,0,0)!
        let mut pbr_dmg = MeshBuf::default();
        let mut scar_dmg = MeshBuf::default();
        pack.draw_pbr(
            None,
            [1.0, 0.0, 0.5],
            [0.2; 3],
            &mut pbr_dmg,
            &mut scar_dmg,
            |p| p == [0, 0, 0],
            |_| 0.4,
            None,
        );
        assert_eq!(pbr_dmg.idx.len(), 3);
        assert!(
            pbr_dmg.scars.is_empty(),
            "PBR mesh must not push procedural finish_damage scars"
        );
        assert!(
            pbr_dmg.col.iter().all(|c| c[0] > 0.5),
            "dented PBR vertex colour must stay legible"
        );
        assert_eq!(scar_dmg.idx.len(), 30); // 5 quads (1 recessed bulkhead + 4 torn lips) = 10 tris = 30 indices
        assert_eq!(scar_dmg.pos.len(), SCAR_FACE_VERTS);
        assert_eq!(scar_dmg.scars.len(), 1);
        // Scar quad UVs stay cleanly inside TL quadrant [0.02..0.48] at 4-cell physical scale (0.46/4 = 0.115)
        let uv_span_u = scar_dmg
            .uv
            .iter()
            .map(|u| u[0])
            .fold(f32::NEG_INFINITY, f32::max)
            - scar_dmg
                .uv
                .iter()
                .map(|u| u[0])
                .fold(f32::INFINITY, f32::min);
        assert!(
            (uv_span_u - 0.46 / 4.0).abs() < 1e-5,
            "scar quad UV span={uv_span_u}"
        );
        // Recessed bulkhead on +X of cell (0,0,0) with pivot_x=1.0 is recessed -0.10 inward;
        // outer torn-armor lip meets the adjacent cap boundary at x = 0.
        assert!((scar_dmg.pos[0][0] + 0.10).abs() < 1e-5);
        assert!(scar_dmg.pos[4][0].abs() < 1e-5);

        // F3 voxel cells view still works seamlessly.
        let mut cell_bufs = std::array::from_fn(|_| MeshBuf::default());
        pack.draw(
            None,
            [1.0, 0.0, 0.5],
            [0.2; 3],
            &mut cell_bufs,
            |_| true,
            |_| 0.0,
            View::Cells,
        );
        assert!(cell_bufs.iter().any(|b| !b.idx.is_empty()));
        // R1: Pack.data keeps only 4-byte VXM2 magic instead of duplicating full raw file.
        assert_eq!(&*pack.data, MAGIC);
    }

    #[test]
    fn vxm2_r1_preserves_vertex_indexing_and_team_tint_split() {
        // Two triangles sharing vertices 0 and 2 on the same layer (turret_y = 0).
        let bytes = build_test_vxm2(0);
        let pack = Pack::parse(bytes.into_boxed_slice()).expect("valid VXM2");
        let mut pbr_buf = MeshBuf::default();
        let mut scar_buf = MeshBuf::default();
        pack.draw_pbr(
            None,
            [0.0; 3],
            [0.2, 0.5, 0.9],
            &mut pbr_buf,
            &mut scar_buf,
            |_| true,
            |_| 0.0,
            None,
        );
        assert_eq!(pbr_buf.idx.len(), 6, "2 triangles = 6 indices");
        assert_eq!(
            pbr_buf.pos.len(),
            4,
            "shared vertices must be reused via remap table, not duplicated to 6"
        );

        // If tri 1 has TEAM_TINT_FLAG while tri 0 does not, shared verts 0 & 2 split cleanly.
        let mut opts = TestVxm2Opts {
            turret_y: 0,
            ..Default::default()
        };
        opts.tris = vec![([0, 1, 2], 0, 0, 0), ([0, 2, 3], 2, 0, TEAM_TINT_FLAG)];
        let pack_tinted = Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).unwrap();
        let mut pbr_t = MeshBuf::default();
        let mut scar_t = MeshBuf::default();
        pack_tinted.draw_pbr(
            None,
            [0.0; 3],
            [0.1, 0.3, 0.9],
            &mut pbr_t,
            &mut scar_t,
            |_| true,
            |_| 0.0,
            None,
        );
        assert_eq!(pbr_t.idx.len(), 6);
        assert_eq!(pbr_t.pos.len(), 6);
        // Untinted tri stays white; tinted tri gets vivid blue-dominant team colour.
        let untinted_col = pbr_t.col[pbr_t.idx[1] as usize];
        let tinted_col = pbr_t.col[pbr_t.idx[5] as usize];
        assert_eq!(untinted_col, [1.0, 1.0, 1.0, 1.0]);
        assert!(
            tinted_col[2] > tinted_col[0] * 3.0,
            "vivid team tint: {tinted_col:?}"
        );
    }

    #[test]
    fn vxm2_r2_selected_fragment_draws_only_selected_owners_and_hard_edge_dent_stays_welded() {
        // Hard-edge seam: verts 0 and 4 share pos [0,1,0] with different normals (+Z vs +X).
        let mut opts = TestVxm2Opts {
            turret_y: 0,
            ..Default::default()
        };
        opts.verts.push(PbrVertex {
            pos: [0.0, 1.0, 0.0],
            nrm: [1.0, 0.0, 0.0],
            uv: [0.0, 0.0],
            tan: [0.0, 1.0, 0.0, 1.0],
        });
        opts.tris = vec![
            ([0, 1, 2], 0, 0, 0),
            ([4, 1, 2], 0, 0, 0),
            ([0, 2, 3], 2, 0, 0), // owned by cell 2 (0,1,0)
        ];
        let pack = Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).unwrap();

        // Fragment selecting only cell (0,0,0) must emit only owner 0's 2 tris (6 indices)
        // and only exposed scar quads of cell (0,0,0) (+X to (1,0,0) and +Y to (0,1,0) = 2 quads).
        let mut pbr_buf = MeshBuf::default();
        let mut scar_buf = MeshBuf::default();
        pack.draw_pbr(
            None,
            [0.0; 3],
            [0.3; 3],
            &mut pbr_buf,
            &mut scar_buf,
            |p| p == [0, 0, 0],
            |_| 0.5,
            Some(&[[0, 0, 0]]),
        );
        assert_eq!(pbr_buf.idx.len(), 6, "only owner 0's 2 tris emitted");
        assert_eq!(pbr_buf.pos.len(), 4, "4 distinct vertex indices reused");
        assert_eq!(
            scar_buf.scars.len(),
            2,
            "cell (0,0,0) exposes +X and +Y cuts"
        );

        // Coincident hard-edge vertices (tri 0 corner 0 and tri 1 corner 0) must displace identically!
        let p0 = pbr_buf.pos[pbr_buf.idx[0] as usize];
        let p4 = pbr_buf.pos[pbr_buf.idx[3] as usize];
        for a in 0..3 {
            assert!(
                (p0[a] - p4[a]).abs() < 1e-6,
                "coincident hard-edge vertices cracked on dent: p0={p0:?} p4={p4:?}"
            );
        }
    }

    #[test]
    fn vxm2_r3_r4_rejects_invalid_budget_qoi_geometry_and_emissive() {
        // Baseline valid
        assert!(
            Pack::parse(build_custom_vxm2(&TestVxm2Opts::default()).into_boxed_slice()).is_some()
        );

        // Oversized pixel budget: 4096^2 (16,777,216) + 16^2 (256) > 16,777,216
        {
            let mut opts = TestVxm2Opts::default();
            opts.albedo = make_solid_qoi(4096);
            assert!(
                Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none(),
                "must reject texture pixel budget > 4 * 2048 * 2048"
            );
        }

        // Valid QOI header + end marker but corrupted truncated stream
        {
            let mut opts = TestVxm2Opts::default();
            let mut bad = opts.albedo[..14].to_vec();
            bad.extend_from_slice(&[0xFE, 1, 2, 3]);
            bad.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
            opts.albedo = bad;
            assert!(
                Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none(),
                "must reject corrupt QOI stream at parse time"
            );
        }

        // Out-of-bounds vertex position
        {
            let mut opts = TestVxm2Opts::default();
            opts.verts[0].pos = [100.0, 0.0, 0.0];
            assert!(Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none());
        }

        // Degenerate zero normal
        {
            let mut opts = TestVxm2Opts::default();
            opts.verts[0].nrm = [0.0, 0.0, 0.0];
            assert!(Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none());
        }

        // Invalid tangent handedness w = 0.5
        {
            let mut opts = TestVxm2Opts::default();
            opts.verts[0].tan = [1.0, 0.0, 0.0, 0.5];
            assert!(Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none());
        }

        // Invalid tangent xyz length
        {
            let mut opts = TestVxm2Opts::default();
            opts.verts[0].tan = [0.0, 0.0, 0.0, 1.0];
            assert!(Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none());
        }

        // Wrong layer for owner (cell 0 has y=0 < turret_y=1, so layer must be 0, not 1)
        {
            let mut opts = TestVxm2Opts::default();
            opts.tris[0].2 = 1;
            assert!(Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none());
        }

        // Excessive emissive_strength > 24.0
        {
            let mut opts = TestVxm2Opts::default();
            opts.emissive_strength = 25.0;
            assert!(Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).is_none());
        }
    }

    #[test]
    fn rejects_wrong_owner_degenerate_and_parallel_tangent() {
        for case in 0..5 {
            let mut opts = TestVxm2Opts::default();
            match case {
                0 => opts.tris[0].1 = 1, // valid layer, wrong cell
                1 => opts.tris[0].0 = [0, 1, 1],
                2 => opts.verts[0].tan = [0., 0., 1., 1.],
                3 => opts.mm = 201,
                _ => opts.tris[0].1 = 4,
            }
            assert!(
                Pack::parse(build_custom_vxm2(&opts).into()).is_none(),
                "case {case}"
            );
        }
    }

    #[test]
    fn csr_handles_empty_and_last_owner_and_duplicate_selection() {
        let mut opts = TestVxm2Opts::default();
        opts.verts[3].pos = [1., 2., 0.];
        opts.verts.push(PbrVertex {
            pos: [2., 1., 0.],
            ..opts.verts[2]
        });
        opts.tris = vec![([2, 4, 3], 3, 1, 0), ([0, 1, 2], 0, 0, 0)];
        let pack = Pack::parse(build_custom_vxm2(&opts).into()).unwrap();
        let pg = &pack.pbr.as_ref().unwrap().groups[0];
        assert_eq!(&*pg.owner_offsets, &[0, 1, 1, 1, 2]);
        assert_eq!(pack.pbr_section_triangles(None, None), 2);
        assert_eq!(
            pack.pbr_section_triangles(None, Some(&[[1, 0, 0], [1, 1, 0], [255; 3]])),
            1
        );
        let mut buf = MeshBuf::default();
        pack.draw_pbr(
            None,
            [0.; 3],
            [1.; 3],
            &mut buf,
            &mut MeshBuf::default(),
            |_| true,
            |_| 0.,
            Some(&[[1, 1, 0], [1, 1, 0], [255; 3]]),
        );
        assert_eq!(buf.idx, [0, 1, 2]);
        assert_eq!(buf.pos[1], [2., 1., 0.]);
    }

    #[test]
    fn segment_uses_its_own_csr_and_appends_indices_after_existing_geometry() {
        let mut bytes = build_test_vxm2(0);
        // Locate the first frame after the labels and four QOI blobs.
        let mut r = Reader {
            data: &bytes,
            at: 22,
        };
        for _ in 0..2 {
            read_label(&mut r).unwrap();
        }
        for _ in 0..4 {
            let len = r.number().unwrap();
            r.take(len).unwrap();
        }
        let start = r.at;
        bytes[9] = 2;
        bytes.extend_from_within(start..);
        let pack = Pack::parse(bytes.into()).unwrap();
        assert_eq!(pack.pbr_section_triangles(None, None), 4);
        assert_eq!(pack.pbr_section_triangles(Some(0), None), 2);
        let mut buf = MeshBuf::default();
        for group in [None, Some(0), Some(1), Some(usize::MAX)] {
            pack.draw_pbr(
                group,
                [0.; 3],
                [1.; 3],
                &mut buf,
                &mut MeshBuf::default(),
                |_| true,
                |_| 0.,
                None,
            );
        }
        assert_eq!(buf.pos.len(), 8);
        assert_eq!(buf.idx, [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
    }

    #[test]
    fn bearing_separates_coincident_dents_in_both_remap_modes() {
        let pack = Pack::parse(build_test_vxm2(1).into()).unwrap();
        for selected in [None, Some(&[[0, 0, 0], [0, 1, 0]][..])] {
            let mut buf = MeshBuf::default();
            pack.draw_pbr(
                None,
                [0.; 3],
                [1.; 3],
                &mut buf,
                &mut MeshBuf::default(),
                |_| true,
                |p| if p[1] == 0 { 1. } else { 0.25 },
                selected,
            );
            assert_eq!(buf.pos.len(), 6);
            assert!((buf.pos[0][2] + 0.055).abs() < 1e-6);
            assert!((buf.pos[3][2] + 0.055 * 0.25).abs() < 1e-6);
        }
    }

    #[test]
    fn all_cut_directions_have_outward_winding_and_positive_uv_basis() {
        for side in 0..6 {
            let mut buf = MeshBuf::default();
            emit_scar_quad(&mut buf, [1; 3], side, Vec3::ZERO, [1.; 4], 100, 1, 0);
            assert_eq!(buf.pos.len(), SCAR_FACE_VERTS);
            assert_eq!(buf.idx.len(), SCAR_FACE_QUADS * 6);
            let face_nrm = Vec3::from(buf.nrm[0]);
            let u = Vec3::from(buf.pos[1]) - Vec3::from(buf.pos[0]);
            let v = Vec3::from(buf.pos[3]) - Vec3::from(buf.pos[0]);
            assert!(u.cross(v).normalize().abs_diff_eq(face_nrm, 1e-5));
            assert!(u
                .normalize()
                .extend(-1.)
                .abs_diff_eq(bevy::math::Vec4::from(buf.tan[0]), 1e-5));
            let expected_inner = 0.88 * (0.46 / 8.0);
            assert!((buf.uv[1][0] - buf.uv[0][0] - expected_inner).abs() < 1e-5);
            assert!((buf.uv[3][1] - buf.uv[0][1] - expected_inner).abs() < 1e-5);
            // Every vertex must remain strictly inside the surviving cell's [1..2]^3 bounds
            // and inside the TL quadrant safe box [0.02..0.48].
            for &p in &buf.pos {
                for a in 0..3 {
                    assert!(
                        (1.0 - 1e-5..=2.0 + 1e-5).contains(&p[a]),
                        "side={side} vertex out of cell bounds: {p:?}"
                    );
                }
            }
            for &uv in &buf.uv {
                assert!((0.02 - 1e-5..=0.48 + 1e-5).contains(&uv[0]), "uv.u={uv:?}");
                assert!((0.02 - 1e-5..=0.48 + 1e-5).contains(&uv[1]), "uv.v={uv:?}");
            }
            // All 4 torn-armor lip bevel quads must wind outward, carry valid orthogonal tangents,
            // and darken the outer boundary relative to the recessed bulkhead.
            for q in 1..SCAR_FACE_QUADS {
                let b = q * 4;
                let e1 = Vec3::from(buf.pos[b + 1]) - Vec3::from(buf.pos[b]);
                let e2 = Vec3::from(buf.pos[b + 3]) - Vec3::from(buf.pos[b]);
                let qn = Vec3::from(buf.nrm[b]);
                assert!(e1.cross(e2).normalize().abs_diff_eq(qn, 1e-5));
                assert!(qn.dot(face_nrm) > 0.0, "lip quad must face outward");
                let tan_v = Vec3::new(buf.tan[b][0], buf.tan[b][1], buf.tan[b][2]);
                assert!((tan_v.length() - 1.0).abs() < 1e-5);
                assert!(tan_v.dot(qn).abs() < 1e-5);
                assert!((buf.tan[b][3] + 1.0).abs() < 1e-5);
                assert!(buf.col[b][0] < buf.col[b + 2][0], "outer lip must be darker scorched");
            }
        }
    }

    #[test]
    fn all_four_breach_lip_skirts_align_tangent_and_bitangent_with_uv_gradients() {
        for side in 0..6 {
            let mut buf = MeshBuf::default();
            emit_scar_quad(&mut buf, [2, 3, 4], side, Vec3::ZERO, [1.; 4], 200, 1, 0);
            assert_eq!(buf.pos.len(), SCAR_FACE_VERTS);
            let face_u = (Vec3::from(buf.pos[1]) - Vec3::from(buf.pos[0])).normalize();
            let face_v = (Vec3::from(buf.pos[3]) - Vec3::from(buf.pos[0])).normalize();

            // Check bulkhead (q=0) and all 4 beveled lip skirts (q=1..=4), verifying both
            // triangles of every quad against MikkTSpace OpenGL (+dP/du, B = tan.w * cross(N, T) == -dP/dv).
            for q in 0..SCAR_FACE_QUADS {
                let tri_offset = q * 6;
                for t in 0..2 {
                    let i0 = buf.idx[tri_offset + t * 3] as usize;
                    let i1 = buf.idx[tri_offset + t * 3 + 1] as usize;
                    let i2 = buf.idx[tri_offset + t * 3 + 2] as usize;
                    let p0 = Vec3::from(buf.pos[i0]);
                    let e1 = Vec3::from(buf.pos[i1]) - p0;
                    let e2 = Vec3::from(buf.pos[i2]) - p0;
                    let du1 = buf.uv[i1][0] - buf.uv[i0][0];
                    let dv1 = buf.uv[i1][1] - buf.uv[i0][1];
                    let du2 = buf.uv[i2][0] - buf.uv[i0][0];
                    let dv2 = buf.uv[i2][1] - buf.uv[i0][1];
                    let det = du1 * dv2 - dv1 * du2;
                    assert!(
                        det > 1e-8,
                        "side={side} quad={q} tri={t} degenerate or inverted UV det={det}"
                    );
                    let dp_du = ((e1 * dv2 - e2 * dv1) / det).normalize();
                    let dp_dv = ((e2 * du1 - e1 * du2) / det).normalize();

                    let qn = Vec3::from(buf.nrm[i0]);
                    let tan = Vec3::new(buf.tan[i0][0], buf.tan[i0][1], buf.tan[i0][2]);
                    let handedness = buf.tan[i0][3];
                    let bitan = handedness * qn.cross(tan);

                    assert!(
                        tan.dot(dp_du) > 0.9999,
                        "side={side} quad={q} tri={t}: tangent {tan:?} misaligned with +dP/du {dp_du:?} (dot={})",
                        tan.dot(dp_du)
                    );
                    assert!(
                        bitan.dot(-dp_dv) > 0.9999,
                        "side={side} quad={q} tri={t}: MikkTSpace bitangent {bitan:?} misaligned with -dP/dv {:?} (dot={})",
                        -dp_dv,
                        bitan.dot(-dp_dv)
                    );
                    // Projections onto face (+u, -v) axes must stay strictly aligned on all 4 skirts
                    // (never rotated 90/180/270 degrees along perimeter edges 1, 2, 3).
                    assert!(
                        tan.dot(face_u) > 0.30,
                        "side={side} quad={q}: skirt tangent rotated away from +u ({})",
                        tan.dot(face_u)
                    );
                    assert!(
                        (-bitan).dot(face_v) > 0.30,
                        "side={side} quad={q}: skirt -bitangent rotated away from +v ({})",
                        (-bitan).dot(face_v)
                    );
                }
            }
        }
    }

    #[test]
    fn single_pass_multi_partition_matches_per_part_across_intact_and_damaged_modes() {
        let pack = Pack::parse(build_test_vxm2(0).into()).unwrap();
        let classify = |c: Cell| -> u8 { c[0] + 2 * c[1] };
        let tint = [0.22, 0.45, 0.85];
        for (present_mask, dent_cell) in [(0b1111u8, None), (0b1111u8, Some([0, 0, 0])), (0b1101u8, Some([0, 1, 0]))] {
            let present = |c: Cell| (present_mask & (1u8 << classify(c))) != 0;
            let dent = |c: Cell| if Some(c) == dent_cell { 0.65 } else { 0.0 };
            let multi = pack.pbr_surfaces_partitioned_multi(
                None,
                [0.5, 0.5, 0.0],
                tint,
                present,
                classify,
                4,
                0b1111,
                dent,
            );
            for p in 0..4u8 {
                let single: Vec<_> = pack
                    .pbr_surfaces_partitioned_by(
                        None,
                        [0.5, 0.5, 0.0],
                        tint,
                        present,
                        classify,
                        p,
                        dent,
                    )
                    .collect();
                let got = &multi[usize::from(p)];
                assert_eq!(got.len(), single.len(), "part={p} surface count mismatch");
                for ((s_a, b_a), (s_b, b_b)) in got.iter().zip(single.iter()) {
                    assert_eq!(s_a, s_b);
                    assert_eq!(b_a.pos, b_b.pos);
                    assert_eq!(b_a.nrm, b_b.nrm);
                    assert_eq!(b_a.uv, b_b.uv);
                    assert_eq!(b_a.tan, b_b.tan);
                    assert_eq!(b_a.col, b_b.col);
                    assert_eq!(b_a.idx, b_b.idx);
                }
            }
        }
    }

    #[test]
    fn vxm2_r8_scar_cap_handedness_cut_semantics_and_pitch_uv_scale() {
        for (mm, expected_span) in [(200u16, 0.46 / 4.0_f32), (100u16, 0.46 / 8.0_f32)] {
            let mut opts = TestVxm2Opts {
                mm,
                ..Default::default()
            };
            opts.tris = vec![([0, 1, 2], 0, 0, 0), ([0, 2, 3], 2, 1, 0)];
            let pack = Pack::parse(build_custom_vxm2(&opts).into_boxed_slice()).unwrap();
            let mut pbr_buf = MeshBuf::default();
            let mut scar_buf = MeshBuf::default();
            pack.draw_pbr(
                None,
                [0.0; 3],
                [0.2; 3],
                &mut pbr_buf,
                &mut scar_buf,
                |p| p == [0, 0, 0],
                |_| 0.7,
                None,
            );
            assert_eq!(scar_buf.scars.len(), 1);
            assert_eq!(
                scar_buf.scars[0].1, 0.0,
                "scar cap must use Cut semantics (depth == 0.0) regardless of dent"
            );
            assert!(
                scar_buf.tan.iter().all(|t| (t[3] + 1.0).abs() < 1e-6),
                "scar cap MikkTSpace OpenGL tangent handedness must be -1.0: {:?}",
                scar_buf.tan
            );
            let span_u = scar_buf
                .uv
                .iter()
                .map(|u| u[0])
                .fold(f32::NEG_INFINITY, f32::max)
                - scar_buf
                    .uv
                    .iter()
                    .map(|u| u[0])
                    .fold(f32::INFINITY, f32::min);
            assert!(
                (span_u - expected_span).abs() < 1e-5,
                "mm={mm} expected UV span={expected_span}, got {span_u}"
            );
        }
    }
    #[test]
    fn through_cut_two_fragments_and_scratch_restore() {
        let mut bytes = build_test_vxm2(0);
        let mut r = Reader {
            data: &bytes,
            at: 22,
        };
        for _ in 0..2 {
            read_label(&mut r).unwrap();
        }
        for _ in 0..4 {
            let len = r.number().unwrap();
            r.take(len).unwrap();
        }
        let mut frame = vec![3, 3, 3, 27, 0];
        for i in 0..27u32 {
            frame.extend(i.to_le_bytes());
            frame.push(0x11);
        }
        // Owner 2 in the 2x2 fixture becomes owner 3 in the volume.
        let start = r.at;
        bytes.splice(start..start + 25, frame);
        let n = bytes.len();
        bytes[n - 4] = 3;
        let pack = Pack::parse(bytes.into()).unwrap();
        let cells: Vec<_> = pack.groups[0].cells.iter().map(|p| p.0).collect();
        let test = |sel: &[Cell], pivot: [f32; 3], tint: [f32; 3]| {
            let mut caps = MeshBuf::default();
            let mut bytes = 0;
            for (mat, buf) in pack.pbr_surfaces(None, pivot, tint, |_| true, |_| 0., Some(sel)) {
                if mat == Surface::Cut {
                    assert!(buf.scars.is_empty());
                    bytes += 280 * buf.pos.len() / 4;
                    caps = buf;
                } else {
                    bytes += 204 * buf.idx.len() / 3;
                }
            }
            assert_eq!(bytes, pack.pbr_section_bytes(None, sel, None));
            let mut expected = Vec::new();
            for p in sel {
                for (d, _, _) in super::super::super::SIDES {
                    let q = std::array::from_fn(|a| (p[a] as i32 + d[a]) as u8);
                    if cells.contains(&q) && !sel.contains(&q) {
                        expected.push((*p, d));
                    }
                }
            }
            assert_eq!(caps.pos.len(), expected.len() * SCAR_FACE_VERTS);
            for (i, (cell, d)) in expected.iter().enumerate() {
                let k = i * SCAR_FACE_VERTS;
                let centre = (Vec3::from(caps.pos[k]) + Vec3::from(caps.pos[k + 2])) * 0.5
                    + Vec3::from(pivot);
                let normal = Vec3::from(d.map(|x| x as f32));
                assert_eq!(Vec3::from(caps.nrm[k]), normal);
                // Recessed 0.10 cell inward from the outer face (`0.5 - 0.10 = 0.40`).
                assert!(centre.abs_diff_eq(
                    Vec3::from(cell.map(f32::from)) + Vec3::splat(0.5) + normal * 0.4,
                    1e-5
                ));
            }
            caps
        };
        let tunnel: Vec<_> = cells
            .iter()
            .copied()
            .filter(|p| p[0] != 1 || p[1] != 1)
            .collect();
        let cut = test(&tunnel, [0.; 3], [1., 0., 0.]);
        assert_eq!(cut.idx.len(), 12 * SCAR_FACE_QUADS * 6);
        for i in 0..cut.pos.len() {
            for j in 0..i {
                if cut.pos[i] == cut.pos[j] {
                    assert_eq!(cut.col[i], cut.col[j]);
                    if cut.nrm[i] == cut.nrm[j] {
                        assert_eq!(cut.uv[i], cut.uv[j]);
                    }
                }
            }
        }
        let pivot = [1.5, 1., 1.5];
        let moved = test(&tunnel, pivot, [0., 0., 1.]);
        assert_eq!(cut.uv, moved.uv);
        assert_eq!(cut.col, moved.col);
        let yaw = bevy::math::Mat3::from_rotation_y(1.37);
        for (i, p) in moved.pos.iter().enumerate() {
            assert!((yaw * Vec3::from(*p) + yaw * Vec3::from(pivot))
                .abs_diff_eq(yaw * Vec3::from(cut.pos[i]), 1e-5));
        }
        assert_eq!(test(&[[1; 3]], [0.; 3], [1.; 3]).pos.len(), 6 * SCAR_FACE_VERTS);
        assert_eq!(
            test(&[[2; 3]], [0.; 3], [1.; 3])
                .pos
                .iter()
                .filter(|p| **p == [2.; 3])
                .count(),
            6
        );
        assert!(test(&[], pivot, [1.; 3]).idx.is_empty());
        assert!(test(&cells, pivot, [1.; 3]).idx.is_empty());
        assert_eq!(test(&tunnel, [0.; 3], [1.; 3]).pos, cut.pos);
    }

    #[test]
    fn shell_rim_pins_hard_uv_and_tint_seams_and_respects_bearing() {
        let mut opts = TestVxm2Opts::default();
        opts.verts.push(PbrVertex {
            nrm: [0., 1., 0.],
            uv: [0.5; 2],
            ..opts.verts[2]
        });
        opts.tris.push(([0, 1, 4], 0, 0, TEAM_TINT_FLAG));
        let pack = Pack::parse(build_custom_vxm2(&opts).into()).unwrap();
        let mut batches =
            pack.pbr_surfaces(None, [0.; 3], [0.2, 0.6, 1.], |p| p == [0; 3], |_| 1., None);
        let (_, shell) = batches.next().unwrap();
        for i in [2, 5] {
            assert_eq!(shell.pos[i], [1., 1., 0.]);
            assert!((shell.col[i][0] - 0.105).abs() < 1e-6);
        }
        assert_eq!(shell.pos[0][2], -0.055);
        let (_, cap) = batches.next().unwrap();
        assert!(cap.pos.contains(&shell.pos[2]));
        assert!(batches.next().is_none());
        let g = &pack.pbr.as_ref().unwrap().groups[0];
        let weight = |x| g.rim([x, 0.5, 0.], true, 1, [2, 2, 1], &[1, 0, 0, 0]);
        assert_eq!(weight(1.), 1.);
        assert!((weight(0.775) - 0.5).abs() < 1e-5);
        assert_eq!(weight(0.5), 0.);
    }

    #[test]
    fn energy_shield_flag_routes_to_isolated_energy_surface_and_rejects_unknown_flags() {
        // Unknown flag bit 2 (`4`) must be rejected cleanly.
        let mut bad = TestVxm2Opts {
            turret_y: 0,
            ..Default::default()
        };
        bad.tris = vec![([0, 1, 2], 0, 0, 4)];
        assert!(Pack::parse(build_custom_vxm2(&bad).into()).is_none());

        // Mix opaque shell tri (0) and translucent ENERGY_SHIELD_FLAG tri (1) sharing vertices 0 & 2.
        let mut opts = TestVxm2Opts {
            turret_y: 0,
            ..Default::default()
        };
        opts.tris = vec![
            ([0, 1, 2], 0, 0, 0),
            ([0, 2, 3], 2, 0, ENERGY_SHIELD_FLAG),
        ];
        let pack = Pack::parse(build_custom_vxm2(&opts).into()).expect("valid VXM2 with ENERGY_SHIELD_FLAG");
        let surfaces: Vec<_> = pack
            .pbr_surfaces(None, [0.; 3], [0.2, 0.5, 0.9], |_| true, |_| 0., None)
            .collect();
        assert_eq!(surfaces.len(), 2);
        assert_eq!(surfaces[0].0, Surface::Shell(pack.catalog_index()));
        assert_eq!(surfaces[1].0, Surface::Energy(pack.catalog_index()));
        assert_eq!(surfaces[0].1.idx, [0, 1, 2]);
        assert_eq!(surfaces[0].1.pos.len(), 3);
        assert_eq!(surfaces[1].1.idx, [0, 1, 2]);
        assert_eq!(surfaces[1].1.pos.len(), 3);
        // Energy vertices are completely isolated from Shell remap and preserve authored UVs/positions.
        assert_eq!(surfaces[1].1.pos[0], [0.0, 1.0, 0.0]);
        assert_eq!(surfaces[1].1.pos[2], [0.0, 2.0, 0.0]);
        assert_eq!(surfaces[1].1.col[0], [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn four_quadrant_cut_uv_mapping_respects_role_depth_and_zero_mip_bleed() {
        let cases: [(u8, u8, f32, f32); 9] = [
            (1, 0, 0.0, 0.0), // Outer laminated armor (TL)
            (1, 1, 0.0, 0.0), // Shallow armor (TL)
            (1, 2, 0.5, 0.5), // Deep interior hull skeleton (BR)
            (3, 0, 0.5, 0.0), // Engine machinery (TR)
            (3, 2, 0.5, 0.0), // Deep engine machinery (TR)
            (4, 1, 0.5, 0.0), // Weapon mechanism (TR)
            (2, 2, 0.0, 0.5), // Power core (BL)
            (5, 0, 0.0, 0.5), // Sensor array (BL)
            (5, 2, 0.0, 0.5), // Deep sensor (BL)
        ];
        for (role, depth, q_u, q_v) in cases {
            assert_eq!(cut_uv_quadrant(role, depth), (q_u, q_v));
            for cell in [[0, 0, 0], [3, 5, 7], [15, 9, 12]] {
                let mut buf = MeshBuf::default();
                emit_scar_quad(&mut buf, cell, 0, Vec3::ZERO, [1.; 4], 200, role, depth);
                assert_eq!(buf.pos.len(), SCAR_FACE_VERTS);
                for uv in &buf.uv {
                    assert!(
                        uv[0] >= q_u + 0.02 - 1e-5 && uv[0] <= q_u + 0.48 + 1e-5,
                        "role={role} depth={depth} uv.u={} outside [{}, {}]",
                        uv[0],
                        q_u + 0.02,
                        q_u + 0.48
                    );
                    assert!(
                        uv[1] >= q_v + 0.02 - 1e-5 && uv[1] <= q_v + 0.48 + 1e-5,
                        "role={role} depth={depth} uv.v={} outside [{}, {}]",
                        uv[1],
                        q_v + 0.02,
                        q_v + 0.48
                    );
                }
            }
        }
    }

    fn synth_strict_v2_ktx2(vk: u32, side: u32) -> Vec<u8> {
        let count = side.ilog2() + 1;
        let dfd_off = 80 + 24 * count;
        let dfd_len = if vk == 141 { 60u32 } else { 44u32 };
        let mut dfd = [0u8; 60];
        dfd[0] = dfd_len as u8;
        dfd[8] = 2;
        dfd[10] = dfd_len as u8 - 4;
        dfd[12..17].copy_from_slice(&[
            if vk == 141 { 132 } else { 134 },
            1,
            if vk == 146 { 2 } else { 1 },
            0,
            3,
        ]);
        dfd[17] = 3;
        dfd[20] = 16;
        dfd[30] = if vk == 141 { 63 } else { 127 };
        dfd[40..44].fill(255);
        if vk == 141 {
            dfd[44..48].copy_from_slice(&[64, 0, 63, 1]);
            dfd[56..].fill(255);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"\xabKTX 20\xbb\r\n\x1a\n");
        let hdr = [
            vk, 1, side, side, 0, 0, 1, count, 2, dfd_off, dfd_len, 0, 0, 0, 0, 0, 0,
        ];
        for w in hdr {
            out.extend_from_slice(&w.to_le_bytes());
        }
        let zstd_rle_frame = |raw_len: usize| -> Vec<u8> {
            let mut f = Vec::new();
            f.extend_from_slice(b"\x28\xb5\x2f\xfd");
            // fcs_flag=2 (4-byte FCS), single=1, checksum=1 -> 0x80 | 0x20 | 0x04 = 0xA4.
            f.push(0xA4);
            f.extend_from_slice(&(raw_len as u32).to_le_bytes());
            let mut rem = raw_len;
            while rem > 0 {
                let chunk = rem.min(128 * 1024);
                rem -= chunk;
                let last = u32::from(rem == 0);
                // kind = 1 (RLE block): (len << 3) | (1 << 1) | last
                let blk_hdr = ((chunk as u32) << 3) | 2 | last;
                f.push((blk_hdr & 0xff) as u8);
                f.push(((blk_hdr >> 8) & 0xff) as u8);
                f.push(((blk_hdr >> 16) & 0xff) as u8);
                f.push(0x80);
            }
            f.extend_from_slice(&[0u8; 4]); // 4-byte checksum trailer
            f
        };
        let mut frames = Vec::with_capacity(count as usize);
        for level in (0..count as usize).rev() {
            let raw_len = (side as usize >> level).max(4).pow(2);
            frames.push((level, zstd_rle_frame(raw_len), raw_len));
        }
        let mut offset = (dfd_off + dfd_len) as u64;
        let mut index = vec![[0u64; 3]; count as usize];
        for (level, frame, raw_len) in &frames {
            index[*level] = [offset, frame.len() as u64, *raw_len as u64];
            offset += frame.len() as u64;
        }
        for entry in index {
            for field in entry {
                out.extend_from_slice(&field.to_le_bytes());
            }
        }
        out.extend_from_slice(&dfd[..dfd_len as usize]);
        for (_, frame, _) in frames {
            out.extend_from_slice(&frame);
        }
        out
    }

    fn build_test_vxm2_v3(
        turret_y: u8,
        csr_verts: &[PbrVertex],
        csr_tris: &[([u32; 3], u16, u8, u8)],
        intact_verts: &[PbrVertex],
        intact_tris: &[([u32; 3], u8, u8)],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(3); // version 3
        out.push(1); // flags: has_emissive
        out.extend_from_slice(&200u16.to_le_bytes());
        out.push(turret_y);
        out.push(1); // frame_count
        out.extend_from_slice(&4.5f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        let title = b"Nimbus T-3000";
        out.push(title.len() as u8);
        out.extend_from_slice(title);
        let call = b"NMB-3K";
        out.push(call.len() as u8);
        out.extend_from_slice(call);

        let k_albedo = synth_strict_v2_ktx2(146, 4096);
        let k_normal = synth_strict_v2_ktx2(141, 4096);
        let k_orm = synth_strict_v2_ktx2(145, 4096);
        let q_emissive = make_solid_qoi(256);
        let k_burned = synth_strict_v2_ktx2(145, 2048);
        for blob in [&k_albedo, &k_normal, &k_orm, &q_emissive, &k_burned] {
            out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
            out.extend_from_slice(blob);
        }

        // Frame 0: 2x2x1 (cells (0,0,0), (1,0,0), (0,1,0), (1,1,0))
        out.extend_from_slice(&[2u8, 2, 1]);
        out.extend_from_slice(&4u16.to_le_bytes());
        for y in 0..2u32 {
            for x in 0..2u32 {
                let idx = y * 2 + x;
                out.extend_from_slice(&idx.to_le_bytes());
                out.push((1u8 << 4) | 1u8);
            }
        }
        out.extend_from_slice(&(csr_verts.len() as u32).to_le_bytes());
        for v in csr_verts {
            for f in v.pos {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.nrm {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.uv {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.tan {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        out.extend_from_slice(&(csr_tris.len() as u32).to_le_bytes());
        for &(v, owner, layer, flags) in csr_tris {
            for vi in v {
                out.extend_from_slice(&vi.to_le_bytes());
            }
            out.extend_from_slice(&owner.to_le_bytes());
            out.push(layer);
            out.push(flags);
        }

        // Intact Frame Block 0
        out.extend_from_slice(&(intact_verts.len() as u32).to_le_bytes());
        out.extend_from_slice(&(intact_tris.len() as u32).to_le_bytes());
        for v in intact_verts {
            for f in v.pos {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.nrm {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.uv {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in v.tan {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        for &(v, layer, flags) in intact_tris {
            for vi in v {
                out.extend_from_slice(&vi.to_le_bytes());
            }
            out.push(layer);
            out.push(flags);
        }
        out
    }

    #[test]
    fn vxm2_v3_intact_fast_path_swaps_to_csr_on_first_hit_and_rejects_corrupt() {
        let mk_v = |pos: [f32; 3], uv: [f32; 2]| PbrVertex {
            pos,
            nrm: [0.0, 0.0, 1.0],
            uv,
            tan: [1.0, 0.0, 0.0, 1.0],
        };
        // CSR pre-sliced mesh has 4 tris across 2 lower cells + 2 upper cells (6 verts).
        let csr_verts = vec![
            mk_v([0.0, 0.0, 0.0], [0.0, 0.0]), // 0
            mk_v([1.0, 0.0, 0.0], [0.5, 0.0]), // 1
            mk_v([2.0, 0.0, 0.0], [1.0, 0.0]), // 2
            mk_v([0.0, 1.0, 0.0], [0.0, 0.5]), // 3
            mk_v([1.0, 1.0, 0.0], [0.5, 0.5]), // 4
            mk_v([2.0, 1.0, 0.0], [1.0, 0.5]), // 5
            mk_v([0.0, 2.0, 0.0], [0.0, 1.0]), // 6
            mk_v([1.0, 2.0, 0.0], [0.5, 1.0]), // 7
            mk_v([2.0, 2.0, 0.0], [1.0, 1.0]), // 8
        ];
        let csr_tris = vec![
            ([0, 1, 4], 0, 0, 0),
            ([0, 4, 3], 0, 0, 0),
            ([1, 2, 5], 1, 0, 0),
            ([1, 5, 4], 1, 0, 0),
            ([3, 4, 7], 2, 1, TEAM_TINT_FLAG),
            ([4, 5, 8], 3, 1, ENERGY_SHIELD_FLAG),
        ];
        // Unsliced intact fast-path mesh spans [0..2] with ONLY 1 lower tri + 1 upper shell tri + 1 upper energy tri!
        let intact_verts = vec![
            mk_v([0.0, 0.0, 0.0], [0.0, 0.0]), // 0
            mk_v([2.0, 0.0, 0.0], [1.0, 0.0]), // 1
            mk_v([2.0, 1.0, 0.0], [1.0, 0.5]), // 2
            mk_v([0.0, 1.0, 0.0], [0.0, 0.5]), // 3
            mk_v([0.0, 2.0, 0.0], [0.0, 1.0]), // 4
            mk_v([2.0, 2.0, 0.0], [1.0, 1.0]), // 5
        ];
        let intact_tris = vec![
            ([0, 1, 2], 0, 0),                  // lower unsliced opaque (1 tri vs 4 CSR!)
            ([3, 2, 4], 1, TEAM_TINT_FLAG),     // upper unsliced tinted opaque
            ([2, 5, 4], 1, ENERGY_SHIELD_FLAG), // upper unsliced translucent energy shield
        ];

        let bytes = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &intact_verts, &intact_tris);
        let pack = Pack::parse(bytes.into_boxed_slice()).expect("valid VXM2 v3 must parse");
        assert!(pack.is_pbr());
        assert!(pack.pbr.as_ref().unwrap().groups[0].intact.is_some());

        // 1. Intact lower layer takes fast-path: 1 tri (3 indices) instead of 4 CSR tris (12 indices), 0 scars.
        let lower_surfaces: Vec<_> = pack
            .pbr_surfaces(None, [0.0; 3], [0.1, 0.4, 0.9], |p| p[1] == 0, |_| 0.0, None)
            .collect();
        assert_eq!(lower_surfaces.len(), 1);
        assert_eq!(lower_surfaces[0].0, Surface::Shell(pack.catalog_index()));
        assert_eq!(lower_surfaces[0].1.idx.len(), 3, "expected unsliced intact lower fast-path");
        assert_eq!(lower_surfaces[0].1.pos.len(), 3);

        // 2. Intact upper layer routes ENERGY_SHIELD_FLAG to Surface::Energy and TEAM_TINT_FLAG to Shell.
        let upper_surfaces: Vec<_> = pack
            .pbr_surfaces(None, [0.0; 3], [0.1, 0.4, 0.9], |p| p[1] == 1, |_| 0.0, None)
            .collect();
        assert_eq!(upper_surfaces.len(), 2);
        assert_eq!(upper_surfaces[0].0, Surface::Shell(pack.catalog_index()));
        assert_eq!(upper_surfaces[1].0, Surface::Energy(pack.catalog_index()));
        assert_eq!(upper_surfaces[0].1.idx.len(), 3);
        assert_eq!(upper_surfaces[1].1.idx.len(), 3);
        assert!(
            upper_surfaces[0].1.col[0][2] > upper_surfaces[0].1.col[0][0] * 3.0,
            "intact team tint applied"
        );

        // 3. Partitioned upper layer conserves exact intact triangles across partitions.
        let part0: Vec<_> = pack
            .pbr_surfaces_partitioned_by(
                None,
                [0.0; 3],
                [0.1, 0.4, 0.9],
                |p| p[1] == 1,
                |p| p[0],
                0,
                |_| 0.0,
            )
            .collect();
        let part1: Vec<_> = pack
            .pbr_surfaces_partitioned_by(
                None,
                [0.0; 3],
                [0.1, 0.4, 0.9],
                |p| p[1] == 1,
                |p| p[0],
                1,
                |_| 0.0,
            )
            .collect();
        let part_tris: usize = part0
            .iter()
            .chain(part1.iter())
            .map(|(_, m)| m.idx.len() / 3)
            .sum();
        assert_eq!(part_tris, 2, "partitioned intact fast-path must conserve exact intact tris");

        // 4. First dent (dent > 0.0) seamlessly falls back to CSR (4 lower tris = 12 indices)!
        let dented_lower: Vec<_> = pack
            .pbr_surfaces(
                None,
                [0.0; 3],
                [0.1, 0.4, 0.9],
                |p| p[1] == 0,
                |p| if p == [0, 0, 0] { 0.25 } else { 0.0 },
                None,
            )
            .collect();
        assert_eq!(dented_lower.len(), 1);
        assert_eq!(dented_lower[0].1.idx.len(), 12, "dent must swap to CSR sliced mesh");

        // 5. First missing cell swaps to CSR sliced + torn-lip breach cap!
        let hit_lower: Vec<_> = pack
            .pbr_surfaces(None, [0.0; 3], [0.1, 0.4, 0.9], |p| p == [0, 0, 0], |_| 0.0, None)
            .collect();
        assert_eq!(hit_lower.len(), 2);
        assert_eq!(hit_lower[0].0, Surface::Shell(pack.catalog_index()));
        assert_eq!(hit_lower[0].1.idx.len(), 6, "CSR owner 0 has 2 tris");
        assert_eq!(hit_lower[1].0, Surface::Cut);
        assert_eq!(hit_lower[1].1.pos.len(), SCAR_FACE_VERTS);

        // 6. Selected subset always uses CSR.
        let sel_lower: Vec<_> = pack
            .pbr_surfaces(
                None,
                [0.0; 3],
                [0.1, 0.4, 0.9],
                |p| p[1] == 0,
                |_| 0.0,
                Some(&[[0, 0, 0], [1, 0, 0]]),
            )
            .collect();
        assert_eq!(sel_lower[0].1.idx.len(), 12, "selected must use CSR");

        // 7. Empty intact block (0 verts, 0 tris) parses cleanly with intact == None and uses CSR.
        let empty_intact = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &[], &[]);
        let pack_empty = Pack::parse(empty_intact.into_boxed_slice()).expect("empty intact valid");
        assert!(pack_empty.pbr.as_ref().unwrap().groups[0].intact.is_none());
        let csr_fallback: Vec<_> = pack_empty
            .pbr_surfaces(None, [0.0; 3], [0.1, 0.4, 0.9], |p| p[1] == 0, |_| 0.0, None)
            .collect();
        assert_eq!(csr_fallback[0].1.idx.len(), 12);

        // 8. Corruption rejection cases:
        // (a) Cross-split intact triangle (layer 0 vertex above split=1)
        {
            let mut bad_v = intact_verts.clone();
            bad_v[2].pos[1] = 1.5;
            let blob = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &bad_v, &intact_tris);
            assert!(Pack::parse(blob.into_boxed_slice()).is_none(), "cross-split lower tri");
        }
        // (b) Cross-split intact triangle (layer 1 vertex below split=1)
        {
            let mut bad_t = intact_tris.clone();
            bad_t[1].0 = [0, 2, 4]; // vert 0 has y=0.0 < split=1
            let blob = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &intact_verts, &bad_t);
            assert!(Pack::parse(blob.into_boxed_slice()).is_none(), "cross-split upper tri");
        }
        // (c) Degenerate intact triangle
        {
            let mut bad_t = intact_tris.clone();
            bad_t[0].0 = [0, 1, 1];
            let blob = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &intact_verts, &bad_t);
            assert!(Pack::parse(blob.into_boxed_slice()).is_none(), "degenerate intact tri");
        }
        // (d) Unknown intact flag bit
        {
            let mut bad_t = intact_tris.clone();
            bad_t[0].2 = 4;
            let blob = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &intact_verts, &bad_t);
            assert!(Pack::parse(blob.into_boxed_slice()).is_none(), "unknown intact flag");
        }
        // (e) Invalid layer (layer=2 when split=1, or layer=1 when split=0)
        {
            let mut bad_t = intact_tris.clone();
            bad_t[0].1 = 2;
            let blob = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &intact_verts, &bad_t);
            assert!(Pack::parse(blob.into_boxed_slice()).is_none(), "invalid intact layer");
        }
        // (f) Out-of-bounds intact vertex index
        {
            let mut bad_t = intact_tris.clone();
            bad_t[0].0 = [0, 1, 99];
            let blob = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &intact_verts, &bad_t);
            assert!(Pack::parse(blob.into_boxed_slice()).is_none(), "oob intact vert");
        }
        // (g) Zero intact verts with non-zero intact tris
        {
            let blob = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &[], &[([0, 1, 2], 0, 0)]);
            assert!(Pack::parse(blob.into_boxed_slice()).is_none(), "zero verts nonzero tris");
        }
        // (h) Truncated intact block / trailing garbage
        {
            let good = build_test_vxm2_v3(1, &csr_verts, &csr_tris, &intact_verts, &intact_tris);
            assert!(Pack::parse(good[..good.len() - 1].into()).is_none(), "truncated v3");
            let mut extra = good;
            extra.push(0);
            assert!(Pack::parse(extra.into_boxed_slice()).is_none(), "trailing byte v3");
        }
    }

    #[test]
    fn vxm2_v3_accepts_2048_textures_and_all_foundry_pitches_and_rejects_mismatched_sides() {
        let mk_v = |pos: [f32; 3], uv: [f32; 2]| PbrVertex {
            pos,
            nrm: [0.0, 0.0, 1.0],
            uv,
            tan: [1.0, 0.0, 0.0, 1.0],
        };
        let csr_verts = vec![
            mk_v([0.0, 0.0, 0.0], [0.0, 0.0]),
            mk_v([1.0, 0.0, 0.0], [1.0, 0.0]),
            mk_v([1.0, 1.0, 0.0], [1.0, 1.0]),
        ];
        let csr_tris = [([0u32, 1, 2], 0u16, 0u8, 0u8)];
        let intact_tris = [([0u32, 1, 2], 0u8, 0u8)];
        let q_emissive = make_solid_qoi(256);

        let build = |version: u8,
                     mm: u16,
                     albedo_side: u32,
                     normal_side: u32,
                     orm_side: u32,
                     burned_side: u32,
                     dims: [u8; 3]|
         -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(MAGIC);
            out.push(version);
            out.push(1); // flags: has_emissive
            out.extend_from_slice(&mm.to_le_bytes());
            out.push(0); // turret_y
            out.push(1); // frame_count
            out.extend_from_slice(&3.5f32.to_le_bytes());
            out.extend_from_slice(&1.0f32.to_le_bytes());
            out.extend_from_slice(&1.0f32.to_le_bytes());
            let title = b"Nimbus-H";
            out.push(title.len() as u8);
            out.extend_from_slice(title);
            let call = b"NMB-H";
            out.push(call.len() as u8);
            out.extend_from_slice(call);

            let k_albedo = synth_strict_v2_ktx2(146, albedo_side);
            let k_normal = synth_strict_v2_ktx2(141, normal_side);
            let k_orm = synth_strict_v2_ktx2(145, orm_side);
            let k_burned = synth_strict_v2_ktx2(145, burned_side);
            for blob in [&k_albedo, &k_normal, &k_orm, &q_emissive, &k_burned] {
                out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
                out.extend_from_slice(blob);
            }

            // Frame 0 with 1 solid cell at (0, 0, 0).
            out.extend_from_slice(&dims);
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.push((1u8 << 4) | 1u8);

            out.extend_from_slice(&(csr_verts.len() as u32).to_le_bytes());
            for v in &csr_verts {
                for f in v.pos {
                    out.extend_from_slice(&f.to_le_bytes());
                }
                for f in v.nrm {
                    out.extend_from_slice(&f.to_le_bytes());
                }
                for f in v.uv {
                    out.extend_from_slice(&f.to_le_bytes());
                }
                for f in v.tan {
                    out.extend_from_slice(&f.to_le_bytes());
                }
            }
            out.extend_from_slice(&(csr_tris.len() as u32).to_le_bytes());
            for &(v, owner, layer, flags) in &csr_tris {
                for vi in v {
                    out.extend_from_slice(&vi.to_le_bytes());
                }
                out.extend_from_slice(&owner.to_le_bytes());
                out.push(layer);
                out.push(flags);
            }

            if version == 3 {
                out.extend_from_slice(&(csr_verts.len() as u32).to_le_bytes());
                out.extend_from_slice(&(intact_tris.len() as u32).to_le_bytes());
                for v in &csr_verts {
                    for f in v.pos {
                        out.extend_from_slice(&f.to_le_bytes());
                    }
                    for f in v.nrm {
                        out.extend_from_slice(&f.to_le_bytes());
                    }
                    for f in v.uv {
                        out.extend_from_slice(&f.to_le_bytes());
                    }
                    for f in v.tan {
                        out.extend_from_slice(&f.to_le_bytes());
                    }
                }
                for &(v, layer, flags) in &intact_tris {
                    for vi in v {
                        out.extend_from_slice(&vi.to_le_bytes());
                    }
                    out.push(layer);
                    out.push(flags);
                }
            }
            out
        };

        // 1. All canonical Foundry pitches parse cleanly on both 2048^2 and 4096^2 for v2 & v3.
        for version in [2u8, 3u8] {
            for mm in [100u16, 200, 250, 300, 400, 500] {
                for (side, burned) in [(2048u32, 1024u32), (4096u32, 2048u32)] {
                    let bytes = build(version, mm, side, side, side, burned, [2, 2, 1]);
                    let pack = Pack::parse(bytes.into_boxed_slice())
                        .unwrap_or_else(|| panic!("v{version} mm={mm} side={side} must parse"));
                    assert_eq!(pack.mm, mm);
                    let tex = pack.pbr_textures().unwrap();
                    assert_eq!(
                        u32::from_le_bytes(tex.albedo[20..24].try_into().unwrap()),
                        side
                    );
                    assert_eq!(
                        u32::from_le_bytes(tex.burned_orm.as_ref().unwrap()[20..24].try_into().unwrap()),
                        burned
                    );
                }
            }
        }

        // 2. Invalid voxel pitches are rejected cleanly.
        for bad_mm in [0u16, 50, 150, 201, 350, 600] {
            let bytes = build(3, bad_mm, 2048, 2048, 2048, 1024, [2, 2, 1]);
            assert!(
                Pack::parse(bytes.into_boxed_slice()).is_none(),
                "invalid pitch mm={bad_mm} must be rejected"
            );
        }

        // 3. Unsupported albedo sides and mismatched normal/orm/burned_orm sides are rejected.
        for (a, n, o, b, label) in [
            (1024, 1024, 1024, 512, "unsupported 1024 albedo"),
            (512, 512, 512, 256, "unsupported 512 albedo"),
            (2048, 4096, 2048, 1024, "2048 albedo + 4096 normal"),
            (2048, 2048, 4096, 1024, "2048 albedo + 4096 orm"),
            (2048, 2048, 2048, 2048, "2048 albedo + 2048 burned_orm"),
            (4096, 2048, 4096, 2048, "4096 albedo + 2048 normal"),
            (4096, 4096, 2048, 2048, "4096 albedo + 2048 orm"),
            (4096, 4096, 4096, 1024, "4096 albedo + 1024 burned_orm"),
        ] {
            let bytes = build(3, 200, a, n, o, b, [2, 2, 1]);
            assert!(
                Pack::parse(bytes.into_boxed_slice()).is_none(),
                "{label} must be rejected"
            );
        }

        // 4. Expanded 96^3 volume budget accepts PowerPlantT3 [80, 76, 80] and rejects > 96^3.
        let large_building = build(3, 300, 2048, 2048, 2048, 1024, [80, 76, 80]);
        assert!(
            Pack::parse(large_building.into_boxed_slice()).is_some(),
            "[80, 76, 80] must fit within 96^3 budget"
        );
        let oversized = build(3, 300, 2048, 2048, 2048, 1024, [100, 100, 100]);
        assert!(
            Pack::parse(oversized.into_boxed_slice()).is_none(),
            "[100, 100, 100] exceeds 96^3 budget and must be rejected"
        );
    }

    #[test]
    fn v3_multiframe_intact_and_partial_damage_per_segment() {
        #[derive(Clone)]
        struct FrameSpec {
            dims: Cell,
            cells: Vec<(Cell, u8)>,
            csr_verts: Vec<PbrVertex>,
            csr_tris: Vec<([u32; 3], u16, u8, u8)>,
            intact_verts: Vec<PbrVertex>,
            intact_tris: Vec<([u32; 3], u8, u8)>,
        }

        let mk_v = |pos: [f32; 3], uv: [f32; 2]| PbrVertex {
            pos,
            nrm: [0.0, 0.0, 1.0],
            uv,
            tan: [1.0, 0.0, 0.0, 1.0],
        };

        let build_multiframe_v3 = |turret_y: u8, frames: &[FrameSpec]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(MAGIC);
            out.push(3); // VXM2 v3
            out.push(1); // has_emissive
            out.extend_from_slice(&200u16.to_le_bytes());
            out.push(turret_y);
            out.push(frames.len() as u8);
            out.extend_from_slice(&4.5f32.to_le_bytes());
            out.extend_from_slice(&1.0f32.to_le_bytes());
            out.extend_from_slice(&1.0f32.to_le_bytes());
            let title = b"Walker-31";
            out.push(title.len() as u8);
            out.extend_from_slice(title);
            let call = b"WLK-31";
            out.push(call.len() as u8);
            out.extend_from_slice(call);

            let k_albedo = synth_strict_v2_ktx2(146, 2048);
            let k_normal = synth_strict_v2_ktx2(141, 2048);
            let k_orm = synth_strict_v2_ktx2(145, 2048);
            let q_emissive = make_solid_qoi(256);
            let k_burned = synth_strict_v2_ktx2(145, 1024);
            for blob in [&k_albedo, &k_normal, &k_orm, &q_emissive, &k_burned] {
                out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
                out.extend_from_slice(blob);
            }

            for f in frames {
                let [nx, ny, _] = f.dims.map(u32::from);
                out.extend_from_slice(&f.dims);
                out.extend_from_slice(&(f.cells.len() as u16).to_le_bytes());
                for &(c, code) in &f.cells {
                    let idx = u32::from(c[0]) + nx * (u32::from(c[1]) + ny * u32::from(c[2]));
                    out.extend_from_slice(&idx.to_le_bytes());
                    out.push(code);
                }
                out.extend_from_slice(&(f.csr_verts.len() as u32).to_le_bytes());
                for v in &f.csr_verts {
                    for val in v.pos.into_iter().chain(v.nrm).chain(v.uv).chain(v.tan) {
                        out.extend_from_slice(&val.to_le_bytes());
                    }
                }
                out.extend_from_slice(&(f.csr_tris.len() as u32).to_le_bytes());
                for &(v, owner, layer, flags) in &f.csr_tris {
                    for vi in v {
                        out.extend_from_slice(&vi.to_le_bytes());
                    }
                    out.extend_from_slice(&owner.to_le_bytes());
                    out.push(layer);
                    out.push(flags);
                }
            }
            for f in frames {
                out.extend_from_slice(&(f.intact_verts.len() as u32).to_le_bytes());
                out.extend_from_slice(&(f.intact_tris.len() as u32).to_le_bytes());
                for v in &f.intact_verts {
                    for val in v.pos.into_iter().chain(v.nrm).chain(v.uv).chain(v.tan) {
                        out.extend_from_slice(&val.to_le_bytes());
                    }
                }
                for &(v, layer, flags) in &f.intact_tris {
                    for vi in v {
                        out.extend_from_slice(&vi.to_le_bytes());
                    }
                    out.push(layer);
                    out.push(flags);
                }
            }
            out
        };

        // Frame 0 (root): dims [2, 3, 1] with turret_y = 1 (lower y=0, upper y=1..2).
        let frame0 = FrameSpec {
            dims: [2, 3, 1],
            cells: vec![
                ([0, 0, 0], 0x11),
                ([1, 0, 0], 0x11),
                ([0, 1, 0], 0x11),
                ([1, 1, 0], 0x11),
            ],
            csr_verts: vec![
                mk_v([0.0, 0.0, 0.0], [0.0, 0.0]), // 0
                mk_v([1.0, 0.0, 0.0], [0.5, 0.0]), // 1
                mk_v([2.0, 0.0, 0.0], [1.0, 0.0]), // 2
                mk_v([0.0, 1.0, 0.0], [0.0, 0.5]), // 3
                mk_v([1.0, 1.0, 0.0], [0.5, 0.5]), // 4
                mk_v([2.0, 1.0, 0.0], [1.0, 0.5]), // 5
                mk_v([0.0, 2.0, 0.0], [0.0, 1.0]), // 6
                mk_v([1.0, 2.0, 0.0], [0.5, 1.0]), // 7
                mk_v([2.0, 2.0, 0.0], [1.0, 1.0]), // 8
            ],
            csr_tris: vec![
                ([0, 1, 4], 0, 0, 0),
                ([0, 4, 3], 0, 0, 0),
                ([1, 2, 5], 1, 0, 0),
                ([1, 5, 4], 1, 0, 0),
                ([3, 4, 7], 2, 1, TEAM_TINT_FLAG),
                ([4, 5, 8], 3, 1, ENERGY_SHIELD_FLAG),
            ],
            intact_verts: vec![
                mk_v([0.0, 0.0, 0.0], [0.0, 0.0]), // 0
                mk_v([2.0, 0.0, 0.0], [1.0, 0.0]), // 1
                mk_v([2.0, 1.0, 0.0], [1.0, 0.5]), // 2
                mk_v([0.0, 1.0, 0.0], [0.0, 0.5]), // 3
                mk_v([0.0, 2.0, 0.0], [0.0, 1.0]), // 4
                mk_v([2.0, 2.0, 0.0], [1.0, 1.0]), // 5
            ],
            intact_tris: vec![
                ([0, 1, 2], 0, 0),
                ([3, 2, 4], 1, TEAM_TINT_FLAG),
                ([2, 5, 4], 1, ENERGY_SHIELD_FLAG),
            ],
        };

        // Frame 1 (segment 0): distinct dims [3, 2, 1] with split = 0.
        // 3 cells along X with 6 CSR tris vs 2 unsliced intact tris (1 shell + 1 energy).
        let frame1 = FrameSpec {
            dims: [3, 2, 1],
            cells: vec![([0, 0, 0], 0x11), ([1, 0, 0], 0x13), ([2, 0, 0], 0x12)],
            csr_verts: vec![
                mk_v([0.0, 0.0, 0.0], [0.0, 0.0]), // 0
                mk_v([1.0, 0.0, 0.0], [0.3, 0.0]), // 1
                mk_v([2.0, 0.0, 0.0], [0.6, 0.0]), // 2
                mk_v([3.0, 0.0, 0.0], [1.0, 0.0]), // 3
                mk_v([0.0, 1.0, 0.0], [0.0, 1.0]), // 4
                mk_v([1.0, 1.0, 0.0], [0.3, 1.0]), // 5
                mk_v([2.0, 1.0, 0.0], [0.6, 1.0]), // 6
                mk_v([3.0, 1.0, 0.0], [1.0, 1.0]), // 7
            ],
            csr_tris: vec![
                ([0, 1, 5], 0, 0, 0),
                ([0, 5, 4], 0, 0, 0),
                ([1, 2, 6], 1, 0, TEAM_TINT_FLAG),
                ([1, 6, 5], 1, 0, TEAM_TINT_FLAG),
                ([2, 3, 7], 2, 0, ENERGY_SHIELD_FLAG),
                ([2, 7, 6], 2, 0, ENERGY_SHIELD_FLAG),
            ],
            intact_verts: vec![
                mk_v([0.0, 0.0, 0.0], [0.0, 0.0]), // 0
                mk_v([2.0, 0.0, 0.0], [0.6, 0.0]), // 1
                mk_v([3.0, 0.0, 0.0], [1.0, 0.0]), // 2
                mk_v([0.0, 1.0, 0.0], [0.0, 1.0]), // 3
                mk_v([2.0, 1.0, 0.0], [0.6, 1.0]), // 4
                mk_v([3.0, 1.0, 0.0], [1.0, 1.0]), // 5
            ],
            intact_tris: vec![
                ([0, 1, 4], 0, TEAM_TINT_FLAG),
                ([1, 2, 5], 0, ENERGY_SHIELD_FLAG),
            ],
        };

        // Frame 2 (segment 1): distinct dims [2, 1, 2] with split = 0.
        // 2 cells along Z with 4 CSR tris vs 1 unsliced intact tri.
        let frame2 = FrameSpec {
            dims: [2, 1, 2],
            cells: vec![([0, 0, 0], 0x11), ([0, 0, 1], 0x11)],
            csr_verts: vec![
                mk_v([0.0, 0.0, 0.0], [0.0, 0.0]), // 0
                mk_v([1.0, 0.0, 0.0], [1.0, 0.0]), // 1
                mk_v([1.0, 1.0, 0.0], [1.0, 1.0]), // 2
                mk_v([0.0, 1.0, 0.0], [0.0, 1.0]), // 3
                mk_v([0.0, 0.0, 1.0], [0.0, 0.0]), // 4
                mk_v([1.0, 0.0, 1.0], [1.0, 0.0]), // 5
                mk_v([1.0, 1.0, 1.0], [1.0, 1.0]), // 6
                mk_v([0.0, 1.0, 1.0], [0.0, 1.0]), // 7
            ],
            csr_tris: vec![
                ([0, 1, 2], 0, 0, 0),
                ([0, 2, 3], 0, 0, 0),
                ([4, 5, 6], 1, 0, 0),
                ([4, 6, 7], 1, 0, 0),
            ],
            intact_verts: vec![
                mk_v([0.0, 0.0, 0.0], [0.0, 0.0]),
                mk_v([1.0, 0.0, 1.0], [1.0, 0.0]),
                mk_v([1.0, 1.0, 1.0], [1.0, 1.0]),
            ],
            intact_tris: vec![([0, 1, 2], 0, 0)],
        };

        // Build a 31-frame pack (1 root + 30 articulated segments, simulating Walker04 31f).
        let mut frames_31 = vec![frame0, frame1];
        for _ in 2..31 {
            frames_31.push(FrameSpec {
                dims: frame2.dims,
                cells: frame2.cells.clone(),
                csr_verts: frame2.csr_verts.clone(),
                csr_tris: frame2.csr_tris.clone(),
                intact_verts: frame2.intact_verts.clone(),
                intact_tris: frame2.intact_tris.clone(),
            });
        }
        let pack = Pack::parse(build_multiframe_v3(1, &frames_31).into_boxed_slice())
            .expect("31-frame VXM2 v3 must parse");
        assert_eq!(pack.groups.len(), 31);
        assert_eq!(pack.groups[0].origin, [2, 3, 1]);
        assert_eq!(pack.groups[1].origin, [3, 2, 1]);
        assert_eq!(pack.groups[30].origin, [2, 1, 2]);
        assert!(pack
            .pbr
            .as_ref()
            .unwrap()
            .groups
            .iter()
            .all(|g| g.intact.is_some()));

        // Verify per-segment CSR triangle counts & section bytes use each frame's own dims.
        assert_eq!(pack.pbr_section_triangles(None, None), 6 + 6 + 29 * 4);
        assert_eq!(pack.pbr_section_triangles(Some(0), None), 6);
        assert_eq!(pack.pbr_section_triangles(Some(29), None), 4);
        assert_eq!(pack.pbr_section_triangles(Some(30), None), 0);
        assert_eq!(
            pack.pbr_section_triangles(Some(0), Some(&[[2, 0, 0], [99, 0, 0]])),
            2
        );
        // Segment 0 selecting [0, 0, 0] has 2 CSR tris + 1 exposed +X cut face (5 quads).
        assert_eq!(
            pack.pbr_section_bytes(Some(0), &[[0, 0, 0]], None),
            204 * 2 + 280 * SCAR_FACE_QUADS
        );
        assert_eq!(pack.pbr_section_bytes(Some(30), &[[0, 0, 0]], None), 0);

        let tint = [0.1, 0.4, 0.9];

        // 1. Undamaged segment 0 takes intact fast-path (1 tinted Shell tri + 1 Energy tri, 0 cuts).
        let seg0_intact: Vec<_> = pack
            .pbr_surfaces(Some(0), [0.0; 3], tint, |_| true, |_| 0.0, None)
            .collect();
        assert_eq!(seg0_intact.len(), 2);
        assert_eq!(seg0_intact[0].0, Surface::Shell(pack.catalog_index()));
        assert_eq!(seg0_intact[1].0, Surface::Energy(pack.catalog_index()));
        assert_eq!(seg0_intact[0].1.idx.len(), 3, "segment 0 intact fast-path shell");
        assert_eq!(seg0_intact[1].1.idx.len(), 3, "segment 0 intact fast-path energy");
        assert!(seg0_intact[0].1.col[0][2] > seg0_intact[0].1.col[0][0] * 3.0);

        // 2. Undamaged sibling segment 29 (frame 30) takes intact fast-path (1 tri vs 4 CSR).
        let seg29_intact: Vec<_> = pack
            .pbr_surfaces(Some(29), [0.0; 3], tint, |_| true, |_| 0.0, None)
            .collect();
        assert_eq!(seg29_intact.len(), 1);
        assert_eq!(seg29_intact[0].1.idx.len(), 3, "segment 29 intact fast-path");

        // 3. Partial damage on segment 0 (cell [1, 0, 0] blasted away) falls back to CSR
        //    + recessed/torn-lip breach caps (2 exposed faces on [0,0,0] +X and [2,0,0] -X),
        //    while root and sibling segment 29 STILL use their intact fast-paths!
        let seg0_hit: Vec<_> = pack
            .pbr_surfaces(
                Some(0),
                [0.0; 3],
                tint,
                |p| p != [1, 0, 0],
                |_| 0.0,
                None,
            )
            .collect();
        assert_eq!(seg0_hit.len(), 3);
        assert_eq!(seg0_hit[0].0, Surface::Shell(pack.catalog_index()));
        assert_eq!(seg0_hit[1].0, Surface::Energy(pack.catalog_index()));
        assert_eq!(seg0_hit[2].0, Surface::Cut);
        assert_eq!(seg0_hit[0].1.idx.len(), 6, "CSR owner 0 emits 2 shell tris");
        assert_eq!(seg0_hit[1].1.idx.len(), 6, "CSR owner 2 emits 2 energy tris");
        assert_eq!(
            seg0_hit[2].1.pos.len(),
            2 * SCAR_FACE_VERTS,
            "missing middle cell exposes 2 breach faces with torn-armor lips"
        );
        // Sibling segment 29 & root remain on intact fast-path unaffected by segment 0 damage.
        let seg29_still_intact: Vec<_> = pack
            .pbr_surfaces(Some(29), [0.0; 3], tint, |_| true, |_| 0.0, None)
            .collect();
        assert_eq!(seg29_still_intact[0].1.idx.len(), 3);
        let root_lower_intact: Vec<_> = pack
            .pbr_surfaces(None, [0.0; 3], tint, |p| p[1] == 0, |_| 0.0, None)
            .collect();
        assert_eq!(root_lower_intact[0].1.idx.len(), 3);

        // 4. Dent on segment 0 swaps to CSR (4 shell tris + 2 energy tris, 0 cuts).
        let seg0_dented: Vec<_> = pack
            .pbr_surfaces(
                Some(0),
                [0.0; 3],
                tint,
                |_| true,
                |p| if p == [0, 0, 0] { 0.4 } else { 0.0 },
                None,
            )
            .collect();
        assert_eq!(seg0_dented.len(), 2);
        assert_eq!(seg0_dented[0].1.idx.len(), 12, "dented segment 0 uses 4 CSR shell tris");
        assert_eq!(seg0_dented[1].1.idx.len(), 6, "dented segment 0 uses 2 CSR energy tris");

        // 5. Partitioned emission on segment 0 conserves intact triangles with zero cuts.
        let p_tris: usize = (0..=2u8)
            .flat_map(|want| {
                pack.pbr_surfaces_partitioned_by(
                    Some(0),
                    [0.0; 3],
                    tint,
                    |_| true,
                    |c| c[0],
                    want,
                    |_| 0.0,
                )
            })
            .map(|(surf, buf)| {
                assert_ne!(surf, Surface::Cut);
                buf.idx.len() / 3
            })
            .sum();
        assert_eq!(p_tris, 2, "partitioned intact segment 0 conserves exact 2 intact tris");

        // 6. draw_pbr appends cleanly across root, segments, and ignores out-of-range segments.
        let mut draw_shell = MeshBuf::default();
        let mut draw_scars = MeshBuf::default();
        for seg in [None, Some(0), Some(29), Some(30), Some(usize::MAX)] {
            pack.draw_pbr(
                seg,
                [0.0; 3],
                tint,
                &mut draw_shell,
                &mut draw_scars,
                |_| true,
                |_| 0.0,
                None,
            );
        }
        // Intact shell tris: root (1 lower + 1 upper) + seg0 (1) + seg29 (1) = 4 tris = 12 indices.
        assert_eq!(draw_shell.idx.len(), 12);
        assert!(draw_scars.idx.is_empty());

        // 7. Frame >= 1 validation: rejects layer != 0 in intact frame 1 (split == 0)
        //    and rejects vertex exceeding frame 1's own dims [3, 2, 1] (even if < frame 0's y=3!).
        {
            let mut bad_frames = frames_31[..2].to_vec();
            bad_frames[1].intact_tris[0].1 = 1; // illegal layer 1 when split == 0
            assert!(
                Pack::parse(build_multiframe_v3(1, &bad_frames).into_boxed_slice()).is_none(),
                "frame >= 1 must reject intact layer != 0"
            );
        }
        {
            let mut bad_frames = frames_31[..2].to_vec();
            // Frame 0 has ny=3, frame 1 has ny=2; y=2.5 is inside frame 0 dims but outside frame 1!
            bad_frames[1].intact_verts[3].pos[1] = 2.5;
            assert!(
                Pack::parse(build_multiframe_v3(1, &bad_frames).into_boxed_slice()).is_none(),
                "frame 1 must validate vertices against its own dims, not frame 0"
            );
        }
    }
}
