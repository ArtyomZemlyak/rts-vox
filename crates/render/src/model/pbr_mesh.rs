//! VXM2 Textured AAA PBR + Voxel-Cuttable Mesh format.
//!
//! Coexists cleanly alongside Classic Voxels, Legacy VXP, and Foundry VXM1:
//! - Arbitrary smooth/hard-surface triangulated meshes (no convex-solid restriction)
//! - Full per-vertex smooth normals, UV0, and tangents
//! - Embedded lossless QOI PBR textures (Albedo, Normal, ORM, Emissive + HDR Bloom)
//! - Exact voxel ownership per triangle (`body.json` physics) + automatic charred-steel
//!   scar caps when voxels are blasted away, plus `F3` voxel-cell inspection.
use super::qoi;
use super::{Cell, Pack, Reader, Rigid, UnitBody, MAX_BYTES, MISSING, OTHER_PARTITION, OUTSIDE};
use crate::{geom::MeshBuf, look};
use bevy::math::Vec3;

pub const MAGIC: &[u8; 4] = b"VXM2";
/// Finish channel base for VXM2 PBR meshes (`CHANNEL + 1 = FINISHES + 1`).
pub const PBR_FINISH_BASE: usize = look::FINISHES + 1;
const MAX_VERTS: usize = 500_000;
const MAX_TRIS: usize = 500_000;
const TEAM_TINT_FLAG: u8 = 1;

pub struct PbrTextures {
    pub albedo_qoi: Box<[u8]>,
    pub normal_qoi: Option<Box<[u8]>>,
    pub orm_qoi: Option<Box<[u8]>>,
    pub emissive_qoi: Option<Box<[u8]>>,
    pub emissive_strength: f32,
    pub roughness_scale: f32,
    pub metallic_scale: f32,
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

pub struct PbrGroup {
    pub vertices: Box<[PbrVertex]>,
    pub tris: Box<[PbrTri]>,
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
    if name.trim().is_empty()
        || name.chars().count() > 24
        || name.chars().any(char::is_control)
    {
        return None;
    }
    Some(Box::<str>::from(name))
}

fn read_qoi_blob(r: &mut Reader<'_>, required: bool) -> Option<Option<Box<[u8]>>> {
    let len = r.number()?;
    if len == 0 {
        return (!required).then_some(None);
    }
    let slice = r.take(len)?;
    qoi::validate_header(slice)?;
    Some(Some(slice.into()))
}

fn parse_frame(r: &mut Reader<'_>, size: Cell, split: u8) -> Option<(Rigid, PbrGroup)> {
    let [nx, ny, nz] = size.map(usize::from);
    let volume = nx.checked_mul(ny)?.checked_mul(nz)?;
    let count = r.short()?;
    if count == 0 || count == OUTSIDE || usize::from(count) > volume {
        return None;
    }
    let mut cells = Vec::with_capacity(usize::from(count));
    let mut lookup = Vec::with_capacity(usize::from(count));
    let mut frame_cells = [0usize; 2];
    for id in 0..count {
        let i = r.number()?;
        let code = r.byte()?;
        let finish = code >> 4;
        let role = code & 15;
        if i >= volume
            || finish == 0
            || usize::from(finish) > look::FINISHES
            || !matches!(role, 1..=5)
        {
            return None;
        }
        let p = [
            (i % nx) as u8,
            (i / nx % ny) as u8,
            (i / (nx * ny)) as u8,
        ];
        frame_cells[usize::from(p[1] < split)] += 1;
        cells.push((p, code));
        lookup.push((p, id));
    }
    lookup.sort_unstable();
    if lookup.windows(2).any(|w| w[0].0 == w[1].0) {
        return None;
    }

    let vert_count = r.number()?;
    if vert_count < 3 || vert_count > MAX_VERTS {
        return None;
    }
    let mut vertices = Vec::with_capacity(vert_count);
    for _ in 0..vert_count {
        let pos = [read_f32(r)?, read_f32(r)?, read_f32(r)?];
        let nrm = [read_f32(r)?, read_f32(r)?, read_f32(r)?];
        let uv = [read_f32(r)?, read_f32(r)?];
        let tan = [read_f32(r)?, read_f32(r)?, read_f32(r)?, read_f32(r)?];
        vertices.push(PbrVertex { pos, nrm, uv, tan });
    }

    let tri_count = r.number()?;
    if tri_count == 0 || tri_count > MAX_TRIS {
        return None;
    }
    let mut tris = Vec::with_capacity(tri_count);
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
            || layer > 1
            || (flags & !TEAM_TINT_FLAG) != 0
        {
            return None;
        }
        if split == 0 && layer != 0 {
            return None;
        }
        tris.push(PbrTri {
            v: [v0, v1, v2],
            owner,
            layer,
            flags,
        });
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
                lookup
                    .binary_search_by_key(&q, |v| v.0)
                    .map_or(OUTSIDE, |k| lookup[k].1)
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
    let group = PbrGroup {
        vertices: vertices.into_boxed_slice(),
        tris: tris.into_boxed_slice(),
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
    if version != 1 {
        return None;
    }
    let _flags = r.byte()?;
    let mm = r.short()?;
    let turret_y = r.byte()?;
    let frame_count = r.byte()?;
    if mm == 0 || frame_count == 0 {
        return None;
    }
    let emissive_strength = read_f32(&mut r)?;
    let roughness_scale = read_f32(&mut r)?;
    let metallic_scale = read_f32(&mut r)?;
    if emissive_strength < 0.0
        || !(0.0..=2.0).contains(&roughness_scale)
        || !(0.0..=2.0).contains(&metallic_scale)
    {
        return None;
    }
    let title = read_label(&mut r)?;
    let callsign = read_label(&mut r)?;

    let albedo_qoi = read_qoi_blob(&mut r, true)??;
    let normal_qoi = read_qoi_blob(&mut r, false)?;
    let orm_qoi = read_qoi_blob(&mut r, false)?;
    let emissive_qoi = read_qoi_blob(&mut r, false)?;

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
        let (rigid, pg) = parse_frame(&mut r, dims, split)?;
        groups.push(rigid);
        pbr_groups.push(pg);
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
        data: bytes.into(),
        pbr: Some(PbrPack {
            textures: PbrTextures {
                albedo_qoi,
                normal_qoi,
                orm_qoi,
                emissive_qoi,
                emissive_strength,
                roughness_scale,
                metallic_scale,
            },
            groups: pbr_groups,
        }),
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

fn emit_scar_quad(
    buf: &mut MeshBuf,
    cell: Cell,
    side_idx: usize,
    pivot: Vec3,
    col: [f32; 4],
    dent: f32,
) {
    let (n, axis, positive) = super::super::SIDES[side_idx];
    let u_axis = (axis + if positive { 1 } else { 2 }) % 3;
    let v_axis = (axis + if positive { 2 } else { 1 }) % 3;
    let a_vec = Vec3::AXES[axis];
    let u_vec = Vec3::AXES[u_axis];
    let v_vec = Vec3::AXES[v_axis];
    let n_vec = Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32);
    let n_arr = n_vec.to_array();

    // Inset internal cut cap slightly inside the voxel boundary so exposed
    // structural steel sits behind torn curved/beveled 3D armor lips instead
    // of poking blocky corners outside smooth shells.
    let mut origin = Vec3::from_array(cell.map(f32::from)) - n_vec * 0.06;
    if positive {
        origin += a_vec;
    }

    // Subtle per-cell soot/heat variation so exposed internal structure reads
    // as layered scorched metal rather than a uniform flat wall.
    let h = ((u32::from(cell[0]).wrapping_mul(73_856_093))
        ^ (u32::from(cell[1]).wrapping_mul(19_349_663))
        ^ (u32::from(cell[2]).wrapping_mul(83_492_791)))
        & 255;
    let jitter = 0.86 + (h as f32 / 255.0) * 0.28;
    let cell_col = [
        (col[0] * jitter).clamp(0.0, 1.0),
        (col[1] * jitter).clamp(0.0, 1.0),
        (col[2] * jitter).clamp(0.0, 1.0),
        col[3],
    ];

    // Match `polygon.rs` physical UV scale (1 tile = 8 cells = 1.6 m at 200 mm)
    // and OpenGL +Y tangent handedness (`B = w * (N x T)` aligned with `-V`).
    let tan = u_vec.extend(-1.0).to_array();
    let base = buf.pos.len() as u32;
    for local in [origin, origin + u_vec, origin + u_vec + v_vec, origin + v_vec] {
        buf.pos.push((local - pivot).to_array());
        buf.nrm.push(n_arr);
        buf.uv.push([local.dot(u_vec) / 8.0, local.dot(v_vec) / 8.0]);
        buf.tan.push(tan);
        buf.col.push(cell_col);
    }
    buf.idx
        .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    buf.scars.push((base as usize..base as usize + 4, dent));
}

impl Pack {
    pub fn is_pbr(&self) -> bool {
        self.pbr.is_some()
    }

    pub fn pbr_textures(&self) -> Option<&PbrTextures> {
        self.pbr.as_ref().map(|p| &p.textures)
    }

    /// Emit a VXM2 textured PBR surface + charred-steel inner scar caps for exposed cuts.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_pbr(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        pbr_buf: &mut MeshBuf,
        scar_buf: &mut MeshBuf,
        present: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
        selected: Option<&[Cell]>,
    ) {
        let Some(pbr) = &self.pbr else {
            return;
        };
        let group_idx = segment.map_or(0, |s| s + 1);
        let rigid = &self.groups[group_idx];
        let pgroup = &pbr.groups[group_idx];
        let split = if segment.is_none() { self.turret_y } else { 0 };
        let pivot_v = Vec3::from(pivot);

        let mut present_cells = [0usize; 2];
        let state: Vec<f32> = if let Some(sel) = selected {
            let mut st = vec![MISSING; rigid.cells.len()];
            for &p in sel {
                if let Ok(k) = rigid.lookup.binary_search_by_key(&p, |v| v.0) {
                    let owner = rigid.lookup[k].1 as usize;
                    if present(p) {
                        st[owner] = dent(p).clamp(0.0, 1.0);
                        present_cells[usize::from(p[1] < split)] += 1;
                    }
                }
            }
            st
        } else {
            rigid
                .cells
                .iter()
                .map(|&(p, _)| {
                    if present(p) {
                        present_cells[usize::from(p[1] < split)] += 1;
                        dent(p).clamp(0.0, 1.0)
                    } else {
                        MISSING
                    }
                })
                .collect()
        };

        let pristine = (0..2)
            .all(|i| present_cells[i] == 0 || present_cells[i] == rigid.frame_cells[i]);

        // Subtle team accent multiplier for triangles explicitly flagged `team_tintable`.
        let peak = tint.into_iter().fold(0.001_f32, f32::max);
        let team_col = [
            0.78 + 0.28 * (tint[0] / peak),
            0.78 + 0.28 * (tint[1] / peak),
            0.78 + 0.28 * (tint[2] / peak),
            1.0,
        ];

        // Smooth spatial dent lookup so vertices lying on sliced voxel-plane seams
        // share identical displacement and scorch shading across adjacent triangles
        // (zero seam cracks, and preserves authored PBR albedo instead of black-crushing).
        let any_dented = state.iter().any(|&d| d > 0.0);
        let [nx, ny, nz] = rigid.origin;
        let smooth_vertex_dent = |pos: [f32; 3], below_split: bool, fallback: f32| -> f32 {
            if !any_dented {
                return 0.0;
            }
            let mut sum = 0.0f32;
            let mut count = 0u32;
            let probe = |v: f32, lim: u8| -> [u8; 2] {
                let lo = (v - 0.06).floor().clamp(0.0, f32::from(lim.saturating_sub(1))) as u8;
                let hi = (v + 0.06).floor().clamp(0.0, f32::from(lim.saturating_sub(1))) as u8;
                [lo, hi]
            };
            let xs = probe(pos[0], nx);
            let ys = probe(pos[1], ny);
            let zs = probe(pos[2], nz);
            for &x in &xs {
                for &y in &ys {
                    if split != 0 && (y < split) != below_split {
                        continue;
                    }
                    for &z in &zs {
                        let q = [x, y, z];
                        if let Ok(k) = rigid.lookup.binary_search_by_key(&q, |v| v.0) {
                            let sd = state[rigid.lookup[k].1 as usize];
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

        for tri in pgroup.tris.iter() {
            let d = state[usize::from(tri.owner)];
            if d < 0.0 {
                continue;
            }
            let below_split = rigid.cells[usize::from(tri.owner)].0[1] < split;
            let base_col = if tri.flags & TEAM_TINT_FLAG != 0 {
                team_col
            } else {
                [1.0, 1.0, 1.0, 1.0]
            };
            let base = pbr_buf.pos.len() as u32;
            for &vi in &tri.v {
                let v = pgroup.vertices[vi as usize];
                let vd = smooth_vertex_dent(v.pos, below_split, d);
                let mut pos = Vec3::from(v.pos) - pivot_v;
                if vd > 0.0 {
                    pos -= Vec3::from(v.nrm) * (vd * 0.055);
                }
                let col = if vd > 0.0 {
                    [
                        base_col[0] * (1.0 - 0.42 * vd),
                        base_col[1] * (1.0 - 0.46 * vd),
                        base_col[2] * (1.0 - 0.50 * vd),
                        1.0,
                    ]
                } else {
                    base_col
                };
                pbr_buf.pos.push(pos.to_array());
                pbr_buf.nrm.push(v.nrm);
                pbr_buf.uv.push(v.uv);
                pbr_buf.tan.push(v.tan);
                pbr_buf.col.push(col);
            }
            pbr_buf.idx.extend_from_slice(&[base, base + 1, base + 2]);
        }

        // Exposed internal cuts when damaged: emit charred bare-steel caps along cut boundaries.
        if !pristine {
            let steel_srgb = look::finish_srgb(look::Finish::Steel, tint);
            let bare_col = look::to_linear([
                steel_srgb[0] * 0.38,
                steel_srgb[1] * 0.36,
                steel_srgb[2] * 0.34,
            ]);
            for (i, &(cell, _)) in rigid.cells.iter().enumerate() {
                let d = state[i];
                if d < 0.0 {
                    continue;
                }
                let layer_i = cell[1] < split;
                for (side_idx, &nb) in rigid.neighbours[i].iter().enumerate() {
                    if nb == OUTSIDE {
                        continue;
                    }
                    let nb_idx = usize::from(nb);
                    if (rigid.cells[nb_idx].0[1] < split) != layer_i {
                        continue;
                    }
                    if state[nb_idx] == MISSING || state[nb_idx] == OTHER_PARTITION {
                        emit_scar_quad(scar_buf, cell, side_idx, pivot_v, bare_col, d);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::polygon::View;

    fn build_test_vxm2(turret_y: u8) -> Vec<u8> {
        let albedo = qoi::encode_rgba(16, 16, &[140, 150, 165, 255].repeat(256));
        let normal = qoi::encode_rgba(16, 16, &[128, 128, 255, 255].repeat(256));
        let orm = qoi::encode_rgba(16, 16, &[220, 120, 180, 255].repeat(256));
        let emissive = qoi::encode_rgba(16, 16, &[0, 210, 255, 255].repeat(256));

        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(1); // version
        out.push(1); // flags: has_emissive
        out.extend_from_slice(&200u16.to_le_bytes());
        out.push(turret_y);
        out.push(1); // frame_count
        out.extend_from_slice(&4.5f32.to_le_bytes()); // emissive_strength
        out.extend_from_slice(&1.0f32.to_le_bytes()); // roughness_scale
        out.extend_from_slice(&1.0f32.to_le_bytes()); // metallic_scale
        let title = b"Behemoth T-3000";
        out.push(title.len() as u8);
        out.extend_from_slice(title);
        let call = b"BHM-3K";
        out.push(call.len() as u8);
        out.extend_from_slice(call);

        for blob in [&albedo, &normal, &orm, &emissive] {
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
        // 4 vertices
        out.extend_from_slice(&4u32.to_le_bytes());
        for (pos, uv) in [
            ([0.0f32, 0.0, 0.0], [0.0f32, 0.0]),
            ([2.0, 0.0, 0.0], [1.0, 0.0]),
            ([2.0, 2.0, 0.0], [1.0, 1.0]),
            ([0.0, 2.0, 0.0], [0.0, 1.0]),
        ] {
            for f in pos {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in [0.0f32, 0.0, 1.0] {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in uv {
                out.extend_from_slice(&f.to_le_bytes());
            }
            for f in [1.0f32, 0.0, 0.0, 1.0] {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        // 2 triangles: tri 0 owned by cell 0 (y=0), tri 1 owned by cell 2 (y=1)
        out.extend_from_slice(&2u32.to_le_bytes());
        for (v, owner, layer) in [([0u32, 1, 2], 0u16, 0u8), ([0u32, 2, 3], 2u16, u8::from(turret_y > 0))] {
            for vi in v {
                out.extend_from_slice(&vi.to_le_bytes());
            }
            out.extend_from_slice(&owner.to_le_bytes());
            out.push(layer);
            out.push(0);
        }
        out
    }

    #[test]
    fn vxm2_parses_draws_pristine_damaged_scars_and_cells_view() {
        let bytes = build_test_vxm2(1);
        let pack = Pack::parse(bytes.into_boxed_slice()).expect("valid VXM2 must parse");
        assert!(pack.is_pbr());
        let tex = pack.pbr_textures().unwrap();
        assert_eq!(tex.emissive_strength, 4.5);
        assert!(tex.normal_qoi.is_some());
        assert!(tex.orm_qoi.is_some());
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
        assert!(pbr_dmg.scars.is_empty(), "PBR mesh must not push procedural finish_damage scars");
        assert!(pbr_dmg.col.iter().all(|c| c[0] > 0.5), "dented PBR vertex colour must stay legible");
        assert_eq!(scar_dmg.idx.len(), 6); // 1 quad = 2 tris = 6 indices
        assert_eq!(scar_dmg.scars.len(), 1);
        // Scar quad UVs must use physical 8-cell period (0.125 span per cell, not 1.0 tile-per-cell)
        let uv_span_u = scar_dmg.uv.iter().map(|u| u[0]).fold(f32::NEG_INFINITY, f32::max)
            - scar_dmg.uv.iter().map(|u| u[0]).fold(f32::INFINITY, f32::min);
        assert!((uv_span_u - 0.125).abs() < 1e-5, "scar quad UV span={uv_span_u}");
        // Scar quad on +X of cell (0,0,0) with pivot_x=1.0 is recessed inward to x = -0.06 (local x = 0.94)
        assert!((scar_dmg.pos[0][0] - (-0.06)).abs() < 1e-5);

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
    }
}
