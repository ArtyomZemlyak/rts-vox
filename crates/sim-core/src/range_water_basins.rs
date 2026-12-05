//! Two-tier calm macro-basins (`ADR-049`/`ADR-057`) layered over `WaterGrid`.
//!
//! When a water field has completely settled (empty active queue, no falling
//! columns, pressure projection asleep), connected occupied `8x8x8` bricks are
//! grouped into compact macro-basin summaries (`Basin`) so calm lakes take
//! `O(1)` tick work and answer surface-level / equilibrium queries without
//! scanning individual voxels. Any terrain edit, obstacle intrusion, or volume
//! edit invalidates the calm state and wakes only the affected boundary cells.
use super::bricks::{WaterBrick, WaterGrid};
use super::Pos;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Canonical 6-neighbour offsets in `[bx, bz, by]` brick-key space.
/// Opposite face index is always `face ^ 1`.
const BRICK_FACE_DIRS: [[i32; 3]; 6] = [
    [-1, 0, 0], // 0: -X (lx == 0)
    [1, 0, 0],  // 1: +X (lx == 7)
    [0, -1, 0], // 2: -Z (lz == 0)
    [0, 1, 0],  // 3: +Z (lz == 7)
    [0, 0, -1], // 4: -Y (ly == 0)
    [0, 0, 1],  // 5: +Y (ly == 7)
];

#[derive(Clone, Copy)]
struct SubComponent {
    bk: [u32; 3],
    units: u64,
    max_ly: u8,
    faces: [u64; 6],
}

/// Partition one `8x8x8` `WaterBrick` into 6-connected occupied subcomponents,
/// recording each pocket's conserved volume, local top `ly`, and 64-bit exit
/// masks on all six brick faces so disconnected wells inside the same `8^3`
/// brick never merge unless connected through water.
fn append_brick_subcomponents(bk: [u32; 3], brick: &WaterBrick, out: &mut Vec<SubComponent>) {
    let (lo, hi) = brick.bounds();
    let mut visited = [0u64; 8];
    let mut stack = [0u16; 512];
    for lx in lo[0]..=hi[0] {
        for lz in lo[2]..=hi[2] {
            for ly in lo[1]..=hi[1] {
                let seed =
                    (usize::from(lx) << 6) | (usize::from(lz) << 3) | usize::from(ly);
                if brick.cells[seed] == 0
                    || (visited[seed >> 6] & (1u64 << (seed & 63))) != 0
                {
                    continue;
                }
                visited[seed >> 6] |= 1u64 << (seed & 63);
                let mut sp = 1usize;
                stack[0] = seed as u16;
                let mut units = 0u64;
                let mut max_ly = ly;
                let mut faces = [0u64; 6];
                while sp > 0 {
                    sp -= 1;
                    let idx = usize::from(stack[sp]);
                    units += u64::from(brick.cells[idx]);
                    let cx = (idx >> 6) as u8;
                    let cz = ((idx >> 3) & 7) as u8;
                    let cy = (idx & 7) as u8;
                    max_ly = max_ly.max(cy);
                    if cx == 0 {
                        faces[0] |= 1u64 << ((cz << 3) | cy);
                    } else if cx == 7 {
                        faces[1] |= 1u64 << ((cz << 3) | cy);
                    }
                    if cz == 0 {
                        faces[2] |= 1u64 << ((cx << 3) | cy);
                    } else if cz == 7 {
                        faces[3] |= 1u64 << ((cx << 3) | cy);
                    }
                    if cy == 0 {
                        faces[4] |= 1u64 << ((cx << 3) | cz);
                    } else if cy == 7 {
                        faces[5] |= 1u64 << ((cx << 3) | cz);
                    }
                    let neighbors = [
                        (cx > 0).then(|| idx - 64),
                        (cx < 7).then(|| idx + 64),
                        (cz > 0).then(|| idx - 8),
                        (cz < 7).then(|| idx + 8),
                        (cy > 0).then(|| idx - 1),
                        (cy < 7).then(|| idx + 1),
                    ];
                    for nidx in neighbors.into_iter().flatten() {
                        if brick.cells[nidx] > 0
                            && (visited[nidx >> 6] & (1u64 << (nidx & 63))) == 0
                        {
                            visited[nidx >> 6] |= 1u64 << (nidx & 63);
                            stack[sp] = nidx as u16;
                            sp += 1;
                        }
                    }
                }
                out.push(SubComponent {
                    bk,
                    units,
                    max_ly,
                    faces,
                });
            }
        }
    }
}

/// Reusable `O(H)` prefix-volume table over a void-component vertical slice area
/// array so repeated `ADR-049` equilibrium-level queries execute in pure `O(log H)`
/// with zero heap allocation per query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EquilibriumTable {
    prefix: Vec<u64>,
}
impl EquilibriumTable {
    pub fn new(area_by_y: &[u64], units_per_voxel: u32) -> Self {
        if units_per_voxel == 0 || area_by_y.is_empty() {
            return Self { prefix: Vec::new() };
        }
        let c = u64::from(units_per_voxel);
        let mut prefix = Vec::with_capacity(area_by_y.len() + 1);
        prefix.push(0u64);
        let mut acc = 0u64;
        for &a in area_by_y {
            acc = acc.saturating_add(a.saturating_mul(c));
            prefix.push(acc);
        }
        if acc == 0 {
            prefix.clear();
        }
        Self { prefix }
    }
    /// Solve `(top_filled_y, remainder_units)` in pure `O(log H)`.
    pub fn solve(&self, total_units: u64) -> Option<(usize, u64)> {
        let &cap = self.prefix.last()?;
        if total_units == 0 || cap == 0 || self.prefix.len() < 2 {
            return None;
        }
        let clamped = total_units.min(cap);
        let mut lo = 0usize;
        let mut hi = self.prefix.len() - 2;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.prefix[mid + 1] >= clamped {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        Some((lo, clamped - self.prefix[lo]))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Basin {
    pub id: u32,
    pub min_brick: Pos,
    pub max_brick: Pos,
    pub surface_y: u32,
    pub total_units: u64,
    pub brick_count: usize,
}
impl Basin {
    /// Solve the exact `ADR-049` equilibrium water surface for this basin's
    /// conserved volume inside a void-component vertical area table.
    pub fn equilibrium_level(&self, area_by_y: &[u64], units_per_voxel: u32) -> Option<(usize, u64)> {
        solve_equilibrium_level(area_by_y, self.total_units, units_per_voxel)
    }
    /// Solve equilibrium water surface in `O(log H)` against a prebuilt [`EquilibriumTable`].
    pub fn equilibrium_level_cached(&self, table: &EquilibriumTable) -> Option<(usize, u64)> {
        table.solve(self.total_units)
    }
}

#[derive(Clone, Default)]
pub(super) struct CalmBasins {
    revision: Option<u64>,
    basins: Vec<Basin>,
}
impl CalmBasins {
    #[inline]
    pub(super) fn is_calm(&self, revision: u64) -> bool {
        self.revision == Some(revision) && !self.basins.is_empty()
    }
    #[inline]
    pub(super) fn invalidate(&mut self) {
        if self.revision.is_some() {
            self.revision = None;
            self.basins.clear();
        }
    }
    pub(super) fn basins(&self) -> &[Basin] {
        &self.basins
    }
    /// Group settled 6-connected water pockets across `8x8x8` bricks into macro-basins.
    /// Deterministic: traverses bricks in `[bx, bz, by]` order and intra-brick pockets
    /// in `(lx, lz, ly)` scan order.
    pub(super) fn sync_calm(&mut self, grid: &WaterGrid, revision: u64) {
        if self.revision == Some(revision) {
            return;
        }
        self.basins.clear();
        if grid.is_empty() {
            self.revision = Some(revision);
            return;
        }
        let mut subcomps = Vec::new();
        let mut brick_ranges: BTreeMap<[u32; 3], (usize, usize)> = BTreeMap::new();
        for (bk, brick) in grid.iter_bricks() {
            let start = subcomps.len();
            append_brick_subcomponents(bk, brick, &mut subcomps);
            let end = subcomps.len();
            if start < end {
                brick_ranges.insert(bk, (start, end));
            }
        }
        let mut seen = vec![false; subcomps.len()];
        let mut queue = VecDeque::new();
        let mut next_id = 0u32;
        for seed in 0..subcomps.len() {
            if seen[seed] {
                continue;
            }
            seen[seed] = true;
            queue.push_back(seed);
            let s0 = subcomps[seed];
            let mut min_brick = [s0.bk[0], s0.bk[2], s0.bk[1]];
            let mut max_brick = min_brick;
            let mut surface_y = 0u32;
            let mut total_units = 0u64;
            let mut unique_bricks = BTreeSet::new();
            while let Some(ci) = queue.pop_front() {
                let sc = subcomps[ci];
                unique_bricks.insert(sc.bk);
                total_units += sc.units;
                surface_y = surface_y.max((sc.bk[2] << 3) | u32::from(sc.max_ly));
                let bpos = [sc.bk[0], sc.bk[2], sc.bk[1]];
                for a in 0..3 {
                    min_brick[a] = min_brick[a].min(bpos[a]);
                    max_brick[a] = max_brick[a].max(bpos[a]);
                }
                for (face, d) in BRICK_FACE_DIRS.into_iter().enumerate() {
                    let mask = sc.faces[face];
                    if mask == 0 {
                        continue;
                    }
                    let nb = [
                        sc.bk[0] as i64 + i64::from(d[0]),
                        sc.bk[1] as i64 + i64::from(d[1]),
                        sc.bk[2] as i64 + i64::from(d[2]),
                    ];
                    if nb.iter().any(|&v| v < 0) {
                        continue;
                    }
                    let nb = nb.map(|v| v as u32);
                    let Some(&(lo, hi)) = brick_ranges.get(&nb) else {
                        continue;
                    };
                    let opp = face ^ 1;
                    for nj in lo..hi {
                        if !seen[nj] && (mask & subcomps[nj].faces[opp]) != 0 {
                            seen[nj] = true;
                            queue.push_back(nj);
                        }
                    }
                }
            }
            self.basins.push(Basin {
                id: next_id,
                min_brick,
                max_brick,
                surface_y,
                total_units,
                brick_count: unique_bricks.len(),
            });
            next_id += 1;
        }
        self.revision = Some(revision);
    }
}

/// Exact `ADR-049` equilibrium level solver over a void-component area table.
/// Given the number of empty cells `area_by_y[y]` at each vertical slice `y`
/// and a conserved water volume `total_units`, returns `(top_filled_y, remainder_units)`
/// in `O(log H)` via binary search over prefix volumes (use [`EquilibriumTable`]
/// to reuse the prefix across repeated queries).
pub fn solve_equilibrium_level(
    area_by_y: &[u64],
    total_units: u64,
    units_per_voxel: u32,
) -> Option<(usize, u64)> {
    EquilibriumTable::new(area_by_y, units_per_voxel).solve(total_units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blast::water::Water;
    use voxel::{Chunk, Components, Edit, Generator, World};

    struct BasinFloor;
    impl Generator for BasinFloor {
        fn material(&self, x: u32, y: u32, z: u32) -> u16 {
            if y < 4 || x < 2 || x > 61 || z < 2 || z > 61 {
                6
            } else {
                0
            }
        }
    }

    #[test]
    fn calm_water_collapses_into_macro_basins_and_wakes_on_breach() {
        let mut w = World::new(64, 64, 64, 4096, Box::new(BasinFloor));
        // Build two disconnected sealed stone pools.
        for (x0, x1) in [(6u32, 13u32), (40u32, 47u32)] {
            for z in 9..=18 {
                for y in 4..8 {
                    w.queue_transfer(Edit::put(x0, y, z, 6));
                    w.queue_transfer(Edit::put(x1, y, z, 6));
                }
            }
            for x in x0..=x1 {
                for y in 4..8 {
                    w.queue_transfer(Edit::put(x, y, 9, 6));
                    w.queue_transfer(Edit::put(x, y, 18, 6));
                }
            }
        }
        w.flush_transfers();
        let mut f = Water::new();
        for x in 7..13 {
            for z in 10..18 {
                assert!(f.edit_volume([x, 4, z], true));
            }
        }
        for x in 41..47 {
            for z in 10..18 {
                assert!(f.edit_volume([x, 4, z], true));
            }
        }
        let initial = f.stats().initial_units;
        for _ in 0..80 {
            f.step(&w, &[]);
        }
        assert_eq!(f.calm_basins().len(), 2, "two settled pools must form two macro-basins");
        let basin_sum: u64 = f.calm_basins().iter().map(|b| b.total_units).sum();
        assert_eq!(basin_sum, initial);
        assert!(f.calm_basins().iter().all(|b| b.surface_y == 4));
        // Idle step on calm basins does zero cellular work.
        f.step(&w, &[]);
        assert_eq!(f.checks, 0);
        assert_eq!(f.transfers, 0);
        // Breaching a wall wakes the pool out of calm basin mode.
        w.queue_transfer(Edit::put(13, 4, 14, 0));
        w.flush_transfers();
        f.observe(&[Edit::put(13, 4, 14, 0)], [64; 3]);
        assert!(f.calm_basins().is_empty(), "breaching a wall must wake cellular water");
        // Verify hysteresis: repeated single-tick obstacle wakes do not rebuild
        // `CalmBasins` every tick.
        w.queue_transfer(Edit::put(13, 4, 14, 6));
        w.flush_transfers();
        for _ in 0..40 {
            f.step(&w, &[]);
        }
        assert!(!f.calm_basins().is_empty());
        let bobbing = crate::blast::water::Obstacle {
            min: [7, 4, 10],
            max: [9, 5, 12],
        };
        f.step(&w, &[bobbing]);
        assert!(
            f.calm_basins().is_empty(),
            "active obstacle waking water must keep CalmBasins lazy instead of rebuilding each tick"
        );
        // Two sealed pools occupying 6-adjacent 8^3 bricks (bx=2 vs bx=3) separated
        // by a stone wall at x=23..=24 must stay TWO distinct basins, not merge!
        let mut w2 = World::new(64, 64, 64, 4096, Box::new(BasinFloor));
        for z in 10..=15 {
            for y in 4..8 {
                for x in [18u32, 23, 24, 29] {
                    w2.queue_transfer(Edit::put(x, y, z, 6));
                }
            }
        }
        for x in 18..=29 {
            for y in 4..8 {
                w2.queue_transfer(Edit::put(x, y, 10, 6));
                w2.queue_transfer(Edit::put(x, y, 15, 6));
            }
        }
        w2.flush_transfers();
        let mut f2 = Water::new();
        for z in 11..15 {
            for x in 19..23 {
                assert!(f2.edit_volume([x, 4, z], true));
            }
            for x in 25..29 {
                assert!(f2.edit_volume([x, 4, z], true));
            }
        }
        for _ in 0..80 {
            f2.step(&w2, &[]);
        }
        assert_eq!(
            f2.calm_basins().len(),
            2,
            "adjacent 8^3 bricks separated by a wall must not merge into one Basin"
        );
    }

    #[test]
    fn adr049_equilibrium_solver_matches_void_component_area_table() {
        // Build a stepped bowl inside a 32^3 chunk and verify Components::build_void
        // + binary-search equilibrium level solver agree with exact volume.
        let mut chunk = Chunk::new();
        for z in 0..32usize {
            for y in 0..32usize {
                for x in 0..32usize {
                    let wall = y == 0 || x == 0 || x == 31 || z == 0 || z == 31;
                    let step = y < 4 && x < 16;
                    if wall || step {
                        chunk.set(x, y, z, true);
                    }
                }
            }
        }
        let mut comps = Components::new();
        let n = comps.build_void(&chunk);
        assert_eq!(n, 1, "single connected void basin");
        let mut area_by_y = [0u64; 32];
        for y in 0..32usize {
            for z in 0..32usize {
                for x in 0..32usize {
                    if !chunk.get(x, y, z) {
                        area_by_y[y] += 1;
                    }
                }
            }
        }
        // Bottom 3 layers (y=1..=3) have 15*30 = 450 void cells each -> 1350 cells total.
        // Putting 1500 full voxels must reach y=4 with 150*4096 remainder units.
        let (level, rem) = solve_equilibrium_level(&area_by_y, 1500 * 4096, 4096).unwrap();
        assert_eq!(level, 4);
        assert_eq!(rem, 150 * 4096);
        let cached = EquilibriumTable::new(&area_by_y, 4096);
        for vol in [1u64, 450 * 4096, 1350 * 4096, 1500 * 4096, 999_999 * 4096] {
            assert_eq!(
                cached.solve(vol),
                solve_equilibrium_level(&area_by_y, vol, 4096),
                "cached EquilibriumTable must match solve_equilibrium_level for {vol}"
            );
        }
    }

    #[test]
    fn intra_brick_wells_stay_separate_until_breached_and_cross_brick_pocket_unites() {
        struct Floor32;
        impl Generator for Floor32 {
            fn material(&self, x: u32, y: u32, z: u32) -> u16 {
                if y < 4 || x < 1 || x > 30 || z < 1 || z > 30 {
                    6
                } else {
                    0
                }
            }
        }
        // 1) Review #7 exact reproducer: two separate 1x1x1 stone wells inside
        //    the SAME 8^3 brick (`bx=1, bz=1, by=0`) at [9,4,10] and [13,4,10].
        let mut w = World::new(32, 32, 32, 4096, Box::new(Floor32));
        for x in 8..=14 {
            for z in 9..=11 {
                for y in 4..8 {
                    if (x == 9 && z == 10) || (x == 13 && z == 10) {
                        continue;
                    }
                    w.queue_transfer(Edit::put(x, y, z, 6));
                }
            }
        }
        w.flush_transfers();
        let mut f = Water::new();
        assert!(f.edit_volume([9, 4, 10], true));
        assert!(f.edit_volume([13, 4, 10], true));
        for _ in 0..80 {
            f.step(&w, &[]);
        }
        assert_eq!(
            f.calm_basins().len(),
            2,
            "two sealed wells inside the same 8^3 brick must remain two distinct basins"
        );
        for b in f.calm_basins() {
            assert_eq!(b.total_units, 4096);
            assert_eq!(b.surface_y, 4);
            assert_eq!(b.brick_count, 1);
        }

        // 2) Breach the wall between [9,4,10] and [13,4,10] (`x = 10..=12, z = 10, y = 4`)
        //    and add enough water so the channel stays wet across all 5 cells: must unite into 1 basin!
        for x in 10..=12 {
            w.queue_transfer(Edit::put(x, 4, 10, 0));
        }
        w.flush_transfers();
        f.observe(
            &[
                Edit::put(10, 4, 10, 0),
                Edit::put(11, 4, 10, 0),
                Edit::put(12, 4, 10, 0),
            ],
            [32; 3],
        );
        let expected_united = f.stats().initial_units;
        for _ in 0..120 {
            f.step(&w, &[]);
        }
        assert_eq!(
            f.calm_basins().len(),
            1,
            "breaching the dividing wall inside an 8^3 brick must merge the connected water into one basin"
        );
        assert_eq!(f.calm_basins()[0].total_units, expected_united);
        assert_eq!(f.calm_basins()[0].surface_y, 4);

        // 3) Single pocket crossing brick boundary x=7..=8 (`bx=0` and `bx=1`) while a
        //    second disconnected well sits in `bx=1` at [13,4,20]: must report 2 basins
        //    (`8192` across 2 bricks, and `4096` in 1 brick).
        let mut w3 = World::new(32, 32, 32, 4096, Box::new(Floor32));
        for x in 6..=15 {
            for z in 18..=22 {
                for y in 4..8 {
                    let in_span = (x == 7 || x == 8) && z == 20;
                    let in_well = x == 13 && z == 20;
                    if !in_span && !in_well {
                        w3.queue_transfer(Edit::put(x, y, z, 6));
                    }
                }
            }
        }
        w3.flush_transfers();
        let mut f3 = Water::new();
        assert!(f3.edit_volume([7, 4, 20], true));
        assert!(f3.edit_volume([8, 4, 20], true));
        assert!(f3.edit_volume([13, 4, 20], true));
        for _ in 0..80 {
            f3.step(&w3, &[]);
        }
        assert_eq!(f3.calm_basins().len(), 2);
        assert_eq!(f3.calm_basins()[0].total_units, 8192);
        assert_eq!(f3.calm_basins()[0].brick_count, 2);
        assert_eq!(f3.calm_basins()[1].total_units, 4096);
        assert_eq!(f3.calm_basins()[1].brick_count, 1);
    }
}
