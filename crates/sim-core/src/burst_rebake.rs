//! Deterministic ground re-baking of settled natural mineral debris (ADR-914).
//!
//! When the resting fragment pool exceeds `rebake_resting_threshold`, settled,
//! unpainted, world-scale natural mineral chips (`rebake_materials`) whose
//! target cells are unobstructed `AIR` with direct vertical support bake back
//! into `World` terrain. Their container matter transfers back to `e.ground`
//! and is reverse-revealed via [`crate::matter::Ledger::unreveal_ground`], so
//! `Ledger::balanced()` holds without sink loss and without inflating
//! `Ledger::initial` across repeated `blast -> rebake -> dig/blast` cycles.
use super::*;
use std::collections::{BTreeSet, VecDeque};

struct RebakeCandidate {
    id: u64,
    held: u32,
    material: u16,
    amount: u64,
    cells: Vec<[u32; 3]>,
}

impl Bursts {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn drain_settled_natural_rebake(
        &mut self,
        world: &voxel::World,
        e: &mut Economy,
        blast_tuning: &Blast,
        resting_threshold: usize,
        cell_budget: usize,
        allowed_materials: &[u16],
        reclaim_busy: &BTreeSet<u64>,
        tick: u32,
        blocked: impl Fn([u32; 3]) -> bool,
    ) -> Vec<([u32; 3], u16)> {
        if cell_budget == 0
            || allowed_materials.is_empty()
            || self.fragments.len() <= resting_threshold
        {
            return Vec::new();
        }
        let pools = self.fragment_pools(blast_tuning);
        if pools.parked <= resting_threshold {
            return Vec::new();
        }
        let max_pieces = pools.parked - resting_threshold;
        let mut mat_bits = 0u64;
        let mut has_wide_mat = false;
        for &m in allowed_materials {
            if m < 64 {
                mat_bits |= 1u64 << m;
            } else {
                has_wide_mat = true;
            }
        }
        let material_allowed = |mat: u16| -> bool {
            if matches!(mat, 0 | 2 | 3 | 4 | 5 | 9 | 11 | 13 | 14 | 16) {
                return false;
            }
            let in_list = if mat < 64 {
                (mat_bits & (1u64 << mat)) != 0
            } else {
                has_wide_mat && allowed_materials.contains(&mat)
            };
            in_list
                && e.mats
                    .get(mat)
                    .is_some_and(|d| d.fuel == 0 && !d.harmful && d.density > 0)
        };

        self.index.ensure_synced(&self.fragments, blast_tuning.pile_cell);
        let unique_held = self.index.has_unique_held;
        let n = self.fragments.len();
        let inspect_cap = cell_budget.saturating_mul(8).max(512).min(n);
        let start = ((u64::from(tick).wrapping_mul(257)) % (n as u64)) as usize;
        let mut staged_targets: BTreeSet<[u32; 3]> = BTreeSet::new();
        let mut selected: Vec<RebakeCandidate> = Vec::new();
        let mut used_cells = 0usize;
        let mut local_cells = [[0u32; 3]; 64];

        for step in 0..inspect_cap {
            if used_cells >= cell_budget || selected.len() >= max_pieces {
                break;
            }
            let f = &self.fragments[(start + step) % n];
            if !f.resting
                || f.velocity != V3::ZERO
                || f.paint.is_some()
                || f.chunk.is_some()
                || f.mm != voxel::unit::WORLD_MM
                || f.shape == 0
                || f.count == 0
                || f.count > 64
                || f.count != f.shape.count_ones()
                || !material_allowed(f.material)
                || self.molten.cells.contains_key(&f.id)
                || reclaim_busy.contains(&f.id)
            {
                continue;
            }
            let count = f.count as usize;
            if used_cells + count > cell_budget {
                continue;
            }
            if !unique_held
                && self
                    .fragments
                    .iter()
                    .filter(|other| other.held == f.held)
                    .take(2)
                    .count()
                    != 1
            {
                continue;
            }
            let per = e.per_voxel(f.material);
            if per == 0 {
                continue;
            }
            let expected_amount = u64::from(f.count).saturating_mul(per);
            if e.ledger.held(f.held) != expected_amount {
                continue;
            }
            let side = usize::from(f.side.clamp(1, 4));
            let centre = arr(shape_centre(f.shape, f.side));
            let mut mask = f.shape;
            let mut out_len = 0usize;
            let mut valid = true;
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if bit >= side * side * side || out_len >= 64 {
                    valid = false;
                    break;
                }
                let local = ijk(bit, side);
                let world_centre = f
                    .position
                    .add(f.basis[0].scale(Fx::from_int(local[0]).sub(centre[0])))
                    .add(f.basis[1].scale(Fx::from_int(local[1]).sub(centre[1])))
                    .add(f.basis[2].scale(Fx::from_int(local[2]).sub(centre[2])));
                let iq = [
                    world_centre.x.to_int_trunc(),
                    world_centre.y.to_int_trunc(),
                    world_centre.z.to_int_trunc(),
                ];
                if iq[0] < 1
                    || iq[1] < 1
                    || iq[2] < 1
                    || (iq[0] as u32) + 1 >= world.nx
                    || (iq[1] as u32) + 1 >= world.ny
                    || (iq[2] as u32) + 1 >= world.nz
                {
                    valid = false;
                    break;
                }
                let p = [iq[0] as u32, iq[1] as u32, iq[2] as u32];
                if local_cells[..out_len].contains(&p)
                    || staged_targets.contains(&p)
                    || world.solid(p[0], p[1], p[2])
                    || world.on_frame(p[0], p[1], p[2])
                    || world.has_pending_dig(p[0], p[1], p[2])
                    || self.claimed(p)
                    || blocked(p)
                {
                    valid = false;
                    break;
                }
                local_cells[out_len] = p;
                out_len += 1;
            }
            if !valid || out_len != count {
                continue;
            }
            let slice = &mut local_cells[..out_len];
            slice.sort_unstable_by_key(|&q| (q[1], q[2], q[0]));
            let mut all_supported = true;
            for idx in 0..slice.len() {
                let q = slice[idx];
                let supported = q[1] == 1 || {
                    let below = [q[0], q[1] - 1, q[2]];
                    world.solid(below[0], below[1], below[2]) || slice[..idx].contains(&below)
                };
                if !supported {
                    all_supported = false;
                    break;
                }
            }
            if !all_supported {
                continue;
            }
            for &q in slice.iter() {
                staged_targets.insert(q);
            }
            used_cells += out_len;
            selected.push(RebakeCandidate {
                id: f.id,
                held: f.held,
                material: f.material,
                amount: expected_amount,
                cells: slice.to_vec(),
            });
        }

        if selected.is_empty() {
            return Vec::new();
        }

        // Canonical ascending piece-ID order keeps container retirement and
        // output edits independent of the tick-rotated inspection start.
        selected.sort_unstable_by_key(|c| c.id);
        let mut taken = BTreeSet::new();
        let mut edits = Vec::with_capacity(used_cells);
        for cand in selected {
            if !taken.insert(cand.held) {
                continue;
            }
            let moved = e.ledger.transfer(cand.held, e.ground, cand.amount);
            assert_eq!(moved, cand.amount, "rebake transfers exact debris quantum");
            assert!(
                e.ledger.unreveal_ground(e.ground, cand.amount),
                "rebake unreveals exact natural ground quantum"
            );
            for p in cand.cells {
                edits.push((p, cand.material));
            }
        }
        self.retire_reclaimed(e, &taken);
        let _ = VecDeque::<u8>::new;
        edits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FlatGround;
    impl voxel::Generator for FlatGround {
        fn material(&self, _x: u32, y: u32, _z: u32) -> u16 {
            if y < 12 { 1 } else { 0 }
        }
    }

    fn test_tuning() -> crate::Tuning {
        crate::Tuning::from_ron(include_str!("../../../data/sim.ron")).unwrap()
    }

    fn test_economy() -> Economy {
        let mats = modding::data::materials_from_ron(include_str!(
            "../../../data/range-materials.ron"
        ))
        .unwrap();
        Economy::new(modding::Kinds::new(), mats, 2, &test_tuning())
    }

    fn test_world() -> voxel::World {
        voxel::World::new(64, 32, 64, 4096, Box::new(FlatGround))
    }

    #[test]
    fn natural_debris_rebake_conserves_ledger_across_repeated_blast_and_dig_cycles() {
        let mut w = test_world();
        w.flush();
        let mut e = test_economy();
        let t = test_tuning().blast;
        let mut b = Bursts::default();
        let hauler = e.ledger.create(matter::Kind::Hauler, 0, u64::MAX);
        let baseline_initial = e.ledger.sunk_and_initial().1;
        let baseline_containers = e.ledger.container_len();
        let cell = [24u32, 12u32, 24u32];
        // Ensure a solid floor at y = 11 and air at y = 12.
        w.queue_transfer(voxel::Edit::put(cell[0], cell[1] - 1, cell[2], 6));
        w.queue_transfer(voxel::Edit::put(cell[0], cell[1], cell[2], 0));
        w.flush_transfers();

        for cycle in 0..10u64 {
            assert_eq!(w.material(cell[0], cell[1], cell[2]), 0);
            let held = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amount = e.per_voxel(1);
            e.ledger.reveal(e.ground, amount);
            e.ledger.transfer(e.ground, held, amount);
            b.fragments.push(Fragment {
                id: cycle + 1,
                position: centre(cell),
                velocity: V3::ZERO,
                material: 1,
                paint: None,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
            e.wrecks.push(Wreck {
                held,
                x: cell[0] as i32,
                y: cell[1] as i32,
                z: cell[2] as i32,
            });
            assert!(e.balanced());

            let edits = b.drain_settled_natural_rebake(
                &w,
                &mut e,
                &t,
                0,
                16,
                &[1, 6, 7, 8, 10, 12],
                &BTreeSet::new(),
                cycle as u32,
                |_| false,
            );
            assert_eq!(edits, vec![(cell, 1)]);
            for &(p, mat) in &edits {
                w.queue_transfer(voxel::Edit::put(p[0], p[1], p[2], mat));
            }
            w.flush_transfers();
            assert_eq!(w.material(cell[0], cell[1], cell[2]), 1);
            assert!(b.fragments.is_empty());
            assert!(e.wrecks.is_empty());
            assert_eq!(e.ledger.held(e.ground), 0);
            assert_eq!(
                e.ledger.sunk_and_initial().1,
                baseline_initial + cycle * amount,
                "rebake must not inflate Ledger::initial"
            );
            assert!(
                e.ledger.container_len() <= baseline_containers + 1,
                "retired debris container slot must be recycled"
            );
            assert!(e.balanced());

            // Simulate mining the re-baked voxel into a hauler (`credit_digs`),
            // then resetting the air cell for the next cycle.
            w.queue_transfer(voxel::Edit::put(cell[0], cell[1], cell[2], 0));
            w.flush_transfers();
            e.ledger.reveal(e.ground, amount);
            assert_eq!(e.ledger.transfer(e.ground, hauler, amount), amount);
            assert!(e.balanced());
        }
    }

    #[test]
    fn rebake_rejects_painted_non_natural_reclaimed_and_unsupported_pieces() {
        let mut w = test_world();
        w.flush();
        let mut e = test_economy();
        let t = test_tuning().blast;
        let mut b = Bursts::default();
        w.queue_transfer(voxel::Edit::put(20, 11, 20, 6));
        w.queue_transfer(voxel::Edit::put(20, 12, 20, 0));
        w.queue_transfer(voxel::Edit::put(22, 11, 20, 6));
        w.queue_transfer(voxel::Edit::put(22, 12, 20, 0));
        w.queue_transfer(voxel::Edit::put(24, 11, 20, 6));
        w.queue_transfer(voxel::Edit::put(24, 12, 20, 0));
        w.queue_transfer(voxel::Edit::put(26, 11, 20, 0));
        w.queue_transfer(voxel::Edit::put(26, 12, 20, 0));
        w.flush_transfers();

        let mut push_frag = |id: u64, x: u32, mat: u16, paint: Option<[u8; 3]>| {
            let held = e.ledger.create(matter::Kind::Debris, 0, u64::MAX);
            let amount = e.per_voxel(mat);
            e.ledger.reveal(e.ground, amount);
            e.ledger.transfer(e.ground, held, amount);
            b.fragments.push(Fragment {
                id,
                position: centre([x, 12, 20]),
                velocity: V3::ZERO,
                material: mat,
                paint,
                mm: voxel::unit::WORLD_MM,
                basis: IDENTITY,
                mass_g: 1200,
                count: 1,
                shape: 1,
                side: 1,
                chunk: None,
                held,
                resting: true,
            });
        };
        // 1: painted unit shard on soil material -> rejected
        push_frag(1, 20, 1, Some([0, 1, 0]));
        // 2: steel shard (`mat == 3`, not in `allowed_materials`) -> rejected
        push_frag(2, 22, 3, None);
        // 3: natural soil shard actively targeted by reclaim -> rejected
        push_frag(3, 24, 1, None);
        // 4: natural soil shard with air below (`y = 11` is air) -> rejected
        push_frag(4, 26, 1, None);

        let busy = BTreeSet::from([3u64]);
        let edits = b.drain_settled_natural_rebake(
            &w,
            &mut e,
            &t,
            0,
            64,
            &[1, 6, 7, 8, 10, 12],
            &busy,
            0,
            |_| false,
        );
        assert!(edits.is_empty());
        assert_eq!(b.fragments.len(), 4);
        assert!(e.balanced());
    }
}
