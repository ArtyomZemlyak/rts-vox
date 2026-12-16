//! One face normal per exposed cell side, with optional quadrant art.
//! Uncut cells stay on the lattice. Only explicit cuts and recorded impact
//! dents can move a corner. Paint and material changes never change the shape.
use super::{MeshBuf, UnitBody, Vec3, SIDES};
use crate::look::{self, FINISHES};

#[derive(Default)]
struct Corner {
    origin: Vec3,
    faces: u8,
    dent: f32,
}

impl Corner {
    // Deform the same corner once for every finish meeting at it. Opposing
    // faces touch at thin sheets and diagonal contacts, which must stay put.
    fn dented(&self) -> Vec3 {
        if self.dent <= 0. || self.faces & (self.faces >> 1) & 0b010101 != 0 {
            return self.origin;
        }
        let mut outward = Vec3::ZERO;
        for (i, (axis, _, _)) in SIDES.iter().enumerate() {
            if self.faces & (1 << i) != 0 {
                outward += Vec3::from_array(axis.map(|x| x as f32));
            }
        }
        self.origin - outward.normalize_or_zero() * (DENT_DEPTH * self.dent.min(1.))
    }
}

struct Quad {
    corners: [usize; 4],
    cell: [u8; 3],
    side: usize,
    finish: usize,
    adjacent: Option<u8>,
}

#[path = "planes.rs"]
mod planes;

pub(super) const DENT_DEPTH: f32 = 0.13;

// A diagonal through the shorter span usually gives the quieter shading.
// Require both triangles to retain a positive projected area first.
fn triangles(p: [Vec3; 4], axis: Vec3) -> [u32; 6] {
    let area = |i: usize, j: usize, k: usize| (p[j] - p[i]).cross(p[k] - p[i]).dot(axis);
    let a = area(0, 1, 2).min(area(0, 2, 3));
    let b = area(0, 1, 3).min(area(1, 2, 3));
    if (a < 0.05 && b > a)
        || (b >= 0.05 && p[0].distance_squared(p[2]) > p[1].distance_squared(p[3]))
    {
        [0, 1, 3, 1, 2, 3]
    } else {
        [0, 1, 2, 0, 2, 3]
    }
}

/// Rebase a sheet's face samples onto an axis-aligned imported part.
/// Parent offsets are local to the preceding joint, not the root.
pub fn segment_micro(root: &UnitBody, index: usize, micro: &str) -> String {
    use std::fmt::Write;
    let mut origin = [0i32;3];
    let mut j=index;
    loop {
        let a=&root.segments[j].attach;
        let at=[a.at.0,a.at.1,a.at.2];
        let pivot=[a.pivot.0,a.pivot.1,a.pivot.2];
        for i in 0..3 {origin[i]+=i32::from(at[i])-i32::from(pivot[i])}
        if a.parent==0 {break}
        j=usize::from(a.parent)-1;
    }
    let b=&root.segments[index].body;
    let [nx,ny]=[root.vol.nx,root.vol.ny].map(usize::from);
    let [w,h,d]=[b.vol.nx,b.vol.ny,b.vol.nz].map(usize::from);
    let mut out=String::new();
    for (pos,side,c) in modding::range::RangeBody::micro_tiles(micro).flatten(){
        let src=[pos%nx,pos/nx%ny,pos/(nx*ny)];
        let [x,y,z]=std::array::from_fn(|i|(src[i] as i32-origin[i]) as usize);
        if x<w && y<h && z<d && b.vol.get(x,y,z) {
            write!(out,"{:05x}{:x}{:x}{:x}{:x}{:x}",x+w*(y+h*z),side,c[0],c[1],c[2],c[3]).unwrap();
        }
    }
    out
}

/// Root mesh in local voxel units. The returned array maps each group of
/// four output vertices to its exact source cell, including after damage.
pub fn raster_body_to_mesh(
    body: &UnitBody,
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    micro: &str,
    dent: impl Fn([u8; 3]) -> f32,
) -> Owners {
    layer_mesh(body, tint, centre, outs, micro, 0..body.vol.ny, dent)
}

/// Missing or rejected polygon packs leave a plain physical import. Keep
/// its full cells on the lattice. Authored planes are still real cuts, and
/// an actual micro-paint sheet retains its original raster meshing rules.
pub fn imported_body_to_mesh(
    body: &UnitBody,
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    micro: &str,
    dent: impl Fn([u8; 3]) -> f32,
) -> Owners {
    if !micro.is_empty() {
        return raster_body_to_mesh(body, tint, centre, outs, micro, dent);
    }
    let size = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
    let mut grid = Grid::whole(body, vec![None; size.iter().product()]);
    grid.explicit_planes = true;
    mesh_tiles(grid, tint, centre, outs, dent)
}

pub(super) fn layer_mesh(
    body: &UnitBody,
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    micro: &str,
    rows: std::ops::Range<u8>,
    dent: impl Fn([u8; 3]) -> f32,
) -> Owners {
    let size = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
    let mut tiles = vec![None; size.iter().product()];
    for (index, side, codes) in modding::range::RangeBody::micro_tiles(micro).flatten() {
        if let Some(slot) = tiles.get_mut(index) {
            *slot = Some((side, codes));
        }
    }
    let mut grid = Grid::whole(body, tiles);
    grid.lo[1] = rows.start.into();
    grid.hi[1] = rows.end.into();
    mesh_tiles(grid, tint, centre, outs, dent)
}

type Tile = Option<(u8, [u8; 4])>;

/// Mesh only the bounding box of a loose piece. Keep the source pivot and
/// original tile addresses, including face orientation at newly opened cuts.
#[allow(clippy::too_many_arguments)]
pub(super) fn detached_mesh(
    source: &UnitBody,
    cells: &[([u8; 3], voxel::Part, u8)],
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    micro: &str,
    owner: impl Fn([u8; 3]) -> [u8; 3],
    dent: impl Fn([u8; 3]) -> f32,
) -> Owners {
    if cells.is_empty() {
        return std::array::from_fn(|_| Vec::new());
    }
    let mut lo = [u8::MAX; 3];
    let mut hi = [0; 3];
    for (p, _, _) in cells {
        for a in 0..3 {
            lo[a] = lo[a].min(p[a]);
            hi[a] = hi[a].max(p[a]);
        }
    }
    let [nx, ny, nz] = std::array::from_fn(|a| hi[a] - lo[a] + 1);
    let mut part = UnitBody::new_scaled(nx, ny, nz, 1, source.mm);
    for &(p, role, code) in cells {
        let [x, y, z] = std::array::from_fn(|a| usize::from(p[a] - lo[a]));
        part.set(x, y, z, role);
        part.set_finish(x, y, z, code);
        let [sx, sy, sz] = p.map(usize::from);
        let cut = source.cut_at(sx, sy, sz);
        if cut != 0 {
            part.set_cut(x, y, z, cut);
        }
    }
    let [w, h, d] = [nx, ny, nz].map(usize::from);
    let [sx, sy] = [source.vol.nx, source.vol.ny].map(usize::from);
    let [ox, oy, oz] = lo.map(usize::from);
    let mut tiles = vec![None; w * h * d];
    for (i, side, codes) in modding::range::RangeBody::micro_tiles(micro).flatten() {
        let x = (i % sx).wrapping_sub(ox);
        let y = (i / sx % sy).wrapping_sub(oy);
        let z = (i / sx / sy).wrapping_sub(oz);
        if x < w && y < h && z < d {
            tiles[(z * h + y) * w + x] = Some((side, codes));
        }
    }
    let pivot = std::array::from_fn(|a| centre[a] - f32::from(lo[a]));
    let source_cell = |p: [u8; 3]| owner(std::array::from_fn(|a| p[a] + lo[a]));
    // A piece from the middle of a shaped model can contain only full
    // cubes. Keep the parent meshing rule even if no roof cell detached.
    let mut grid = Grid::whole(&part, tiles);
    grid.explicit_planes = source.has_cuts() || micro.is_empty();
    let mut faces = mesh_tiles(grid, tint, pivot, outs, |p| dent(source_cell(p)));
    for face in faces.iter_mut().flatten() {
        face.cell = source_cell(face.cell);
    }
    faces
}

/// Direction is that of the source cell face, even on a fitted plane.
/// Test the actual neighbouring cell when identifying fresh damage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FaceOwner {
    pub cell: [u8; 3],
    side: u8,
}

impl FaceOwner {
    pub(super) fn neighbour(self) -> Option<[u8; 3]> {
        let (_, axis, plus) = SIDES[self.side as usize];
        let mut cell = self.cell;
        cell[axis] = cell[axis].checked_add_signed(if plus { 1 } else { -1 })?;
        Some(cell)
    }

    pub fn outward(self) -> Vec3 {
        Vec3::from_array(SIDES[self.side as usize].0.map(|x| x as f32))
    }
}

pub type Owners = [Vec<FaceOwner>; FINISHES];

struct Grid<'a> {
    explicit_planes: bool,
    body: &'a UnitBody,
    lo: [usize; 3],
    hi: [usize; 3],
    occupied: Option<&'a dyn Fn(usize, usize, usize) -> bool>,
    tiles: Vec<Tile>,
    paint: Option<super::Paint>,
}

impl<'a> Grid<'a> {
    fn whole(body: &'a UnitBody, tiles: Vec<Tile>) -> Self {
        Self {
            body,
            lo: [0; 3],
            hi: [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from),
            explicit_planes: body.has_cuts(),
            occupied: None,
            tiles,
            paint: None,
        }
    }

    fn solid(&self, [x, y, z]: [usize; 3]) -> bool {
        if let Some(selected) = self.occupied {
            selected(x, y, z)
        } else {
            self.body.vol.get(x, y, z)
        }
    }
}

/// Stock layers are clipped at their rotation plane. Keep template coordinates
/// for paint and damage, even when only a small detached patch is being built.
#[allow(clippy::too_many_arguments)]
pub(super) fn panel_mesh(
    body: &UnitBody,
    tint: [f32; 3],
    centre: [f32; 3],
    scale: f32,
    outs: &mut [MeshBuf; FINISHES],
    paint: Option<super::Paint>,
    (lo, hi): ([usize; 3], [usize; 3]),
    occupied: &dyn Fn(usize, usize, usize) -> bool,
    dent: impl Fn([u8; 3]) -> f32,
    original: Option<&UnitBody>,
) -> Owners {
    let starts = outs.each_ref().map(|b| b.pos.len());
    let owners = mesh_tiles(
        Grid {
            body,
            lo,
            hi,
            explicit_planes: body.has_cuts(),
            occupied: Some(occupied),
            tiles: Vec::new(),
            paint,
        },
        tint,
        centre,
        outs,
        &dent,
    );
    for ((buf, start), faces) in outs.iter_mut().zip(starts).zip(&owners) {
        if scale != 1. {
            for p in &mut buf.pos[start..] {
                *p = p.map(|x| x * scale);
            }
        }
        // Keep authored planes fixed. A visible band beside a shorter
        // neighbour is not a newly exposed scar unless that cell is gone.
        if let Some(original) = original {
            let v = &original.vol;
            for (i, face) in faces.iter().enumerate() {
                let from = start + 4 * i;
                let depth = dent(face.cell);
                if face.neighbour().is_some_and(|p| {
                    let [x, y, z] = p.map(usize::from);
                    x < v.nx as usize && y < v.ny as usize && z < v.nz as usize
                        && super::scars::same_frame(face.cell[1], p[1], original.turret_y)
                        && v.get(x, y, z)
                        && (!(0..3).all(|a| (lo[a]..hi[a]).contains(&usize::from(p[a])))
                            || !occupied(x, y, z))
                }) {
                    buf.scars.push((from..from + 4, 0.));
                } else if depth > 0. {
                    buf.scars.push((from..from + 4, depth.min(1.)));
                }
            }
        }
    }
    owners
}

fn mesh_tiles(
    grid: Grid<'_>,
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    dent: impl Fn([u8; 3]) -> f32,
) -> Owners {
    // Faces may be appended to an existing buffer by the section renderer.
    let starts = outs.each_ref().map(|b| b.pos.len());
    let body = grid.body;
    let size: [usize; 3] = std::array::from_fn(|a| grid.hi[a] - grid.lo[a]);
    let strides = [1, size[0] + 1, (size[0] + 1) * (size[1] + 1)];
    let mut index = vec![usize::MAX; strides[2] * (size[2] + 1)];
    let mut nodes = Vec::<Corner>::new();
    let mut faces = Vec::new();
    for z in grid.lo[2]..grid.hi[2] {
        for y in grid.lo[1]..grid.hi[1] {
            for x in grid.lo[0]..grid.hi[0] {
                if !grid.solid([x, y, z]) {
                    continue;
                }
                let at = [x, y, z];
                let cell = at.map(|a| a as u8);
                for (side, (_, axis, plus)) in SIDES.iter().copied().enumerate() {
                    let mut q = at;
                    q[axis] = if plus {
                        q[axis] + 1
                    } else {
                        q[axis].wrapping_sub(1)
                    };
                    let adjacent =
                        if (grid.lo[axis]..grid.hi[axis]).contains(&q[axis]) && grid.solid(q) {
                            let other = body.cut_at(q[0], q[1], q[2]);
                            if axis == 1 {
                                // Only a full lower cell seals a vertical interface.
                                let lower = if plus { body.cut_at(x, y, z) } else { other };
                                if lower == 0 {
                                    continue;
                                }
                                None
                            } else if other == 0 {
                                continue;
                            } else {
                                Some(other)
                            }
                        } else {
                            None
                        };
                    let f = look::finish_of(body.finish_at(x, y, z), body.part_at(x, y, z));
                    let u = (axis + if plus { 1 } else { 2 }) % 3;
                    let v = 3 - axis - u;
                    let strength = dent(cell);
                    let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(i, j)| {
                        let mut p = at;
                        p[axis] += usize::from(plus);
                        p[u] += i;
                        p[v] += j;
                        let key = (p[0] - grid.lo[0])
                            + (p[1] - grid.lo[1]) * strides[1]
                            + (p[2] - grid.lo[2]) * strides[2];
                        if index[key] == usize::MAX {
                            index[key] = nodes.len();
                            nodes.push(Corner {
                                origin: Vec3::from_array(p.map(|a| a as f32)),
                                ..Default::default()
                            });
                        }
                        let n = &mut nodes[index[key]];
                        n.faces |= 1 << side;
                        n.dent = n.dent.max(strength);
                        index[key]
                    });
                    faces.push(Quad {
                        corners,
                        cell,
                        side,
                        finish: f as usize,
                        adjacent,
                    });
                }
            }
        }
    }
    let mut owners: Owners = std::array::from_fn(|_| Vec::new());
    let colours = look::FINISH_ALL.map(|f| look::to_linear(look::finish_srgb(f, tint)));
    for f in faces {
        let mut points = f.corners.map(|i| nodes[i].origin);
        if grid.explicit_planes {
            let [x, y, z] = f.cell.map(usize::from);
            let (_, axis, plus) = SIDES[f.side];
            let Some(clipped) = planes::clip(
                points,
                Vec3::from(f.cell.map(f32::from)),
                axis,
                plus,
                body.cut_at(x, y, z),
                f.adjacent,
            ) else {
                continue;
            };
            points = clipped;
        }
        let centre = Vec3::from_array(centre);
        // Keep explicit cuts in lattice coordinates through subdivision.
        let points = if grid.explicit_planes {
            points
        } else {
            f.corners.map(|i| nodes[i].dented() - centre)
        };
        let axis = Vec3::from_array(SIDES[f.side].0.map(|x| x as f32));
        let normal = (points[2] - points[0])
            .cross(points[3] - points[1])
            .normalize_or(axis);
        let mut emit = |points: [Vec3; 4], finish: usize, colour: [f32; 4]| {
            // Keep the 4-vertex / 6-index owner contract for triangular
            // end caps by putting the spare vertex on an existing edge.
            let mut points = points;
            if grid.explicit_planes {
                if let Some(i) = (0..4).find(|&j| points[j] == points[(j + 1) % 4]) {
                    let prev = (i + 3) % 4;
                    points[i] = (points[i] + points[prev]) * 0.5;
                }
                points = points.map(|v| v - centre);
            }
            let out = &mut outs[finish];
            owners[finish].push(FaceOwner {
                cell: f.cell,
                side: f.side as u8,
            });
            let base = out.pos.len() as u32;
            for p in points {
                out.pos.push(p.to_array());
                out.nrm.push(normal.to_array());
                out.col.push(colour);
            }
            out.idx.extend(triangles(points, axis).map(|j| base + j));
        };
        let [x, y, z] = f.cell.map(usize::from);
        let tile = grid
            .tiles
            .get((z * usize::from(body.vol.ny) + y) * usize::from(body.vol.nx) + x)
            .copied()
            .flatten();
        let base = f.cell.map(i32::from);
        let ink = grid
            .paint
            .and_then(|paint| paint.tile(base, f.side, &colours));
        let raster = tile.filter(|(side, _)| usize::from(*side) == f.side);
        if let Some(t) = ink.filter(|t| *t == [t[0]; 4]) {
            emit(points, f.finish, t[0]);
        } else if raster.is_some() || ink.is_some() {
            // Use lattice coordinates for paint so a cut never inherits the
            // wrong face. Stock ink retains the substrate's physical finish.
            for k in 0..4 {
                let origin = nodes[f.corners[k]].origin.as_ivec3().to_array();
                let d: [usize; 3] = std::array::from_fn(|i| (origin[i] - base[i]) as usize);
                let (finish, colour) = if let Some((_, codes)) = raster {
                    let [dx, dy, dz] = d;
                    let uv = match f.side / 2 {
                        0 => dz + 2 * (1 - dy),
                        1 => dx + 2 * dz,
                        _ => dx + 2 * (1 - dy),
                    };
                    let material = usize::from(codes[uv] - 1);
                    (material, colours[material])
                } else {
                    let (u, v) = super::others(f.side / 2);
                    (f.finish, ink.unwrap()[d[u] + 2 * d[v]])
                };
                let (_, axis, plus) = SIDES[f.side];
                let patch = if grid.explicit_planes
                    && axis != 1
                    && (body.cut_at(x, y, z) != 0 || f.adjacent.is_some())
                {
                    // Clip each *original* painted quadrant independently.
                    // Subdividing the clipped face would squeeze hidden paint
                    // into the visible band and mix sides of a triangular tip.
                    let lattice = f.corners.map(|i| nodes[i].origin);
                    let Some(patch) = planes::clip(
                        quarter(lattice, k),
                        Vec3::from(f.cell.map(f32::from)),
                        axis,
                        plus,
                        body.cut_at(x, y, z),
                        f.adjacent,
                    ) else {
                        continue;
                    };
                    patch
                } else {
                    quarter(points, k)
                };
                emit(patch, finish, colour);
            }
        } else {
            emit(points, f.finish, colours[f.finish]);
        }
    }
    for (start, buf) in starts.into_iter().zip(outs) {
        crate::unit_surface::map_quads(buf, start, f32::from(body.mm) / 1000.0);
    }
    owners
}

// Shared midpoints maintain continuous positions along material boundaries.
fn quarter(p: [Vec3; 4], k: usize) -> [Vec3; 4] {
    [
        p[k],
        (p[k] + p[(k + 1) % 4]) * 0.5,
        (p[0] + p[1] + p[2] + p[3]) * 0.25,
        (p[k] + p[(k + 3) % 4]) * 0.5,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use voxel::unit::{Part, FINISH_ENAMEL, FINISH_IVORY};

    #[test]
    fn detached_cubes_keep_the_shape_rule_of_their_source() {
        let mut b = UnitBody::new(4, 3, 3, 1);
        let mut cells = Vec::new();
        for x in 0..3 {
            for y in 0..3 {
                for z in 0..3 {
                    b.set(x, y, z, Part::Armour);
                    cells.push(([x as u8, y as u8, z as u8], Part::Armour, FINISH_IVORY));
                }
            }
        }
        b.set(3, 0, 0, Part::Armour);
        b.set_cut(3, 0, 0, 1);
        let mut out = std::array::from_fn(|_| MeshBuf::default());
        let faces = detached_mesh(&b, &cells, [1.; 3], [0.; 3], &mut out, "", |p| p, |_| 0.);
        assert_eq!(faces.iter().map(Vec::len).sum::<usize>(), 54);
        for p in out.iter().flat_map(|mesh| mesh.pos.iter()).flatten() {
            assert_eq!(p.fract(), 0.);
        }
    }

    #[test]
    fn slab_hides_bottom_paint_instead_of_rescaling_the_tile() {
        let mut b = UnitBody::new(2, 1, 1, 1);
        b.set(0, 0, 0, Part::Armour);
        b.set(1, 0, 0, Part::Armour);
        b.set_cut(1, 0, 0, 1);
        let mut out = std::array::from_fn(|_| MeshBuf::default());
        let owners = raster_body_to_mesh(&b, [1.; 3], [0.2; 3], &mut out, "0000009abc", |_| 0.);
        let mut codes = Vec::new();
        for (i, faces) in owners.iter().enumerate() {
            for (j, owner) in faces.iter().enumerate() {
                if owner.cell == [0, 0, 0] && owner.side == 0 {
                    codes.push(i + 1);
                    assert!(out[i].pos[j * 4..j * 4 + 4].iter().all(|p| p[1] >= 0.3));
                }
            }
        }
        assert_eq!(codes, [9, 10]);
    }

    #[test]
    fn clipped_cells_have_exact_volume_and_no_degenerate_faces() {
        for first in 0..=5 {
            for second in 0..=5 {
                for axis in 0..3 {
                    let mut dims = [1; 3];
                    dims[axis] = 2;
                    let mut b = UnitBody::new(dims[0], dims[1], dims[2], 1);
                    for (i, c) in [first, second].into_iter().enumerate() {
                        let mut cell = [0; 3];
                        cell[axis] = i;
                        let [x, y, z] = cell;
                        b.set(x, y, z, Part::Armour);
                        if c != 0 {
                            b.set_cut(x, y, z, c);
                        }
                    }
                    let mut out = std::array::from_fn(|_| MeshBuf::default());
                    let owners = raster_body_to_mesh(
                        &b,
                        [1.; 3],
                        [0.; 3],
                        &mut out,
                        &format!("00000{}9abc00001{}9abc", 2 * axis, 2 * axis + 1),
                        |_| 0.,
                    );
                    let mut volume = 0.;
                    for (mesh, group) in out.iter().zip(&owners) {
                        assert_eq!(mesh.idx.len(), 6 * group.len());
                        for (face, owner) in mesh.idx.chunks_exact(6).zip(group) {
                            for tri in face.chunks_exact(3) {
                                let [a, b, c] = [tri[0], tri[1], tri[2]]
                                    .map(|i| Vec3::from_array(mesh.pos[i as usize]));
                                let n = (b - a).cross(c - a);
                                assert!(
                                    n.dot(owner.outward()) > 1e-6,
                                    "{first}/{second}: {a:?} {b:?} {c:?}"
                                );
                                volume += a.dot(n) / 6.;
                            }
                        }
                    }
                    let expected = [first, second]
                        .into_iter()
                        .map(|k| if k == 0 { 1. } else { 0.5 })
                        .sum::<f32>();
                    assert!(
                        (volume - expected).abs() < 0.0001,
                        "{axis} {first}/{second}: {volume}"
                    );
                }
            }
        }
    }

    fn check(body: &UnitBody, dent: f32) -> [MeshBuf; FINISHES] {
        let mut out = std::array::from_fn(|_| MeshBuf::default());
        let owners = raster_body_to_mesh(body, [1.0; 3], [0.0; 3], &mut out, "", |at| {
            if at[0] % 2 == 0 {
                dent
            } else {
                0.0
            }
        });
        let mut shared = BTreeMap::new();
        for (k, buf) in out.iter().enumerate() {
            assert_eq!(buf.pos.len(), 4 * owners[k].len());
            assert_eq!(buf.idx.len(), 6 * owners[k].len());
            assert_eq!(buf.pos.len(), buf.uv.len());
            assert_eq!(buf.pos.len(), buf.tan.len());
            for (j, point) in buf.pos.iter().enumerate() {
                let p = Vec3::from_array(*point);
                let node = p.round();
                assert!(node.distance(p) <= DENT_DEPTH * dent + 0.00001);
                if dent == 0. {
                    assert_eq!(p, node, "an intact corner left the cell grid");
                }
                let old = shared.entry(node.as_ivec3().to_array()).or_insert(*point);
                assert_eq!(*old, *point, "split in shared corner");
                let n = Vec3::from_array(buf.nrm[j]);
                let [a, b, c, sign] = buf.tan[j];
                let t = Vec3::new(a, b, c);
                assert!(n.is_normalized() && t.is_normalized());
                assert!(n.dot(t).abs() < 0.001 && sign.abs() == 1.0);
            }
            for quad in buf.nrm.chunks_exact(4) {
                assert!(quad.iter().all(|n| n == &quad[0]), "rounded an edge");
            }
            if dent == 0. {
                for (quad, face) in buf.nrm.chunks_exact(4).zip(&owners[k]) {
                    assert!(quad.iter().all(|n| Vec3::from(*n) == face.outward()));
                }
            }
            for (face, owner) in buf.idx.chunks_exact(6).zip(&owners[k]) {
                let [x, y, z] = owner.cell.map(usize::from);
                assert!(body.vol.get(x, y, z));
                assert_eq!(
                    look::finish_of(body.finish_at(x, y, z), body.part_at(x, y, z)) as usize,
                    k
                );
                let source = Vec3::new(x as f32, y as f32, z as f32) + Vec3::splat(0.5);
                for tri in face.chunks_exact(3) {
                    let [a, b, c] =
                        [tri[0], tri[1], tri[2]].map(|i| Vec3::from_array(buf.pos[i as usize]));
                    let normal = (b - a).cross(c - a);
                    let axis = ((a.round() + b.round() + c.round()) / 3.0 - source) * 2.0;
                    let outward = axis
                        .to_array()
                        .map(|x| if x.abs() > 0.9 { x.signum() } else { 0.0 });
                    assert_eq!(owner.outward().to_array(), outward);
                    assert!(normal.dot(owner.outward()) > 1e-5, "inverted triangle");
                }
            }
        }
        out
    }

    #[test]
    fn straight_raster_box_has_no_raised_corner_tips() {
        let mut body = UnitBody::new(12, 8, 10, 1);
        for z in 0..10 {
            for y in 0..8 {
                for x in 0..12 {
                    body.set(x, y, z, Part::Armour);
                }
            }
        }
        let mesh = check(&body, 0.);
        let on_grid = |mesh: &[MeshBuf]| {
            mesh.iter()
                .flat_map(|b| &b.pos)
                .flatten()
                .all(|x| x.fract() == 0.)
        };
        assert!(on_grid(&mesh));
        // A single step next to a shoulder is a fitting, not a ramp.
        for x in 0..6 {
            for z in 0..10 {
                assert!(body.remove(x, 7, z));
            }
        }
        assert!(on_grid(&check(&body, 0.)));
    }

    #[test]
    fn sideways_and_inverted_steps_keep_their_own_axis_normals() {
        for run in 1..=4 {
            let mut body = UnitBody::new(14, 18, 34, 1);
            for z in 0..34 {
                for x in 0..14 {
                    for y in 0..18 {
                        if x + z / run >= 10 {
                            body.set(x, y, z, Part::Armour);
                        }
                    }
                }
            }
            let mut out = std::array::from_fn(|_| MeshBuf::default());
            let owners = raster_body_to_mesh(&body, [1.; 3], [0.; 3], &mut out, "", |_| 0.);
            let mut directions = [0; 2];
            for (buf, cells) in out.iter().zip(owners) {
                for (quad, source) in buf.nrm.chunks_exact(4).zip(cells) {
                    let [x, y, z] = source.cell.map(usize::from);
                    if (6..12).contains(&y) && (3..=6).contains(&x) && x + z / run == 10 {
                        assert!(
                            quad.iter().all(|n| Vec3::from(*n) == source.outward()),
                            "{run} {source:?} {quad:?}"
                        );
                        let outward = source.outward();
                        assert!(outward == Vec3::NEG_X || outward == Vec3::NEG_Z);
                        directions[usize::from(outward == Vec3::NEG_X)] += 1;
                    }
                }
            }
            assert!(directions.iter().all(|&n| n >= 20));
        }
    }

    #[test]
    fn painted_stock_keeps_layer_ownership_and_remote_panels_across_damage() {
        use super::super::{stock_paint, unit_to_mesh};
        let paint = stock_paint(modding::range::RangeUnitKind::Tank, None);
        let mut body = voxel::unit::tank();
        let split = body.turret_y as usize;
        let draw = |b: &UnitBody, rows| {
            let mut out = std::array::from_fn(|_| MeshBuf::default());
            let owners = unit_to_mesh(b, [0.3; 3], rows, [0.; 3], &mut out, paint, |_| 0.).unwrap();
            let mut panels = Vec::new();
            for (buf, owners) in out.into_iter().zip(owners) {
                assert_eq!(buf.pos.len(), buf.uv.len());
                for (i, f) in owners.into_iter().enumerate() {
                    let [x, y, z] = f.cell.map(usize::from);
                    assert!(b.vol.get(x, y, z) && (rows.0..rows.1).contains(&y));
                    panels.push((
                        f,
                        buf.pos[4 * i..4 * i + 4].to_vec(),
                        buf.nrm[4 * i],
                        buf.col[4 * i],
                    ));
                }
            }
            panels
        };
        assert!(draw(&body, (split + 1, split)).is_empty());
        assert!(!draw(&body, (split, usize::MAX)).is_empty());
        let before = draw(&body, (0, split));
        let lost = before.iter().map(|f| f.0.cell).min().unwrap();
        let [x, y, z] = lost.map(usize::from);
        assert!(body.remove(x, y, z));
        let after = draw(&body, (0, split));
        assert!(after.iter().all(|f| f.0.cell != lost));
        let mut a = before;
        let mut b = after;
        a.retain(|f| f.0.cell[0] > lost[0] + 12);
        b.retain(|f| f.0.cell[0] > lost[0] + 12);
        assert!(!a.is_empty() && a == b);
    }

    #[test]
    fn stock_quarters_keep_full_coverage_and_winding_under_dents() {
        use super::super::{stock_paint, unit_to_mesh};
        use modding::range::RangeUnitKind::*;
        for (kind, body) in [
            (Tank, voxel::unit::tank()),
            (Strider, voxel::unit::strider()),
            (Spider, voxel::unit::spider()),
            (KilFactoryT1, voxel::unit::kil_factory(1)),
            (KilFactoryT2, voxel::unit::kil_factory(2)),
            (KilFactoryT3, voxel::unit::kil_factory(3)),
            (KilFactoryT4, voxel::unit::kil_factory(4)),
        ] {
            let paint = stock_paint(kind, None);
            let split = body.turret_y;
            let mut out = std::array::from_fn(|_| MeshBuf::default());
            for (lo, hi) in [(0, split), (split, body.vol.ny)] {
                if lo == hi {
                    continue;
                }
                let start = out.each_ref().map(|b| b.pos.len());
                let faces = unit_to_mesh(
                    &body,
                    [0.26; 3],
                    (lo as usize, hi as usize),
                    [0.; 3],
                    &mut out,
                    paint,
                    |[x, y, z]| f32::from((x ^ y ^ z) & 1),
                )
                .unwrap();
                // Each address must be an exposed face, drawn as one quad
                // or four consecutive quarters, never both.
                let mut count = std::collections::BTreeMap::new();
                for (i, buf) in out.iter().enumerate() {
                    assert_eq!(buf.pos.len(), buf.uv.len());
                    assert_eq!(buf.pos.len(), buf.tan.len());
                    assert_eq!(buf.pos.len() - start[i], 4 * faces[i].len());
                    let indices = &buf.idx[start[i] / 4 * 6..];
                    assert_eq!(indices.len(), faces[i].len() * 6);
                    for (face, triangles) in faces[i].iter().zip(indices.chunks_exact(6)) {
                        *count.entry((face.cell, face.side)).or_insert(0u8) += 1;
                        for tri in triangles.chunks_exact(3) {
                            let [a, b, c] =
                                [tri[0], tri[1], tri[2]].map(|j| Vec3::from(buf.pos[j as usize]));
                            assert!(
                                (b - a).cross(c - a).dot(face.outward()) > 1e-5,
                                "{kind:?} {face:?} inverted quarter {a:?} {b:?} {c:?}"
                            );
                        }
                    }
                }
                let dims = [body.vol.nx, hi, body.vol.nz].map(i32::from);
                for x in 0..body.vol.nx {
                    for y in lo..hi {
                        for z in 0..body.vol.nz {
                            let p = [x, y, z];
                            if !body.vol.get(x as usize, y as usize, z as usize) {
                                continue;
                            }
                            for (side, (dir, _, _)) in SIDES.iter().enumerate() {
                                let q: [i32; 3] = std::array::from_fn(|k| i32::from(p[k]) + dir[k]);
                                if q[1] >= i32::from(lo)
                                    && q.iter().zip(dims).all(|(&c, b)| (0..b).contains(&c))
                                    && body.vol.get(q[0] as usize, q[1] as usize, q[2] as usize)
                                {
                                    continue;
                                }
                                assert!(
                                    matches!(count.remove(&(p, side as u8)), Some(1 | 4)),
                                    "{kind:?} missing surface {p:?} {side}"
                                );
                            }
                        }
                    }
                }
                assert!(count.is_empty(), "{kind:?} stray paint");
            }
        }
    }

    #[test]
    fn compound_steps_preserve_mirror_symmetry() {
        let mut body = UnitBody::new(8, 8, 8, 1);
        for x in 0..8 {
            for z in 0..8 {
                let height = 1 + x.min(7 - x) + z.min(7 - z);
                for y in 0..height {
                    body.set(x, y, z, Part::Armour);
                }
            }
        }
        let corners: BTreeMap<_, _> = check(&body, 0.0)
            .into_iter()
            .flat_map(|buf| buf.pos)
            .map(Vec3::from_array)
            .map(|p| (p.round().as_ivec3().to_array(), p))
            .collect();
        for (&key, &p) in &corners {
            for axis in [0, 2] {
                let mut other = key;
                other[axis] = 8 - key[axis];
                let mut reflected = p;
                reflected[axis] = 8.0 - p[axis];
                assert!(corners[&other].abs_diff_eq(reflected, 1e-5), "{key:?}");
            }
        }
    }

    #[test]
    fn missing_polygon_pack_keeps_unpainted_stairs_and_loose_parts_on_the_grid() {
        let mut b = UnitBody::new(13, 13, 6, 1);
        let mut cells = Vec::new();
        for x in 0..13 {
            for y in 0..=x {
                for z in 0..6 {
                    b.set(x, y, z, Part::Armour);
                    cells.push(([x as u8,y as u8,z as u8],Part::Armour,0));
                }
            }
        }
        let mut whole = std::array::from_fn(|_| MeshBuf::default());
        let mut part = std::array::from_fn(|_| MeshBuf::default());
        imported_body_to_mesh(&b, [1.;3], [0.;3], &mut whole, "", |_|1.);
        detached_mesh(&b, &cells, [1.;3], [0.;3], &mut part, "", |p| p, |_|1.);
        for buffers in [whole, part] {
            assert!(buffers.iter().any(|b| !b.idx.is_empty()));
            for buf in buffers {
                assert!(buf.pos.iter().flatten().all(|v| v.fract() == 0.));
                assert!(buf.nrm.iter().all(|n| n.iter().map(|v|v.abs()).sum::<f32>() == 1.));
            }
        }
    }

    #[test]
    fn raster_staircase_preserves_both_sides_of_each_step_across_two_finishes() {
        let mut body = UnitBody::new(26, 26, 12, 1);
        for x in 0..26 {
            for y in 0..=x {
                for z in 0..12 {
                    body.set(x, y, z, Part::Armour);
                    body.set_finish(x, y, z, if z < 6 { FINISH_IVORY } else { FINISH_ENAMEL });
                }
            }
        }
        let out = check(&body, 0.0);
        let mut materials = 0;
        for buf in out {
            let mut steps = [0; 2];
            for (p, n) in buf.pos.iter().zip(&buf.nrm) {
                if (7.0..19.0).contains(&p[0]) && p[1] > 5.0 && (4.0..8.0).contains(&p[2]) {
                    assert!([0., 1.].contains(&(p[1] - p[0])));
                    let n = Vec3::from_array(*n);
                    assert!(n == Vec3::NEG_X || n == Vec3::Y);
                    steps[usize::from(n == Vec3::Y)] += 1;
                }
            }
            if steps != [0; 2] {
                assert!(steps.iter().all(|&n| n >= 40));
                materials += 1;
            }
        }
        assert_eq!(materials, 2);
    }

    #[test]
    fn shallow_steps_keep_flat_treads_and_vertical_risers() {
        for run in [2, 3, 4] {
            let mut body = UnitBody::new(54, 34, 14, 1);
            for x in 0..54 {
                for y in 0..=(3 + x / run) {
                    for z in 0..14 {
                        body.set(x, y, z, Part::Armour);
                    }
                }
            }
            let out = check(&body, 0.0);
            let mut treads = 0;
            let mut risers = 0;
            for buf in out {
                for (p, n) in buf.pos.iter().zip(&buf.nrm) {
                    if (10.0..43.0).contains(&p[0]) && p[1] > 4.0 && (5.0..9.0).contains(&p[2]) {
                        let n = Vec3::from_array(*n);
                        if n == Vec3::Y {
                            treads += 1;
                        } else {
                            assert_eq!(n, Vec3::NEG_X);
                            assert_eq!(p[0] % run as f32, 0.);
                            risers += 1;
                        }
                    }
                }
            }
            assert!(treads > 120 && risers > 40);
        }
    }

    #[test]
    fn raster_net_preserves_all_local_contact_cases_and_damage() {
        for mask in 1..=255 {
            let mut body = UnitBody::new(2, 2, 2, 1);
            for bit in 0..8 {
                if (1 << bit) & mask != 0 {
                    body.set(bit & 1, (bit >> 1) & 1, bit >> 2, Part::Armour);
                }
            }
            check(&body, 1.0);
        }
    }

    #[test]
    fn raster_net_quadrants_follow_registered_axes_without_repainting_cut_faces() {
        let mut b = UnitBody::new(1, 1, 1, 1);
        b.set(0, 0, 0, Part::Armour);
        for side in 0..6 {
            let mut out = std::array::from_fn(|_| MeshBuf::default());
            let micro = format!("00000{side}9abc");
            let owners = raster_body_to_mesh(&b, [1.; 3], [0.; 3], &mut out, &micro, |_| 0.0);
            assert_eq!(owners[0].len(), 5);
            for (tile, buf) in out[8..12].iter().enumerate() {
                assert_eq!(buf.pos.len(), 4);
                let centre = buf.pos.iter().map(|p| Vec3::from_array(*p)).sum::<Vec3>() / 4.;
                let (u, v) = match side / 2 {
                    0 => (centre.z, 1. - centre.y),
                    1 => (centre.x, centre.z),
                    _ => (centre.x, 1. - centre.y),
                };
                assert_eq!(usize::from(u > 0.5) + 2 * usize::from(v > 0.5), tile);
                assert!(buf.nrm.iter().all(|n| Vec3::from_array(*n).is_normalized()));
            }
        }
        b.remove(0, 0, 0);
        let mut out = std::array::from_fn(|_| MeshBuf::default());
        raster_body_to_mesh(&b, [1.; 3], [0.; 3], &mut out, "0000009abc", |_| 0.0);
        assert!(out.iter().all(MeshBuf::is_empty));
    }

    #[test]
    fn raster_net_thin_details_and_air_gaps_survive() {
        let mut body = UnitBody::new(8, 4, 4, 1);
        for x in 0..8 {
            for z in [0, 2] {
                body.set(x, 1, z, Part::Armour);
            }
        }
        let out = check(&body, 0.0);
        assert_eq!(
            out.iter().map(|b| b.idx.len()).sum::<usize>(),
            2 * (8 * 4 + 2) * 6
        );
        for buf in out {
            assert!(buf.pos.iter().all(|p| p[2] < 1.46 || p[2] > 1.54));
        }
    }
}
