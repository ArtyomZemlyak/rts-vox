//! Directional visibility for intact receivers behind a lowered survey sample.
//! Match scripts/terrain_horizon.py including the exterior ridge. This only
//! releases the part of the stored shadow that the missing ground explained.

use crate::ground_survey::{GroundSurvey, FLOODPLAIN_LAYERS};
use modding::ground_survey::PITCH;
use std::{collections::VecDeque, sync::Arc};

const P: f32 = PITCH as f32;
const SOLAR_DISC: f32 = 0.047;
const RAY_BIAS: f32 = 0.095 * P;

#[derive(Clone, Copy)]
struct Step {
    offset: [f32; 2],
    span: f32,
}

struct Receiver {
    offset: [i32; 2],
    rise: f32,
}

struct Beam {
    dir: [f32; 2],
    sun: f32,
    opaque: f32,
    clear: f32,
    steps: Vec<Step>,
    // All possible receiver offsets for one changed height, including
    // bilinear interpolation and the two-cell Gaussian filter radius.
    receivers: Vec<Receiver>,
}

impl Beam {
    fn new([sun, angle]: [f32; 2], size: [u32; 2]) -> Self {
        let (dx, dz) = f64::from(angle).sin_cos();
        let limit = (size[0] as f64).hypot(size[1] as f64);
        let mut steps = Vec::new();
        let mut receivers = Vec::new();
        let mut d: f64 = 1.;
        while d < limit {
            let offset = [(dx * d) as f32, (dz * d) as f32];
            let [x, z] = offset.map(|v| v.floor() as i32);
            steps.push(Step {
                offset,
                span: d as f32 * P,
            });
            for a in -2..=3 {
                for b in -2..=3 {
                    receivers.push([-x - a, -z - b]);
                }
            }
            d += (0.115 * d).max(1.);
        }
        // A change under a previously relit receiver restores that receiver
        // to the local path too, even for an exactly axis-aligned sun.
        for u in -2..=2 {
            for v in -2..=2 {
                receivers.push([u, v]);
            }
        }
        receivers.sort_unstable();
        receivers.dedup();
        let clear = (sun - SOLAR_DISC * 0.5).tan();
        let mut receivers: Vec<_> = receivers
            .into_iter()
            .map(|offset| {
                let [u, v] = offset;
                // Each tap can be at most sqrt(2)*3 cells away from the edit.
                let distance = (u as f32).hypot(v as f32);
                let rise = (distance - 5.).max(0.) * P * clear;
                Receiver { offset, rise }
            })
            .collect();
        receivers.sort_unstable_by(|a, b| a.rise.total_cmp(&b.rise));
        Self {
            dir: [dx as f32, dz as f32],
            sun,
            steps,
            receivers,
            opaque: (sun + SOLAR_DISC * 0.5).tan(),
            clear,
        }
    }

    fn visibility(&self, slope: f32) -> u8 {
        let t = (0.5 + (self.sun - slope.atan()) / SOLAR_DISC).clamp(0., 1.);
        (t * t * (3. - 2. * t) * 255.).round_ties_even() as u8
    }

    // The projected sky may still be hidden by distant peaks. Use the same
    // height samples as the bake, starting at the true exit from the map.
    fn outside(&self, map: &GroundSurvey, at: [f32; 2], y: f32) -> f32 {
        let [nx, nz] = map.grid().map(|n| n as f32);
        let [dx, dz] = self.dir;
        let [x, z] = at.map(|x| x + 0.5);
        let exit = |x: f32, n: f32, d: f32| {
            if d.abs() < 1e-6 {
                f32::INFINITY
            } else if d > 0. {
                (n - x) / d
            } else {
                -x / d
            }
        };
        let start = exit(x, nx, dx).min(exit(z, nz, dz));
        let n = nx.max(nz);
        let rings = map.fine_rings() as f32;
        let limit = (3.55 * n).min(2200.);
        let Some([_, top]) = map.exterior else {
            return f32::NEG_INFINITY;
        };
        let mut peak = f32::NEG_INFINITY;
        let mut d = 0.9f64;
        while d < limit as f64 {
            let dist = start + d as f32;
            if top as f32 - y - RAY_BIAS < dist * P * self.clear {
                break;
            }
            let u = (x + dx * dist) / nx;
            let v = (z + dz * dist) / nz;
            let ru = (-u).max(u - 1.);
            let rv = (-v).max(v - 1.);
            let r = ru.max(rv);
            let h = if r * n < rings {
                let (side, along) = if ru >= rv {
                    (if u > 1. { 3. } else { 2. }, v)
                } else {
                    (if v > 1. { 1. } else { 0. }, u)
                };
                let col = (along + r) / (1. + 2. * r) * (nx - 1.);
                let row = side * (rings + 1.) + r * n;
                map.sample_height((col + 0.5) / nx, (row + 0.5) / nz, 13, 0)
            } else {
                let (a, b) = (0.2 * u + 0.4, 0.2 * v + 0.4);
                if a < 0.5 / nx || b < 0.5 / nz || a > 1. - 0.5 / nx || b > 1. - 0.5 / nz {
                    break;
                }
                map.ridge_height(a, b)
            };
            peak = peak.max((h - y - RAY_BIAS) / (P * dist));
            if peak >= self.opaque {
                break;
            }
            d += (0.115 * d).max(0.9);
        }
        peak
    }
}

struct Heights {
    shape: [i32; 2],
    // Zero retains the original height. Positive values are the actual
    // loss at the centre, allowing any later refill to revoke the change.
    loss: Vec<u16>,
    filtered: Vec<[f32; 2]>,
}

impl Heights {
    fn new(map: &GroundSurvey) -> Self {
        let shape = map.grid().map(|n| n as i32);
        let len = (shape[0] * shape[1]) as usize;
        Self {
            shape,
            loss: vec![0; len],
            filtered: vec![[0.; 2]; len],
        }
    }

    fn pos(&self, i: usize) -> [i32; 2] {
        let w = self.shape[0];
        [i as i32 % w, i as i32 / w]
    }

    fn index(&self, x: i32, z: i32) -> usize {
        (z * self.shape[0] + x) as usize
    }

    fn set(&mut self, i: usize, loss: u16) -> bool {
        if self.loss[i] == loss {
            return false;
        }
        self.loss[i] = loss;
        let [x, z] = self.pos(i);
        for b in (z - 2).max(0)..=(z + 2).min(self.shape[1] - 1) {
            for a in (x - 2).max(0)..=(x + 2).min(self.shape[0] - 1) {
                let j = self.index(a, b);
                self.filtered[j] = [0.; 2];
            }
        }
        true
    }

    // A changed sample affects two filtered cells either side and then
    // one more by interpolation. Affected taps cannot read raw heights
    // beyond 2+1+2 cells. Removal never increases this upper bound.
    fn local_max(&self, data: &[u8], x: i32, z: i32) -> f32 {
        let mut top = 0;
        for v in (z - 5).max(0)..=(z + 5).min(self.shape[1] - 1) {
            for u in (x - 5).max(0)..=(x + 5).min(self.shape[0] - 1) {
                let i = self.index(u, v) * 4;
                top = top.max(u16::from_le_bytes([data[i + 2], data[i + 3]]));
            }
        }
        f32::from(top)
    }

    // Gaussian, sigma 0.62, radius two with reflected edge samples as in
    // world_survey.compile_layers. Cache both surfaces for the same ray.
    fn height(&mut self, data: &[u8], x: i32, z: i32) -> [f32; 2] {
        let i = self.index(x, z);
        let old = self.filtered[i];
        if old[0] > 0. {
            return old;
        }
        const K: [f64; 5] = [
            0.003535790109288841,
            0.17505881593349637,
            0.6428107879144296,
            0.17505881593349637,
            0.003535790109288841,
        ];
        let reflect = |p: i32, n: i32| {
            if p < 0 {
                -p - 1
            } else if p >= n {
                n + n - p - 1
            } else {
                p
            }
        };
        // The offline bake rounds each separable pass to single precision.
        let mut both = [0.; 2];
        for (dx, wx) in K.iter().enumerate() {
            let a = reflect(x + dx as i32 - 2, self.shape[0]);
            let mut col = [0.; 2];
            for (dz, wz) in K.iter().enumerate() {
                let b = reflect(z + dz as i32 - 2, self.shape[1]);
                let j = self.index(a, b);
                let h = u16::from_le_bytes([data[4 * j + 2], data[4 * j + 3]]);
                col[0] += wz * f64::from(h);
                col[1] += wz * f64::from(h.saturating_sub(self.loss[j]));
            }
            for k in 0..2 {
                both[k] += wx * f64::from(col[k] as f32);
            }
        }
        self.filtered[i] = both.map(|v| v as f32);
        self.filtered[i]
    }

    fn sample(&mut self, data: &[u8], x: f32, z: f32) -> [f32; 2] {
        let (a, b) = (x as i32, z as i32);
        let (u, v) = (
            (a + 1).min(self.shape[0] - 1),
            (b + 1).min(self.shape[1] - 1),
        );
        let (tx, tz) = (f64::from(x - a as f32), f64::from(z - b as f32));
        let h00 = self.height(data, a, b);
        let h10 = self.height(data, u, b);
        let h01 = self.height(data, a, v);
        let h11 = self.height(data, u, v);
        std::array::from_fn(|j| {
            let lo = f64::from(h00[j]) * (1. - tx) + f64::from(h10[j]) * tx;
            let hi = f64::from(h01[j]) * (1. - tx) + f64::from(h11[j]) * tx;
            (lo + (hi - lo) * tz) as f32
        })
    }

    fn release(&mut self, map: &GroundSurvey, beam: &Beam, index: usize, original: u8) -> u8 {
        if original == 255 {
            return original;
        }
        let data = map.pixels();
        let [i, j] = self.pos(index);
        let [old, now] = self.height(data, i, j);
        // Keep the receiver's own cut on the live lighting path.
        if old != now {
            return original;
        }
        let (x, z) = (i as f32, j as f32);
        let [w, d] = self.shape.map(|n| (n - 1) as f32);
        let mut peaks = [f32::NEG_INFINITY; 2];
        let y = old;
        for step in &beam.steps {
            let [dx, dz] = step.offset;
            let (a, b) = (x + dx, z + dz);
            if a < 0. || b < 0. || a > w || b > d {
                break;
            }
            let h = self.sample(data, a, b);
            for k in 0..2 {
                peaks[k] = peaks[k].max((h[k] - y - RAY_BIAS) / step.span);
            }
            if peaks[1] >= beam.opaque {
                return original;
            }
        }
        if peaks[0] <= peaks[1] || peaks[0] <= beam.clear {
            return original;
        }
        let outside = beam.outside(map, [x, z], y);
        let [before, after] = peaks.map(|p| beam.visibility(p.max(outside)));
        // A different lighting recipe may have supplied this map. Never
        // brighten a shadow that cannot be reproduced from its stored heights.
        if before.abs_diff(original) > 1 || after <= original.saturating_add(1) {
            original
        } else {
            after
        }
    }
}

/// Immutable scanlines. The other two channels contain shore and wash, and
/// must survive a release, a refill and a survey change byte for byte.
#[derive(Clone)]
pub struct SunRows {
    source: Arc<GroundSurvey>,
    rows: Vec<Option<Arc<[u8]>>>,
}

impl SunRows {
    fn set(&mut self, i: usize, ch: usize, value: u8) {
        let [nx, nz] = self.source.grid().map(|n| n as usize);
        let row = i / nx;
        let base = (3 * nz + row) * nx * 4;
        let pixels = &self.source.pixels()[base..base + nx * 4];
        let current = self.rows[row].get_or_insert_with(|| Arc::from(pixels));
        Arc::make_mut(current)[(i % nx) * 4 + ch] = value;
        if current.as_ref() == pixels {
            self.rows[row] = None;
        }
    }

    fn lookup(&self, i: usize, ch: usize) -> u8 {
        let [nx, nz] = self.source.grid().map(|n| n as usize);
        match &self.rows[i / nx] {
            Some(data) => data[(i % nx) * 4 + ch],
            None => self.source.pixels()[(3 * nx * nz + i) * 4 + ch],
        }
    }
}

/// Allocated only for a map that has actually lost a surveyed surface.
pub struct Relight {
    surface: Heights,
    beams: [Beam; 2],
    pending: VecDeque<usize>,
    marked: Vec<u8>,
    rows: Arc<SunRows>,
}

impl Relight {
    /// Only the complete terrain bake has both the outer ridge and the
    /// horizon solver. Require room for the four fine strips as well.
    pub fn supports(map: &GroundSurvey) -> bool {
        map.layers() >= FLOODPLAIN_LAYERS
            && map.exterior.is_some()
            && map.grid()[1] >= 48
            && map.suns.iter().all(|&[e, _]| {
                (SOLAR_DISC * 0.5..std::f32::consts::FRAC_PI_2 - SOLAR_DISC * 0.5).contains(&e)
            })
    }

    pub fn rows(&self) -> Arc<SunRows> {
        self.rows.clone()
    }

    /// The caller checks `supports` before binding a survey.
    pub fn new(map: Arc<GroundSurvey>) -> Self {
        let [nx, nz] = map.grid();
        assert!(Self::supports(&map));
        Self {
            surface: Heights::new(&map),
            beams: map.suns.map(|sun| Beam::new(sun, [nx, nz])),
            pending: VecDeque::new(),
            marked: vec![0; (nx * nz) as usize],
            rows: Arc::new(SunRows {
                source: map,
                rows: vec![None; nz as usize],
            }),
        }
    }

    /// One survey sample, in row-major order. Pass absolute loss in dm.
    /// A zero may cancel a queued update or undo an already uploaded one.
    pub fn change(&mut self, index: usize, loss: u16) {
        if !self.surface.set(index, loss) {
            return;
        }
        let [w, d] = self.surface.shape;
        let [x, z] = self.surface.pos(index);
        let source = self.rows.source.pixels();
        let top = self.surface.local_max(source, x, z);
        for (c, sun) in self.beams.iter().enumerate() {
            for &Receiver {
                offset: [u, v],
                rise,
            } in &sun.receivers
            {
                if top < rise {
                    break;
                }
                let (i, j) = (x + u, z + v);
                if i < 0 || j < 0 || i >= w || j >= d {
                    continue;
                }
                let k = self.surface.index(i, j);
                let offset = (self.marked.len() * 3 + k) * 4;
                if source[offset + c] == 255 || self.marked[k] & (1 << c) != 0 {
                    continue;
                }
                // The centre contributes >0.41 of its own height after
                // smoothing. No surrounding height can be negative.
                let floor = u16::from_le_bytes([source[4 * k + 2], source[4 * k + 3]]);
                if rise > 0. && top < rise + 0.4 * f32::from(floor) {
                    continue;
                }
                self.marked[k] |= 1 << c;
                self.pending.push_back(2 * k + c);
            }
        }
    }

    /// Trace at most this many receivers. Multiple edits to a pending
    /// receiver are coalesced against the most recent pair of surfaces.
    pub fn work(&mut self, budget: usize) -> usize {
        let mut writes = 0;
        for _ in 0..budget {
            let Some(task) = self.pending.pop_front() else {
                break;
            };
            let (i, c) = (task / 2, task % 2);
            self.marked[i] &= !(1 << c);
            let map = &self.rows.source;
            let stored = map.pixels()[4 * (3 * self.marked.len() + i) + c];
            let next = self.surface.release(map, &self.beams[c], i, stored);
            if self.rows.lookup(i, c) != next {
                Arc::make_mut(&mut self.rows).set(i, c, next);
                writes += 1;
            }
        }
        writes
    }
}

/// The render world can miss a frame. Compare immutable row snapshots instead
/// of consuming a list of changes. Removing the last change restores the bake.
pub(super) fn upload(
    survey: Option<&Arc<GroundSurvey>>,
    installed: &mut Option<Arc<SunRows>>,
    desired: Option<&Arc<SunRows>>,
    mut write: impl FnMut(u32, u32, &[u8]),
) {
    let Some(map) = survey else {
        *installed = None;
        return;
    };
    let matches = |s: &&Arc<SunRows>| Arc::ptr_eq(map, &s.source);
    let next = desired.filter(matches);
    let last = installed.as_ref().filter(matches);
    match (last, next) {
        (None, None) => {
            *installed = None;
            return;
        }
        (Some(a), Some(b)) if Arc::ptr_eq(a, b) => return,
        _ => (),
    }
    let [w, d] = map.grid();
    for row in 0..d as usize {
        let from = last.and_then(|s| s.rows[row].as_ref());
        let to = next.and_then(|s| s.rows[row].as_ref());
        let width = w as usize * 4;
        match (from, to) {
            (None, None) => (),
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => (),
            (_, Some(data)) => write(w, row as u32, data),
            (Some(_), None) => {
                let base = (3 * d as usize + row) * width;
                write(w, row as u32, &map.pixels()[base..base + width]);
            }
        }
    }
    *installed = next.cloned();
}

#[cfg(test)]
mod tests;
