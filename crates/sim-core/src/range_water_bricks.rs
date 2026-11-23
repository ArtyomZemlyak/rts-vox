//! Sparse `8x8x8` brick storage for `Water` (`MESH_SIDE = 8`).
//! Keeps `wet`, `falling`, and `thermal_remainder` sparse outside the brick
//! array while turning cell queries and render-chunk revisioning into `O(1)`.
use super::{key, Pos, MESH_SIDE};
use fx::lookup::Lookup;
use std::collections::BTreeMap;

pub(super) const BRICK_SIDE: u32 = MESH_SIDE;
pub(super) const BRICK_CELLS: usize = (BRICK_SIDE * BRICK_SIDE * BRICK_SIDE) as usize;
/// Hard ceiling on live `8x8x8` bricks (matches stock `max_cells = 262_144`
/// so any valid legacy sparse water field remains representable and loadable).
pub(super) const MAX_BRICKS: usize = 262_144;

type BrickLookup = Lookup<[u32; 3], u32>;

#[inline]
pub(super) fn brick_key(p: Pos) -> [u32; 3] {
    [p[0] >> 3, p[2] >> 3, p[1] >> 3]
}
#[inline]
fn local_index(p: Pos) -> usize {
    (((p[0] & 7) << 6) | ((p[2] & 7) << 3) | (p[1] & 7)) as usize
}
#[inline]
fn brick_order_key(p: Pos) -> ([u32; 3], u16) {
    (brick_key(p), local_index(p) as u16)
}
#[inline]
fn world_from_brick_local(bk: [u32; 3], idx: usize) -> Pos {
    let lx = (idx >> 6) as u32;
    let lz = ((idx >> 3) & 7) as u32;
    let ly = (idx & 7) as u32;
    [(bk[0] << 3) | lx, (bk[2] << 3) | ly, (bk[1] << 3) | lz]
}

pub(super) struct WaterBrick {
    /// Indexed by `(lx << 6) | (lz << 3) | ly` (matches `[x, z, y]` column layout).
    pub(super) cells: [u32; BRICK_CELLS],
    pub(super) non_empty: u16,
    pub(super) revision: u64,
    /// Exact per-brick occupied bounds `[x, y, z]` (`0..=7`), maintained in O(1).
    min: [u8; 3],
    max: [u8; 3],
    x_counts: [u8; 8],
    y_counts: [u8; 8],
    z_counts: [u8; 8],
}
impl WaterBrick {
    fn new(revision: u64) -> Self {
        Self {
            cells: [0; BRICK_CELLS],
            non_empty: 0,
            revision,
            min: [7, 7, 7],
            max: [0, 0, 0],
            x_counts: [0; 8],
            y_counts: [0; 8],
            z_counts: [0; 8],
        }
    }
    #[inline]
    pub(super) fn bounds(&self) -> ([u8; 3], [u8; 3]) {
        (self.min, self.max)
    }
    #[inline]
    fn record_add(&mut self, lx: u8, ly: u8, lz: u8) {
        self.x_counts[usize::from(lx)] += 1;
        self.y_counts[usize::from(ly)] += 1;
        self.z_counts[usize::from(lz)] += 1;
        self.min[0] = self.min[0].min(lx);
        self.max[0] = self.max[0].max(lx);
        self.min[1] = self.min[1].min(ly);
        self.max[1] = self.max[1].max(ly);
        self.min[2] = self.min[2].min(lz);
        self.max[2] = self.max[2].max(lz);
    }
    #[inline]
    fn record_remove(&mut self, lx: u8, ly: u8, lz: u8) {
        let tighten = |counts: &mut [u8; 8], coord: u8, lo: &mut u8, hi: &mut u8| {
            counts[usize::from(coord)] -= 1;
            if counts[usize::from(coord)] == 0 {
                if coord == *lo {
                    while *lo < 7 && counts[usize::from(*lo)] == 0 {
                        *lo += 1;
                    }
                }
                if coord == *hi {
                    while *hi > 0 && counts[usize::from(*hi)] == 0 {
                        *hi -= 1;
                    }
                }
            }
        };
        tighten(&mut self.x_counts, lx, &mut self.min[0], &mut self.max[0]);
        tighten(&mut self.y_counts, ly, &mut self.min[1], &mut self.max[1]);
        tighten(&mut self.z_counts, lz, &mut self.min[2], &mut self.max[2]);
    }
    #[inline]
    pub(super) fn total_units(&self) -> u64 {
        let (lo, hi) = self.bounds();
        let mut sum = 0u64;
        for lx in lo[0]..=hi[0] {
            let x_off = usize::from(lx) << 6;
            for lz in lo[2]..=hi[2] {
                let col = x_off | (usize::from(lz) << 3);
                for ly in lo[1]..=hi[1] {
                    sum += u64::from(self.cells[col | usize::from(ly)]);
                }
            }
        }
        sum
    }
}

/// Sparse `8x8x8` water volume grid with `O(1)` cell lookup, deterministic
/// `[x, z, y]` export order, and integrated per-chunk render revisions.
pub(super) struct WaterGrid {
    bricks: Vec<Option<Box<WaterBrick>>>,
    free: Vec<u32>,
    lookup: BrickLookup,
    /// Deterministic brick ordering keyed by `[bx, bz, by]`.
    order: BTreeMap<[u32; 3], u32>,
    total_cells: usize,
}
impl WaterGrid {
    pub(super) fn new() -> Self {
        Self {
            bricks: Vec::new(),
            free: Vec::new(),
            lookup: BrickLookup::default(),
            order: BTreeMap::new(),
            total_cells: 0,
        }
    }
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.total_cells == 0
    }
    #[inline]
    pub(super) fn len(&self) -> usize {
        self.total_cells
    }
    #[inline]
    pub(super) fn brick_count(&self) -> usize {
        self.order.len()
    }
    #[inline]
    pub(super) fn can_insert(&self, p: Pos, max_bricks: usize) -> bool {
        self.lookup.contains_key(&brick_key(p)) || self.order.len() < max_bricks
    }
    /// Whether moving a single live cell `from -> to` stays within `max_bricks`
    /// (true if `to`'s brick exists, headroom remains, or vacating `from` frees
    /// its brick because `non_empty == 1`).
    #[inline]
    pub(super) fn can_move_cell(&self, from: Pos, to: Pos, max_bricks: usize) -> bool {
        if self.can_insert(to, max_bricks) {
            return true;
        }
        self.get_brick(brick_key(from))
            .is_some_and(|b| b.non_empty == 1)
    }
    #[inline]
    pub(super) fn get(&self, p: Pos) -> u32 {
        let Some(&slot) = self.lookup.get(&brick_key(p)) else {
            return 0;
        };
        let brick = self.bricks[slot as usize]
            .as_deref()
            .expect("live water brick");
        brick.cells[local_index(p)]
    }
    /// Set cell `p` to `amount`, updating brick occupancy, occupied bounds, and
    /// render chunk revisions in `O(1)`. Returns `(old_amount, visible_changed)`.
    pub(super) fn set(
        &mut self,
        p: Pos,
        amount: u32,
        units_per_voxel: u32,
        revision: &mut u64,
    ) -> u32 {
        let bk = brick_key(p);
        let idx = local_index(p);
        let lx = (p[0] & 7) as u8;
        let ly = (p[1] & 7) as u8;
        let lz = (p[2] & 7) as u8;
        let old = if let Some(&slot) = self.lookup.get(&bk) {
            let brick = self.bricks[slot as usize]
                .as_deref_mut()
                .expect("live water brick");
            let prev = brick.cells[idx];
            if prev == amount {
                return prev;
            }
            brick.cells[idx] = amount;
            if prev == 0 && amount > 0 {
                brick.non_empty += 1;
                self.total_cells += 1;
                brick.record_add(lx, ly, lz);
            } else if prev > 0 && amount == 0 {
                brick.non_empty -= 1;
                self.total_cells -= 1;
                if brick.non_empty == 0 {
                    self.lookup.remove(&bk);
                    self.order.remove(&bk);
                    self.bricks[slot as usize] = None;
                    self.free.push(slot);
                } else {
                    brick.record_remove(lx, ly, lz);
                }
            }
            prev
        } else {
            if amount == 0 {
                return 0;
            }
            let mut brick = Box::new(WaterBrick::new(*revision));
            brick.cells[idx] = amount;
            brick.non_empty = 1;
            brick.record_add(lx, ly, lz);
            let slot = if let Some(s) = self.free.pop() {
                self.bricks[s as usize] = Some(brick);
                s
            } else {
                let s = self.bricks.len() as u32;
                self.bricks.push(Some(brick));
                s
            };
            self.lookup.insert(bk, slot);
            self.order.insert(bk, slot);
            self.total_cells += 1;
            0
        };
        // Compression below the visible surface changes no mesh.
        if old >= units_per_voxel && amount >= units_per_voxel {
            return old;
        }
        *revision = revision.wrapping_add(1);
        let rev = *revision;
        if let Some(&slot) = self.lookup.get(&bk) {
            if let Some(brick) = self.bricks[slot as usize].as_deref_mut() {
                brick.revision = rev;
            }
        }
        // Only cells on a brick boundary can affect a neighbouring chunk's faces.
        if lx == 0 && bk[0] > 0 {
            self.touch_brick([bk[0] - 1, bk[1], bk[2]], rev);
        } else if lx == 7 {
            self.touch_brick([bk[0] + 1, bk[1], bk[2]], rev);
        }
        if ly == 0 && bk[2] > 0 {
            self.touch_brick([bk[0], bk[1], bk[2] - 1], rev);
        } else if ly == 7 {
            self.touch_brick([bk[0], bk[1], bk[2] + 1], rev);
        }
        if lz == 0 && bk[1] > 0 {
            self.touch_brick([bk[0], bk[1] - 1, bk[2]], rev);
        } else if lz == 7 {
            self.touch_brick([bk[0], bk[1] + 1, bk[2]], rev);
        }
        old
    }
    #[inline]
    fn touch_brick(&mut self, bk: [u32; 3], rev: u64) {
        if let Some(&slot) = self.lookup.get(&bk) {
            if let Some(brick) = self.bricks[slot as usize].as_deref_mut() {
                brick.revision = rev;
            }
        }
    }
    pub(super) fn has_in_x_span(&self, lo_x: u32, hi_x: u32) -> bool {
        if self.total_cells == 0 || lo_x > hi_x {
            return false;
        }
        let b_lo = lo_x >> 3;
        let b_hi = hi_x >> 3;
        for (&bk, &slot) in self
            .order
            .range([b_lo, 0, 0]..=[b_hi, u32::MAX, u32::MAX])
        {
            if bk[0] > b_lo && bk[0] < b_hi {
                return true;
            }
            let brick = self.bricks[slot as usize]
                .as_deref()
                .expect("live water brick");
            let (min, max) = brick.bounds();
            let wx0 = (bk[0] << 3) | u32::from(min[0]);
            let wx1 = (bk[0] << 3) | u32::from(max[0]);
            if wx1 >= lo_x && wx0 <= hi_x {
                return true;
            }
        }
        false
    }
    /// Exact 3D AABB water-brick occupancy test (`lo..=hi` inclusive in `[x, y, z]`).
    /// Skips dry obstacles sharing an X-slab with distant rivers or pools in `O(1)`
    /// per brick via maintained `WaterBrick::bounds()`.
    pub(super) fn has_in_box(&self, lo: Pos, hi: Pos) -> bool {
        if self.total_cells == 0 || (0..3).any(|a| lo[a] > hi[a]) {
            return false;
        }
        let bx0 = lo[0] >> 3;
        let bx1 = hi[0] >> 3;
        let by0 = lo[1] >> 3;
        let by1 = hi[1] >> 3;
        let bz0 = lo[2] >> 3;
        let bz1 = hi[2] >> 3;
        if (bx1 - bx0 + 1)
            .saturating_mul(bz1 - bz0 + 1)
            .saturating_mul(by1 - by0 + 1)
            <= 8
        {
            for bx in bx0..=bx1 {
                for bz in bz0..=bz1 {
                    for by in by0..=by1 {
                        let Some(brick) = self.get_brick([bx, bz, by]) else {
                            continue;
                        };
                        let (min, max) = brick.bounds();
                        let w_lo = [
                            (bx << 3) | u32::from(min[0]),
                            (by << 3) | u32::from(min[1]),
                            (bz << 3) | u32::from(min[2]),
                        ];
                        let w_hi = [
                            (bx << 3) | u32::from(max[0]),
                            (by << 3) | u32::from(max[1]),
                            (bz << 3) | u32::from(max[2]),
                        ];
                        if (0..3).all(|a| w_hi[a] >= lo[a] && w_lo[a] <= hi[a]) {
                            return true;
                        }
                    }
                }
            }
            return false;
        }
        for (&bk, &slot) in self
            .order
            .range([bx0, bz0, 0]..=[bx1, bz1, u32::MAX])
        {
            if bk[1] < bz0 || bk[1] > bz1 || bk[2] < by0 || bk[2] > by1 {
                continue;
            }
            let brick = self.bricks[slot as usize]
                .as_deref()
                .expect("live water brick");
            let (min, max) = brick.bounds();
            let w_lo = [
                (bk[0] << 3) | u32::from(min[0]),
                (bk[2] << 3) | u32::from(min[1]),
                (bk[1] << 3) | u32::from(min[2]),
            ];
            let w_hi = [
                (bk[0] << 3) | u32::from(max[0]),
                (bk[2] << 3) | u32::from(max[1]),
                (bk[1] << 3) | u32::from(max[2]),
            ];
            if (0..3).all(|a| w_hi[a] >= lo[a] && w_lo[a] <= hi[a]) {
                return true;
            }
        }
        false
    }
    /// Direct read-only view `(min_xyz, max_xyz, &cells)` of a live `8x8x8` render chunk
    /// `chunk = [cx, cy, cz]` so surface meshing skips empty slices and hash lookups.
    #[inline]
    pub(super) fn chunk_cells(&self, chunk: Pos) -> Option<([u8; 3], [u8; 3], &[u32; BRICK_CELLS])> {
        let brick = self.get_brick([chunk[0], chunk[2], chunk[1]])?;
        let (min, max) = brick.bounds();
        Some((min, max, &brick.cells))
    }
    /// Render chunks `(chunk_pos [cx, cy, cz], revision)` directly from live `8x8x8` bricks.
    pub(super) fn chunks(&self) -> impl Iterator<Item = (Pos, u64)> + '_ {
        self.order.iter().map(|(&bk, &slot)| {
            let brick = self.bricks[slot as usize]
                .as_deref()
                .expect("live water brick");
            ([bk[0], bk[2], bk[1]], brick.revision)
        })
    }
    /// Iterate all occupied bricks in canonical `[bx, bz, by]` order.
    pub(super) fn iter_bricks(&self) -> impl Iterator<Item = ([u32; 3], &WaterBrick)> + '_ {
        self.order.iter().map(|(&bk, &slot)| {
            (
                bk,
                self.bricks[slot as usize]
                    .as_deref()
                    .expect("live water brick"),
            )
        })
    }
    #[inline]
    pub(super) fn get_brick(&self, bk: [u32; 3]) -> Option<&WaterBrick> {
        let &slot = self.lookup.get(&bk)?;
        self.bricks[slot as usize].as_deref()
    }
    /// Fast column range query for thermal/beam evaporation without tree scans.
    /// Callback returns `true` to continue or `false` to stop early.
    pub(super) fn for_each_in_column(
        &self,
        x: u32,
        z: u32,
        y0: u32,
        y1: u32,
        mut f: impl FnMut(Pos, u32) -> bool,
    ) -> bool {
        if self.total_cells == 0 || y0 > y1 {
            return true;
        }
        let bx = x >> 3;
        let bz = z >> 3;
        let lx = (x & 7) as u8;
        let lz = (z & 7) as u8;
        let col_base = (usize::from(lx) << 6) | (usize::from(lz) << 3);
        let by0 = y0 >> 3;
        let by1 = y1 >> 3;
        for by in by0..=by1 {
            let Some(&slot) = self.lookup.get(&[bx, bz, by]) else {
                continue;
            };
            let brick = self.bricks[slot as usize]
                .as_deref()
                .expect("live water brick");
            let (lo, hi) = brick.bounds();
            if lx < lo[0] || lx > hi[0] || lz < lo[2] || lz > hi[2] {
                continue;
            }
            let ly0 = if by == by0 { (y0 & 7) as u8 } else { 0 }.max(lo[1]);
            let ly1 = if by == by1 { (y1 & 7) as u8 } else { 7 }.min(hi[1]);
            if ly0 > ly1 {
                continue;
            }
            let y_base = by << 3;
            for ly in ly0..=ly1 {
                let v = brick.cells[col_base | usize::from(ly)];
                if v > 0 && !f([x, y_base | u32::from(ly), z], v) {
                    return false;
                }
            }
        }
        true
    }
    /// Visit all non-empty cells in strict ascending `[x, z, y]` key order
    /// (matching the legacy `BTreeMap<[x, z, y], u32>` wire format exactly).
    pub(super) fn collect_xzy(&self) -> Vec<(Pos, u32)> {
        let mut out = Vec::with_capacity(self.total_cells);
        if self.total_cells == 0 {
            return out;
        }
        let mut iter = self.order.iter().peekable();
        let mut slab: Vec<([u32; 3], u32)> = Vec::new();
        while let Some(&(&first_bk, _)) = iter.peek() {
            let bx = first_bk[0];
            slab.clear();
            while let Some(&(&bk, &slot)) = iter.peek() {
                if bk[0] != bx {
                    break;
                }
                slab.push((bk, slot));
                iter.next();
            }
            for lx in 0..8u8 {
                let x = (bx << 3) | u32::from(lx);
                let x_off = usize::from(lx) << 6;
                let mut i = 0;
                while i < slab.len() {
                    let bz = slab[i].0[1];
                    let mut j = i + 1;
                    while j < slab.len() && slab[j].0[1] == bz {
                        j += 1;
                    }
                    for lz in 0..8u8 {
                        let z = (bz << 3) | u32::from(lz);
                        let col = x_off | (usize::from(lz) << 3);
                        for &(bk, slot) in &slab[i..j] {
                            let brick = self.bricks[slot as usize]
                                .as_deref()
                                .expect("live water brick");
                            let (lo, hi) = brick.bounds();
                            if lx < lo[0] || lx > hi[0] || lz < lo[2] || lz > hi[2] {
                                continue;
                            }
                            let y_base = bk[2] << 3;
                            for ly in lo[1]..=hi[1] {
                                let v = brick.cells[col | usize::from(ly)];
                                if v > 0 {
                                    out.push(([x, y_base | u32::from(ly), z], v));
                                }
                            }
                        }
                    }
                    i = j;
                }
            }
        }
        debug_assert_eq!(out.len(), self.total_cells);
        out
    }
    /// Find the first live cell at or after `cursor` (wrapping around in
    /// canonical brick-local order) matching `pred`, scanning at most `limit`
    /// live cells.
    pub(super) fn find_from_cursor(
        &self,
        cursor: Option<Pos>,
        limit: usize,
        mut pred: impl FnMut(Pos) -> bool,
    ) -> Option<Pos> {
        if self.total_cells == 0 || limit == 0 {
            return None;
        }
        let (start_bk, start_local) = cursor.map_or(([0, 0, 0], 0u16), brick_order_key);
        let mut checked = 0usize;
        let scan_brick = |bk: [u32; 3],
                          slot: u32,
                          min_idx: usize,
                          max_idx_excl: usize,
                          checked: &mut usize,
                          pred: &mut dyn FnMut(Pos) -> bool|
         -> Option<Pos> {
            let brick = self.bricks[slot as usize]
                .as_deref()
                .expect("live water brick");
            for idx in min_idx..max_idx_excl {
                if brick.cells[idx] == 0 {
                    continue;
                }
                if *checked >= limit {
                    return None;
                }
                *checked += 1;
                let p = world_from_brick_local(bk, idx);
                if pred(p) {
                    return Some(p);
                }
            }
            None
        };
        for (&bk, &slot) in self.order.range(start_bk..) {
            let min_idx = if bk == start_bk {
                usize::from(start_local)
            } else {
                0
            };
            if let Some(p) = scan_brick(bk, slot, min_idx, BRICK_CELLS, &mut checked, &mut pred) {
                return Some(p);
            }
            if checked >= limit {
                return None;
            }
        }
        for (&bk, &slot) in self.order.range(..=start_bk) {
            let max_excl = if bk == start_bk {
                usize::from(start_local)
            } else {
                BRICK_CELLS
            };
            if let Some(p) = scan_brick(bk, slot, 0, max_excl, &mut checked, &mut pred) {
                return Some(p);
            }
            if checked >= limit {
                return None;
            }
        }
        None
    }
    /// Find the first live cell strictly after `start` (wrapping around in
    /// canonical brick-local order) matching `pred`.
    pub(super) fn find_next_after(
        &self,
        start: Pos,
        mut pred: impl FnMut(Pos) -> bool,
    ) -> Option<Pos> {
        if self.total_cells == 0 {
            return None;
        }
        let (start_bk, start_local) = brick_order_key(start);
        for (&bk, &slot) in self.order.range(start_bk..) {
            let brick = self.bricks[slot as usize]
                .as_deref()
                .expect("live water brick");
            let min_idx = if bk == start_bk {
                usize::from(start_local) + 1
            } else {
                0
            };
            for idx in min_idx..BRICK_CELLS {
                if brick.cells[idx] == 0 {
                    continue;
                }
                let p = world_from_brick_local(bk, idx);
                if pred(p) {
                    return Some(p);
                }
            }
        }
        for (&bk, &slot) in self.order.range(..=start_bk) {
            let brick = self.bricks[slot as usize]
                .as_deref()
                .expect("live water brick");
            let max_excl = if bk == start_bk {
                usize::from(start_local) + 1
            } else {
                BRICK_CELLS
            };
            for idx in 0..max_excl {
                if brick.cells[idx] == 0 {
                    continue;
                }
                let p = world_from_brick_local(bk, idx);
                if pred(p) {
                    return Some(p);
                }
            }
        }
        None
    }
    #[inline]
    pub(super) fn order_key(p: Pos) -> ([u32; 3], u16) {
        brick_order_key(p)
    }
    /// Export cells in exact legacy `[x, z, y]` key order for `save_legacy`.
    pub(super) fn iter_xzy_keys(&self) -> Vec<(Pos, u32)> {
        self.collect_xzy()
            .into_iter()
            .map(|(p, v)| (key(p), v))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_brick_preserves_exact_xzy_order_bounds_and_reclaims_empty_bricks() {
        let mut g = WaterGrid::new();
        let mut rev = 0u64;
        // Insert cells across multiple (bx, bz, by) bricks in reverse order.
        let pts = [
            ([17, 19, 18], 1000u32),
            ([17, 3, 18], 2000),
            ([17, 11, 18], 3000),
            ([2, 14, 1], 4000),
            ([2, 5, 1], 4096),
            ([2, 2, 6], 500),
            ([9, 1, 0], 700),
        ];
        for (p, v) in pts {
            assert_eq!(g.set(p, v, 4096, &mut rev), 0);
        }
        assert_eq!(g.len(), pts.len());
        assert_eq!(g.brick_count(), 6);
        // `iter_xzy_keys` must be strictly increasing in legacy `[x, z, y]` order.
        let exported = g.iter_xzy_keys();
        assert_eq!(exported.len(), pts.len());
        for pair in exported.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "legacy [x, z, y] order violated: {:?} >= {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        // Check column scan across vertical bricks.
        let mut col = Vec::new();
        g.for_each_in_column(17, 18, 0, 30, |p, v| {
            col.push((p[1], v));
            true
        });
        assert_eq!(col, vec![(3, 2000), (11, 3000), (19, 1000)]);
        // Check bounds update after removing a boundary cell and empty brick reclamation.
        let bk = brick_key([2, 5, 1]);
        assert_eq!(g.get_brick(bk).unwrap().bounds(), ([2, 2, 1], [2, 5, 6]));
        g.set([2, 2, 6], 0, 4096, &mut rev);
        assert_eq!(g.get_brick(bk).unwrap().bounds(), ([2, 5, 1], [2, 5, 1]));
        g.set([2, 5, 1], 0, 4096, &mut rev);
        assert!(g.get_brick(bk).is_none(), "empty brick must be reclaimed");
        assert_eq!(g.brick_count(), 5);
        assert_eq!(g.len(), pts.len() - 2);
    }
}
