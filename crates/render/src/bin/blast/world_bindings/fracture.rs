//! Render-only intersection of a closed WKM3 owner with its live voxel set.
//! All coordinates here are local to one already-rotated, uncarved owner.
//! None means leave the entire owner to DDA, including all its surviving cells.
use bevy::{
    asset::RenderAssetUsages,
    mesh::VertexAttributeValues,
    prelude::{Mesh, Vec2, Vec3, Vec4},
    render::render_resource::PrimitiveTopology,
};
use std::collections::{BTreeMap, BTreeSet};

#[path = "fracture/surface.rs"]
mod surface;

const MAX_CELLS: usize = 262_144;
const MAX_REGIONS: usize = 512;
const MAX_TRIANGLES: usize = 4096;
const MAX_ROWS: usize = 16_384;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Cells {
    size: [usize; 3],
    bits: Vec<u64>,
}

impl Cells {
    pub(super) fn into_words(self) -> Box<[u64]> {
        self.bits.into_boxed_slice()
    }

    pub(super) fn sample(
        size: [u32; 3],
        mut survives: impl FnMut([u32; 3]) -> bool,
    ) -> Option<Self> {
        if size.iter().any(|&n| n == 0 || n > 256) {
            return None;
        }
        let size = size.map(|n| n as usize);
        let len = size.iter().product::<usize>();
        if len > MAX_CELLS {
            return None;
        }
        let mut bits = vec![0; len.div_ceil(64)];
        for i in 0..len {
            let yz = i / size[0];
            let p = [i % size[0], yz % size[1], yz / size[1]];
            if survives(p.map(|n| n as u32)) {
                bits[i / 64] |= 1 << (i % 64);
            }
        }
        Some(Self { size, bits })
    }

    fn at(&self, [x, y, z]: [usize; 3]) -> bool {
        let i = x + self.size[0] * (y + self.size[1] * z);
        self.bits[i / 64] & (1 << (i % 64)) != 0
    }

    /// Add the original owner minimum to both endpoints before committing.
    pub(super) fn rows(&self) -> impl Iterator<Item = ([i32; 3], i32)> + '_ {
        let [nx, ny, nz] = self.size;
        (0..nz).flat_map(move |z| {
            (0..ny).flat_map(move |y| {
                let mut x = 0;
                std::iter::from_fn(move || {
                    while x < nx && !self.at([x, y, z]) {
                        x += 1;
                    }
                    if x == nx {
                        return None;
                    }
                    let start = x;
                    while x < nx && self.at([x, y, z]) {
                        x += 1;
                    }
                    Some(([start as i32, y as i32, z as i32], x as i32))
                })
            })
        })
    }

    // A surviving corner can be entirely outside the pristine bevel.
    // Never mask a detached physical island which contributes no surface.
    fn represented(&self, cuts: &[Vec<usize>; 3], mut visible: BTreeSet<[usize; 3]>) -> bool {
        // A connected neighbour cannot stand in for the exposed edge of
        // a different region. Check *before* filling the interior by flood.
        // Closed undamaged bevels can of course lie outside the source.
        for &z in std::iter::once(&0).chain(&cuts[2]) {
            for &y in std::iter::once(&0).chain(&cuts[1]) {
                for &x in std::iter::once(&0).chain(&cuts[0]) {
                    let p = [x, y, z];
                    if !self.at(p) || visible.contains(&p) {
                        continue;
                    }
                    for axis in 0..3 {
                        let row = &cuts[axis];
                        let i = row.partition_point(|&t| t <= p[axis]);
                        for t in [p[axis].checked_sub(1), row.get(i).copied()].into_iter().flatten() {
                            let mut q = p;
                            q[axis] = t;
                            if !self.at(q) {
                                return false;
                            }
                        }
                    }
                }
            }
        }
        let mut pending: Vec<_> = visible.iter().copied().collect();
        while let Some(p) = pending.pop() {
            for axis in 0..3 {
                let row = &cuts[axis];
                let i = row.partition_point(|&t| t <= p[axis]);
                let prev = if i == 0 {
                    None
                } else if i == 1 {
                    Some(0)
                } else {
                    Some(row[i - 2])
                };
                for t in [prev, row.get(i).copied()].into_iter().flatten() {
                    let mut q = p;
                    q[axis] = t;
                    if self.at(q) && visible.insert(q) {
                        pending.push(q);
                    }
                }
            }
        }
        for &z in std::iter::once(&0).chain(&cuts[2]) {
            for &y in std::iter::once(&0).chain(&cuts[1]) {
                for &x in std::iter::once(&0).chain(&cuts[0]) {
                    let p = [x, y, z];
                    if self.at(p) && !visible.contains(&p) {
                        return false;
                    }
                }
            }
        }
        true
    }

    // Every Cartesian product of consecutive intervals is homogeneous.
    // A rectangular perforation needs only four cuts regardless of its size.
    fn cuts(&self) -> [Vec<usize>; 3] {
        let mut cuts = self.size.map(|n| vec![false; n + 1]);
        for z in 0..self.size[2] {
            for y in 0..self.size[1] {
                for x in 0..self.size[0] {
                    let p = [x, y, z];
                    for axis in 0..3 {
                        if p[axis] == 0 || cuts[axis][p[axis]] {
                            continue;
                        }
                        let mut prev = p;
                        prev[axis] -= 1;
                        if self.at(p) != self.at(prev) {
                            cuts[axis][p[axis]] = true;
                        }
                    }
                }
            }
        }
        cuts.map(|flags| {
            flags
                .iter()
                .enumerate()
                .filter_map(|(i, &cut)| cut.then_some(i))
                .collect()
        })
    }
}

#[derive(Clone, Copy)]
struct Vertex {
    p: Vec3,
    n: Vec3,
    uv: Vec2,
    color: Vec4,
    tangent: Vec4,
}

// Canonical endpoint order is independent of UV seams or face winding.
// Reversed neighbours produce bit-identical f32 positions at the cut.
type Key = [u32; 3];

fn key(p: Vec3) -> Key {
    p.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() })
}

fn crossing(mut a: Vertex, mut b: Vertex, axis: usize, h: f32) -> Vertex {
    if a.p[axis] > b.p[axis] {
        std::mem::swap(&mut a, &mut b);
    }
    let t = (f64::from(h) - f64::from(a.p[axis])) / (f64::from(b.p[axis]) - f64::from(a.p[axis]));
    let mut p = a.p.as_dvec3().lerp(b.p.as_dvec3(), t).as_vec3();
    p[axis] = h;
    let t = t as f32;
    Vertex {
        p,
        n: a.n.lerp(b.n, t),
        uv: a.uv.lerp(b.uv, t),
        color: a.color.lerp(b.color, t),
        tangent: a.tangent.lerp(b.tangent, t),
    }
}

struct Face {
    // Convex polygon, triangulated only after the last cut.
    v: Vec<Vertex>,
    // None for original WKM3 surfaces. Otherwise axis and outward sign.
    cut: Option<(usize, bool)>,
}

struct Budget(usize);

impl Budget {
    fn spend(&mut self, amount: usize) -> Option<()> {
        self.0 = self.0.checked_sub(amount)?;
        Some(())
    }
}

fn projected(k: Key, axis: usize) -> [f64; 2] {
    [1, 2].map(|i| f64::from(f32::from_bits(k[(axis + i) % 3])))
}

fn turn(a: Key, b: Key, c: Key, axis: usize) -> f64 {
    let [[x, y], [u, v], [s, t]] = [a, b, c].map(|p| projected(p, axis));
    (u - x) * (t - y) - (v - y) * (s - x)
}

// Reverse the unmatched edges of the lower half to close it. An edge
// already present twice belongs to two retained faces and needs no cap.
fn boundary(faces: &[Face], axis: usize, h: f32) -> Option<BTreeMap<Key, Key>> {
    let mut rim = BTreeSet::new();
    for face in faces {
        let mut a = face.v.last()?.p;
        for b in face.v.iter().map(|v| v.p) {
            if a[axis] == h
                && b[axis] == h
                && !rim.remove(&(key(a), key(b)))
                && !rim.insert((key(b), key(a)))
            {
                return None;
            }
            a = b;
        }
    }
    let mut next = BTreeMap::new();
    for (a, b) in rim {
        if a == b || next.insert(a, b).is_some() {
            return None;
        }
    }
    Some(next)
}

// Simple disjoint contours only. A negative contour is a hole, not a
// separate disk. Reject rather than filling across an existing opening.
fn caps(mut next: BTreeMap<Key, Key>, axis: usize, budget: &mut Budget) -> Option<Vec<[Key; 3]>> {
    let edges: Vec<_> = next.iter().map(|(&a, &b)| (a, b)).collect();
    budget.spend(edges.len().checked_mul(edges.len())?)?;
    for (i, &(a, b)) in edges.iter().enumerate() {
        for &(c, d) in &edges[..i] {
            if b == c || d == a {
                continue;
            }
            let [p, q, r, s] = [a, b, c, d].map(|k| projected(k, axis));
            if (0..2).any(|j| p[j].max(q[j]) < r[j].min(s[j]) || r[j].max(s[j]) < p[j].min(q[j])) {
                continue;
            }
            if turn(a, b, c, axis) * turn(a, b, d, axis) <= 0.
                && turn(c, d, a, axis) * turn(c, d, b, axis) <= 0.
            {
                return None;
            }
        }
    }
    let mut triangles = Vec::new();
    while let Some(&start) = next.keys().next() {
        let mut poly = vec![start];
        let mut cursor = next.remove(&start)?;
        while cursor != start {
            poly.push(cursor);
            cursor = next.remove(&cursor)?;
        }
        if poly.len() < 3 {
            return None;
        }
        while poly.len() >= 3 {
            let n = poly.len();
            let mut found = false;
            for i in 0..n {
                budget.spend(1)?;
                let [a, b, c] = [poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]];
                if turn(a, b, c, axis) <= 0. {
                    continue;
                }
                budget.spend(n)?;
                if poly.iter().copied().any(|q| {
                    q != a
                        && q != b
                        && q != c
                        && turn(a, b, q, axis) >= 0.
                        && turn(b, c, q, axis) >= 0.
                        && turn(c, a, q, axis) >= 0.
                }) {
                    continue;
                }
                triangles.push([a, b, c]);
                poly.remove(i);
                found = true;
                break;
            }
            if !found {
                return None;
            }
        }
    }
    Some(triangles)
}

fn split(
    faces: Vec<Face>,
    axis: usize,
    h: f32,
    size: Vec3,
    color: Vec4,
    budget: &mut Budget,
) -> Option<[Vec<Face>; 2]> {
    let mut halves = [Vec::new(), Vec::new()];
    for face in faces {
        budget.spend(face.v.len())?;
        let low = face.v.iter().any(|v| v.p[axis] < h);
        let high = face.v.iter().any(|v| v.p[axis] > h);
        if !low && !high {
            return None;
        } // ambiguous coplanar wall
        if !low || !high {
            halves[usize::from(high)].push(face);
            continue;
        }
        let mut parts = [Vec::new(), Vec::new()];
        let mut a = *face.v.last()?;
        for b in face.v {
            if (a.p[axis] < h && b.p[axis] > h) || (a.p[axis] > h && b.p[axis] < h) {
                let v = crossing(a, b, axis, h);
                parts[0].push(v);
                parts[1].push(v);
            }
            if b.p[axis] <= h {
                parts[0].push(b);
            }
            if b.p[axis] >= h {
                parts[1].push(b);
            }
            a = b;
        }
        for (half, v) in halves.iter_mut().zip(parts) {
            half.push(Face { v, cut: face.cut });
        }
    }
    let rim = boundary(&halves[0], axis, h)?;
    // A single triangulation is mirrored for the two halves. Subsequent
    // transverse cuts then have exactly the same vertices on both sides.
    for tri in caps(rim, axis, budget)? {
        budget.spend(6)?;
        for (side, half) in halves.iter_mut().enumerate() {
            let mut v = Vec::with_capacity(3);
            let sign = if side == 0 { 1. } else { -1. };
            let u = (axis + 1) % 3;
            let w = (axis + 2) % 3;
            let axes = [Vec3::X, Vec3::Y, Vec3::Z];
            for k in tri {
                let p = Vec3::from_array(k.map(f32::from_bits));
                // Continuous grain across coplanar cell boundaries.
                let q = p * size * 0.1;
                v.push(Vertex {
                    p,
                    n: axes[axis] * sign,
                    uv: Vec2::new(q[u], q[w]),
                    color,
                    tangent: axes[u].extend(sign),
                });
            }
            if side == 1 {
                v.reverse();
            }
            half.push(Face {
                v,
                cut: Some((axis, side == 0)),
            });
        }
    }
    Some(halves)
}

struct Cutter<'a> {
    cells: &'a Cells,
    color: Vec4,
    budget: Budget,
    out: Vec<Vertex>,
    visible: BTreeSet<[usize; 3]>,
}

impl Cutter<'_> {
    fn visit(
        &mut self,
        faces: Vec<Face>,
        cuts: [&[usize]; 3],
        lo: [usize; 3],
        hi: [usize; 3],
    ) -> Option<()> {
        if faces.is_empty() {
            return Some(());
        }
        if let Some(axis) = cuts.iter().position(|row| !row.is_empty()) {
            let mid = cuts[axis].len() / 2;
            let at = cuts[axis][mid];
            let size = Vec3::from_array(self.cells.size.map(|n| n as f32));
            let [left, right] = split(
                faces,
                axis,
                at as f32 / size[axis],
                size,
                self.color,
                &mut self.budget,
            )?;
            let mut upper = hi;
            let mut lower = lo;
            lower[axis] = at;
            upper[axis] = at;
            let mut a = cuts;
            let mut b = cuts;
            a[axis] = &cuts[axis][..mid];
            b[axis] = &cuts[axis][mid + 1..];
            self.visit(left, a, lo, upper)?;
            return self.visit(right, b, lower, hi);
        }
        if !self.cells.at(lo) {
            return Some(());
        }
        let start = self.out.len();
        for face in faces {
            if face.v.iter().any(|v| {
                (0..3).any(|i| {
                    let size = self.cells.size[i] as f32;
                    v.p[i] < lo[i] as f32 / size || v.p[i] > hi[i] as f32 / size
                })
            }) {
                return None;
            }
            if let Some((axis, positive)) = face.cut {
                let mut other = lo;
                other[axis] = if positive {
                    hi[axis]
                } else {
                    lo[axis].checked_sub(1)?
                };
                if other[axis] >= self.cells.size[axis] {
                    return None;
                }
                if self.cells.at(other) {
                    continue;
                }
            }
            for i in 2..face.v.len() {
                if self.out.len() >= 3 * MAX_TRIANGLES {
                    return None;
                }
                self.out.extend([face.v[0], face.v[i - 1], face.v[i]]);
            }
        }
        if self.out.len() != start {
            self.visible.insert(lo);
        }
        Some(())
    }
}

// Check the actual f32 triangle soup. UV seams may duplicate attributes
// but every directed edge must have exactly one reverse. At every vertex
// the adjacent faces must form one fan, excluding corner-only contact.
fn volume(vertices: &[Vertex]) -> Option<f64> {
    let mut fan = BTreeMap::new();
    let mut sum = 0.;
    for tri in vertices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|v| v.p.as_dvec3());
        let n = (b - a).cross(c - a);
        if !n.is_finite()
            || n.length_squared() <= 1e-26
            || tri.iter().any(|v| v.n.as_dvec3().dot(n) <= 0.)
        {
            return None;
        }
        sum += a.dot(n);
        for i in 0..3 {
            let [p, q, r] = [0, 1, 2].map(|j| key(tri[(i + j) % 3].p));
            if fan.insert((p, q), r).is_some() {
                return None;
            }
        }
    }
    while let Some((&(p, first), _)) = fan.first_key_value() {
        let mut q = first;
        loop {
            q = fan.remove(&(p, q))?;
            if q == first {
                break;
            }
        }
        if fan.first_key_value().is_some_and(|(&(v, _), _)| v == p) {
            return None;
        }
    }
    (sum > 1e-12).then_some(sum / 6.)
}

fn expand(source: &Mesh) -> Option<Vec<Vertex>> {
    if source.primitive_topology() != PrimitiveTopology::TriangleList || source.indices().is_some()
    {
        return None;
    }
    let VertexAttributeValues::Float32x3(p) = source.attribute(Mesh::ATTRIBUTE_POSITION)? else {
        return None;
    };
    let VertexAttributeValues::Float32x3(n) = source.attribute(Mesh::ATTRIBUTE_NORMAL)? else {
        return None;
    };
    let VertexAttributeValues::Float32x2(uv) = source.attribute(Mesh::ATTRIBUTE_UV_0)? else {
        return None;
    };
    let VertexAttributeValues::Float32x4(c) = source.attribute(Mesh::ATTRIBUTE_COLOR)? else {
        return None;
    };
    let VertexAttributeValues::Float32x4(t) = source.attribute(Mesh::ATTRIBUTE_TANGENT)? else {
        return None;
    };
    if p.is_empty()
        || p.len() > 3 * MAX_TRIANGLES
        || p.len() % 3 != 0
        || [n.len(), uv.len(), c.len(), t.len()]
            .iter()
            .any(|&len| len != p.len())
    {
        return None;
    }
    let mut out = Vec::with_capacity(p.len());
    for i in 0..p.len() {
        let v = Vertex {
            p: p[i].into(),
            n: n[i].into(),
            uv: uv[i].into(),
            color: c[i].into(),
            tangent: t[i].into(),
        };
        if !v.p.is_finite()
            || v.p.min_element() < 0.
            || v.p.max_element() > 1.
            || !v.n.is_finite()
            || !v.color.is_finite()
            || !v.uv.is_finite()
            || !v.tangent.is_finite()
        {
            return None;
        }
        out.push(v);
    }
    Some(out)
}

fn assemble(vertices: &[Vertex]) -> Option<Mesh> {
    let mut p = Vec::with_capacity(vertices.len());
    let mut n = Vec::with_capacity(vertices.len());
    let mut uv = Vec::with_capacity(vertices.len());
    let mut colors = Vec::with_capacity(vertices.len());
    let mut tangents = Vec::with_capacity(vertices.len());
    for v in vertices {
        let normal = v.n.try_normalize()?;
        let t = v.tangent.truncate();
        let tangent = (t - normal * t.dot(normal)).try_normalize()?;
        p.push(v.p.to_array());
        n.push(normal.to_array());
        uv.push(v.uv.to_array());
        colors.push(v.color.to_array());
        tangents.push(
            tangent
                .extend(if v.tangent.w < 0. { -1. } else { 1. })
                .to_array(),
        );
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, p);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, n);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    Some(mesh)
}

/// Use the pristine owner's mesh every time. No previous fragment, window
/// or simulation state is consulted, and no assets or masks are published.
pub(super) fn carve(source: &Mesh, cells: &Cells) -> Option<Mesh> {
    let cuts = cells.cuts();
    let count = cuts.iter().map(|row| row.len() + 1).product::<usize>();
    // Only complexity can select the sampled contour path. A failed
    // topology/coverage check must still leave all cells with DDA.
    if count > MAX_REGIONS {
        return surface::reconstruct(source, cells, cuts);
    }
    if count < 2 || cells.rows().take(MAX_ROWS + 1).count() > MAX_ROWS {
        return None;
    }
    let original = expand(source)?;
    if original.len() > 3 * 512 {
        return None;
    }
    let before = volume(&original)?;
    let average = original.iter().fold(Vec4::ZERO, |acc, v| acc + v.color) / original.len() as f32;
    let mut cutter = Cutter {
        cells,
        color: (average.truncate() * 0.79).extend(1.),
        budget: Budget(350_000),
        out: Vec::new(),
        visible: BTreeSet::new(),
    };
    let faces = original
        .chunks_exact(3)
        .map(|tri| Face {
            v: tri.to_vec(),
            cut: None,
        })
        .collect();
    cutter.visit(
        faces,
        cuts.each_ref().map(Vec::as_slice),
        [0; 3],
        cells.size,
    )?;
    if !cells.represented(&cuts, cutter.visible) || volume(&cutter.out)? > before + 1e-5 {
        return None;
    }
    assemble(&cutter.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Mesh {
        let mut soup = Vec::new();
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        for i in 0..3 {
            let a = axes[i];
            let u = axes[(i + 1) % 3];
            let v = axes[(i + 2) % 3];
            for sign in [-1., 1.] {
                let origin = if sign > 0. { a } else { Vec3::ZERO };
                let corners = [origin, origin + u, origin + u + v, origin + v];
                let order = if sign > 0. {
                    [0, 1, 2, 2, 3, 0]
                } else {
                    [0, 2, 1, 2, 0, 3]
                };
                for k in order {
                    let p = corners[k];
                    soup.push(Vertex {
                        p,
                        n: a * sign,
                        uv: Vec2::new(p.dot(u), p.dot(v)),
                        color: Vec4::ONE,
                        tangent: u.extend(sign),
                    });
                }
            }
        }
        assemble(&soup).unwrap()
    }

    fn check(source: &Mesh, cells: &Cells, expected: f64) -> Vec<Vertex> {
        let mesh = carve(source, cells).expect("closed cut");
        let result = expand(&mesh).unwrap();
        assert!((volume(&result).unwrap() - expected).abs() < 1e-5);
        for triangle in result.chunks_exact(3) {
            let [a, b, c] = [triangle[0].p, triangle[1].p, triangle[2].p];
            let normal = (b - a).cross(c - a);
            for v in triangle {
                assert!(normal.dot(v.n) > 0.);
                assert!((v.n.dot(v.tangent.truncate())).abs() < 0.0001);
            }
        }
        result
    }

    fn profile_library(
        kind: &str,
        meshes: &mut bevy::asset::Assets<Mesh>,
    ) -> super::super::AssetsByName {
        use super::super::{AssetsByName, LibraryAsset};
        let mut assets = AssetsByName::new();
        assets.insert(
            kind.into(),
            LibraryAsset {
                mesh: meshes.add(cube()),
                material: Default::default(),
                foliage_tones: None,
                arch_variants: None,
                stone: None,
                cast_shadow: true,
                is_window: false,
            },
        );
        assets
    }

    #[test]
    fn fracture_real_mask_matches_the_two_shells_then_repair_and_ore_replacement() {
        use super::super::{
            bay_occupancy, terrain_nibble, Bay, Bounds, CutBudget, Mask, TerrainWindow, DIRECTORY,
        };
        use bevy::asset::Assets;
        struct Slab;
        impl voxel::Generator for Slab {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if (8..24).contains(&x) && (8..24).contains(&y) && (8..24).contains(&z) {
                    10
                } else {
                    0
                }
            }
        }
        let mut world = voxel::World::new(32, 32, 32, 100_000, Box::new(Slab));
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [32; 3],
        };
        let b = Bounds {
            lo: [8; 3],
            hi: [24; 3],
        };
        let bay = Bay {
            bounds: b,
            orig: b,
            kind: "shore_drift_q2",
            mat: 10,
            along_x: false,
            across: 0,
            lanes: 1,
        };
        let mut meshes = Assets::<Mesh>::default();
        let library = profile_library(bay.kind, &mut meshes);
        let mut cuts = CutBudget::default();
        let mut last = None::<Box<[u64]>>;
        for (start, replacement) in [(10, 0), (17, 0), (17, 8), (0, 10)] {
            for y in 8..24 {
                for z in 8..24 {
                    for x in 8..24 {
                        let m = if (start..start + 4).contains(&x) {
                            replacement
                        } else {
                            10
                        };
                        if world.material(x, y, z) != m {
                            if m == 0 {
                                world.queue_dig(x, y, z);
                            } else {
                                world.queue_edit(voxel::Edit::put(x, y, z, m));
                            }
                        }
                    }
                }
            }
            while world.has_pending_edits() {
                world.flush();
            }
            let mut words = vec![0u32; window.words()];
            for y in 8..24 {
                for z in 8..24 {
                    for x in 8..24 {
                        let i = window.index([x, y, z]).unwrap();
                        let m = world.material(x as u32, y as u32, z as u32);
                        words[i / 8] |= terrain_nibble(m) << (4 * (i & 7));
                    }
                }
            }
            let mut mask = Mask {
                window,
                words: &words,
                bits: vec![0; DIRECTORY],
            };
            cuts.attempted = 0;
            let parts = bay.build(&mut mask, &world, &[], &library, &mut meshes, &mut cuts);
            assert_eq!(parts.intact, start == 0);
            assert_eq!(parts.instances.len(), 1);
            assert_eq!(parts.instances[0].carved.is_some(), start != 0);
            if start != 0 {
                assert!(bay_occupancy(&mask, &world, b, 10).eq(parts.occupancy.iter().copied()));
                if let Some(old) = &last {
                    assert_eq!(old == &parts.occupancy, replacement == 8);
                }
            }
            last = Some(parts.occupancy);
            let count = mask.bits[DIRECTORY..]
                .iter()
                .map(|word| word.count_ones())
                .sum::<u32>();
            assert_eq!(count, if start == 0 { 4096 } else { 3072 });
            for (p, end) in parts.rows {
                for x in p[0]..end {
                    assert_eq!(world.material(x as u32, p[1] as u32, p[2] as u32), 10);
                }
                mask.clear_row(p, end);
            }
            assert!(mask.bits[DIRECTORY..].iter().all(|&word| word == 0));
        }
    }

    #[test]
    fn fracture_bounds_the_number_of_cut_attempts_in_one_publication() {
        use super::super::CutBudget;
        let meshes = bevy::asset::Assets::<Mesh>::default();
        let mut cuts = CutBudget::default();
        assert!(cuts.reserve(&meshes));
        assert!(!cuts.reserve(&meshes));
        cuts.attempted = 0;
        assert!(cuts.reserve(&meshes));
        assert!(!cuts.reserve(&meshes));
    }

    #[test]
    fn fracture_through_cut_has_only_four_inner_walls_and_no_covering_faces() {
        let cells = Cells::sample([8; 3], |[x, y, _]| {
            !(2..6).contains(&x) || !(2..6).contains(&y)
        })
        .unwrap();
        let result = check(&cube(), &cells, 0.75);
        assert_eq!(cells.rows().map(|(p, end)| end - p[0]).sum::<i32>(), 384);
        let mut inner = [0.; 4];
        for tri in result.chunks_exact(3) {
            let [a, b, c] = [tri[0].p, tri[1].p, tri[2].p];
            // A full separation on one axis rules out even a thin triangle
            // crossing the opening, not just a ray through its centre.
            assert!([0, 1].iter().any(|&k| {
                a[k].max(b[k]).max(c[k]) <= 0.25 || a[k].min(b[k]).min(c[k]) >= 0.75
            }));
            for k in 0..2 {
                for side in 0..2 {
                    let plane = if side == 0 { 0.25 } else { 0.75 };
                    if a[k] == plane && b[k] == plane && c[k] == plane {
                        let n = (b - a).cross(c - a);
                        assert_eq!(n[k] > 0., side == 0);
                        inner[2 * k + side] += n.length() * 0.5;
                    }
                }
            }
        }
        for area in inner {
            assert!((area - 0.5f32).abs() < 1e-5);
        }
    }

    #[test]
    fn fracture_preserves_material_outside_a_blind_notch_and_handles_a_separate_piece() {
        let source = cube();
        let bite = Cells::sample([8; 3], |[x, y, z]| x >= 3 || y < 4 || z < 1).unwrap();
        let result = check(&source, &bite, 1. - 3. * 4. * 7. / 512.);
        assert!(result
            .iter()
            .any(|v| v.p == Vec3::ONE && v.color == Vec4::ONE));
        assert!(result
            .iter()
            .all(|v| v.p.x >= 0.375 || v.p.y <= 0.5 || v.p.z <= 0.125));
        let split = Cells::sample([8; 3], |[_, _, z]| z != 4).unwrap();
        check(&source, &split, 0.875);
    }

    #[test]
    fn fracture_rejects_hidden_live_edge_beside_a_fresh_hole() {
        // Bevel x+y >= .6 entirely omits the lower left quarter column.
        // Its neighbour on +Y is visible. +X has just been knocked away.
        let cells = Cells::sample([4; 3], |[x, y, _]| x != 1 || y != 0).unwrap();
        let cuts = cells.cuts();
        let mut visible = BTreeSet::from([[0, 1, 0], [1, 1, 0], [2, 0, 0], [2, 1, 0]]);
        assert!(!cells.represented(&cuts, visible.clone()));
        visible.insert([0; 3]);
        assert!(cells.represented(&cuts, visible.clone()));
        visible.remove(&[2, 0, 0]);
        assert!(!cells.represented(&cuts, visible));
    }

    #[test]
    fn fracture_declines_open_oversized_or_ambiguous_inputs() {
        let source = cube();
        let island = Cells::sample([8; 3], |[x, _, _]| x < 2 || x >= 6).unwrap();
        assert!(!island.represented(&island.cuts(), BTreeSet::from([[0; 3]])));
        let cells = Cells::sample([8; 3], |[x, _, _]| x < 4).unwrap();
        let mut open = expand(&source).unwrap();
        open.truncate(open.len() - 3);
        assert!(carve(&assemble(&open).unwrap(), &cells).is_none());
        assert!(Cells::sample([256; 3], |_| true).is_none());
        let noisy = Cells::sample([16; 3], |[x, y, z]| (x ^ y ^ z) & 1 == 0).unwrap();
        assert!(carve(&source, &noisy).is_none());
        for solid in [true, false] {
            assert!(carve(&source, &Cells::sample([8; 3], |_| solid).unwrap()).is_none());
        }
        // Diagonal-only contacts would put four incident faces on one edge.
        let diagonal = Cells::sample([4; 3], |[x, y, _]| (x < 2) == (y < 2)).unwrap();
        assert!(carve(&source, &diagonal).is_none());
    }

    #[test]
    #[ignore = "set RTS_VOX_FRACTURE_KIT to an exported Studio kit/mesh.bin"]
    fn fracture_exported_wkm3_keeps_closed_profiles() {
        let path = std::env::var_os("RTS_VOX_FRACTURE_KIT").expect("select a WKM3 file");
        let bytes = std::fs::read(path).unwrap();
        let library = render::world_props::pack::decode(&bytes).expect("validated owner library");
        let mut found = [0; 2];
        for (kind, entry) in library {
            if !kind.starts_with("crag_") && !kind.starts_with("shore_") {
                continue;
            }
            let input = expand(&entry.mesh).unwrap();
            let original = volume(&input).unwrap_or_else(|| panic!("open source {kind}"));
            let group = usize::from(kind.starts_with("shore_"));
            found[group] += 1;
            let cells = Cells::sample([19, 13, 17], |[x, _, _]| x < 12).unwrap();
            let result = carve(&entry.mesh, &cells).unwrap_or_else(|| panic!("cut {kind}"));
            let cut = expand(&result).unwrap();
            assert!(volume(&cut).unwrap() < original, "{kind}");
            assert!(cut.iter().all(|v| v.p.x <= 12. / 19.), "{kind}");
            if kind == "crag_blade_q1" {
                // Same physical profile as the side opening and bore captured
                // by studio-carve. Both sides of the bore must be clear.
                let size = [32, 28, 50];
                for (label, through) in [("notch", false), ("through", true)] {
                    let cells = Cells::sample(size, |[x, y, z]| {
                        let inside = (11..21).contains(&y);
                        !(inside
                            && if through {
                                (33..45).contains(&z)
                            } else {
                                x < 12 && z >= 33
                            })
                    })
                    .unwrap();
                    let start = std::time::Instant::now();
                    let build = carve(&entry.mesh, &cells);
                    let time = start.elapsed();
                    let result = build.unwrap_or_else(|| panic!("{label} failed on {kind}"));
                    let output = expand(&result).unwrap();
                    let v = volume(&output).unwrap();
                    assert!(v > 0. && v < original);
                    for tri in output.chunks_exact(3) {
                        let p = (tri[0].p + tri[1].p + tri[2].p) / 3.;
                        let d = p * Vec3::new(32., 28., 50.);
                        let inside = (11.001..20.999).contains(&d.y);
                        let cross = (33.001..44.999).contains(&d.z);
                        assert!(
                            !(inside
                                && if through {
                                    cross
                                } else {
                                    d.x < 11.999 && d.z > 33.001
                                }),
                            "face in {label} {d:?}"
                        );
                    }
                    println!(
                        "{kind} {label} triangles={} closed volume={v} elapsed={time:?}",
                        output.len() / 3
                    );
                }
            }
        }
        assert!(found[0] > 0 && found[1] > 0);
    }
}
