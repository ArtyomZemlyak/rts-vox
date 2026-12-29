//! Per-foundation underside distances, in decimetres. The CPU meadow and
//! the visible terrain sample the same 32² grid. Never used for simulation.
use super::{Arc, Blocker, Vec2, Vec3, Vec3Swizzles};

pub(super) const MAX_SOLES: usize = 48;
const N: usize = 32;
pub(super) const SOLE_WORDS: usize = N * N / 4;
type Words = [u32; SOLE_WORDS];

#[derive(Clone, PartialEq)]
pub struct Sole(Arc<Words>);

impl Sole {
    /// Sample the Euclidean distance to the UNION of the occupied cell
    /// squares at the lowest level. Separate minimisation in X then Z
    /// avoids evaluating every square at every output point. Cost scales
    /// with changed rows only at the time the body cache is refreshed.
    pub fn new(
        half: Vec2,
        origin: Vec2,
        pitch: f32,
        cells: [usize; 2],
        occupied: impl Fn(usize, usize) -> bool,
    ) -> Option<Self> {
        if !pitch.is_finite() || pitch <= 0. || !origin.is_finite() || !half.is_finite()
            || half.min_element() <= 0. || half.max_element() > 480.
        {
            return None;
        }
        let extent = half + Vec2::splat(24.);
        let step = (2. / (N - 1) as f32) * extent;
        let far = 32_f32.powi(2);
        let mut best = [[far; N]; N];
        let mut found = false;
        for z in 0..cells[1] {
            let mut row = [far; N];
            let mut x = 0;
            let mut active = false;
            while x < cells[0] {
                if !occupied(x, z) {
                    x += 1;
                    continue;
                }
                active = true;
                let lo = origin.x + x as f32 * pitch;
                x += 1;
                while x < cells[0] && occupied(x, z) {
                    x += 1;
                }
                let hi = origin.x + x as f32 * pitch;
                for (i, value) in row.iter_mut().enumerate() {
                    let px = step.x * i as f32 - extent.x;
                    let dx = (lo - px).max(px - hi).max(0.);
                    *value = value.min(dx * dx);
                }
            }
            if !active {
                continue;
            }
            found = true;
            let z0 = origin.y + z as f32 * pitch;
            for (j, line) in best.iter_mut().enumerate() {
                let pz = step.y * j as f32 - extent.y;
                let dz = (z0 - pz).max(pz - z0 - pitch).max(0.);
                if dz * dz >= far {
                    continue;
                }
                for (dst, dx2) in line.iter_mut().zip(row) {
                    *dst = dst.min(dx2 + dz * dz);
                }
            }
        }
        if !found {
            return None;
        }
        let mut words = [0; SOLE_WORDS];
        for (i, v) in best.iter().flatten().enumerate() {
            let byte = (v.sqrt() * 8.).round().min(255.) as u32;
            words[i / 4] |= byte << ((i & 3) * 8);
        }
        Some(Self(Arc::new(words)))
    }

    pub(super) fn words(&self) -> &Words {
        self.0.as_ref()
    }

    fn distance(&self, local: Vec2, half: Vec2) -> f32 {
        let p = (local / (half + Vec2::splat(24.)) + Vec2::ONE) * 15.5;
        let i = (p.x as usize).min(N - 2);
        let j = (p.y as usize).min(N - 2);
        let k = i + N * j;
        let read = |at: usize| {
            ((self.0[at / 4] >> ((at & 3) * 8)) & 255) as f32 * 0.125
        };
        let mix = |a: f32, b: f32, f: f32| a + (b - a) * f;
        let x = p.x - i as f32;
        mix(mix(read(k), read(k + 1), x), mix(read(k + N), read(k + N + 1), x), p.y - j as f32)
    }
}

#[derive(Clone, PartialEq)]
struct Footing(Blocker, Sole);

fn fade(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    1. - t * t * (3. - 2. * t)
}

impl Footing {
    fn bounds(&self) -> (Vec2, Vec2) {
        let b = self.0;
        let a = b.axis.abs();
        let size = a * b.half.x + Vec2::new(a.y, a.x) * b.half.y + Vec2::splat(24.);
        (b.bottom.xz() - size, b.bottom.xz() + size)
    }

    fn pressure(&self, p: Vec3) -> f32 {
        let b = self.0;
        let rel = p.xz() - b.bottom.xz();
        let across = Vec2::new(-b.axis.y, b.axis.x);
        let local = Vec2::new(rel.dot(b.axis), rel.dot(across));
        let gap = (local.abs() - b.half).max(Vec2::ZERO).length();
        let width = (b.half.min_element() * 0.58).clamp(12., 24.).min(b.reach);
        if gap >= width {
            return 0.;
        }
        let q = local.clamp(-b.half, b.half);
        let clearance = b.bottom.y + b.tilt.dot(q.x * b.axis + q.y * across) - p.y;
        if clearance + b.height <= 0. {
            return 0.;
        }
        fade(1.8, 6., clearance.abs()) * fade(0.64 * b.reach, b.reach, gap)
            * fade(1.8, width, self.1.distance(local, b.half))
    }
}

#[derive(Default, Clone)]
pub struct Groundings(Option<Arc<Vec<Footing>>>);

impl Groundings {
    fn soles(&self) -> &[Footing] {
        self.0.as_ref().map_or(&[], |v| v.as_slice())
    }

    pub(super) fn refresh(&self, profiles: &[(usize, Sole)], blockers: &[Blocker]) -> Self {
        if profiles.is_empty() {
            return Self::default();
        }
        if profiles.len() == self.soles().len()
            && profiles.iter().zip(self.soles()).all(|((id, s), b)| blockers[*id] == b.0 && *s == b.1)
        {
            return self.clone();
        }
        Self(Some(Arc::new(profiles.iter().map(|(i, s)| Footing(blockers[*i], s.clone())).collect())))
    }

    /// Vehicle motion never invalidates the grass ring. Visit the union
    /// of previous and current coverage for changed foundations only.
    pub fn changes(&self, old: &Self, mut dirty: impl FnMut([i32; 2], [i32; 2])) {
        if std::ptr::eq(self.soles(), old.soles()) {
            return;
        }
        for (a, b) in [(self, old), (old, self)] {
            for site in a.soles().iter().filter(|s| !b.soles().contains(s)) {
                let (lo, hi) = site.bounds();
                dirty(lo.floor().as_ivec2().to_array(), hi.ceil().as_ivec2().to_array());
            }
        }
    }

    /// Build one short list per dirty tile. In the common empty case
    /// there is no allocation and no per-site look-up.
    pub fn tile(&self, lo: Vec2, hi: Vec2) -> impl Fn(Vec3) -> f32 + '_ {
        let hits: Vec<_> = self.soles().iter().filter(|s| {
            let (a, b) = s.bounds();
            a.cmple(hi).all() && b.cmpge(lo).all()
        }).collect();
        move |p| hits.iter().map(|s| s.pressure(p)).fold(0., f32::max)
    }
}
