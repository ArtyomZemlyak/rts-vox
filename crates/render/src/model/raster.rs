//! Constrained surface net for the binary occupancy of imported bodies.
//! Each visible voxel face owns one quad. Its corners are shared across
//! finishes during relaxation, then split for material and damage ownership.
use super::{MeshBuf, UnitBody, Vec3, SIDES};
use crate::look::{self, FINISHES};

#[derive(Default)]
struct Corner {
    origin: Vec3,
    edges: u8,
    faces: u8,
    normal: Vec3,
    dent: f32,
}

struct Quad {
    corners: [usize; 4],
    cell: [u8; 3],
    side: usize,
    finish: usize,
}

impl Corner {
    fn limit(&self) -> f32 {
        // Paired opposite normals at one corner mean diagonal contact.
        // Leave that junction exactly on the grid.
        if self.faces & (self.faces >> 1) & 0b010101 != 0 {
            0.0
        } else if self.faces.count_ones() == 3 && self.edges.count_ones() != 3 {
            // Hold complex junctions in place. A simple trihedral corner
            // needs the same travel as its neighbours or the rim curls up.
            0.20
        } else {
            0.46
        }
    }
}

fn relax(nodes: &[Corner], links: &[[usize; 6]]) -> Vec<Vec3> {
    let mut pos: Vec<_> = nodes.iter().map(|n| n.origin).collect();
    let mut next = pos.clone();
    // Jacobi updates avoid a traversal-direction bias on mirrored panels.
    for _ in 0..10 {
        for (i, n) in nodes.iter().enumerate() {
            let mut sum = Vec3::ZERO;
            let mut mask = n.edges;
            while mask != 0 {
                sum += pos[links[i][mask.trailing_zeros() as usize]];
                mask &= mask - 1;
            }
            let average = sum / n.edges.count_ones() as f32;
            let delta = pos[i].lerp(average, 0.82) - n.origin;
            next[i] = n.origin + delta.clamp_length_max(n.limit());
        }
        std::mem::swap(&mut pos, &mut next);
    }
    pos
}

// A diagonal through the shorter span usually gives the quieter shading.
// Require both triangles to retain a positive projected area first.
fn triangles(p: [Vec3; 4], axis: Vec3) -> [u32; 6] {
    let area = |i: usize, j: usize, k: usize| (p[j] - p[i]).cross(p[k] - p[i]).dot(axis);
    let a = area(0, 1, 2).min(area(0, 2, 3));
    let b = area(0, 1, 3).min(area(1, 2, 3));
    if a < 0.05 || (b >= 0.05 && p[0].distance_squared(p[2]) > p[1].distance_squared(p[3])) {
        [0, 1, 3, 1, 2, 3]
    } else {
        [0, 1, 2, 0, 2, 3]
    }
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
) -> [Vec<[u8; 3]>; FINISHES] {
    surface_mesh(body, tint, centre, outs, micro, dent, false)
}

pub(super) fn surface_mesh(
    body: &UnitBody,
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    micro: &str,
    dent: impl Fn([u8; 3]) -> f32,
    rounded: bool,
) -> [Vec<[u8; 3]>; FINISHES] {
    let size = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
    let mut tiles = vec![None; size.iter().product()];
    for (index, side, codes) in modding::range::RangeBody::micro_tiles(micro).flatten() {
        if let Some(slot) = tiles.get_mut(index) {
            *slot = Some((side, codes));
        }
    }
    mesh_tiles(body, tint, centre, outs, tiles, dent, rounded)
}

type Tile = Option<(u8, [u8; 4])>;

/// Mesh only the bounding box of a loose piece. Keep the source pivot and
/// original tile addresses, including face orientation at newly opened cuts.
pub(super) fn detached_mesh(
    source: &UnitBody,
    cells: &[([u8; 3], voxel::Part, u8)],
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    micro: &str,
    rounded: bool,
) {
    if cells.is_empty() {
        return;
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
    mesh_tiles(&part, tint, pivot, outs, tiles, |_| 0.0, rounded);
}

fn mesh_tiles(
    body: &UnitBody,
    tint: [f32; 3],
    centre: [f32; 3],
    outs: &mut [MeshBuf; FINISHES],
    tiles: Vec<Tile>,
    dent: impl Fn([u8; 3]) -> f32,
    rounded: bool,
) -> [Vec<[u8; 3]>; FINISHES] {
    let size = [body.vol.nx, body.vol.ny, body.vol.nz].map(usize::from);
    let strides = [1, size[0] + 1, (size[0] + 1) * (size[1] + 1)];
    let mut index = vec![usize::MAX; strides[2] * (size[2] + 1)];
    let mut nodes = Vec::<Corner>::new();
    let mut keys = Vec::new();
    let mut faces = Vec::new();
    for z in 0..size[2] {
        for y in 0..size[1] {
            for x in 0..size[0] {
                if !body.vol.get(x, y, z) {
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
                    if q[axis] < size[axis] && body.vol.get(q[0], q[1], q[2]) {
                        continue;
                    }
                    let f = look::finish_of(body.finish_at(x, y, z), body.part_at(x, y, z));
                    let u = (axis + if plus { 1 } else { 2 }) % 3;
                    let v = 3 - axis - u;
                    let strength = dent(cell);
                    let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(i, j)| {
                        let mut p = at;
                        p[axis] += usize::from(plus);
                        p[u] += i;
                        p[v] += j;
                        let key = p[0] + p[1] * strides[1] + p[2] * strides[2];
                        if index[key] == usize::MAX {
                            index[key] = nodes.len();
                            keys.push(key);
                            nodes.push(Corner {
                                origin: Vec3::from_array(p.map(|a| a as f32)),
                                ..Default::default()
                            });
                        }
                        let n = &mut nodes[index[key]];
                        n.edges |= (1 << (u * 2 + i)) | (1 << (v * 2 + j));
                        n.faces |= 1 << side;
                        n.dent = n.dent.max(strength);
                        index[key]
                    });
                    faces.push(Quad {
                        corners,
                        cell,
                        side,
                        finish: f as usize,
                    });
                }
            }
        }
    }
    let links: Vec<_> = keys
        .iter()
        .zip(&nodes)
        .map(|(&key, n)| {
            std::array::from_fn(|i| {
                if n.edges & (1 << i) == 0 {
                    return usize::MAX;
                }
                let d = strides[i / 2];
                index[if i % 2 == 0 { key + d } else { key - d }]
            })
        })
        .collect();
    let mut pos = relax(&nodes, &links);
    for f in &faces {
        let [a, b, c, d] = f.corners.map(|i| pos[i]);
        let area = (c - a).cross(d - b);
        for i in f.corners {
            nodes[i].normal += area;
        }
    }
    for (p, n) in pos.iter_mut().zip(&mut nodes) {
        n.normal = n.normal.normalize_or_zero();
        if n.dent > 0.0 {
            let offset = *p - n.origin - n.normal * (0.13 * n.dent);
            *p = n.origin + offset.clamp_length_max(n.limit());
        }
    }
    if rounded {
        // Average along the actual surface, avoiding opposing faces, cuts and hard folds.
        let normals: Vec<_> = nodes.iter().map(|n| n.normal).collect();
        for (n, neighbours) in nodes.iter_mut().zip(&links) {
            let mut sum = n.normal * 2.0;
            for &j in neighbours {
                if j != usize::MAX && normals[j].dot(n.normal) > 0.65 {
                    sum += normals[j];
                }
            }
            n.normal = sum.normalize_or(n.normal);
        }
    }
    let mut owners: [Vec<[u8; 3]>; FINISHES] = std::array::from_fn(|_| Vec::new());
    let colours = look::FINISH_ALL.map(|f| look::to_linear(look::finish_srgb(f, tint)));
    for f in faces {
        let points = f.corners.map(|i| pos[i] - Vec3::from_array(centre));
        let axis = Vec3::from_array(SIDES[f.side].0.map(|x| x as f32));
        let flat = (points[2] - points[0])
            .cross(points[3] - points[1])
            .normalize_or(axis);
        let normals = f.corners.map(|i| {
            let avg = nodes[i].normal;
            // Blend gentle changes of tangent, keep a crisp hard fold.
            let crease = if rounded { 0.52 } else { 0.74 };
            let weight = ((avg.dot(flat) - crease) * 7.0).clamp(0.0, 1.0);
            flat.lerp(avg, weight).normalize_or(flat)
        });
        let mut emit = |points: [Vec3; 4], normals: [Vec3; 4], finish: usize| {
            let out = &mut outs[finish];
            owners[finish].push(f.cell);
            let base = out.pos.len() as u32;
            for (p, n) in points.into_iter().zip(normals) {
                out.pos.push(p.to_array());
                out.nrm.push(n.to_array());
                out.col.push(colours[finish]);
            }
            out.idx.extend(triangles(points, axis).map(|j| base + j));
        };
        let [x, y, z] = f.cell.map(usize::from);
        let tile = tiles[(z * size[1] + y) * size[0] + x];
        if let Some((_, codes)) = tile.filter(|(side, _)| usize::from(*side) == f.side) {
            // Use the unrelaxed corner for registration. A newly exposed
            // face after a cut must never inherit paint from another side.
            for k in 0..4 {
                let origin = nodes[f.corners[k]].origin.as_uvec3().to_array();
                let [dx, dy, dz] =
                    std::array::from_fn(|i| origin[i] as usize - usize::from(f.cell[i]));
                let uv = match f.side / 2 {
                    0 => dz + 2 * (1 - dy),
                    1 => dx + 2 * dz,
                    _ => dx + 2 * (1 - dy),
                };
                emit(
                    quarter(points, k),
                    quarter(normals, k).map(|n| n.normalize_or(flat)),
                    usize::from(codes[uv] - 1),
                );
            }
        } else {
            emit(points, normals, f.finish);
        }
    }
    for buf in outs {
        crate::unit_surface::map_quads(buf, f32::from(body.mm) / 1000.0);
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
                assert!(node.distance(p) <= 0.46001);
                let old = shared.entry(node.as_ivec3().to_array()).or_insert(*point);
                assert_eq!(*old, *point, "split in shared corner");
                let n = Vec3::from_array(buf.nrm[j]);
                let [a, b, c, sign] = buf.tan[j];
                let t = Vec3::new(a, b, c);
                assert!(n.is_normalized() && t.is_normalized());
                assert!(n.dot(t).abs() < 0.001 && sign.abs() == 1.0);
            }
            for (face, owner) in buf.idx.chunks_exact(6).zip(&owners[k]) {
                let [x, y, z] = owner.map(usize::from);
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
                    assert!(
                        normal.dot(Vec3::from_array(outward)) > 1e-5,
                        "inverted triangle"
                    );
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
        let rim: Vec<_> = mesh.iter().flat_map(|buf| &buf.pos)
            .filter(|p| p[1].round() == 8. && p[2].round() == 0.)
            .map(|p| p[1]).collect();
        let low = rim.iter().copied().fold(f32::INFINITY, f32::min);
        let high = rim.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(rim.len() >= 13 && high - low < 0.11, "rim {low}..{high}");
    }

    #[test]
    fn raster_net_slope_follows_one_plane_across_two_finishes() {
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
        let mut count = 0;
        for buf in out {
            for (p, n) in buf.pos.iter().zip(&buf.nrm) {
                if (7.0..19.0).contains(&p[0]) && p[1] > 5.0 && (4.0..8.0).contains(&p[2]) {
                    assert!((p[1] - p[0] - 0.5).abs() < 0.03, "step left at {p:?}");
                    assert!(Vec3::from_array(*n).dot(Vec3::new(-1., 1., 0.).normalize()) > 0.999);
                    count += 1;
                }
            }
        }
        assert!(count > 120);
    }

    #[test]
    fn raster_net_shallow_glass_has_stable_reflections() {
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
            let slope = Vec3::new(-1., run as f32, 0.).normalize();
            let mut worst = 1.0_f32;
            let mut rms = 0.0;
            let mut count = 0;
            for buf in out {
                for (p, n) in buf.pos.iter().zip(&buf.nrm) {
                    if (10.0..43.0).contains(&p[0]) && p[1] > 4.0 && (5.0..9.0).contains(&p[2]) {
                        let dot = Vec3::from_array(*n).dot(slope);
                        worst = worst.min(dot);
                        rms += 1.0 - dot;
                        count += 1;
                    }
                }
            }
            eprintln!(
                "1/{run} minimum dot={worst}, mean loss={}",
                rms / count as f32
            );
            assert!(count > 120 && worst > 0.995);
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
