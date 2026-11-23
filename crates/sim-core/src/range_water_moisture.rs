//! Absorption and phase bookkeeping share the exact liquid volume ledger.
use super::*;
use crate::heat::Heat;
impl Water {
    pub(crate) fn remaining_absorption(&self, p: Pos) -> u64 {
        (u64::from(self.amount(p)) * u64::from(self.tuning.evaporation_heat)).saturating_sub(
            u64::from(self.thermal_remainder.get(&p).copied().unwrap_or(0)),
        )
    }
    /// Collect water cells inside a laser halo tube without X-slab starvation
    /// or low-X bias. Columns outside the beam's XZ strip are skipped, and
    /// survivors are ranked by closest distance to the beam axis.
    /// `a`, `d`, `length2` are in sixteenths of a voxel; `radius_voxels` is in voxels.
    pub(crate) fn thermal_beam(
        &self,
        a: [i64; 3],
        d: [i64; 3],
        length2: i64,
        radius_voxels: i32,
        size: Pos,
        limit: usize,
    ) -> Vec<Pos> {
        let radius = i64::from(radius_voxels) * 16;
        if self.cells.is_empty() || limit == 0 || radius <= 0 || length2 <= 0 {
            return Vec::new();
        }
        let r2 = radius * radius;
        let b = [a[0] + d[0], a[1] + d[1], a[2] + d[2]];
        let lo = std::array::from_fn::<_, 3, _>(|i| {
            ((a[i].min(b[i]) - radius - 8).div_euclid(16)).max(0) as u32
        });
        let hi = std::array::from_fn::<_, 3, _>(|i| {
            ((a[i].max(b[i]) + radius - 8).div_euclid(16) + 1)
                .clamp(0, i64::from(size[i].saturating_sub(1))) as u32
        });
        if (0..3).any(|i| lo[i] > hi[i]) {
            return Vec::new();
        }
        let max_scan = self.tuning.checks_per_tick.max(limit * 8);
        let mut scanned = 0usize;
        let mut candidates: Vec<(i64, u64, Pos)> = Vec::new();
        let dx = d[0];
        let xz_len2 = d[0] * d[0] + d[2] * d[2];
        'scan: for x in lo[0]..=hi[0] {
            let cx = i64::from(x) * 16 + 8;
            // Tight z/y bounds from intersecting the beam with this x slice.
            let (z_lo, z_hi, y_lo, y_hi) = if dx != 0 {
                let (mut t0, mut t1) = (cx - radius - a[0], cx + radius - a[0]);
                if dx < 0 {
                    std::mem::swap(&mut t0, &mut t1);
                }
                let adx = dx.abs();
                let u0 = (t0 * if dx < 0 { -1 } else { 1 }).clamp(0, adx);
                let u1 = (t1 * if dx < 0 { -1 } else { 1 }).clamp(0, adx);
                if u0 > u1 {
                    continue;
                }
                let span_axis = |axis: usize| {
                    let v0 = a[axis] + d[axis] * u0 / adx;
                    let v1 = a[axis] + d[axis] * u1 / adx;
                    let mn = ((v0.min(v1) - radius - 8).div_euclid(16))
                        .clamp(i64::from(lo[axis]), i64::from(hi[axis])) as u32;
                    let mx = ((v0.max(v1) + radius - 8).div_euclid(16) + 1)
                        .clamp(i64::from(lo[axis]), i64::from(hi[axis])) as u32;
                    (mn, mx)
                };
                let (zl, zh) = span_axis(2);
                let (yl, yh) = span_axis(1);
                (zl, zh, yl, yh)
            } else {
                (lo[2], hi[2], lo[1], hi[1])
            };
            if z_lo > z_hi || y_lo > y_hi {
                continue;
            }
            for z in z_lo..=z_hi {
                let qx = cx - a[0];
                let qz = i64::from(z) * 16 + 8 - a[2];
                if xz_len2 > 0 {
                    let dot_xz = (qx * d[0] + qz * d[2]).clamp(0, xz_len2);
                    let px = qx - d[0] * dot_xz / xz_len2;
                    let pz = qz - d[2] * dot_xz / xz_len2;
                    if px * px + pz * pz >= r2 {
                        continue;
                    }
                } else if qx * qx + qz * qz >= r2 {
                    continue;
                }
                let mut stop = false;
                self.cells.for_each_in_column(x, z, y_lo, y_hi, |p, _| {
                    if scanned >= max_scan {
                        stop = true;
                        return false;
                    }
                    scanned += 1;
                    let q = [qx, i64::from(p[1]) * 16 + 8 - a[1], qz];
                    let dot = (q[0] * d[0] + q[1] * d[1] + q[2] * d[2]).clamp(0, length2);
                    let dist2 = (0..3)
                        .map(|i| (q[i] - d[i] * dot / length2).pow(2))
                        .sum::<i64>();
                    if dist2 < r2 {
                        candidates.push((dist2, linear(p, size), p));
                    }
                    true
                });
                if stop {
                    break 'scan;
                }
            }
        }
        candidates.sort_unstable_by_key(|&(d2, lin, _)| (d2, lin));
        candidates.truncate(limit);
        candidates.into_iter().map(|(_, _, p)| p).collect()
    }
    /// Consume heat at an exposed water cell. The returned heat is absorbed;
    /// vapour stays in the same conserved volume ledger as liquid and moisture.
    pub(crate) fn absorb_heat(&mut self, p: Pos, heat: u32, size: Pos) -> u32 {
        let amount = self.amount(p);
        if amount == 0 || heat == 0 {
            return 0;
        }
        let previous = self.thermal_remainder.remove(&p).unwrap_or(0);
        let total = u64::from(previous) + u64::from(heat);
        let latent = u64::from(self.tuning.evaporation_heat);
        let n = u64::from(amount).min(total / latent) as u32;
        if n > 0 {
            self.set(p, amount - n);
            self.vapor += u64::from(n);
            self.record_vapor(p, n);
            self.wake_near(p, size);
        }
        if n < amount {
            let remainder = (total % latent) as u32;
            if remainder > 0 {
                self.thermal_remainder.insert(p, remainder);
            }
            heat
        } else {
            (u64::from(amount) * latent)
                .saturating_sub(u64::from(previous))
                .min(u64::from(heat)) as u32
        }
    }
    pub(super) fn take_moving_heat(&mut self, p: Pos, moved: u32) -> u32 {
        let amount = self.amount(p);
        let heat = self.thermal_remainder.remove(&p).unwrap_or(0);
        if heat == 0 || amount == 0 {
            return 0;
        }
        let share = if moved >= amount {
            heat
        } else {
            (u64::from(heat) * u64::from(moved) / u64::from(amount)) as u32
        };
        if heat > share {
            self.thermal_remainder.insert(p, heat - share);
        }
        share
    }
    pub(crate) fn has_thermal_remainder(&self) -> bool {
        !self.thermal_remainder.is_empty()
    }
    pub(crate) fn save_thermal_remainder(&self, b: &mut Blob) {
        b.u32(self.thermal_remainder.len() as u32);
        for (&p, &heat) in &self.thermal_remainder {
            for v in p {
                b.u32(v);
            }
            b.u32(heat);
        }
    }
    pub(crate) fn load_thermal_remainder(&mut self, s: &mut Scan, size: Pos) -> Option<()> {
        self.thermal_remainder.clear();
        let count = s.u32() as usize;
        if count > self.cells.len() || count > s.left() / 16 {
            return None;
        }
        let mut last = None;
        for _ in 0..count {
            let p = std::array::from_fn(|_| s.u32());
            let h = s.u32();
            if !inside(p, size)
                || self.amount(p) == 0
                || h == 0
                || h >= self.tuning.evaporation_heat
                || last.is_some_and(|q| q >= p)
            {
                return None;
            }
            self.thermal_remainder.insert(p, h);
            last = Some(p);
        }
        s.ok().then_some(())
    }
    fn record_vapor(&mut self, p: Pos, n: u32) {
        if let Some(last) = self.vapor_events.last_mut().filter(|e| e.0 == p) {
            last.1 = last.1.saturating_add(n);
        } else if self.vapor_events.len() < 32 {
            self.vapor_events.push((p, n));
        }
    }
    /// A bounded thermal flash over existing water, without scanning empty
    /// world volume. A solid wall blocks the ray; the per-event work limit
    /// bounds the approximation for large pools and explosions.
    pub(crate) fn absorb_radial_heat(&mut self, w: &World, at: [i32; 3], radius: i32, heat: u32) {
        if self.cells.is_empty() || radius <= 0 || heat == 0 {
            return;
        }
        let radius = i64::from(radius);
        let r2 = radius * radius;
        let size = [w.nx, w.ny, w.nz];
        let max_scan = self.tuning.checks_per_tick;
        let mut scanned = 0usize;
        let mut candidates: Vec<(Pos, [i64; 3], i64)> = Vec::new();
        // Visit columns in expanding square rings around `at` so remote water
        // in the same X-slab cannot starve evaporation at the epicentre, then
        // rank survivors radially by `(d2, linear)`.
        let mut visit_col = |dx: i64, dz: i64| -> bool {
            let xz2 = dx * dx + dz * dz;
            if xz2 >= r2 {
                return true;
            }
            let x = i64::from(at[0]) + dx;
            let z = i64::from(at[2]) + dz;
            if x < 0 || z < 0 || x >= i64::from(w.nx) || z >= i64::from(w.nz) {
                return true;
            }
            let y_reach = (r2 - xz2 - 1).isqrt();
            let y0 = (i64::from(at[1]) - y_reach).max(0) as u32;
            let y1 = (i64::from(at[1]) + y_reach)
                .min(i64::from(w.ny.saturating_sub(1)))
                .max(0) as u32;
            if y0 > y1 {
                return true;
            }
            self.cells
                .for_each_in_column(x as u32, z as u32, y0, y1, |p, _| {
                    if scanned >= max_scan {
                        return false;
                    }
                    scanned += 1;
                    let dy = i64::from(p[1]) - i64::from(at[1]);
                    let d2 = xz2 + dy * dy;
                    if d2 < r2 {
                        candidates.push((p, [dx, dy, dz], d2));
                    }
                    true
                });
            scanned < max_scan
        };
        if visit_col(0, 0) {
            'rings: for ring in 1..=radius {
                if ring * ring >= r2 {
                    break;
                }
                for s in -ring..=ring {
                    if !visit_col(s, -ring) || !visit_col(s, ring) {
                        break 'rings;
                    }
                }
                for s in (-ring + 1)..ring {
                    if !visit_col(-ring, s) || !visit_col(ring, s) {
                        break 'rings;
                    }
                }
            }
        }
        candidates.sort_unstable_by_key(|&(p, _, d2)| (d2, linear(p, size)));
        candidates.truncate(self.tuning.moisture_checks);
        let mut rays = self.tuning.moisture_checks.saturating_mul(8);
        for (p, d, d2) in candidates {
            let steps = d.iter().map(|v| v.abs()).max().unwrap_or(0) as usize;
            if steps.saturating_sub(1) > rays {
                continue;
            }
            let mut visible = true;
            for i in 1..steps {
                rays -= 1;
                let q = std::array::from_fn::<_, 3, _>(|a| {
                    i64::from(at[a]) + d[a] * i as i64 / steps as i64
                });
                if q.iter().any(|v| *v < 0)
                    || (0..3).any(|a| q[a] >= i64::from([w.nx, w.ny, w.nz][a]))
                    || w.solid(q[0] as u32, q[1] as u32, q[2] as u32)
                {
                    visible = false;
                    break;
                }
            }
            if visible {
                let dose = (u64::from(heat) * (r2 - d2) as u64 / r2 as u64) as u32;
                self.absorb_heat(p, dose, [w.nx, w.ny, w.nz]);
            }
        }
    }
    pub fn has_wet(&self) -> bool {
        !self.wet.is_empty()
    }
    pub fn moisture(&self, p: Pos) -> u32 {
        self.wet.get(&p).map_or(0, |v| v.1)
    }
    /// Carry pore moisture when a wet grain moves `from -> to`.
    /// Removes stale moisture at `from` immediately (preventing ghost-moisture
    /// erosion locks) while respecting `max_cells` / `max_cell_units` / brick
    /// caps and never spilling free liquid into a solid cell.
    pub(in crate::blast) fn transfer_wet(
        &mut self,
        w: &World,
        from: Pos,
        to: Pos,
        mat: u16,
        from_vacated: bool,
        size: Pos,
    ) {
        let Some((prev_mat, amount)) = self.wet.remove(&from) else {
            return;
        };
        self.wet_changed.push(from);
        if amount == 0 {
            return;
        }
        let mut kept = 0u32;
        if let Some(porous) = self.tuning.porous.iter().find(|v| v.material == mat) {
            let can_add_to = self.wet.contains_key(&to) || self.wet.len() < self.tuning.max_cells;
            if can_add_to && self.wet.get(&to).is_none_or(|&(m, _)| m == mat) {
                let existing = self.wet.get(&to).map_or(0, |&(_, n)| n);
                let room = porous.capacity.saturating_sub(existing);
                kept = amount.min(room);
                if kept > 0 {
                    self.wet.insert(to, (mat, existing + kept));
                    self.wet_changed.push(to);
                }
            }
        }
        let mut excess = amount - kept;
        if excess == 0 {
            return;
        }
        // In column free-fall shifts, a mid-column `from` now holds the grain
        // shifted from above; spill excess pore water at the topmost vacated
        // air cell above it instead of inside solid rock.
        let release = if from_vacated {
            Some(from)
        } else {
            let max_y = size[1].saturating_sub(1);
            (from[1] + 1..max_y)
                .map(|y| [from[0], y, from[2]])
                .find(|&q| !w.solid(q[0], q[1], q[2]) && !w.on_frame(q[0], q[1], q[2]))
        };
        if let Some(at) = release {
            let cur = self.amount(at);
            let brick_cap = self.brick_cap();
            let can_open = cur > 0
                || (self.cells.len() < self.tuning.max_cells
                    && self.cells.can_insert(at, brick_cap));
            if can_open {
                let n = excess.min(self.tuning.max_cell_units.saturating_sub(cur));
                if n > 0 {
                    self.absorbed -= u64::from(n);
                    self.set(at, cur + n);
                    self.wake_near(at, size);
                    excess -= n;
                }
            }
        }
        if excess > 0 {
            if self.wet.len() < self.tuning.max_cells {
                // Keep unreleasable excess in `wet[from]` so `dry()` releases it
                // once a free-water slot opens, matching `dry()`'s cap handling.
                self.wet.insert(from, (prev_mat, excess));
                self.wet_changed.push(from);
            } else {
                // Both `cells` and `wet` are at hard capacity: conserve exact
                // total volume in the vapour ledger so saves remain loadable.
                self.absorbed -= u64::from(excess);
                self.vapor += u64::from(excess);
            }
        }
    }
    /// Read-only wet cells for bounded diagnostic presentation.
    pub fn diagnostic_wet_cells(&self) -> impl Iterator<Item = (Pos, u16, u32)> + '_ {
        self.wet.iter().map(|(&p, &(mat, amount))| (p, mat, amount))
    }
    pub fn repose_bonus(&self, p: Pos) -> i32 {
        let Some(&(mat, n)) = self.wet.get(&p) else {
            return 0;
        };
        self.tuning
            .porous
            .iter()
            .find(|v| v.material == mat)
            .map_or(0, |v| {
                if n >= v.capacity / 2 {
                    v.repose_bonus
                } else {
                    0
                }
            })
    }
    pub(super) fn absorb(&mut self, w: &World, p: Pos, size: Pos) {
        for d in DIRS {
            if self.amount(p) == 0 {
                break;
            }
            let Some(q) = neighbour(p, d, size) else {
                continue;
            };
            let mat = w.material(q[0], q[1], q[2]);
            let Some(porous) = self.tuning.porous.iter().find(|v| v.material == mat) else {
                continue;
            };
            if !self.wet.contains_key(&q) && self.wet.len() >= self.tuning.max_cells {
                continue;
            }
            let old = self.moisture(q);
            let n = porous
                .capacity
                .saturating_sub(old)
                .min(porous.rate)
                .min(self.amount(p));
            if n == 0 {
                continue;
            }
            self.set(p, self.amount(p) - n);
            self.wet.insert(q, (mat, old + n));
            self.absorbed += u64::from(n);
            self.wet_changed.push(q);
            self.wake(p);
        }
    }
    /// Capillary equalisation reads only the beginning-of-phase moisture.
    /// At most six neighbours per scheduled source, never a scan of the map.
    /// New wet cells cannot propagate again until a later step.
    fn wick(&mut self, w: &World, sources: &[Pos]) -> usize {
        if self.tuning.capillary_units == 0 {
            return 0;
        }
        let mut transfers = Vec::new();
        let mut checks = 0;
        let size = [w.nx, w.ny, w.nz];
        for &p in sources {
            let Some(&(mat, amount)) = self.wet.get(&p) else {
                continue;
            };
            if w.material(p[0], p[1], p[2]) != mat {
                continue;
            }
            let Some(source) = self.tuning.porous.iter().find(|v| v.material == mat) else {
                continue;
            };
            let mut available = amount;
            for d in DIRS {
                checks += 1;
                let Some(q) = neighbour(p, d, size) else {
                    continue;
                };
                let target_mat = w.material(q[0], q[1], q[2]);
                let Some(target) = self.tuning.porous.iter().find(|v| v.material == target_mat)
                else {
                    continue;
                };
                let old = match self.wet.get(&q) {
                    Some(&(wet_mat, n)) if wet_mat == target_mat => n,
                    Some(_) => continue, // The removed material must release its own water first.
                    None => 0,
                };
                // Equal saturation, not equal volume: materials have different capacities.
                let excess = (u64::from(amount) * u64::from(target.capacity))
                    .saturating_sub(u64::from(old) * u64::from(source.capacity));
                let equalise = excess / (u64::from(source.capacity) + u64::from(target.capacity));
                let n = equalise
                    .min(u64::from(
                        source
                            .rate
                            .min(target.rate)
                            .min(self.tuning.capillary_units),
                    ))
                    .min(u64::from(available)) as u32;
                if n > 0 {
                    transfers.push((p, q, target_mat, target.capacity, n));
                    available -= n;
                }
            }
        }
        // Serial commit resolves competing destinations in stable source/face order.
        for (p, q, target_mat, capacity, n) in transfers {
            if !self.wet.contains_key(&q) && self.wet.len() >= self.tuning.max_cells {
                continue;
            }
            let Some(&(mat, amount)) = self.wet.get(&p) else {
                continue;
            };
            let old = self.moisture(q);
            let n = n.min(amount).min(capacity.saturating_sub(old));
            if n == 0 {
                continue;
            }
            if n == amount {
                self.wet.remove(&p);
            } else {
                self.wet.insert(p, (mat, amount - n));
            }
            self.wet.insert(q, (target_mat, old + n));
            self.wet_changed.extend([p, q]);
            // absorbed is unchanged: both cells remain in the same reservoir.
        }
        checks
    }
    pub(super) fn dry(&mut self, w: &World) {
        use std::ops::Bound::{Excluded, Unbounded};
        let start = self.wet_cursor;
        let positions: Vec<_> = self
            .wet
            .range((start.map_or(Unbounded, Excluded), Unbounded))
            .chain(
                self.wet
                    .iter()
                    .take_while(|(p, _)| start.is_some_and(|s| **p <= s)),
            )
            .take(self.tuning.moisture_checks)
            .map(|(&p, _)| p)
            .collect();
        self.wick(w, &positions);
        for p in positions {
            self.wet_cursor = Some(p);
            let Some(&(mat, amount)) = self.wet.get(&p) else {
                continue;
            };
            if w.material(p[0], p[1], p[2]) != mat {
                // Detached grains release pore water at their source. It is
                // not silently carried by a different material or destroyed.
                if self.amount(p) == 0
                    && (self.cells.len() >= self.tuning.max_cells
                        || !self.cells.can_insert(p, self.brick_cap()))
                {
                    continue;
                }
                let n = amount.min(self.tuning.max_cell_units - self.amount(p));
                self.set(p, self.amount(p) + n);
                self.absorbed -= u64::from(n);
                if n == amount {
                    self.wet.remove(&p);
                } else {
                    self.wet.insert(p, (mat, amount - n));
                }
                self.wake_near(p, [w.nx, w.ny, w.nz]);
                self.wet_changed.push(p);
            } else {
                let exposed = DIRS.iter().any(|&d| {
                    neighbour(p, d, [w.nx, w.ny, w.nz])
                        .is_some_and(|q| !w.solid(q[0], q[1], q[2]) && self.amount(q) == 0)
                });
                let n = if exposed {
                    amount.min(self.tuning.drying_units)
                } else {
                    0
                };
                self.absorbed -= u64::from(n);
                self.vapor += u64::from(n);
                if n == amount {
                    self.wet.remove(&p);
                } else {
                    self.wet.insert(p, (mat, amount - n));
                }
                if n > 0 {
                    self.wet_changed.push(p);
                }
            }
        }
    }
    /// Bounded heat contact: pore water and neighbouring liquid spend real
    /// volume on cooling. Vapour remains counted; gas transport is separate.
    pub fn cool(&mut self, w: &World, heat: &mut Heat, mats: &Registry) {
        for p in heat.batch_after(self.thermal_cursor, self.tuning.moisture_checks) {
            self.thermal_cursor = Some(p);
            let mut left = heat.cell(p).heat / self.tuning.evaporation_heat;
            if left == 0 {
                continue;
            }
            let mut used = 0;
            if let Some(&(mat, n)) = self.wet.get(&p) {
                let take = n.min(left);
                if take > 0 {
                    self.record_vapor(p, take);
                }
                left -= take;
                used += take;
                self.absorbed -= u64::from(take);
                if take == n {
                    self.wet.remove(&p);
                } else {
                    self.wet.insert(p, (mat, n - take));
                }
                self.wet_changed.push(p);
            }
            for d in DIRS {
                let Some(q) = neighbour(p, d, [w.nx, w.ny, w.nz]) else {
                    continue;
                };
                let take = self.amount(q).min(left);
                if take == 0 {
                    continue;
                }
                self.set(q, self.amount(q) - take);
                self.wake_near(q, [w.nx, w.ny, w.nz]);
                self.record_vapor(q, take);
                used += take;
                left -= take;
            }
            if used > 0 {
                self.vapor += u64::from(used);
                let kindling = mats
                    .get(w.material(p[0], p[1], p[2]))
                    .map_or(0, |m| m.kindling);
                heat.quench(p, used * self.tuning.evaporation_heat, kindling);
            }
        }
    }
    pub(super) fn save_moisture(&self, b: &mut Blob) {
        b.u64(self.vapor);
        for cursor in [self.wet_cursor, self.thermal_cursor] {
            b.bool(cursor.is_some());
            if let Some(p) = cursor {
                for v in p {
                    b.u32(v);
                }
            }
        }
        b.u32(self.wet.len() as u32);
        for (&p, &(mat, n)) in &self.wet {
            for v in p {
                b.u32(v);
            }
            b.u16(mat);
            b.u32(n);
        }
    }
    pub(super) fn load_moisture(&mut self, s: &mut Scan, size: Pos) -> Option<()> {
        self.vapor = s.u64();
        for cursor in [&mut self.wet_cursor, &mut self.thermal_cursor] {
            if s.bool() {
                let p = std::array::from_fn(|_| s.u32());
                if !inside(p, size) {
                    return None;
                }
                *cursor = Some(p);
            }
        }
        let count = s.u32() as usize;
        if count > self.tuning.max_cells || count > s.left() / 18 {
            return None;
        }
        let mut last = None;
        for _ in 0..count {
            let p = std::array::from_fn(|_| s.u32());
            let mat = s.u16();
            let n = s.u32();
            let capacity = self
                .tuning
                .porous
                .iter()
                .find(|m| m.material == mat)?
                .capacity;
            if !inside(p, size) || n == 0 || n > capacity || last.is_some_and(|old| old >= p) {
                return None;
            }
            self.wet.insert(p, (mat, n));
            self.absorbed += u64::from(n);
            last = Some(p);
        }
        s.ok().then_some(())
    }
}

#[cfg(test)]
mod thermal_tests {
    use super::*;
    struct Empty;
    impl voxel::Generator for Empty {
        fn material(&self, _x: u32, _y: u32, _z: u32) -> u16 {
            0
        }
    }
    #[test]
    fn small_heat_accumulates_moves_with_water_and_survives_save() {
        let _w = World::new(32, 32, 32, 4096, Box::new(Empty));
        let mut a = Water::new();
        let p = [10, 10, 10];
        let q = [10, 9, 10];
        assert!(a.edit_volume(p, true));
        let total = a.stats().units;
        for _ in 0..a.tuning.evaporation_heat - 1 {
            assert_eq!(a.absorb_heat(p, 1, [32; 3]), 1);
        }
        assert_eq!(a.stats().vapor_units, 0);
        let mut bytes = Blob::new();
        a.save(&mut bytes);
        let mut b = Water::new();
        b.load(&mut Scan::new(&bytes.v), [32; 3]).unwrap();
        for f in [&mut a, &mut b] {
            let amount = f.amount(p);
            assert_eq!(f.transfer(p, q, amount, [32; 3]), amount);
            assert_eq!(f.absorb_heat(q, 1, [32; 3]), 1);
            assert_eq!(f.stats().vapor_units, 1);
            assert_eq!(f.stats().units, total);
        }
        let mut x = Blob::new();
        let mut y = Blob::new();
        a.save(&mut x);
        b.save(&mut y);
        assert_eq!(x.v, y.v);
    }
    #[test]
    fn radial_heat_caps_candidate_work_and_preserves_water() {
        let w = World::new(64, 64, 64, 4096, Box::new(Empty));
        let mut f = Water::new();
        for x in 20..36 {
            for z in 20..36 {
                for y in 20..22 {
                    assert!(f.edit_volume([x, y, z], true));
                }
            }
        }
        let total = f.stats().units;
        f.absorb_radial_heat(&w, [28, 20, 28], 16, 80);
        let v = f.stats().vapor_units;
        assert!(v > 0);
        assert!(v <= f.tuning.moisture_checks as u64 * (80 / u64::from(f.tuning.evaporation_heat)));
        assert_eq!(f.stats().units, total);
    }
    #[test]
    fn transfer_wet_respects_max_cells_cap_and_avoids_solid_column_spills() {
        let mut w = World::new(32, 32, 32, 4096, Box::new(Empty));
        // Build a 2-cell sand column at [10, 10, 10] and [10, 11, 10] (air at y=12).
        w.queue_transfer(Edit::put(10, 10, 10, 10));
        w.queue_transfer(Edit::put(10, 11, 10, 10));
        w.flush_transfers();
        // 1) Excess pore water from a mid-column shift (`from_vacated = false`)
        //    must spill into the vacated air cell above (y=12), not solid y=10.
        let mut f = Water::new();
        f.wet.insert([10, 10, 10], (10, 768));
        f.wet.insert([10, 9, 10], (10, 768));
        f.absorbed = 1536;
        f.initial = 1536;
        f.transfer_wet(&w, [10, 10, 10], [10, 9, 10], 10, false, [32; 3]);
        assert_eq!(f.amount([10, 10, 10]), 0, "must not spill free water into solid cell");
        assert_eq!(f.amount([10, 12, 10]), 768, "excess must spill to topmost vacated air cell");
        assert_eq!(f.stats().units, 1536);

        // 2) At hard `max_cells` capacity, `transfer_wet` must never exceed
        //    `max_cells` and the snapshot must stay loadable.
        let mut capped = Water::new();
        capped.tuning.max_cells = 2;
        assert!(capped.edit_volume([4, 10, 4], true));
        assert!(capped.edit_volume([5, 10, 4], true));
        capped.wet.insert([10, 10, 10], (10, 768));
        capped.wet.insert([10, 9, 10], (10, 768));
        capped.absorbed = 1536;
        capped.initial += 1536;
        let expected_total = capped.stats().units;
        capped.transfer_wet(&w, [10, 10, 10], [10, 9, 10], 10, true, [32; 3]);
        assert!(capped.stats().cells <= capped.tuning.max_cells);
        assert_eq!(capped.stats().units, expected_total);
        let mut blob = Blob::new();
        capped.save(&mut blob);
        let mut restored = Water::new();
        restored.tuning.max_cells = 2;
        assert!(
            restored.load(&mut Scan::new(&blob.v), [32; 3]).is_some(),
            "water snapshot after capped transfer_wet must remain loadable"
        );
        assert_eq!(
            restored.tuning.max_cells, 2,
            "Water::load_legacy must preserve caller tuning instead of resetting to stock"
        );

        // 3) `fall_column` across a brick boundary at `brick_cap()` must stay
        //    within `brick_cap()` so the resulting snapshot remains loadable.
        let mut fall_cap = Water::new();
        fall_cap.tuning.max_cells = 2;
        // Two cells in brick (1,1,2) [y=16,17] + one cell in brick (3,1,1) -> 2 bricks == cap.
        // Falling y=16 into y=15 (brick (1,1,1)) while y=17 remains in (1,1,2) would exceed 2 bricks.
        assert!(fall_cap.edit_volume([8, 16, 8], true));
        assert!(fall_cap.edit_volume([24, 8, 8], true));
        assert_eq!(fall_cap.brick_count(), 2);
        for _ in 0..4 {
            fall_cap.step(&w, &[]);
        }
        assert!(fall_cap.brick_count() <= fall_cap.brick_cap());
        let mut fblob = Blob::new();
        fall_cap.save(&mut fblob);
        let mut frestored = Water::new();
        frestored.tuning.max_cells = 2;
        assert!(frestored.load(&mut Scan::new(&fblob.v), [32; 3]).is_some());
    }
}

#[cfg(test)]
#[path = "range_water_capillary_tests.rs"]
mod tests;
