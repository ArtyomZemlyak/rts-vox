//! Restore a flat bearing only when the whole end slab is still solid.
//! The sampled shell is kept intact as a fallback. Both the sampled disk
//! and its replacement meet the rest of the shell on exactly the same edges.
use super::*;

// Combined contour size. This bounds both the quadratic strip checks
// and the shortest-path table (at most 65 * 65 entries).
const MAX_RIM: usize = 128;

fn disk(points: &[Point], faces: &[[usize; 3]], height: f32) -> Option<Vec<usize>> {
    let mut edges = BTreeSet::new();
    let mut used = BTreeSet::new();
    let mut components = Components::new(points.len());
    for &[a, b, c] in faces {
        for (i, j) in [(a, b), (b, c), (c, a)] {
            components.join(i, j);
            used.insert(i);
            if !edges.remove(&(j, i)) && !edges.insert((i, j)) {
                return None;
            }
        }
    }
    // A single connected disk has V - E + F = 1 and one simple rim.
    let root = components.root(*used.first()?);
    if !(3..=MAX_RIM).contains(&edges.len())
        || 2 * used.len() != faces.len() + edges.len() + 2
        || used.into_iter().any(|i| components.root(i) != root)
    {
        return None;
    }
    let mut next = BTreeMap::new();
    for (i, j) in edges {
        if points[i].p.y != height || next.insert(i, j).is_some() {
            return None;
        }
    }
    let mut ring = Vec::with_capacity(next.len());
    let mut i = *next.keys().next()?;
    loop {
        ring.push(i);
        i = next.remove(&i)?;
        if i == ring[0] {
            break;
        }
    }
    next.is_empty().then_some(ring)
}

// A triangle has base xy on one plane and apex z on the other. A spanning
// edge runs from s to t on those same planes. At intermediate height h,
// subtract h*z and divide by 1-h. Testing against every horizontal section
// of this triangle reduces to testing the ray s + lambda*(t-z) against xy
// in the base plane, lambda > 0. Shared endpoints at h=0 or 1 are harmless.
fn clear([x, y, z]: [Vec3; 3], [s, t]: [Vec3; 2]) -> bool {
    if t == z && (s == x || s == y) {
        return true;
    }
    let [x, y, z, s, t] = [x, y, z, s, t].map(|p| p.as_dvec3());
    let (v, r, q, w) = (y - x, t - z, s - x, s - y);
    let det = v.cross(r).y;
    let side = v.cross(q).y;
    if det != 0. {
        return side * det >= 0. || q.cross(r).y * det < 0. || w.cross(r).y * det > 0.;
    }
    side != 0.
        || (v.dot(q) <= 0. && v.dot(r) < 0.)
        || (v.dot(w) >= 0. && v.dot(r) > 0.)
        || (r.length_squared() == 0. && (v.dot(q) < 0. || v.dot(w) > 0.))
}

fn strip(
    points: &[Point],
    size: Vec3,
    mut a: Vec<usize>,
    mut b: Vec<usize>,
) -> Option<Vec<[usize; 3]>> {
    let (m, n) = (a.len(), b.len());
    if m + n > MAX_RIM {
        return None;
    }
    // Unroll at the closest pair. Find the monotone path with least
    // total squared length of the spanning edges in physical space.
    let span = |i: usize, j: usize| ((points[i].p - points[j].p) * size).length_squared();
    let mut best = (f32::INFINITY, 0, 0);
    for (i, &p) in a.iter().enumerate() {
        for (j, &q) in b.iter().enumerate() {
            let d = span(p, q);
            if d < best.0 {
                best = (d, i, j);
            }
        }
    }
    a.rotate_left(best.1);
    b.rotate_left(best.2);
    let index = |i: usize, j: usize| i * (n + 1) + j;
    let mut cost = vec![0.; (m + 1) * (n + 1)];
    for i in 0..=m {
        for j in 0..=n {
            if i + j == 0 {
                continue;
            }
            let left = if i > 0 {
                cost[index(i - 1, j)]
            } else {
                f32::INFINITY
            };
            let down = if j > 0 {
                cost[index(i, j - 1)]
            } else {
                f32::INFINITY
            };
            cost[index(i, j)] = left.min(down) + span(a[i % m], b[j % n]);
        }
    }
    let mut path = Vec::with_capacity(m + n);
    let (mut i, mut j) = (m, n);
    while i + j > 0 {
        path.push([a[i % m], b[j % n]]);
        // Equal distances occur on a right-angled profile. Advance the
        // ring that is further along to avoid winding around one vertex.
        let step_a = i > 0
            && (j == 0 || {
                let left = cost[index(i - 1, j)];
                let down = cost[index(i, j - 1)];
                left < down || (left == down && i * n > j * m)
            });
        if step_a {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    // The order along the rings alone does not guarantee an embedded
    // surface at a concavity. Check every spanning edge against every
    // triangle, with the base on the appropriate plane.
    let mut faces = Vec::with_capacity(path.len());
    for k in 0..path.len() {
        let [p, q] = path[k];
        let [r, s] = path[(k + 1) % path.len()];
        let on_a = q == s;
        let tri = if on_a { [p, r, q] } else { [s, q, p] };
        let base = tri.map(|id| points[id].p);
        for &[u, v] in &path {
            let edge = if on_a { [u, v] } else { [v, u] };
            if !clear(base, edge.map(|id| points[id].p)) {
                return None;
            }
        }
        faces.push(tri);
    }
    Some(faces)
}

pub(super) fn restore(
    sampled: &Shell,
    grid: &Grid,
    cells: &Cells,
    original: &[Vertex],
    before: f64,
) -> Option<Mesh> {
    let [nx, ny, nz] = cells.size;
    let ys = &grid.knots[1];
    let mut shell = Shell {
        edges: Vec::new(),
        points: sampled.points.clone(),
        triangles: sampled.triangles.clone(),
    };
    let mut copied = Vec::new();
    let mut caps_out = Vec::new();
    for upper in [false, true] {
        let k = if upper { ys.len() - 2 } else { 1 };
        let height = grid.coordinate(1, k);
        let end = if upper { 1. } else { 0. };
        let depth = ys[k].abs_diff(usize::from(upper) * ny * Q).div_ceil(Q);
        let outside = |y: f32| if upper { y > height } else { y < height };
        // Never replace a feature, cut or detached island in the slab.
        // Every possible AABB of the new triangles must be in live cells.
        if depth == 0
            || depth > ny
            || original.iter().any(|v| outside(v.p.y) && v.p.y != end)
            || !original
                .chunks_exact(3)
                .any(|t| t.iter().all(|v| v.p.y == end))
            || (0..depth).any(|d| {
                let y = if upper { ny - 1 - d } else { d };
                (0..nz).any(|z| (0..nx).any(|x| !cells.at([x, y, z])))
            })
        {
            continue;
        }
        let mut removed = Vec::new();
        shell.triangles.retain(|&(tri, _)| {
            let drop = tri.iter().any(|&i| outside(shell.points[i].p.y));
            if drop {
                removed.push(tri);
            }
            !drop
        });
        let inner = disk(&shell.points, &removed, height)?;
        let mut ids = BTreeMap::new();
        let mut plane = Vec::new();
        for t in original
            .chunks_exact(3)
            .filter(|t| t.iter().all(|v| v.p.y == end))
        {
            let mut tri = [0; 3];
            for (id, v) in tri.iter_mut().zip(t) {
                let key = key(v.p);
                *id = match ids.get(&key) {
                    Some(&i) => i,
                    None => {
                        let i = shell.add(Point {
                            p: v.p,
                            n: Vec3::ZERO,
                            color: Vec4::ZERO,
                        })?;
                        ids.insert(key, i);
                        i
                    }
                };
            }
            if (turn(key(t[0].p), key(t[1].p), key(t[2].p), 1) > 0.) != upper {
                return None;
            }
            plane.push(tri);
            copied.extend_from_slice(t);
        }
        let outer = disk(&shell.points, &plane, end)?;
        // Reuse the cutter's bounded simple-polygon validation. A closed
        // manifold alone would also admit a folded or self-crossing cap.
        let mut rim = BTreeMap::new();
        for (k, &i) in outer.iter().enumerate() {
            let j = outer[(k + 1) % outer.len()];
            let [a, b] = [i, j].map(|id| key(shell.points[id].p));
            let (a, b) = if upper { (a, b) } else { (b, a) };
            rim.insert(a, b);
        }
        caps(rim, 1, &mut Budget(40_000))?;
        // Keep UV/normal splits on the bearing. Only the side triangles
        // contribute to shading the wall, including the new strip.
        let mut samples = BTreeMap::new();
        for t in original
            .chunks_exact(3)
            .filter(|t| t.iter().any(|v| v.p.y != end))
        {
            for v in t.iter().filter(|v| v.p.y == end) {
                let i = *ids.get(&key(v.p))?;
                let p = &mut shell.points[i];
                p.n += v.n;
                p.color += v.color;
                *samples.entry(i).or_insert(0usize) += 1;
            }
        }
        for &i in &outer {
            let point = &mut shell.points[i];
            point.n = point.n.try_normalize()?;
            point.color /= *samples.get(&i)? as f32;
        }
        let seed = if upper { nx * (ny - 1) } else { 0 };
        for tri in strip(&shell.points, grid.scale, outer, inner)? {
            shell.triangle(tri, seed)?;
        }
        caps_out.extend(plane.into_iter().map(|tri| (tri, seed)));
    }
    if copied.is_empty() {
        return None;
    }
    for (tri, seed) in caps_out {
        shell.triangle(tri, seed)?;
    }
    shell.finish(cells, grid.scale, before, &copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fracture_surface_bearing_rejects_folds_and_overlapping_rays() {
        let tri = [Vec3::ZERO, Vec3::X, Vec3::Y];
        let p = Vec3::X * 0.5 - Vec3::Z;
        assert!(!clear(tri, [p, Vec3::Y + Vec3::Z]));
        assert!(clear(tri, [p, Vec3::Y - Vec3::Z]));
        assert!(clear(tri, [Vec3::X, Vec3::Y]));
        assert!(!clear(tri, [Vec3::X, Vec3::Y - Vec3::X]));
        assert!(clear(tri, [Vec3::X, Vec3::Y + Vec3::X]));
    }

    #[test]
    fn fracture_surface_bearing_rejects_disconnected_disks_and_limits_work() {
        let points = [
            Vec3::ZERO,
            Vec3::X,
            Vec3::Z,
            Vec3::Y,
            Vec3::Y + Vec3::X,
            Vec3::Y + Vec3::Z,
        ]
        .map(|p| Point {
            p,
            n: Vec3::X,
            color: Vec4::ONE,
        });
        assert!(disk(&points, &[[0, 1, 2], [3, 4, 5]], 0.).is_none());
        assert!(disk(&points, &[[0, 1, 3]], 0.).is_none());
        let side = strip(&points, Vec3::ONE, vec![0, 1, 2], vec![3, 4, 5]).unwrap();
        assert_eq!(side.len(), 6);
        assert!(strip(&points, Vec3::ONE, vec![0; MAX_RIM], vec![3, 4, 5]).is_none());
    }
}
