//! Camera-independent sky masking by live bodies. Positions in decimetres.
//! Four analytic edge integrals per nearby prism in the terrain pass. This
//! detail does not consume, move or evict persistent tire / blast stamps.
use bevy::prelude::{Quat, Vec2, Vec3, Vec3Swizzles};
use std::sync::Arc;

#[path = "sky_mask/grounding.rs"]
mod grounding;
pub use grounding::{Groundings, Sole};
use grounding::{MAX_SOLES, SOLE_WORDS};

const LOG: u32 = 7;
const SIDE: usize = 128;
const GRID: usize = SIDE * SIDE;
const STRIDE: usize = 12;
const PER_TILE: usize = 24;
const MAX_SHAPES: usize = 2048;
const MAX_REFS: usize = 32768;
pub(super) const BASE: usize = super::ground_detail::TOTAL_WORDS + super::water_waves::WORDS;
pub(super) const WORDS: usize = 1 + GRID + STRIDE * MAX_SHAPES + MAX_REFS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blocker {
    bottom: Vec3,
    height: f32,
    half: Vec2,
    axis: Vec2,
    tilt: Vec2,
    weight: f32,
    reach: f32,
    founded: bool,
}

impl Blocker {
    /// The local underside follows the interpolated chassis, including
    /// suspension. Tilt governs clearance. Only yaw orients the footprint.
    pub fn new(bottom: Vec3, rotation: Quat, half: Vec2, height: f32, weight: f32) -> Option<Self> {
        if !bottom.is_finite()
            || !rotation.is_finite()
            || !half.is_finite()
            || !height.is_finite()
            || !weight.is_finite()
            || weight <= 0.
            || height <= 0.
            || half.min_element() <= 0.
            || !rotation.is_normalized()
        {
            return None;
        }
        let up = rotation * Vec3::Y;
        if up.y <= 0.35 {
            return None;
        }
        let axis = (rotation * Vec3::X).xz().try_normalize()?;
        let half = half.min(Vec2::splat(480.));
        let height = height.min(680.);
        let tilt = -up.xz() / up.y;
        let reach = (half.min_element() * 1.8 + height * 0.55).clamp(6., 176.);
        Some(Self {
            bottom,
            height,
            half,
            axis,
            tilt,
            weight: weight.min(1.),
            founded: false,
            reach,
        })
    }

    /// Fixed to the ground. The material pass still tests local clearance,
    /// slope, water and battle damage before drawing the crushed shoulder.
    pub fn with_foundation(mut self) -> Self {
        self.founded = true;
        self
    }

    fn emit(&self, v: &mut Vec<u32>) {
        v.extend(
            [
                self.bottom.x,
                self.bottom.y,
                self.bottom.z,
                self.height,
                self.half.x,
                self.half.y,
                self.axis.x,
                self.axis.y,
                self.tilt.x,
                self.tilt.y,
                // Weight is strictly positive. Its sign identifies footings
                // without changing the 12-word stride of the tiled list.
                if self.founded {
                    -self.weight
                } else {
                    self.weight
                },
                self.reach,
            ]
            .map(f32::to_bits),
        );
    }

    fn tiles(&self, mut visit: impl FnMut(usize)) {
        let a = self.axis.abs();
        let delta = a * self.half.x + Vec2::new(a.y, a.x) * self.half.y + Vec2::splat(self.reach);
        let p = self.bottom.xz();
        let lo = (p - delta).max(Vec2::ZERO);
        let hi = (p + delta).min(Vec2::splat(((SIDE << LOG) - 1) as f32));
        if !lo.cmple(hi).all() {
            return;
        }
        let [x0, z0] = lo.to_array().map(|v| v as usize >> LOG);
        let [x1, z1] = hi.to_array().map(|v| v as usize >> LOG);
        for z in z0..=z1 {
            for x in x0..=x1 {
                visit(z * SIDE + x);
            }
        }
    }
}

#[derive(Default, Clone)]
pub struct Field(Option<Arc<Vec<u32>>>, Groundings);

impl Field {
    pub fn groundings(&self) -> &Groundings {
        &self.1
    }

    pub(super) fn changed(&self, old: &Self) -> bool {
        match (&self.0, &old.0) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        }
    }
    pub(super) fn words(&self) -> &[u32] {
        self.0.as_deref().map_or(&[0], |a| a.as_slice())
    }
}

/// Each occupied tile stores a compact range into a list of body offsets.
/// Empty sky receivers need only a header and one lookup. Share the previous
/// buffer while paused or if every visible pose was unchanged this frame.
#[derive(Default)]
pub struct Builder {
    last: Vec<Blocker>,
    pending: Vec<Blocker>,
    last_profiles: Vec<(usize, Sole)>,
    profiles: Vec<(usize, Sole)>,
    links: Vec<(u16, u16)>,
    field: Field,
}

impl Builder {
    /// Keep the original AO prism. Its reference gets an optional 1-based
    /// profile index in the upper half word. Without a profile the old
    /// foundation path remains available, including in crowded scenes.
    pub fn push_grounded(&mut self, blocker: Option<Blocker>, sole: Option<&Sole>) {
        let Some(b) = blocker.filter(|_| self.pending.len() < MAX_SHAPES) else {
            return;
        };
        if let Some(s) = sole.filter(|_| self.profiles.len() < MAX_SOLES) {
            self.profiles.push((self.pending.len(), s.clone()));
        }
        self.pending.push(b.with_foundation());
    }

    pub fn push(&mut self, blocker: Option<Blocker>) {
        if let Some(b) = blocker.filter(|_| self.pending.len() < MAX_SHAPES) {
            self.pending.push(b);
        }
    }
    pub fn finish(&mut self) -> Field {
        if self.last == self.pending && self.last_profiles == self.profiles {
            self.pending.clear();
            self.profiles.clear();
            return self.field.clone();
        }
        std::mem::swap(&mut self.last_profiles, &mut self.profiles);
        self.profiles.clear();
        std::mem::swap(&mut self.last, &mut self.pending);
        self.pending.clear();
        let links = &mut self.links;
        links.clear();
        for (i, b) in self.last.iter().enumerate() {
            if links.len() >= MAX_REFS {
                break;
            }
            b.tiles(|k| {
                if links.len() < MAX_REFS {
                    links.push((k as u16, i as u16))
                }
            });
        }
        if links.is_empty() {
            self.field = Field::default();
            return self.field.clone();
        }
        links.sort_unstable();
        let base = 1 + GRID;
        // Shape references occupy at most 16 bits. Reserve ALL original
        // links before assigning spare space to optional distance fields.
        const _: () = assert!(GRID + 1 + STRIDE * MAX_SHAPES <= 65536);
        let reserved = base + STRIDE * self.last.len() + links.len();
        let count = self.last_profiles.len().min((WORDS - reserved) / SOLE_WORDS);
        let profiles = &self.last_profiles[..count];
        let mut words = Vec::with_capacity(reserved + count * SOLE_WORDS);
        words.resize(base, 0);
        words[0] = self.last.len() as u32;
        for b in &self.last {
            b.emit(&mut words);
        }
        let mut indices = [0_u8; MAX_SHAPES];
        for (index, (i, footprint)) in profiles.iter().enumerate() {
            indices[*i] = index as u8 + 1;
            words.extend_from_slice(footprint.words());
        }
        for cell in links.chunk_by(|a, b| a.0 == b.0) {
            let address = words.len();
            let count = cell.len().min(PER_TILE);
            words[1 + cell[0].0 as usize] = ((address as u32) << 8) | count as u32;
            words.extend(
                cell[..count]
                    .iter()
                    .map(|&(_, i)| {
                        let id = i as usize;
                        (base + id * STRIDE) as u32 | ((indices[id] as u32) << 16)
                    }),
            );
        }
        debug_assert!(words.len() <= WORDS);
        let groundings = self.field.1.refresh(profiles, &self.last);
        self.field = Field(Some(Arc::new(words)), groundings);
        self.field.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn at(x: f32, z: f32) -> Option<Blocker> {
        Blocker::new(
            Vec3::new(x, 18., z),
            Quat::IDENTITY,
            Vec2::new(22., 14.),
            27.,
            0.73,
        )
    }

    fn refs(f: &Field, x: usize, z: usize) -> &[u32] {
        let w = f.words();
        let tile = w[1 + (z >> LOG) * SIDE + (x >> LOG)];
        let start = (tile >> 8) as usize;
        &w[start..start + (tile & 255) as usize]
    }

    #[test]
    fn tile_headers_use_relative_word_offsets_and_pause_reuses_the_snapshot() {
        let mut b = Builder::default();
        let clear = b.finish();
        assert_eq!(clear.words(), &[0]);
        b.push(at(112., 135.));
        b.push(at(16200., 200.));
        let f = b.finish();
        assert!(f.changed(&clear));
        assert_eq!(refs(&f, 60, 122), refs(&f, 142, 146));
        assert!(refs(&f, 1300, 2560).is_empty());
        assert_eq!(refs(&f, 112, 135), &[(GRID + 1) as u32]);
        let id = refs(&f, 16200, 200)[0] as usize;
        assert_eq!(id, GRID + 1 + STRIDE);
        assert_eq!(f32::from_bits(f.words()[id]), 16200.);
        assert_eq!(f32::from_bits(f.words()[id + 10]), 0.73);
        b.push(at(112., 135.));
        b.push(at(16200., 200.));
        assert!(!b.finish().changed(&f));
        b.push(at(900., 202.));
        let moved = b.finish();
        assert!(moved.changed(&f));
        assert!(refs(&moved, 112, 135).is_empty());
        assert!(!refs(&f, 112, 135).is_empty());
        let reset = b.finish();
        assert!(reset.changed(&moved));
        assert!(!reset.changed(&clear));
    }

    #[test]
    fn only_foundations_set_the_weight_sign_and_invalidate_the_field() {
        let shape = at(304., 412.).unwrap();
        let mut bytes = vec![];
        shape.emit(&mut bytes);
        let fixed = shape.with_foundation();
        fixed.emit(&mut bytes);
        assert_eq!(bytes.len(), 24);
        for i in 0..12 {
            assert_eq!(
                bytes[i] ^ bytes[i + 12],
                if i == 10 { 1u32 << 31 } else { 0 }
            );
        }
        let mut b = Builder::default();
        b.push(Some(shape));
        let mobile = b.finish();
        b.push(Some(fixed));
        let anchored = b.finish();
        assert!(anchored.changed(&mobile));
        b.push(Some(fixed));
        assert!(!anchored.changed(&b.finish()));
    }

    #[test]
    fn grounding_packed_profile_changes_without_moving_a_blocker_or_its_shadow() {
        let profile = |left: bool| {
            Sole::new(
                Vec2::new(22., 14.),
                Vec2::new(-22., -14.),
                2.,
                [22, 14],
                |x, _| (left && x < 4) || x >= 18,
            ).unwrap()
        };
        let both = profile(true);
        let right = profile(false);
        let mut b = Builder::default();
        let mut snapshot = |s: Option<&Sole>, x| {
            b.push_grounded(at(300., 400.), s);
            b.push(at(x, 400.));
            b.finish()
        };
        let a = snapshot(None, 307.);
        let first = snapshot(Some(&both), 307.);
        let raw = refs(&first, 300, 400);
        assert_eq!(raw[0] >> 16, 1);
        assert_eq!(raw[0] & 65535, refs(&a, 300, 400)[0]);
        assert_eq!(raw[1], refs(&a, 300, 400)[1]);
        let end = GRID + 1 + STRIDE * 2;
        assert_eq!(&first.words()[GRID + 1..end], &a.words()[GRID + 1..end]);
        assert_eq!(&first.words()[end..end + SOLE_WORDS], both.words().as_slice());
        assert!(!snapshot(Some(&both), 307.).changed(&first));
        let moving = snapshot(Some(&both), 314.);
        moving.groundings().changes(first.groundings(), |_, _| panic!("mobile AO dirtied grass"));
        let damaged = snapshot(Some(&right), 314.);
        assert!(damaged.changed(&moving));
        let mut areas = vec![];
        damaged.groundings().changes(moving.groundings(), |a, b| areas.push((a, b)));
        assert!(areas.contains(&([254, 362], [346, 438])));
        let tile = |f: &Field, x, y| {
            let pressure = f.groundings().tile(Vec2::splat(200.), Vec2::splat(500.));
            pressure(Vec3::new(x, y, 400.))
        };
        assert_eq!(tile(&first, 300., 18.), 0., "the opening between supports stays open");
        assert!(tile(&first, 282., 18.) > 0.99);
        assert_eq!(tile(&first, 282., 11.), 0., "no connection through the crater");
        assert_eq!(tile(&first, 282., 25.), 0., "no contact on a roof");
        assert_eq!(tile(&damaged, 282., 18.), 0.);
        assert!(tile(&damaged, 318., 18.) > 0.99);
        assert!(tile(&damaged, 324., 18.) > tile(&damaged, 329., 18.));
        assert_eq!(tile(&a, 318., 18.), 0.);
    }

    #[test]
    fn grounding_optional_records_cannot_displace_ao_or_overrun_the_mask() {
        let s = Sole::new(Vec2::ONE, -Vec2::ONE, 2., [1, 1], |_, _| true).unwrap();
        let mut a = Builder::default();
        let mut b = Builder::default();
        for _ in 0..MAX_SHAPES {
            let wide = Blocker::new(
                Vec3::splat(900.), Quat::IDENTITY, Vec2::splat(480.), 100., 0.8,
            );
            a.push_grounded(wide, None);
            b.push_grounded(wide, Some(&s));
        }
        let baseline = a.finish();
        let full = b.finish();
        assert!(full.words().len() <= WORDS);
        assert_eq!(full.words(), baseline.words());
        assert_eq!(refs(&full, 900, 900).len(), PER_TILE);
    }

    #[test]
    fn oblique_footprints_use_the_suspended_underbody_plane() {
        let rot = Quat::from_rotation_y(0.61) * Quat::from_rotation_z(-0.25);
        let b = Blocker::new(
            Vec3::new(132., 30., 572.),
            rot,
            Vec2::new(81., 13.),
            22.,
            1.,
        )
        .unwrap();
        let mut tiles = vec![];
        b.tiles(|k| tiles.push(k));
        for x in [-81., 0., 81.] {
            for z in [-13., 13.] {
                let v = rot * Vec3::new(x, 0., z);
                let p = b.bottom + v;
                assert!((b.tilt.dot(v.xz()) - v.y).abs() < 0.0001);
                assert!(tiles.contains(&((p.z as usize >> LOG) * SIDE + (p.x as usize >> LOG))));
            }
        }
        assert!(at(f32::NAN, 0.).is_none());
        assert!(Blocker::new(Vec3::ZERO, Quat::from_rotation_x(2.), Vec2::ONE, 25., 0.7).is_none());
        let mut far = Builder::default();
        far.push(at(-300., 0.));
        far.push(at(20240., 820.));
        assert_eq!(far.finish().words(), &[0]);
    }

    #[test]
    fn dense_tiles_and_total_storage_are_bounded() {
        let mut b = Builder::default();
        for _ in 0..MAX_SHAPES * 2 {
            b.push(Blocker::new(
                Vec3::splat(900.),
                Quat::IDENTITY,
                Vec2::splat(600.),
                1000.,
                2.,
            ));
        }
        let field = b.finish();
        let w = field.words();
        assert_eq!(b.links.len(), MAX_REFS);
        assert_eq!(refs(&field, 900, 900).len(), PER_TILE);
        assert_eq!(w[0], MAX_SHAPES as u32);
        assert!(w.len() <= WORDS);
        for &tile in &w[1..=GRID] {
            let at = (tile >> 8) as usize;
            let n = (tile & 255) as usize;
            assert!(n <= PER_TILE);
            for &id in &w[at..at + n] {
                assert!((id as usize) > GRID);
                assert!((id as usize) + STRIDE <= GRID + 1 + MAX_SHAPES * STRIDE);
            }
        }
    }

    // Independent validation of box_occlusion in gas_draw.wgsl. Equal-area
    // samples of the unit disk represent cosine-weighted hemisphere rays.
    #[test]
    fn projected_edges_match_ray_slab_intersections_including_the_vertical_sides() {
        let (w, h) = (2.3_f64, 1.4_f64);
        for (x, z, low, high) in [
            (0., 0., 0.25, 2.),
            (2.2, 0., 0.4, 1.7),
            (2.3, 1.4, 0.15, 3.),
            (3., 1.4, 0.15, 3.),
            (3., 2., 0.15, 3.),
            (2.5, 0., 0.15, 3.),
            (4.8, 3., 1.8, 4.7),
            (1., 1., 4., 5.2),
        ] {
            let mut projected = 0.;
            for (d, r, s) in [(w - x, h, z), (h - z, w, x), (w + x, h, z), (h + z, w, x)] {
                let y = if d < 0. { high } else { low };
                let radius = d.hypot(y);
                projected +=
                    d / radius * (2. * r * radius).atan2(radius * radius + s * s - r * r) / TAU;
            }
            let mut hit = 0;
            for j in 0..512 {
                let (sin, cos) = (TAU * (j as f64 + 0.5) / 512.).sin_cos();
                for i in 0..192 {
                    let r2 = (i as f64 + 0.5) / 192.;
                    let m = (r2 / (1. - r2)).sqrt();
                    let mut near = low;
                    let mut far = high;
                    for (o, half, slope) in [(x, w, m * cos), (z, h, m * sin)] {
                        let a = (-half - o) / slope;
                        let b = (half - o) / slope;
                        near = near.max(a.min(b));
                        far = far.min(a.max(b));
                    }
                    if near <= far {
                        hit += 1;
                    }
                }
            }
            let sampled = hit as f64 / (192. * 512.);
            assert!(
                (projected - sampled).abs() < 0.002,
                "({x},{z}) {projected} vs {sampled}"
            );
        }
    }
}
