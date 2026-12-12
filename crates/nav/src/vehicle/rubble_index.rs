//! Derived rectangle bounds over the canonical sorted column slice.
//! No physical state, query approximation or ordering enters this tree.
use super::Rubble;

const LEAF: usize = 32;
pub(super) const MIN_COLUMNS: usize = 512;

// One bit per 16x16 square, folded every 8192 units in both axes.
// Collisions only send more queries to the exact tree. This stays 32 KiB
// even on a sparse map spanning the entire signed coordinate range.
const SIDE: usize = 512;
const STRIDE: usize = SIDE / 64;

#[derive(Clone, Debug, Default)]
pub(super) struct Index {
    nodes: Vec<Node>,
    occupied: Vec<u64>,
}

#[derive(Clone, Debug, Default)]
struct Node {
    lo: [i32; 2],
    hi: [i32; 2],
    top: u16,
    start: usize,
    end: usize,
    children: Option<[usize; 2]>,
}
impl Node {
    fn outside(&self, lo: [i32; 2], hi: [i32; 2]) -> bool {
        (0..2).any(|a| self.hi[a] < lo[a] || self.lo[a] > hi[a])
    }
    fn inside(&self, lo: [i32; 2], hi: [i32; 2]) -> bool {
        (0..2).all(|a| self.lo[a] >= lo[a] && self.hi[a] <= hi[a])
    }
}
impl Index {
    pub(super) fn rebuild(&mut self, columns: &[([i32; 2], u16)]) {
        self.nodes.clear();
        self.occupied.clear();
        if columns.len() > MIN_COLUMNS {
            let leaves = columns.len().div_ceil(LEAF).next_power_of_two();
            self.nodes.reserve(2 * leaves - 1);
            self.build(columns, 0, columns.len());
            // Dense heaps have few empty squares. Avoid both the extra pass
            // and the bitmap when the average reaches 16 columns per square.
            let root = &self.nodes[0];
            let [w, h] = [0, 1].map(|a| u128::from(root.hi[a].abs_diff(root.lo[a])) + 1);
            if w * h > 16 * columns.len() as u128 {
                self.occupied.resize(SIDE * STRIDE, 0);
                for &(at, _) in columns {
                    let [x, z] = at.map(|v| v >> 4);
                    self.occupied[Self::word(x, z)] |= 1 << (x & 63);
                }
            }
        }
    }
    #[inline]
    fn word(x: i32, z: i32) -> usize {
        (z as usize % SIDE) * STRIDE + (x as usize % SIDE) / 64
    }
    #[inline]
    pub(super) fn may_contain(&self, [x, z]: [i32; 2]) -> bool {
        let (x, z) = (x >> 4, z >> 4);
        self.occupied.is_empty() || self.occupied[Self::word(x, z)] & (1 << (x & 63)) != 0
    }
    fn may_touch(&self, lo: [i32; 2], hi: [i32; 2]) -> bool {
        let [x0, z0] = lo.map(|v| v >> 4);
        let [x1, z1] = hi.map(|v| v >> 4);
        // Bound the prefilter cost for long routes and map-wide queries.
        if self.occupied.is_empty() || x1 - x0 >= 64 || z1 - z0 >= 32 {
            return true;
        }
        let left = u64::MAX << (x0 & 63);
        let right = u64::MAX >> (63 - (x1 & 63));
        if x0 >> 6 == x1 >> 6 {
            let mask = left & right;
            (z0..=z1).any(|z| self.occupied[Self::word(x0, z)] & mask != 0)
        } else {
            (z0..=z1).any(|z| {
                self.occupied[Self::word(x0, z)] & left != 0
                    || self.occupied[Self::word(x1, z)] & right != 0
            })
        }
    }
    fn build(&mut self, columns: &[([i32; 2], u16)], start: usize, end: usize) -> usize {
        let index = self.nodes.len();
        self.nodes.push(Node::default());
        let mut node = Node {
            lo: [i32::MAX; 2],
            hi: [i32::MIN; 2],
            start,
            end,
            ..Node::default()
        };
        if end - start <= LEAF {
            for &(at, top) in &columns[start..end] {
                node.lo = [node.lo[0].min(at[0]), node.lo[1].min(at[1])];
                node.hi = [node.hi[0].max(at[0]), node.hi[1].max(at[1])];
                node.top = node.top.max(top);
            }
        } else {
            let middle = start + (end - start) / 2;
            let left = self.build(columns, start, middle);
            let right = self.build(columns, middle, end);
            for a in 0..2 {
                node.lo[a] = self.nodes[left].lo[a].min(self.nodes[right].lo[a]);
                node.hi[a] = self.nodes[left].hi[a].max(self.nodes[right].hi[a]);
            }
            node.top = self.nodes[left].top.max(self.nodes[right].top);
            node.children = Some([left, right]);
        }
        self.nodes[index] = node;
        index
    }
    pub(super) fn upper(
        &self,
        columns: &[([i32; 2], u16)],
        lo: [i32; 2],
        hi: [i32; 2],
        examined: &mut impl FnMut(),
    ) -> u16 {
        let mut upper = 0;
        if self.may_touch(lo, hi) {
            self.upper_node(0, columns, lo, hi, &mut upper, examined);
        }
        upper
    }
    fn upper_node(
        &self,
        index: usize,
        columns: &[([i32; 2], u16)],
        lo: [i32; 2],
        hi: [i32; 2],
        upper: &mut u16,
        examined: &mut impl FnMut(),
    ) {
        let node = &self.nodes[index];
        if node.top <= *upper || node.outside(lo, hi) {
            return;
        }
        if node.inside(lo, hi) {
            *upper = node.top;
        } else if let Some([left, right]) = node.children {
            self.upper_node(left, columns, lo, hi, upper, examined);
            self.upper_node(right, columns, lo, hi, upper, examined);
        } else {
            for &(at, top) in &columns[node.start..node.end] {
                examined();
                if (0..2).all(|a| at[a] >= lo[a] && at[a] <= hi[a]) {
                    *upper = (*upper).max(top);
                }
            }
        }
    }
    pub(super) fn touches(&self, columns: &[([i32; 2], u16)], lo: [i32; 2], hi: [i32; 2]) -> bool {
        self.may_touch(lo, hi) && self.touches_node(0, columns, lo, hi)
    }
    fn touches_node(
        &self,
        index: usize,
        columns: &[([i32; 2], u16)],
        lo: [i32; 2],
        hi: [i32; 2],
    ) -> bool {
        let node = &self.nodes[index];
        if node.outside(lo, hi) {
            false
        } else if node.inside(lo, hi) {
            true
        } else if let Some([left, right]) = node.children {
            self.touches_node(left, columns, lo, hi) || self.touches_node(right, columns, lo, hi)
        } else {
            columns[node.start..node.end]
                .iter()
                .any(|(at, _)| (0..2).all(|a| at[a] >= lo[a] && at[a] <= hi[a]))
        }
    }
}

impl PartialEq for Rubble {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Rubble {}
