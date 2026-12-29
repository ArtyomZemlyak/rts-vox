//! Conservative fallback for non-planar damage in a closed Studio owner.
//! Grid lines include every physical transition. Only an interior lattice
//! node surrounded by live voxels can contribute a surface. A contour is
//! triangulated *inside* its one live grid box, never across removed matter.
use super::*;

const Q: usize = 32; // exact integer coordinates in 1/32 of a physical cell
const MAX_NODES: usize = 20_000;
const MAX_RAYS: usize = 2_700;
const MAX_PROBES: usize = 900_000;
const MAX_HITS: usize = 16_000;
const NONE: usize = usize::MAX;

fn axes(a: usize) -> (usize, usize) {
    ((a + 1) % 3, (a + 2) % 3)
}

struct Grid {
    knots: [Vec<usize>; 3],
    scale: Vec3,
    stride: [usize; 3],
    inside: Vec<bool>,
}

impl Grid {
    fn new(cells: &Cells, mut knots: [Vec<usize>; 3]) -> Option<Self> {
        if knots.iter().all(Vec::is_empty) {
            return None;
        }
        for (row, n) in knots.iter_mut().zip(cells.size) {
            let end = Q * n;
            row.iter_mut().for_each(|k| *k *= Q);
            row.extend([0, end]);
            // Sample near the bearings and around the pristine bevels even
            // if the damage affected a tiny part of a long owner.
            for k in [1, 31, 5, 27, 10, 22, 16] {
                let t = n * k;
                if row.iter().all(|&q| q.abs_diff(t) >= n.min(Q / 2)) {
                    row.push(t);
                }
            }
            row.sort_unstable();
        }
        let [x, y, z] = knots.each_ref().map(Vec::len);
        if x * y * z > MAX_NODES || x * y + y * z + z * x > MAX_RAYS {
            return None;
        }
        let mut inside = Vec::with_capacity(x * y * z);
        for &k in &knots[2] {
            for &j in &knots[1] {
                for &i in &knots[0] {
                    let p = [i, j, k];
                    if (0..3).any(|a| p[a] == 0 || p[a] == Q * cells.size[a]) {
                        inside.push(false);
                        continue;
                    }
                    // A node on a cut belongs to BOTH adjacent cells.
                    inside.push(
                        (0usize..8)
                            .all(|b| cells.at([0, 1, 2].map(|a| (p[a] - ((b >> a) & 1)) / Q))),
                    );
                }
            }
        }
        Some(Self {
            knots,
            scale: Vec3::from_array(cells.size.map(|s| s as f32)),
            stride: [1, x, x * y],
            inside,
        })
    }

    /// A deep bevel sometimes just grazes the lattice at the side of a
    /// broken face. One to three isolated samples cannot span a tetrahedron,
    /// yet contouring them produces a separate floating chip. Filter only
    /// compact groups (at most four physical cells across), never a tip
    /// connected to a supported surface. Components::check below still
    /// requires a closed outer surface for EVERY distinct physical body.
    fn remove_isolated_samples(&mut self) {
        'seed: for seed in 0..self.inside.len() {
            if !self.inside[seed] {
                continue;
            }
            let mut group = [seed; 3];
            let mut len = 1;
            let mut next = 0;
            while next < len {
                let i = group[next];
                next += 1;
                // Grid::new excludes the whole outer layer.
                for s in self.stride {
                    for j in [i - s, i + s] {
                        if !self.inside[j] || group[..len].contains(&j) {
                            continue;
                        }
                        if len == group.len() {
                            continue 'seed;
                        }
                        group[len] = j;
                        len += 1;
                    }
                }
            }
            for k in 1..len {
                let p = self.position(group[k]);
                for &other in &group[..k] {
                    if ((p - self.position(other)) * self.scale).length_squared() > 16. {
                        continue 'seed;
                    }
                }
            }
            for &i in &group[..len] {
                self.inside[i] = false;
            }
        }
    }

    fn coordinate(&self, a: usize, i: usize) -> f32 {
        self.knots[a][i] as f32 / (self.scale[a] * Q as f32)
    }

    fn position(&self, i: usize) -> Vec3 {
        Vec3::from_array(
            [0, 1, 2].map(|a| self.coordinate(a, i / self.stride[a] % self.knots[a].len())),
        )
    }
}

#[derive(Clone, Copy)]
struct Point {
    p: Vec3,
    n: Vec3,
    color: Vec4,
}

struct Ray {
    first: usize,
    axis: usize,
    hits: Vec<Point>,
}

impl Ray {
    // Projected half-open triangle test. Referencing the sample as origin
    // makes edge functions exact opposites on reversed shared edges.
    fn hit(t: &[Vertex], axis: usize, p: Vec3) -> Option<Point> {
        let (u, v) = axes(axis);
        let xy = |i: usize| {
            let q = t[i].p.as_dvec3() - p.as_dvec3();
            (q[u], q[v])
        };
        let q = [0, 1, 2].map(xy);
        let cross = |i: usize, j: usize| q[i].0 * q[j].1 - q[j].0 * q[i].1;
        let w = [cross(1, 2), cross(2, 0), cross(0, 1)];
        let sum = w.iter().sum::<f64>();
        if sum.abs() < 1e-14 {
            return None;
        }
        for i in 0..3 {
            if w[i] * sum < 0. {
                return None;
            }
            if w[i] == 0. {
                let (a, b) = axes(i);
                let (a, b) = if sum > 0. { (a, b) } else { (b, a) };
                if q[b].1 < q[a].1 || (q[b].1 == q[a].1 && q[b].0 <= q[a].0) {
                    return None;
                }
            }
        }
        let mut hit = Point {
            p,
            n: Vec3::ZERO,
            color: Vec4::ZERO,
        };
        let mut h = 0.;
        for i in 0..3 {
            let weight = w[i] / sum;
            h += weight * f64::from(t[i].p[axis]);
            hit.n += t[i].n * weight as f32;
            hit.color += t[i].color * weight as f32;
        }
        hit.p[axis] = h as f32;
        Some(hit)
    }

    fn scan(grid: &mut Grid, source: &[Vertex]) -> Option<Vec<Self>> {
        let mut probes = Budget(MAX_PROBES);
        let mut total = Budget(MAX_HITS);
        let mut rays = Vec::new();
        for axis in 0..3 {
            let (u, v) = axes(axis);
            for j in 1..grid.knots[v].len() - 1 {
                for i in 1..grid.knots[u].len() - 1 {
                    let first = i * grid.stride[u] + j * grid.stride[v];
                    let stride = grid.stride[axis];
                    let index = |k: usize| first + k * stride;
                    let len = grid.knots[axis].len();
                    if !(1..len - 1).any(|k| grid.inside[index(k)]) {
                        continue;
                    }
                    probes.spend(source.len() / 3)?;
                    let p = grid.position(first);
                    let mut hits: Vec<_> = source
                        .chunks_exact(3)
                        .filter_map(|t| Self::hit(t, axis, p))
                        .collect();
                    if hits.len() % 2 != 0 {
                        return None;
                    }
                    total.spend(hits.len())?;
                    hits.sort_unstable_by(|a, b| a.p[axis].total_cmp(&b.p[axis]));
                    for k in 1..len - 1 {
                        let x = grid.coordinate(axis, k);
                        grid.inside[index(k)] &= hits
                            .chunks_exact(2)
                            .any(|ab| ab[0].p[axis] < x && x < ab[1].p[axis]);
                    }
                    rays.push(Self { first, axis, hits });
                }
            }
        }
        Some(rays)
    }

    fn intersections(self, grid: &Grid, cut: Vec4, mesh: &mut Shell) -> Option<()> {
        let a = self.axis;
        let stride = grid.stride[a];
        for k in 0..grid.knots[a].len() - 1 {
            let i = self.first + k * stride;
            if grid.inside[i] == grid.inside[i + stride] {
                continue;
            }
            let positive = grid.inside[i];
            let (from, to) = if positive {
                (i, i + stride)
            } else {
                (i + stride, i)
            };
            let start = grid.position(from);
            let end = grid.position(to);
            let pair = self
                .hits
                .chunks_exact(2)
                .find(|ab| ab[0].p[a] < start[a] && start[a] < ab[1].p[a])?;
            let hit = pair[usize::from(positive)];
            let delta = end[a] - start[a];
            let t = (hit.p[a] - start[a]) / delta;
            // Keep crossings strictly on the open edge even for a WKM3
            // bearing exactly on the box boundary. A torn edge is inset by
            // up to 0.15 voxel to give a rounded, conservative cut.
            let (s, n, color) = if t <= 1. {
                (t, hit.n.normalize_or_zero(), hit.color)
            } else {
                (
                    1. - (0.15 / (delta.abs() * grid.scale[a])).min(0.35),
                    Vec3::ZERO,
                    cut,
                )
            };
            let mut p = start;
            p[a] += delta * s.clamp(0.003, 0.997);
            if !(p[a] > start[a].min(end[a]) && p[a] < start[a].max(end[a])) {
                return None;
            }
            let id = mesh.add(Point { p, n, color })?;
            mesh.edges[i][a] = id;
        }
        Some(())
    }
}

// Sample the gradient of *missing* material in physical cells. A tensor
// cubic B-spline keeps the slope continuous as an edge crosses a cell.
// Clamp beyond the owner: the original outer wall is already in the scan.
// The stencil never changes geometry, the visibility mask, or a ray hit.
fn breach_normal(cells: &Cells, p: Vec3) -> Vec3 {
    fn taps(coord: f32, length: usize) -> [(usize, f32, f32); 4] {
        let x = coord - 0.5;
        let base = x.floor();
        let t = x - base;
        let q = 1. - t;
        // Six times B3 and its derivative. The common scale cancels.
        let weights = [
            (q * q * q, -3. * q * q),
            (4. - (6. - 3. * t) * t * t, (9. * t - 12.) * t),
            (4. - (6. - 3. * q) * q * q, (12. - 9. * q) * q),
            (t * t * t, 3. * t * t),
        ];
        std::array::from_fn(|i| {
            let k = (base as i32 + i as i32 - 1).clamp(0, length as i32 - 1);
            (k as usize, weights[i].0, weights[i].1)
        })
    }
    let [xs, ys, zs] = [0, 1, 2].map(|a| taps(p[a], cells.size[a]));
    let mut grad = Vec3::ZERO;
    for (z, wz, dz) in zs {
        for (y, wy, dy) in ys {
            for (x, wx, dx) in xs {
                if !cells.at([x, y, z]) {
                    grad += Vec3::new(dx * wy * wz, wx * dy * wz, wx * wy * dz);
                }
            }
        }
    }
    // An even split between two opposite walls has no reliable gradient.
    if grad.length_squared() < 1. {
        Vec3::ZERO
    } else {
        grad.normalize()
    }
}

struct Shell {
    edges: Vec<[usize; 3]>,
    points: Vec<Point>,
    triangles: Vec<([usize; 3], usize)>, // triangle and a physical cell in its live box
}

impl Shell {
    fn add(&mut self, p: Point) -> Option<usize> {
        let i = self.points.len();
        if i >= MAX_TRIANGLES * 2 {
            return None;
        }
        self.points.push(p);
        Some(i)
    }

    fn triangle(&mut self, tri: [usize; 3], seed: usize) -> Option<()> {
        if self.triangles.len() >= MAX_TRIANGLES {
            return None;
        }
        self.triangles.push((tri, seed));
        Some(())
    }

    fn contour(&mut self, grid: &Grid, base: usize, seed: usize) -> Option<()> {
        // A corner is a 3-bit offset. Edge code = low corner + 8 * axis.
        let offsets = |b: usize| {
            (0..3)
                .map(|a| ((b >> a) & 1) * grid.stride[a])
                .sum::<usize>()
        };
        let inside = |b| grid.inside[base + offsets(b)];
        let mask = (0..8).fold(0u8, |m, b| m | (u8::from(inside(b)) << b));
        if mask == 0 || mask == 255 {
            return Some(());
        }
        let mut next = [NONE; 24];
        for a in 0..3 {
            for side in 0..2 {
                let (u, v) = axes(a);
                let (u, v) = if side == 1 { (u, v) } else { (v, u) };
                let x: usize = side << a;
                let face = [x, x | 1 << u, x | 1 << u | 1 << v, x | 1 << v];
                let edge = |i: usize| {
                    let b = face[i];
                    let c = face[(i + 1) % 4];
                    (b & c) + 8 * (b ^ c).trailing_zeros() as usize
                };
                // Traverse the face outwards. Connect around positive runs,
                // including the checkerboard case, on both incident cubes.
                for i in 0..4 {
                    if !inside(face[i]) && inside(face[(i + 1) % 4]) {
                        let mut j = (i + 1) % 4;
                        while inside(face[(j + 1) % 4]) {
                            j = (j + 1) % 4;
                        }
                        next[edge(i)] = edge(j);
                    }
                }
            }
        }

        let mut large = false;
        while let Some(first) = next.iter().position(|&v| v != NONE) {
            let mut e = first;
            let mut ring = Vec::with_capacity(6);
            loop {
                let id = self.edges[base + offsets(e % 8)][e / 8];
                if id == NONE || next[e] == NONE {
                    return None;
                }
                ring.push(id);
                e = std::mem::replace(&mut next[e], NONE);
                if e == first {
                    break;
                }
            }
            // Each triangle loop clips one isolated corner. With two
            // diagonally opposite parallel live edges the two quads are
            // strictly separated: in unit box coordinates they lie on
            // opposite sides of y=z (or y+z=1, permuting axes as needed).
            // Every crossing is on an OPEN edge. Both triangles stay in
            // their quad's half space for either choice of diagonal.
            let opposite = matches!(mask, 0x3c | 0xc3 | 0x5a | 0xa5 | 0x66 | 0x99);
            if ring.len() > 3
                && std::mem::replace(&mut large, true)
                && !(opposite && ring.len() == 4)
            {
                return None;
            }
            match ring.as_slice() {
                [a, b, c] => self.triangle([*a, *b, *c], seed)?,
                [a, b, c, d] => {
                    let len = |i: usize, j: usize| {
                        ((self.points[i].p - self.points[j].p) * grid.scale).length_squared()
                    };
                    let [a, b, c, d] = if len(*a, *c) < len(*b, *d) {
                        [*a, *b, *c, *d]
                    } else {
                        [*b, *c, *d, *a]
                    };
                    self.triangle([a, b, c], seed)?;
                    self.triangle([a, c, d], seed)?;
                }
                poly if poly.len() >= 5 => {
                    // A cone from the strict interior to a simple contour
                    // on the convex box cannot cross its own sides.
                    let mut centre = Point {
                        p: Vec3::ZERO,
                        n: Vec3::ZERO,
                        color: Vec4::ZERO,
                    };
                    let mut sum = Vec3::ZERO.as_dvec3();
                    for &i in poly {
                        sum += self.points[i].p.as_dvec3();
                        centre.color += self.points[i].color;
                    }
                    centre.p = (sum / poly.len() as f64).as_vec3();
                    let lo = grid.position(base);
                    let hi = grid.position(base + offsets(7));
                    if !(centre.p.cmpgt(lo).all() && centre.p.cmplt(hi).all()) {
                        return None;
                    }
                    centre.color /= poly.len() as f32;
                    let c = self.add(centre)?;
                    for i in 0..poly.len() {
                        self.triangle([c, poly[i], poly[(i + 1) % poly.len()]], seed)?;
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn trace(&mut self, grid: &Grid, cells: &Cells) -> Option<()> {
        let [nx, ny, _] = cells.size;
        let [x, y, z] = &grid.knots;
        for (k, &w) in z[..z.len() - 1].iter().enumerate() {
            for (j, &v) in y[..y.len() - 1].iter().enumerate() {
                for (i, &u) in x[..x.len() - 1].iter().enumerate() {
                    let p = [u / Q, v / Q, w / Q];
                    if cells.at(p) {
                        let seed = p[0] + nx * (p[1] + ny * p[2]);
                        let base = i + j * grid.stride[1] + k * grid.stride[2];
                        self.contour(grid, base, seed)?;
                    }
                }
            }
        }
        Some(())
    }

    fn finish(self, cells: &Cells, size: Vec3, before: f64) -> Option<Mesh> {
        let mut smooth = vec![Vec3::ZERO; self.points.len()];
        let mut components = Components::new(self.points.len());
        let mut faces = Vec::with_capacity(self.triangles.len());
        for &([a, b, c], seed) in &self.triangles {
            let [p, q, r] = [a, b, c].map(|i| self.points[i].p.as_dvec3());
            let cross = (q - p).cross(r - p);
            let normal = cross.try_normalize()?.as_vec3();
            for i in [a, b, c] {
                smooth[i] += normal;
            }
            components.join(a, b);
            components.join(a, c);
            faces.push((normal, p.dot(cross), seed));
        }
        components.check(cells, &self.triangles, &faces)?;
        // The triangle fan still controls silhouettes, unsupported cuts
        // and close opposing walls. At reliable cuts filter once per shared
        // vertex in dm, then undo the owner's inverse-transpose normal matrix.
        for (sum, point) in smooth.iter_mut().zip(&self.points) {
            if point.n == Vec3::ZERO {
                let grad = breach_normal(cells, point.p * size);
                let fan = (*sum / size).normalize_or_zero();
                let trust = (grad.dot(fan) * 1.6).clamp(0., 0.83);
                *sum = fan.lerp(grad, trust) * size;
            }
        }
        let mut vertices = Vec::with_capacity(3 * self.triangles.len());
        for ((tri, _), (face, _, _)) in self.triangles.into_iter().zip(faces) {
            let mut axis = 0;
            for a in 1..3 {
                if face[a].abs() > face[axis].abs() {
                    axis = a;
                }
            }
            let (u, v) = axes(axis);
            let basis = [Vec3::X, Vec3::Y, Vec3::Z];
            let tangent = basis[u] - basis[axis] * (face[u] / face[axis]);
            for i in tri {
                let Point { p, n, color } = self.points[i];
                let blended = (smooth[i].normalize_or_zero() + n).normalize_or_zero();
                // An anisotropic inverse transpose can put two valid world
                // normals on opposite sides of the original local face.
                // Retain both hemispheres so winding and lighting agree.
                let limit = if n == Vec3::ZERO { 0.16 } else { 0.38 };
                let aligned = blended.dot(face) > limit
                    && (blended / size)
                        .normalize_or_zero()
                        .dot((face / size).normalize())
                        > 0.24;
                let normal = if aligned { blended } else { face };
                let uv = p * size * 0.1;
                vertices.push(Vertex {
                    p,
                    n: normal,
                    uv: Vec2::new(uv[u], uv[v]),
                    color,
                    tangent: tangent.extend(face[axis].signum()),
                });
            }
        }
        if volume(&vertices)? > before + 1e-5 {
            return None;
        }
        assemble(&vertices)
    }
}

// Surface islands and physical islands are different partitions. Match them
// by one guaranteed-live voxel per triangle, without comparing just counts.
struct Components(Vec<usize>);

impl Components {
    fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, i: usize, j: usize) {
        let a = self.root(i);
        let b = self.root(j);
        self.0[a.max(b)] = a.min(b);
    }

    fn check(
        &mut self,
        cells: &Cells,
        triangles: &[([usize; 3], usize)],
        faces: &[(Vec3, f64, usize)],
    ) -> Option<()> {
        let [nx, ny, nz] = cells.size;
        let mut solid = Components::new(nx * ny * nz);
        let alive = |i: usize| cells.bits[i / 64] & (1 << (i % 64)) != 0;
        let mut roots = 0usize;
        for i in 0..solid.0.len() {
            if !alive(i) {
                continue;
            }
            for (t, stride) in [(i % nx, 1), (i / nx % ny, nx), (i / (nx * ny), nx * ny)] {
                if t > 0 && alive(i - stride) {
                    solid.join(i, i - stride);
                }
            }
        }
        for i in 0..solid.0.len() {
            if alive(i) && solid.root(i) == i {
                roots += 1;
            }
        }
        let mut shells = BTreeMap::new();
        for ((tri, _), &(_, volume6, seed)) in triangles.iter().zip(faces) {
            let physical = solid.root(seed);
            let entry = shells.entry(self.root(tri[0])).or_insert((physical, 0.0));
            if entry.0 != physical {
                return None;
            }
            entry.1 += volume6;
        }
        let mut seen = BTreeSet::new();
        for (body, volume6) in shells.into_values() {
            // An enclosed void has inward winding. Only outer surfaces count.
            if volume6.abs() < 1e-12 || (volume6 > 0. && !seen.insert(body)) {
                return None;
            }
        }
        (seen.len() == roots && roots > 0).then_some(())
    }
}

/// Called only after the precise cutter declined. No mutable render resources.
pub(super) fn reconstruct(source: &Mesh, cells: &Cells, cuts: [Vec<usize>; 3]) -> Option<Mesh> {
    if cells.rows().take(MAX_ROWS + 1).count() > MAX_ROWS {
        return None;
    }
    let mut grid = Grid::new(cells, cuts)?;
    let original = expand(source)?;
    if original.len() > 3 * 512 {
        return None;
    }
    let before = volume(&original)?;
    let average = original.iter().fold(Vec4::ZERO, |acc, v| acc + v.color) / original.len() as f32;
    let cut = (average.truncate() * 0.79).extend(1.);
    let rays = Ray::scan(&mut grid, &original)?;
    grid.remove_isolated_samples();
    let mut shell = Shell {
        edges: vec![[NONE; 3]; grid.inside.len()],
        points: Vec::new(),
        triangles: Vec::new(),
    };
    for ray in rays {
        ray.intersections(&grid, cut, &mut shell)?;
    }
    shell.trace(&grid, cells)?;
    shell.finish(cells, grid.scale, before)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Affine roof height over X. Cube diagonals exercise exact ray-edge ties.
    fn fixture(slope: f32) -> Mesh {
        let basis = [Vec3::X, Vec3::Y, Vec3::Z];
        let mut vertices = Vec::new();
        for axis in 0..3 {
            let (u, v) = axes(axis);
            for upper in [false, true] {
                let a = if upper { basis[axis] } else { Vec3::ZERO };
                let b = a + basis[u];
                let c = a + basis[v];
                let corners =
                    [a, b, b + basis[v], c].map(|p| Vec3::new(p.x, p.y * (1. - slope * p.x), p.z));
                let order = if upper {
                    [0, 1, 2, 2, 3, 0]
                } else {
                    [0, 2, 1, 2, 0, 3]
                };
                let [a, b, c] = [0, 1, 2].map(|i| corners[order[i]]);
                let n = (b - a).cross(c - a).normalize();
                for i in order {
                    let p = corners[i];
                    vertices.push(Vertex {
                        p,
                        n,
                        color: Vec4::ONE,
                        tangent: basis[u].extend(1.),
                        uv: Vec2::new(p[u], p[v]),
                    });
                }
            }
        }
        assemble(&vertices).unwrap()
    }

    fn crater(size: [u32; 3], through: bool) -> Cells {
        Cells::sample(size, |[x, y, z]| {
            let r2 =
                (y as i32 - size[1] as i32 / 2).pow(2) + (z as i32 - size[2] as i32 / 2).pow(2);
            (x as i32 - 3).pow(2) + r2 > 27 && (!through || r2 > 2)
        })
        .unwrap()
    }

    fn check(source: &Mesh, cells: &Cells) -> Vec<Vertex> {
        let output = reconstruct(source, cells, cells.cuts()).expect("closed surface");
        let vertices = expand(&output).unwrap();
        assert!(volume(&vertices).unwrap() < volume(&expand(source).unwrap()).unwrap());
        assert!(vertices.len() <= 3 * MAX_TRIANGLES);
        for v in &vertices {
            assert!((v.n.length() - 1.).abs() < 1e-5);
            assert!((v.tangent.truncate().length() - 1.).abs() < 1e-5);
            assert!(v.n.dot(v.tangent.truncate()).abs() < 1e-4);
        }
        // Stronger than a central ray: even the open AABB of any triangle
        // must avoid every empty physical voxel, also around the exit lip.
        for t in vertices.chunks_exact(3) {
            let lo = t[0].p.min(t[1].p).min(t[2].p);
            let hi = t[0].p.max(t[1].p).max(t[2].p);
            let ranges = [0, 1, 2].map(|i| {
                let n = cells.size[i] as f32;
                let start = (0..cells.size[i])
                    .take_while(|&k| (k + 1) as f32 / n <= lo[i])
                    .count();
                let end = (0..cells.size[i])
                    .take_while(|&k| (k as f32) / n < hi[i])
                    .count();
                start..end
            });
            for z in ranges[2].clone() {
                for y in ranges[1].clone() {
                    for x in ranges[0].clone() {
                        assert!(cells.at([x, y, z]), "cover at {x} {y} {z}");
                    }
                }
            }
        }
        vertices
    }

    #[test]
    fn fracture_surface_sparse_samples_never_clip_a_connected_tip_or_a_long_rib() {
        let cells = Cells::sample([16; 3], |_| true).unwrap();
        let mut grid = Grid::new(&cells, std::array::from_fn(|_| (1..16).collect())).unwrap();
        grid.inside.fill(false);
        let [sx, sy, sz] = grid.stride;
        let a = 2 * sx + 2 * sy + 2 * sz;
        let b = a + 5 * sy;
        let c = a + 8 * sz;
        let tip = [a, a + sx, a + sx + sz, a + sx + sz + sy];
        let specks = [b, b + sx, b + sy, c, c + sz, c + 5 * sx];
        for i in tip.into_iter().chain(specks) {
            grid.inside[i] = true;
        }
        grid.remove_isolated_samples();
        assert!(tip.into_iter().all(|i| grid.inside[i]));
        assert!(specks.into_iter().all(|i| !grid.inside[i]));
        grid.inside.fill(false);
        // Keep the same normalized spacing but move neighbouring probes
        // ten physical cells apart on the longer body.
        grid.scale = Vec3::splat(160.);
        for knot in grid.knots.iter_mut().flatten() {
            *knot *= 10;
        }
        assert_eq!(
            ((grid.position(a + sx) - grid.position(a)) * grid.scale).length(),
            10.
        );
        for i in [a, a + sx] {
            grid.inside[i] = true;
        }
        grid.remove_isolated_samples();
        assert!(grid.inside[a] && grid.inside[a + sx]);
    }

    #[test]
    fn fracture_surface_opposite_edges_keep_separate_quad_loops() {
        for mask in [0x3cu8, 0xc3, 0x5a, 0xa5, 0x66, 0x99] {
            let grid = Grid {
                knots: std::array::from_fn(|_| vec![0, Q]),
                scale: Vec3::ONE,
                stride: [1, 2, 4],
                inside: (0..8).map(|i| mask & (1 << i) != 0).collect(),
            };
            let mut out = Shell {
                edges: vec![[NONE; 3]; 8],
                points: vec![],
                triangles: vec![],
            };
            for i in 0..8 {
                for a in 0..3 {
                    let j = i | (1 << a);
                    if grid.inside[i] == grid.inside[j] {
                        continue;
                    }
                    let p = grid
                        .position(i)
                        .lerp(grid.position(j), if i % 2 == 0 { 0.05 } else { 0.68 });
                    let id = out
                        .add(Point {
                            p,
                            n: Vec3::ZERO,
                            color: Vec4::ONE,
                        })
                        .unwrap();
                    out.edges[i][a] = id;
                }
            }
            out.contour(&grid, 0, 0).unwrap();
            assert_eq!(out.triangles.len(), 4);
            let along = (0..3)
                .find(|&a| (0..8).all(|i| grid.inside[i] == grid.inside[i ^ (1 << a)]))
                .unwrap();
            let (u, v) = axes(along);
            let signed = |p: Vec3| {
                if grid.inside[0] {
                    p[u] + p[v] - 1.
                } else {
                    p[u] - p[v]
                }
            };
            let mut counts = [0usize; 2];
            for (tri, _) in out.triangles {
                let t = tri.map(|i| signed(out.points[i].p));
                assert!(t[0] * t[1] > 0. && t[1] * t[2] > 0.);
                counts[usize::from(t[0] > 0.)] += 1;
            }
            assert_eq!(counts, [2, 2]);
        }
    }

    #[test]
    fn fracture_surface_breach_normals_follow_matter_in_dm() {
        // A thin, long owner would skew the normal if filtered in mesh UVs.
        let dims = [32, 12, 48];
        let slope = Cells::sample(dims, |[x, y, z]| x + y + z < 44).unwrap();
        let p = Vec3::new(12.5, 6.5, 25.5);
        let expected = Vec3::ONE.normalize();
        assert!(breach_normal(&slope, p).dot(expected) > 0.999);
        let wall = Cells::sample(dims, |[x, _, _]| x >= 11).unwrap();
        for z in [0., 0.5, 7.83, 48.] {
            let n = breach_normal(&wall, Vec3::new(11.12, 0., z));
            assert!(n.dot(Vec3::NEG_X) > 0.999);
        }
        assert_eq!(breach_normal(&wall, Vec3::ZERO), Vec3::ZERO);
        assert_eq!(breach_normal(&wall, Vec3::new(31., 6., 22.)), Vec3::ZERO);
        let hole = crater([20; 3], false);
        let centre = Vec3::new(3.5, 10.5, 10.5);
        for dir in [Vec3::X, Vec3::new(4., 3., 0.), Vec3::new(2., -4., 3.)] {
            let d = dir.normalize();
            assert!(breach_normal(&hole, centre + d * 5.2).dot(-d) > 0.95);
        }
        let a = breach_normal(&hole, Vec3::new(7.4999, 13.6, 10.));
        let b = breach_normal(&hole, Vec3::new(7.5001, 13.6, 10.));
        assert!((a - b).length() < 0.001 && a.length() > 0.99);
    }

    #[test]
    fn fracture_surface_round_hit_and_through_bore_stay_in_live_boxes() {
        let source = fixture(0.);
        for through in [false, true] {
            let cells = crater([20; 3], through);
            assert!(cells.cuts().iter().map(|v| v.len() + 1).product::<usize>() > MAX_REGIONS);

            let output = check(&source, &cells);
            assert!(output.iter().any(|v| v.color.x < 0.81 && v.p.x > 0.25));
            if through {
                // One complete axial column and both its open ends.
                assert!(output.chunks_exact(3).all(|t| {
                    [1, 2].into_iter().any(|i| {
                        t.iter().all(|v| v.p[i] <= 0.45) || t.iter().all(|v| v.p[i] >= 0.60)
                    })
                }));
            }
        }
    }

    #[test]
    fn fracture_surface_samples_pristine_roof_and_rejects_lost_island() {
        let source = fixture(0.4);
        let cells = Cells::sample([20; 3], |[x, y, z]| x > 2 || y < 6 || z < 4).unwrap();
        let output = check(&source, &cells);
        assert!(output.iter().all(|v| v.p.y + 0.4 * v.p.x < 1.002));
        assert!(output
            .iter()
            .any(|v| v.p.x > 0.8 && v.p.y + 0.4 * v.p.x > 0.99));
        let missing = Cells::sample([20; 3], |p| p[0] < 12 || p == [19; 3]).unwrap();
        assert!(reconstruct(&source, &missing, missing.cuts()).is_none());
        let split = Cells::sample([20; 3], |p| p[0] < 8 || p[0] > 12).unwrap();
        check(&source, &split);
    }

    #[test]
    fn fracture_surface_limits_and_bad_input_do_not_publish() {
        let source = fixture(0.);
        for live in [true, false] {
            assert!(carve(&source, &Cells::sample([12; 3], |_| live).unwrap()).is_none());
        }
        let noise = Cells::sample([32; 3], |[x, y, z]| (x ^ y ^ z) & 1 == 1).unwrap();
        assert!(Grid::new(&noise, noise.cuts()).is_none());
        let mut open = expand(&source).unwrap();
        open.truncate(open.len() - 3);
        assert!(carve(&assemble(&open).unwrap(), &crater([20; 3], false)).is_none());
    }

    #[test]
    #[ignore = "set RTS_VOX_FRACTURE_KIT to a current Studio kit with all crag profiles"]
    fn fracture_surface_catalogue_offsets() {
        let bytes = std::fs::read(std::env::var_os("RTS_VOX_FRACTURE_KIT").unwrap()).unwrap();
        let library = render::world_props::pack::decode(&bytes).unwrap();
        let mut passed = 0;
        let mut peak = 0;
        for profile in ["bed", "blade", "cap", "chip"] {
            for q in 0..4 {
                let name = format!("crag_{profile}_q{q}");
                let source = &library.get(&name).expect("missing profile").mesh;
                for through in [false, true] {
                    for offset in 0..9 {
                        let cells = Cells::sample([32, 28, 50], |[x, y, z]| {
                            let r2 = (y as i32 - 14).pow(2) + (z as i32 - 25 - offset).pow(2);
                            (x as i32 - 3).pow(2) + r2 > 27 && (!through || r2 > 2)
                        })
                        .unwrap();
                        let count = cells
                            .cuts()
                            .map(|q| q.len() + 1)
                            .into_iter()
                            .product::<usize>();
                        assert_eq!(count, if through { 847 } else { 968 });
                        let piece = carve(source, &cells)
                            .unwrap_or_else(|| panic!("{name} through={through} offset={offset}"));
                        let vertices = check(source, &cells);
                        assert_eq!(expand(&piece).unwrap().len(), vertices.len());
                        peak = peak.max(vertices.len() / 3);
                        passed += 1;
                    }
                }
            }
        }
        assert_eq!(passed, 288);
        eprintln!("Studio mesh cuts verified={passed} max_triangles={peak}");
    }

    #[test]
    #[ignore = "set RTS_VOX_FRACTURE_KIT to the Studio WKM3 mesh.bin"]
    fn fracture_surface_exported_crag_hit() {
        let bytes = std::fs::read(std::env::var_os("RTS_VOX_FRACTURE_KIT").unwrap()).unwrap();
        let library = render::world_props::pack::decode(&bytes).unwrap();
        let source = &library.get("crag_blade_q1").unwrap().mesh;
        for through in [false, true] {
            let cells = crater([32, 28, 50], through);
            let start = std::time::Instant::now();
            let selected = carve(source, &cells).expect("live cut path");
            let dt = start.elapsed();
            let out = check(source, &cells);
            assert_eq!(expand(&selected).unwrap().len(), out.len());
            eprintln!(
                "crag_blade_q1 through={through} triangles={} elapsed={dt:?}",
                out.len() / 3
            );
        }
    }
}
