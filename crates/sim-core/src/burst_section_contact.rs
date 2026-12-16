//! Cell contacts for a rigid Studio section. The fragment box is still the
//! broad phase. Its empty corners, windows and wheel wells are never feet.
//! The immutable tree is derived from existing local cells, including on load.
//! It owns no simulation state and the original cell order stays unchanged.
use super::{arr, Fragment, SettledShape, V3};
use fx::Fx;
use std::sync::Arc;
use voxel::impact::Cell;

type Point = [Fx; 3];
type Bounds = (Point, Point);

struct Node {
    lo: Cell,
    hi: Cell,
    end: u32,
    start: u32,
    count: u8,
}

pub(crate) struct Grid {
    nodes: Vec<Node>,
    cells: Vec<Cell>,
    /// Two contiguous trees share the node/cell storage. Each can be empty.
    upper: usize,
}

impl Grid {
    pub(super) fn build(cells: &[Cell], split: u8) -> Self {
        let mut grid = Self {
            nodes: Vec::new(),
            cells: cells.to_vec(),
            upper: 0,
        };
        let mut lower = cells.len();
        if split != 0 {
            lower = 0;
            for k in 0..cells.len() {
                if grid.cells[k][1] < split {
                    grid.cells.swap(k, lower);
                    lower += 1;
                }
            }
        }
        if lower != 0 {
            grid.divide(0, lower);
        }
        grid.upper = grid.nodes.len();
        if lower < cells.len() {
            grid.divide(lower, cells.len() - lower);
        }
        grid
    }

    fn divide(&mut self, start: usize, n: usize) {
        let points = &mut self.cells[start..start + n];
        let (mut lo, mut hi) = ([u8::MAX; 3], [0; 3]);
        for cell in &*points {
            for a in 0..3 {
                lo[a] = lo[a].min(cell[a]);
                hi[a] = hi[a].max(cell[a]);
            }
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            lo,
            hi,
            end: 0,
            start: start as u32,
            count: if n <= 8 { n as u8 } else { 0 },
        });
        if n > 8 {
            let axis = (0..3).max_by_key(|&a| hi[a] - lo[a]).unwrap();
            let split = n / 2;
            points.select_nth_unstable_by_key(split, |p| (p[axis], *p));
            self.divide(start, split);
            self.divide(start + split, n - split);
        }
        self.nodes[index].end = self.nodes.len() as u32;
    }
}

pub(super) struct Placed {
    grid: Arc<Grid>,
    layers: [Option<Layer>; 2],
}

struct Layer {
    origin: V3,
    axes: [V3; 3],
    radius: Point,
}

fn intersects((a, b): Bounds, (c, d): Bounds) -> bool {
    (0..3).all(|i| a[i] < d[i] && c[i] < b[i])
}

fn shift((lo, hi): Bounds, (a, b): Bounds) -> Bounds {
    (
        [0, 1, 2].map(|i| lo[i].add(a[i])),
        [0, 1, 2].map(|i| hi[i].add(b[i])),
    )
}

impl Layer {
    fn new(frame: &crate::damage::Frame, centre: V3, f: &Fragment, position: V3) -> Self {
        // The fragment basis is the turn *since* separation. Each source
        // frame already includes its own rotation and pivot at separation.
        let turn = |v: V3| {
            f.basis[0]
                .scale(v.x)
                .add(f.basis[1].scale(v.y))
                .add(f.basis[2].scale(v.z))
        };
        let origin = position.add(turn(frame.world([Fx::from_ratio(1, 2); 3]).sub(centre)));
        let step = Fx::ONE.div(frame.scale);
        let axes = [frame.x, frame.y, frame.z].map(|axis| turn(axis.scale(step)));
        // A tiny skin keeps two touching faces from penetrating each other
        // on exact integer world boundaries (inclusive terrain high end).
        let radius = [0, 1, 2].map(|i| {
            arr(axes[0])[i]
                .abs()
                .add(arr(axes[1])[i].abs())
                .add(arr(axes[2])[i].abs())
                .mul(Fx::from_ratio(499, 1000))
        });
        Self {
            origin,
            axes,
            radius,
        }
    }

    fn at(&self, cell: Cell) -> Point {
        let [a, b, c] = cell.map(|x| Fx::from_int(i32::from(x)));
        arr(self
            .origin
            .add(self.axes[0].scale(a))
            .add(self.axes[1].scale(b))
            .add(self.axes[2].scale(c)))
    }

    fn bounds(&self, node: &Node) -> Bounds {
        let centre = self.at(node.lo);
        let mut lo = [0, 1, 2].map(|i| centre[i].sub(self.radius[i]));
        let mut hi = [0, 1, 2].map(|i| centre[i].add(self.radius[i]));
        for a in 0..3 {
            let extent = Fx::from_int(i32::from(node.hi[a] - node.lo[a]));
            let offset = arr(self.axes[a].scale(extent));
            for i in 0..3 {
                lo[i] = lo[i].add(offset[i].min(Fx::ZERO));
                hi[i] = hi[i].add(offset[i].max(Fx::ZERO));
            }
        }
        (lo, hi)
    }
}

impl Placed {
    pub(super) fn new(f: &Fragment, position: V3) -> Option<Self> {
        let chunk = f.chunk.as_ref()?;
        let grid = chunk.contacts.as_ref()?;
        let layers = [
            (grid.upper > 0).then(|| Layer::new(&chunk.frames[0], chunk.centre, f, position)),
            (grid.upper < grid.nodes.len())
                .then(|| Layer::new(&chunk.frames[1], chunk.centre, f, position)),
        ];
        Some(Self {
            grid: Arc::clone(grid),
            layers,
        })
    }

    /// Skip an entire subtree when its conservative box misses. No bit-mask
    /// size limit applies to a whole articulated link or a damaged hull.
    pub(super) fn any(
        &self,
        mut gate: impl FnMut(Bounds) -> bool,
        mut test: impl FnMut(Bounds) -> bool,
    ) -> bool {
        let ranges = [0..self.grid.upper, self.grid.upper..self.grid.nodes.len()];
        for (pose, range) in self.layers.iter().zip(ranges) {
            let Some(layer) = pose else { continue };
            let mut i = range.start;
            while i < range.end {
                let node = &self.grid.nodes[i];
                if !gate(layer.bounds(node)) {
                    i = node.end as usize;
                    continue;
                }
                i += 1;
                let start = node.start as usize;
                for &cell in &self.grid.cells[start..start + node.count as usize] {
                    let p = layer.at(cell);
                    let bb = (
                        [0, 1, 2].map(|k| p[k].sub(layer.radius[k])),
                        [0, 1, 2].map(|k| p[k].add(layer.radius[k])),
                    );
                    if test(bb) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn meets(&self, query: Bounds) -> bool {
        self.any(|bb| intersects(bb, query), |bb| intersects(bb, query))
    }
}

/// A descending cell must meet a top face from above. Two hollow objects
/// can already overlap *as boxes*, so apply this test to actual cells.
pub(super) fn pair(
    moving: Option<&SettledShape>,
    shifts: Option<Bounds>,
    obstacle: Option<&SettledShape>,
    query: Bounds,
    fixed: Bounds,
    from_above: Option<Fx>,
) -> bool {
    let falling = from_above.map(|bottom| bottom.sub(query.0[1]));
    let reaches = |source: Bounds, target: Bounds| {
        intersects(source, target) && !falling.is_some_and(|dy| target.1[1] > source.0[1].add(dy))
    };
    let accepts = |probe: Bounds| {
        if !intersects(probe, fixed) {
            return false;
        }
        let Some(q) = obstacle else {
            return reaches(probe, fixed);
        };
        // A cell that was already embedded cannot use the upper face of
        // a deeper cell of that very same obstacle as a new support.
        if let Some(dy) = falling {
            let mut start = probe;
            start.0[1] = start.0[1].add(dy);
            if start.0[1] < start.1[1] && q.meets(start.0, start.1) {
                return false;
            }
        }
        if let Some(tree) = &q.section {
            tree.any(|bb| intersects(probe, bb), |bb| reaches(probe, bb))
        } else {
            q.any_small_cell(([Fx::ZERO; 3], [Fx::ZERO; 3]), |bb| reaches(probe, bb))
        }
    };
    let Some((m, delta)) = moving.zip(shifts) else {
        return accepts(query);
    };
    if let Some(tree) = &m.section {
        tree.any(
            |bb| intersects(shift(bb, delta), fixed),
            |bb| accepts(shift(bb, delta)),
        )
    } else {
        m.any_small_cell(delta, accepts)
    }
}

/// Broad-phase hull queries use the fragment centre and relative bounds.
/// Re-centre each child to keep the caller's reach and height culling valid.
pub(super) fn hull(
    f: &Fragment,
    p: Point,
    low: Point,
    high: Point,
    contact: impl Fn(Point, Point, Point) -> bool,
) -> bool {
    if !contact(p, low, high) {
        return false;
    }
    let Some(placed) = Placed::new(f, super::v3(p)) else {
        return true;
    };
    let meets = |(a, b): Bounds| {
        let c = [0, 1, 2].map(|i| a[i].add(b[i]).mul(Fx::from_ratio(1, 2)));
        contact(
            c,
            [0, 1, 2].map(|i| a[i].sub(c[i])),
            [0, 1, 2].map(|i| b[i].sub(c[i])),
        )
    };
    placed.any(meets, meets)
}

impl SettledShape {
    fn any_small_cell(&self, delta: Bounds, mut test: impl FnMut(Bounds) -> bool) -> bool {
        debug_assert!(self.section.is_none());
        let axes = self.axes();
        let mut bits = self.shape & self.bit_mask();
        while bits != 0 {
            let index = bits.trailing_zeros();
            bits &= bits - 1;
            let [x, y, z] = super::shape_cell(index, self.side).map(|k| k as usize);
            let p = arr(self.pos.add(axes[0][x].add(axes[1][y]).add(axes[2][z])));
            let bb = (
                [0, 1, 2].map(|i| p[i].sub(self.radius[i]).add(delta.0[i])),
                [0, 1, 2].map(|i| p[i].add(self.radius[i]).add(delta.1[i])),
            );
            if test(bb) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        burst::{
            chunk::{Chunk, Shape},
            IDENTITY,
        },
        damage::Frame,
    };

    fn panel() -> Fragment {
        let frame = Frame {
            base: V3::new(Fx::from_int(40), Fx::from_int(18), Fx::from_int(40)),
            x: IDENTITY[0],
            y: IDENTITY[1],
            z: IDENTITY[2],
            scale: Fx::from_ratio(1, 2),
            centre: [Fx::ZERO; 3],
        };
        let mut shape = Shape::default();
        let mut cells = Vec::new();
        // Hollow 12 by 12 frame with a 10 by 10 window, above 64 cells.
        for x in 0..12 {
            for z in 0..12 {
                if x != 0 && x != 11 && z != 0 && z != 11 {
                    continue;
                }
                for y in 0..2 {
                    let p = [x, y, z];
                    cells.push(p);
                    shape.add(p, 0);
                }
            }
        }
        let count = cells.len() as u32;
        let mut c = Chunk::new(0, 0, cells, [frame; 2], shape);
        let old = c.hash();
        c.enable_cell_contacts(true);
        assert_eq!(old, c.hash());
        Fragment {
            id: 1,
            position: c.centre,
            velocity: V3::ZERO,
            material: 3,
            paint: Some([0, 0, 0]),
            mm: 200,
            basis: IDENTITY,
            mass_g: count as u64,
            count,
            shape: 1,
            side: 2,
            chunk: Some(Box::new(c)),
            held: 1,
            resting: true,
        }
    }

    fn box_at(p: Point, r: Fx) -> Bounds {
        (p.map(|v| v.sub(r)), p.map(|v| v.add(r)))
    }

    #[test]
    fn exact_hole_travels_with_the_captured_frame_and_tumble() {
        let mut f = panel();
        for basis in [IDENTITY, [IDENTITY[1], IDENTITY[2], IDENTITY[0]]] {
            f.basis = basis;
            f.position = f.position.add(V3::new(Fx::ONE, Fx::ZERO, Fx::ONE));
            let c = f.chunk.as_ref().unwrap();
            let placed = Placed::new(&f, f.position).unwrap();
            let settled = SettledShape::new(&f);
            for x in 0..12 {
                for y in 0..2 {
                    for z in 0..12 {
                        let p = c.frames[0]
                            .world([x, y, z].map(|a| Fx::from_ratio(2 * a + 1, 2)))
                            .sub(c.centre);
                        let q = arr(f
                            .position
                            .add(basis[0].scale(p.x))
                            .add(basis[1].scale(p.y))
                            .add(basis[2].scale(p.z)));
                        let query = box_at(q, Fx::from_ratio(1, 4));
                        let occupied = c.cells.contains(&[x as u8, y as u8, z as u8]);
                        assert_eq!(occupied, placed.meets(query));
                        assert_eq!(occupied, settled.meets(query.0, query.1));
                        assert_eq!(
                            occupied,
                            hull(
                                &f,
                                arr(f.position),
                                f.bounds().0,
                                f.bounds().1,
                                |p, a, b| { intersects(query, shift((a, b), (p, p))) }
                            )
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn captured_turn_and_tumble_keep_the_two_contact_layers_separate() {
        for keep in [None, Some(0), Some(1)] {
            let mut f = panel();
            let original = f.chunk.take().unwrap();
            let lower = original.frames[0];
            // Upper ring points along Z now and is entirely to the left
            // of the lower one. Checking both as frame 0 gives a false hit.
            let upper = Frame {
                x: IDENTITY[2],
                z: IDENTITY[0].scale(Fx::ONE.neg()),
                ..lower
            };
            let cells: Vec<_> = original
                .cells
                .into_iter()
                .filter(|c| keep.is_none_or(|y| c[1] == y))
                .collect();
            let mut shape = Shape::default();
            for &cell in &cells {
                shape.add(cell, 1);
            }
            let mut chunk = Chunk::new(0, 0, cells.clone(), [lower, upper], shape).with_turret_y(1);
            let hash = chunk.hash();
            chunk.enable_cell_contacts(true);
            assert!(chunk.contacts.is_some());
            assert_eq!(chunk.hash(), hash);
            assert_eq!(chunk.cells, cells);
            f.position = chunk.centre;
            f.count = cells.len() as u32;
            f.chunk = Some(Box::new(chunk));
            for turn in [IDENTITY, [IDENTITY[1], IDENTITY[2], IDENTITY[0]]] {
                f.basis = turn;
                let tree = Placed::new(&f, f.position).unwrap();
                let point = |coords: [i32; 3]| {
                    let [x, y, z] = coords.map(Fx::from_int);
                    let d = V3::new(x, y, z).sub(f.position);
                    arr(f
                        .position
                        .add(turn[0].scale(d.x))
                        .add(turn[1].scale(d.y))
                        .add(turn[2].scale(d.z)))
                };
                let hit = |coords| tree.meets(box_at(point(coords), Fx::from_ratio(1, 4)));
                assert_eq!(hit([41, 19, 51]), keep != Some(1));
                assert_eq!(hit([29, 21, 41]), keep != Some(0));
                assert!(!hit([41, 21, 51]) && !hit([29, 19, 41]));
            }
            f.basis = IDENTITY;
            let piece = SettledShape::new(&f);
            let down = [Fx::ZERO, Fx::from_ratio(-1, 2), Fx::ZERO];
            let query = shift(f.bounds(), (arr(f.position), arr(f.position)));
            let swept = shift(query, (down, [Fx::ZERO; 3]));
            let lands = |z| {
                pair(
                    Some(&piece),
                    Some((down, [Fx::ZERO; 3])),
                    None,
                    swept,
                    box_at([29, 19, z].map(Fx::from_int), Fx::ONE),
                    Some(query.0[1]),
                )
            };
            assert_eq!(lands(41), keep != Some(0));
            assert!(!lands(51));
        }
    }

    #[test]
    fn empty_frame_cannot_rest_on_a_post_through_its_window() {
        let f = panel();
        let piece = SettledShape::new(&f);
        let down = [Fx::ZERO, Fx::from_ratio(-1, 2), Fx::ZERO];
        let query = shift(f.bounds(), (arr(f.position), arr(f.position)));
        let swept = shift(query, (down, [Fx::ZERO; 3]));
        let post = |x| box_at([x, Fx::from_int(17), Fx::from_int(52)], Fx::ONE);
        let hit = |x| {
            pair(
                Some(&piece),
                Some((down, [Fx::ZERO; 3])),
                None,
                swept,
                post(x),
                Some(query.0[1]),
            )
        };
        assert!(!hit(Fx::from_int(52)));
        assert!(hit(Fx::from_int(41)));
        let mut other = f.clone();
        other.position.y = other.position.y.sub(Fx::from_int(4));
        let base = SettledShape::new(&other);
        assert!(pair(
            Some(&piece),
            Some((down, [Fx::ZERO; 3])),
            Some(&base),
            swept,
            shift(other.bounds(), (arr(other.position), arr(other.position))),
            Some(query.0[1])
        ));
        // Existing penetrations cannot hold two pieces suspended.
        assert!(!pair(
            Some(&piece),
            Some((down, [Fx::ZERO; 3])),
            Some(&piece),
            swept,
            query,
            Some(query.0[1])
        ));
    }
}
