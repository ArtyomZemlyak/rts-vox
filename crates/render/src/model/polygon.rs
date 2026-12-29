//! Rigid glTF surfaces bound to the exact cells of a Studio body.
//!
//! The offline compiler partitions each solid and precomputes the two sides
//! of every possible cut. The common path draws the original polygons. Only
//! solids touched by a missing or dented owner need their partition lists.
//! No positions are fed back into the fixed-point simulation.
use crate::{geom::MeshBuf, look};
use bevy::math::{Vec2, Vec3};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use voxel::unit::UnitBody;

#[cfg(feature = "foundry")]
#[path = "foundry.rs"]
pub mod foundry;
#[path = "bc.rs"]
pub mod bc;
#[path = "pbr_mesh.rs"]
pub mod pbr_mesh;
#[path = "qoi.rs"]
pub mod qoi;
#[path = "series.rs"]
pub mod series;
#[path = "studio_set.rs"]
pub mod studio_set;

const OUTSIDE: u16 = u16::MAX;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MISSING: f32 = -1.;
const OTHER_PARTITION: f32 = -2.;
type Cell = [u8; 3];
type Palette = [[f32; 4]; look::FINISHES];

/// One flat span of face records in the validated immutable file.
struct Faces {
    start: usize,
    count: u16,
}

struct Portion {
    owner: u16,
    faces: Faces,
}

struct Solid {
    material: usize,
    stamp: u8,
    inv_extent: Vec3,
    uv_centre: Vec3,
    uv_scale: f32,
    vertices: Box<[Vec3]>,
    original: Faces,
    portions: Box<[Portion]>,
}

struct Rigid {
    origin: Cell,
    frame_cells: [usize; 2],
    neighbours: Vec<[u16; 6]>,
    lookup: Vec<(Cell, u16)>,
    incident: Vec<(u16, u16)>,
    cells: Vec<(Cell, u8)>,
    solids: Vec<Solid>,
}

pub struct Pack {
    index: u8,
    turret_y: u8,
    paint: Option<[[u8; 3]; 15]>,
    team_paint: [u8; look::FINISHES],
    size: Cell,
    mm: u16,
    pub title: Box<str>,
    pub callsign: Box<str>,
    groups: Vec<Rigid>,
    data: Box<[u8]>,
    pbr: Option<pbr_mesh::PbrPack>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let start = self.at;
        self.at = start.checked_add(n)?;
        self.data.get(start..self.at)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn short(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn number(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize)
    }

    fn faces(&mut self, verts: u16, owner: Option<u16>, cells: u16) -> Option<Faces> {
        let count = self.short()?;
        let start = self.at;
        for _ in 0..count {
            if let Some(owner) = owner {
                let other = self.short()?;
                if other != OUTSIDE && (other >= cells || other == owner) {
                    return None;
                }
            }
            let raw = self.byte()?;
            let n = if owner.is_none() { raw & 127 } else { raw };
            if n < 3 {
                return None;
            }
            for _ in 0..n {
                if self.short()? >= verts {
                    return None;
                }
            }
        }
        Some(Faces { start, count })
    }

    fn solid(
        &mut self,
        size: Cell,
        origin: Cell,
        mm: u16,
        cells: u16,
        painted: bool,
    ) -> Option<Solid> {
        let tag = self.byte()?;
        let material = usize::from((tag & 15).checked_sub(1)?);
        let stamp = tag >> 4;
        if material >= look::FINISHES || (!painted && stamp != 0) {
            return None;
        }
        let stamp = if stamp >= 13 {
            let patch = self.byte()?;
            if patch >= (if stamp == 15 { 10 } else { 8 }) {
                return None;
            }
            13 + (stamp - 13) * 8 + patch
        } else {
            stamp
        };
        let count = self.short()?;
        if count < 4 {
            return None;
        }
        let mut vertices = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let v = [self.short()?, self.short()?, self.short()?];
            let mut xyz = [0.; 3];
            for i in 0..3 {
                let p = f32::from(v[i]) / (4. * f32::from(mm));
                if p > f32::from(size[i]) {
                    return None;
                }
                xyz[i] = p - f32::from(origin[i]);
            }
            vertices.push(Vec3::from(xyz));
        }
        let original = self.faces(count, None, cells)?;
        let n = self.short()?;
        if n == 0 || n > cells || original.count < 4 {
            return None;
        }
        let mut portions = Vec::with_capacity(usize::from(n));
        let mut next = 0;
        for _ in 0..n {
            let owner = self.short()?;
            if owner < next || owner >= cells {
                return None;
            }
            next = owner + 1;
            let faces = self.faces(count, Some(owner), cells)?;
            portions.push(Portion { owner, faces });
        }
        // Project each face inside the same tile before and after a cut.
        // The bounding sphere keeps an 8% guard on all four tile borders.
        let lo = vertices.iter().copied().reduce(Vec3::min)?;
        let hi = vertices.iter().copied().reduce(Vec3::max)?;
        let uv_centre = (lo + hi) * 0.5;
        let uv_scale = (f32::from(mm) / 1600.).min(0.84 / (hi - lo).length());
        Some(Solid {
            material,
            stamp,
            inv_extent: (hi - lo).max(Vec3::splat(1e-5)).recip(),
            uv_centre,
            uv_scale,
            vertices: vertices.into_boxed_slice(),
            original,
            portions: portions.into_boxed_slice(),
        })
    }
}

/// The inspection view follows collision cells exactly. Even a deep dent
/// can only change a cell's colour here. No tread fitting, edge offsets or
/// interpolated face normals enter a collision mesh.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Cells,
    Mesh,
    Atlas,
}

impl View {
    pub fn select(mesh: bool, atlas: bool) -> Self {
        match (mesh, atlas) {
            (false, _) => Self::Cells,
            (true, false) => Self::Mesh,
            (true, true) => Self::Atlas,
        }
    }
}

impl Rigid {
    fn draw_cells(
        &self,
        indices: impl Iterator<Item = usize>,
        state: &[f32],
        split: u8,
        palette: &Palette,
        pivot: Vec3,
        buffers: &mut [MeshBuf; look::FINISHES],
    ) {
        for i in indices {
            let (p, code) = self.cells[i];
            if state[i] < 0. {
                continue;
            }
            let at = Vec3::from_array(p.map(f32::from)) - pivot;
            let finish = usize::from(code >> 4) - 1;
            let b = &mut buffers[finish];
            for (s, &(_, axis, positive)) in super::SIDES.iter().enumerate() {
                let neighbour = self.neighbours[i][s];
                if neighbour != OUTSIDE && state[usize::from(neighbour)] >= 0. {
                    continue;
                }
                let base = b.pos.len();
                let a = Vec3::AXES[axis];
                let u = Vec3::AXES[(axis + if positive { 1 } else { 2 }) % 3];
                let v = Vec3::AXES[(axis + if positive { 2 } else { 1 }) % 3];
                let corner = if positive { at + a } else { at };
                let normal = if positive { a } else { -a };
                for point in [corner, corner + u, corner + u + v, corner + v] {
                    b.pos.push(point.to_array());
                    b.col.push(palette[finish]);
                    b.nrm.push(normal.to_array());
                    b.tan.push(u.extend(1.).to_array());
                    let local = point + pivot;
                    b.uv.push([local.dot(u) / 8., local.dot(v) / 8.]);
                }
                b.idx.extend([0, 1, 2, 0, 2, 3].map(|j| j + base as u32));
                if neighbour != OUTSIDE
                    && state[usize::from(neighbour)] == MISSING
                    && super::scars::same_frame(
                        p[1],
                        self.cells[usize::from(neighbour)].0[1],
                        split,
                    )
                {
                    b.scars.push((base..base + 4, 0.));
                } else if state[i] > 0. {
                    b.scars.push((base..base + 4, state[i]));
                }
            }
        }
    }
}

impl Pack {
    /// Files are optional cosmetic sidecars. Reject an unknown format,
    /// overflow, impossible index, duplicate body cell or trailing data.
    pub fn parse(data: Box<[u8]>) -> Option<Self> {
        if data.len() > MAX_BYTES {
            return None;
        }
        if data.get(..4) == Some(pbr_mesh::MAGIC.as_slice()) {
            return pbr_mesh::parse(&data, 0);
        }
        let mut r = Reader { data: &data, at: 0 };
        let version: [u8; 4] = r.take(4)?.try_into().ok()?;
        let size: Cell = r.take(3)?.try_into().ok()?;
        let n = r.byte()?;
        let mm = r.short()?;
        let [nx, ny, nz] = size.map(usize::from);
        let (turret_y, painted) = match &version {
            b"VXP2" => (0, false),
            b"VXP3" => (0, true),
            b"VXP4" | b"VXP5" => {
                let (split, paint) = (r.byte()?, r.byte()?);
                if (split == 0 && &version == b"VXP4") || split >= size[1] || paint > 1 {
                    return None;
                }
                (split, paint == 1)
            }
            _ => return None,
        };
        if !matches!(n, 1 | 2 | 5 | 13)
            || !matches!(mm, 100 | 200)
            || size.iter().any(|&v| !(1..=128).contains(&v))
            || nx * ny * nz > 64usize.pow(3)
        {
            return None;
        }
        let team_paint = if &version == b"VXP5" {
            r.take(look::FINISHES)?.try_into().ok()?
        } else {
            [0; look::FINISHES]
        };
        let paint = if painted {
            let raw = r.take(45)?;
            Some(std::array::from_fn(|i| {
                [raw[3 * i], raw[3 * i + 1], raw[3 * i + 2]]
            }))
        } else {
            None
        };
        let mut taken = vec![false; nx * ny * nz];
        let mut lookup = vec![OUTSIDE; nx * ny * nz];
        let mut groups = Vec::new();
        let mut has_emitter = false;
        for group in 0..n {
            let count = r.short()?;
            if count == 0 || count == OUTSIDE {
                return None;
            }
            let mut origin = if group == 0 { [0; 3] } else { size };
            let mut cells = Vec::with_capacity(count as usize);
            let mut frame_cells = [0; 2];
            let split = if group == 0 { turret_y } else { 0 };
            for _ in 0..count {
                let i = r.number()?;
                let code = r.byte()?;
                if *taken.get(i)? || code >> 4 == 0 || !matches!(code & 15, 1..=5) {
                    return None;
                }
                taken[i] = true;
                let p = [(i % nx) as u8, (i / nx % ny) as u8, (i / (nx * ny)) as u8];
                let frame = usize::from(p[1] < split);
                frame_cells[frame] += 1;
                if (group != 0 && code & 15 != 1)
                    || (split != 0 && frame == 0 && matches!(code & 15, 2 | 3))
                {
                    return None;
                }
                if code & 15 == 4 {
                    if turret_y == 0 || p[1] < turret_y || group != 0 {
                        return None;
                    }
                    has_emitter = true;
                }
                for a in 0..3 {
                    origin[a] = origin[a].min(p[a]);
                }
                cells.push((p, code));
            }
            for (p, _) in &mut cells {
                for a in 0..3 {
                    p[a] -= origin[a];
                }
            }
            let total = r.number()?;
            if total == 0 || total > 65535 {
                return None;
            }
            if split != 0 && frame_cells.contains(&0) {
                return None;
            }
            let mut solids = Vec::new();
            for _ in 0..total {
                let solid = r.solid(size, origin, mm, count, painted)?;
                if split != 0 {
                    // A convex detail and every one of its owners must
                    // follow one and the same frame at the bearing.
                    let below = |p: &Portion| cells[usize::from(p.owner)].0[1] < split;
                    let fixed = below(&solid.portions[0]);
                    if solid.portions.iter().any(|p| below(p) != fixed)
                        || solid.vertices.iter().any(|v| {
                            let dy = v.y - f32::from(split);
                            (fixed && dy > 0.) || (!fixed && dy < 0.)
                        })
                    {
                        return None;
                    }
                }
                solids.push(solid);
            }
            // Stable local neighbour indexes cost twelve bytes per occupied
            // cell and avoid allocating a dense grid for every loose piece.
            let offset = |[x, y, z]: Cell| (z as usize * ny + y as usize) * nx + x as usize;
            for (i, &(p, _)) in cells.iter().enumerate() {
                lookup[offset(p)] = i as u16;
            }
            let neighbours = cells
                .iter()
                .map(|&(p, _)| {
                    super::SIDES.map(|(_, axis, positive)| {
                        let mut q = p;
                        q[axis] = if positive {
                            q[axis] + 1
                        } else {
                            q[axis].wrapping_sub(1)
                        };
                        if q[axis] >= size[axis] {
                            OUTSIDE
                        } else {
                            lookup[offset(q)]
                        }
                    })
                })
                .collect();
            for &(p, _) in &cells {
                lookup[offset(p)] = OUTSIDE;
            }
            let mut coordinates: Vec<_> = cells
                .iter()
                .enumerate()
                .map(|(i, &(p, _))| (p, i as u16))
                .collect();
            coordinates.sort_unstable();
            let mut incident: Vec<_> = solids
                .iter()
                .enumerate()
                .flat_map(|(i, s)| s.portions.iter().map(move |p| (p.owner, i as u16)))
                .collect();
            incident.sort_unstable();
            groups.push(Rigid {
                origin,
                frame_cells,
                lookup: coordinates,
                incident,
                neighbours,
                cells,
                solids,
            });
        }
        let mut label = || {
            let n = usize::from(r.byte()?);
            let name = std::str::from_utf8(r.take(n)?).ok()?;
            if name.trim().is_empty()
                || name.chars().count() > 24
                || name.chars().any(char::is_control)
            {
                return None;
            }
            Some(Box::<str>::from(name))
        };
        let title = label()?;
        let callsign = label()?;
        (r.at == data.len() && has_emitter == (turret_y != 0)).then_some(Self {
            index: 0,
            turret_y,
            paint,
            team_paint,
            title,
            callsign,
            size,
            mm,
            groups,
            data,
            pbr: None,
        })
    }

    /// Unique within the immutable, process-wide asset catalog.
    pub fn catalog_index(&self) -> u8 {
        self.index
    }

    /// Upper bound on cell work for a whole-vehicle view change.
    pub fn cell_count(&self) -> usize {
        self.groups.iter().map(|g| g.cells.len()).sum()
    }

    /// Decide whether a new fragment carries a substantial part of a
    /// previously drawn rigid mesh. The ratio also applies at a finer pitch.
    pub fn carries_rigid(&self, segment: Option<u8>, cells: usize) -> bool {
        self.groups
            .get(segment.map_or(0, |s| usize::from(s) + 1))
            .is_some_and(|group| cells.saturating_mul(3) >= group.cells.len())
    }

    pub fn matches(&self, body: &UnitBody) -> bool {
        if self.is_pbr() {
            return pbr_mesh::matches(self, body);
        }
        #[cfg(feature = "foundry")]
        if foundry::is_foundry(self) {
            return foundry::matches(self, body);
        }
        if body.mm != self.mm
            || self.size != [body.vol.nx, body.vol.ny, body.vol.nz]
            || body.segments.len() + 1 != self.groups.len()
            || body.turret_y != self.turret_y
            || body.rear_trailer != (self.groups.len() == 2)
            || (body.wheel_radius != 0) != (self.groups.len() == 5)
            || body.legs.len() != if self.groups.len() == 13 { 4 } else { 0 }
        {
            return false;
        }
        for (i, rigid) in self.groups.iter().enumerate() {
            let part = if i == 0 {
                body
            } else {
                let segment = &body.segments[i - 1];
                let a = &segment.attach;
                // Stored cell coordinates are absolute in the rest pose.
                // A child's anchor lives in the parent's local volume.
                let parent = if self.groups.len() == 13 && (i - 1) % 3 != 0 {
                    i - 1
                } else {
                    0
                };
                let base = self.groups[parent].origin.map(i32::from);
                let origin = [
                    base[0] + i32::from(a.at.0) - i32::from(a.pivot.0),
                    base[1] + i32::from(a.at.1) - i32::from(a.pivot.1),
                    base[2] + i32::from(a.at.2) - i32::from(a.pivot.2),
                ];
                let mut expected = voxel::unit::Attach::flat(a.at, a.pivot);
                expected.parent = parent as u8;
                if *a != expected || origin != rigid.origin.map(i32::from) {
                    return false;
                }
                &segment.body
            };
            let v = &part.vol;
            if part.mm != self.mm || part.solid_count() as usize != rigid.cells.len() {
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

    /// Emit one rigid part in its own local frame. Missing owners are read
    /// from this snapshot (or this loose fragment), never from the root pose.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        buffers: &mut [MeshBuf; look::FINISHES],
        present: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
        view: View,
    ) {
        self.draw_inner(segment, pivot, tint, buffers, present, None, dent, view, None);
    }

    /// Emit one partition of a rigid part (such as a split spinning drum or
    /// its hull) while treating every cell satisfying `present` as intact when
    /// deciding pristine covered-face culling and damage scar caps.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_partitioned(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        buffers: &mut [MeshBuf; look::FINISHES],
        present: impl Fn(Cell) -> bool,
        include: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
        view: View,
    ) {
        let classify = |cell| u8::from(include(cell));
        self.draw_inner(
            segment,
            pivot,
            tint,
            buffers,
            present,
            Some((&classify, 1)),
            dent,
            view,
            None,
        );
    }

    /// Multi-way presentation partition of a single rigid frame. Every
    /// undamaged solid straddling a seam is assigned to the unique plurality
    /// partition (tie-broken by first portion), guaranteeing exact coverage
    /// across any number of disjoint partitions without seams or missing solids.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_partitioned_by(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        buffers: &mut [MeshBuf; look::FINISHES],
        present: impl Fn(Cell) -> bool,
        partition: impl Fn(Cell) -> u8,
        want: u8,
        dent: impl Fn(Cell) -> f32,
        view: View,
    ) {
        self.draw_inner(
            segment,
            pivot,
            tint,
            buffers,
            present,
            Some((&partition, want)),
            dent,
            view,
            None,
        );
    }

    /// The indexed route serves small fragments. Its state and emission
    /// order match a complete group scan; only the candidate list shrinks.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_selected(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        buffers: &mut [MeshBuf; look::FINISHES],
        present: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
        view: View,
        selected: Option<&[Cell]>,
    ) {
        self.draw_inner(segment, pivot, tint, buffers, present, None, dent, view, selected);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_inner(
        &self,
        segment: Option<usize>,
        pivot: [f32; 3],
        tint: [f32; 3],
        buffers: &mut [MeshBuf; look::FINISHES],
        present: impl Fn(Cell) -> bool,
        partition: Option<(&dyn Fn(Cell) -> u8, u8)>,
        dent: impl Fn(Cell) -> f32,
        view: View,
        selected: Option<&[Cell]>,
    ) {
        let rigid = &self.groups[segment.map_or(0, |s| s + 1)];
        let sparse = selected.filter(|p| p.len() < rigid.cells.len() / 16);
        let mut owners = Vec::new();
        let split = if segment.is_none() { self.turret_y } else { 0 };
        let mut present_cells = [0; 2];
        let mut part = if partition.is_some() {
            vec![0u8; rigid.cells.len()]
        } else {
            Vec::new()
        };
        let mut visit = |owner: usize, cell: Cell| {
            if !present(cell) {
                return MISSING;
            }
            present_cells[usize::from(cell[1] < split)] += 1;
            if let Some((classify, want)) = partition {
                let id = classify(cell);
                part[owner] = id;
                if id == want {
                    dent(cell).clamp(0., 1.)
                } else {
                    OTHER_PARTITION
                }
            } else {
                dent(cell).clamp(0., 1.)
            }
        };
        let state = if let Some(cells) = sparse {
            let mut state = vec![MISSING; rigid.cells.len()];
            owners.reserve(cells.len());
            for &p in cells {
                if let Ok(i) = rigid.lookup.binary_search_by_key(&p, |v| v.0) {
                    let owner = rigid.lookup[i].1 as usize;
                    if state[owner] == MISSING {
                        state[owner] = visit(owner, p);
                        if state[owner] >= 0. {
                            owners.push(owner);
                        }
                    }
                }
            }
            state
        } else {
            rigid
                .cells
                .iter()
                .enumerate()
                .map(|(owner, &(cell, _))| visit(owner, cell))
                .collect()
        };
        let mut projected = [[1.; 4]; look::FINISHES];
        let mut bare = [[1.; 4]; look::FINISHES];
        let palette = look::FINISH_ALL.map(|f| {
            let rgb = match &self.paint {
                // Team stripes keep their game colour in every view.
                Some(colors) if f as usize != look::Finish::Plate as usize => {
                    colors[f as usize].map(|v| f32::from(v) / 255.)
                }
                _ => look::finish_srgb(f, tint),
            };
            let i = f as usize;
            let (base, tile) = team_colours(rgb, tint, self.team_paint[i]);
            bare[i] = if self.team_paint[i] == 0 {
                base
            } else {
                look::to_linear(rgb)
            };
            projected[i] = tile;
            base
        });
        if view == View::Cells {
            if sparse.is_some() {
                owners.sort_unstable();
                return rigid.draw_cells(
                    owners.into_iter(),
                    &state,
                    split,
                    &palette,
                    Vec3::from(pivot),
                    buffers,
                );
            }
            return rigid.draw_cells(
                0..state.len(),
                &state,
                split,
                &palette,
                Vec3::from(pivot),
                buffers,
            );
        }
        let mut output = Surface {
            buffers,
            atlas: view == View::Atlas,
            pivot: Vec3::from(pivot),
            palette,
            projected,
            bare,
            state: &state,
            // The compiler only culls against solids in the same frame.
            // Omitting the opposite layer for a separate draw is safe.
            pristine: (0..2)
                .all(|i| present_cells[i] == 0 || present_cells[i] == rigid.frame_cells[i]),
            data: &self.data,
            uv_scale: f32::from(self.mm) / 100.,
        };
        let mut emit = |s: &Solid| {
            if s.portions.len() == 1 {
                let depth = state[usize::from(s.portions[0].owner)];
                if depth >= 0. {
                    output.emit(s, &s.original, false, depth);
                }
            } else if s.portions.iter().all(|p| {
                let v = state[p.owner as usize];
                v == 0. || v == OTHER_PARTITION
            }) {
                // An undamaged solid straddling a partition seam stays whole in
                // the partition owning the plurality of its cells (tie-broken by
                // earliest portion) so covered-face culling holds and neither
                // partition emits voxel-cut notches, scar caps, or drops 3+-way solids.
                let emit_whole = if let Some((_, want)) = partition {
                    let all_in = s.portions.iter().all(|p| state[p.owner as usize] == 0.);
                    let any_in = all_in || s.portions.iter().any(|p| state[p.owner as usize] == 0.);
                    if all_in {
                        true
                    } else if !any_in {
                        false
                    } else {
                        let mut best_part = part[s.portions[0].owner as usize];
                        let mut best_count = 0usize;
                        for (idx, p) in s.portions.iter().enumerate() {
                            let candidate = part[p.owner as usize];
                            if s.portions[..idx]
                                .iter()
                                .any(|prev| part[prev.owner as usize] == candidate)
                            {
                                continue;
                            }
                            let count = s.portions[idx..]
                                .iter()
                                .filter(|q| part[q.owner as usize] == candidate)
                                .count();
                            if count > best_count {
                                best_count = count;
                                best_part = candidate;
                            }
                        }
                        best_part == want
                    }
                } else {
                    true
                };
                if emit_whole {
                    output.emit(s, &s.original, false, 0.);
                }
            } else {
                for piece in &s.portions {
                    let depth = state[piece.owner as usize];
                    if depth >= 0. {
                        output.emit(s, &piece.faces, true, depth);
                    }
                }
            }
        };
        if sparse.is_some() {
            let mut solids = Vec::new();
            for owner in owners {
                let start = rigid.incident.partition_point(|p| (p.0 as usize) < owner);
                for &(id, solid) in &rigid.incident[start..] {
                    if id as usize != owner {
                        break;
                    }
                    solids.push(solid);
                }
            }
            solids.sort_unstable();
            solids.dedup();
            for index in solids {
                emit(&rigid.solids[index as usize]);
            }
        } else {
            rigid.solids.iter().for_each(emit);
        }
    }
}

/// Accent strengths are encoded in the model. Projected panels already
/// provide albedo in their atlas, so modulate that paint instead of applying
/// the finish's base colour a second time. No per-vertex palette conversion.
fn team_colours(base: [f32; 3], tint: [f32; 3], weight: u8) -> ([f32; 4], [f32; 4]) {
    if weight == 0 {
        return (look::to_linear(base), [1.; 4]);
    }
    let peak = tint.into_iter().fold(0.001_f32, f32::max);
    let pigment = tint.map(|v| {
        let c = (v / peak).clamp(0., 1.);
        c * (0.50 + c * 0.50)
    });
    let mix = f32::from(weight) / 255.;
    let value = base.into_iter().fold(0.58_f32, f32::max);
    let painted = std::array::from_fn(|i| base[i] + mix * (value * pigment[i] - base[i]));
    let projected = pigment.map(|c| 1. + mix * (1.30 * c - 1.));
    (look::to_linear(painted), look::to_linear(projected))
}

struct Surface<'a> {
    atlas: bool,
    buffers: &'a mut [MeshBuf; look::FINISHES],
    pivot: Vec3,
    palette: Palette,
    projected: Palette,
    bare: Palette,
    state: &'a [f32],
    pristine: bool,
    data: &'a [u8],
    uv_scale: f32,
}

impl Solid {
    // Stamp coordinates belong to the uncut solid. A cut only clips the
    // drawing. A fragment must never renormalize it to its smaller bounds.
    fn panel(&self, n: Vec3) -> Option<(Vec2, Vec3, Vec3)> {
        let id = self.stamp.checked_sub(1)?;
        let side = if id >= 12 { (id - 12) / 8 } else { id / 4 };
        let (axis, u, v) = match side {
            0 => (1, Vec3::X, Vec3::Z),
            1 => (2, Vec3::X, Vec3::NEG_Y),
            _ => (0, Vec3::Z, Vec3::NEG_Y),
        };
        if n[axis].abs() < 0.75 {
            return None;
        }
        // In units of a four-row sheet; model_atlas accounts for its
        // physical aspect ratio once when converting the finished mesh.
        let (centre, span) = if id >= 36 {
            let grid = Vec2::new(6.5, 0.5 + f32::from(id - 36));
            (grid * 0.25, 0.96 * 0.25)
        } else if id >= 12 {
            let tile = (id - 12) % 8;
            let grid = Vec2::new(4.5 + f32::from(tile % 2), 0.5 + f32::from(tile / 2));
            (grid * 0.25, 0.96 * 0.25)
        } else {
            let grid = Vec2::new(f32::from(id % 2), f32::from(id % 4 / 2));
            (Vec2::splat(0.8125) + grid * 0.125, 0.945 * 0.125)
        };
        let scale = self.inv_extent * span;
        Some((centre, u * scale, v * scale))
    }
}

impl Surface<'_> {
    fn emit(&mut self, solid: &Solid, faces: &Faces, cuts: bool, depth: f32) {
        let mut r = Reader {
            data: self.data,
            at: faces.start,
        };
        for _ in 0..faces.count {
            // The complete immutable stream, including every variable length
            // span and both indices, has been bounds checked in Pack::parse.
            let across = if cuts { r.short().unwrap() } else { OUTSIDE };
            let raw = r.byte().unwrap();
            let count = usize::from(if cuts { raw } else { raw & 127 });
            let indices = r.take(count * 2).unwrap();
            // A covered face can be exposed on the first loss of a neighbour.
            if self.pristine && !cuts && raw & 128 != 0 {
                continue;
            }
            let cap = across != OUTSIDE;
            if cap && self.state[across as usize] >= 0. {
                continue;
            }
            let scar_cap = cap && self.state[across as usize] == MISSING;
            let point = |i: usize| {
                let ix = u16::from_le_bytes([indices[i * 2], indices[i * 2 + 1]]);
                solid.vertices[usize::from(ix)]
            };
            let a = point(0);
            let mut area = Vec3::ZERO;
            for k in 2..count {
                area += (point(k - 1) - a).cross(point(k) - a);
            }
            let Some(normal) = area.try_normalize() else {
                continue;
            };
            let t = if normal.y.abs() > 0.91 {
                Vec3::Z
            } else {
                Vec3::Y
            };
            let pattern = if self.atlas && !cap {
                solid.panel(normal)
            } else {
                None
            };
            let (tangent, handedness) = match pattern {
                Some((_, u, v)) => {
                    let dir = v
                        .cross(normal)
                        .try_normalize()
                        .unwrap_or_else(|| normal.any_orthonormal_vector());
                    let sign = if dir.dot(u) < 0. { -1. } else { 1. };
                    (dir * sign, sign)
                }
                None => (
                    t.cross(normal)
                        .try_normalize()
                        .unwrap_or_else(|| normal.any_orthonormal_vector()),
                    1.,
                ),
            };
            let bitangent = normal.cross(tangent);
            let finish = if scar_cap && solid.material != look::Finish::Rubber as usize {
                look::Finish::Steel as usize
            } else {
                solid.material
            };
            let buf = &mut self.buffers[finish];
            let base = buf.pos.len() as u32;
            let col = if scar_cap {
                self.bare[finish]
            } else if pattern.is_some() && solid.stamp >= 13 {
                self.projected[finish]
            } else {
                self.palette[finish]
            };
            let vertex = |p: Vec3, face_normal: Vec3, buf: &mut MeshBuf| {
                buf.pos.push((p - self.pivot).to_array());
                buf.nrm.push(face_normal.to_array());
                buf.col.push(col);
                let uv = if let Some((centre, u, v)) = pattern {
                    let d = p - solid.uv_centre;
                    (centre + Vec2::new(d.dot(u), d.dot(v))).to_array()
                } else if self.atlas {
                    let delta = (p - solid.uv_centre) * solid.uv_scale;
                    [
                        ((finish % 4) as f32 + 0.5 + delta.dot(tangent)) * 0.25,
                        ((finish / 4) as f32 + 0.5 + delta.dot(bitangent)) * 0.25,
                    ]
                } else {
                    [
                        p.dot(tangent) * (self.uv_scale / 16.),
                        p.dot(bitangent) * (self.uv_scale / 16.),
                    ]
                };
                buf.uv.push(uv);
                let (t, h) = if face_normal == normal {
                    (tangent, handedness)
                } else {
                    let proj = (tangent - face_normal * tangent.dot(face_normal))
                        .try_normalize()
                        .unwrap_or_else(|| face_normal.any_orthonormal_vector());
                    let cross = face_normal.cross(proj).dot(bitangent);
                    let h = if cross.abs() > 1e-6 {
                        if cross < 0. { -1. } else { 1. }
                    } else {
                        handedness
                    };
                    (proj, h)
                };
                buf.tan.push(t.extend(h).to_array());
            };
            if !cap && depth > 0. && area.length_squared() > 0.02 {
                // Inset the centre only, so adjoining faces keep common edges.
                // Each facet has its own normal and tangent. Keep the original
                // planar UV projection so the paint stays put along the rim.
                let centre = (0..count).map(point).sum::<Vec3>() / count as f32
                    - normal * (depth * 0.07 / self.uv_scale);
                for i in 0..count {
                    let (p, q) = (point(i), point((i + 1) % count));
                    let Some(n) = (q - p).cross(centre - p).try_normalize() else {
                        continue;
                    };
                    let start = buf.pos.len() as u32;
                    for v in [p, q, centre] {
                        vertex(v, n, buf);
                    }
                    buf.idx.extend_from_slice(&[start, start + 1, start + 2]);
                }
            } else {
                for k in 0..count {
                    vertex(point(k), normal, buf);
                }
                let n = count as u32;
                for i in 2..n {
                    buf.idx.extend_from_slice(&[base, base + i - 1, base + i]);
                }
            }
            if scar_cap || depth > 0. {
                buf.scars.push((
                    base as usize..buf.pos.len(),
                    if scar_cap { 0. } else { depth },
                ));
            }
        }
    }
}

fn read_pack(path: &std::path::Path) -> Option<Pack> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .ok()?;
    Pack::parse(data.into_boxed_slice())
}

fn catalog() -> Vec<Pack> {
    // The local search list overrides archived study packs only. The three
    // production rigs remain available even for a missing working directory.
    let mut packs: Vec<_> = if let Some(paths) = std::env::var_os("RTS_VOX_MODEL_PACK") {
        std::env::split_paths(&paths)
            .take(8)
            .filter_map(|path| read_pack(&path))
            .collect()
    } else {
        #[cfg(any(test, feature = "candidate-bin"))]
        {
            [
                include_bytes!("../../../../data/asset-studio/meridian/model.vxp").as_slice(),
                include_bytes!("../../../../data/asset-studio/iris/model.vxp").as_slice(),
                include_bytes!("../../../../data/asset-studio/fumarole/model.vxp").as_slice(),
            ]
            .into_iter()
            .filter_map(|bytes| Pack::parse(bytes.into()))
            .collect()
        }
        #[cfg(not(any(test, feature = "candidate-bin")))]
        {
            let cwd = std::env::current_dir().unwrap_or_default();
            let root = if cwd.ends_with("crates/render") {
                cwd.parent()
                    .and_then(std::path::Path::parent)
                    .unwrap_or(&cwd)
            } else {
                &cwd
            };
            ["meridian", "iris", "fumarole"]
                .into_iter()
                .filter_map(|tag| {
                    read_pack(&root.join("data/asset-studio").join(tag).join("model.vxp"))
                })
                .collect()
        }
    };
    // Shipped units are selectable even if the opening scene is empty or
    // an additional imported model list was supplied by a project.
    for source in [
        include_bytes!("../../../../data/asset-studio/fleet/meridian/model.vxp").as_slice(),
        include_bytes!("../../../../data/asset-studio/fleet/iris/model.vxp").as_slice(),
        include_bytes!("../../../../data/asset-studio/fleet/fumarole/model.vxp").as_slice(),
    ] {
        if let Some(pack) = Pack::parse(source.into()) {
            packs.push(pack);
        }
    }
    for (index, pack) in packs.iter_mut().enumerate() {
        pack.index = index as u8;
    }
    packs
}

static MODELS: OnceLock<Vec<Pack>> = OnceLock::new();

fn prepare_preloaded_pack(path: &std::path::Path, id: u8) -> Option<Pack> {
    let mut pack = read_pack(path)?;
    pack.index = id;
    #[cfg(feature = "foundry")]
    if let Some(pbr) = pack.pbr.as_mut() {
        let blobs = pbr.textures.take_ktx2_blobs();
        foundry::register_preloaded_pbr_pack(id, path, blobs);
    }
    Some(pack)
}

/// Called by the desktop launcher before the first binding. An explicitly
/// supplied picture takes priority, even for an alternate skin of a shipped
/// drive. A later scene with a different physical template cannot inherit it.
pub fn preload_pack(path: &std::path::Path) -> Result<u8, String> {
    if MODELS.get().is_some() {
        return Err("Studio pack must be selected at startup".into());
    }
    let mut models = catalog();
    let id = u8::try_from(models.len()).map_err(|_| "too many model packs")?;
    let pack = prepare_preloaded_pack(path, id)
        .ok_or_else(|| format!("invalid Studio model {}", path.display()))?;
    models.insert(0, pack);
    MODELS
        .set(models)
        .map_err(|_| "Studio pack must be selected at startup")?;
    Ok(id)
}

/// Look up a loaded immutable pack by its `catalog_index()` (covers both
/// Studio/preloaded packs and Foundry registered packs).
pub fn catalog_pack(index: u8) -> Option<&'static Pack> {
    if let Some(packs) = MODELS.get() {
        if let Some(pack) = packs.iter().find(|p| p.index == index) {
            return Some(pack);
        }
    }
    #[cfg(feature = "foundry")]
    if let Some(pack) = foundry::pack_by_index(index) {
        return Some(pack);
    }
    None
}

/// Verify each immutable source once, even when hundreds of loose pieces
/// share it. Weak references prevent address reuse and keep no scene alive.
pub fn bound(template: &Arc<UnitBody>) -> Option<&'static Pack> {
    #[cfg(feature = "foundry")]
    if let Some((kind, variant)) = sim_core::blast::foundry::variant_of(template) {
        return foundry::bound_variant(kind, variant, template);
    }
    cached_binding(template, None)
}

// Keep explicit, class-qualified Studio sets out of the generic pictorial
// search, including when an ordinary import happens to share the same grid.
fn cached_binding(
    template: &Arc<UnitBody>,
    class: Option<modding::range::RangeUnitKind>,
) -> Option<&'static Pack> {
    type Bindings = Vec<(Weak<UnitBody>, Option<modding::range::RangeUnitKind>, Option<&'static Pack>)>;
    static CHECKED: Mutex<Bindings> = Mutex::new(Vec::new());
    let packs = MODELS.get_or_init(catalog);
    let mut ids = CHECKED.lock().ok()?;
    let weak = Arc::downgrade(template);
    if let Some((_, _, pack)) = ids.iter().find(|(key, k, _)| *k == class && key.ptr_eq(&weak)) {
        return *pack;
    }
    ids.retain(|(key, _, _)| key.strong_count() > 0);
    let pack = packs.iter().find(|p| {
        studio_set::slot(p.index).map(|s| s.kind) == class && p.matches(template)
    });
    ids.push((weak, class, pack));
    pack
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "foundry")]
    #[test]
    fn foundry_skoba_variant_binding_uses_arc_identity_and_distinct_indices() {
        use modding::range::RangeUnitKind;
        use sim_core::blast::foundry as sim_foundry;

        if !sim_foundry::registered(RangeUnitKind::SkobaDrone) {
            assert!(sim_foundry::skoba_template(1).is_none());
            assert!(sim_foundry::skoba_template(2).is_none());
            let foreign = Arc::new(UnitBody::new(4, 4, 4, 1));
            assert_eq!(sim_foundry::variant_of(&foreign), None);
            assert!(bound(&foreign).is_none());
            return;
        }

        let t0 = sim_foundry::skoba_template(0).expect("SkobaDrone form 0 template");
        let t1 = sim_foundry::skoba_template(1).expect("SkobaDrone compact template");
        let t2 = sim_foundry::skoba_template(2).expect("SkobaDrone cargo template");

        let p0 = bound(t0).expect("SkobaDrone form 0 pack");
        let p1 = bound(t1).expect("SkobaDrone compact pack");
        let p2 = bound(t2).expect("SkobaDrone cargo pack");

        assert_eq!(
            p0.index,
            foundry::variant_index(RangeUnitKind::SkobaDrone, 0).unwrap()
        );
        assert_eq!(p1.index, foundry::VARIANT_INDEX_BASE);
        assert_eq!(p2.index, foundry::VARIANT_INDEX_BASE + 1);
        assert_ne!(p0.index, p1.index);
        assert_ne!(p0.index, p2.index);
        assert_ne!(p1.index, p2.index);

        // Debris pieces cloning the variant Arc resolve to the exact cached variant pack.
        let debris_compact = Arc::clone(t1);
        let debris_cargo = Arc::clone(t2);
        assert!(std::ptr::eq(bound(&debris_compact).unwrap(), p1));
        assert!(std::ptr::eq(bound(&debris_cargo).unwrap(), p2));

        // Structural clones without Foundry Arc identity do not bind Foundry packs.
        let detached = Arc::new((**t1).clone());
        assert_eq!(sim_foundry::variant_of(&detached), None);
        assert!(bound(&detached).is_none());
    }
    use modding::{explosion::ExplosionConfig, range::RangeLayout};
    use sim_core::blast::BlastRange;

    const RAW: &[u8] = include_bytes!("../../../../data/asset-studio/meridian/model.vxp");
    fn rover() -> (Pack, UnitBody) {
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron")).unwrap();
        let layout = RangeLayout::from_ron(include_str!(
            "../../../../data/asset-studio/meridian/scene.ron"
        ))
        .unwrap();
        let r = BlastRange::with_layout(config, layout).unwrap();
        let body = r.units[0].body.clone();
        let pack = Pack::parse(RAW.into()).unwrap();
        assert!(pack.matches(&body));
        (pack, body)
    }

    const IRIS: &[u8] = include_bytes!("../../../../data/asset-studio/iris/model.vxp");
    const FUMAROLE: &[u8] = include_bytes!("../../../../data/asset-studio/fumarole/model.vxp");

    const FLEET: [&[u8]; 3] = [
        include_bytes!("../../../../data/asset-studio/fleet/meridian/model.vxp"),
        include_bytes!("../../../../data/asset-studio/fleet/iris/model.vxp"),
        include_bytes!("../../../../data/asset-studio/fleet/fumarole/model.vxp"),
    ];

    #[test]
    fn fleet_layers_cull_the_same_interior_faces_as_a_complete_body() {
        for raw in FLEET {
            let pack = Pack::parse(raw.into()).unwrap();
            let measure = |layer: Option<bool>| {
                let mut out = std::array::from_fn(|_| MeshBuf::default());
                pack.draw(
                    None,
                    [0.; 3],
                    [0.2; 3],
                    &mut out,
                    |p| layer.is_none_or(|upper| (p[1] >= pack.turret_y) == upper),
                    |_| 0.,
                    View::Mesh,
                );
                assert!(out.iter().all(|b| b.scars.is_empty()));
                out.iter().map(|b| b.idx.len()).sum::<usize>()
            };
            let (hull, head) = (measure(Some(false)), measure(Some(true)));
            assert!(hull > 0 && head > 0);
            assert_eq!(hull + head, measure(None));
        }
    }

    #[test]
    fn a_pack_cannot_move_a_fixed_part_or_slice_a_solid_at_the_bearing() {
        for raw in FLEET {
            let mut r = Reader {
                data: raw,
                at: 27 + 45 * usize::from(raw[11]),
            };
            let count = usize::from(r.short().unwrap());
            let mut bad = raw.to_vec();
            let mut edited = false;
            for _ in 0..count {
                r.number().unwrap();
                let at = r.at;
                if r.byte().unwrap() & 15 == 4 && !edited {
                    bad[at] = (bad[at] & 0xf0) | 3;
                    edited = true;
                }
            }
            assert!(edited);
            assert!(Pack::parse(bad.into_boxed_slice()).is_none());
            r.number().unwrap();
            if r.byte().unwrap() >> 4 >= 13 {
                r.byte().unwrap();
            }
            let vertices = usize::from(r.short().unwrap());
            let mut bad = raw.to_vec();
            let at = r.at + 2;
            let mm = u16::from_le_bytes([raw[8], raw[9]]);
            // Stretch one solid from the floor to the top of the grid.
            assert!(vertices >= 4);
            bad[at..at + 2].copy_from_slice(&0u16.to_le_bytes());
            bad[at + 6..at + 8].copy_from_slice(&(u16::from(raw[5]) * mm * 4).to_le_bytes());
            assert!(Pack::parse(bad.into_boxed_slice()).is_none());
        }
    }

    #[test]
    fn fleet_cell_scars_respect_the_bearing() {
        for raw in FLEET {
            let pack = Pack::parse(raw.into()).unwrap();
            let root = &pack.groups[0];
            for upper in [false, true] {
                let in_layer = |p: Cell| (p[1] >= pack.turret_y) == upper;
                let draw = |hole: Option<Cell>, depth: f32| {
                    let mut buffers = std::array::from_fn(|_| MeshBuf::default());
                    pack.draw(
                        None,
                        [0.; 3],
                        [0.2; 3],
                        &mut buffers,
                        |p| in_layer(p) && Some(p) != hole,
                        |_| depth,
                        View::Cells,
                    );
                    buffers
                };
                let pristine = draw(None, 0.);
                assert!(pristine.iter().any(|b| !b.pos.is_empty()));
                assert!(pristine.iter().all(|b| b.scars.is_empty()));
                let (i, &(hole, _)) = root
                    .cells
                    .iter()
                    .enumerate()
                    .find(|(i, (p, _))| {
                        in_layer(*p)
                            && root.neighbours[*i]
                                .iter()
                                .any(|&j| j != OUTSIDE && in_layer(root.cells[usize::from(j)].0))
                    })
                    .unwrap();
                let exposed = root.neighbours[i]
                    .iter()
                    .filter(|&&j| j != OUTSIDE && in_layer(root.cells[usize::from(j)].0))
                    .count();
                let broken = draw(Some(hole), 0.5);
                let mut cuts = 0;
                for b in &broken {
                    assert_eq!(b.scars.len() * 4, b.pos.len());
                    cuts += b.scars.iter().filter(|(_, depth)| *depth == 0.).count();
                }
                assert_eq!(cuts, exposed);
            }
        }
    }

    #[test]
    fn fleet_colours_distinguish_teams_without_changing_geometry_or_cuts() {
        for raw in FLEET {
            let pack = Pack::parse(raw.into()).unwrap();
            assert!(pack.team_paint.iter().any(|&v| v > 0));
            assert!(Pack::parse(raw[..26].into()).is_none());
            for view in [View::Atlas, View::Mesh, View::Cells] {
                for damage in [false, true] {
                    let draw = |tint| {
                        let mut buffers = std::array::from_fn(|_| MeshBuf::default());
                        pack.draw(
                            None,
                            [0.; 3],
                            tint,
                            &mut buffers,
                            |[x, y, z]| !damage || (x ^ y ^ z) % 4 != 0,
                            |_| 0.,
                            view,
                        );
                        buffers
                    };
                    let ally = draw([0.14, 0.30, 0.40]);
                    let enemy = draw([0.44, 0.17, 0.12]);
                    let mut changed = 0;
                    let mut count = 0;
                    for (i, (a, b)) in ally.iter().zip(&enemy).enumerate() {
                        assert!(a.pos == b.pos && a.idx == b.idx && a.uv == b.uv);
                        if i == look::Finish::Steel as usize || i == look::Finish::Rubber as usize {
                            assert!(a.col == b.col);
                        }
                        changed += a.col.iter().zip(&b.col).filter(|(x, y)| x != y).count();
                        count += a.pos.len();
                    }
                    assert!(
                        changed * 20 > count,
                        "insufficient colour area: {changed}/{count}"
                    );
                }
            }
        }
        let base = [0.7, 0.3, 0.4];
        assert_eq!(
            team_colours(base, [0.2; 3], 0),
            (look::to_linear(base), [1.; 4])
        );
    }

    #[test]
    fn painted_rigs_bind_every_moving_frame_and_keep_uvs_after_breakup() {
        for (raw, scene, groups, total) in [
            (
                IRIS,
                include_str!("../../../../data/asset-studio/iris/scene.ron"),
                13,
                5737,
            ),
            (
                FUMAROLE,
                include_str!("../../../../data/asset-studio/fumarole/scene.ron"),
                2,
                10266,
            ),
        ] {
            let config =
                ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron")).unwrap();
            let layout = RangeLayout::from_ron(scene).unwrap();
            let r = BlastRange::with_layout(config, layout).unwrap();
            let pack = Pack::parse(raw.into()).unwrap();
            let body = &r.units[0].body;
            assert!(pack.matches(body));
            assert!(!Pack::parse(RAW.into()).unwrap().matches(body));
            assert!(pack.paint.is_some());
            assert_eq!(groups, pack.groups.len());
            assert_eq!(
                pack.groups.iter().map(|g| g.cells.len()).sum::<usize>(),
                total
            );
            assert_all_cell_faces(&pack);
            for (i, group) in pack.groups.iter().enumerate() {
                let mut patches = 0;
                for damage in [false, true] {
                    let mut buffers = std::array::from_fn(|_| MeshBuf::default());
                    pack.draw(
                        i.checked_sub(1),
                        [0.; 3],
                        [0.2; 3],
                        &mut buffers,
                        |[x, y, z]| !damage || (x ^ y ^ z) % 4 != 0,
                        |_| 0.,
                        View::Atlas,
                    );
                    for b in &buffers {
                        assert!(b.idx.iter().all(|i| (*i as usize) < b.pos.len()));
                        assert_eq!(b.nrm.len(), b.pos.len());
                        assert_eq!(b.uv.len(), b.pos.len());
                        for (&[u, v], &t) in b.uv.iter().zip(&b.tan) {
                            assert!((0. ..1.75).contains(&u) && (0. ..1.).contains(&v));
                            assert!(t.iter().all(|a| a.is_finite()));
                            if u >= 1. {
                                patches += 1;
                            }
                        }
                    }
                }
                if group.solids.iter().any(|s| s.stamp >= 13) {
                    assert!(patches > 0);
                }
            }
        }
    }

    #[test]
    fn damaged_panel_uses_its_original_uv_bounds_and_patch_range() {
        let pack = Pack::parse(IRIS.into()).unwrap();
        let panel = pack
            .groups
            .iter()
            .flat_map(|g| &g.solids)
            .find(|s| (13..=36).contains(&s.stamp) && s.portions.len() > 1)
            .unwrap();
        let id = (panel.stamp - 13) % 8;
        let side = (panel.stamp - 13) / 8;
        let axis = [Vec3::Y, Vec3::Z, Vec3::X][usize::from(side)];
        let (centre, u, v) = panel.panel(axis).unwrap();
        // Both sides use one projection in the original rigid coordinates.
        assert_eq!(panel.panel(-axis), Some((centre, u, v)));
        for &p in &panel.vertices {
            let d = p - panel.uv_centre;
            let uv = centre + Vec2::new(d.dot(u), d.dot(v));
            assert_eq!((uv.x * 4.) as u8, 4 + id % 2);
            assert_eq!((uv.y * 4.) as u8, id / 2);
        }
        let mut malformed = Reader {
            data: &[0xd1, 8],
            at: 0,
        };
        assert!(malformed.solid([24; 3], [0; 3], 200, 1, true).is_none());
        assert_eq!(malformed.at, 2);
    }

    #[test]
    fn sparse_debris_matches_complete_group_in_every_view() {
        let (pack, _) = rover();
        for (i, group) in pack.groups.iter().enumerate() {
            let mut cells = group
                .cells
                .iter()
                .rev()
                .step_by(23)
                .map(|p| p.0)
                .collect::<Vec<_>>();
            cells.push(cells[0]);
            assert!(cells.len() < group.cells.len() / 16);
            for view in [View::Atlas, View::Mesh, View::Cells] {
                let draw = |selection| {
                    let mut b = std::array::from_fn(|_| MeshBuf::default());
                    pack.draw_selected(
                        i.checked_sub(1),
                        [0.5; 3],
                        [0.2; 3],
                        &mut b,
                        |p| cells.contains(&p),
                        |p| if p[1] % 2 == 0 { 0.72 } else { 0. },
                        view,
                        selection,
                    );
                    b
                };
                let original = draw(None);
                let sparse = draw(Some(&cells));
                assert!(sparse.iter().any(|m| !m.is_empty()));
                for (a, b) in original.iter().zip(sparse) {
                    assert_eq!(a.pos, b.pos);
                    assert_eq!(a.col, b.col);
                    assert_eq!(a.nrm, b.nrm);
                    assert_eq!(a.tan, b.tan);
                    assert_eq!(a.idx, b.idx);
                    assert_eq!(a.uv, b.uv);
                    assert_eq!(a.scars, b.scars);
                }
            }
        }
    }

    #[test]
    fn rejects_corrupt_lengths_owners_and_trailing_data() {
        for len in [0, 3, 7, 10, 256, RAW.len() / 2, RAW.len() - 1] {
            assert!(Pack::parse(RAW[..len].into()).is_none());
        }
        let mut bytes = RAW.to_vec();
        bytes.push(0);
        assert!(Pack::parse(bytes.into_boxed_slice()).is_none());
        let mut bytes = RAW.to_vec();
        bytes[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Pack::parse(bytes.into_boxed_slice()).is_none());
    }

    #[test]
    fn exact_template_guards_wheels_finishes_cuts_and_scale() {
        let (pack, mut body) = rover();
        let source = body.clone();
        assert_eq!(body.segments.len(), 4);
        assert_eq!(body.wheel_radius, 7);
        for (i, seg) in body.segments.iter().enumerate() {
            assert_eq!(
                seg.attach.at,
                (
                    if i % 2 == 0 { 7 } else { 31 },
                    7,
                    if i < 2 { 4 } else { 24 }
                )
            );
        }
        let (cell, code) = pack.groups[1].cells[0];
        let [x, y, z] = cell.map(usize::from);
        body.segments[0]
            .body
            .set_finish(x, y, z, if code >> 4 == 1 { 2 } else { 1 });
        assert!(!pack.matches(&body));
        body = source.clone();
        body.segments[0].attach.at.0 += 1;
        assert!(!pack.matches(&body));
        body.segments[0].attach.at.0 = i16::MIN;
        assert!(!pack.matches(&body));
        body = source.clone();
        body.segments[0].attach.yaw = 8192;
        assert!(!pack.matches(&body));
        body = source.clone();
        body.segments[0].attach.turret = true;
        assert!(!pack.matches(&body));
        body = source.clone();
        body.wheel_radius = 0;
        assert!(!pack.matches(&body));
        body = source.clone();
        body.segments[0].body.set_cut(x, y, z, 1);
        assert!(!pack.matches(&body));
        body = source.clone();
        body.mm = 100;
        assert!(!pack.matches(&body));
        body = source;
        body.segments[0].body.remove(x, y, z);
        assert!(!pack.matches(&body));
    }

    fn draw(
        pack: &Pack,
        rigid: usize,
        present: impl Fn(Cell) -> bool,
        dent: impl Fn(Cell) -> f32,
    ) -> [MeshBuf; look::FINISHES] {
        let mut buffers = std::array::from_fn(|_| MeshBuf::default());
        pack.draw(
            rigid.checked_sub(1),
            [0.; 3],
            [0.2; 3],
            &mut buffers,
            present,
            dent,
            View::Atlas,
        );
        for (finish, b) in buffers.iter().enumerate() {
            assert!(b
                .uv
                .iter()
                .all(|&[u, v]| (4.0 * u) as usize + 4 * (4.0 * v) as usize == finish));
            assert_eq!(b.nrm.len(), b.pos.len());
            assert_eq!(b.uv.len(), b.pos.len());
            assert_eq!(b.tan.len(), b.pos.len());
            assert_eq!(b.col.len(), b.pos.len());
            assert!(b.idx.iter().all(|i| (*i as usize) < b.pos.len()));
            assert!(b.nrm.iter().all(|&n| Vec3::from(n).is_normalized()));
            assert!(b.pos.iter().flatten().all(|v| v.is_finite()));
        }
        buffers
    }

    #[test]
    fn diagnostic_cells_expose_every_physical_boundary_once_without_offsets_or_tilt() {
        assert_all_cell_faces(&rover().0);
    }

    fn assert_all_cell_faces(pack: &Pack) {
        use std::collections::BTreeSet;
        for (i, group) in pack.groups.iter().enumerate() {
            for damaged in [false, true] {
                let present = |[x, y, z]: Cell| !damaged || (x ^ y ^ z) % 4 != 0;
                let cells: BTreeSet<_> = group
                    .cells
                    .iter()
                    .map(|(p, _)| *p)
                    .filter(|p| present(*p))
                    .collect();
                let mut expected = BTreeSet::new();
                for &p in &cells {
                    for (d, _, _) in super::super::SIDES {
                        let next = std::array::from_fn(|a| p[a].wrapping_add(d[a] as u8));
                        if !cells.contains(&next) {
                            expected.insert((p, d));
                        }
                    }
                }
                let mut buffers = std::array::from_fn(|_| MeshBuf::default());
                pack.draw(
                    i.checked_sub(1),
                    [0.; 3],
                    [0.4; 3],
                    &mut buffers,
                    present,
                    |_| if damaged { 0.8 } else { 0. },
                    View::Cells,
                );
                for b in &buffers {
                    assert_eq!(b.pos.len() * 3, b.idx.len() * 2);
                    for (pts, ns) in b.pos.chunks_exact(4).zip(b.nrm.chunks_exact(4)) {
                        assert!(pts.iter().flatten().all(|p| *p == p.floor()));
                        let [a, b, c, e] = [0, 1, 2, 3].map(|i| Vec3::from_array(pts[i]));
                        let normal = (b - a).cross(c - a);
                        assert_eq!(normal.length_squared(), 1.);
                        assert_eq!(normal, (c - a).cross(e - a));
                        assert!(ns.iter().all(|n| *n == normal.to_array()));
                        let owner = ((a + c) * 0.5 - normal * 0.5)
                            .floor()
                            .to_array()
                            .map(|x| x as u8);
                        assert!(
                            expected.remove(&(owner, normal.as_ivec3().to_array())),
                            "unexpected face on {owner:?}"
                        );
                    }
                }
                assert!(expected.is_empty());
            }
        }
    }

    #[test]
    fn pristine_glb_triangle_budget_no_hidden_caps_or_ghost_geometry() {
        let (pack, _) = rover();
        let mut triangles = 0;
        for i in 0..pack.groups.len() {
            let full = draw(&pack, i, |_| true, |_| 0.);
            let gone = draw(&pack, i, |_| false, |_| 0.);
            for (b, g) in full.iter().zip(gone) {
                triangles += b.idx.len() / 3;
                assert!(b.scars.is_empty());
                assert!(g.idx.is_empty() && g.pos.is_empty());
            }
        }
        assert_eq!(triangles, 17_464);
    }

    #[test]
    fn complementary_halves_share_exact_cut_loops_without_recreating_solid_air() {
        let (pack, _) = rover();
        for (rigid, split) in [(0, 18), (1, 7), (4, 7)] {
            let left = draw(&pack, rigid, |p| p[0] < split, |_| 0.);
            let right = draw(&pack, rigid, |p| p[0] >= split, |_| 0.);
            let cuts = |side: &[MeshBuf]| {
                let mut pts = vec![];
                for b in side {
                    for (span, depth) in &b.scars {
                        assert_eq!(*depth, 0.);
                        pts.extend(b.pos[span.clone()].iter().map(|p| p.map(f32::to_bits)));
                    }
                }
                pts.sort_unstable();
                pts
            };
            let a = cuts(&left);
            assert!(!a.is_empty());
            assert_eq!(a, cuts(&right));
        }
    }

    #[test]
    fn whole_wreck_keeps_full_wheel_width_and_removed_anchors_stay_gone() {
        use crate::model::{
            attached_section_frames, range_section_geometry, section_frames, SectionArt,
            SectionModel,
        };
        use sim_core::{
            burst::chunk::{Chunk, Shape},
            damage::{Frame, V3},
        };
        let (pack, mut body) = rover();
        let config =
            ExplosionConfig::from_ron(include_str!("../../../../data/explosion.ron")).unwrap();
        let frame = Frame::new(&body, V3::ZERO, 0, V3::UP);
        let chunk = Chunk::from_body(
            0,
            0,
            Arc::new(body.clone()),
            [frame; 2],
            Shape::from_body(&body),
        );
        let (basis, offset) = section_frames(&chunk)[0];
        let centre = Vec3::from_array(frame.centre.map(|p| p.raw() as f32 / fx::ONE_RAW as f32));
        let scale = body.mm as f32 / voxel::unit::WORLD_MM as f32;
        for model in [
            None,
            Some(SectionModel {
                pack: &pack,
                view: View::Atlas,
                charred: true,
            }),
        ] {
            let buffers =
                range_section_geometry(&body, &chunk, [1.; 3], SectionArt::Plain, &config, model);
            let mut extent = [f32::INFINITY, f32::NEG_INFINITY];
            for (_, buf) in buffers {
                for p in buf.pos {
                    let z = (basis.transpose() * (Vec3::from_array(p) - offset) / scale + centre).z;
                    extent[0] = extent[0].min(z);
                    extent[1] = extent[1].max(z);
                }
            }
            assert!(
                extent[0].abs() < 0.1 && (extent[1] - body.vol.nz as f32).abs() < 0.1,
                "wheel width {extent:?}"
            );
        }
        let (x, y, z) = body.segments[0].attach.at;
        let mut damaged = body.clone();
        let (x, y, z) = (x as usize, y as usize, z as usize);
        body.vol.set(x, y, z, true);
        damaged.vol.set(x, y, z, false);
        assert!(attached_section_frames(&body, &body).any(|(i, _)| i == 0));
        assert!(attached_section_frames(&body, &damaged).all(|(i, _)| i != 0));
    }

    #[test]
    fn dent_is_local_and_never_opens_a_cross_section() {
        let (pack, _) = rover();
        // Pick an occupied point on the outer face of the tyre, even if a
        // different initial rotation moves a spoke out of the way.
        let cell = pack.groups[1]
            .cells
            .iter()
            .map(|(p, _)| *p)
            .filter(|&[x, _, z]| x == 7 && z == 0)
            .max_by_key(|p| p[1])
            .unwrap();
        let b = draw(&pack, 1, |_| true, |p| if p == cell { 0.72 } else { 0. });
        assert!(b.iter().any(|b| !b.scars.is_empty()));
        for b in b {
            for (span, depth) in b.scars {
                assert_eq!(depth, 0.72);
                for t in b
                    .idx
                    .chunks_exact(3)
                    .filter(|t| span.contains(&(t[0] as usize)))
                {
                    let [p, q, r] = std::array::from_fn(|i| Vec3::from(b.pos[t[i] as usize]));
                    let n = (q - p).cross(r - p);
                    if n.length_squared() > 1e-10 {
                        assert!(n.normalize().dot(Vec3::from(b.nrm[t[0] as usize])) > 0.999);
                    }
                }
                for &p in &b.pos[span] {
                    let distance =
                        (Vec3::from(p) - Vec3::from(cell.map(f32::from)) - Vec3::splat(0.5)).abs();
                    assert!(distance.max_element() < 1.55);
                }
            }
            for (&n, &t) in b.nrm.iter().zip(&b.tan) {
                let n = Vec3::from(n);
                let t3 = Vec3::new(t[0], t[1], t[2]);
                assert!(t3.is_finite() && t[3].is_finite());
                assert!((t3.length() - 1.0).abs() < 1e-4, "non-unit dent tangent {t:?}");
                assert!(n.dot(t3).abs() < 1e-4, "non-orthogonal dent tangent n={n:?} t={t3:?}");
                assert_eq!(t[3].abs(), 1.0);
            }
        }
    }

    #[test]
    fn partitioned_intact_draw_culls_covered_faces_and_avoids_scar_caps() {
        let (pack, _) = rover();
        let split_x = 18u8;
        let root = &pack.groups[0];
        let boundary_faces: usize = root
            .cells
            .iter()
            .enumerate()
            .map(|(i, &(p, _))| {
                let side = p[0] < split_x;
                root.neighbours[i]
                    .iter()
                    .filter(|&&n| n != OUTSIDE && (root.cells[usize::from(n)].0[0] < split_x) != side)
                    .count()
            })
            .sum();
        let boundary_tris = boundary_faces * 2;
        assert!(boundary_tris > 0);

        let count_tris = |bufs: &[MeshBuf; look::FINISHES]| -> usize {
            bufs.iter().map(|b| b.idx.len() / 3).sum()
        };

        for view in [View::Mesh, View::Atlas, View::Cells] {
            let mut unsplit = std::array::from_fn(|_| MeshBuf::default());
            pack.draw(None, [0.; 3], [0.2; 3], &mut unsplit, |_| true, |_| 0., view);
            assert!(unsplit.iter().all(|b| b.scars.is_empty()));

            let mut left = std::array::from_fn(|_| MeshBuf::default());
            pack.draw_partitioned(
                None,
                [0.; 3],
                [0.2; 3],
                &mut left,
                |_| true,
                |p| p[0] < split_x,
                |_| 0.,
                view,
            );
            let mut right = std::array::from_fn(|_| MeshBuf::default());
            pack.draw_partitioned(
                None,
                [0.; 3],
                [0.2; 3],
                &mut right,
                |_| true,
                |p| p[0] >= split_x,
                |_| 0.,
                view,
            );
            assert!(left.iter().all(|b| b.scars.is_empty()));
            assert!(right.iter().all(|b| b.scars.is_empty()));
            let (lt, rt, ut) = (count_tris(&left), count_tris(&right), count_tris(&unsplit));
            assert!(lt > 0 && rt > 0);
            assert!(
                lt + rt <= ut + boundary_tris,
                "view split bloated: left={lt} right={rt} unsplit={ut} boundary={boundary_tris}"
            );
            if view == View::Cells {
                assert_eq!(lt + rt, ut + boundary_tris);
            } else {
                assert_eq!(lt + rt, ut);
            }
        }

        // Removing a real cell still emits damage scars, unlike an intact partition boundary.
        let damaged_cell = root
            .solids
            .iter()
            .find_map(|s| {
                let mut left_cells = s
                    .portions
                    .iter()
                    .map(|p| root.cells[usize::from(p.owner)].0)
                    .filter(|p| p[0] < split_x);
                let first = left_cells.next()?;
                left_cells.next()?;
                Some(first)
            })
            .unwrap();
        let mut damaged = std::array::from_fn(|_| MeshBuf::default());
        pack.draw_partitioned(
            None,
            [0.; 3],
            [0.2; 3],
            &mut damaged,
            |p| p != damaged_cell,
            |p| p[0] < split_x,
            |_| 0.,
            View::Mesh,
        );
        assert!(damaged.iter().any(|b| !b.scars.is_empty()));
    }

    #[cfg(feature = "foundry")]
    #[test]
    fn studio_preloaded_vxm2_pack_evicts_resident_ktx2_and_reloads_on_demand() {
        use modding::range::RangeUnitKind;

        let _ = foundry::release_staged_pbr_ktx2();
        assert_eq!(foundry::staged_pbr_ktx2_bytes(), 0);

        let Some(bytes) = crate::model::vpak::load_fleet_vxm("Tank") else {
            return;
        };
        let tmp_path = std::env::temp_dir().join(format!(
            "rts_vox_preload_ktx2_evict_{}.vxm",
            std::process::id()
        ));
        std::fs::write(&tmp_path, &bytes).expect("write temp studio vxm");
        let pack = prepare_preloaded_pack(&tmp_path, 250).expect("prepare preloaded studio vxm2");
        let tex = pack.pbr_textures().expect("studio vxm2 pbr textures");
        assert!(tex.has_evicted_ktx2(), "--studio preload_pack must drain KTX2 blobs");
        assert_eq!(tex.resident_ktx2_bytes(), 0);
        assert_eq!(foundry::staged_pbr_ktx2_bytes(), 0);
        let reloaded = foundry::take_or_reload_pbr_ktx2_by_index(250)
            .expect("stream reload preloaded studio KTX2");
        let _ = std::fs::remove_file(&tmp_path);
        assert!(reloaded.byte_len() > 1024 * 1024);
        assert_eq!(foundry::staged_pbr_ktx2_bytes(), 0);
        let _ = RangeUnitKind::Tank;
    }
}
