//! Opt-in conflict-free two-phase deterministic Pull-CA kernel for bulk
//! granular avalanches (standalone primitive; does not replace the incremental
//! per-grain swept `Flow::advance_grains` path).
//!
//! Phase 1 (Parallel Read, `rayon::par_chunks`): reads only the frozen
//! beginning-of-phase `World` snapshot and computes each loose grain's
//! deterministic 8-way isotropic target without shared writes or atomics.
//! Phase 2 (Deterministic Pull Handshake & Commit): every empty destination
//! pulls strictly one donor (`min(linear(from))`) and selects up to
//! `move_budget` transfers with deterministic per-tick rotation so high-index
//! destinations are never starved, guaranteeing absolute mass conservation and
//! bit-identical results across `workers = 1, 2, 4, 8`.
use super::{inside, linear, Pos, DIAGS, DIRS, SIDE};
use modding::granular::Tuning;
use rayon::prelude::*;
use std::collections::BTreeMap;
use voxel::{Edit, World};

#[derive(Clone, Copy, Debug)]
struct Proposal {
    from: Pos,
    to: Pos,
    mat: u16,
}

#[inline]
fn is_open_frozen(w: &World, p: Pos, blocked: &(impl Fn(Pos) -> bool + Sync)) -> bool {
    !w.on_frame(p[0], p[1], p[2])
        && !w.solid(p[0], p[1], p[2])
        && !w.has_pending_dig(p[0], p[1], p[2])
        && !blocked(p)
}

fn propose_cell(
    w: &World,
    tuning: &Tuning,
    p: Pos,
    tick: u32,
    blocked: &(impl Fn(Pos) -> bool + Sync),
    repose_bonus: &(impl Fn(Pos) -> i32 + Sync),
) -> Option<Proposal> {
    let size = [w.nx, w.ny, w.nz];
    if !inside(p, size)
        || w.on_frame(p[0], p[1], p[2])
        || p[1] <= 1
        || !w.solid(p[0], p[1], p[2])
        || w.has_pending_dig(p[0], p[1], p[2])
        || blocked(p)
    {
        return None;
    }
    let mat = w.material(p[0], p[1], p[2]);
    let spec = tuning.material(mat)?;
    let below = [p[0], p[1] - 1, p[2]];
    if is_open_frozen(w, below, blocked) {
        return Some(Proposal {
            from: p,
            to: below,
            mat,
        });
    }
    let drop = (spec.repose_drop as i32 + repose_bonus(p)).max(1) as u32;
    let h = u64::from(p[0]).wrapping_mul(73856093)
        ^ u64::from(p[1]).wrapping_mul(19349663)
        ^ u64::from(p[2]).wrapping_mul(83492791)
        ^ u64::from(tick).wrapping_mul(2654435761);
    let ortho_rot = (h as usize) & 3;
    if p[1] >= drop + 1 {
        for i in 0..4 {
            let d = DIRS[(ortho_rot + i) & 3];
            let side = [p[0] as i32 + d[0], p[1] as i32, p[2] as i32 + d[2]];
            if side.iter().any(|&v| v < 1) {
                continue;
            }
            let side = side.map(|v| v as u32);
            if !inside(side, size) || !is_open_frozen(w, side, blocked) {
                continue;
            }
            if (1..=drop).all(|n| is_open_frozen(w, [side[0], side[1] - n, side[2]], blocked)) {
                return Some(Proposal {
                    from: p,
                    to: [side[0], side[1] - 1, side[2]],
                    mat,
                });
            }
        }
    }
    let diag_drop = (drop.saturating_mul(1414) + 999) / 1000;
    if p[1] >= diag_drop + 1 {
        let diag_rot = ((h >> 2) as usize) & 3;
        for i in 0..4 {
            let d = DIAGS[(diag_rot + i) & 3];
            let side = [p[0] as i32 + d[0], p[1] as i32, p[2] as i32 + d[2]];
            if side.iter().any(|&v| v < 1) {
                continue;
            }
            let side = side.map(|v| v as u32);
            if !inside(side, size) {
                continue;
            }
            let flank_x = [(p[0] as i32 + d[0]) as u32, p[1], p[2]];
            let flank_z = [p[0], p[1], (p[2] as i32 + d[2]) as u32];
            if !(is_open_frozen(w, flank_x, blocked) || is_open_frozen(w, flank_z, blocked)) {
                continue;
            }
            if !is_open_frozen(w, side, blocked) {
                continue;
            }
            if (1..=diag_drop).all(|n| is_open_frozen(w, [side[0], side[1] - n, side[2]], blocked))
            {
                return Some(Proposal {
                    from: p,
                    to: [side[0], side[1] - 1, side[2]],
                    mat,
                });
            }
        }
    }
    None
}

/// Execute one deterministic two-phase Pull-CA step over `tiles` (`4x4x4` tile
/// coordinates) up to `move_budget`. Returns accepted `(from, to, mat)` pairs
/// in rotated canonical destination order after committing edits to `w`.
#[allow(clippy::too_many_arguments)]
pub fn step_tiles_pull_ca(
    w: &mut World,
    tuning: &Tuning,
    tiles: &[Pos],
    tick: u32,
    move_budget: usize,
    parallel: bool,
    blocked: &(impl Fn(Pos) -> bool + Sync),
    repose_bonus: &(impl Fn(Pos) -> i32 + Sync),
) -> Vec<(Pos, Pos, u16)> {
    if tiles.is_empty() || move_budget == 0 {
        return Vec::new();
    }
    let size = [w.nx, w.ny, w.nz];
    let scan_tile = |tile: Pos| -> Vec<Proposal> {
        let mut out = Vec::new();
        let bx = tile[0] * SIDE;
        let by = tile[1] * SIDE;
        let bz = tile[2] * SIDE;
        for dz in 0..SIDE {
            let z = bz + dz;
            if z + 1 >= size[2] {
                continue;
            }
            for dy in 0..SIDE {
                let y = by + dy;
                if y <= 1 || y + 1 >= size[1] {
                    continue;
                }
                for dx in 0..SIDE {
                    let x = bx + dx;
                    if x + 1 >= size[0] {
                        continue;
                    }
                    if let Some(prop) =
                        propose_cell(w, tuning, [x, y, z], tick, blocked, repose_bonus)
                    {
                        out.push(prop);
                    }
                }
            }
        }
        out
    };
    // Phase 1: Pure read-only evaluation on the frozen World snapshot.
    let batches: Vec<Vec<Proposal>> = if parallel && tiles.len() >= 16 {
        tiles
            .par_chunks(8)
            .map(|chunk| {
                let mut local = Vec::new();
                for &tile in chunk {
                    local.extend(scan_tile(tile));
                }
                local
            })
            .collect()
    } else {
        tiles.iter().map(|&t| scan_tile(t)).collect()
    };
    // Phase 2: Deterministic pull handshake. Each destination `to` pulls
    // strictly one donor chosen by minimum `linear(from)` — independent of
    // worker schedule or tile partition order.
    let mut winners: BTreeMap<Pos, (u64, Pos, u16)> = BTreeMap::new();
    for batch in batches {
        for prop in batch {
            let key_from = linear(prop.from, size);
            winners
                .entry(prop.to)
                .and_modify(|cur| {
                    if key_from < cur.0 {
                        *cur = (key_from, prop.from, prop.mat);
                    }
                })
                .or_insert((key_from, prop.from, prop.mat));
        }
    }
    // Commit up to `move_budget` accepted transfers with deterministic per-tick
    // rotation over canonical `to` order so high-index destinations are never
    // starved when the active front exceeds `move_budget`.
    let total_winners = winners.len();
    let count = total_winners.min(move_budget);
    let mut accepted = Vec::with_capacity(count);
    let mut edits: BTreeMap<Pos, u16> = BTreeMap::new();
    if count > 0 {
        let ordered: Vec<_> = winners.into_iter().collect();
        let start = ((u64::from(tick) * count as u64) % total_winners as u64) as usize;
        for i in 0..count {
            let (to, (_, from, mat)) = ordered[(start + i) % total_winners];
            edits.insert(from, 0);
            edits.insert(to, mat);
            accepted.push((from, to, mat));
        }
    }
    for (p, mat) in edits {
        w.queue_transfer(Edit::put(p[0], p[1], p[2], mat));
    }
    w.flush_transfers();
    accepted
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxel::Generator;

    struct Floor;
    impl Generator for Floor {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            if y < 4 {
                6
            } else {
                0
            }
        }
    }

    fn build_sand_tower() -> (World, Vec<Pos>) {
        let mut w = World::new(64, 64, 64, 16384, Box::new(Floor));
        for x in 24..40 {
            for z in 24..40 {
                for y in 6..22 {
                    w.queue_transfer(Edit::put(x, y, z, 10));
                }
            }
        }
        w.flush_transfers();
        let mut tiles = Vec::new();
        for tx in 4..12 {
            for ty in 1..7 {
                for tz in 4..12 {
                    tiles.push([tx, ty, tz]);
                }
            }
        }
        (w, tiles)
    }

    fn count_sand(w: &World) -> usize {
        (1..63)
            .flat_map(|x| (1..63).flat_map(move |y| (1..63).map(move |z| [x, y, z])))
            .filter(|&p| w.material(p[0], p[1], p[2]) == 10)
            .count()
    }

    #[test]
    fn pull_ca_is_bit_identical_across_serial_and_parallel_and_conserves_mass() {
        let tuning = Tuning::stock();
        let (mut w_serial, tiles) = build_sand_tower();
        let (mut w_par4, _) = build_sand_tower();
        let initial_sand = count_sand(&w_serial);
        assert_eq!(initial_sand, 16 * 16 * 16);
        let pool4 = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap();
        let mut total_moved = 0usize;
        for tick in 0..24 {
            let a = step_tiles_pull_ca(
                &mut w_serial,
                &tuning,
                &tiles,
                tick,
                4096,
                false,
                &|_| false,
                &|_| 0,
            );
            let b = pool4.install(|| {
                step_tiles_pull_ca(
                    &mut w_par4,
                    &tuning,
                    &tiles,
                    tick,
                    4096,
                    true,
                    &|_| false,
                    &|_| 0,
                )
            });
            assert_eq!(a, b, "serial vs 4-worker Pull-CA diverged at tick {tick}");
            total_moved += a.len();
            assert_eq!(count_sand(&w_serial), initial_sand, "mass lost at tick {tick}");
            assert_eq!(count_sand(&w_par4), initial_sand);
        }
        assert!(total_moved > 5000, "sand tower must actually avalanche: {total_moved}");
        let mut ba = fx::blob::Blob::new();
        let mut bb = fx::blob::Blob::new();
        w_serial.save(&mut ba);
        w_par4.save(&mut bb);
        assert_eq!(ba.v, bb.v, "serialized worlds must match bit-for-bit");
    }
}
