//! Cell contacts for a rigid Studio section. The fragment box is still the
//! broad phase. Its empty corners, windows and wheel wells are never feet.
//! The immutable tree is derived from existing local cells, including on load.
//! It owns no simulation state and the original cell order stays unchanged.
use super::{arr, Fragment, SettledShape, V3};
use fx::Fx;
use modding::tuning::SectionPush;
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

#[inline]
pub(super) fn min_push_mass_g(sp: &SectionPush) -> u64 {
    u64::from(sp.min_mass_kg).saturating_mul(1000)
}

#[inline]
pub(super) fn min_push_speed_sq(sp: &SectionPush) -> Fx {
    let v = Fx::from_ratio(sp.min_speed_1024 as i32, 1024);
    v.mul(v)
}

#[inline]
pub(super) fn flight_reserve(max_flying: usize, sp: &SectionPush) -> usize {
    let div = (sp.flight_reserve_div as usize).max(1);
    (max_flying / div).min(sp.flight_reserve_max as usize)
}

pub(super) struct SweepMotion {
    pub step_vel: V3,
    pub sweep_bounds: Bounds,
    pub sub_delta: Bounds,
    pub sweep_vel: Point,
}

/// Predict the exact substep sweep envelope matching `advance_fragment_with_queries`.
pub(super) fn sweep_motion(
    velocity: V3,
    gravity: Fx,
    drag: Fx,
    max_speed: Fx,
    sp: &SectionPush,
) -> Option<SweepMotion> {
    let min_sq = min_push_speed_sq(sp);
    if velocity.len_sq() < min_sq {
        return None;
    }
    let mut step_vel = velocity;
    step_vel.y = step_vel.y.sub(gravity);
    step_vel = step_vel.scale(drag);
    let sq = step_vel.len_sq();
    if sq > max_speed.mul(max_speed) {
        step_vel = step_vel.scale(max_speed.div(sq.sqrt()));
    }
    if step_vel.len_sq() < min_sq {
        return None;
    }
    let v = arr(step_vel);
    let steps = v
        .iter()
        .map(|c| c.abs().mul(Fx::from_int(2)).to_int_trunc() as usize + 1)
        .max()
        .unwrap();
    let delta = arr(step_vel.scale(Fx::from_ratio(1, steps as i32)));
    let total = [0, 1, 2].map(|a| delta[a].mul(Fx::from_int(steps as i32)));
    let sweep_vel = [0, 1, 2].map(|a| delta[a].mul(Fx::from_int((steps - 1) as i32)));
    let sweep_bounds = (
        [0, 1, 2].map(|a| total[a].min(Fx::ZERO)),
        [0, 1, 2].map(|a| total[a].max(Fx::ZERO)),
    );
    let sub_delta = (
        [0, 1, 2].map(|a| delta[a].min(Fx::ZERO)),
        [0, 1, 2].map(|a| delta[a].max(Fx::ZERO)),
    );
    Some(SweepMotion {
        step_vel,
        sweep_bounds,
        sub_delta,
        sweep_vel,
    })
}

/// Exact integer swept-box intersection for `a` moving by `vel` (`t in [0, 1]`)
/// against stationary box `b` (strict overlap matching `intersects`).
fn swept_intersects(a: Bounds, b: Bounds, vel: Point) -> bool {
    let (mut t_lo_n, mut t_lo_d, mut t_lo_open) = (0i128, 1i128, false);
    let (mut t_hi_n, mut t_hi_d, mut t_hi_open) = (1i128, 1i128, false);
    for k in 0..3 {
        let mut v = i128::from(vel[k].raw());
        let mut gap_lo = i128::from(b.0[k].raw()) - i128::from(a.1[k].raw());
        let mut gap_hi = i128::from(b.1[k].raw()) - i128::from(a.0[k].raw());
        if v == 0 {
            if !(gap_lo < 0 && gap_hi > 0) {
                return false;
            }
            continue;
        }
        if v < 0 {
            v = -v;
            let (old_lo, old_hi) = (gap_lo, gap_hi);
            gap_lo = -old_hi;
            gap_hi = -old_lo;
        }
        if gap_hi <= 0 || gap_lo >= v {
            return false;
        }
        if v >= (1i128 << 60) {
            continue;
        }
        if gap_lo > 0 {
            let (lhs, rhs) = (gap_lo * t_lo_d, t_lo_n * v);
            if lhs > rhs || (lhs == rhs && !t_lo_open) {
                (t_lo_n, t_lo_d, t_lo_open) = (gap_lo, v, true);
            }
        }
        if gap_hi < v {
            let (lhs, rhs) = (gap_hi * t_hi_d, t_hi_n * v);
            if lhs < rhs || (lhs == rhs && !t_hi_open) {
                (t_hi_n, t_hi_d, t_hi_open) = (gap_hi, v, true);
            }
        }
        let (lhs, rhs) = (t_lo_n * t_hi_d, t_hi_n * t_lo_d);
        if lhs > rhs || (lhs == rhs && (t_lo_open || t_hi_open)) {
            return false;
        }
    }
    true
}

fn swept_box_hits(
    probe_sub: Bounds,
    target: Bounds,
    sweep_vel: Point,
    allow_axis_escape: bool,
) -> bool {
    if swept_intersects(probe_sub, target, sweep_vel) {
        return true;
    }
    if allow_axis_escape
        && sweep_vel[1] != Fx::ZERO
        && (sweep_vel[0] != Fx::ZERO || sweep_vel[2] != Fx::ZERO)
    {
        return swept_intersects(probe_sub, target, [Fx::ZERO, sweep_vel[1], Fx::ZERO])
            || swept_intersects(probe_sub, target, [sweep_vel[0], Fx::ZERO, sweep_vel[2]]);
    }
    false
}

pub(super) fn sweep_meets_chip(
    tree: &Placed,
    sweep_bounds: Bounds,
    sub_delta: Bounds,
    sweep_vel: Point,
    allow_axis_escape: bool,
    obstacle: Option<&SettledShape>,
    fixed: Bounds,
) -> bool {
    let hit_target = |probe_sub: Bounds| -> bool {
        if !swept_box_hits(probe_sub, fixed, sweep_vel, allow_axis_escape) {
            return false;
        }
        let Some(q) = obstacle else {
            return true;
        };
        if q.section.is_some() {
            return false;
        }
        q.any_small_cell(([Fx::ZERO; 3], [Fx::ZERO; 3]), |bb| {
            swept_box_hits(probe_sub, bb, sweep_vel, allow_axis_escape)
        })
    };
    tree.any(
        |node_bb| {
            intersects(shift(node_bb, sweep_bounds), fixed)
                && swept_box_hits(shift(node_bb, sub_delta), fixed, sweep_vel, allow_axis_escape)
        },
        |cell_bb| {
            intersects(shift(cell_bb, sweep_bounds), fixed)
                && hit_target(shift(cell_bb, sub_delta))
        },
    )
}

pub(super) fn chip_push_velocity(
    mover_pos: V3,
    mover_vel: V3,
    chip_pos: V3,
    chip_id: u64,
    max_speed: Fx,
    sp: &SectionPush,
) -> V3 {
    let speed = mover_vel.len_sq().sqrt();
    let sep = chip_pos.sub(mover_pos);
    let sep_sq = sep.len_sq();
    let out_speed = speed.mul(Fx::from_ratio(sp.scatter_permille as i32, 1000));
    let scatter = if sep_sq > Fx::ZERO {
        sep.scale(out_speed.div(sep_sq.sqrt()))
    } else {
        let sx = if chip_id & 1 == 0 { Fx::ONE } else { Fx::ONE.neg() };
        let sz = if chip_id & 2 == 0 { Fx::ONE } else { Fx::ONE.neg() };
        V3::new(sx, Fx::ZERO, sz).scale(out_speed.mul(Fx::from_ratio(7, 10)))
    };
    let lift = speed.mul(Fx::from_ratio(sp.lift_permille as i32, 1000));
    let mut out = if mover_vel.y < Fx::ZERO {
        let h_sep = V3::new(sep.x, Fx::ZERO, sep.z);
        let h_sq = h_sep.len_sq();
        let splash_speed = speed.mul(Fx::from_ratio(sp.splash_permille as i32, 1000));
        let splash = if h_sq > Fx::ZERO {
            h_sep.scale(splash_speed.div(h_sq.sqrt()))
        } else if sp.scatter_permille > 0 {
            scatter.scale(Fx::from_ratio(
                sp.splash_permille as i32,
                sp.scatter_permille as i32,
            ))
        } else {
            V3::ZERO
        };
        V3::new(
            mover_vel.x.add(splash.x),
            lift,
            mover_vel.z.add(splash.z),
        )
    } else {
        let carry = Fx::from_ratio(sp.carry_permille as i32, 1000);
        let base = mover_vel.scale(carry).add(scatter);
        V3::new(base.x, base.y.max(lift), base.z)
    };
    let cap = max_speed.min(speed.mul(Fx::from_ratio(sp.speed_cap_permille as i32, 1000)));
    let out_sq = out.len_sq();
    if out_sq > cap.mul(cap) && out_sq > Fx::ZERO {
        out = out.scale(cap.div(out_sq.sqrt()));
    }
    out
}

pub(super) struct SectionEnergyBudget {
    mass_shift: u32,
    e_init: u128,
    e_rem: u128,
    e_min: u128,
    max_woken_mass_g: u64,
    woken_mass_g: u64,
    mass_ratio: u64,
    energy_cost_pct: u32,
}

impl SectionEnergyBudget {
    pub(super) fn new(mover_mass_g: u64, mover_vel: V3, sp: &SectionPush) -> Option<Self> {
        let v_sq_raw = mover_vel.len_sq().raw();
        let min_sq_raw = min_push_speed_sq(sp).raw();
        if mover_mass_g < min_push_mass_g(sp) || v_sq_raw < min_sq_raw || sp.mass_ratio == 0 {
            return None;
        }
        let mass_shift = (64 - mover_mass_g.leading_zeros()).saturating_sub(40);
        let mass_scaled = u128::from(mover_mass_g >> mass_shift).max(1);
        let e_init = mass_scaled.checked_mul(v_sq_raw as u128)?;
        let e_min = mass_scaled.checked_mul(min_sq_raw as u128)?;
        let max_woken_mass_g =
            ((u128::from(mover_mass_g) * u128::from(sp.max_woken_mass_pct)) / 100) as u64;
        (e_init > e_min && max_woken_mass_g > 0).then_some(Self {
            mass_shift,
            e_init,
            e_rem: e_init,
            e_min,
            max_woken_mass_g,
            woken_mass_g: 0,
            mass_ratio: u64::from(sp.mass_ratio),
            energy_cost_pct: sp.energy_cost_pct.max(100),
        })
    }

    pub(super) fn can_push_mass(&self, mover_mass_g: u64, chip_mass_g: u64) -> bool {
        chip_mass_g > 0
            && chip_mass_g.saturating_mul(self.mass_ratio) <= mover_mass_g
            && self.woken_mass_g.saturating_add(chip_mass_g) <= self.max_woken_mass_g
    }

    /// Pay `energy_cost_pct`% of chip KE from the mover's energy budget; returns false if insufficient.
    pub(super) fn try_pay(&mut self, chip_mass_g: u64, chip_vel: V3) -> bool {
        let chip_sq_raw = chip_vel.len_sq().raw();
        if chip_sq_raw <= 0 {
            return false;
        }
        let chip_m = u128::from(chip_mass_g >> self.mass_shift).max(1);
        let Some(ke) = chip_m.checked_mul(chip_sq_raw as u128) else {
            return false;
        };
        let cost = (ke.saturating_mul(u128::from(self.energy_cost_pct)) / 100).saturating_add(1);
        if self.e_rem.saturating_sub(self.e_min) < cost {
            return false;
        }
        self.e_rem -= cost;
        self.woken_mass_g = self.woken_mass_g.saturating_add(chip_mass_g);
        true
    }

    pub(super) fn remaining_speed_scale(&self) -> Fx {
        if self.e_rem >= self.e_init {
            return Fx::ONE;
        }
        const DEN: i32 = 1 << 20;
        let shift = (128 - self.e_init.leading_zeros()).saturating_sub(100);
        let rem = self.e_rem >> shift;
        let init = (self.e_init >> shift).max(1);
        let num = ((rem.saturating_mul(DEN as u128)) / init) as i32;
        Fx::from_ratio(num.clamp(0, DEN - 1), DEN).sqrt()
    }
}

/// Keep the smallest `max_cands` unique `(chip_id, frag_idx, slot)` candidates
/// regardless of slot iteration order, guaranteeing snapshot/replay parity.
pub(super) fn insert_bounded_candidate(
    out: &mut Vec<(u64, u32, u32)>,
    max_cands: usize,
    max_kept: &mut Option<(u64, u32)>,
    cand: (u64, u32, u32),
) {
    if max_cands == 0 {
        return;
    }
    let key = (cand.0, cand.1);
    if out.len() == max_cands && max_kept.is_some_and(|mk| key >= mk) {
        return;
    }
    if out.iter().any(|&(_, idx, _)| idx == cand.1) {
        return;
    }
    if out.len() < max_cands {
        out.push(cand);
        if out.len() == max_cands {
            out.sort_unstable_by_key(|&(id, idx, _)| (id, idx));
            *max_kept = out.last().map(|&(id, idx, _)| (id, idx));
        }
    } else {
        let pos = out.partition_point(|&(id, idx, _)| (id, idx) < key);
        if pos < max_cands {
            out.pop();
            out.insert(pos, cand);
            *max_kept = out.last().map(|&(id, idx, _)| (id, idx));
        }
    }
}

#[cfg(test)]
mod section_push_tests {
    use super::*;

    fn unit_placed(cells: &[Cell]) -> Placed {
        let layer = Layer {
            origin: V3::new(Fx::from_ratio(1, 2), Fx::from_ratio(1, 2), Fx::from_ratio(1, 2)),
            axes: [
                V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO),
                V3::new(Fx::ZERO, Fx::ONE, Fx::ZERO),
                V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE),
            ],
            radius: [Fx::from_ratio(499, 1000); 3],
        };
        Placed {
            grid: Arc::new(Grid::build(cells, 0)),
            layers: [Some(layer), None],
        }
    }

    fn box3(a: [i32; 3], b: [i32; 3], den: i32) -> Bounds {
        (a.map(|v| Fx::from_ratio(v, den)), b.map(|v| Fx::from_ratio(v, den)))
    }

    #[test]
    fn sweep_respects_hollow_well_diagonal_miss_and_embedded_escape() {
        let sp = SectionPush::default();
        assert_eq!(min_push_speed_sq(&sp), Fx::from_ratio(1, 1024));
        let ring = unit_placed(&[
            [0, 0, 0], [1, 0, 0], [2, 0, 0], [0, 0, 1],
            [2, 0, 1], [0, 0, 2], [1, 0, 2], [2, 0, 2],
        ]);
        let up = sweep_motion(V3::new(Fx::ZERO, Fx::from_int(2), Fx::ZERO), Fx::ZERO, Fx::ONE, Fx::from_int(8), &sp).unwrap();
        assert!(!sweep_meets_chip(&ring, up.sweep_bounds, up.sub_delta, up.sweep_vel, false, None, box3([11, 1, 11], [19, 9, 19], 10)));
        assert!(sweep_meets_chip(&ring, up.sweep_bounds, up.sub_delta, up.sweep_vel, false, None, box3([1, 15, 1], [9, 20, 9], 10)));

        let diag = sweep_motion(V3::new(Fx::from_int(4), Fx::from_int(4), Fx::ZERO), Fx::ZERO, Fx::ONE, Fx::from_int(8), &sp).unwrap();
        assert!(!sweep_meets_chip(&ring, diag.sweep_bounds, diag.sub_delta, diag.sweep_vel, false, None, box3([52, 1, 1], [58, 9, 9], 10)));

        let wheel = unit_placed(&[[0, 0, 0]]);
        let launch = sweep_motion(V3::new(Fx::ONE, Fx::from_int(2), Fx::from_int(4)), Fx::ZERO, Fx::ONE, Fx::from_int(8), &sp).unwrap();
        let top_chip = box3([1, 21, 1], [9, 25, 9], 10);
        assert!(!sweep_meets_chip(&wheel, launch.sweep_bounds, launch.sub_delta, launch.sweep_vel, false, None, top_chip));
        assert!(sweep_meets_chip(&wheel, launch.sweep_bounds, launch.sub_delta, launch.sweep_vel, true, None, top_chip));
    }

    #[test]
    fn energy_budget_conserves_ke_and_rejects_slow_or_heavy_targets() {
        let sp = SectionPush::default();
        let slow = V3::new(Fx::ZERO, Fx::from_ratio(-1, 100), Fx::ZERO);
        assert!(sweep_motion(slow, Fx::ZERO, Fx::ONE, Fx::from_int(8), &sp).is_none());
        assert!(SectionEnergyBudget::new(93_000_000, slow, &sp).is_none());

        let mass_g = 28_511_200u64;
        let vel = V3::new(Fx::from_ratio(137, 100), Fx::from_ratio(257, 100), Fx::from_ratio(436, 100));
        let mut budget = SectionEnergyBudget::new(mass_g, vel, &sp).unwrap();
        assert!(!budget.can_push_mass(mass_g, 2_000_000));

        let mut chip_ke = 0u128;
        for k in 0..5u64 {
            let v_chip = chip_push_velocity(V3::ZERO, vel, V3::new(Fx::ONE, Fx::ONE, Fx::ZERO), k, Fx::from_int(8), &sp);
            assert!(budget.can_push_mass(mass_g, 62_800));
            assert!(budget.try_pay(62_800, v_chip));
            chip_ke += 62_800u128 * (v_chip.len_sq().raw() as u128);
        }
        let scale = budget.remaining_speed_scale();
        assert!(scale < Fx::ONE);
        let after_ke = u128::from(mass_g) * (vel.scale(scale).len_sq().raw() as u128);
        let before_ke = u128::from(mass_g) * (vel.len_sq().raw() as u128);
        assert!(after_ke + chip_ke < before_ke);

        let mut cap_budget = SectionEnergyBudget::new(mass_g, vel, &sp).unwrap();
        let mut pushed = 0usize;
        for _ in 0..8 {
            if cap_budget.can_push_mass(mass_g, 1_500_000) && cap_budget.try_pay(1_500_000, vel) {
                pushed += 1;
            }
        }
        assert_eq!(pushed, 4);
    }

    #[test]
    fn flight_reserve_and_bounded_candidates_are_order_invariant() {
        let sp = SectionPush::default();
        let max_cands = sp.max_candidates as usize;
        assert_eq!(flight_reserve(512, &sp), 16);
        assert_eq!(flight_reserve(32, &sp), 2);
        assert_eq!(flight_reserve(16, &sp), 1);
        assert_eq!(flight_reserve(8, &sp), 0);

        let mut items: Vec<(u64, u32, u32)> = (0..96u64).map(|id| (id, id as u32, (id * 7) as u32)).collect();
        items.push((3, 3, 21));
        items.push((40, 40, 280));
        let collect = |seq: &[(u64, u32, u32)]| {
            let mut out = Vec::new();
            let mut max_kept = None;
            for &c in seq {
                insert_bounded_candidate(&mut out, max_cands, &mut max_kept, c);
            }
            if out.len() < max_cands {
                out.sort_unstable_by_key(|&(id, idx, _)| (id, idx));
            }
            out
        };
        let fwd = collect(&items);
        let rev_in: Vec<_> = items.iter().copied().rev().collect();
        let mut mix_in = items.clone();
        mix_in.sort_unstable_by_key(|&(id, _, _)| id.wrapping_mul(37) % 97);
        assert_eq!(fwd.len(), max_cands);
        assert_eq!(fwd, collect(&rev_in));
        assert_eq!(fwd, collect(&mix_in));
        assert_eq!(fwd.first().unwrap().0, 0);
        assert_eq!(fwd.last().unwrap().0, 63);
    }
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
