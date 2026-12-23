//! Small, render-only free-surface disturbances. The volume solver owns the
//! wet cells. A shell excites a staggered velocity field in a local window.
//! Only adjacent wet cells exchange flux, so a berm between pools stays dry.
//! Depth in metres, cell size in metres, all world positions in decimetres.

use sim_core::blast::water::{Water, MESH_SIDE};
use std::sync::Arc;

const SIDE: usize = 160;
const AREA: usize = SIDE * SIDE;
pub const PATCHES: usize = 3;
const CELL: f32 = 0.1;
const DT: f32 = 1.0 / sim_core::TICKS_PER_SECOND as f32;
const G: f32 = 9.81;
const MAX_DEPTH: u32 = 32; // Saturate phase speed in water deeper than 3.2 m.
pub const LIFE: f32 = 3.2;
const RADIUS: usize = 8;
// One count followed by contiguous pages. XZ, elevation, start time, then
// two consecutive slope/foam/wetness words per cell, interpolated on the GPU.
const STRIDE: usize = 4 + 2 * AREA;
pub(super) const WORDS: usize = 1 + PATCHES * STRIDE;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Impact {
    pub at: [f32; 3],
    pub born: f32,
    pub seed: u32,
}

#[derive(Default, Clone)]
pub struct Snapshot(Option<Arc<Vec<u32>>>);

impl Snapshot {
    pub(super) fn changed(&self, last: &Self) -> bool {
        match (&self.0, &last.0) {
            (None, None) => false,
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            _ => true,
        }
    }

    pub(super) fn words(&self) -> &[u32] {
        self.0.as_deref().map_or(&[0], |v| v.as_slice())
    }
}

// Read the contiguous column under the contact plane, stopping at an air
// pocket or a bridge. Do not query or iterate water outside this window.
// Chunk lookups are amortised over up to 64 columns and eight strata.
fn depths(water: &Water, origin: [u32; 2], level: f32) -> Vec<f32> {
    let mut depth = vec![0.0; AREA];
    let top = (level.ceil() as u32).saturating_sub(1);
    let floor = top.saturating_sub(MAX_DEPTH - 1);
    let max_fill = water.tuning.units_per_voxel.max(1) as f32;
    let [x0, z0] = origin;
    const {
        assert!(MESH_SIDE == 8 && SIDE % 8 == 0);
    }
    debug_assert_eq!((x0 | z0) % 8, 0);
    for iz in (0..SIDE).step_by(8) {
        for ix in (0..SIDE).step_by(8) {
            let tx = (x0 + ix as u32) / 8;
            let tz = (z0 + iz as u32) / 8;
            let mut active = u64::MAX;
            for ty in (floor / 8..=top / 8).rev() {
                let Some((_, _, chunk)) = water.chunk_cells([tx, ty, tz]) else {
                    break;
                };
                let start = floor.saturating_sub(ty * 8) as usize;
                let end = (top - ty * 8).min(7) as usize;
                let mut remaining = active;
                while remaining != 0 {
                    let col = remaining.trailing_zeros() as usize;
                    remaining &= remaining - 1;
                    let i = ix + col / 8 + (iz + col % 8) * SIDE;
                    for k in (start..=end).rev() {
                        let units = chunk[col * 8 + k];
                        if units == 0 {
                            active &= !(1u64 << col);
                            break;
                        }
                        depth[i] += CELL * (units as f32 / max_fill).min(1.0);
                    }
                }
                if active == 0 {
                    break;
                }
            }
        }
    }
    depth
}

#[derive(Default, Clone, Copy)]
struct Point {
    eta: f32, // free-surface displacement
    previous: f32,
    foam: f32,
    stain: f32,
}

struct Face {
    a: u16,
    b: u16,
    flux: f32,
    acceleration: f32,
    retain: f32,
}

struct Grid {
    wet: Vec<usize>,
    bank: Vec<(usize, usize)>,
    faces: Vec<Face>,
    depth: Vec<f32>,
    point: Vec<Point>,
    steps: usize,
    c: f32,
}

fn neighbours(i: usize) -> impl Iterator<Item = usize> {
    let col = i % SIDE;
    [
        (col != 0).then(|| i - 1),
        (col + 1 < SIDE).then_some(i + 1),
        i.checked_sub(SIDE),
        (i + SIDE < AREA).then_some(i + SIDE),
    ]
    .into_iter()
    .flatten()
}

impl Grid {
    fn new(depth: Vec<f32>, center: usize) -> Self {
        Self::build(depth, Some(center))
    }

    fn build(depth: Vec<f32>, impact: Option<usize>) -> Self {
        const {
            assert!(AREA <= u16::MAX as usize);
        }
        let max_h = depth.iter().copied().fold(0.0f32, f32::max);
        let steps = ((DT * (2.0 * G * max_h).sqrt()) / (0.84 * CELL))
            .ceil()
            .max(1.0) as usize;
        let dt = DT / steps as f32;
        let c = dt / CELL;
        let mut wet = Vec::new();
        let mut bank = Vec::new();
        let mut faces = Vec::new();
        let mut point = vec![Point::default(); AREA];
        // Restrict even the initiating pressure footprint to the wet
        // component within the radius. A winding inlet cannot be bypassed.
        let mut w = vec![0.0f32; AREA];
        let mut queue = Vec::with_capacity(2 * RADIUS * RADIUS);
        let center = impact.unwrap_or_default();
        if impact.is_some() && depth[center] > 0.0 {
            queue.push(center);
            w[center] = 1.0;
        }
        let mut next = 0;
        while next < queue.len() {
            let i = queue[next];
            next += 1;
            for j in neighbours(i) {
                if depth[j] <= 0.0 || w[j] > 0.0 {
                    continue;
                }
                let d2 = (j % SIDE).abs_diff(center % SIDE).pow(2)
                    + (j / SIDE).abs_diff(center / SIDE).pow(2);
                if d2 >= RADIUS * RADIUS {
                    continue;
                }
                w[j] = (1.0 - d2 as f32 / (RADIUS * RADIUS) as f32).powi(2)
                    * (-(d2 as f32) / 9.0).exp();
                queue.push(j);
            }
        }
        for i in 0..AREA {
            if depth[i] <= 0.0 {
                continue;
            }
            point[i].foam = (w[i] * 1.25).min(1.0);
            wet.push(i);
            let edge = (i % SIDE)
                .min(SIDE - 1 - i % SIDE)
                .min(i / SIDE)
                .min(SIDE - 1 - i / SIDE);
            // Lose energy gradually at an artificial window edge. A real
            // shoreline inside the window keeps the no-flow condition.
            let sponge = 24.0 * (1.0 - edge as f32 / 16.0).max(0.0).powi(2);
            for j in neighbours(i) {
                if depth[j] <= 0.0 {
                    bank.push((i, j));
                } else if j > i {
                    let h = 2.0 * depth[i] * depth[j] / (depth[i] + depth[j]);
                    let kick = (depth[i].min(depth[j]) * 0.36).min(0.57);
                    faces.push(Face {
                        a: i as u16,
                        b: j as u16,
                        flux: if w[i] > 0.0 && w[j] > 0.0 {
                            kick * (w[i] - w[j])
                        } else {
                            0.0
                        },
                        acceleration: G * h * c,
                        retain: (-dt * (0.69 + 0.22 / (0.14 + h) + sponge)).exp(),
                    });
                }
            }
        }
        Self {
            wet,
            bank,
            faces,
            depth,
            point,
            steps,
            c,
        }
    }

    // A crater or a moving front can change the column buffer while a
    // wave is still alive. Keep velocities on surviving faces. A new
    // connection starts at rest, and removed cells cannot carry a signal.
    fn remesh(&mut self, depth: Vec<f32>) {
        let mask_changed = self
            .depth
            .iter()
            .zip(&depth)
            .any(|(&a, &b)| (a == 0.0) != (b == 0.0));
        let mut next = Self::build(depth, None);
        for &i in &next.wet {
            if self.depth[i] > 0.0 {
                next.point[i] = self.point[i];
            }
        }
        for &(_, i) in &next.bank {
            next.point[i].stain = self.point[i].stain;
        }
        // Both face lists are in ascending (a,b) order by construction.
        let mut cursor = self.faces.iter().peekable();
        for f in &mut next.faces {
            while cursor.peek().is_some_and(|p| (p.a, p.b) < (f.a, f.b)) {
                cursor.next();
            }
            if let Some(p) = cursor.next_if(|p| (p.a, p.b) == (f.a, f.b)) {
                f.flux = p.flux;
            }
        }
        // A newly isolated puddle must not keep an artificial level offset.
        // Subtracting a component-wide mean preserves all interior gradients.
        if mask_changed {
            let mut seen = vec![false; AREA];
            let mut component = Vec::new();
            for &start in &next.wet {
                if seen[start] {
                    continue;
                }
                seen[start] = true;
                component.clear();
                component.push(start);
                let mut sum = 0.0f64;
                let mut index = 0;
                while index < component.len() {
                    let i = component[index];
                    index += 1;
                    sum += f64::from(next.point[i].eta);
                    for j in neighbours(i) {
                        if next.depth[j] > 0.0 && !seen[j] {
                            seen[j] = true;
                            component.push(j);
                        }
                    }
                }
                let mean = (sum / component.len() as f64) as f32;
                for &i in &component {
                    next.point[i].eta -= mean;
                    next.point[i].previous = next.point[i].eta;
                }
            }
        }
        *self = next;
    }

    fn advance(&mut self) {
        let p = &mut self.point;
        for _ in 0..self.steps {
            // Complete the velocity half-step for all faces before changing
            // any heights, then debit and credit the very same volume.
            for f in &mut self.faces {
                f.flux = (f.flux + f.acceleration * (p[f.a as usize].eta - p[f.b as usize].eta))
                    * f.retain;
            }
            for f in &self.faces {
                let transfer = f.flux * self.c;
                p[f.a as usize].eta -= transfer;
                p[f.b as usize].eta += transfer;
            }
        }
        for &i in &self.wet {
            let speed = (p[i].eta - p[i].previous).abs();
            p[i].foam = (p[i].foam * 0.944).max(((speed - 0.009) * 19.0).min(1.0));
            p[i].previous = p[i].eta;
        }
        for v in p.iter_mut() {
            v.stain *= 0.993
        }
        for &(i, j) in &self.bank {
            let contact = (p[i].eta * 90.0).clamp(0.0, 1.0);
            p[j].stain = p[j].stain.max(contact);
            p[i].foam = p[i].foam.max(contact * 0.63);
        }
    }

    fn pack(&self, out: &mut [u32]) {
        let sample = |j: usize, i: usize| {
            if self.depth[j] > 0.0 {
                self.point[j].eta
            } else {
                self.point[i].eta
            }
        };
        let slope = |a: f32, b: f32| {
            ((a - b) * (0.5 / CELL) * 254.0 + 128.0)
                .round()
                .clamp(1.0, 255.0) as u32
        };
        // Byte 128 decodes to exactly zero slope, including dry banks. Both
        // spatial and temporal filtering operate on the signed slope.
        out.fill(0x8080);
        for &i in &self.wet {
            if !(1..SIDE - 1).contains(&(i % SIDE)) || !(1..SIDE - 1).contains(&(i / SIDE)) {
                continue;
            }
            let dx = slope(sample(i - 1, i), sample(i + 1, i));
            let dz = slope(sample(i - SIDE, i), sample(i + SIDE, i));
            let foam = (self.point[i].foam * 255.0).round() as u32;
            out[i] = dx | dz << 8 | foam << 16;
        }
        for &(_, i) in &self.bank {
            out[i] |= ((self.point[i].stain * 255.0).round() as u32) << 24;
        }
    }
}

struct Patch {
    event: Impact,
    origin: [u32; 2],
    water_revision: u64,
    grid: Grid,
    tick: u32,
    start: Vec<u32>,
    end: Vec<u32>,
}

impl Patch {
    fn new(water: &Water, event: Impact) -> Self {
        let [x, y, z] = event.at;
        let origin = [x, z].map(|v| (v as u32).saturating_sub((SIDE / 2) as u32) & !7);
        let center = (x as u32 - origin[0]) as usize + (z as u32 - origin[1]) as usize * SIDE;
        let mut grid = Grid::new(depths(water, origin, y), center);
        let mut start = vec![0; AREA];
        let mut end = vec![0; AREA];
        grid.pack(&mut start);
        grid.advance();
        grid.pack(&mut end);
        Self {
            event,
            origin,
            water_revision: water.revision(),
            grid,
            tick: 0,
            start,
            end,
        }
    }

    fn refresh(&mut self, water: &Water) -> bool {
        if self.water_revision == water.revision() {
            return false;
        }
        self.water_revision = water.revision();
        let d = depths(water, self.origin, self.event.at[1]);
        if d == self.grid.depth {
            return false;
        }
        self.grid.remesh(d);
        self.grid.pack(&mut self.end);
        // Keep a paused edit from exposing the previous topology.
        self.start.copy_from_slice(&self.end);
        true
    }

    fn advance_to(&mut self, tick: u32) {
        if self.tick == tick {
            return;
        }
        if self.tick + 1 == tick {
            std::mem::swap(&mut self.start, &mut self.end);
        } else {
            for _ in self.tick + 1..tick {
                self.grid.advance();
            }
            self.grid.pack(&mut self.start);
        }
        self.grid.advance();
        self.tick = tick;
        self.grid.pack(&mut self.end);
    }

    fn store(&self, words: &mut Vec<u32>) {
        words.extend([
            self.origin[0],
            self.origin[1],
            self.event.at[1].to_bits(),
            (self.tick as f32 * DT).to_bits(),
        ]);
        words.extend_from_slice(&self.start);
        words.extend_from_slice(&self.end);
    }
}

/// Ephemeral presentation state. At most three contact windows. An idle
/// water surface has no patch allocation, solver work or per-frame upload.
#[derive(Default)]
pub struct Player {
    generation: u64,
    patches: Vec<Patch>,
    last: Snapshot,
}

impl Player {
    pub fn reset(&mut self) {
        self.patches.clear();
        self.last = Snapshot::default();
    }

    /// Events must be the same newest-first shell contacts as the first
    /// entries in GasParams::ripples. The shader keeps analytic wakes.
    pub fn sample(
        &mut self,
        generation: u64,
        water: &Water,
        now: f32,
        events: impl Iterator<Item = Impact>,
    ) -> Snapshot {
        if self.generation != generation {
            self.reset();
            self.generation = generation;
        }
        let mut count = 0;
        let mut dirty = false;
        for event in events.take(PATCHES) {
            let age = (now - event.born).max(0.0);
            if age >= LIFE
                || !age.is_finite()
                || event
                    .at
                    .iter()
                    .any(|v| !v.is_finite() || *v < 0.0 || *v > 16384.0)
            {
                break;
            }
            let tick = (age / DT).floor() as u32;
            let reusable = self.patches[count..]
                .iter()
                .position(|p| p.event == event && p.tick <= tick);
            if let Some(offset) = reusable {
                if offset != 0 {
                    self.patches.swap(count, count + offset);
                    dirty = true;
                }
            } else {
                if self.patches.len() == PATCHES {
                    self.patches.pop();
                }
                self.patches.insert(count, Patch::new(water, event));
                dirty = true;
            }
            let patch = &mut self.patches[count];
            dirty |= patch.refresh(water);
            dirty |= patch.tick != tick;
            patch.advance_to(tick);
            count += 1;
        }
        if count == 0 {
            self.reset();
        } else if dirty || self.patches.len() != count {
            self.patches.truncate(count);
            let mut words = Vec::with_capacity(1 + count * STRIDE);
            words.push(count as u32);
            for patch in &self.patches {
                patch.store(&mut words)
            }
            self.last = Snapshot(Some(Arc::new(words)));
        }
        self.last.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Water {
        let mut water = Water::new();
        for x in 47..=78 {
            for z in 43..=82 {
                if x == 62 {
                    continue;
                }
                for y in 4..=11 {
                    assert!(water.edit_volume([x, y, z], true));
                }
            }
        }
        water
    }
    const HIT: Impact = Impact {
        at: [60.2, 12.0, 64.8],
        born: 0.0,
        seed: 1,
    };

    #[test]
    fn shader_layout_and_interpolation_clock_match_the_upload() {
        let shader = include_str!("../gas_draw.wgsl");
        let base = super::super::ground_detail::TOTAL_WORDS;
        for (name, value) in [
            ("WAVE_BASE", base),
            ("WAVE_COUNT", PATCHES),
            ("WAVE_SIDE", SIDE),
        ] {
            assert!(shader.contains(&format!("const {name}:u32={value}u;")));
        }
        assert_eq!(sim_core::TICKS_PER_SECOND, 20);
        assert_eq!(WORDS, 1 + PATCHES * (4 + 2 * SIDE * SIDE));
    }

    #[test]
    fn consecutive_wet_cells_below_the_surface_define_depth() {
        let mut water = pool();
        assert!(water.edit_volume([60, 8, 64], false));
        let d = depths(&water, [0, 0], 12.0);
        let at = |x: usize, z: usize| d[x + z * SIDE];
        assert!((at(60, 64) - 0.3).abs() < 0.0001);
        assert!((at(61, 64) - 0.8).abs() < 0.0001);
        assert_eq!(at(62, 64), 0.0);
        assert_eq!(at(63, 41), 0.0);
        assert!((at(78, 82) - 0.8).abs() < 0.0001);
        assert!(water.edit_volume([9401, 80, 9009], true));
        let hill = depths(&water, [9400, 9008], 81.0);
        assert_eq!(hill[SIDE + 1], 0.1);
        assert_eq!(hill.iter().copied().sum::<f32>(), 0.1);
    }

    #[test]
    fn wave_reflects_at_shore_without_kicking_the_neighbouring_pond() {
        let water = pool();
        let mut g = Grid::new(depths(&water, [0, 0], 12.0), 60 + 64 * SIDE);
        let mut max_volume_error = 0.0f64;
        let mut moved = 0.0f32;
        let mut stain = 0.0f32;
        let mut later = 0.0f32;
        let mut packed = vec![0; AREA];
        for t in 0..120 {
            g.advance();
            let net = g
                .wet
                .iter()
                .map(|&i| f64::from(g.point[i].eta))
                .sum::<f64>();
            max_volume_error = max_volume_error.max(net.abs() * 10.0); // litres
            stain = stain.max(g.point[62 + 64 * SIDE].stain);
            for &i in &g.wet {
                let v = g.point[i];
                assert!(v.eta.is_finite() && v.eta.abs() < 0.25);
                if i % SIDE > 62 {
                    assert_eq!((v.eta, v.foam), (0.0, 0.0))
                }
                moved = moved.max(v.eta.abs());
                if t >= 110 {
                    later = later.max(v.eta.abs())
                }
            }
        }
        g.pack(&mut packed);
        assert_eq!(packed[63 + 64 * SIDE], 0x8080);
        assert!(packed[62 + 64 * SIDE] >> 24 > 0);
        assert!(moved > 0.008 && later < moved * 0.1 && stain > 0.05);
        assert!(max_volume_error < 0.0001);
        println!(
            "shore test max drift {max_volume_error:.8} L, peak {moved:.6} m, late {later:.6} m"
        );
    }

    #[test]
    fn paused_replay_rewind_and_expiry_do_not_leak_a_window_or_change_water() {
        let water = pool();
        let old = (water.revision(), water.stats().units);
        let mut player = Player::default();
        let a = player.sample(1, &water, 0.31, [HIT].into_iter());
        let b = player.sample(1, &water, 0.33, [HIT].into_iter());
        assert!(!b.changed(&a));
        assert_eq!(a.words().len(), STRIDE + 1);
        assert_eq!(a.words()[0], 1);
        assert_eq!(a.words()[1..3], [0, 0]);
        assert_eq!(a.words()[3], 12.0f32.to_bits());
        let t = player.sample(1, &water, 0.41, [HIT].into_iter());
        assert!(t.changed(&a));
        assert_ne!(t.words(), a.words());
        let rewind = player.sample(1, &water, 0.31, [HIT].into_iter());
        assert_eq!(a.words(), rewind.words());
        for i in 0..7 {
            let frame = player.sample(
                1,
                &water,
                0.31,
                (0..=i).rev().map(|seed| Impact { seed, ..HIT }),
            );
            assert_eq!(
                frame.words().len(),
                1 + (i as usize + 1).min(PATCHES) * STRIDE
            );
            assert!(frame.words().len() <= WORDS);
        }
        let clear = player.sample(2, &water, LIFE, [HIT].into_iter());
        assert_eq!(clear.words(), [0]);
        assert!(player.patches.is_empty());
        assert_eq!(old, (water.revision(), water.stats().units));
    }

    #[test]
    fn topology_changes_preserve_shared_faces_and_only_open_wet_links() {
        let mut water = pool();
        let mut p = Player::default();
        p.sample(0, &water, 0.12, [HIT].into_iter());
        let cut = 62 + 64 * SIDE;
        let state = &mut p.patches[0];
        let energy = |g: &Grid| g.faces.iter().map(|f| f.flux.abs()).sum::<f32>();
        let old_energy = energy(&state.grid);
        assert!(old_energy > 0.0);
        // Unrelated chunk changes outside the active window are ignored.
        assert!(water.edit_volume([320, 12, 320], true));
        assert!(!state.refresh(&water));
        assert_eq!(energy(&state.grid), old_energy);
        // A flooded notch puts the pools in contact. It must not be a
        // new source impulse, nor should it clear the original pulse.
        assert!(water.edit_volume([62, 11, 64], true));
        assert!(state.refresh(&water));
        assert_eq!(energy(&state.grid), old_energy);
        let mut got = 0.0f32;
        for _ in 0..5 {
            state.grid.advance();
            got = got.max(state.grid.point[cut + 1].eta.abs());
        }
        assert!(got > 0.0);
        assert!(water.edit_volume([62, 11, 64], false));
        assert!(state.refresh(&water));
        assert!(state
            .grid
            .faces
            .iter()
            .all(|f| f.a as usize != cut && f.b as usize != cut));
        for _ in 0..32 {
            state.grid.advance();
        }
        assert_eq!(state.grid.point[cut].eta, 0.);
        for east in [false, true] {
            let sum = state
                .grid
                .wet
                .iter()
                .filter(|&&i| (i % SIDE > 62) == east)
                .map(|&i| f64::from(state.grid.point[i].eta))
                .sum::<f64>();
            assert!(sum.abs() < 1e-5, "split volume: {sum}");
        }
        let hash = water.stats().units;
        assert!(!state.refresh(&water));
        assert_eq!(water.stats().units, hash);
    }

    #[test]
    fn contact_near_world_edge_and_new_generation_are_bounded() {
        let mut water = Water::new();
        assert!(water.edit_volume([0, 2, 0], true));
        assert!(water.edit_volume([1, 2, 0], true));
        let e = Impact {
            at: [0.1, 3.0, 0.1],
            ..HIT
        };
        let mut p = Player::default();
        let a = p.sample(9, &water, 0.0, [e].into_iter());
        let b = p.sample(10, &water, 0.0, [e].into_iter());
        assert!(b.changed(&a));
        assert_eq!(a.words(), b.words());
        let clear = p.sample(10, &water, 1.0, std::iter::empty());
        assert_eq!(clear.words(), [0]);
    }

    #[test]
    fn high_depth_window_uses_stable_substeps_and_a_sponge() {
        let mut grid = Grid::new(vec![MAX_DEPTH as f32 * CELL; AREA], (SIDE + 1) * SIDE / 2);
        let mut peak = 0.0f32;
        for _ in 0..64 {
            grid.advance();
            for p in &grid.point {
                assert!(p.eta.is_finite());
                peak = peak.max(p.eta.abs());
            }
        }
        assert!(peak > 1.0e-3 && peak < 0.2);
        let late = grid
            .point
            .iter()
            .map(|p| p.eta.abs())
            .fold(0.0f32, f32::max);
        assert!(late < peak * 0.08);
    }
}

#[cfg(test)]
#[path = "water_waves_budget.rs"]
mod budget;
