//! Large camera jumps fill a staging window over several frames. The visible
//! camera/window switch together. Camera streaming never pauses physics;
//! staged rows replay terrain changes before publication. Scene resets still
//! hold their loading boundary until the new generation is ready.
use super::*;
use bevy::tasks::{block_on, poll_once, AsyncComputeTaskPool, Task};
use sim_core::blast::read_model::terrain::{Budget, Changes, Header, Request, Row as TerrainRow};

#[path = "streaming/upland.rs"]
mod upland;

#[cfg(test)]
const ROWS_PER_FRAME: i32 = 8;
const PARALLEL_ROW_SLOTS: i32 = 32;
const PREFETCH_STAGE_ROWS: i32 = 128;
const ACTIVE_STAGE_ROWS: i32 = 256;
const PREFETCH_SHIFT_STEPS: i32 = 2;
const ACTIVE_SHIFT_STEPS: i32 = 4;
const GLIDE_LIMIT_STEPS: i32 = 96;
const RETARGET_STEPS: i32 = 48;
const MAX_DISTANT_CELL_EDGE_PX: f32 = 1.0;
const PERSPECTIVE_FORWARD_LEAD: f32 = 420.0;

fn prefetch_height_limit(size: [u32; 3], local_limit: f32, physical_height_px: f32) -> f32 {
    let step = render::gas::distant::grid(size)[2] as f32;
    // Keeping the axis-aligned distant cell edge <= 1.0 physical pixel ensures
    // even a 45-degree orbited cell diagonal (sqrt(2) px) stays < 1.5 pixels.
    (step * physical_height_px.max(1.0) / MAX_DISTANT_CELL_EDGE_PX).max(local_limit * 2.0)
}

fn glide_step_window(
    had: TerrainWindow,
    want: TerrainWindow,
    max_shift: i32,
) -> Option<TerrainWindow> {
    if had.dims != want.dims || had.origin[1] != want.origin[1] {
        return None;
    }
    let glide_limit = WINDOW_STEP * GLIDE_LIMIT_STEPS;
    if (0..3).any(|a| (want.origin[a] - had.origin[a]).abs() > glide_limit) {
        return None;
    }
    if (0..3).all(|a| (want.origin[a] - had.origin[a]).abs() <= max_shift) {
        return Some(want);
    }
    if [0, 2].into_iter().any(|a| {
        had.origin[a].rem_euclid(WINDOW_STEP) != 0 || want.origin[a].rem_euclid(WINDOW_STEP) != 0
    }) {
        return None;
    }
    let origin = [
        had.origin[0] + (want.origin[0] - had.origin[0]).clamp(-max_shift, max_shift),
        want.origin[1],
        had.origin[2] + (want.origin[2] - had.origin[2]).clamp(-max_shift, max_shift),
    ];
    Some(TerrainWindow {
        origin,
        dims: want.dims,
    })
}

/// A stopped cut inside the glide radius can take longer to settle than a
/// larger teleport. Keep gliding while the view moves. Use the existing row
/// budget and staging buffer only if the remaining shifts exceed twice
/// the row budget in frames plus a margin for cold allocation.
fn stage_stopped_cut(
    had: TerrainWindow,
    want: TerrainWindow,
    stopped_cut: bool,
    max_shift: i32,
    stage_rows: i32,
) -> bool {
    if !stopped_cut || had.dims != want.dims || had.origin[1] != want.origin[1] {
        return false;
    }
    let distance = (want.origin[0] - had.origin[0])
        .abs()
        .max((want.origin[2] - had.origin[2]).abs());
    let frames = (want.dims[2] as i32 + stage_rows - 1) / stage_rows;
    distance > max_shift * (2 * frames + 2)
}

fn should_retarget_job(
    invalid: bool,
    job_window: TerrainWindow,
    job_started: bool,
    job_retargeted: bool,
    want: TerrainWindow,
    prev_want: Option<TerrainWindow>,
    max_shift: i32,
) -> bool {
    if job_window.dims != want.dims {
        return true;
    }
    if invalid {
        return false;
    }
    if !job_started {
        return job_window != want;
    }
    if job_retargeted {
        return false;
    }
    let far = (0..3)
        .any(|a| (want.origin[a] - job_window.origin[a]).abs() > WINDOW_STEP * RETARGET_STEPS);
    if !far {
        return false;
    }
    // At most one post-start retarget per job: once a flick/zoom settles to
    // inline glide speed (`<= max_shift`), retarget once to the destination,
    // and never allow an oscillating variable-speed pan to reset repeatedly.
    prev_want.is_some_and(|prev| {
        prev.dims == want.dims
            && (0..3).all(|a| (want.origin[a] - prev.origin[a]).abs() <= max_shift)
    })
}

pub(super) fn map_scale(
    size: [u32; 3],
    height: f32,
    local_limit: f32,
    was_map_scale: bool,
) -> bool {
    if size[0] <= TERRAIN_WINDOW[0] && size[2] <= TERRAIN_WINDOW[2] {
        return false;
    }
    // Use the same projected footprint as framing: a fixed height switched
    // ordinary narrow-window sector views to the map and left detail behind.
    // The default local fit always returns to detail, even after map scale.
    if was_map_scale {
        // Framing uses the eye offset, streaming reconstructs its direction;
        // allow their floating-point roundoff at the same projected boundary.
        height > local_limit * 1.001
    } else {
        height >= local_limit * 1.1
    }
}

fn suspend_window(map: bool, height: Option<f32>, prefetch: f32) -> bool {
    map && height.is_some_and(|h| h > prefetch)
}

// The expensive batch may stay warm beyond tactical zoom. Finish
// handing crowns to the map renderer before the *return* boundary so
// the same projection has the same owner from both zoom directions.
fn props_return_height(local_limit: f32, prefetch_limit: f32) -> f32 {
    (local_limit * 2.0).min(prefetch_limit * 0.85)
}

pub(super) const CANOPY_STEPS: u8 = 32;

fn canopy_steps(height: f32, local_limit: f32, prefetch_limit: f32) -> u8 {
    let start = 1.12 * local_limit;
    let end = props_return_height(local_limit, prefetch_limit);
    let u = ((height - start) / (end - start).max(1.0)).clamp(0.0, 1.0);
    ((u * u * (3.0 - 2.0 * u) * f32::from(CANOPY_STEPS)).round() as u8).min(CANOPY_STEPS)
}

fn props_exit_height(local_limit: f32, prefetch_limit: f32) -> f32 {
    (local_limit * 2.6).min(prefetch_limit)
}

// Geometry in the meadow ring reads the simulation directly. It can stay
// visible while streamed prop instances are asleep. Use the same height
// band in both directions so the visible undergrowth never depends on the
// previous camera pose, including when paused.
fn meadow_coverage(height: f32, local_limit: f32, prefetch_limit: f32) -> f32 {
    let start = props_return_height(local_limit, prefetch_limit);
    let end = props_exit_height(local_limit, prefetch_limit);
    let t = ((height - start) / (end - start).max(1.0)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

pub(super) fn props_suspended(
    size: [u32; 3],
    height: f32,
    local_limit: f32,
    prefetch_limit: f32,
    was_suspended: bool,
) -> bool {
    if size[0] <= TERRAIN_WINDOW[0] && size[2] <= TERRAIN_WINDOW[2] {
        return false;
    }
    // Keep WKM3 roofs, windows, dormers, and 3D pines active through Kamenets (h=535)
    // and tactical zoom-outs (~1200) where the local window is still valid, with wide
    // hysteresis (`2.6x` enter / `2.0x` exit) so zooming near the boundary never flickers.
    let enter = props_exit_height(local_limit, prefetch_limit);
    let exit = props_return_height(local_limit, prefetch_limit);
    if was_suspended {
        height > exit
    } else {
        height >= enter
    }
}

pub(super) fn perspective_window_focus(
    eye: Vec3,
    forward: Vec3,
    ground_level: f32,
    size: [u32; 3],
) -> Vec3 {
    let horiz = Vec3::new(forward.x, 0.0, forward.z);
    let horiz_len = horiz.length();
    let max_lead = (TERRAIN_WINDOW[0].min(TERRAIN_WINDOW[2]) as f32 * 0.35).min(PERSPECTIVE_FORWARD_LEAD);
    let lead = if horiz_len <= 1e-4 {
        0.0
    } else if forward.y < -0.01 {
        let ground_dist = ((ground_level - eye.y) / forward.y).max(0.0);
        (ground_dist * horiz_len).clamp(0.0, max_lead)
    } else {
        max_lead
    };
    let forward_xz = if horiz_len > 1e-4 {
        horiz / horiz_len
    } else {
        Vec3::ZERO
    };
    let target = eye + forward_xz * lead;
    Vec3::new(
        target.x.clamp(0.0, size[0].saturating_sub(1) as f32),
        target.y,
        target.z.clamp(0.0, size[2].saturating_sub(1) as f32),
    )
}

/// Both startup and live streaming must quantize the same ground crossing.
/// Elevated terrain is resolved by the live survey once it has been loaded.
pub(super) fn plain_window_focus(
    size: [u32; 3],
    ground: i32,
    pose: &Transform,
    projection: &Projection,
) -> [i32; 3] {
    let ray = *pose.forward();
    let p = if matches!(projection, Projection::Perspective(_)) {
        perspective_window_focus(pose.translation, ray, ground as f32, size)
    } else {
        let distance = (ground as f32 - pose.translation.y) / ray.y.min(-0.01);
        pose.translation + ray * distance
    };
    // Clamp before TerrainWindow::around subtracts its half-extent. A valid
    // orthographic view can have its central crossing far outside the map.
    let inside = |v: f32, axis: usize| {
        v.clamp(0.0, size[axis].saturating_sub(1) as f32) as i32
    };
    [inside(p.x, 0), ground, inside(p.z, 2)]
}

#[derive(Resource, Default)]
pub struct Streaming {
    invalid: bool,
    pub(super) map_scale: bool,
    pub(super) props_suspended: bool,
    pub(super) canopy_steps: u8,
    pub(super) meadow_coverage: Option<f32>,
    allocation: Option<Allocation>,
    job: Option<Job>,
    displayed: Option<(Transform, Projection)>,
    prev_want: Option<TerrainWindow>,
    last_view: Option<(Vec3, Quat, f32)>,
    cut_pending: bool,
    spare: Vec<u32>,
    spare_tops: Vec<u16>,
}
struct Allocation {
    generation: u64,
    task: Task<Job>,
}
struct Job {
    window: TerrainWindow,
    generation: u64,
    row: i32,
    retargeted: bool,
    forecast_misses: u8,
    words: Vec<u32>,
    tops: Vec<u16>,
    highest: i32,
    dirty: Vec<std::ops::Range<usize>>,
    repairs: std::collections::BTreeSet<i32>,
    aliases: PatchUnion,
    rows: Vec<Row>,
    changes: Changes,
    costs: Option<[u32; 3]>,
}
impl Streaming {
    pub fn loading(&self) -> bool {
        self.invalid
    }
    /// A valid window can still be hundreds of cells away, gliding toward
    /// the request or waiting on a staging job. The strategic map explicitly
    /// drops its request when only the distant columns are displayed.
    pub(super) fn at_camera_target(&self, published: TerrainWindow) -> bool {
        !self.invalid && self.prev_want.map_or(self.map_scale, |want| want == published)
    }

    /// Cut once the requested terrain arrives. A large jump can span
    /// several updates and interactive movement still uses hysteresis.
    pub(super) fn rebase_lod(&self, published: TerrainWindow) -> bool {
        self.cut_pending && self.at_camera_target(published)
    }

    fn observe_view(&mut self, published: TerrainWindow, pose: Transform, projection: &Projection) {
        // A signed scale also catches transitions between camera types.
        let scale = match projection {
            Projection::Perspective(lens) => (0.5 * lens.fov).tan().recip(),
            Projection::Orthographic(lens) => -match lens.scaling_mode {
                bevy::camera::ScalingMode::FixedVertical { viewport_height } => viewport_height,
                _ => lens.scale,
            },
            _ => 1.,
        };
        let jumped = self.last_view.replace((pose.translation, pose.rotation, scale))
            .is_none_or(|(eye, dir, old)| world_aa::camera_cut(
                eye, pose.translation, dir, pose.rotation, scale / old,
            ));
        self.cut_pending = jumped || (self.cut_pending && !self.at_camera_target(published));
    }

    pub fn invalidate(&mut self) {
        self.last_view = None;
        self.invalid = true;
        self.prev_want = None;
    }
    pub fn progress(&self) -> Option<u32> {
        self.job
            .as_ref()
            .map(|j| ((j.row - j.window.origin[2]) * 100 / j.window.dims[2] as i32) as u32)
            .or_else(|| self.allocation.as_ref().map(|_| 0))
    }
    /// Called after every completed tick and its visible terrain/occupancy
    /// patches. An unfilled row already reads the latest authoritative world.
    pub fn observe(&mut self, sim: &BlastRange, generation: u64, dirty: &[std::ops::Range<usize>]) {
        if let Some(job) = &mut self.job {
            if job.generation == generation {
                job.observe(sim, dirty);
            }
        }
    }
}
#[derive(Default)]
struct Row {
    z: i32,
    input: TerrainRow,
    words: Vec<u32>,
    tops: Vec<u16>,
    dirty: Vec<std::ops::Range<usize>>,
    highest: i32,
}
impl Row {
    fn read(&mut self, w: TerrainWindow) {
        let dx = w.dims[0] as usize;
        let dy = w.dims[1] as usize;
        let stride = dx / 8;
        self.words.resize(stride * dy, 0);
        self.words.fill(0);
        self.tops.resize(dx, 0);
        self.highest = 0;
        for x in self.input.request.as_ref().unwrap().x.clone() {
            let (column, materials) = self.input.column(x).unwrap();
            let top = column.top as i32;
            self.highest = self.highest.max(top);
            self.tops[x as usize % dx] = top.min(w.span(1).end) as u16;
            let shift = (x as usize % dx % 8) * 4;
            let mut word = x as usize % dx / 8 + w.origin[1] as usize % dy * stride;
            for &material in materials {
                self.words[word] |= surface_tint(material, 0, 1) << shift;
                word += stride;
                if word >= self.words.len() {
                    word -= self.words.len();
                }
            }
        }
        for damage in &self.input.damage {
            let i = w.index(damage.position).unwrap();
            let word = i / 8 % self.words.len();
            let shift = (i % 8) * 4;
            self.words[word] = (self.words[word] & !(15 << shift))
                | (surface_tint(damage.material, damage.work, damage.cost) << shift);
        }
    }

    fn diff(&mut self, start: usize, previous: &[u32]) {
        self.dirty.clear();
        let prev = previous.get(start..start + self.words.len());
        for (offset, &word) in self.words.iter().enumerate() {
            let same = match prev {
                Some(slice) => slice[offset] == word,
                None => previous.get(start + offset) == Some(&word),
            };
            if same {
                continue;
            }
            let i = start + offset;
            if let Some(last) = self.dirty.last_mut() {
                if i >= last.end && i - last.end <= 16 {
                    last.end = i + 1;
                    continue;
                }
            }
            self.dirty.push(i..i + 1);
        }
    }
}
/// Exact physical-word union with storage bounded by the volume, even when
/// moving shadows revisit the same words for hundreds of ticks.
struct PatchUnion {
    bits: Vec<u64>,
    words: usize,
}
impl PatchUnion {
    fn new(words: usize) -> Self {
        Self {
            bits: vec![0; words.div_ceil(64)],
            words,
        }
    }
    fn insert(&mut self, span: std::ops::Range<usize>) {
        assert!(span.start <= span.end && span.end <= self.words);
        if span.is_empty() {
            return;
        }
        let first = span.start / 64;
        let last = (span.end - 1) / 64;
        let head = u64::MAX << (span.start % 64);
        let tail = u64::MAX >> (63 - (span.end - 1) % 64);
        if first == last {
            self.bits[first] |= head & tail;
        } else {
            self.bits[first] |= head;
            self.bits[first + 1..last].fill(u64::MAX);
            self.bits[last] |= tail;
        }
    }
    fn ranges(&self) -> Vec<std::ops::Range<usize>> {
        let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
        for (block, &bits) in self.bits.iter().enumerate() {
            let mut bits = bits;
            while bits != 0 {
                let lo = bits.trailing_zeros() as usize;
                let hi = lo + (bits >> lo).trailing_ones() as usize;
                let start = block * 64 + lo;
                let end = block * 64 + hi;
                if let Some(previous) = ranges.last_mut().filter(|r| r.end == start) {
                    previous.end = end;
                } else {
                    ranges.push(start..end);
                }
                bits = if hi == 64 { 0 } else { bits & (u64::MAX << hi) };
            }
        }
        ranges
    }
}
impl Job {
    #[cfg(test)]
    fn new(window: TerrainWindow, generation: u64, words: Vec<u32>) -> Self {
        Self::with_buffers(window, generation, words, Vec::new())
    }

    fn with_buffers(
        window: TerrainWindow,
        generation: u64,
        mut words: Vec<u32>,
        mut tops: Vec<u16>,
    ) -> Self {
        let word_len = window.words();
        if words.len() != word_len {
            words = vec![0; word_len];
        }
        let top_len = (window.dims[0] * window.dims[2]) as usize;
        if tops.len() != top_len {
            tops = vec![0; top_len];
        }
        Self {
            window,
            generation,
            row: window.origin[2],
            retargeted: false,
            forecast_misses: 0,
            words,
            tops,
            highest: 0,
            dirty: Vec::new(),
            repairs: default(),
            aliases: PatchUnion::new(word_len),
            rows: default(),
            changes: default(),
            costs: None,
        }
    }

    /// Retarget an in-flight staging job in place without reallocating `words`
    /// or `tops`. Preserves `aliases` so any live patches already observed on
    /// the old visible GPU volume are still overwritten on publication.
    fn retarget(&mut self, window: TerrainWindow, generation: u64) {
        let started_rows = self.row > self.window.origin[2];
        let same_dims = self.window.dims == window.dims;
        let word_len = window.words();
        if self.words.len() != word_len {
            self.words = vec![0; word_len];
            self.aliases = PatchUnion::new(word_len);
        }
        let top_len = (window.dims[0] * window.dims[2]) as usize;
        if self.tops.len() != top_len {
            self.tops = vec![0; top_len];
        }
        if started_rows && same_dims {
            self.retargeted = true;
        }
        self.window = window;
        self.forecast_misses = 0;
        self.generation = generation;
        self.row = window.origin[2];
        self.highest = 0;
        self.dirty.clear();
        self.repairs.clear();
        self.costs = None;
    }

    fn observe(&mut self, sim: &BlastRange, dirty: &[std::ops::Range<usize>]) {
        if self.row > self.window.origin[2] {
            self.changes
                .update_padded(
                    sim,
                    self.generation,
                    self.window.span(0),
                    self.window.origin[2]..self.row,
                    self.window.dims[2] as usize,
                )
                .expect("completed rows respect their padded window and row budget");
            self.repairs.extend(self.changes.rows.iter().copied());
        }
        // Include changes to the old visible GPU volume, including shadows.
        for span in dirty {
            self.aliases.insert(span.clone());
        }
    }
    #[cfg(test)]
    fn step(&mut self, sim: &BlastRange, previous: &[u32]) -> bool {
        self.step_in(
            sim,
            previous,
            bevy::tasks::ComputeTaskPool::try_get().map(|p| &**p),
        )
    }
    fn step_rows(&mut self, sim: &BlastRange, previous: &[u32], max_rows: i32) -> bool {
        self.step_rows_in(
            sim,
            previous,
            max_rows,
            PARALLEL_ROW_SLOTS as usize,
            bevy::tasks::ComputeTaskPool::try_get().map(|p| &**p),
        )
    }
    #[cfg(test)]
    fn step_in(
        &mut self,
        sim: &BlastRange,
        previous: &[u32],
        pool: Option<&bevy::tasks::TaskPool>,
    ) -> bool {
        self.step_rows_in(sim, previous, ROWS_PER_FRAME, ROWS_PER_FRAME as usize, pool)
    }
    fn step_rows_in(
        &mut self,
        sim: &BlastRange,
        previous: &[u32],
        max_rows: i32,
        slot_cap: usize,
        pool: Option<&bevy::tasks::TaskPool>,
    ) -> bool {
        let w = self.window;
        let costs = Header::of(sim, self.generation).costs;
        if self.costs.is_some_and(|old| old != costs) {
            self.repairs.extend(w.origin[2]..self.row);
        }
        self.costs = Some(costs);
        let slab = w.dims[0] as usize * w.dims[1] as usize / 8;
        let mut remaining = max_rows.max(1) as usize;
        let slot_cap = slot_cap.max(1);
        while remaining > 0 {
            let batch = remaining.min(slot_cap);
            let end = (self.row + batch as i32).min(w.span(2).end);
            let mut selected: Vec<_> = (self.row..end).collect();
            for z in &selected {
                self.repairs.remove(z);
            }
            self.row = end;
            while selected.len() < batch {
                let Some(z) = self.repairs.pop_first() else {
                    break;
                };
                selected.push(z);
            }
            if selected.is_empty() {
                break;
            }
            remaining -= selected.len();
            self.rows
                .resize_with(self.rows.len().max(selected.len()), Row::default);
            let rows = &mut self.rows[..selected.len()];
            for (row, z) in rows.iter_mut().zip(selected) {
                row.z = z;
            }
            let process = |row: &mut Row| {
                capture_row(&mut row.input, sim, self.generation, w, w.span(0), row.z);
                row.read(w);
                let start = row.z as usize % w.dims[2] as usize * slab;
                row.diff(start, previous);
            };
            if let Some(pool) = pool.filter(|p| p.thread_num() > 1 && rows.len() > 1) {
                let chunk = rows.len().div_ceil(pool.thread_num() * 2).max(1);
                pool.scope(|scope| {
                    for group in rows.chunks_mut(chunk) {
                        scope.spawn(async move {
                            for row in group {
                                process(row);
                            }
                        });
                    }
                });
            } else {
                for row in rows.iter_mut() {
                    process(row);
                }
            }
            for row in rows {
                let start = row.z as usize % w.dims[2] as usize * slab;
                self.words[start..start + slab].copy_from_slice(&row.words);
                let top_start = row.z as usize % w.dims[2] as usize * w.dims[0] as usize;
                self.tops[top_start..top_start + w.dims[0] as usize].copy_from_slice(&row.tops);
                self.highest = self.highest.max(row.highest);
                for span in row.dirty.drain(..) {
                    if let Some(last) = self.dirty.last_mut() {
                        if span.start >= last.end && span.start - last.end <= 16 {
                            last.end = span.end;
                            continue;
                        }
                    }
                    self.dirty.push(span);
                }
            }
            // A heavily edited row may need repeated repairs. Keep their union,
            // never an unbounded history of repeated upload ranges.
            for span in self.dirty.drain(..) {
                self.aliases.insert(span);
            }
        }
        self.row == w.span(2).end && self.repairs.is_empty()
    }
}

/// The publication scope finishes before detached rows are packed. At most
/// eight full-width rows' columns are resident. Narrow entering strips can
/// group more Z rows without increasing that material/column budget.
fn capture_row(
    row: &mut TerrainRow,
    sim: &BlastRange,
    generation: u64,
    window: TerrainWindow,
    xs: std::ops::Range<i32>,
    z: i32,
) {
    row.update_padded(
        sim,
        generation,
        Request {
            x: xs,
            y: window.span(1),
            z,
        },
        Budget {
            columns: window.dims[0] as usize,
            cells: window.dims[0] as usize * window.dims[1] as usize,
        },
    )
    .expect("terrain requests respect the nonnegative window and column budget");
}

pub(super) fn write_slab(
    sim: &BlastRange,
    generation: u64,
    window: TerrainWindow,
    words: &mut [u32],
    tops: &mut [u16],
    xs: std::ops::Range<i32>,
    zs: std::ops::Range<i32>,
    incremental: bool,
    pool: Option<&bevy::tasks::TaskPool>,
) -> (i32, Vec<std::ops::Range<usize>>) {
    let dx = window.dims[0] as usize;
    let slab = dx * window.dims[1] as usize / 8;
    let dz = window.dims[2] as usize;
    let pool = pool.filter(|p| p.thread_num() > 1 && xs.len() * zs.len() >= 512);
    if xs.is_empty() || zs.is_empty() {
        return (0, Vec::new());
    }
    let admitted_rows = (PARALLEL_ROW_SLOTS as usize * dx / xs.len())
        .min(zs.len())
        .max(1);
    let mut inputs: Vec<TerrainRow> = (0..admitted_rows).map(|_| TerrainRow::default()).collect();
    let mut highest = 0;
    let mut dirty = Vec::new();
    let mut z = zs.start;
    while z < zs.end {
        let base = z as usize % dz;
        let end = zs
            .end
            .min(z + (dz - base) as i32)
            .min(z + admitted_rows as i32);
        let n = (end - z) as usize;
        let inputs = &mut inputs[..n];
        let capture = |i: usize, row: &mut TerrainRow| {
            capture_row(row, sim, generation, window, xs.clone(), z + i as i32)
        };
        if let Some(pool) = pool.filter(|_| n > 1) {
            let chunk = n.div_ceil(pool.thread_num() * 2).max(1);
            pool.scope(|scope| {
                for (i, rows) in inputs.chunks_mut(chunk).enumerate() {
                    scope.spawn(async move {
                        for (j, row) in rows.iter_mut().enumerate() {
                            capture(i * chunk + j, row);
                        }
                    });
                }
            });
        } else {
            for (i, row) in inputs.iter_mut().enumerate() {
                capture(i, row);
            }
        }
        let words = &mut words[base * slab..(base + n) * slab];
        let tops = &mut tops[base * dx..(base + n) * dx];
        let results = if let Some(pool) = pool.filter(|_| n > 1) {
            let chunk = n.div_ceil(pool.thread_num() * 2).max(1);
            pool.scope(|scope| {
                for (i, ((inputs, words), tops)) in inputs
                    .chunks(chunk)
                    .zip(words.chunks_mut(chunk * slab))
                    .zip(tops.chunks_mut(chunk * dx))
                    .enumerate()
                {
                    scope.spawn(async move {
                        write_rows(inputs, window, words, tops, base + i * chunk, incremental)
                    });
                }
            })
        } else {
            vec![write_rows(inputs, window, words, tops, base, incremental)]
        };
        for (top, patches) in results {
            highest = highest.max(top);
            dirty.extend(patches);
        }
        z = end;
    }
    (highest, dirty)
}

fn write_rows(
    inputs: &[TerrainRow],
    window: TerrainWindow,
    words: &mut [u32],
    tops: &mut [u16],
    base_z: usize,
    incremental: bool,
) -> (i32, Vec<std::ops::Range<usize>>) {
    let mut highest = 0;
    let mut dirty: Vec<std::ops::Range<usize>> = Vec::new();
    let mut before: Vec<(usize, u32)> = Vec::new();

    // Remember only rows that can change. Sky already empty in both the
    // old and new slab needs no write, allocation or GPU upload.
    assert!(window.dims[0].is_multiple_of(8));

    let dx = window.dims[0] as usize;
    let dy = window.dims[1] as usize;
    let row_words = dx / 8;
    let slab_words = row_words * dy;
    for input in inputs {
        let request = input.request.as_ref().unwrap();
        let xs = request.x.clone();
        let z = request.z;
        assert!(xs.start % 8 == 0 && xs.end % 8 == 0);
        let z_words = (z as usize % window.dims[2] as usize - base_z) * slab_words;
        let next_top = xs
            .clone()
            .map(|x| input.column(x).unwrap().0.top as i32)
            .max()
            .unwrap_or(window.origin[1]);
        // `terrain_origin.w` is a conservative ceiling for every old
        // occupied cell. Newly exposed columns can only extend it to
        // `next_top`; scanning the remaining empty sky on every eight-
        // voxel camera nudge wasted most of this loop's work.
        let slot = |x: i32| x as usize % dx + dx * (z as usize % window.dims[2] as usize - base_z);
        let old_top = xs
            .clone()
            .map(|x| u32::from(tops[slot(x)]))
            .max()
            .unwrap_or(0);
        let scan_end = (old_top as i32).max(next_top).min(window.span(1).end);
        for y in window.origin[1]..scan_end {
            let mut x = xs.start;
            while x < xs.end {
                let wrapped_x = x as usize % dx;
                let n = (xs.end - x).min((dx - wrapped_x) as i32);
                let i = z_words + y as usize % dy * row_words + wrapped_x / 8;
                let span = i..i + n as usize / 8;
                if !incremental || y < next_top || words[span.clone()].iter().any(|w| *w != 0) {
                    if incremental {
                        before.extend(
                            words[span.clone()]
                                .iter()
                                .enumerate()
                                .map(|(offset, &word)| (span.start + offset, word)),
                        );
                    }
                    words[span].fill(0);
                }
                x += n;
            }
        }
        for x in xs.clone() {
            let (column, materials) = input.column(x).unwrap();
            let top = column.top as i32;
            highest = (highest).max(top);
            tops[slot(x)] = top.min(window.span(1).end) as u16;
            let wrapped_x = x as usize % dx;
            let shift = (wrapped_x % 8) * 4;
            let base = z_words + wrapped_x / 8;
            let mut word = base + window.origin[1] as usize % dy * row_words;
            for &material in materials {
                // Entering rows were cleared above. A column has a fixed
                // nibble and advances by one packed row, not three modulo
                // operations plus a bounds query for every voxel.
                words[word] |= surface_tint(material, 0, 1) << shift;
                word += row_words;
                if word >= base + slab_words {
                    word -= slab_words;
                }
            }
        }
        for damage in &input.damage {
            let i = window.index(damage.position).unwrap();
            let word = i / 8 - base_z * slab_words;
            let shift = (i % 8) * 4;
            words[word] = (words[word] & !(15 << shift))
                | (surface_tint(damage.material, damage.work, damage.cost) << shift);
        }
        // A toroidal slot often receives exactly the material it already
        // held. Publish actual differences, including old solids becoming
        // air, instead of every row in the entering slab.
        for (i, old) in before.drain(..) {
            if words[i] == old {
                continue;
            }
            if let Some(last) = dirty.last_mut() {
                if last.end == base_z * slab_words + i {
                    last.end += 1;
                    continue;
                }
            }
            dirty.push(base_z * slab_words + i..base_z * slab_words + i + 1);
        }
    }
    (highest, dirty)
}

pub fn camera(
    scene: Res<Scene>,
    mut camera: Query<(&mut Transform, &mut Projection, &Camera), With<GasCamera>>,
    mut gas: ResMut<GasInput>,
    mut visual: ResMut<moving::Visual>,
    mut stream: ResMut<Streaming>,
    mut profile: ResMut<profile::Profile>,
) {
    let Ok((mut transform, mut projection, camera)) = camera.single_mut() else {
        return;
    };
    let previous_view = stream.last_view;
    stream.observe_view(gas.window, *transform, &projection);
    let started = profile.camera_tour.then(std::time::Instant::now);
    let mut work = profile::CameraWork {
        enabled: started.is_some(),
        kind: "idle",
        ..default()
    };
    let aspect = camera
        .logical_viewport_size()
        .map_or(16.0 / 9.0, |v| v.x / v.y.max(1.0));
    let physical_height_px = camera
        .physical_viewport_size()
        .map(|v| v.y.max(1) as f32)
        .or_else(|| camera.logical_viewport_size().map(|v| v.y.max(1.0)))
        .unwrap_or(1080.0);
    let local_limit = window_height_limit(-*transform.forward(), aspect, scene.sim.size());
    let prefetch_limit = prefetch_height_limit(scene.sim.size(), local_limit, physical_height_px);
    let viewport_height = match *projection {
        Projection::Orthographic(ref p) => match p.scaling_mode {
            bevy::camera::ScalingMode::FixedVertical { viewport_height } => Some(viewport_height),
            _ => None,
        },
        _ => None,
    };
    let at_map_scale = !stream.invalid
        && viewport_height
            .is_some_and(|h| map_scale(scene.sim.size(), h, local_limit, stream.map_scale));
    let woodland = viewport_height
        .filter(|_| scene.sim.layout.as_ref().is_some_and(|map| map.scattered_forest));
    stream.canopy_steps = woodland.map_or(0, |h| canopy_steps(h, local_limit, prefetch_limit));
    stream.meadow_coverage = woodland.map(|h| meadow_coverage(h, local_limit, prefetch_limit));
    let next_props_suspended = !stream.invalid
        && viewport_height.is_some_and(|h| {
            props_suspended(
                scene.sim.size(),
                h,
                local_limit,
                prefetch_limit,
                stream.props_suspended,
            )
        });
    // Above `prefetch_limit`, 4x4 distant columns project below 1.0 physical pixel
    // per edge (< 1.5 px across their 45-degree diagonal); suspend streaming so
    // whole-map pans cost nothing. Below `prefetch_limit`, keep `stream.map_scale`
    // for far-plane framing while pre-staging the 1x1 voxel window around focus.
    gas.distant_only = suspend_window(at_map_scale, viewport_height, prefetch_limit);
    if gas.distant_only {
        work.measure(3, || {
            stream.allocation = None;
            if let Some(job) = stream.job.take() {
                stream.spare = job.words;
                stream.spare_tops = job.tops;
            }
        });
        work.kind = "map";
        stream.map_scale = true;
        stream.props_suspended = true;
        stream.displayed = None;
        stream.prev_want = None;
        gas.params.terrain.w = 0.0;
        if let Some(start) = started {
            profile.camera_details(work);
            profile.measure_camera(1, start.elapsed());
        }
        return;
    }
    stream.map_scale = at_map_scale;
    stream.props_suspended = next_props_suspended;
    if at_map_scale {
        stream.displayed = None;
    }
    // Keep the previous valid local window & prop mask mounted while an async Job
    // is in flight so zoom-out/pan NEVER drops to coarse 4x4 blocks mid-transition.
    if stream.props_suspended || !gas.terrain_valid {
        gas.params.terrain.w = 0.0;
    }
    let ray = *transform.forward();
    let plain = plain_window_focus(scene.sim.size(), scene.sim.ground_level(), &transform, &projection);
    let upland = gas.params.world_quality.z > 1.5 && gas.ground_survey.is_some();
    let focus = if upland {
        upland::focus(
            &scene.sim,
            transform.translation,
            ray,
            matches!(*projection, Projection::Perspective(_)),
            plain,
        )
    } else {
        plain
    };
    let want = TerrainWindow::around(scene.sim.size(), focus, TERRAIN_WINDOW, WINDOW_STEP);
    let prev_want = stream.prev_want.replace(want);
    let live_y = gas.window.origin[1];
    let actual_y = want.origin[1];
    let mut request = want;
    let mut later = actual_y;
    if at_map_scale && upland && !stream.invalid && ray.y <= -0.15 {
        if let Some(lead) = viewport_height.and_then(|h| upland::lead_eye(previous_view, &transform, ray, h)) {
            let (early, future) = upland::plan(live_y, actual_y, |t| {
                let eye = transform.translation.lerp(lead, t);
                let centre = upland::focus(&scene.sim, eye, ray, false, plain);
                TerrainWindow::around(scene.sim.size(), centre, TERRAIN_WINDOW, WINDOW_STEP).origin[1]
            });
            request.origin[1] = early;
            later = future;
        }
    }
    let max_shift = WINDOW_STEP
        * if at_map_scale {
            PREFETCH_SHIFT_STEPS
        } else {
            ACTIVE_SHIFT_STEPS
        };
    if stream
        .allocation
        .as_ref()
        .is_some_and(|allocation| allocation.generation != scene.generation)
    {
        stream.allocation = None;
    }
    if stream
        .job
        .as_ref()
        .is_some_and(|j| j.generation != scene.generation)
    {
        work.measure(3, || {
            let job = stream.job.take().unwrap();
            stream.spare = job.words;
            stream.spare_tops = job.tops;
        });
    }
    let stage_rows = if at_map_scale {
        PREFETCH_STAGE_ROWS
    } else {
        ACTIVE_STAGE_ROWS
    };
    let stopped_cut = stream.cut_pending
        && previous_view == stream.last_view
        && prev_want == Some(want)
        && request == want;
    if !stream.invalid
        && !stage_stopped_cut(gas.window, request, stopped_cut, max_shift, stage_rows)
    {
        if let Some(step_want) = glide_step_window(gas.window, request, max_shift) {
            let paused_early = at_map_scale && upland && previous_view.is_some()
                && previous_view == stream.last_view && prev_want == Some(want);
            let held = stream.job.as_mut().is_some_and(|job| {
                !job.retargeted && upland::hold_early(
                    &mut job.forecast_misses,
                    paused_early,
                    job.window.origin[1],
                    live_y,
                )
            });
            if !held && (stream.allocation.is_some() || stream.job.is_some()) {
                work.measure(3, || {
                    stream.allocation = None;
                    if let Some(job) = stream.job.take() {
                        stream.spare = job.words;
                        stream.spare_tops = job.tops;
                    }
                });
            }
            if step_want != gas.window {
                let had = gas.window;
                work.kind = "shift";
                work.measure(6, || {
                    write_window_for(&scene.sim, scene.generation, &mut gas, step_want, Some(had))
                });
                work.measure(4, || moving::occupancy(&scene.sim, &mut gas, &mut visual));
                work.measure(5, || gas.advance(render::gas::gas_clock(scene.sim.tick)));
            } else if at_map_scale {
                work.kind = "map";
            }
            if !at_map_scale {
                stream.displayed = Some((*transform, projection.clone()));
            }
            if let Some(start) = started {
                profile.camera_details(work);
                profile.measure_camera(1, start.elapsed());
            }
            return;
        }
    }
    work.kind = "staging";
    let invalid = stream.invalid;
    if let Some(job) = &mut stream.job {
        let started_rows = job.row > job.window.origin[2];
        let settled = !invalid && upland && !job.retargeted
            && upland::braking(&mut job.forecast_misses, live_y, job.window.origin[1], actual_y, later);
        if settled || should_retarget_job(
            invalid,
            job.window,
            started_rows,
            job.retargeted,
            want,
            prev_want,
            max_shift,
        ) {
            job.retarget(want, scene.generation);
        }
    }
    if stream.job.is_none() {
        // Only the staging destination may use the projected band.
        // Cuts, camera readiness and XZ tracking use the actual focus.
        let mut want = want;
        want.origin[1] = upland::landing(live_y, request.origin[1], later);
        work.measure(0, || {
            if let Some(allocation) = &mut stream.allocation {
                if let Some(mut job) = block_on(poll_once(&mut allocation.task)) {
                    let started_rows = job.row > job.window.origin[2];
                    if should_retarget_job(
                        invalid,
                        job.window,
                        started_rows,
                        job.retargeted,
                        want,
                        prev_want,
                        max_shift,
                    ) {
                        job.retarget(want, scene.generation);
                    }
                    stream.job = Some(job);
                    stream.allocation = None;
                }
            } else if stream.spare.len() == want.words() {
                let words = std::mem::take(&mut stream.spare);
                let tops = std::mem::take(&mut stream.spare_tops);
                stream.job = Some(Job::with_buffers(want, scene.generation, words, tops));
            } else {
                // Initialize the potentially large cold staging window before reading
                // any rows. Warm reuses above bypass the async round-trip completely.
                let words = std::mem::take(&mut stream.spare);
                let tops = std::mem::take(&mut stream.spare_tops);
                let generation = scene.generation;
                stream.allocation = Some(Allocation {
                    generation,
                    task: AsyncComputeTaskPool::get()
                        .spawn(async move { Job::with_buffers(want, generation, words, tops) }),
                });
            }
        });
    }
    if work.measure(1, || {
        stream
            .job
            .as_mut()
            .is_some_and(|job| job.step_rows(&scene.sim, &gas.terrain_words, stage_rows))
    }) {
        work.kind = "publish";
        let job = stream.job.take().unwrap();
        let want = job.window;
        work.measure(2, || {
            let old_dims = gas.window.dims;
            let old_len = gas.terrain_words.len();
            let new_len = job.words.len();
            let was_invalid = !gas.terrain_valid;
            let old = std::mem::replace(&mut gas.terrain_words, Arc::new(job.words));
            if let Ok(words) = Arc::try_unwrap(old) {
                stream.spare = words;
            }
            gas.window = want;
            stream.spare_tops = std::mem::replace(&mut gas.terrain_column_top, job.tops);
            if was_invalid || want.dims != old_dims || new_len != old_len {
                gas.replace_terrain_dirty(0..new_len);
            } else {
                gas.publish_terrain(job.dirty.into_iter().chain(job.aliases.ranges()));
            }
            gas.terrain_valid = true;
            if was_invalid {
                gas.atmosphere.invalidate_masks(want);
            }
            gas.params.terrain = Vec4::new(
                want.dims[0] as f32,
                want.dims[1] as f32,
                want.dims[2] as f32,
                0.0,
            );
            let ceiling = job
                .highest
                .max(scene.sim.gun.at[1] + 64)
                .min(want.span(1).end) as f32;
            gas.params.terrain_origin = Vec4::new(
                want.origin[0] as f32,
                want.origin[1] as f32,
                want.origin[2] as f32,
                ceiling,
            );
        });
        work.measure(3, || {
            drop(job.aliases);
            drop(job.rows);
            moving::replace_terrain(&mut visual);
        });
        work.measure(4, || moving::occupancy(&scene.sim, &mut gas, &mut visual));
        work.measure(5, || gas.advance(render::gas::gas_clock(scene.sim.tick)));
        stream.invalid = false;
        if !at_map_scale {
            stream.displayed = Some((*transform, projection.clone()));
        }
    } else if scene.sim.size()[0] <= TERRAIN_WINDOW[0] && scene.sim.size()[2] <= TERRAIN_WINDOW[2] {
        if let Some((t, p)) = &stream.displayed {
            *transform = *t;
            *projection = p.clone();
        }
    }
    if let Some(start) = started {
        profile.camera_details(work);
        profile.measure_camera(1, start.elapsed());
    }
}

#[cfg(test)]
pub(super) fn bench(sim: &BlastRange, gas: &GasInput, focus: [i32; 3]) {
    let window = TerrainWindow::around(sim.size(), focus, TERRAIN_WINDOW, WINDOW_STEP);
    let mut job = Job::new(window, 0, Vec::new());
    let mut samples = Vec::new();
    loop {
        let start = std::time::Instant::now();
        let done = job.step_rows(sim, &gas.terrain_words, ACTIVE_STAGE_ROWS);
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        if done {
            break;
        }
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "INTERACTION staged-sector steps={} p99_ms={:.3} max_ms={:.3} total_ms={:.3} patches={}",
        samples.len(),
        samples[samples.len() * 99 / 100],
        samples.last().unwrap(),
        samples.iter().sum::<f64>(),
        job.aliases.ranges().len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_route_pose_clamps_off_map_crossings_before_window_arithmetic() {
        let size = [10000, 1024, 10000];
        let pose = Transform::from_xyz(-3.0e9, 400., 3.0e9)
            .looking_at(Vec3::new(-3.0e9 - 1024., 272., 3.0e9), Vec3::Y);
        let view = Projection::Orthographic(OrthographicProjection::default_3d());
        let centre = plain_window_focus(size, 272, &pose, &view);
        assert_eq!(centre, [0, 272, 9999]);
        let window = TerrainWindow::around(size, centre, TERRAIN_WINDOW, WINDOW_STEP);
        assert!(window.holds(centre));
    }

    #[test]
    fn first_route_pose_targets_the_published_valley_window() {
        let size = [10000, 1024, 10000];
        let pose = Transform::from_xyz(4405.366, 673.138, 3931.167)
            .looking_at(Vec3::new(3447., 313., 4326.), Vec3::Y);
        let view = Projection::Orthographic(OrthographicProjection::default_3d());
        let centre = plain_window_focus(size, 272, &pose, &view);
        let window = TerrainWindow::around(size, centre, TERRAIN_WINDOW, WINDOW_STEP);
        assert_eq!(window.origin, [2696, 176, 3728]);
        let lens = Projection::Perspective(PerspectiveProjection::default());
        let perspective = plain_window_focus(size, 272, &pose, &lens);
        let p = perspective_window_focus(pose.translation, *pose.forward(), 272., size);
        assert_eq!(perspective, [p.x as i32, 272, p.z as i32]);
    }

    #[test]
    fn overview_window_resumes_on_approach_and_in_perspective() {
        assert!(suspend_window(true, Some(7200.), 6000.));
        assert!(!suspend_window(false, Some(7200.), 6000.));
        assert!(!suspend_window(true, Some(6000.), 6000.));
        assert!(!suspend_window(true, None, 6000.));
    }

    #[cfg(test)]
    #[test]
    fn detached_row_packing_matches_direct_world_after_source_mutation() {
        let mut sim = BlastRange::new(config(false, false));
        let window = TerrainWindow {
            origin: [64, 8, 80],
            dims: [64, 64, 64],
        };
        sim.world.queue_edit(voxel::world::Edit::put(72, 24, 82, 3));
        sim.world
            .queue_edit(voxel::world::Edit::put(73, 24, 82, 10));
        sim.world.flush();
        sim.surface_work.insert([72, 24, 82], 380);
        let mut expected = vec![0; (window.dims[0] * window.dims[1] / 8) as usize];
        for x in window.span(0) {
            for y in window.span(1) {
                let p = [x, y, 82];
                let material = sim_core::blast::material(&sim.world, p);
                let i = window.index(p).unwrap();
                let word = i / 8 % expected.len();
                expected[word] |= surface_material(&sim, p, material) << ((i % 8) * 4);
            }
        }
        let mut row = Row { z: 82, ..default() };
        capture_row(&mut row.input, &sim, 7, window, window.span(0), 82);
        let captured = row.input.clone();
        sim.world.queue_dig(72, 24, 82);
        sim.world.flush();
        sim.surface_work.clear();
        sim.config.steel_resistance *= 2;
        row.read(window);
        assert_eq!(row.words, expected);
        assert_eq!(row.input, captured);
        assert_eq!(row.input.header.generation, 7);
        assert_eq!(
            surface_tint(3, u32::MAX, 1),
            10,
            "saturated work cannot overflow presentation"
        );
    }

    #[cfg(test)]
    #[test]
    fn staged_cost_change_repairs_completed_rows_and_ignores_old_generation_observation() {
        let mut sim = BlastRange::new(config(false, false));
        let window = TerrainWindow {
            origin: [64, 8, 80],
            dims: [64, 64, 64],
        };
        sim.world.queue_edit(voxel::world::Edit::put(72, 24, 82, 3));
        sim.world.flush();
        let work = sim_core::blast::material_work(3, &sim.config) / 2;
        sim.surface_work.insert([72, 24, 82], work);
        let previous = vec![0; window.words()];
        let mut job = Job::new(window, 7, previous.clone());
        assert!(!job.step_in(&sim, &previous, None));
        let i = window.index([72, 24, 82]).unwrap();
        let before = (job.words[i / 8] >> ((i % 8) * 4)) & 15;
        sim.config.steel_resistance *= 2;
        let mut steps = 0;
        while !job.step_in(&sim, &previous, None) {
            steps += 1;
            assert!(steps < 20);
        }
        let after = (job.words[i / 8] >> ((i % 8) * 4)) & 15;
        assert_ne!(
            before, after,
            "cost changes on pause refresh already captured scars"
        );
        assert_eq!(after, surface_material(&sim, [72, 24, 82], 3));
        assert!(job.rows.len() <= ROWS_PER_FRAME as usize);
        let mut stream = Streaming {
            job: Some(job),
            ..default()
        };
        sim.world.queue_dig(72, 24, 82);
        sim.world.flush();
        stream.observe(&sim, 8, &[]);
        assert!(stream.job.as_ref().unwrap().repairs.is_empty());
        stream.observe(&sim, 7, &[]);
        assert!(stream.job.as_ref().unwrap().repairs.contains(&82));
    }

    #[test]
    fn patch_union_matches_dense_reference_for_repeated_wrapped_ranges() {
        for words in [1, 63, 64, 65, 129, 4093] {
            let mut union = PatchUnion::new(words);
            let mut reference = vec![false; words];
            let mut seed = 17u32;
            for pass in 0..1000 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let a = seed as usize % (words + 1);
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let b = seed as usize % (words + 1);
                let span = a.min(b)..a.max(b);
                union.insert(span.clone());
                reference[span].fill(true);
                if pass % 37 == 0 {
                    let mut actual = vec![false; words];
                    let ranges = union.ranges();
                    assert!(ranges.windows(2).all(|r| r[0].end < r[1].start));
                    for span in ranges {
                        actual[span].fill(true);
                    }
                    assert_eq!(actual, reference);
                }
            }
            assert_eq!(union.bits.len(), words.div_ceil(64));
        }
    }

    #[test]
    fn staged_parallel_rows_replay_live_edits_and_old_shadow_uploads() {
        for workers in [1, 2, 4] {
            let pool = bevy::tasks::TaskPoolBuilder::new()
                .num_threads(workers)
                .build();
            let mut sim = BlastRange::new(config(false, false));
            let window = TerrainWindow {
                origin: [64, 8, 80],
                dims: [64, 64, 64],
            };
            let mut previous = vec![0; window.words()];
            let mut job = Job::new(window, 0, previous.clone());
            assert!(!job.step_in(&sim, &previous, Some(&pool)));
            // Both additions/removals and a cosmetic-only surface change on
            // a completed row must replay. Future/outside rows must not queue.
            sim.world.queue_edit(voxel::world::Edit::put(72, 24, 82, 3));
            sim.world.queue_dig(75, 8, 83);
            sim.world
                .queue_edit(voxel::world::Edit::put(96, 22, 110, 2));
            sim.world.queue_dig(300, 8, 300);
            sim.world.flush();
            sim.surface_work.insert([72, 24, 82], 380);
            sim.surface_changed.push([72, 24, 82]);
            // A unit changed the old visible volume *after* its sky word
            // matched this staged row. The new GPU window must clear it.
            let shadow = window.index([100, 50, 82]).unwrap() / 8;
            previous[shadow] = u32::MAX;
            job.observe(
                &sim,
                &[shadow..shadow + 1, shadow - 1..shadow, shadow..shadow + 2],
            );
            assert_eq!(job.repairs.iter().copied().collect::<Vec<_>>(), [82, 83]);
            assert_eq!(
                job.aliases
                    .ranges()
                    .into_iter()
                    .find(|r| r.contains(&shadow))
                    .map(|r| (r.start, r.end)),
                Some((shadow - 1, shadow + 2)),
                "late overlapping shadow patches form one range"
            );
            let mut steps = 1;
            while !job.step_in(&sim, &previous, Some(&pool)) {
                steps += 1;
                assert!(steps < 20, "repairs cannot prevent completion");
            }
            // Changes after the initial scan finished still replay, without
            // rebuilding the full volume or running unbounded repair work.
            sim.world.queue_dig(72, 24, 82);
            sim.world.flush();
            job.observe(&sim, &[]);
            assert!(!job.repairs.is_empty());
            assert!(job.step_in(&sim, &previous, Some(&pool)));
            let mut direct = GasInput::default();
            direct.terrain_words = Arc::new(vec![0; window.words()]);
            write_window(&sim, &mut direct, window, None);
            assert!(moving::cells(&sim, &window).is_empty());
            assert_eq!(
                &job.words,
                direct.terrain_words.as_ref(),
                "{workers} workers"
            );
            assert_eq!(job.tops, direct.terrain_column_top);
            for span in job.dirty.into_iter().chain(job.aliases.ranges()) {
                previous[span.clone()].copy_from_slice(&job.words[span]);
            }
            assert_eq!(
                previous, job.words,
                "GPU patches include late old occupancy at {workers} workers"
            );
        }
    }

    #[test]
    fn invalidated_detail_holds_the_loading_boundary_even_at_map_scale() {
        let mut stream = Streaming { map_scale: true, ..default() };
        assert!(!stream.loading());
        stream.invalidate();
        assert!(stream.loading());
    }

    #[test]
    fn large_camera_cut_rebases_once_after_publication() {
        let start = TerrainWindow { origin: [400, 200, 320], dims: [1280, 192, 1280] };
        let mut target = start;
        target.origin[2] += WINDOW_STEP * 80;
        let mut stream = Streaming { prev_want: Some(start), ..default() };
        let projection = Projection::Perspective(PerspectiveProjection::default());
        let initial = Transform::from_xyz(450., 230., 380.);
        stream.observe_view(start, initial, &projection);
        assert!(stream.rebase_lod(start));
        stream.observe_view(start, initial, &projection);
        assert!(!stream.rebase_lod(start));
        let next = Transform::from_xyz(450., 230., 1020.);
        stream.observe_view(start, next, &projection);
        stream.prev_want = Some(target);
        for _ in 0..4 {
            stream.observe_view(start, next, &projection);
            assert!(!stream.rebase_lod(start));
        }
        assert!(stream.rebase_lod(target));
        stream.observe_view(target, next, &projection);
        assert!(!stream.rebase_lod(target));
        stream.observe_view(target, Transform::from_xyz(451., 230., 1021.), &projection);
        assert!(!stream.rebase_lod(target));
        stream.observe_view(target, next, &Projection::Orthographic(OrthographicProjection::default_3d()));
        assert!(stream.rebase_lod(target));
    }

    #[test]
    fn stopped_camera_cut_uses_the_shorter_bounded_route() {
        let start = TerrainWindow { origin: [840, 176, 1176], dims: [1280, 192, 1280] };
        let mut target = start;
        target.origin[2] = 608;
        for (rows, steps) in [
            (PREFETCH_STAGE_ROWS, PREFETCH_SHIFT_STEPS),
            (ACTIVE_STAGE_ROWS, ACTIVE_SHIFT_STEPS),
        ] {
            let shift = WINDOW_STEP * steps;
            assert!(glide_step_window(start, target, shift).is_some());
            assert!(!stage_stopped_cut(start, target, false, shift, rows));
            assert!(stage_stopped_cut(start, target, true, shift, rows));
            let mut short = start;
            short.origin[0] += 3 * shift;
            assert!(!stage_stopped_cut(start, short, true, shift, rows));
            let mut above = target;
            above.origin[1] += WINDOW_STEP;
            assert!(!stage_stopped_cut(start, above, true, shift, rows));
            let mut shorter = target;
            shorter.dims[2] /= 2;
            assert!(!stage_stopped_cut(start, shorter, true, shift, rows));
        }
    }

    #[test]
    fn paused_captures_wait_for_staging_and_glide_but_allow_the_strategic_map() {
        let start = TerrainWindow { origin: [400, 200, 320], dims: [1280, 192, 1280] };
        let mut target = start;
        target.origin[2] += WINDOW_STEP * 80;
        let mut stream = Streaming::default();
        assert!(!stream.at_camera_target(start));
        stream.prev_want = Some(target);
        let mut actual = start;
        for i in 1..=20 {
            actual = glide_step_window(actual, target, WINDOW_STEP * ACTIVE_SHIFT_STEPS).unwrap();
            assert_eq!(stream.at_camera_target(actual), i == 20);
        }
        stream.map_scale = true;
        assert!(!stream.at_camera_target(start));
        stream.prev_want = None;
        assert!(stream.at_camera_target(start));
        stream.invalidate();
        assert!(!stream.at_camera_target(start));
    }

    #[test]
    fn map_scale_hysteresis_only_suspends_streaming_on_large_maps() {
        let size = [10_000, 192, 10_000];
        assert!(!map_scale([640, 192, 640], 10_000.0, 600.0, false));
        assert!(!map_scale(size, 659.0, 600.0, false));
        assert!(map_scale(size, 661.0, 600.0, false));
        assert!(map_scale(size, 630.0, 600.0, true));
        assert!(!map_scale(size, 600.0, 600.0, true));
    }
    #[test]
    fn default_sector_fit_returns_to_detail_at_any_aspect_and_orientation() {
        let size = [10_000, 192, 10_000];
        for aspect in [1332.0 / 1022.0, 16.0 / 9.0, 9.0 / 16.0] {
            for orbit in [0.0, 1.2, 2.6, 4.8] {
                for pitch in [-0.3, 0.0, 0.3] {
                    let offset = orbit_offset(Vec3::new(-155.0, 420.0, 320.0), orbit, pitch);
                    let local_limit = window_height_limit(offset, aspect, size);
                    let direction_limit = window_height_limit(offset.normalize(), aspect, size);
                    assert!((direction_limit - local_limit).abs() < 0.001);
                    for was_map in [false, true] {
                        assert!(
                            !map_scale(size, local_limit, direction_limit, was_map),
                            "default sector suspended detail: {aspect} {orbit} {pitch} {was_map}"
                        );
                    }
                    assert!(map_scale(size, local_limit * 1.2, direction_limit, false));
                }
            }
        }
    }
    #[test]
    fn staged_rows_match_whole_window_after_wrapping_and_damage() {
        let mut sim = BlastRange::new(config(false, false));
        for p in [[72, 8, 96], [91, 11, 110], [122, 12, 100]] {
            sim.world.queue_dig(p[0], p[1], p[2]);
        }
        sim.world
            .queue_edit(voxel::world::Edit::put(104, 20, 96, 3));
        sim.surface_work.insert([104, 20, 96], 380);
        sim.world.flush();
        let window = TerrainWindow {
            origin: [64, 0, 80],
            dims: [64, 64, 64],
        };
        let mut direct = GasInput::default();
        direct.terrain_words = Arc::new(vec![0; window.words()]);
        write_window(&sim, &mut direct, window, None);
        // This window excludes all units, so the terrain alone must match.
        assert!(moving::cells(&sim, &window).is_empty());
        let before = vec![0x77777777; window.words()];
        let mut job = Job::new(window, 0, before.clone());
        let mut steps = 1;
        while !job.step(&sim, &before) {
            steps += 1;
        }
        assert_eq!(steps, 8);
        assert_eq!(&job.words, direct.terrain_words.as_ref());
        for workers in [1, 2, 4, 8] {
            let pool = bevy::tasks::TaskPoolBuilder::new()
                .num_threads(workers)
                .build();
            for origin in [
                [0, 0, 0],
                [56, 0, 72],
                [72, 0, 88],
                [64, 0, 72],
                [56, 0, 80],
            ] {
                let mut streamed = GasInput::default();
                streamed.terrain_words = Arc::new(vec![0; window.words()]);
                let previous = TerrainWindow {
                    origin,
                    dims: window.dims,
                };
                write_window(&sim, &mut streamed, previous, None);
                let mut patched = streamed.terrain_words.as_ref().clone();
                streamed.terrain_dirty.clear();
                write_window_in(&sim, &mut streamed, window, Some(previous), Some(&pool));
                assert_eq!(streamed.terrain_words, direct.terrain_words);
                assert_eq!(streamed.terrain_column_top, direct.terrain_column_top);
                for r in &streamed.terrain_dirty {
                    patched[r.clone()].copy_from_slice(&streamed.terrain_words[r.clone()]);
                }
                assert_eq!(
                    patched, job.words,
                    "streamed dents must be included in upload patches"
                );
            }
        }
        let mut uploaded = before;
        for r in job.aliases.ranges() {
            uploaded[r.clone()].copy_from_slice(&job.words[r]);
        }
        assert_eq!(
            uploaded, job.words,
            "including previously solid cells becoming air"
        );
    }

    #[test]
    fn retargeted_job_preserves_observed_aliases_and_matches_final_window() {
        let pool = bevy::tasks::TaskPoolBuilder::new().num_threads(4).build();
        let mut sim = BlastRange::new(config(false, false));
        sim.world
            .queue_edit(voxel::world::Edit::put(176, 20, 192, 3));
        sim.surface_work.insert([176, 20, 192], 320);
        sim.world.flush();
        let intermediate = TerrainWindow {
            origin: [64, 0, 80],
            dims: [64, 64, 64],
        };
        let final_window = TerrainWindow {
            origin: [160, 0, 176],
            dims: [64, 64, 64],
        };
        let previous = vec![0; final_window.words()];
        let mut job = Job::new(intermediate, 0, previous.clone());
        assert!(!job.step_rows_in(&sim, &previous, 16, 16, Some(&pool)));
        // Simulate a unit shadow dirtying the old visible GPU volume before retargeting.
        let shadow = final_window.index([192, 48, 180]).unwrap() / 8;
        let mut gpu_buffer = previous.clone();
        gpu_buffer[shadow] = u32::MAX;
        job.observe(&sim, &[shadow..shadow + 1]);

        let words_ptr = job.words.as_ptr();
        let tops_ptr = job.tops.as_ptr();
        job.retarget(final_window, 0);
        assert_eq!(job.words.as_ptr(), words_ptr, "retarget must reuse words buffer");
        assert_eq!(job.tops.as_ptr(), tops_ptr, "retarget must reuse tops buffer");
        assert!(job.step_rows_in(&sim, &previous, 64, 32, Some(&pool)));

        let mut direct = GasInput::default();
        direct.terrain_words = Arc::new(vec![0; final_window.words()]);
        write_window(&sim, &mut direct, final_window, None);
        assert!(moving::cells(&sim, &final_window).is_empty());
        assert_eq!(&job.words, direct.terrain_words.as_ref());
        assert_eq!(job.tops, direct.terrain_column_top);
        for span in job.dirty.into_iter().chain(job.aliases.ranges()) {
            gpu_buffer[span.clone()].copy_from_slice(&job.words[span]);
        }
        assert_eq!(
            gpu_buffer, job.words,
            "retargeted GPU upload must clear observed old occupancy and match final window"
        );
    }

    #[test]
    fn glide_step_bounds_inline_columns_and_converges_without_second_staging_pass() {
        let mut current = TerrainWindow {
            origin: [1024, 0, 2048],
            dims: TERRAIN_WINDOW,
        };
        let target = TerrainWindow {
            origin: [1024 + 256, 0, 2048 - 256],
            dims: TERRAIN_WINDOW,
        };
        for (steps_cap, expected_frames) in [(ACTIVE_SHIFT_STEPS, 8), (PREFETCH_SHIFT_STEPS, 16)] {
            let max_shift = WINDOW_STEP * steps_cap;
            let mut w = current;
            let mut frames = 0;
            while w != target {
                let next = glide_step_window(w, target, max_shift)
                    .expect("256-voxel move must stay inside glide limit");
                for a in [0, 2] {
                    assert!((next.origin[a] - w.origin[a]).abs() <= max_shift);
                    assert_eq!(next.origin[a].rem_euclid(WINDOW_STEP), 0);
                }
                w = next;
                frames += 1;
                assert!(frames <= expected_frames);
            }
            assert_eq!(frames, expected_frames);
        }
        let far = TerrainWindow {
            origin: [1024 + WINDOW_STEP * (GLIDE_LIMIT_STEPS + 2), 0, 2048],
            dims: TERRAIN_WINDOW,
        };
        assert!(glide_step_window(current, far, WINDOW_STEP * ACTIVE_SHIFT_STEPS).is_none());
        current.origin[1] = 8;
        assert!(glide_step_window(current, target, WINDOW_STEP * ACTIVE_SHIFT_STEPS).is_none());
    }

    #[test]
    fn perspective_window_focus_offsets_forward_along_look_ray_and_clamps() {
        let size = [10_000, 192, 10_000];
        let eye = Vec3::new(4000.0, 360.0, 3050.0);
        // Shallow forward look along +Z -> shifts window center forward by +420 units (+42 m).
        let fwd = Vec3::new(0.0, -0.20, 0.98).normalize();
        let focus = perspective_window_focus(eye, fwd, 256.0, size);
        assert!((focus.z - (eye.z + 420.0)).abs() < 1.0, "got {focus:?}");
        assert!((focus.x - eye.x).abs() < 1e-3);

        // Medium downward look hitting ground within 420 units -> stops at ground hit cleanly.
        let low_focus = perspective_window_focus(Vec3::new(4000.0, 320.0, 3050.0), fwd, 256.0, size);
        assert!(low_focus.z > 3350.0 && low_focus.z < 3380.0, "got {low_focus:?}");

        // Steep downward look close to ground -> clamped to ground hit distance, never overshoots.
        let steep = Vec3::new(0.0, -0.95, 0.31225).normalize();
        let near_focus = perspective_window_focus(Vec3::new(4000.0, 296.0, 3050.0), steep, 256.0, size);
        assert!(near_focus.z > 3050.0 && near_focus.z < 3080.0, "got {near_focus:?}");

        // Near map edge -> clamped cleanly inside [0, size - 1].
        let edge_focus = perspective_window_focus(Vec3::new(9900.0, 360.0, 9900.0), fwd, 256.0, size);
        assert!(edge_focus.z <= 9999.0);
    }

    #[test]
    fn canopy_transfer_finishes_before_the_hysteresis_band_in_both_directions() {
        let size = [10000, 1024, 10000];
        for (limit, prefetch) in [(590.256, 4320.), (460., 920.), (1000., 2500.)] {
            let mut last = 0;
            for h in 1..=3100 {
                let height = h as f32;
                let step = canopy_steps(height, limit, prefetch);
                assert!(step >= last && step - last <= 1);
                last = step;
                if !map_scale(size, height, limit, false) {
                    assert_eq!(step, 0);
                }
                if props_suspended(size, height, limit, prefetch, true)
                    || props_suspended(size, height, limit, prefetch, false)
                {
                    assert_eq!(step, CANOPY_STEPS);
                }
            }
        }
        assert_eq!(canopy_steps(1380., 590.256, 4320.), CANOPY_STEPS);
    }

    #[test]
    fn meadow_coverage_spans_the_prop_sleep_band_at_every_prefetch_limit() {
        for (limit, prefetch) in [(590.256, 4320.), (460., 920.), (1000., 2500.)] {
            let from = props_return_height(limit, prefetch);
            let until = props_exit_height(limit, prefetch);
            let mut last = 1.;
            for h in 0..=3100 {
                let v = meadow_coverage(h as f32, limit, prefetch);
                assert!(v <= last && last - v < 0.012);
                if h as f32 <= from { assert_eq!(v, 1.); }
                if h as f32 >= until { assert_eq!(v, 0.); }
                last = v;
            }
        }
        let size = [10000, 1024, 10000];
        let h = 1416.615;
        assert!(props_suspended(size, h, 590.256, 4320., true));
        assert!(!props_suspended(size, h, 590.256, 4320., false));
        assert!((0.2..0.35).contains(&meadow_coverage(h, 590.256, 4320.)));
    }

    #[test]
    fn props_suspended_hysteresis_keeps_kamenets_and_tactical_zoom_active() {
        let size = [10_000, 192, 10_000];
        let local_limit = 463.5;
        let prefetch_limit = 4320.0;
        // Kamenets at height 535 and tactical views up to ~1200 keep WKM3 props active.
        assert!(!props_suspended(size, 535.0, local_limit, prefetch_limit, false));
        assert!(!props_suspended(size, 1180.0, local_limit, prefetch_limit, false));
        // Entering strategic zoom >= 2.6 * local_limit suspends props.
        assert!(props_suspended(size, 1220.0, local_limit, prefetch_limit, false));
        // Wide 30% hysteresis band prevents oscillation between 2.0x and 2.6x.
        assert!(props_suspended(size, 1050.0, local_limit, prefetch_limit, true));
        assert!(!props_suspended(size, 920.0, local_limit, prefetch_limit, true));
        // Small maps never suspend props.
        assert!(!props_suspended([640, 192, 640], 10_000.0, local_limit, prefetch_limit, false));
    }

    #[test]
    fn continuous_fast_pan_publishes_on_schedule_and_settles_via_retarget() {
        let mk = |x: i32| TerrainWindow {
            origin: [x, 0, 1024],
            dims: TERRAIN_WINDOW,
        };
        // Fast pan speeds that exceed `WINDOW_STEP * RETARGET_STEPS` within one cycle
        // must never retarget a running job mid-pass, guaranteeing publication on schedule.
        for (speed, shift_steps, stage_rows, expected_frames) in [
            (
                128,
                ACTIVE_SHIFT_STEPS,
                ACTIVE_STAGE_ROWS,
                (TERRAIN_WINDOW[2] as i32) / ACTIVE_STAGE_ROWS,
            ),
            (
                48,
                PREFETCH_SHIFT_STEPS,
                PREFETCH_STAGE_ROWS,
                (TERRAIN_WINDOW[2] as i32) / PREFETCH_STAGE_ROWS,
            ),
        ] {
            let max_shift = WINDOW_STEP * shift_steps;
            // 1. Cold async-allocation start (`row == origin[2]` before frame 1 steps):
            // frame 1 may snap `job_window` once before any rows are built, then frames
            // 2..=expected_frames must never reset progress and must publish on schedule.
            let mut job_window = mk(1024);
            let mut row = job_window.origin[2];
            let mut retargeted = false;
            let mut prev_want = Some(job_window);
            let mut published = false;
            for frame in 1..=expected_frames {
                let want = mk(1024 + frame * speed);
                let started = row > job_window.origin[2];
                if should_retarget_job(
                    false,
                    job_window,
                    started,
                    retargeted,
                    want,
                    prev_want,
                    max_shift,
                ) {
                    assert_eq!(frame, 1, "running job reset mid-pass on frame {frame}");
                    if started {
                        retargeted = true;
                    }
                    job_window = want;
                    row = job_window.origin[2];
                }
                prev_want = Some(want);
                row = (row + stage_rows).min(job_window.origin[2] + job_window.dims[2] as i32);
                if row == job_window.origin[2] + job_window.dims[2] as i32 {
                    published = true;
                    assert_eq!(frame, expected_frames);
                    break;
                }
            }
            assert!(published);

            // 2. Warm spare-buffer start (frame 0 already stepped `stage_rows`):
            // zero retargets occur across all remaining frames.
            job_window = mk(1024);
            row = job_window.origin[2] + stage_rows;
            prev_want = Some(job_window);
            published = false;
            for frame in 1..expected_frames {
                let want = mk(1024 + frame * speed);
                assert!(
                    !should_retarget_job(
                        false,
                        job_window,
                        true,
                        false,
                        want,
                        prev_want,
                        max_shift,
                    ),
                    "warm running job retargeted during continuous pan on frame {frame}"
                );
                prev_want = Some(want);
                row = (row + stage_rows).min(job_window.origin[2] + job_window.dims[2] as i32);
                if row == job_window.origin[2] + job_window.dims[2] as i32 {
                    published = true;
                    assert_eq!(frame, expected_frames - 1);
                    break;
                }
            }
            assert!(published);

            // 3. Variable-speed oscillation (`expected_frames - 2` fast frames followed by
            // one slow `max_shift` frame, repeated 21 cycles): drive a real `Job` through
            // `Job::with_buffers` and `Job::retarget`, verifying at most 1 post-capture
            // reset per job and repeated publications instead of resetting forever.
            let mk_light = |x: i32| TerrainWindow {
                origin: [x, 0, 1024],
                dims: [64, 8, TERRAIN_WINDOW[2]],
            };
            let cycle = expected_frames - 1;
            let initial = mk_light(1024);
            let mut spare = Vec::new();
            let mut spare_tops = Vec::new();
            let mut active_job = Some({
                let mut j = Job::with_buffers(initial, 0, Vec::new(), Vec::new());
                j.row += stage_rows;
                j
            });
            let mut previous = initial;
            let mut publications = 0usize;
            let mut discarded_resets_in_job = 0usize;
            let mut total_discarded_resets = 0usize;
            for frame in 1..=(21 * cycle) {
                let phase = (frame - 1) % cycle;
                let dir = if ((frame - 1) / cycle) % 2 == 0 { 1 } else { -1 };
                let step = if phase == cycle - 1 { max_shift } else { speed };
                let want = mk_light(previous.origin[0] + dir * step);
                if let Some(job) = &mut active_job {
                    let started_rows = job.row > job.window.origin[2];
                    if should_retarget_job(
                        false,
                        job.window,
                        started_rows,
                        job.retargeted,
                        want,
                        Some(previous),
                        max_shift,
                    ) {
                        job.retarget(want, 0);
                        if started_rows {
                            assert!(job.retargeted, "Job::retarget must record started reset");
                            discarded_resets_in_job += 1;
                            total_discarded_resets += 1;
                            assert!(
                                discarded_resets_in_job <= 1,
                                "job discarded captured rows more than once before publishing"
                            );
                        }
                    }
                }
                if active_job.is_none() {
                    active_job = Some(Job::with_buffers(
                        want,
                        0,
                        std::mem::take(&mut spare),
                        std::mem::take(&mut spare_tops),
                    ));
                    discarded_resets_in_job = 0;
                }
                previous = want;
                let job = active_job.as_mut().unwrap();
                job.row = (job.row + stage_rows).min(job.window.span(2).end);
                if job.row == job.window.span(2).end {
                    let done = active_job.take().unwrap();
                    spare = done.words;
                    spare_tops = done.tops;
                    publications += 1;
                    discarded_resets_in_job = 0;
                }
            }
            assert!(
                total_discarded_resets > 0,
                "oscillation sequence must exercise post-capture Job::retarget"
            );
            assert!(
                publications >= 10,
                "variable-speed pan starved publication: only {publications} publications"
            );

            // Once a >384-voxel jump stops (`want == prev_want`), an in-flight job
            // retargets once, refuses a second retarget, and never retargets while `invalid`.
            job_window = mk(1024);
            let stopped = mk(1024 + 512);
            assert!(!should_retarget_job(
                true,
                job_window,
                true,
                false,
                stopped,
                Some(stopped),
                max_shift
            ));
            assert!(should_retarget_job(
                false,
                job_window,
                true,
                false,
                stopped,
                Some(stopped),
                max_shift
            ));
            assert!(!should_retarget_job(
                false,
                job_window,
                true,
                true,
                mk(1024 + 1024),
                Some(mk(1024 + 1024)),
                max_shift
            ));
        }
    }

    #[test]
    fn prefetch_height_limit_keeps_distant_cells_sub_one_and_a_half_pixels_through_4k() {
        let size = [10_000, 512, 10_000];
        let step = render::gas::distant::grid(size)[2] as f32;
        for px_h in [900.0_f32, 1080.0, 1440.0, 2160.0] {
            let cutoff = prefetch_height_limit(size, 588.0, px_h);
            let edge_px = step * px_h / cutoff;
            let diag_px = edge_px * std::f32::consts::SQRT_2;
            assert!(edge_px <= 1.0001, "px_h={px_h} edge_px={edge_px}");
            assert!(diag_px < 1.5, "px_h={px_h} diag_px={diag_px}");
        }
    }
}
