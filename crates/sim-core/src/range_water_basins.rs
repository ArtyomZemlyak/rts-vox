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
use std::collections::{BTreeSet, VecDeque};

/// True iff two 6-adjacent `8x8x8` water bricks share at least one pair of
/// face-adjacent occupied water cells (never merging pools separated by a wall).
/// `d` is in `[bx, bz, by]` brick-key coordinates.
fn bricks_share_water_face(a: &WaterBrick, b: &WaterBrick, d: [i32; 3]) -> bool {
    match d {
        [-1, 0, 0] | [1, 0, 0] => {
            let (ax, bx) = if d[0] < 0 { (0usize, 7usize) } else { (7, 0) };
            for lz in 0..8usize {
                for ly in 0..8usize {
                    let tail = (lz << 3) | ly;
                    if a.cells[(ax << 6) | tail] > 0 && b.cells[(bx << 6) | tail] > 0 {
                        return true;
                    }
                }
            }
            false
        }
        [0, -1, 0] | [0, 1, 0] => {
            let (az, bz) = if d[1] < 0 { (0usize, 7usize) } else { (7, 0) };
            for lx in 0..8usize {
                for ly in 0..8usize {
                    if a.cells[(lx << 6) | (az << 3) | ly] > 0
                        && b.cells[(lx << 6) | (bz << 3) | ly] > 0
                    {
                        return true;
                    }
                }
            }
            false
        }
        [0, 0, -1] | [0, 0, 1] => {
            let (ay, by) = if d[2] < 0 { (0usize, 7usize) } else { (7, 0) };
            for lx in 0..8usize {
                for lz in 0..8usize {
                    let col = (lx << 6) | (lz << 3);
                    if a.cells[col | ay] > 0 && b.cells[col | by] > 0 {
                        return true;
                    }
                }
            }
            false
        }
        _ => false,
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
}

#[derive(Default)]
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
    /// Group settled `8x8x8` water bricks into connected macro-basins.
    /// Deterministic: traverses bricks in canonical `[bx, bz, by]` order.
    pub(super) fn sync_calm(&mut self, grid: &WaterGrid, revision: u64) {
        if self.revision == Some(revision) {
            return;
        }
        self.basins.clear();
        if grid.is_empty() {
            self.revision = Some(revision);
            return;
        }
        let mut unvisited: BTreeSet<[u32; 3]> = grid.iter_bricks().map(|(bk, _)| bk).collect();
        let mut next_id = 0u32;
        while let Some(&seed) = unvisited.first() {
            unvisited.remove(&seed);
            let mut queue = VecDeque::from([seed]);
            let mut min_brick = [seed[0], seed[2], seed[1]];
            let mut max_brick = min_brick;
            let mut surface_y = 0u32;
            let mut total_units = 0u64;
            let mut brick_count = 0usize;
            while let Some(bk) = queue.pop_front() {
                let Some(brick) = grid.get_brick(bk) else {
                    continue;
                };
                brick_count += 1;
                total_units += brick.total_units();
                let (_, hi) = brick.bounds();
                surface_y = surface_y.max((bk[2] << 3) | u32::from(hi[1]));
                let bpos = [bk[0], bk[2], bk[1]];
                for a in 0..3 {
                    min_brick[a] = min_brick[a].min(bpos[a]);
                    max_brick[a] = max_brick[a].max(bpos[a]);
                }
                for d in [
                    [-1i32, 0, 0],
                    [1, 0, 0],
                    [0, -1, 0],
                    [0, 1, 0],
                    [0, 0, -1],
                    [0, 0, 1],
                ] {
                    let nb = [
                        bk[0] as i64 + i64::from(d[0]),
                        bk[1] as i64 + i64::from(d[1]),
                        bk[2] as i64 + i64::from(d[2]),
                    ];
                    if nb.iter().any(|&v| v < 0) {
                        continue;
                    }
                    let nb = nb.map(|v| v as u32);
                    if unvisited.contains(&nb)
                        && grid
                            .get_brick(nb)
                            .is_some_and(|nbr| bricks_share_water_face(brick, nbr, d))
                    {
                        unvisited.remove(&nb);
                        queue.push_back(nb);
                    }
                }
            }
            self.basins.push(Basin {
                id: next_id,
                min_brick,
                max_brick,
                surface_y,
                total_units,
                brick_count,
            });
            next_id += 1;
        }
        self.revision = Some(revision);
    }
}

/// Exact `ADR-049` equilibrium level solver over a void-component area table.
/// Given the number of empty cells `area_by_y[y]` at each vertical slice `y`
/// and a conserved water volume `total_units`, returns `(top_filled_y, remainder_units)`
/// in `O(log H)` via binary search over prefix volumes.
pub fn solve_equilibrium_level(
    area_by_y: &[u64],
    total_units: u64,
    units_per_voxel: u32,
) -> Option<(usize, u64)> {
    if total_units == 0 || units_per_voxel == 0 || area_by_y.is_empty() {
        return None;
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
        return None;
    }
    let clamped = total_units.min(acc);
    // Binary search for the lowest slice y where prefix[y + 1] >= clamped.
    let mut lo = 0usize;
    let mut hi = area_by_y.len() - 1;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if prefix[mid + 1] >= clamped {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Some((lo, clamped - prefix[lo]))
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
    }
}
