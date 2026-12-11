//! Bounded presentation state. Shot/reload state never owns a plume's lifetime.
use super::{GasParams, TerrainWindow, GAS_CELLS, GAS_N};
use bevy::prelude::*;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

pub const REGIONS: usize = 8;
const PENDING: usize = 32;
const DEPOSITS: usize = 16;
const LIFETIME: u32 = 24 * 60;
const FADE: u32 = 3 * 60;
// Old smoke must not hold a new impact behind a three-second natural fade.
const PRESSURE_FADE: u32 = 6;

#[derive(Clone)]
pub(super) struct Deposit {
    pub serial: u64,
    pub step: u32,
    pub params: GasParams,
}
#[derive(Clone)]
struct HistoryEntry {
    serial: u64,
    at: u32,
    params: GasParams,
}
#[derive(Clone)]
pub struct Region {
    pub(super) id: u64,
    pub(super) born: u32,
    pub(super) last: u32,
    pub(super) params: GasParams,
    pub(super) deposits: VecDeque<Deposit>,
    history: VecDeque<HistoryEntry>,
    /// Historical replay deposits with `serial <= replay_serial_ceiling` do not
    /// consume live [`DEPOSITS`] admission capacity while the GPU catches up.
    replay_serial_ceiling: u64,
    pub(super) applied: Arc<AtomicU64>,
    pub(super) mask: Arc<Vec<u32>>,
    pub(super) mask_revision: u64,
    /// Restored fields catch up gradually, then use the normal tick budget.
    pub(super) replay_warmup_until: u32,
    mask_window: TerrainWindow,
    retire: Option<u32>, // Start of the short pressure fade, in 60 Hz steps.
}
impl Region {
    pub(super) fn substep_budget(&self, simulated: u32) -> u32 {
        if simulated < self.replay_warmup_until {
            1
        } else {
            24
        }
    }
    pub(super) fn opacity(&self, now: u32) -> f32 {
        let natural = ((self.last + LIFETIME).saturating_sub(now) as f32 / FADE as f32).min(1.0);
        let pressure = self.retire.map_or(1.0, |start| {
            (start + PRESSURE_FADE).saturating_sub(now) as f32 / PRESSURE_FADE as f32
        });
        natural.min(pressure)
    }
    fn historical_ceiling(&self) -> u64 {
        self.applied
            .load(Ordering::Relaxed)
            .max(self.replay_serial_ceiling)
    }
    fn trim_applied_history(&mut self) {
        let ceiling = self.historical_ceiling();
        while self
            .history
            .get(DEPOSITS)
            .is_some_and(|h| h.serial <= ceiling)
        {
            self.history.pop_front();
        }
    }
    fn live_unapplied_deposits(&self) -> usize {
        let ceiling = self.historical_ceiling();
        self.deposits
            .iter()
            .filter(|d| d.serial > ceiling)
            .count()
    }
    fn accepts(&self, p: &GasParams) -> bool {
        let margin = (p.source.w * 1.5).max(self.params.origin.w * 2.0);
        let v = p.source.truncate() - self.params.origin.truncate();
        self.retire.is_none()
            && self.params.weapon.x == p.weapon.x
            && self.params.chemistry == p.chemistry
            && self.params.charge == p.charge
            && self.params.origin.w == p.origin.w
            && self.live_unapplied_deposits() < DEPOSITS
            && v.x.min(v.z) > margin
            && v.x.max(v.z) < GAS_N as f32 * self.params.origin.w - margin
            && v.y >= 0.0
            && v.y < GAS_N as f32 * self.params.origin.w - margin
    }
}

#[derive(Clone)]
struct SuspendedRegion {
    born: u32,
    last: u32,
    params: GasParams,
    history: VecDeque<(u32, GasParams)>,
    /// Number of leading entries in `history` (`<= DEPOSITS`) that had already
    /// been applied on the GPU in the current or an earlier suspended session;
    /// trailing entries (`history.len() - historical_len`, also `<= DEPOSITS`)
    /// are never-yet-applied live deposits that must neither be evicted nor
    /// treated as free replay capacity if suspended again before GPU catch-up.
    historical_len: usize,
    retire: Option<u32>,
}

#[derive(Clone, Default)]
pub struct SuspendedAtmosphere {
    clock: u32,
    regions: [Option<SuspendedRegion>; REGIONS],
    pending: VecDeque<(u32, GasParams)>,
}

#[derive(Clone, Default)]
pub struct Atmosphere {
    pub(super) regions: [Option<Region>; REGIONS],
    pub(super) clock: u32,
    serial: u64,
    pending: VecDeque<(u32, GasParams)>,
    /// Presentation overload only: never removes an already visible effect.
    pub omitted: u64,
    /// Admission latency/pressure, separate from GPU transport catch-up.
    pub peak_pending: usize,
    pub max_wait_steps: u32,
}
impl Atmosphere {
    /// Resize already visible cubes without restarting any field or clock.
    pub(super) fn resize_display(&mut self, old: f32, edge: f32) {
        for r in self.regions.iter_mut().flatten() {
            r.params.charge.z = edge * (r.params.charge.z / old);
            for d in &mut r.deposits {
                d.params.charge.z = edge * (d.params.charge.z / old);
            }
            for h in &mut r.history {
                h.params.charge.z = edge * (h.params.charge.z / old);
            }
        }
        for (_, p) in &mut self.pending {
            p.charge.z = edge * (p.charge.z / old);
        }
    }
    pub fn clear(&mut self) {
        self.regions.fill(None);
        self.pending.clear();
        self.clock = 0;
        // IDs survive a scene reset, so a reused slot cannot reuse old GPU gas.
    }
    pub fn invalidate_masks(&mut self, window: TerrainWindow) {
        for r in self.regions.iter_mut().flatten() {
            r.mask_window = window;
            r.mask_revision += 1;
        }
    }
    /// Snapshot active region deposit histories (including all unapplied deposits)
    /// and queued pending emissions before suspending a range session.
    pub fn suspend(&self) -> SuspendedAtmosphere {
        SuspendedAtmosphere {
            clock: self.clock,
            regions: std::array::from_fn(|slot| {
                self.regions[slot]
                    .as_ref()
                    .filter(|r| r.opacity(self.clock) > 0.0 && !r.history.is_empty())
                    .map(|r| {
                        let ceiling = r.historical_ceiling();
                        let total_historical =
                            r.history.iter().filter(|h| h.serial <= ceiling).count();
                        let skip_applied = total_historical.saturating_sub(DEPOSITS);
                        let historical_len = total_historical - skip_applied;
                        let history = r
                            .history
                            .iter()
                            .skip(skip_applied)
                            .map(|h| (h.at, h.params))
                            .collect();
                        SuspendedRegion {
                            born: r.born,
                            last: r.last,
                            params: r.params,
                            history,
                            historical_len,
                            retire: r.retire,
                        }
                    })
            }),
            pending: self.pending.clone(),
        }
    }
    /// Restore a previously suspended atmosphere onto fresh monotonic GPU region
    /// IDs without rewinding `self.clock` when older backlogged `pending` entries
    /// coexist with more recently refreshed active regions.
    pub fn restore_suspended(
        &mut self,
        saved: SuspendedAtmosphere,
        words: &[u32],
        window: TerrainWindow,
    ) {
        self.clear();
        self.clock = saved.clock;
        for (slot, saved_region) in saved.regions.into_iter().enumerate() {
            let Some(sr) = saved_region else {
                continue;
            };
            // Start GPU replay at the earliest retained deposit (`effective_born`) rather
            // than an evicted original birth timestamp so long-lived refreshed plumes render
            // immediately on frame 1 instead of stepping through hundreds of empty warmup frames.
            let effective_born = sr
                .history
                .front()
                .map_or(sr.born, |&(first_at, _)| first_at.max(sr.born))
                .min(saved.clock);
            self.serial += 1;
            let region_id = self.serial;
            let mut deposits = VecDeque::with_capacity(sr.history.len());
            let mut history = VecDeque::with_capacity(sr.history.len());
            let mut replay_ceiling = 0u64;
            let clamped_historical = sr.historical_len.min(sr.history.len()).min(DEPOSITS);
            for (idx, &(at, dp)) in sr.history.iter().enumerate() {
                let dep_serial = if idx == 0 {
                    region_id
                } else {
                    self.serial += 1;
                    self.serial
                };
                if idx < clamped_historical {
                    replay_ceiling = dep_serial;
                }
                let min_step = deposits.back().map_or(0, |prev: &Deposit| prev.step);
                let step = at.saturating_sub(effective_born).max(min_step);
                let effective_at = effective_born.saturating_add(step);
                deposits.push_back(Deposit {
                    serial: dep_serial,
                    step,
                    params: dp,
                });
                history.push_back(HistoryEntry {
                    serial: dep_serial,
                    at: effective_at,
                    params: dp,
                });
            }
            self.regions[slot] = Some(Region {
                id: region_id,
                born: effective_born,
                last: sr.last.max(effective_born),
                params: sr.params,
                deposits,
                history,
                replay_serial_ceiling: replay_ceiling,
                applied: Arc::new(AtomicU64::new(0)),
                mask: Arc::new(Vec::new()),
                mask_revision: 1,
                replay_warmup_until: saved.clock.saturating_sub(effective_born),
                mask_window: window,
                retire: sr.retire,
            });
        }
        let mut future_pending = VecDeque::new();
        for (at, p) in saved.pending {
            if at <= saved.clock {
                self.emit_at(p, at);
            } else {
                future_pending.push_back((at, p));
            }
        }
        if !self.pending.is_empty() {
            // Advance once at `saved.clock` (never moving `self.clock` backwards):
            // promotes ready entries only if a free/compatible slot exists, while
            // keeping backlogged distant entries queued until pressure fade completes.
            self.advance_gpu(saved.clock, words, window, &[]);
        }
        for (at, p) in future_pending {
            self.emit_at(p, at);
        }
    }
    pub fn active_region_count(&self) -> usize {
        self.regions.iter().flatten().count()
    }
    pub fn active_region_ids(&self) -> Vec<u64> {
        self.regions.iter().flatten().map(|r| r.id).collect()
    }
    pub fn emit(&mut self, params: GasParams) {
        self.emit_at(params, self.clock);
    }
    pub fn emit_at(&mut self, params: GasParams, clock: u32) {
        if self.pending.len() < PENDING {
            self.pending.push_back((clock, params));
            self.peak_pending = self.peak_pending.max(self.pending.len());
        } else {
            self.omitted += 1;
        }
    }
    /// Approximate one historical explosion with the current terrain mask.
    /// The renderer advances the empty GPU field towards `now` over frames.
    pub fn restore_replay_impact(
        &mut self,
        params: GasParams,
        born: u32,
        now: u32,
        words: &[u32],
        window: TerrainWindow,
    ) {
        self.clear();
        if born > now || now.saturating_sub(born) >= LIFETIME {
            return;
        }
        self.emit_at(params, born);
        self.advance_gpu(born, words, window, &[]);
        self.advance_gpu(now, words, window, &[]);
        for region in self.regions.iter_mut().flatten() {
            region.replay_warmup_until = now.saturating_sub(region.born);
        }
    }
    pub fn advance(
        &mut self,
        clock: u32,
        words: &[u32],
        window: TerrainWindow,
        dirty: &[Range<usize>],
    ) {
        self.advance_impl(clock, words, window, dirty, false);
    }
    pub(super) fn advance_gpu(
        &mut self,
        clock: u32,
        words: &[u32],
        window: TerrainWindow,
        dirty: &[Range<usize>],
    ) {
        self.advance_impl(clock, words, window, dirty, true);
    }
    pub(super) fn notify_dirty_gpu(&mut self, window: TerrainWindow, dirty: &[Range<usize>]) {
        if dirty.is_empty() {
            return;
        }
        for r in self.regions.iter_mut().flatten() {
            if window != r.mask_window || touches_mask(r, window, dirty) {
                r.mask_window = window;
                r.mask_revision += 1;
            }
        }
    }
    fn advance_impl(
        &mut self,
        clock: u32,
        words: &[u32],
        window: TerrainWindow,
        dirty: &[Range<usize>],
        gpu: bool,
    ) {
        if clock < self.clock {
            // Snapshot restore or timeline rewind: drop stale live gas regions
            // cleanly while keeping emissions already queued for `at <= clock`.
            self.regions = std::array::from_fn(|_| None);
            self.pending.retain(|&(at, _)| at <= clock);
            self.clock = clock;
        }
        self.clock = clock;
        for slot in &mut self.regions {
            if let Some(r) = slot {
                let done = r.applied.load(Ordering::Relaxed);
                r.deposits.retain(|d| d.serial > done);
                r.trim_applied_history();
                if r.opacity(clock) <= 0.0 {
                    *slot = None;
                } else if !dirty.is_empty() || window != r.mask_window {
                    if gpu {
                        if window != r.mask_window || touches_mask(r, window, dirty) {
                            r.mask_window = window;
                            r.mask_revision += 1;
                        }
                    } else {
                        refresh_mask(r, words, window, dirty);
                    }
                }
            }
        }
        // One bounded pass: a distant blocked source cannot hold up a later
        // compatible hit. Unserved sources keep their relative FIFO order.
        for _ in 0..self.pending.len() {
            let (at, mut p) = self.pending.pop_front().unwrap();
            let nearby = self
                .regions
                .iter()
                .position(|r| r.as_ref().is_some_and(|r| r.accepts(&p)));
            let free = self.regions.iter().position(Option::is_none);
            let Some(i) = nearby.or(free) else {
                self.pending.push_back((at, p));
                continue;
            };
            self.serial += 1;
            self.max_wait_steps = self.max_wait_steps.max(clock.saturating_sub(at));
            if nearby.is_none() {
                p.origin.x = (p.source.x - GAS_N as f32 * p.origin.w * 0.5).floor();
                p.origin.z = (p.source.z - GAS_N as f32 * p.origin.w * 0.5).floor();
                p.origin.y = (p.source.y - GAS_N as f32 * p.origin.w * 0.15)
                    .floor()
                    .max(0.0);
                let mask = if gpu {
                    Vec::new()
                } else {
                    make_mask(words, window, p.origin)
                };
                self.regions[i] = Some(Region {
                    id: self.serial,
                    born: clock,
                    last: clock,
                    params: p,
                    deposits: VecDeque::new(),
                    history: VecDeque::new(),
                    replay_serial_ceiling: 0,
                    applied: Arc::new(AtomicU64::new(0)),
                    mask: Arc::new(mask),
                    mask_revision: 1,
                    replay_warmup_until: 0,
                    mask_window: window,
                    retire: None,
                });
            }
            let r = self.regions[i].as_mut().unwrap();
            p.origin = r.params.origin;
            r.params = p;
            r.last = r.last.max(clock);
            // Keep scheduled `step` co-monotonic with `serial` so the GPU serial
            // watermark (`r.applied = d.serial`) can never skip an unapplied deposit
            // when an older queued emission merges into an already-refreshed region.
            let min_step = r.deposits.back().map_or(0, |prev| prev.step);
            let step = at.saturating_sub(r.born).max(min_step);
            let effective_at = r.born.saturating_add(step);
            r.deposits.push_back(Deposit {
                serial: self.serial,
                step,
                params: p,
            });
            r.history.push_back(HistoryEntry {
                serial: self.serial,
                at: effective_at,
                params: p,
            });
            r.trim_applied_history();
        }
        // Service compatible hits first, then prefer the least recently used
        // fields. Continuous refire cannot starve a distant impact. Recycle
        // enough old fields concurrently, within the same pool.
        let retiring = self
            .regions
            .iter()
            .flatten()
            .filter(|r| r.retire.is_some())
            .count();
        for _ in 0..self.pending.len().saturating_sub(retiring).min(REGIONS) {
            let Some(r) = self
                .regions
                .iter_mut()
                .flatten()
                .filter(|r| r.retire.is_none() && r.born < clock)
                .min_by_key(|r| (r.last, r.id))
            else {
                break;
            };
            r.retire = Some(clock);
        }
    }
}

pub(super) fn surface_source(
    words: &[u32],
    window: TerrainWindow,
    point: Vec3,
    outward: Vec3,
    edge: i32,
) -> Vec3 {
    if edge <= 0 || words.is_empty() {
        return point;
    }
    let direction = outward.normalize_or_zero();
    // At most four field cells toward the incoming projectile (or upwards
    // for a burning surface). Never choose the far side of the obstacle.
    // The surrounding cube covers every possible alignment of a gas cell.
    for step in 0..=8 {
        let candidate = point + direction * (step as f32 * edge as f32 * 0.5);
        let base = candidate.floor().as_ivec3() - IVec3::splat(edge - 1);
        if solid(words, window, base, edge * 2 - 1) == 0 {
            return candidate;
        }
    }
    // Fully buried emissions remain blocked by the field's occupancy mask.
    point
}

fn solid(words: &[u32], window: TerrainWindow, base: IVec3, edge: i32) -> u32 {
    let lo = base.max(IVec3::from_array(window.origin));
    let hi = (base + IVec3::splat(edge))
        .min(IVec3::from_array(window.origin) + UVec3::from_array(window.dims).as_ivec3());
    for z in lo.z..hi.z {
        let depth = (z as usize % window.dims[2] as usize) * window.dims[1] as usize;
        for y in lo.y..hi.y {
            let row = window.dims[0] as usize * (depth + y as usize % window.dims[1] as usize);
            let mut x = lo.x;
            let mut column = x as usize % window.dims[0] as usize;
            while x < hi.x {
                let i = row + column;
                // Test up to eight packed cells at once, stopping at a word,
                // row or toroidal seam. The mask is exact even on odd widths.
                let count = (hi.x - x)
                    .min(8 - (i % 8) as i32)
                    .min(window.dims[0] as i32 - column as i32);
                let mask = (u32::MAX >> ((8 - count) * 4)) << ((i % 8) * 4);
                if words.get(i / 8).is_some_and(|w| w & mask != 0) {
                    return 1;
                }
                x += count;
                column += count as usize;
                if column == window.dims[0] as usize {
                    column = 0;
                }
            }
        }
    }
    0
}
fn base(i: usize, origin: Vec4) -> IVec3 {
    origin.truncate().as_ivec3()
        + IVec3::new(
            (i % GAS_N) as i32,
            (i / GAS_N % GAS_N) as i32,
            (i / GAS_N / GAS_N) as i32,
        ) * origin.w as i32
}
fn make_mask(words: &[u32], window: TerrainWindow, origin: Vec4) -> Vec<u32> {
    let mut mask = vec![0; GAS_CELLS];
    let edge = origin.w as i32;
    let corner = origin.truncate().as_ivec3();
    let lo = corner.max(IVec3::from_array(window.origin));
    let hi = (corner + IVec3::splat(GAS_N as i32 * edge))
        .min(IVec3::from_array(window.origin) + UVec3::from_array(window.dims).as_ivec3());
    // Scan contiguous packed terrain rows. Empty words skip eight voxels;
    // occupied rows populate a whole gas row, then stop once it is solid.
    // Gathering each gas cell separately re-read the same rows with strides.
    for gz in 0..GAS_N {
        for gy in 0..GAS_N {
            let target = &mut mask[GAS_N * (gy + GAS_N * gz)..GAS_N * (gy + GAS_N * gz + 1)];
            let z0 = corner.z + gz as i32 * edge;
            let y0 = corner.y + gy as i32 * edge;
            for z in z0.max(lo.z)..(z0 + edge).min(hi.z) {
                let depth = z as usize % window.dims[2] as usize * window.dims[1] as usize;
                for y in y0.max(lo.y)..(y0 + edge).min(hi.y) {
                    let row =
                        window.dims[0] as usize * (depth + y as usize % window.dims[1] as usize);
                    let mut x = lo.x;
                    let mut column = x as usize % window.dims[0] as usize;
                    while x < hi.x {
                        let i = row + column;
                        let count = (hi.x - x)
                            .min(8 - (i % 8) as i32)
                            .min(window.dims[0] as i32 - column as i32);
                        let mut packed = words.get(i / 8).copied().unwrap_or(0) >> ((i % 8) * 4);
                        packed &= u32::MAX >> ((8 - count) * 4);
                        while packed != 0 {
                            let lane = packed.trailing_zeros() / 4;
                            target[((x + lane as i32 - corner.x) / edge) as usize] = 1;
                            packed &= !(15 << (lane * 4));
                        }
                        x += count;
                        column += count as usize;
                        if column == window.dims[0] as usize {
                            column = 0;
                        }
                    }
                    if target.iter().all(|&v| v != 0) {
                        break;
                    }
                }
                if target.iter().all(|&v| v != 0) {
                    break;
                }
            }
        }
    }
    mask
}
// A conservative overlap test: stop at the first changed packed word
// intersecting the field. No per-cell temporary vector or terrain scan.
fn touches_mask(r: &Region, window: TerrainWindow, spans: &[Range<usize>]) -> bool {
    let lo = r.params.origin.truncate().as_ivec3();
    let hi = lo + IVec3::splat(GAS_N as i32 * r.params.origin.w as i32);
    if spans.iter().map(|s| s.len()).sum::<usize>() > GAS_CELLS / 8 {
        return true;
    }
    for span in spans {
        for word in span.clone() {
            let first = window.position(word * 8);
            let contiguous = word * 8 % window.dims[0] as usize + 8 <= window.dims[0] as usize
                && first[0] + 8 <= window.origin[0] + window.dims[0] as i32;
            if contiguous {
                if first[0] < hi.x
                    && first[0] + 8 > lo.x
                    && first[1] >= lo.y
                    && first[1] < hi.y
                    && first[2] >= lo.z
                    && first[2] < hi.z
                {
                    return true;
                }
            } else {
                for lane in 0..8 {
                    let index = word * 8 + lane;
                    if index >= window.dims.iter().map(|&n| n as usize).product() {
                        break;
                    }
                    let p = IVec3::from_array(window.position(index));
                    if p.cmpge(lo).all() && p.cmplt(hi).all() {
                        return true;
                    }
                }
            }
        }
    }
    false
}
fn refresh_mask(r: &mut Region, words: &[u32], window: TerrainWindow, spans: &[Range<usize>]) {
    // Bulk world uploads must not turn into a walk over hundreds of millions
    // of terrain cells for each small gas volume. Rebuild the bounded volume.
    if window != r.mask_window || spans.iter().map(|s| s.len()).sum::<usize>() > GAS_CELLS / 8 {
        r.mask = Arc::new(make_mask(words, window, r.params.origin));
        r.mask_window = window;
        r.mask_revision += 1;
        return;
    }
    let mut visited = vec![false; GAS_CELLS];
    let mut changed = Vec::new();
    let edge = r.params.origin.w as i32;
    let origin = r.params.origin.truncate().as_ivec3();
    for span in spans {
        for word in span.clone() {
            let first = window.position(word * 8);
            let contiguous = word * 8 % window.dims[0] as usize + 8 <= window.dims[0] as usize
                && first[0] + 8 <= window.origin[0] + window.dims[0] as i32;
            // A packed word can straddle both a world row and a gas cell.
            for i in word * 8..word * 8 + 8 {
                if i >= window.dims.iter().map(|&v| v as usize).product::<usize>() {
                    break;
                }
                let p = IVec3::from_array(if contiguous {
                    [first[0] + (i % 8) as i32, first[1], first[2]]
                } else {
                    window.position(i)
                }) - origin;
                let q = IVec3::new(
                    p.x.div_euclid(edge),
                    p.y.div_euclid(edge),
                    p.z.div_euclid(edge),
                );
                if q.cmpge(IVec3::ZERO).all() && q.cmplt(IVec3::splat(GAS_N as i32)).all() {
                    let index = q.x as usize + GAS_N * (q.y as usize + GAS_N * q.z as usize);
                    if !visited[index] {
                        visited[index] = true;
                        changed.push(index);
                    }
                }
            }
        }
    }
    if !changed.is_empty() {
        let mask = Arc::make_mut(&mut r.mask);
        for i in changed {
            mask[i] = solid(words, window, base(i, r.params.origin), edge);
        }
        r.mask_revision += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::super::GasInput;
    use super::*;
    #[test]
    fn gpu_masks_only_consume_new_dirty_spans_across_catch_up_ticks() {
        let window = TerrainWindow {
            origin: [0, 0, 0],
            dims: [256, 64, 256],
        };
        let mut gas = GasInput {
            window,
            terrain_words: Arc::new(vec![0; window.words()]),
            ..default()
        };
        gas.atmosphere.emit(shot(100.0, false));
        gas.advance(0);
        gas.atmosphere.regions[0].as_mut().unwrap().params.origin = Vec4::new(80.0, 0.0, 80.0, 1.0);
        let revision = gas.atmosphere.regions[0].as_ref().unwrap().mask_revision;

        let outside = window.index([1, 0, 1]).unwrap() / 8;
        gas.terrain_dirty.push(outside..outside + 1);
        gas.advance(1);
        assert_eq!(
            gas.atmosphere.regions[0].as_ref().unwrap().mask_revision,
            revision
        );

        let inside = window.index([100, 20, 100]).unwrap() / 8;
        gas.terrain_dirty.push(inside..inside + 1);
        gas.advance(2);
        assert_eq!(
            gas.atmosphere.regions[0].as_ref().unwrap().mask_revision,
            revision + 1
        );
        gas.advance(3);
        assert_eq!(
            gas.atmosphere.regions[0].as_ref().unwrap().mask_revision,
            revision + 1
        );

        gas.window.origin[0] += 8;
        gas.advance(4);
        assert_eq!(
            gas.atmosphere.regions[0].as_ref().unwrap().mask_revision,
            revision + 2
        );
    }
    #[test]
    fn gpu_mask_invalidation_covers_each_changed_voxel_across_wraps() {
        let window = TerrainWindow {
            origin: [79, 0, 71],
            dims: [97, 32, 96],
        };
        let words = vec![0u32; (97 * 32 * 96usize).div_ceil(8)];
        let mut a = Atmosphere::default();
        a.emit(shot(100.0, false));
        a.advance_gpu(0, &words, window, &[]);
        let r = a.regions[0].as_mut().unwrap();
        assert!(r.mask.is_empty(), "the GPU path must not build a CPU mask");
        for origin in [
            Vec4::new(70.0, 0.0, 60.0, 1.0),
            Vec4::new(89.0, 0.0, 87.0, 3.0),
        ] {
            r.params.origin = origin;
            let lo = origin.truncate().as_ivec3();
            let hi = lo + IVec3::splat(GAS_N as i32 * origin.w as i32);
            for start in (0..words.len() - 3).step_by(37) {
                let span = start..start + 3;
                let expected = (span.start * 8..span.end * 8).any(|i| {
                    let p = IVec3::from_array(window.position(i));
                    p.cmpge(lo).all() && p.cmplt(hi).all()
                });
                assert_eq!(touches_mask(r, window, &[span]), expected);
            }
        }
        let revision = r.mask_revision;
        a.advance_gpu(1, &words, window, &[]);
        assert_eq!(a.regions[0].as_ref().unwrap().mask_revision, revision);
        a.advance_gpu(
            2,
            &words,
            TerrainWindow {
                origin: [80, 0, 71],
                ..window
            },
            &[],
        );
        assert_eq!(a.regions[0].as_ref().unwrap().mask_revision, revision + 1);
    }
    #[test]
    fn packed_mask_matches_voxel_reference_across_window_and_word_seams() {
        let window = TerrainWindow {
            origin: [79, 0, 71],
            dims: [97, 32, 96],
        };
        let mut words = vec![0; (97 * 32 * 96usize).div_ceil(8)];
        for p in [[96, 12, 95], [97, 13, 96], [79, 0, 71], [175, 31, 166]] {
            let i = window.index(p).unwrap();
            words[i / 8] |= 15 << ((i % 8) * 4);
        }
        for origin in [
            Vec4::new(70.0, 0.0, 60.0, 3.0),
            Vec4::new(89.0, 0.0, 87.0, 5.0),
        ] {
            let mask = make_mask(&words, window, origin);
            for (i, &got) in mask.iter().enumerate() {
                let p = base(i, origin);
                let edge = origin.w as i32;
                let expected = (0..edge).any(|z| {
                    (0..edge).any(|y| {
                        (0..edge).any(|x| {
                            window
                                .index((p + IVec3::new(x, y, z)).to_array())
                                .is_some_and(|j| words[j / 8] >> ((j % 8) * 4) & 15 != 0)
                        })
                    })
                });
                assert_eq!(got, u32::from(expected), "cell {i}");
            }
        }
        let mut a = Atmosphere::default();
        a.emit(shot(100.0, false));
        a.advance(0, &words, window, &[]);
        let i = window.index([100, 18, 102]).unwrap();
        words[i / 8] |= 15 << ((i % 8) * 4);
        a.advance(2, &words, window, std::slice::from_ref(&(i / 8..i / 8 + 1)));
        let r = a.regions[0].as_ref().unwrap();
        assert_eq!(*r.mask, make_mask(&words, window, r.params.origin));
        let moved = TerrainWindow {
            origin: [370, 0, 359],
            ..window
        };
        a.advance(4, &words, moved, &[]);
        let r = a.regions[0].as_ref().unwrap();
        assert_eq!(*r.mask, make_mask(&words, moved, r.params.origin));
        assert!(
            !r.mask.contains(&1),
            "old world cells must leave the gas mask"
        );
    }
    fn shot(x: f32, energy: bool) -> GasParams {
        GasParams {
            source: Vec4::new(x, 20.0, 100.0, 15.0),
            weapon: Vec4::new(f32::from(energy), 0.0, 0.0, 0.0),
            ..GasParams::default()
        }
    }
    fn advance(a: &mut Atmosphere, tick: u32) {
        a.advance(tick, &[], TerrainWindow::default(), &[]);
    }
    #[test]
    fn replay_impact_rebuilds_a_fresh_aged_region_and_expires_old_smoke() {
        let mut a = Atmosphere::default();
        a.emit(shot(150.0, false));
        advance(&mut a, 0);
        let old = a.regions[0].as_ref().unwrap().id;
        a.restore_replay_impact(shot(170.0, false), 20, 100, &[], TerrainWindow::default());
        let region = a.regions[0].as_ref().unwrap();
        assert!(region.id > old);
        assert_eq!(region.born, 20);
        assert_eq!(region.last, 20);
        assert_eq!(region.deposits.len(), 1);
        assert_eq!(region.deposits[0].step, 0);
        assert_eq!(region.replay_warmup_until, 80);
        assert_eq!(a.clock, 100);
        assert_eq!(region.substep_budget(0), 1);
        assert_eq!(region.substep_budget(79), 1);
        assert_eq!(region.substep_budget(80), 24);
        a.restore_replay_impact(
            shot(170.0, false),
            0,
            LIFETIME,
            &[],
            TerrainWindow::default(),
        );
        assert!(a.regions.iter().all(Option::is_none));
        a.restore_replay_impact(shot(170.0, false), 101, 100, &[], TerrainWindow::default());
        assert!(a.regions.iter().all(Option::is_none));
    }
    #[test]
    fn refire_keeps_old_region_and_mixed_weapons_keep_their_colour() {
        let mut a = Atmosphere::default();
        a.emit(shot(150.0, false));
        advance(&mut a, 0);
        let id = a.regions[0].as_ref().unwrap().id;
        advance(&mut a, 120);
        a.emit(shot(160.0, false));
        a.emit(shot(160.0, true));
        a.emit(shot(450.0, false));
        advance(&mut a, 122);
        let r = a.regions[0].as_ref().unwrap();
        assert_eq!(r.id, id);
        assert_eq!(r.born, 0);
        assert_eq!(r.deposits.len(), 2);
        assert_eq!(r.deposits[1].step, 120);
        assert_eq!(a.regions.iter().flatten().count(), 3);
        assert_eq!(r.params.weapon.x, 0.0);
        assert_eq!(a.regions[1].as_ref().unwrap().params.weapon.x, 1.0);
        let old_id = a.serial;
        a.clear();
        a.emit(shot(150.0, false));
        advance(&mut a, 0);
        assert!(a.regions[0].as_ref().unwrap().id > old_id);
    }
    #[test]
    fn simultaneous_shell_hits_keep_both_sources_in_the_same_live_region() {
        let mut a = Atmosphere::default();
        a.emit_at(shot(150.0, false), 20);
        a.emit_at(shot(180.0, false), 20);
        advance(&mut a, 20);
        let r = a.regions[0].as_ref().unwrap();
        assert_eq!(a.regions.iter().flatten().count(), 1);
        assert_eq!(r.deposits.len(), 2);
        assert_eq!(r.deposits[0].step, 0);
        assert_eq!(r.deposits[1].step, 0);
        assert_ne!(r.deposits[0].serial, r.deposits[1].serial);
        assert_eq!(r.deposits[0].params.source.x, 150.0);
        assert_eq!(r.deposits[1].params.source.x, 180.0);
        assert_eq!(r.params.source.x, 180.0);
    }
    #[test]
    fn queued_distant_hit_does_not_block_a_compatible_live_field() {
        let mut a = Atmosphere::default();
        for i in 0..REGIONS {
            a.emit(shot(i as f32 * 300.0, false));
        }
        advance(&mut a, 0);
        a.emit_at(shot(4000.0, false), 60);
        a.emit_at(shot(10.0, false), 60);
        advance(&mut a, 60);
        let nearby = a.regions[0].as_ref().unwrap();
        assert_eq!(
            nearby.deposits.len(),
            2,
            "a distant hit blocked this impact"
        );
        assert_eq!(nearby.deposits[1].params.source.x, 10.0);
        assert!(nearby.retire.is_none());
        assert_eq!(nearby.deposits[1].step, 60);
        assert_eq!(a.pending.len(), 1);
    }
    #[test]
    fn a_distant_salvo_gets_fields_within_one_hundred_milliseconds() {
        let mut a = Atmosphere::default();
        for i in 0..REGIONS {
            a.emit(shot(i as f32 * 300.0, false));
        }
        advance(&mut a, 0);
        for i in 0..REGIONS {
            a.emit_at(shot(4000.0 + i as f32 * 300.0, false), 60);
        }
        advance(&mut a, 60);
        assert_eq!(a.regions.iter().flatten().count(), REGIONS);
        advance(&mut a, 63);
        assert!(a.regions.iter().flatten().all(|r| r.opacity(63) == 0.5));
        advance(&mut a, 66);
        assert!(a.pending.is_empty(), "salvo still waits for old smoke");
        assert!(a
            .regions
            .iter()
            .flatten()
            .all(|r| r.params.source.x >= 4000.0));
        assert_eq!(a.omitted, 0);
        assert_eq!(a.max_wait_steps, PRESSURE_FADE);
        assert_eq!(a.peak_pending, REGIONS);
    }
    #[test]
    fn continuously_refreshed_fields_cannot_starve_a_distant_impact() {
        let mut a = Atmosphere::default();
        for i in 0..REGIONS {
            a.emit_at(shot(i as f32 * 300.0, false), 0);
        }
        advance(&mut a, 0);
        for i in 0..REGIONS {
            a.emit_at(shot(i as f32 * 300.0, false), 60);
        }
        a.emit_at(shot(4000.0, false), 60);
        advance(&mut a, 60);
        assert!(a.regions.iter().flatten().any(|r| r.retire.is_some()));
        advance(&mut a, 66);
        assert!(a.pending.is_empty());
        assert!(a
            .regions
            .iter()
            .flatten()
            .any(|r| r.params.source.x == 4000.0));
    }
    #[test]
    fn overload_fades_before_recycling_and_upload_ack_does_not_kill_a_plume() {
        let mut a = Atmosphere::default();
        for i in 0..REGIONS {
            a.emit(shot(i as f32 * 300.0, false));
        }
        advance(&mut a, 0);
        let r = a.regions[0].as_ref().unwrap();
        r.applied.store(r.deposits[0].serial, Ordering::Relaxed);
        a.emit(shot(4000.0, false));
        advance(&mut a, 60);
        let r = a.regions[0].as_ref().unwrap();
        assert!(r.deposits.is_empty());
        assert_eq!(r.opacity(60), 1.0);
        assert_eq!(a.pending.len(), 1);
        advance(&mut a, 60 + PRESSURE_FADE / 2);
        assert_eq!(a.regions[0].as_ref().unwrap().opacity(a.clock), 0.5);
        advance(&mut a, 60 + PRESSURE_FADE);
        assert!(a.pending.is_empty());
        assert_eq!(a.regions[0].as_ref().unwrap().params.source.x, 4000.0);
        advance(&mut a, 60 + PRESSURE_FADE + LIFETIME);
        assert!(a.regions.iter().all(Option::is_none));
    }
    #[test]
    fn every_region_observes_wall_removal_and_moving_occupancy() {
        let dims = UVec3::new(97, 32, 96);
        let window = TerrainWindow {
            origin: [0; 3],
            dims: dims.to_array(),
        };
        let mut words = vec![0; (dims.x * dims.y * dims.z).div_ceil(8) as usize];
        let mut a = Atmosphere::default();
        a.emit(shot(30.0, false));
        a.emit(shot(30.0, true));
        a.advance(0, &words, window, &[]);
        // Packed words straddle rows; both the old and new occupied location
        // must enter each region's mask, including negative region origins.
        let i = (29 + dims.x * (16 + dims.y * 40)) as usize;
        words[i / 8] |= 15 << (i % 8 * 4);
        a.advance(2, &words, window, std::slice::from_ref(&(i / 8..i / 8 + 1)));
        assert!(a.regions[0].as_ref().unwrap().mask.contains(&1));
        words[i / 8] = 0;
        let j = (78 + dims.x * (18 + dims.y * 51)) as usize;
        words[j / 8] |= 15 << (j % 8 * 4);
        a.advance(4, &words, window, &[i / 8..i / 8 + 1, j / 8..j / 8 + 1]);
        for r in a.regions.iter().flatten() {
            assert_eq!(*r.mask, make_mask(&words, window, r.params.origin));
        }
    }
}

#[cfg(test)]
mod surface_tests {
    use super::*;
    #[test]
    fn side_impact_escapes_a_tall_wall_where_the_old_upward_source_is_buried() {
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [64; 3],
        };
        let mut words = vec![0; window.words()];
        for y in 0..64 {
            for z in 0..64 {
                let i = window.index([32, y, z]).unwrap();
                words[i / 8] |= 3 << ((i % 8) * 4);
            }
        }
        let hit = Vec3::new(32.0, 20.0, 32.0);
        let old = surface_source(&words, window, hit, Vec3::Y, 5);
        assert_eq!(old, hit, "fixture must reproduce a buried source");
        let source = surface_source(&words, window, hit, Vec3::NEG_X, 5);
        assert!(source.x < hit.x);
        assert_eq!(source.y, hit.y);
        assert_eq!(
            solid(
                &words,
                window,
                source.floor().as_ivec3() - IVec3::splat(4),
                9
            ),
            0
        );
    }
    #[test]
    fn resizing_visible_and_queued_clouds_keeps_their_field_and_lifetime() {
        let window = TerrainWindow {
            origin: [0; 3],
            dims: [8; 3],
        };
        let mut p = GasParams {
            source: Vec4::new(40.0, 40.0, 40.0, 5.0),
            ..Default::default()
        };
        p.charge.z = 3.2;
        let mut a = Atmosphere::default();
        a.emit_at(p, 10);
        a.advance_gpu(10, &[0; 64], window, &[]);
        a.emit_at(p, 12);
        let before = a.regions[0].as_ref().unwrap().clone();
        for edge in [6.4, 7.2, 3.2] {
            a.resize_display(p.charge.z, edge);
            p.charge.z = edge;
            let r = a.regions[0].as_ref().unwrap();
            assert_eq!(
                (r.id, r.born, r.last, r.mask_revision),
                (before.id, before.born, before.last, before.mask_revision)
            );
            assert_eq!(r.params.origin, before.params.origin);
            assert_eq!(r.params.chemistry, before.params.chemistry);
            assert_eq!(r.params.charge.z, edge);
            assert_eq!(r.deposits[0].params.charge.z, edge);
            assert_eq!(a.pending[0].1.charge.z, edge);
            assert!(r.accepts(&p));
        }
    }
    #[test]
    fn surface_deposits_stay_in_incident_air_for_any_field_alignment() {
        let window = TerrainWindow {
            origin: [40, 0, 56],
            dims: [64, 64, 64],
        };
        for axis in 0..3 {
            let mut words = vec![0u32; window.words()];
            for z in window.span(2) {
                for y in window.span(1) {
                    for x in window.span(0) {
                        let q = [x, y, z];
                        if q[axis] == window.origin[axis] + 32 {
                            let i = window.index(q).unwrap();
                            words[i / 8] |= 3 << ((i % 8) * 4);
                        }
                    }
                }
            }
            for sign in [-1.0, 1.0] {
                let mut point = Vec3::from(window.origin.map(|v| v as f32)) + Vec3::splat(32.0);
                point[axis] += if sign > 0.0 { 0.99 } else { 0.0 };
                let mut outward = Vec3::ZERO;
                outward[axis] = sign;
                let result = surface_source(&words, window, point, outward, 5);
                assert!((result - point).dot(outward) > 0.0);
                assert!((result - point).length() <= 20.0);
                for dz in 0..5 {
                    for dy in 0..5 {
                        for dx in 0..5 {
                            let base = result.floor().as_ivec3() - IVec3::new(dx, dy, dz);
                            assert_eq!(
                                solid(&words, window, base, 5),
                                0,
                                "axis={axis} sign={sign}"
                            );
                        }
                    }
                }
            }
        }
        let words = vec![0; window.words()];
        let point = Vec3::new(55.5, 20.1, 90.2);
        assert_eq!(surface_source(&words, window, point, Vec3::X, 5), point);
        let words = vec![u32::MAX; window.words()];
        assert_eq!(surface_source(&words, window, point, Vec3::ZERO, 5), point);
    }
    #[test]
    fn gas_clock_scales_20hz_ticks_monotonically_without_popping_plumes() {
        use crate::gas::gas_clock;
        assert_eq!(gas_clock(0), 0);
        assert_eq!(gas_clock(1), 3);
        assert_eq!(gas_clock(20), 60);
        assert_eq!(gas_clock(1500), 4500);
        let mut a = Atmosphere::default();
        let window = TerrainWindow::default();
        let mut p = GasParams::default();
        p.source = Vec4::new(150.0, 20.0, 150.0, 20.0);
        p.origin.w = 5.0;
        p.charge = Vec4::new(1.0, 1.0, 6.4, 0.0);
        p.control.z = 1.0;
        // Simulate past 72 seconds (1440 ticks at 20 Hz), where tick*2 used to
        // lag tick*3 by more than LIFETIME (1440 steps) and pop fresh plumes.
        let t0 = 1500u32;
        a.advance(gas_clock(t0), &[], window, &[]);
        a.emit_at(p, gas_clock(t0));
        a.advance(gas_clock(t0), &[], window, &[]);
        assert_eq!(a.max_wait_steps, 0);
        assert_eq!(a.regions.iter().flatten().count(), 1);
        // Camera streaming advance at the same tick must keep clock monotonic
        // and preserve full plume opacity.
        a.advance(gas_clock(t0), &[], window, &[]);
        a.advance(gas_clock(t0 + 1), &[], window, &[]);
        let r = a.regions.iter().flatten().next().expect("plume survives");
        assert!(r.opacity(gas_clock(t0 + 1)) > 0.99);
        // Rewinding the clock (e.g. snapshot restore) clears stale regions
        // cleanly without panicking in debug or running backwards.
        a.advance(gas_clock(10), &[], window, &[]);
        assert_eq!(a.clock, gas_clock(10));
        assert_eq!(a.regions.iter().flatten().count(), 0);
    }

    #[test]
    fn suspend_and_restore_preserves_prior_and_drained_emissions_with_fresh_ids() {
        let shot = |x: f32, energy: bool| GasParams {
            source: Vec4::new(x, 20.0, 100.0, 15.0),
            weapon: Vec4::new(f32::from(energy), 0.0, 0.0, 0.0),
            ..GasParams::default()
        };
        let mut a = Atmosphere::default();
        let window = TerrainWindow::default();
        let p_prior = shot(160.0, false);
        a.emit_at(p_prior, 30);
        a.advance_gpu(30, &[], window, &[]);
        // Mark the prior deposit as already uploaded to GPU before checkout drain.
        let prior_id = a.regions[0].as_ref().unwrap().id;
        let prior_serial = a.regions[0].as_ref().unwrap().deposits[0].serial;
        a.regions[0]
            .as_ref()
            .unwrap()
            .applied
            .store(prior_serial, Ordering::Relaxed);
        // Checkout drain at clock 60 emits a new distant explosion and advances gas.
        let p_drained = shot(520.0, true);
        a.emit_at(p_drained, 60);
        a.advance_gpu(60, &[], window, &[]);
        assert_eq!(a.active_region_count(), 2);

        let saved = a.suspend();
        // Laboratory transition clears the atmosphere and emits its own temporary plume.
        a.clear();
        assert_eq!(a.active_region_count(), 0);
        a.emit_at(shot(900.0, false), 12);
        a.advance_gpu(12, &[], window, &[]);
        let lab_id = a.regions[0].as_ref().unwrap().id;
        assert!(lab_id > prior_id);

        // Exiting the Laboratory restores both range plumes onto fresh monotonic IDs > lab_id.
        a.restore_suspended(saved, &[], window);
        assert_eq!(a.clock, 60);
        assert_eq!(a.active_region_count(), 2);
        let r0 = a.regions[0].as_ref().unwrap();
        let r1 = a.regions[1].as_ref().unwrap();
        assert!(r0.id > lab_id && r1.id > r0.id);
        assert_eq!((r0.born, r0.last, r0.replay_warmup_until), (30, 30, 30));
        assert_eq!((r1.born, r1.last, r1.replay_warmup_until), (60, 60, 0));
        assert_eq!(r0.deposits[0].serial, r0.id);
        assert_eq!(r1.deposits[0].serial, r1.id);
    }

    #[test]
    fn suspend_and_restore_with_older_backlogged_pending_keeps_refreshed_regions_and_queue() {
        let shot = |x: f32, energy: bool| GasParams {
            source: Vec4::new(x, 20.0, 100.0, 15.0),
            weapon: Vec4::new(f32::from(energy), 0.0, 0.0, 0.0),
            origin: Vec4::new(0.0, 0.0, 0.0, 5.0),
            ..GasParams::default()
        };
        let mut a = Atmosphere::default();
        let window = TerrainWindow::default();
        // Fill all 8 `REGIONS` slots at clock 10.
        for i in 0..REGIONS {
            a.emit_at(shot(150.0 + i as f32 * 400.0, false), 10);
        }
        a.advance_gpu(10, &[], window, &[]);
        assert_eq!(a.active_region_count(), REGIONS);

        // Queue a 9th distant incompatible emission at clock 50: all 8 slots are occupied,
        // so it remains backlogged in `pending` (`at = 50`) while one old slot begins its
        // 6-step pressure fade (`50..56`).
        a.emit_at(shot(5000.0, true), 50);
        a.advance_gpu(50, &[], window, &[]);
        assert_eq!(a.active_region_count(), REGIONS);
        assert_eq!(a.pending.len(), 1);

        // At clock 52 (`52 > 50`, before pressure fade finishes at 56), refresh active slot 1
        // with a newer compatible emission so `saved.clock == 52` > queued `at == 50`!
        a.emit_at(shot(555.0, false), 52);
        a.advance_gpu(52, &[], window, &[]);
        assert_eq!(a.active_region_count(), REGIONS);
        assert_eq!(a.regions[1].as_ref().unwrap().last, 52);
        assert_eq!(a.regions[1].as_ref().unwrap().deposits.len(), 2);
        assert_eq!(a.pending.len(), 1);
        assert_eq!(a.pending[0].0, 50);

        let saved = a.suspend();
        a.clear();
        a.emit_at(shot(900.0, false), 5);
        a.advance_gpu(5, &[], window, &[]);
        let lab_id = a.regions[0].as_ref().unwrap().id;

        // Restore must NEVER rewind `clock` from 52 back to 50 or erase the 8 active regions!
        a.restore_suspended(saved, &[], window);
        assert_eq!(a.clock, 52);
        assert_eq!(a.active_region_count(), REGIONS);
        assert_eq!(a.pending.len(), 1);
        assert_eq!(a.pending[0].0, 50);
        let r1 = a.regions[1].as_ref().unwrap();
        assert_eq!((r1.born, r1.last), (10, 52));
        assert_eq!(r1.deposits.len(), 2);
        assert_eq!(r1.deposits[0].serial, r1.id);
        assert!(r1.deposits[1].serial > r1.id);
        assert!(a.regions.iter().flatten().all(|r| r.id > lab_id));

        // Advancing past `50 + PRESSURE_FADE` (`56`) retires the fading slot and promotes
        // the backlogged `at = 50` distant hit into an active region!
        a.advance_gpu(56, &[], window, &[]);
        assert_eq!(a.active_region_count(), REGIONS);
        assert_eq!(a.pending.len(), 0);
    }

    #[test]
    fn restored_region_with_full_history_accepts_live_hits_without_pressure_fade() {
        let shot = |x: f32, energy: bool| GasParams {
            source: Vec4::new(x, 20.0, 100.0, 15.0),
            weapon: Vec4::new(f32::from(energy), 0.0, 0.0, 0.0),
            origin: Vec4::new(0.0, 0.0, 0.0, 5.0),
            ..GasParams::default()
        };
        let mut a = Atmosphere::default();
        let window = TerrainWindow::default();
        // Fill all 8 `REGIONS` slots at clock 10.
        for i in 0..REGIONS {
            a.emit_at(shot(150.0 + i as f32 * 400.0, false), 10);
        }
        a.advance_gpu(10, &[], window, &[]);
        // Accumulate 15 more acknowledged hits on slot 0 (`history.len() == DEPOSITS == 16`).
        for step in 11..26u32 {
            let last_serial = a.regions[0]
                .as_ref()
                .unwrap()
                .deposits
                .back()
                .unwrap()
                .serial;
            a.regions[0]
                .as_ref()
                .unwrap()
                .applied
                .store(last_serial, Ordering::Relaxed);
            a.emit_at(shot(152.0, false), step);
            a.advance_gpu(step, &[], window, &[]);
        }
        assert_eq!(a.regions[0].as_ref().unwrap().history.len(), DEPOSITS);

        let saved = a.suspend();
        a.clear();
        a.restore_suspended(saved, &[], window);
        // Before the GPU catches up (`applied == 0`), slot 0 holds 16 replay deposits,
        // yet its live admission buffer is empty (`live_unapplied_deposits() == 0`), so a
        // new compatible live hit at clock 27 MUST merge into slot 0 without pressure fade!
        assert_eq!(a.regions[0].as_ref().unwrap().deposits.len(), DEPOSITS);
        a.emit_at(shot(153.0, false), 27);
        a.advance_gpu(27, &[], window, &[]);
        assert!(a.pending.is_empty());
        assert_eq!(a.regions[0].as_ref().unwrap().deposits.len(), DEPOSITS + 1);
        assert!(
            a.regions.iter().flatten().all(|r| r.retire.is_none()),
            "replay deposits must never consume live admission capacity or trigger premature pressure fade"
        );
    }

    #[test]
    fn evicted_history_starts_replay_at_first_retained_deposit_and_keeps_step_serial_monotonic() {
        let shot = |x: f32, energy: bool| GasParams {
            source: Vec4::new(x, 20.0, 100.0, 15.0),
            weapon: Vec4::new(f32::from(energy), 0.0, 0.0, 0.0),
            origin: Vec4::new(0.0, 0.0, 0.0, 5.0),
            ..GasParams::default()
        };
        let mut a = Atmosphere::default();
        let window = TerrainWindow::default();
        // Birth at clock 0, then 16 refreshes starting at clock 900 (`900..=915`), evicting
        // the original clock-0 deposit so the earliest retained deposit is at `900`.
        a.emit_at(shot(150.0, false), 0);
        a.advance_gpu(0, &[], window, &[]);
        for step in 900..916u32 {
            let last_serial = a.regions[0].as_ref().unwrap().deposits.back().unwrap().serial;
            a.regions[0]
                .as_ref()
                .unwrap()
                .applied
                .store(last_serial, Ordering::Relaxed);
            a.emit_at(shot(151.0, false), step);
            a.advance_gpu(step, &[], window, &[]);
        }
        let last_applied = a.regions[0].as_ref().unwrap().deposits.back().unwrap().serial;
        a.regions[0]
            .as_ref()
            .unwrap()
            .applied
            .store(last_applied, Ordering::Relaxed);
        // Also queue an un-advanced compatible pending emission with an OLDER timestamp `905 < 915`
        // right before suspending at `clock = 920`!
        a.advance_gpu(920, &[], window, &[]);
        a.emit_at(shot(152.0, false), 905);

        let saved = a.suspend();
        a.clear();
        a.restore_suspended(saved, &[], window);
        let r0 = a.regions[0].as_ref().unwrap();
        // `born` advances to the earliest retained deposit (`900`), so `deposits[0].step == 0`
        // renders immediately on frame 1 (no 900-frame blank warmup!).
        assert_eq!(r0.born, 900);
        assert_eq!(r0.deposits[0].step, 0);
        assert_eq!(r0.replay_warmup_until, 20);
        // And the promoted older pending emission (`at = 905`, higher serial) clamps its `step`
        // to `>=` the preceding replay deposit (`915 - 900 = 15`), keeping `(serial, step)`
        // strictly co-monotonic so GPU `r.applied = d.serial` never skips any replay deposit!
        assert_eq!(r0.deposits.len(), DEPOSITS + 1);
        let deposits: Vec<_> = r0.deposits.iter().collect();
        for pair in deposits.windows(2) {
            assert!(pair[0].serial < pair[1].serial);
            assert!(
                pair[0].step <= pair[1].step,
                "deposit steps must stay co-monotonic with serials: {:?} vs {:?}",
                (pair[0].serial, pair[0].step),
                (pair[1].serial, pair[1].step)
            );
        }
    }

    #[test]
    fn second_suspend_before_gpu_acknowledgment_preserves_all_unapplied_deposits() {
        let shot = |x: f32, energy: bool| GasParams {
            source: Vec4::new(x, 20.0, 100.0, 15.0),
            weapon: Vec4::new(f32::from(energy), 0.0, 0.0, 0.0),
            origin: Vec4::new(0.0, 0.0, 0.0, 5.0),
            ..GasParams::default()
        };
        let mut a = Atmosphere::default();
        let window = TerrainWindow::default();
        // Build a full 16-entry applied history in region 0 (`10..=25`).
        for step in 10..26u32 {
            a.emit_at(shot(150.0 + (step - 10) as f32 * 0.25, false), step);
            a.advance_gpu(step, &[], window, &[]);
            let last_serial = a.regions[0].as_ref().unwrap().deposits.back().unwrap().serial;
            a.regions[0]
                .as_ref()
                .unwrap()
                .applied
                .store(last_serial, Ordering::Relaxed);
        }
        a.advance_gpu(26, &[], window, &[]);
        assert_eq!(a.regions[0].as_ref().unwrap().history.len(), DEPOSITS);

        // First suspend & restore (`applied == 0` on the restored GPU region).
        let saved1 = a.suspend();
        a.clear();
        a.restore_suspended(saved1, &[], window);
        assert_eq!(a.regions[0].as_ref().unwrap().deposits.len(), DEPOSITS);
        assert_eq!(a.regions[0].as_ref().unwrap().live_unapplied_deposits(), 0);

        // Append 5 new live deposits BEFORE the GPU acknowledges any replay deposit (`applied == 0`).
        for k in 0..5u32 {
            a.emit_at(shot(160.0 + k as f32 * 0.5, false), 27 + k);
            a.advance_gpu(27 + k, &[], window, &[]);
        }
        assert_eq!(a.regions[0].as_ref().unwrap().deposits.len(), DEPOSITS + 5);
        assert_eq!(a.regions[0].as_ref().unwrap().live_unapplied_deposits(), 5);

        // Second suspend & restore BEFORE GPU acknowledgment must preserve all 16 historical
        // replay deposits AND all 5 unapplied live deposits (21 total), while keeping those 5
        // counted against live unapplied capacity across arbitrary repeat toggles.
        let saved2 = a.suspend();
        a.clear();
        a.restore_suspended(saved2, &[], window);
        let r0 = a.regions[0].as_ref().unwrap();
        assert_eq!(r0.deposits.len(), DEPOSITS + 5);
        assert_eq!(r0.live_unapplied_deposits(), 5);
        assert!((r0.deposits.front().unwrap().params.source.x - 150.0).abs() < 1e-5);
        assert!((r0.deposits.back().unwrap().params.source.x - 162.0).abs() < 1e-5);

        // Once the GPU acknowledges through the 18th deposit (16 replay + 2 live), applied
        // history trims back to 16 entries while the 3 remaining unapplied deposits stay intact.
        let ack_serial = r0.deposits[DEPOSITS + 1].serial;
        r0.applied.store(ack_serial, Ordering::Relaxed);
        a.advance_gpu(32, &[], window, &[]);
        let r0_after = a.regions[0].as_ref().unwrap();
        assert_eq!(r0_after.deposits.len(), 3);
        assert_eq!(r0_after.history.len(), DEPOSITS + 3);
        assert_eq!(r0_after.live_unapplied_deposits(), 3);
    }
}
