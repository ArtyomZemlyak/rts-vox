//! Sparse moving grains, shared gravity and bounded swept cellular paths.
//! A grain is still terrain, never a rigid-body entity or a render particle.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Grain {
    material: u16,
    speed: Fx,
    fraction: Fx,
}
struct Advance {
    to: Pos,
    grain: Option<Grain>,
}
impl Flow {
    pub(super) fn advance_grains(
        &mut self,
        w: &mut World,
        blocked: &impl Fn(Pos) -> bool,
        repose_bonus: &impl Fn(Pos) -> i32,
        tick: u32,
        record_moves: bool,
    ) -> Vec<(Pos, Pos, u16)> {
        self.scanned = 0;
        self.path_checks = 0;
        let size = [w.nx, w.ny, w.nz];
        let mut changes = BTreeMap::new();
        let mut visited = Positions::default();
        let mut moved_pairs = record_moves.then(Vec::new);
        let mut remaining = self.tuning.moves_per_tick;
        let mut checks = self.tuning.motion.path_checks_per_tick;
        // Moving cells get an early turn, while reserving discovery capacity
        // for newly unsupported neighbours. Neither queue can starve the other.
        let reserve = (remaining / 4).max(1).min(remaining.saturating_sub(1));
        let scans = self.tuning.scans_per_tick;
        let active_scans = (scans - scans / 4).max(1);
        let turns = self.active.len().min(self.tuning.motion.active_per_tick);
        for _ in 0..turns {
            if remaining <= reserve || self.scanned >= active_scans || checks == 0 {
                break;
            }
            let (p, grain) = self.active.pop_front().unwrap();
            self.scanned += 1;
            // An earlier column step already carried this old queue entry.
            // Its position may now hold the new leader; keep that marker.
            if visited.contains(&p) {
                continue;
            }
            self.active_motion.remove(&p);
            visited.insert(p);
            if read(w, &changes, p) != grain.material {
                continue; // An external edit replaced or removed this cell.
            }
            self.advance_one(
                w,
                &mut changes,
                p,
                grain,
                tick,
                blocked,
                repose_bonus,
                &mut checks,
                &mut remaining,
                &mut visited,
                &mut moved_pairs,
            );
        }
        let turns = self.queue.len();
        for _ in 0..turns {
            if self.scanned >= scans || remaining == 0 || checks == 0 {
                break;
            }
            let Some(mut work) = self.queue.pop_front() else {
                break;
            };
            while work.cursor < CELLS && self.scanned < scans && remaining > 0 && checks > 0 {
                let k = work.cursor;
                let p = [
                    work.tile[0] * SIDE + k % SIDE,
                    work.tile[1] * SIDE + k / SIDE % SIDE,
                    work.tile[2] * SIDE + k / (SIDE * SIDE),
                ];
                work.cursor += 1;
                self.scanned += 1;
                if !inside(p, size) {
                    continue;
                }
                let mat = read(w, &changes, p);
                if self.tuning.material(mat).is_none()
                    || visited.contains(&p)
                    || self.active_motion.contains_key(&p)
                {
                    continue;
                }
                if self.active.len() >= self.tuning.motion.active_cells {
                    self.tiles.insert_revisit(work.tile);
                    continue;
                }
                visited.insert(p);
                let grain = Grain {
                    material: mat,
                    speed: Fx::ZERO,
                    fraction: Fx::ZERO,
                };
                self.advance_one(
                    w,
                    &mut changes,
                    p,
                    grain,
                    tick,
                    blocked,
                    repose_bonus,
                    &mut checks,
                    &mut remaining,
                    &mut visited,
                    &mut moved_pairs,
                );
            }
            if work.cursor < CELLS {
                self.queue.push_back(work);
            } else if self.tiles.finish_tile(work.tile) {
                self.queue.push_back(Work {
                    tile: work.tile,
                    cursor: 0,
                });
            }
        }
        self.path_checks = self.tuning.motion.path_checks_per_tick - checks;
        if self.active_dirty {
            // Columns can absorb older individual entries that have not had
            // their turn. Keep only the current owner, including on snapshot.
            let mut seen = Positions::default();
            let mut live = VecDeque::new();
            while let Some(entry) = self.active.pop_back() {
                if self.active_motion.contains_key(&entry.0) && seen.insert(entry.0) {
                    live.push_front(entry);
                }
            }
            self.active = live;
            self.active_dirty = false;
        }
        apply(w, changes);
        moved_pairs.unwrap_or_default()
    }
    #[allow(clippy::too_many_arguments)]
    fn advance_one(
        &mut self,
        w: &World,
        changes: &mut BTreeMap<Pos, u16>,
        p: Pos,
        grain: Grain,
        tick: u32,
        blocked: &impl Fn(Pos) -> bool,
        bonus: &impl Fn(Pos) -> i32,
        checks: &mut u32,
        remaining: &mut u32,
        visited: &mut Positions,
        moved_pairs: &mut Option<Vec<(Pos, Pos, u16)>>,
    ) {
        let size = [w.nx, w.ny, w.nz];
        let pinned = blocked(p) || w.has_pending_dig(p[0], p[1], p[2]);
        if !pinned
            && self.advance_column(
                w,
                changes,
                p,
                grain,
                blocked,
                checks,
                remaining,
                visited,
                moved_pairs,
            )
        {
            return;
        }
        let result = if pinned {
            Advance {
                to: p,
                grain: Some(Grain {
                    speed: Fx::ZERO,
                    fraction: Fx::ZERO,
                    ..grain
                }),
            }
        } else {
            self.sweep(w, changes, p, grain, tick, blocked, bonus, checks)
        };
        if result.to != p {
            // One conservative transfer for the whole swept path; intermediate
            // empty cells need collision reads, not edits/remeshing events.
            move_cell(changes, p, result.to, grain.material);
            if let Some(pairs) = moved_pairs.as_mut() {
                pairs.push((p, result.to, grain.material));
            }
            *remaining -= 1;
            self.moved += 1;
            self.wake(p, size);
            self.wake(result.to, size);
            visited.insert(result.to);
            // If an external edit cleared `result.to` while an older queue entry
            // for `result.to` is still unpopped in `self.active`, mark `active`
            // dirty so compaction drops the stale owner (and avoids duplicates).
            if self.active_motion.remove(&result.to).is_some() {
                self.active_dirty = true;
            }
        }
        if let Some(grain) = result.grain {
            if self
                .active_motion
                .insert(result.to, (grain.speed, grain.fraction))
                .is_some()
            {
                self.active_dirty = true;
            }
            self.active.push_back((result.to, grain));
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn sweep(
        &self,
        w: &World,
        changes: &BTreeMap<Pos, u16>,
        p: Pos,
        mut grain: Grain,
        tick: u32,
        blocked: &impl Fn(Pos) -> bool,
        bonus: &impl Fn(Pos) -> i32,
        checks: &mut u32,
    ) -> Advance {
        let max_steps = self.tuning.motion.max_steps;
        grain.speed = grain
            .speed
            .add(self.gravity)
            .min(Fx::from_int(max_steps as i32));
        // Dry sand flows readily down an exposed slope. Accelerate its
        // supported lateral motion without changing free-fall gravity or the
        // behaviour of cohesive and wet soil. The destination still checks
        // each swept cell and the same shared work budgets apply.
        let supported_sand = grain.material == 10 && p[1] > 1 && {
            let below = [p[0], p[1] - 1, p[2]];
            !is_air(w, changes, below)
                || w.has_pending_dig(below[0], below[1], below[2])
                || blocked(below)
        };
        let travel = if supported_sand && bonus(p) <= 0 {
            grain.speed.add(grain.speed)
        } else {
            grain.speed
        };
        grain.fraction = grain.fraction.add(travel);
        let steps = (grain.fraction.to_int_trunc().max(0) as u32).min(max_steps);
        let drop = self.tuning.material(grain.material).unwrap().repose_drop as i32;
        let mut to = p;
        for i in 0..steps.max(1) {
            let repose = (drop + bonus(to)).max(1) as u32;
            match destination(w, changes, to, repose, tick, blocked, checks) {
                Ok(Some(next)) if i < steps => {
                    to = next;
                    grain.fraction = grain.fraction.sub(Fx::ONE);
                }
                Ok(Some(_)) => break, // Subvoxel motion accumulates before the first transfer.
                Ok(None) => return Advance { to, grain: None }, // Supported: friction dissipates motion.
                Err(()) => {
                    grain.fraction = grain.fraction.min(Fx::ONE);
                    break;
                } // Resume without exceeding the shared path budget.
            }
        }
        // High-speed sand can accumulate more distance than one bounded
        // sweep can consume. Keep the remainder within the same limit that
        // the motion snapshot loader accepts.
        grain.fraction = grain.fraction.min(Fx::from_int(max_steps as i32 * 2));
        Advance {
            to,
            grain: Some(grain),
        }
    }
    pub fn has_motion(&self) -> bool {
        !self.active.is_empty()
    }
    /// Exact active columns for read-only presentation, streamed without a world scan.
    pub fn diagnostic_motion<'a>(&'a self, w: &'a World) -> impl Iterator<Item = (Pos, Fx)> + 'a {
        self.active.iter().flat_map(move |&(at, grain)| {
            (at[1]..w.ny)
                .map(move |y| [at[0], y, at[2]])
                .take_while(move |p| {
                    self.tuning.material(w.material(p[0], p[1], p[2])).is_some()
                        && (p[1] == at[1] || !self.active_motion.contains_key(p))
                })
                .map(move |p| (p, grain.speed))
        })
    }
    pub fn motion_at(&self, w: &World, mut p: Pos) -> Option<(Fx, Fx)> {
        if self.active.is_empty() {
            return None;
        }
        loop {
            self.tuning.material(w.material(p[0], p[1], p[2]))?;
            if let Some(&motion) = self.active_motion.get(&p) {
                return Some(motion);
            }
            if p[1] == 0 {
                return None;
            }
            p[1] -= 1;
        }
    }
    pub fn save_motion(&self, b: &mut Blob) {
        b.u32(self.active.len() as u32);
        for (p, grain) in &self.active {
            for &v in p {
                b.u32(v);
            }
            b.u16(grain.material);
            b.fx(grain.speed);
            b.fx(grain.fraction);
        }
    }
    pub fn load_motion(&mut self, s: &mut Scan, size: Pos) -> Option<()> {
        self.active.clear();
        self.active_motion.clear();
        let count = s.u32() as usize;
        if count > self.tuning.motion.active_cells || count > s.left() / 30 {
            return None;
        }
        let limit = Fx::from_int(self.tuning.motion.max_steps as i32);
        for _ in 0..count {
            let p = std::array::from_fn(|_| s.u32());
            let grain = Grain {
                material: s.u16(),
                speed: s.fx(),
                fraction: s.fx(),
            };
            if !inside(p, size)
                || self.tuning.material(grain.material).is_none()
                || grain.speed < Fx::ZERO
                || grain.speed > limit
                || grain.fraction < Fx::ZERO
                || grain.fraction > limit.add(limit)
                || self
                    .active_motion
                    .insert(p, (grain.speed, grain.fraction))
                    .is_some()
            {
                return None;
            }
            self.active.push_back((p, grain));
        }
        s.ok().then_some(())
    }
    #[cfg(test)]
    pub fn save(&self, b: &mut Blob) {
        self.save_legacy(b);
        self.save_motion(b);
    }
    #[cfg(test)]
    pub fn load(&mut self, s: &mut Scan, size: Pos) -> Option<()> {
        self.load_legacy(s, size)?;
        self.load_motion(s, size)
    }
}

#[path = "range_granular_columns.rs"]
mod columns;

#[inline]
fn is_air(w: &World, changes: &BTreeMap<Pos, u16>, p: Pos) -> bool {
    let air = changes
        .get(&p)
        .map_or_else(|| !w.solid(p[0], p[1], p[2]), |&m| m == 0);
    debug_assert_eq!(air, read(w, changes, p) == 0);
    air
}
fn free(
    w: &World,
    changes: &BTreeMap<Pos, u16>,
    p: Pos,
    blocked: &impl Fn(Pos) -> bool,
    checks: &mut u32,
) -> Result<bool, ()> {
    if *checks == 0 {
        return Err(());
    }
    *checks -= 1;
    Ok(!w.on_frame(p[0], p[1], p[2])
        && is_air(w, changes, p)
        && !w.has_pending_dig(p[0], p[1], p[2])
        && !blocked(p))
}
fn destination(
    w: &World,
    changes: &BTreeMap<Pos, u16>,
    p: Pos,
    drop: u32,
    tick: u32,
    blocked: &impl Fn(Pos) -> bool,
    checks: &mut u32,
) -> Result<Option<Pos>, ()> {
    if w.on_frame(p[0], p[1], p[2]) || p[1] <= 1 {
        return Ok(None);
    }
    let below = [p[0], p[1] - 1, p[2]];
    if free(w, changes, below, blocked, checks)? {
        return Ok(Some(below));
    }
    let size = [w.nx, w.ny, w.nz];
    // Deterministic per-cell/tick rotation eliminates systematic -Z/-X cone skew.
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
            if !inside(side, size) || !free(w, changes, side, blocked, checks)? {
                continue;
            }
            let mut open = true;
            for n in 1..=drop {
                if !free(w, changes, [side[0], side[1] - n, side[2]], blocked, checks)? {
                    open = false;
                    break;
                }
            }
            if open {
                return Ok(Some([side[0], side[1] - 1, side[2]]));
            }
        }
    }
    // 8-way isotropic repose: diagonal slides require ceil(drop * sqrt(2))
    // vertical clearance and at least one open orthogonal corner flank so grains
    // never clip diagonally through sealed walls.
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
            let corner_open = free(w, changes, flank_x, blocked, checks)?
                || free(w, changes, flank_z, blocked, checks)?;
            if !corner_open || !free(w, changes, side, blocked, checks)? {
                continue;
            }
            let mut open = true;
            for n in 1..=diag_drop {
                if !free(w, changes, [side[0], side[1] - n, side[2]], blocked, checks)? {
                    open = false;
                    break;
                }
            }
            if open {
                return Ok(Some([side[0], side[1] - 1, side[2]]));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Empty;
    impl voxel::Generator for Empty {
        fn material(&self, _: u32, _: u32, _: u32) -> u16 {
            0
        }
    }
    #[test]
    fn fast_supported_sand_never_produces_an_unloadable_motion_remainder() {
        let w = World::new(64, 64, 64, 1024, Box::new(Empty));
        let flow = Flow::new();
        let grain = Grain {
            material: 10,
            speed: Fx::from_int(8),
            fraction: Fx::from_int(16),
        };
        let mut checks = 1000;
        let result = flow.sweep(
            &w,
            &BTreeMap::new(),
            [30, 30, 30],
            grain,
            0,
            &|p| p == [30, 29, 30],
            &|_| 0,
            &mut checks,
        );
        let next = result.grain.expect("moving sand");
        assert!(next.fraction <= Fx::from_int(flow.tuning.motion.max_steps as i32 * 2));
    }

    #[test]
    fn granular_destination_is_isotropic_and_respects_diagonal_corner_walls() {
        let mut w = World::new(32, 32, 32, 1024, Box::new(Empty));
        // Solid floor at y=4, pedestal at [16, 5, 16], grain at [16, 6, 16].
        for x in 10..=22 {
            for z in 10..=22 {
                w.queue_transfer(Edit::put(x, 4, z, 6));
            }
        }
        w.queue_transfer(Edit::put(16, 5, 16, 6));
        w.flush_transfers();
        // With all 4 orthogonal directions open, tick rotation visits all 4 directions
        // instead of always picking -Z.
        let mut seen_dirs = std::collections::BTreeSet::new();
        for tick in 0..32 {
            let mut checks = 1000;
            let dst = destination(&w, &BTreeMap::new(), [16, 6, 16], 1, tick, &|_| false, &mut checks)
                .unwrap()
                .expect("open slide");
            seen_dirs.insert([dst[0] as i32 - 16, dst[2] as i32 - 16]);
        }
        assert_eq!(seen_dirs.len(), 4, "all 4 orthogonal directions must be visited across ticks");
        // Now block all 4 orthogonal side-floor cells (y=5) so orthogonal drop=1 fails,
        // leaving diagonal drop=2 open with open flanks -> diagonal slide succeeds!
        for d in [[-1, 0], [1, 0], [0, -1], [0, 1]] {
            w.queue_transfer(Edit::put((16 + d[0]) as u32, 5, (16 + d[1]) as u32, 6));
        }
        // Raise grain to y=7 (pedestal y=6, ortho shoulders y=6) so diag_drop=2 clears down to y=5.
        w.queue_transfer(Edit::put(16, 6, 16, 6));
        for d in [[-1, 0], [1, 0], [0, -1], [0, 1]] {
            w.queue_transfer(Edit::put((16 + d[0]) as u32, 6, (16 + d[1]) as u32, 6));
        }
        w.flush_transfers();
        let mut checks = 1000;
        let diag_dst = destination(&w, &BTreeMap::new(), [16, 7, 16], 1, 0, &|_| false, &mut checks)
            .unwrap()
            .expect("diagonal slide must trigger when orthogonal shoulders hold");
        assert_eq!(diag_dst[0].abs_diff(16), 1);
        assert_eq!(diag_dst[2].abs_diff(16), 1);
        // Sealing both orthogonal flanks at y=7 blocks diagonal wall-clipping!
        for d in [[-1, 0], [1, 0], [0, -1], [0, 1]] {
            w.queue_transfer(Edit::put((16 + d[0]) as u32, 7, (16 + d[1]) as u32, 6));
        }
        w.flush_transfers();
        let mut checks = 1000;
        assert_eq!(
            destination(&w, &BTreeMap::new(), [16, 7, 16], 1, 0, &|_| false, &mut checks).unwrap(),
            None,
            "grain must never clip diagonally through a sealed corner"
        );
    }

    #[test]
    fn sweeping_into_cleared_stale_active_cell_compacts_duplicates_and_roundtrips() {
        let mut w = World::new(32, 32, 32, 1024, Box::new(Empty));
        // Grain A at [16, 12, 16] falling toward [16, 11, 16], where an older
        // unpopped stale active entry for [16, 11, 16] remains after an external dig.
        w.queue_transfer(Edit::put(16, 12, 16, 10));
        w.flush_transfers();
        let mut flow = Flow::new();
        let falling = Grain {
            material: 10,
            speed: Fx::from_int(1),
            fraction: Fx::ZERO,
        };
        let stale = Grain {
            material: 10,
            speed: Fx::from_int(2),
            fraction: Fx::ZERO,
        };
        // Order A before stale B and cap `active_per_tick = 1` so A sweeps into
        // B's position before B is popped.
        flow.tuning.motion.active_per_tick = 1;
        flow.active.push_back(([16, 12, 16], falling));
        flow.active_motion
            .insert([16, 12, 16], (falling.speed, falling.fraction));
        flow.active.push_back(([16, 11, 16], stale));
        flow.active_motion
            .insert([16, 11, 16], (stale.speed, stale.fraction));
        flow.step(&mut w, |_| false);
        // Must have compacted duplicate `[16, 11, 16]` so save/load succeeds.
        let mut blob = Blob::new();
        flow.save(&mut blob);
        let mut restored = Flow::new();
        assert!(
            restored.load(&mut Scan::new(&blob.v), [32, 32, 32]).is_some(),
            "duplicate active position must be compacted so motion snapshot loads cleanly"
        );
        assert_eq!(restored.active.len(), 1);
    }
}
