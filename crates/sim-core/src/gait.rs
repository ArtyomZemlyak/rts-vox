//! Authoritative walker feet on the range (ADR-279).
//!
//! ADR-278 gave a walker's legs a damage volume in the rest pose while the
//! picture kept swinging them (`render::gait`, ADR-234/249/251): a stance
//! foot held its world contact, a swing foot flew to a predicted touchdown
//! over a clearance arc, and none of it was state, so a bolt aimed at a
//! lifted shin passed through the place where it was drawn. The range now
//! runs those rules in `Fx` once per tick: every foot's contact is
//! simulation state, saved and hashed; the links are posed by the same
//! two-link solve; hits land on the leg where it is. The renderer
//! interpolates the range's contacts between ticks and keeps its own
//! planting only for bodies whose simulation has no feet (the batch).
//!
//! The hull's supports stay the chassis' nominal points (ADR-280): a lost
//! leg drops its support, a foot in the air keeps it.
//!
//! Nothing here is parallel: a walker's feet are stepped in slot order
//! by the range, one sqrt per link per tick.

use crate::damage::Frame;
use fx::{angle, blob, Fx};
use phys::V3;
use voxel::unit::{Segment, UnitBody};

const ZERO: Fx = Fx::ZERO;
const ONE: Fx = Fx::ONE;
const MILLI: Fx = Fx::from_ratio(1, 1000);
const MAX_CLEARANCE: Fx = Fx::from_int(1000);
const X: V3 = V3::new(Fx::ONE, Fx::ZERO, Fx::ZERO);
const Z: V3 = V3::new(Fx::ZERO, Fx::ZERO, Fx::ONE);

/// Gait numbers in world units and binary fractions of the cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gait {
    /// Hull path per full cycle.
    pub stride: Fx,
    /// Share of the cycle a foot stands, `0.05..=1`.
    pub duty: Fx,
    /// Swing height.
    pub lift: Fx,
    /// Phase offset per suspension support, binary angle.
    pub offset: [i32; 4],
}

impl Gait {
    /// From the chassis data: centimetres to world units through the world
    /// voxel edge, per cent to fractions, offsets to binary angles.
    pub fn of(g: &modding::tuning::Gait) -> Gait {
        let cm_per_unit = (i32::from(voxel::unit::WORLD_MM) / 10).max(1);
        Gait {
            stride: Fx::from_ratio(g.stride_cm, cm_per_unit),
            duty: Fx::from_ratio(g.duty_pct.clamp(5, 100), 100),
            lift: Fx::from_ratio(g.lift_cm, cm_per_unit),
            offset: g
                .offset_pct
                .map(|p| (i64::from(p.rem_euclid(100)) * i64::from(angle::FULL) / 100) as i32),
        }
    }
}

/// A unit vector, or the fallback for a vanishing one.
fn unit_or(v: V3, fallback: V3) -> V3 {
    let n = v.len_sq();
    if n <= Fx::from_ratio(1, 1_000_000) {
        fallback
    } else if n == ONE {
        // Bit-identical to scaling by ONE / sqrt(ONE).
        v
    } else {
        v.scale(ONE.div(n.sqrt()))
    }
}

/// Rotation about the vertical to a heading: `+X` goes to `(cos, 0, sin)`,
/// the hull's own convention (`damage::Frame::new`).
#[inline]
fn turned_cs(v: V3, head: i32, c: Fx, s: Fx) -> V3 {
    if head == 0 {
        return v;
    }
    V3::new(v.x.mul(c).sub(v.z.mul(s)), v.y, v.x.mul(s).add(v.z.mul(c)))
}

fn turned(v: V3, head: i32) -> V3 {
    if head == 0 {
        return v;
    }
    let (c, s) = (angle::cos(head), angle::sin(head));
    turned_cs(v, head, c, s)
}

/// Images of the axes under the shortest rotation taking unit `a` onto
/// unit `b` (Rodrigues: `w + v×w + v×(v×w)/(1+c)` with `v = a×b`,
/// `c = a·b`). Opposite vectors have no shortest arc and keep the axes.
fn rotation_arc(a: V3, b: V3) -> [V3; 3] {
    let v = a.cross(b);
    if v==V3::ZERO {return [X,V3::UP,Z];}
    let k = ONE.add(a.dot(b));
    if k <= Fx::from_ratio(1, 64) {
        return [X, V3::UP, Z];
    }
    let inv = ONE.div(k);
    let apply = |w: V3| {
        let vw = v.cross(w);
        w.add(vw).add(v.cross(vw).scale(inv))
    };
    [apply(X), apply(V3::UP), apply(Z)]
}

/// `m` applied to `w`, where `m` holds the images of the axes.
fn apply(m: &[V3; 3], w: V3) -> V3 {
    m[0].scale(w.x).add(m[1].scale(w.y)).add(m[2].scale(w.z))
}

/// Hull-local offset (world units along the hull's axes) to the world.
fn to_world(root: &Frame, v: V3) -> V3 {
    root.base
        .add(root.x.scale(v.x))
        .add(root.y.scale(v.y))
        .add(root.z.scale(v.z))
}

/// World point to a hull-local offset.
fn to_local(root: &Frame, w: V3) -> V3 {
    let d = w.sub(root.base);
    V3::new(d.dot(root.x), d.dot(root.y), d.dot(root.z))
}

/// Whether ready foot contacts enclose the hull centre with a full-cell margin.
/// The stable index tie-break and fixed-point cross products keep admission
/// deterministic for any leg count; the convex hull avoids a cubic triangle search.
pub fn support_polygon(points: &[(V3, usize)], root: &Frame) -> bool {
    if points.len() < 3 {
        return false;
    }
    let mut ordered = points.to_vec();
    ordered.sort_by(|a, b| {
        a.0.x
            .raw()
            .cmp(&b.0.x.raw())
            .then_with(|| a.0.z.raw().cmp(&b.0.z.raw()))
            .then_with(|| a.1.cmp(&b.1))
    });
    ordered.dedup_by(|a, b| a.0.x == b.0.x && a.0.z == b.0.z);
    if ordered.len() < 3 {
        return false;
    }
    let cross = |a: V3, b: V3, p: V3| {
        b.x.sub(a.x)
            .mul(p.z.sub(a.z))
            .sub(b.z.sub(a.z).mul(p.x.sub(a.x)))
    };
    let mut lower = Vec::with_capacity(ordered.len());
    for &(p, _) in &ordered {
        while lower.len() >= 2
            && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= ZERO
        {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper = Vec::with_capacity(ordered.len());
    for &(p, _) in ordered.iter().rev() {
        while upper.len() >= 2
            && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= ZERO
        {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend_from_slice(&upper);
    if lower.len() < 3 {
        return false;
    }
    let margin = ONE.div(root.scale);
    let mut sign = 0i64;
    for i in 0..lower.len() {
        let a = lower[i];
        let b = lower[(i + 1) % lower.len()];
        let edge = V3::new(b.x.sub(a.x), ZERO, b.z.sub(a.z)).len_sq().sqrt();
        let side = cross(a, b, root.base);
        let current = side.raw().signum();
        if side.abs() <= margin.mul(edge) || sign != 0 && current != sign {
            return false;
        }
        sign = current;
    }
    true
}

/// Where a sole stands: the ankle point in the world, the sole's heading
/// and its normal in the heading frame (`x` along the heading, `z` across).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contact {
    pub pos: V3,
    pub head: i32,
    pub normal: V3,
}

impl Default for Contact {
    fn default() -> Self {
        Contact {
            pos: V3::ZERO,
            head: 0,
            normal: V3::UP,
        }
    }
}

impl Contact {
    /// World axes of the sole: the heading laid onto the sole plane, the
    /// normal, and across.
    #[cfg(test)]
    fn legacy20_axes(&self) -> [V3; 3] {
        let m = rotation_arc(V3::UP, self.normal);
        [
            turned(m[0], self.head),
            turned(m[1], self.head),
            turned(m[2], self.head),
        ]
    }

    pub fn axes(&self) -> [V3; 3] {
        if self.normal == V3::UP {
            if self.head == 0 {
                return [X, V3::UP, Z];
            }
            let (c, s) = (angle::cos(self.head), angle::sin(self.head));
            return [V3::new(c, ZERO, s), V3::UP, V3::new(ZERO.sub(s), ZERO, c)];
        }
        let m = rotation_arc(V3::UP, self.normal);
        if self.head == 0 {
            return m;
        }
        let (c, s) = (angle::cos(self.head), angle::sin(self.head));
        [
            turned_cs(m[0], self.head, c, s),
            turned_cs(m[1], self.head, c, s),
            turned_cs(m[2], self.head, c, s),
        ]
    }
    /// Between two contacts: the point on the segment, the heading along
    /// the shorter arc, the normal renormalised.
    pub fn lerp(self, o: Contact, t: Fx) -> Contact {
        // A committed sole is already fitted. Renormalizing its endpoint
        // changes the support by a few fixed-point bits at touchdown.
        if t<=ZERO {return self;}
        if t>=ONE {return o;}
        Contact {
            pos: self.pos.add(o.pos.sub(self.pos).scale(t)),
            head: self.head.wrapping_add(
                Fx::from_int(angle::diff(o.head, self.head))
                    .mul(t)
                    .to_int_trunc(),
            ),
            normal: unit_or(self.normal.add(o.normal.sub(self.normal).scale(t)), V3::UP),
        }
    }
    fn save(&self, b: &mut blob::Blob) {
        b.fx(self.pos.x);
        b.fx(self.pos.y);
        b.fx(self.pos.z);
        b.i32(self.head);
        b.fx(self.normal.x);
        b.fx(self.normal.y);
        b.fx(self.normal.z);
    }
    fn load(s: &mut blob::Scan) -> Option<Contact> {
        let pos = V3::new(s.fx(), s.fx(), s.fx());
        let head = s.i32();
        let normal = V3::new(s.fx(), s.fx(), s.fx());
        let n = normal.len_sq();
        let bounded = |v: Fx| v.abs() < Fx::from_int(1 << 20);
        if !s.ok()
            || n < Fx::from_ratio(1, 2)
            || n > Fx::from_int(2)
            || normal.y <= ZERO
            || !bounded(pos.x)
            || !bounded(pos.y)
            || !bounded(pos.z)
        {
            return None;
        }
        Some(Contact { pos, head, normal })
    }
}

/// Representative bottom cells of a foot, relative to the ankle in the
/// sole's own frame. Empty space between toes must not act as a support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sole {
    probes: Vec<V3>,
    min_x: Fx,
    max_x: Fx,
    min_y: Fx,
    max_neg_y: Fx,
    width: Fx,
    max_y_abs: Fx,
    l1_radius: i32,
    sole_sig: u64,
}

impl Sole {
    /// Build a sole from its probe points, precomputing all invariant extents.
    pub fn from_probes(probes: Vec<V3>) -> Sole {
        use nav::vehicle::support::mix;
        let min_x = probes.iter().map(|p| p.x).min().unwrap_or(ZERO);
        let max_x = probes.iter().map(|p| p.x).max().unwrap_or(ZERO);
        let min_z = probes.iter().map(|p| p.z).min().unwrap_or(ZERO);
        let max_z = probes.iter().map(|p| p.z).max().unwrap_or(ZERO);
        let min_y = probes.iter().map(|p| p.y).min().unwrap_or(ZERO);
        let max_neg_y = probes.iter().map(|p| p.y.neg()).max().unwrap_or(ZERO);
        let width = max_x.sub(min_x).min(max_z.sub(min_z));
        let max_y_abs = probes.iter().map(|p| p.y.abs()).max().unwrap_or(ZERO);
        let l1_radius = probes
            .iter()
            .map(|p| p.x.abs().add(p.y.abs()).add(p.z.abs()))
            .max()
            .unwrap_or(ZERO)
            .to_int_trunc()
            .saturating_add(1);
        let mut sole_sig = mix(0xcbf2_9ce4_8422_2325u64, probes.len() as u64);
        for p in &probes {
            sole_sig = mix(
                mix(mix(sole_sig, p.x.raw() as u64), p.y.raw() as u64),
                p.z.raw() as u64,
            );
        }
        Sole {
            probes,
            min_x,
            max_x,
            min_y,
            max_neg_y,
            width,
            max_y_abs,
            l1_radius,
            sole_sig,
        }
    }

    /// A single probe this far below the ankle.
    pub fn point(depth: Fx) -> Sole {
        Self::from_probes(vec![V3::new(ZERO, depth.neg(), ZERO)])
    }

    /// Up to nine occupied bottom cells of the segment nearest to a 3×3
    /// grid over its footprint, the renderer's choice (ADR-251); ties go
    /// to the first cell in scan order.
    pub fn of(segment: &Segment) -> Sole {
        Self::from_segment(segment, false)
    }

    fn from_segment(segment: &Segment, wheel: bool) -> Sole {
        let b = &segment.body;
        let k = Fx::from_ratio(i32::from(b.mm), i32::from(voxel::unit::WORLD_MM));
        let a = &segment.attach;
        let pivot = V3::new(
            Fx::from_int(i32::from(a.pivot.0)),
            Fx::from_int(i32::from(a.pivot.1)),
            Fx::from_int(i32::from(a.pivot.2)),
        );
        let half = Fx::from_ratio(1, 2);
        let mut bottom = Vec::new();
        for z in 0..b.vol.nz as usize {
            for x in 0..b.vol.nx as usize {
                if let Some(y) = (0..b.vol.ny as usize).find(|&y| b.vol.get(x, y, z)) {
                    bottom.push(V3::new(
                        Fx::from_int(x as i32).add(half).sub(pivot.x).mul(k),
                        Fx::from_int(y as i32).sub(pivot.y).mul(k),
                        Fx::from_int(z as i32).add(half).sub(pivot.z).mul(k),
                    ));
                }
            }
        }
        // The curved toe and heel of a tire are above ground even on a
        // perfect road. Spread the normal nine probes across the actual
        // tread patch, preserving the same support threshold as for a foot.
        if wheel {
            if let Some(y) = bottom.iter().map(|p| p.y).min() {
                bottom.retain(|p| p.y == y);
            }
        }
        let Some(first) = bottom.first().copied() else {
            return Sole::point(pivot.y.mul(k));
        };
        let (mut lo, mut hi) = (first, first);
        for p in &bottom {
            lo = V3::new(lo.x.min(p.x), lo.y, lo.z.min(p.z));
            hi = V3::new(hi.x.max(p.x), hi.y, hi.z.max(p.z));
        }
        let mut probes = Vec::new();
        for zi in 0..3 {
            for xi in 0..3 {
                let want = [
                    lo.x.add(hi.x.sub(lo.x).mul(Fx::from_ratio(xi, 2))),
                    lo.z.add(hi.z.sub(lo.z).mul(Fx::from_ratio(zi, 2))),
                ];
                let distance = |v: &V3| {
                    let (dx, dz) = (v.x.sub(want[0]), v.z.sub(want[1]));
                    dx.mul(dx).add(dz.mul(dz))
                };
                let mut best = first;
                let mut nearest = distance(&first);
                for p in &bottom[1..] {
                    let d = distance(p);
                    if d < nearest {
                        nearest = d;
                        best = *p;
                    }
                }
                if !probes.contains(&best) {
                    probes.push(best);
                }
            }
        }
        Self::from_probes(probes)
    }

    pub fn probes(&self) -> &[V3] {
        &self.probes
    }
    #[inline]
    pub(crate) fn min_x(&self) -> Fx {
        self.min_x
    }
    #[inline]
    pub(crate) fn max_x(&self) -> Fx {
        self.max_x
    }
    #[inline]
    pub(crate) fn min_y(&self) -> Fx {
        self.min_y
    }
    #[inline]
    pub(crate) fn max_neg_y(&self) -> Fx {
        self.max_neg_y
    }
    #[inline]
    pub(crate) fn width(&self) -> Fx {
        self.width
    }
    #[inline]
    pub(crate) fn max_y_abs(&self) -> Fx {
        self.max_y_abs
    }
    #[inline]
    pub(crate) fn l1_radius(&self) -> i32 {
        self.l1_radius
    }
    #[inline]
    pub(crate) fn sole_sig(&self) -> u64 {
        self.sole_sig
    }

    /// Fit a plane over the sole at `at` with the given heading, then lift
    /// the ankle until every probe clears the terrain. The sole tilts on
    /// its own, whatever the hull does; a cliff cannot turn it vertical.
    #[cfg(test)]
    pub fn legacy20_contact(&self, at: V3, head: i32, floor: &dyn Fn(Fx, Fx) -> Fx) -> Contact {
        let n = Fx::from_int(self.probes.len() as i32);
        let mut heights = [ZERO; 9];
        let heights = &mut heights[..self.probes.len()];
        let mut mean = V3::ZERO;
        for (p, sample) in self.probes.iter().zip(heights.iter_mut()) {
            let w = at.add(turned(*p, head));
            let h = floor(w.x, w.z);
            *sample = h;
            mean = mean.add(V3::new(p.x, h, p.z));
        }
        let mean = mean.scale(ONE.div(n));
        let (mut xx, mut xz, mut zz, mut xy, mut zy) = (ZERO, ZERO, ZERO, ZERO, ZERO);
        for (p, h) in self.probes.iter().zip(heights.iter()) {
            let (x, z, y) = (p.x.sub(mean.x), p.z.sub(mean.z), h.sub(mean.y));
            xx = xx.add(x.mul(x));
            xz = xz.add(x.mul(z));
            zz = zz.add(z.mul(z));
            xy = xy.add(x.mul(y));
            zy = zy.add(z.mul(y));
        }
        let det = xx.mul(zz).sub(xz.mul(xz));
        let normal = if det > Fx::from_ratio(1, 1_000_000) {
            let mut sx = xy.mul(zz).sub(zy.mul(xz)).div(det);
            let mut sz = zy.mul(xx).sub(xy.mul(xz)).div(det);
            let l2 = sx.mul(sx).add(sz.mul(sz));
            if l2 > ONE {
                let l = l2.sqrt();
                sx = sx.div(l);
                sz = sz.div(l);
            }
            unit_or(V3::new(sx.neg(), ONE, sz.neg()), V3::UP)
        } else {
            V3::UP
        };
        Contact {
            pos: V3::new(at.x, if normal == V3::UP {
                // Rotation about UP preserves probe heights and sample XZ:
                // these are exactly the first pass's terrain queries.
                self.probes.iter().zip(heights.iter()).map(|(p, h)| h.sub(p.y))
                    .max().unwrap_or(at.y)
            } else { self.legacy20_height(at, head, normal, floor) }, at.z),
            head,
            normal,
        }
    }

    pub fn contact(&self, at: V3, head: i32, floor: &dyn Fn(Fx, Fx) -> Fx) -> Contact {
        self.contact_with_flat(at, head, floor).0
    }

    fn contact_with_flat(
        &self,
        at: V3,
        head: i32,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> (Contact, Fx) {
        let (contact, flat_y, _, _) = self.contact_with_relief(at, head, floor);
        (contact, flat_y)
    }

    fn contact_with_relief(
        &self,
        at: V3,
        head: i32,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> (Contact, Fx, Fx, Fx) {
        let (c, s) = if head == 0 {
            (ONE, ZERO)
        } else {
            (angle::cos(head), angle::sin(head))
        };
        let n = Fx::from_int(self.probes.len() as i32);
        let mut heights = [ZERO; 9];
        let heights = &mut heights[..self.probes.len()];
        let mut mean = V3::ZERO;
        let mut min_h = Fx::MAX;
        let mut max_h = Fx::MIN;
        for (p, sample) in self.probes.iter().zip(heights.iter_mut()) {
            let w = at.add(turned_cs(*p, head, c, s));
            let h = floor(w.x, w.z);
            *sample = h;
            min_h = min_h.min(h);
            max_h = max_h.max(h);
            mean = mean.add(V3::new(p.x, h, p.z));
        }
        if self.probes.is_empty() {
            let h = floor(at.x, at.z);
            min_h = h;
            max_h = h;
        }
        let mean = if self.probes.is_empty() {
            V3::new(ZERO, min_h, ZERO)
        } else {
            mean.scale(ONE.div(n))
        };
        let (mut xx, mut xz, mut zz, mut xy, mut zy) = (ZERO, ZERO, ZERO, ZERO, ZERO);
        for (p, h) in self.probes.iter().zip(heights.iter()) {
            let (x, z, y) = (p.x.sub(mean.x), p.z.sub(mean.z), h.sub(mean.y));
            xx = xx.add(x.mul(x));
            xz = xz.add(x.mul(z));
            zz = zz.add(z.mul(z));
            xy = xy.add(x.mul(y));
            zy = zy.add(z.mul(y));
        }
        let det = xx.mul(zz).sub(xz.mul(xz));
        let normal = if det > Fx::from_ratio(1, 1_000_000) {
            let mut sx = xy.mul(zz).sub(zy.mul(xz)).div(det);
            let mut sz = zy.mul(xx).sub(xy.mul(xz)).div(det);
            let l2 = sx.mul(sx).add(sz.mul(sz));
            if l2 > ONE {
                let l = l2.sqrt();
                sx = sx.div(l);
                sz = sz.div(l);
            }
            unit_or(V3::new(sx.neg(), ONE, sz.neg()), V3::UP)
        } else {
            V3::UP
        };
        let flat_y = self
            .probes
            .iter()
            .zip(heights.iter())
            .map(|(p, h)| h.sub(p.y))
            .max()
            .unwrap_or(at.y);
        let y = if normal == V3::UP {
            flat_y
        } else {
            self.height_cs(at, head, c, s, normal, floor)
        };
        (
            Contact {
                pos: V3::new(at.x, y, at.z),
                head,
                normal,
            },
            flat_y,
            min_h,
            max_h,
        )
    }

    fn probe_floor_bounds(
        &self,
        at: V3,
        head: i32,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> (Fx, Fx) {
        if self.probes.is_empty() {
            let h = floor(at.x, at.z);
            return (h, h);
        }
        let (c, s) = if head == 0 {
            (ONE, ZERO)
        } else {
            (angle::cos(head), angle::sin(head))
        };
        let mut min_h = Fx::MAX;
        let mut max_h = Fx::MIN;
        for p in &self.probes {
            let w = at.add(turned_cs(*p, head, c, s));
            let h = floor(w.x, w.z);
            min_h = min_h.min(h);
            max_h = max_h.max(h);
        }
        (min_h, max_h)
    }

    /// Ankle height at which no probe of the tilted sole is below the terrain.
    #[cfg(test)]
    fn legacy20_height(&self, at: V3, head: i32, normal: V3, floor: &dyn Fn(Fx, Fx) -> Fx) -> Fx {
        if normal==V3::UP {
            // The original rotation is exactly the identity. Keep every
            // occupied probe at the identical XZ, without its matrix products.
            return self.probes.iter().map(|p| {
                let offset=turned(*p,head);
                floor(at.x.add(offset.x),at.z.add(offset.z)).sub(offset.y)
            }).max().unwrap_or(at.y);
        }
        let m = rotation_arc(V3::UP, normal);
        let mut best: Option<Fx> = None;
        for p in &self.probes {
            let offset = turned(apply(&m, *p), head);
            let h = floor(at.x.add(offset.x), at.z.add(offset.z)).sub(offset.y);
            best = Some(best.map_or(h, |b| b.max(h)));
        }
        best.unwrap_or(at.y)
    }

    fn height(&self, at: V3, head: i32, normal: V3, floor: &dyn Fn(Fx, Fx) -> Fx) -> Fx {
        let (c, s) = if head == 0 {
            (ONE, ZERO)
        } else {
            (angle::cos(head), angle::sin(head))
        };
        self.height_cs(at, head, c, s, normal, floor)
    }

    fn height_cs(
        &self,
        at: V3,
        head: i32,
        c: Fx,
        s: Fx,
        normal: V3,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> Fx {
        if normal == V3::UP {
            return self
                .probes
                .iter()
                .map(|p| {
                    let offset = turned_cs(*p, head, c, s);
                    floor(at.x.add(offset.x), at.z.add(offset.z)).sub(offset.y)
                })
                .max()
                .unwrap_or(at.y);
        }
        let m = rotation_arc(V3::UP, normal);
        let mut best: Option<Fx> = None;
        for p in &self.probes {
            let offset = turned_cs(apply(&m, *p), head, c, s);
            let h = floor(at.x.add(offset.x), at.z.add(offset.z)).sub(offset.y);
            best = Some(best.map_or(h, |b| b.max(h)));
        }
        best.unwrap_or(at.y)
    }

    /// Terrain-sized lift from bounded, footprint-scaled samples. The live
    /// sole projection handles voxel edges; an edge near a zero-slope arc
    /// endpoint must not amplify the whole step through division by ~zero.
    pub fn clearance(
        &self,
        from: Contact,
        to: Contact,
        lift: Fx,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> Fx {
        // A large sole spans many world cells. Features smaller than a
        // quarter of its width do not need individual arc samples; the
        // current footprint still checks actual terrain on every tick.
        let pitch=self.width().mul(Fx::from_ratio(1,4)).max(ONE);
        let d = to.pos.sub(from.pos).len_sq().sqrt().div(pitch);
        let whole = d.to_int_trunc();
        let samples = if Fx::from_int(whole) < d {
            whole + 1
        } else {
            whole
        }
        .clamp(if pitch>ONE {4} else {8}, if pitch>ONE {12} else {32});
        let mid_y = from.pos.y.add(to.pos.y).mul(Fx::from_ratio(1, 2));
        let climbing = to.pos.y > from.pos.y;
        let mut height = lift;
        for i in 1..samples {
            let q = Fx::from_ratio(i, samples);
            let eased = swing_ease(q);
            let at = from.lerp(to, eased);
            // When climbing onto a ledge, the chord already supplies half the
            // step rise by midpoint; do not add that lower-half rise again on
            // top of the apex and launch the ankle above its knee.
            let base_y = if climbing { at.pos.y.max(mid_y) } else { at.pos.y };
            let need = self.height(at.pos, at.head, at.normal, floor).sub(base_y);
            height = height.max(need.add(lift));
        }
        height
    }
}

/// A leg computed once from the body: rest joints in hull-local world
/// units, link lengths, bend direction, segment indices and the sole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegRig {
    /// Cached non-overlapping ankle corridors, derived from neighbouring legs.
    pub lane: LegLane,
    pub hip: V3,
    pub knee: V3,
    pub ankle: V3,
    pub l1: Fx,
    pub l2: Fx,
    /// Authored knee pole, including its vertical component. Flattening it
    /// reverses the IK branch when a raised ankle crosses hip height.
    pub bend: V3,
    /// Rest hip-to-ankle axis, cached for transporting the authored hinge plane.
    pub rest_axis: V3,
    pub thigh: usize,
    pub shin: usize,
    pub knee_ball: Option<usize>,
    pub ankle_ball: Option<usize>,
    pub foot: Option<usize>,
    /// Which suspension support the leg answers to.
    pub support: usize,
    /// Individual phase relative to that support, in binary turns.
    pub phase_shift: i32,
    pub sole: Sole,
    pub(crate) min_swing_ticks: u32,
    pub(crate) max_swing_ticks: u32,
    pub(crate) ds_min_ticks: u16,
    pub(crate) emergency_swing: bool,
    retracted: ([V3; 6], usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegLane {
    pub min: [Fx;2],
    pub max: [Fx;2],
    pub head: i32,
}
impl Default for LegLane {
    fn default() -> Self {Self {min:[Fx::MIN;2],max:[Fx::MAX;2],head:0}}
}
impl LegRig {
    pub fn contact_reachable(&self,target:V3)->bool {
        let d=target.sub(self.hip).len_sq();
        let near=self.l1.sub(self.l2).abs().max(MILLI);
        let far=self.l1.add(self.l2).mul(Fx::from_ratio(999,1000));
        d>=near.mul(near) && d<=far.mul(far)
    }
    pub(crate) fn lane_target(&self,mut p:V3) -> V3 {
        p.x=p.x.max(self.lane.min[0]).min(self.lane.max[0]);
        p.z=p.z.max(self.lane.min[1]).min(self.lane.max[1]);
        p
    }
    pub(crate) fn lane_target_inset(&self, mut p: V3, margin: Fx) -> V3 {
        for (coord, i) in [(&mut p.x, 0usize), (&mut p.z, 1usize)] {
            let lo = self.lane.min[i];
            let hi = self.lane.max[i];
            let inset = if lo != Fx::MIN && hi != Fx::MAX {
                margin.min(hi.sub(lo).max(ZERO).mul(Fx::from_ratio(1, 4)))
            } else {
                margin
            };
            if lo != Fx::MIN {
                *coord = (*coord).max(lo.add(inset));
            }
            if hi != Fx::MAX {
                *coord = (*coord).min(hi.sub(inset));
            }
        }
        p
    }
    /// A foothold must be reachable from the walker's rest plane by a
    /// continuous ramp or steps no taller than `max_step_cm`, with no
    /// unclimbable sheer wall standing between the hull and the sole.
    pub(crate) fn step_climbable(
        &self,
        root: &Frame,
        contact: Contact,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
    ) -> bool {
        let rest_ankle_y = root.base.y.add(self.ankle.y);
        let max_step = Fx::from_ratio(
            profile.max_step_cm,
            (i32::from(voxel::unit::WORLD_MM) / 10).max(1),
        );
        if contact.pos.y.sub(rest_ankle_y) <= max_step {
            return true;
        }
        let axes = contact.axes();
        let min_probe_y = self
            .sole
            .probes
            .iter()
            .map(|p| {
                axes[0]
                    .y
                    .mul(p.x)
                    .add(axes[1].y.mul(p.y))
                    .add(axes[2].y.mul(p.z))
            })
            .min()
            .unwrap_or(ZERO);
        self.step_climbable_surface(
            root,
            contact.pos,
            contact.pos.y.add(min_probe_y),
            rest_ankle_y,
            max_step,
            floor,
        )
    }
    pub(crate) fn step_sole_climbable(
        &self,
        root: &Frame,
        contact: Contact,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
    ) -> bool {
        if !self.step_climbable(root, contact, floor, profile) {
            return false;
        }
        let local = to_local(root, contact.pos);
        if local.y > self.ankle.y && self.contact_reachable(local) && !self.shin_ok_at(local) {
            return false;
        }
        let flat_y = self.sole.height(contact.pos, contact.head, V3::UP, floor);
        let raised = Contact {
            pos: V3::new(contact.pos.x, flat_y, contact.pos.z),
            normal: V3::UP,
            ..contact
        };
        if !self.step_climbable(root, raised, floor, profile) {
            return false;
        }
        if self.l1.add(self.l2) > Fx::from_int(45) {
            return true;
        }
        let tolerance = Fx::from_ratio(profile.sole_gap_mm, i32::from(voxel::unit::WORLD_MM));
        let axes = contact.axes();
        let mut max_probe_floor = Fx::MIN;
        for p in self.sole.probes() {
            let at = contact
                .pos
                .add(axes[0].scale(p.x))
                .add(axes[1].scale(p.y))
                .add(axes[2].scale(p.z));
            let h = floor(at.x, at.z);
            if at.y.sub(h).abs() <= tolerance {
                max_probe_floor = max_probe_floor.max(h);
            }
        }
        max_probe_floor == Fx::MIN
            || self.step_climbable_to(root, contact.pos, max_probe_floor, floor, profile)
    }
    pub(crate) fn step_climbable_to(
        &self,
        root: &Frame,
        at: V3,
        surface_y: Fx,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
    ) -> bool {
        let rest_ankle_y = root.base.y.add(self.ankle.y);
        let max_step = Fx::from_ratio(
            profile.max_step_cm,
            (i32::from(voxel::unit::WORLD_MM) / 10).max(1),
        );
        let rest_sole_depth = self.sole.max_neg_y();
        if surface_y.sub(rest_ankle_y.sub(rest_sole_depth)) <= max_step {
            return true;
        }
        self.step_climbable_surface(root, at, surface_y, rest_ankle_y, max_step, floor)
    }
    fn step_climbable_surface(
        &self,
        root: &Frame,
        at: V3,
        surface_y: Fx,
        rest_ankle_y: Fx,
        max_step: Fx,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> bool {
        let rest_sole_depth = self.sole.max_neg_y();
        let mut high = rest_ankle_y
            .sub(rest_sole_depth)
            .max(floor(root.base.x, root.base.z));
        if surface_y.sub(high) <= max_step {
            return true;
        }
        for k in 1..=4 {
            let t = Fx::from_ratio(k, 5);
            let sx = root.base.x.add(at.x.sub(root.base.x).mul(t));
            let sz = root.base.z.add(at.z.sub(root.base.z).mul(t));
            let h = floor(sx, sz);
            if h > high && h.sub(high) <= max_step {
                high = h;
            }
        }
        surface_y.sub(high) <= max_step
    }
    pub(crate) fn sole_clearance_checked(
        &self,
        root: &Frame,
        from: Contact,
        to: Contact,
        lift: Fx,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: Option<modding::walking_terrain::Capability>,
    ) -> Fx {
        let Some(profile) = profile else {
            return self.sole.clearance(from, to, lift, floor);
        };
        let pitch = self.sole.width().mul(Fx::from_ratio(1, 4)).max(ONE);
        let d = to.pos.sub(from.pos).len_sq().sqrt().div(pitch);
        let whole = d.to_int_trunc();
        let samples = if Fx::from_int(whole) < d {
            whole + 1
        } else {
            whole
        }
        .clamp(if pitch > ONE { 4 } else { 8 }, if pitch > ONE { 12 } else { 32 });
        let mid_y = from.pos.y.add(to.pos.y).mul(Fx::from_ratio(1, 2));
        let climbing = to.pos.y > from.pos.y;
        let mut height = lift;
        for i in 1..samples {
            let q = Fx::from_ratio(i, samples);
            let eased = swing_ease(q);
            let at = from.lerp(to, eased);
            let sample_h = self.sole.height(at.pos, at.head, at.normal, floor);
            let raised = Contact {
                pos: V3::new(at.pos.x, sample_h, at.pos.z),
                ..at
            };
            if !self.step_sole_climbable(root, raised, floor, profile) {
                continue;
            }
            let base_y = if climbing { at.pos.y.max(mid_y) } else { at.pos.y };
            height = height.max(sample_h.sub(base_y).add(lift));
        }
        height
    }
    pub(crate) fn retracted_candidates(&self) -> ([V3; 6], usize) {
        self.retracted
    }
    fn compute_retracted_candidates(&self) -> ([V3; 6], usize) {
        let rest = V3::new(self.ankle.x.sub(self.hip.x), ZERO, self.ankle.z.sub(self.hip.z));
        let rest_shin = self.ankle.sub(self.knee);
        let min_shin_dot = rest_shin.len_sq().mul(Fx::from_ratio(1, 16));
        let lift_margin = self.l1.add(self.l2).mul(Fx::from_ratio(1, 6));
        let shin_forward = |p: V3| {
            let pose = self.solve_contact(p);
            pose.ankle.sub(pose.knee).dot(self.rest_axis) > Fx::from_ratio(1, 8)
        };
        let shin_unreversed = |p: V3| {
            let pose = self.solve_contact(p);
            let shin = pose.ankle.sub(pose.knee);
            shin.y < Fx::from_int(-2) && shin.dot(rest_shin) > min_shin_dot
        };
        let mut out = [self.ankle; 6];
        let mut len = 0;
        for (idx, (num, den)) in [(3, 4), (5, 8), (1, 2), (2, 5), (1, 4), (0, 1)]
            .into_iter()
            .enumerate()
        {
            let k = Fx::from_ratio(num, den);
            let cand = self.lane_target(V3::new(
                self.hip.x.add(rest.x.mul(k)),
                self.ankle.y,
                self.hip.z.add(rest.z.mul(k)),
            ));
            let lifted = V3::new(cand.x, cand.y.add(lift_margin), cand.z);
            let ok = if idx < 4 {
                shin_forward(cand) && shin_forward(lifted)
            } else {
                self.contact_reachable(lifted) && shin_unreversed(cand) && shin_unreversed(lifted)
            };
            if self.contact_reachable(cand) && ok {
                out[len] = cand;
                len += 1;
            }
        }
        (out, len)
    }
    pub(crate) fn retracted_neutral(
        &self,
        root: &Frame,
        head: i32,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
    ) -> Contact {
        let neutral = self.sole.contact(
            to_world(root, self.lane_target(self.ankle)),
            head,
            floor,
        );
        if self.step_sole_climbable(root, neutral, floor, profile) {
            return neutral;
        }
        let (cands, len) = self.retracted_candidates();
        if let Some(retracted) = cands[..len]
            .iter()
            .map(|&local| self.sole.contact(to_world(root, local), head, floor))
            .find(|&c| self.step_sole_climbable(root, c, floor, profile))
        {
            let mut good = retracted;
            let mut bad = neutral;
            for _ in 0..8 {
                let middle = self.sole.contact(
                    good.pos.add(bad.pos).scale(Fx::from_ratio(1, 2)),
                    head,
                    floor,
                );
                if self.step_sole_climbable(root, middle, floor, profile) {
                    good = middle;
                } else {
                    bad = middle;
                }
            }
            return good;
        }
        if let Some(retracted) = cands[..len]
            .iter()
            .map(|&local| self.sole.contact(to_world(root, local), head, floor))
            .find(|&c| self.step_climbable(root, c, floor, profile))
        {
            let mut good = retracted;
            let mut bad = neutral;
            for _ in 0..8 {
                let middle = self.sole.contact(
                    good.pos.add(bad.pos).scale(Fx::from_ratio(1, 2)),
                    head,
                    floor,
                );
                if self.step_climbable(root, middle, floor, profile) {
                    good = middle;
                } else {
                    bad = middle;
                }
            }
            return good;
        }
        neutral
    }

    pub fn shin_geometry_ok(&self, local: V3) -> bool {
        let (u, _) = self.contact_axis(local);
        let pose = self.solve_contact(local);
        let shin = pose.ankle.sub(pose.knee);
        let reverse_knee = self.bend.x < Fx::from_ratio(-1, 5);
        let shin_down_ok = shin.y < self.l2.mul(Fx::from_ratio(1, 10))
            || (reverse_knee
                && shin.x > MILLI
                && shin.y < self.l2.mul(Fx::from_ratio(1, 5)));
        if !shin_down_ok {
            return false;
        }
        let off = pose.knee.sub(self.hip);
        let knee_perp = off.sub(u.scale(off.dot(u)));
        let b_perp_raw = self.bend.sub(self.rest_axis.scale(self.bend.dot(self.rest_axis)));
        let bp_sq = b_perp_raw.len_sq();
        let b_perp = if bp_sq > MILLI.mul(MILLI) {
            b_perp_raw.scale(ONE.div(bp_sq.sqrt()))
        } else {
            self.bend
        };
        let k = ONE.add(self.rest_axis.dot(u));
        let pole = if k > Fx::from_ratio(1, 64) {
            b_perp.sub(self.rest_axis.add(u).scale(b_perp.dot(u).div(k)))
        } else {
            b_perp
        };
        let min_dot = ZERO.sub(self.l1.div(Fx::from_int(2000)).max(MILLI));
        knee_perp.dot(pole) >= min_dot
    }

    pub fn stance_shin_ok(&self, local: V3) -> bool {
        let (u, _) = self.contact_axis(local);
        let pose = self.solve_contact(local);
        let shin = pose.ankle.sub(pose.knee);
        let reverse_knee = self.bend.x < Fx::from_ratio(-1, 5);
        let shin_down_ok = shin.y < ZERO
            || (reverse_knee && shin.x > MILLI && shin.y < self.l2.mul(Fx::from_ratio(1, 16)));
        if !shin_down_ok {
            return false;
        }
        let off = pose.knee.sub(self.hip);
        let knee_perp = off.sub(u.scale(off.dot(u)));
        let b_perp_raw = self.bend.sub(self.rest_axis.scale(self.bend.dot(self.rest_axis)));
        let bp_sq = b_perp_raw.len_sq();
        let b_perp = if bp_sq > MILLI.mul(MILLI) {
            b_perp_raw.scale(ONE.div(bp_sq.sqrt()))
        } else {
            self.bend
        };
        let k = ONE.add(self.rest_axis.dot(u));
        let pole = if k > Fx::from_ratio(1, 64) {
            b_perp.sub(self.rest_axis.add(u).scale(b_perp.dot(u).div(k)))
        } else {
            b_perp
        };
        knee_perp.dot(pole) >= MILLI
    }

    pub fn shin_ok_at(&self, local: V3) -> bool {
        self.contact_reachable(local) && self.shin_geometry_ok(local)
    }

    pub fn clamp_shin_local(&self, local: V3) -> Option<V3> {
        if self.shin_geometry_ok(local) {
            return None;
        }
        let deep_y = self
            .hip
            .y
            .sub(self.l1.add(self.l2).mul(Fx::from_ratio(95, 100)))
            .min(self.ankle.y)
            .min(local.y);
        let mut low = self.contact_ankle(V3::new(local.x, self.ankle.y.min(local.y), local.z));
        if !self.shin_geometry_ok(low) {
            low = self.contact_ankle(V3::new(local.x, deep_y, local.z));
            if !self.shin_geometry_ok(low) {
                return None;
            }
        }
        let mut good = low;
        let mut bad = self.contact_ankle(local);
        for _ in 0..8 {
            let mid = self.contact_ankle(good.add(bad).scale(Fx::from_ratio(1, 2)));
            if self.shin_geometry_ok(mid) {
                good = mid;
            } else {
                bad = mid;
            }
        }
        Some(good)
    }

    fn has_wall_barrier(
        &self,
        frame: &Frame,
        from_pos: Option<V3>,
        at: V3,
        ref_top: Fx,
        wall_rise: Fx,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> bool {
        let wall_thresh = ref_top.add(wall_rise);
        let min_span = self.sole.width().max(Fx::from_int(12));
        let min_span_sq = min_span.mul(min_span);
        for origin in std::iter::once(to_world(frame, self.hip)).chain(from_pos) {
            let dx = at.x.sub(origin.x);
            let dz = at.z.sub(origin.z);
            if dx.mul(dx).add(dz.mul(dz)) <= min_span_sq {
                continue;
            }
            for k in 1..=5 {
                let t = Fx::from_ratio(k, 6);
                if floor(origin.x.add(dx.mul(t)), origin.z.add(dz.mul(t))) > wall_thresh {
                    return true;
                }
            }
        }
        false
    }

    /// Cliff / ledge inward foothold tuck and overhang guard.
    #[allow(clippy::too_many_arguments)]
    fn tuck_cliff_foothold(
        &self,
        frame: &Frame,
        foot_head: i32,
        from: Contact,
        nominal_world: V3,
        nominal_contact: Contact,
        nom_min_h: Fx,
        nom_max_h: Fx,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        support: Option<(
            &dyn nav::vehicle::support::Surface,
            modding::walking_terrain::Capability,
        )>,
    ) -> Option<Contact> {
        let nom_local = to_local(frame, nominal_world);
        if nom_local.z.abs() <= Fx::from_int(2) {
            return None;
        }
        let rest_sole_depth = self
            .sole
            .probes
            .iter()
            .map(|p| p.y.neg())
            .max()
            .unwrap_or(ZERO);
        let from_floor = from.pos.y.sub(rest_sole_depth);
        let cm_per_unit = (i32::from(voxel::unit::WORLD_MM) / 10).max(1);
        let (cliff_drop, max_safe_relief, wall_perch_rise) = match support {
            Some((_, p)) => {
                let max_step = Fx::from_ratio(p.max_step_cm, cm_per_unit);
                let drop = max_step
                    .mul(Fx::from_ratio(p.cliff_drop_pct, 100))
                    .max(Fx::from_int(5));
                let relief = self
                    .sole
                    .width()
                    .mul(Fx::from_ratio(p.sole_relief_pct, 100))
                    .max(Fx::from_int(5));
                let rise = max_step
                    .mul(Fx::from_ratio(p.wall_rise_pct, 100))
                    .max(Fx::from_int(8));
                (drop, relief, rise)
            }
            None => (
                Fx::from_int(6),
                self.sole
                    .width()
                    .mul(Fx::from_ratio(28, 100))
                    .max(Fx::from_int(5)),
                Fx::from_int(8),
            ),
        };
        let nom_contact_local = to_local(frame, nominal_contact.pos);
        let shin_hazard = !self.shin_ok_at(nom_contact_local);
        let relief_hazard = nom_max_h.sub(nom_min_h) > max_safe_relief;
        let fast_drop_or_wall = from_floor.sub(nom_min_h) >= cliff_drop
            || nom_max_h > from_floor.add(wall_perch_rise);
        let wide_thresh = self
            .ankle
            .z
            .abs()
            .mul(Fx::from_ratio(1, 2))
            .max(Fx::from_int(4));
        let wide_leg = nom_local.z.abs() > wide_thresh;
        if !shin_hazard && !relief_hazard && !fast_drop_or_wall && !wide_leg {
            return None;
        }
        let hull_floor = if wide_leg {
            floor(frame.base.x, frame.base.z)
        } else {
            from_floor
        };
        let deck_y = hull_floor.max(from_floor);
        let drop_hazard = deck_y.sub(nom_min_h) >= cliff_drop;
        let wall_perch_hazard = nom_max_h > deck_y.add(wall_perch_rise);
        let barrier_thresh = self
            .ankle
            .z
            .abs()
            .mul(Fx::from_ratio(3, 4))
            .max(Fx::from_int(10));
        let barrier_hazard = nom_local.z.abs() >= barrier_thresh
            && self.has_wall_barrier(
                frame,
                Some(from.pos),
                nominal_world,
                deck_y.max(nom_max_h),
                wall_perch_rise,
                floor,
            );
        if !drop_hazard
            && !relief_hazard
            && !wall_perch_hazard
            && !shin_hazard
            && !barrier_hazard
        {
            return None;
        }

        let reach_pct = support.map_or(98, |(_, p)| p.stance_reach_pct.min(98));
        let far = self.l1.add(self.l2).mul(Fx::from_ratio(reach_pct, 100));
        let far_sq = far.mul(far);
        let min_up = support.map_or(Fx::from_ratio(70, 100), |(_, p)| {
            Fx::from_ratio(p.min_up_pct, 100)
        });
        let mid_x = self.hip.x.max(self.lane.min[0]).min(self.lane.max[0]);
        let check_mid_fold = self.sole.max_y_abs() > ONE;
        let milli_sq = MILLI.mul(MILLI);
        let sign_z = if self.ankle.z < ZERO || (self.ankle.z == ZERO && nom_local.z < ZERO) {
            ONE.neg()
        } else {
            ONE
        };

        let mut local_cands = [self.ankle; 16];
        let mut local_len = 0usize;
        let mut push_cand = |raw: V3| {
            let clamped = self.lane_target(raw);
            if self.ankle.z != ZERO && clamped.z.mul(sign_z) < ZERO {
                return;
            }
            if local_cands[..local_len].iter().any(|prev| {
                prev.x.sub(clamped.x).abs() <= MILLI && prev.z.sub(clamped.z).abs() <= MILLI
            }) {
                return;
            }
            if local_len < local_cands.len() {
                local_cands[local_len] = clamped;
                local_len += 1;
            }
        };

        for (num, den) in [(7, 10), (1, 2), (7, 20), (11, 50)] {
            let k = Fx::from_ratio(num, den);
            push_cand(V3::new(nom_local.x, self.ankle.y, nom_local.z.mul(k)));
        }
        if sign_z < ZERO && self.lane.max[1] != Fx::MAX {
            push_cand(V3::new(
                nom_local.x,
                self.ankle.y,
                self.lane.max[1].min(ZERO.sub(MILLI)),
            ));
        } else if sign_z > ZERO && self.lane.min[1] != Fx::MIN {
            push_cand(V3::new(
                nom_local.x,
                self.ankle.y,
                self.lane.min[1].max(MILLI),
            ));
        }
        for (num, den) in [(7, 10), (1, 2), (7, 20)] {
            let k = Fx::from_ratio(num, den);
            push_cand(V3::new(self.ankle.x, self.ankle.y, nom_local.z.mul(k)));
        }
        let (ret_locals, ret_len) = self.retracted_candidates();
        for &ret in &ret_locals[..ret_len] {
            push_cand(ret);
        }

        let goal_admissible = |goal: Contact| -> bool {
            if goal.normal.y < min_up {
                return false;
            }
            let gl = to_local(frame, goal.pos);
            if self.lane_target(gl).sub(gl).len_sq() > milli_sq
                || !self.contact_reachable(gl)
                || gl.sub(self.hip).len_sq() > far_sq
                || (check_mid_fold && !self.contact_reachable(V3::new(mid_x, gl.y, gl.z)))
                || !self.shin_ok_at(gl)
            {
                return false;
            }
            if let Some((surface, profile)) = support {
                if !self.step_sole_climbable(frame, goal, floor, profile)
                    || !Foot::ready_at(self, goal, surface, profile)
                {
                    return false;
                }
            }
            true
        };

        let mut fallback_clear_hip: Option<Contact> = None;
        let mut fallback_lower: Option<Contact> = None;
        for &cand_local in &local_cands[..local_len] {
            let cand_at = to_world(frame, cand_local);
            let (fitted, flat_y, c_min_h, c_max_h) =
                self.sole.contact_with_relief(cand_at, foot_head, floor);
            if c_max_h.sub(c_min_h) > max_safe_relief || c_max_h > deck_y.add(wall_perch_rise) {
                continue;
            }
            let ref_top = deck_y.max(c_max_h);
            if self.has_wall_barrier(frame, None, cand_at, ref_top, wall_perch_rise, floor) {
                continue;
            }
            let from_grazed = self.has_wall_barrier(
                frame,
                Some(from.pos),
                cand_at,
                ref_top,
                wall_perch_rise,
                floor,
            );
            let flat = if fitted.normal == V3::UP {
                fitted
            } else {
                Contact {
                    pos: V3::new(cand_at.x, flat_y, cand_at.z),
                    head: foot_head,
                    normal: V3::UP,
                }
            };
            for (pass_flat, goal) in [(false, fitted), (true, flat)] {
                if pass_flat && fitted.normal == V3::UP {
                    continue;
                }
                if !goal_admissible(goal) {
                    continue;
                }
                if deck_y.sub(c_min_h) < cliff_drop {
                    if !from_grazed {
                        return Some(goal);
                    }
                    if fallback_clear_hip.is_none() {
                        fallback_clear_hip = Some(goal);
                    }
                } else if fallback_lower.is_none() {
                    fallback_lower = Some(goal);
                }
            }
        }

        if let Some(goal) = fallback_clear_hip {
            return Some(goal);
        }
        if let Some(lower) = fallback_lower {
            if relief_hazard
                || wall_perch_hazard
                || shin_hazard
                || barrier_hazard
                || !goal_admissible(nominal_contact)
            {
                return Some(lower);
            }
        }
        None
    }
}

/// Joints of a posed leg, hull-local.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegPose {
    pub knee: V3,
    pub ankle: V3,
}

/// The legs of a body, in template order.
pub fn rigs_of(b: &UnitBody) -> Vec<LegRig> {
    let k = Fx::from_ratio(i32::from(b.mm), i32::from(voxel::unit::WORLD_MM));
    let centre = [
        Fx::from_ratio(i32::from(b.vol.nx), 2),
        ZERO,
        Fx::from_ratio(i32::from(b.vol.nz), 2),
    ];
    let at = |p: (i16, i16, i16)| {
        V3::new(
            Fx::from_int(i32::from(p.0)).sub(centre[0]).mul(k),
            Fx::from_int(i32::from(p.1)).sub(centre[1]).mul(k),
            Fx::from_int(i32::from(p.2)).sub(centre[2]).mul(k),
        )
    };
    let mut rigs: Vec<LegRig> = b.legs
        .iter()
        .map(|l| {
            let (hip, knee, ankle) = (at(l.hip), at(l.knee), at(l.ankle));
            let along = unit_or(ankle.sub(hip), V3::ZERO);
            let off = knee.sub(hip);
            let side = off.sub(along.scale(off.dot(along)));
            let bend = if side.len_sq() > Fx::from_ratio(1, 1_000_000) {
                unit_or(side, X)
            } else {
                unit_or(V3::new(hip.x, ZERO, hip.z), X)
            };
            LegRig {
                lane: LegLane::default(),
                hip,
                knee,
                ankle,
                l1: knee.sub(hip).len_sq().sqrt().max(MILLI),
                l2: ankle.sub(knee).len_sq().sqrt().max(MILLI),
                bend,
                rest_axis: along,
                thigh: l.thigh as usize,
                shin: l.shin as usize,
                knee_ball: l.knee_ball.map(usize::from),
                ankle_ball: l.ankle_ball.map(usize::from),
                foot: l.foot.map(usize::from),
                support: usize::from(l.support),
                phase_shift: (i64::from(l.phase_shift_pct) * i64::from(angle::FULL) / 100) as i32,
                sole: l
                    .foot
                    .and_then(|i| b.segments.get(usize::from(i)))
                    .map_or_else(|| Sole::point(ankle.y), |s| {
                        Sole::from_segment(s, b.wheel_radius > 0)
                    }),
                min_swing_ticks: 1,
                max_swing_ticks: 80,
                ds_min_ticks: 0,
                emergency_swing: false,
                retracted: ([ankle; 6], 0),
            }
        })
        .collect();
    // A foot occupies a volume, not just its ankle. Reserve each side of
    // the nearest rest-pose bisector once, before running any gait ticks.
    let extent = |r: &LegRig| {
        let mut out = [ZERO; 2];
        if let Some(foot) = r.foot.and_then(|i| b.segments.get(i)) {
            let pivot = foot.attach.pivot;
            let unit = Fx::from_ratio(i32::from(foot.body.mm), i32::from(voxel::unit::WORLD_MM));
            for (i, (size, p)) in [(foot.body.vol.nx, pivot.0), (foot.body.vol.nz, pivot.2)]
                .into_iter()
                .enumerate()
            {
                out[i] = Fx::from_int(i32::from(p).max(i32::from(size) - i32::from(p))).mul(unit);
            }
        }
        out
    };
    let mut extents = rigs.iter().map(extent).collect::<Vec<_>>();
    for i in 0..rigs.len() {
        // Crowded rows of radial legs put the long toe outwards, rather
        // than along the row into the next foot's planting area.
        if rigs.iter().enumerate().any(|(j, r)| {
            j != i
                && r.ankle.z == rigs[i].ankle.z
                && r.ankle.x.sub(rigs[i].ankle.x).abs() <= extents[i][0].add(extents[j][0])
        }) {
            rigs[i].lane.head = if rigs[i].ankle.z < ZERO {
                -angle::QUARTER
            } else {
                angle::QUARTER
            };
        }
    }
    for (r, e) in rigs.iter().zip(&mut extents) {
        if r.lane.head != 0 {
            e.swap(0, 1);
        }
    }
    for i in 0..rigs.len() {
        for j in 0..rigs.len() {
            if i == j {
                continue;
            }
            let a = [rigs[i].ankle.x, rigs[i].ankle.z];
            let z = [rigs[j].ankle.x, rigs[j].ankle.z];
            let d = [z[0].sub(a[0]), z[1].sub(a[1])];
            let axis = usize::from(d[1].abs() > d[0].abs());
            let middle = a[axis].add(z[axis]).mul(Fx::from_ratio(1, 2));
            let radius = extents[i][axis].min(d[axis].abs().mul(Fx::from_ratio(1, 2)));
            if d[axis] > ZERO {
                rigs[i].lane.max[axis] = rigs[i].lane.max[axis].min(middle.sub(radius));
            }
            if d[axis] < ZERO {
                rigs[i].lane.min[axis] = rigs[i].lane.min[axis].max(middle.add(radius));
            }
        }
    }
    for rig in &mut rigs {
        rig.retracted = rig.compute_retracted_candidates();
    }
    if rigs.len() > 4 {
        for i in 0..rigs.len() {
            for j in 0..rigs.len() {
                if i == j {
                    continue;
                }
                let a = [rigs[i].ankle.x, rigs[i].ankle.z];
                let z = [rigs[j].ankle.x, rigs[j].ankle.z];
                let d = [z[0].sub(a[0]), z[1].sub(a[1])];
                let axis = usize::from(d[1].abs() > d[0].abs());
                let middle = a[axis].add(z[axis]).mul(Fx::from_ratio(1, 2));
                let base_radius = extents[i][axis].min(d[axis].abs().mul(Fx::from_ratio(1, 2)));
                let radius = extents[i][axis]
                    .mul(Fx::from_ratio(5, 4))
                    .min(d[axis].abs().mul(Fx::from_ratio(5, 12)).max(base_radius));
                if d[axis] > ZERO {
                    rigs[i].lane.max[axis] = rigs[i].lane.max[axis].min(middle.sub(radius));
                }
                if d[axis] < ZERO {
                    rigs[i].lane.min[axis] = rigs[i].lane.min[axis].max(middle.add(radius));
                }
            }
        }
    }
    rigs
}

/// A complete stance may not consume more than the available foot lane.
/// This is geometry, not a change to the drive speed or a per-tick search.
pub(crate) fn lane_stride(rigs:&[LegRig],duty:Fx) -> Option<Fx> {
    let mut room=None;
    for r in rigs {
        for (bound,finite) in [(r.ankle.x.sub(r.lane.min[0]),r.lane.min[0]!=Fx::MIN),
            (r.lane.max[0].sub(r.ankle.x),r.lane.max[0]!=Fx::MAX)] {
            if finite && bound>ZERO {room=Some(room.map_or(bound,|v:Fx|v.min(bound)));}
        }
    }
    room.map(|v|v.mul(Fx::from_int(2)).div(duty.max(MILLI)))
}

impl LegRig {
    /// Two-link inverse kinematics in the hull frame: the knee where the
    /// thigh's circle meets the shin's, on the bend side; an unreachable
    /// target is pulled to the leg's reach.
    pub fn solve(&self, target: V3) -> LegPose {
        self.solve_contact(self.lane_target(target))
    }

    /// A committed world contact is an IK target, not a new placement request.
    /// Lane limits schedule the next step; clamping here would drag a stance
    /// or an interpolated swing without changing its authoritative contact.
    pub fn solve_contact(&self, target: V3) -> LegPose {
        let raw_len = target.sub(self.hip).len_sq().sqrt();
        let min_len = self.l1.sub(self.l2).abs().max(MILLI);
        let (u, dist) = self.contact_axis(target);
        let dist_k = self.soft_knee_dist(raw_len.max(min_len)).max(min_len);
        let a = self
            .l1
            .mul(self.l1)
            .sub(self.l2.mul(self.l2))
            .add(dist_k.mul(dist_k))
            .div(dist_k.mul(Fx::from_int(2)));
        let h = self.l1.mul(self.l1).sub(a.mul(a)).max(ZERO).sqrt();
        // Transport the authored plane with the leg axis after orthogonalizing
        // `bend` against `rest_axis` so Rodrigues parallel transport never
        // collapses or flips 180 deg across side-slopes or crab-walk yaw.
        let r = unit_or(self.rest_axis, V3::new(ZERO, ONE.neg(), ZERO));
        let b_perp = unit_or(self.bend.sub(r.scale(self.bend.dot(r))), self.bend);
        let k = ONE.add(r.dot(u));
        let pole = if k > Fx::from_ratio(1, 64) {
            b_perp.sub(r.add(u).scale(b_perp.dot(u).div(k)))
        } else {
            let sum = r.add(u);
            let sum_sq = sum.len_sq();
            if sum_sq > Fx::from_ratio(1, 1_000_000) {
                b_perp.sub(sum.scale(b_perp.dot(sum).mul(Fx::from_int(2)).div(sum_sq)))
            } else {
                b_perp
            }
        };
        let n = unit_or(pole.sub(u.scale(pole.dot(u))), b_perp);
        LegPose {
            knee: self.hip.add(u.scale(a)).add(n.scale(h)),
            ankle: self.hip.add(u.scale(dist)),
        }
    }

    /// Exact endpoint of the same contact IK. Touchdown admission only needs
    /// this endpoint; physical segment frames still solve the complete knee.
    pub(crate) fn contact_ankle(&self,target:V3)->V3 {
        let (u,dist)=self.contact_axis(target);
        self.hip.add(u.scale(dist))
    }

    /// Closed-form `C^1` rational Soft-IK knee distance damping over
    /// `[max(0.88 * R_max, rest_len) .. 0.988 * R_max]`. Preserves a ~18-degree
    /// athletic knee reserve at full stride while keeping shin-to-ankle geometry
    /// inside the spherical ankle joint and preserving the authored rest knee.
    #[inline]
    fn soft_knee_dist(&self, dist: Fx) -> Fx {
        let max_len = self.l1.add(self.l2);
        let (soft_num, cap_num, max_cap_num) = if self.lane.head != 0 {
            (940, 996, 997)
        } else {
            (900, 990, 994)
        };
        let base_soft = max_len.mul(Fx::from_ratio(soft_num, 1000));
        if dist <= base_soft {
            return dist;
        }
        let rest_sq = self.ankle.sub(self.hip).len_sq();
        if dist.mul(dist) <= rest_sq {
            return dist;
        }
        let rest_len = rest_sq.sqrt();
        let r_cap = max_len.mul(Fx::from_ratio(cap_num, 1000)).max(
            rest_len
                .add(max_len.mul(Fx::from_ratio(8, 1000)))
                .min(max_len.mul(Fx::from_ratio(max_cap_num, 1000))),
        );
        let r_soft = base_soft.max(rest_len).min(r_cap);
        let delta_max = r_cap.sub(r_soft);
        if delta_max <= MILLI || dist <= r_soft {
            return dist.min(r_cap);
        }
        let x = dist.sub(r_soft);
        r_soft.add(delta_max.mul(x).div(delta_max.add(x)))
    }

    #[inline]
    fn contact_axis(&self,target:V3)->(V3,Fx) {
        let d = target.sub(self.hip);
        let len = d.len_sq().sqrt();
        let min_len = self.l1.sub(self.l2).abs().max(MILLI);
        let max_len = self.l1.add(self.l2);
        let hard_cap = max_len.mul(Fx::from_ratio(999, 1000));
        let ankle_margin = Fx::from_ratio(4, 5000).min(max_len.mul(Fx::from_ratio(1, 2000)));
        let r_ankle = hard_cap.sub(ankle_margin).max(min_len);
        let dist = if len <= min_len {
            min_len
        } else if len <= r_ankle || ankle_margin <= Fx(16) {
            len.min(hard_cap)
        } else {
            let x = len.sub(r_ankle);
            r_ankle.add(ankle_margin.mul(x).div(ankle_margin.add(x)))
        };
        let u = if len > MILLI {
            d.scale(ONE.div(len))
        } else {
            V3::new(ZERO, ONE.neg(), ZERO)
        };
        (u,dist)
    }
}

const SWING_APEX: Fx = Fx::from_ratio(23, 50);
const SWING_LEAD: Fx = Fx::from_ratio(3, 50);
const SWING_SPAN: Fx = Fx::from_ratio(47, 50);

/// Smooth horizontal swing progression `s(q)` in `[0, 1]` with gentle initial
/// vertical-unweighting lead (`q <= 0.06`) and minimum-jerk quintic touchdown
/// (`s(0) = 0, s(1) = 1, s'(0) = 0, s'(1) = 0`) for zero touchdown scuffing.
#[inline]
fn swing_ease(q: Fx) -> Fx {
    if q <= ZERO {
        return ZERO;
    }
    if q >= ONE {
        return ONE;
    }
    let sm = q.mul(q).mul(Fx::from_int(3).sub(q.mul(Fx::from_int(2))));
    let q5 = if q <= SWING_LEAD {
        ZERO
    } else {
        let u = q.sub(SWING_LEAD).div(SWING_SPAN).min(ONE);
        let u3 = u.mul(u).mul(u);
        let poly = Fx::from_int(10).add(u.mul(u.mul(Fx::from_int(6)).sub(Fx::from_int(15))));
        u3.mul(poly)
    };
    sm.mul(Fx::from_ratio(1, 4))
        .add(q5.mul(Fx::from_ratio(3, 4)))
        .max(ZERO)
        .min(ONE)
}

/// Asymmetric early-lift vertical bell `b(q)` peaking at `Fx::ONE` at
/// `q = SWING_APEX` (`0.46`) with zero vertical slope at take-off and touchdown.
/// The clearance proof and the executed swing use the identical profile.
#[inline]
fn swing_arc(q: Fx) -> Fx {
    if q <= ZERO || q >= ONE {
        return ZERO;
    }
    if q == SWING_APEX {
        return ONE;
    }
    if q < SWING_APEX {
        let u = q.div(SWING_APEX).min(ONE);
        u.mul(u).mul(Fx::from_int(3).sub(u.mul(Fx::from_int(2))))
    } else {
        let u = q.sub(SWING_APEX).div(ONE.sub(SWING_APEX)).min(ONE);
        let om = ONE.sub(u);
        om.mul(om).mul(ONE.add(u.mul(Fx::from_int(2))))
    }
}

/// Ledge-safe `C^1` vertical swing envelope `y(q)` on `[0, 1]`.
///
/// Preserves exact endpoints (`y(0) = y0`, `y(1) = y1`) and zero endpoint
/// vertical velocity (`y'(0) = 0`, `y'(1) = 0`). When stepping up or down
/// across a step or causeway lip (`|y1 - y0| > 2`), smoothly reaches the
/// upper deck height `y0.max(y1)` by `q = 0.20` and holds above `y0.max(y1)`
/// through `q = 0.80` (covering the entire `[0.22, 0.78]` cruise window)
/// without double-counting step rise above the knee.
#[inline]
fn should_use_ledge(y0: Fx, y1: Fx, clearance: Fx, moving_recovery: bool) -> bool {
    let dy = y1.sub(y0);
    let dy_abs = dy.abs();
    if clearance <= ZERO || moving_recovery || dy_abs <= Fx::from_ratio(7, 4) {
        return false;
    }
    let credit = y0.sub(y1).max(ZERO).mul(Fx::from_ratio(1, 2));
    let eff_clr = clearance.sub(credit).max(ZERO);
    let q_a = Fx::from_ratio(22, 100);
    let q_b = Fx::from_ratio(78, 100);
    let chord_a = y0.add(dy.mul(swing_ease(q_a))).add(swing_arc(q_a).mul(eff_clr));
    let chord_b = y0.add(dy.mul(swing_ease(q_b))).add(swing_arc(q_b).mul(eff_clr));
    let high_y = y0.max(y1);
    let margin = Fx::from_ratio(1, 4);
    high_y.add(margin).sub(chord_a.min(chord_b)) > Fx::from_ratio(1, 8)
}

#[inline]
fn eval_swing_y_mode(
    y0: Fx,
    y1: Fx,
    clearance: Fx,
    moving_recovery: bool,
    ledge_mode: Option<bool>,
    q: Fx,
) -> Fx {
    if q <= ZERO {
        return y0;
    }
    if q >= ONE {
        return y1;
    }
    let eased = swing_ease(q);
    let bell = swing_arc(q);
    let credit = y0.sub(y1).max(ZERO).mul(Fx::from_ratio(1, 2));
    let dy = y1.sub(y0);
    let eff_clr = clearance.sub(credit).max(ZERO);
    let chord_y = y0.add(dy.mul(eased)).add(bell.mul(eff_clr));
    if clearance <= ZERO || moving_recovery {
        return chord_y;
    }
    let use_ledge = ledge_mode.unwrap_or_else(|| should_use_ledge(y0, y1, clearance, moving_recovery));
    if !use_ledge {
        return chord_y;
    }
    let q_lo = Fx::from_ratio(1, 5);
    let q_hi = Fx::from_ratio(4, 5);
    if y1 >= y0 {
        let rise = y1.sub(y0);
        let r_up = if q >= q_lo {
            ONE
        } else {
            let u = q.div(q_lo);
            u.mul(u).mul(Fx::from_int(3).sub(u.mul(Fx::from_int(2))))
        };
        let base_y = y0.add(rise.mul(r_up));
        let min_crown = clearance.mul(Fx::from_ratio(1, 4)).max(Fx::from_ratio(1, 4));
        let crown = clearance
            .sub(rise.mul(Fx::from_ratio(1, 2)))
            .max(min_crown)
            .min(clearance);
        base_y.add(bell.mul(crown))
    } else {
        let drop = y0.sub(y1);
        let r_dn = if q <= q_hi {
            ONE
        } else {
            let u = q.sub(q_hi).div(ONE.sub(q_hi));
            let om = ONE.sub(u);
            om.mul(om).mul(ONE.add(u.mul(Fx::from_int(2))))
        };
        let base_y = y1.add(drop.mul(r_dn));
        let min_crown = clearance
            .mul(Fx::from_ratio(1, 4))
            .min(Fx::from_int(4))
            .max(Fx::from_ratio(1, 4));
        let crown = clearance.sub(drop).max(min_crown).min(clearance);
        base_y.add(bell.mul(crown))
    }
}

/// The hull as a foot sees it on a tick.
pub struct Stance<'a> {
    /// The suspension carries load: flight keeps the legs where they were.
    pub grounded: bool,
    pub root: &'a Frame,
    /// Hull heading, binary angle.
    pub head: i32,
    /// Step phase, binary angle.
    pub phase: i32,
    /// Share of the lift a slow walk uses, `0..=1`.
    pub lift_scale: Fx,
    /// World displacement forecast. Normally accepted motion; a support wait
    /// retains the requested motion so landing opens the next body step.
    pub linear: V3,
    /// Yaw forecast for the step, binary angle.
    pub angular: i32,
    /// Phase advance this tick, as a fraction of the cycle.
    pub cycles: Fx,
    pub gait: &'a Gait,
    /// Terrain height under a world point.
    pub floor: &'a dyn Fn(Fx, Fx) -> Fx,
}

/// Bounded diagnostic reasons for proposals to change a world anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorReason { Reset, LaneFit, Reproject, SideGuard, LandingBlocked, LandingRejected, SupportRecovery,
    SupportReady, SupportChanged, SupportMoving, SupportRemoved, SupportRejected, SupportAlternative,
    /// A future landing target is bounded; neither endpoint is a planted anchor.
    GoalEnvelope,
    /// Scheduled gait-phase liftoff (`phase >= duty` or paired diagonal cohort).
    LiftPhase,
    /// Premature urgency liftoff triggered before gait phase (`lane` / `reach` / `heading`).
    LiftUrgent }

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Readiness { #[default] Pending, Ready, Rejected }
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum SupportReason { #[default] Unchecked, Supported, SourceChanged, PartialSole, Moving, Removed, Unsupported, Obstructed, Unreachable, Normal }
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct SupportEvidence {
    pub readiness:Readiness,
    pub reason:SupportReason,
    pub source:Option<nav::vehicle::support::SupportRef>,
    /// Ordered evidence includes every occupied probe, including mixed sources.
    pub signature:u64,
    pub supported_mask:u16,
    pub samples:u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnchorEvent {
    pub leg: usize,
    pub reason: AnchorReason,
    pub before: Option<Contact>,
    pub proposed: Contact,
    pub after: Option<Contact>,
    pub planted_before: bool,
    pub planted_after: bool,
}

/// Opt-in diagnostic snapshot of one `NeighborEye` slot in `NavHead` (`0` snapshot bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NeighborTrace {
    pub valid: bool,
    pub world_pos: [Fx; 2],
    pub world_vel: [Fx; 2],
    pub dx: i8,
    pub dz: i8,
    pub closing_vx: i8,
    pub cross_vz: i8,
}

/// Opt-in diagnostic snapshot of Level-2 `NavHead` (`3x5` terrain + `3x4` traffic).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavTrace {
    pub sampled: bool,
    pub evaluated: bool,
    pub active: bool,
    pub any_hazard: bool,
    pub floor_y: i32,
    pub nav_head: i32,
    pub raw_want: i32,
    pub steered_want: i32,
    pub steer_applied: bool,
    pub steer_yaw_delta: i32,
    pub speed_scale: Fx,
    pub veer_pref_bias: i32,
    pub turn_caution: Fx,
    pub dh_grid: [[i32; 5]; 3],
    pub probe_xz: [[[i32; 2]; 5]; 3],
    pub neighbors: [NeighborTrace; 3],
}

/// Opt-in diagnostic snapshot of Level-1 `MotorHead` and support-window trial selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotorTrace {
    pub support_window: bool,
    pub nominal_accepted: bool,
    pub evaluated: bool,
    pub first_refusal: Option<&'static str>,
    pub nom_cap: u16,
    pub actual_cap: u16,
    pub veer_cap: u16,
    pub trials_built: u8,
    pub trials_rejected: u16,
    pub selected_tag: i16,
    pub speed_share_pref: Fx,
    pub yaw_share_pref: Fx,
    pub veer_sign_pref: i32,
    pub hold_bias: Fx,
    pub proactive_speed_scale: Fx,
    pub rim_evals_used: u16,
    pub rim_evals_budget: u16,
}

/// Opt-in diagnostic snapshot of `FootholdHead` + `RimTable` candidate scoring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FootholdTrace {
    pub ml_active: bool,
    pub calls: u16,
    pub candidates_scored: u16,
    pub candidate_len: u8,
    pub candidate_pts: [V3; 8],
    pub chosen: Option<V3>,
    pub chosen_rank: u8,
    pub comparison: Option<FootholdComparison>,
    pub sole_too_wide: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootholdComparison {
    Same,
    Different { without_model: Option<V3> },
}

/// Opt-in diagnostic snapshot of `LimpHullHead` / damaged-leg posture compensation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LimpTrace {
    pub active: bool,
    pub healthy_legs: u8,
    pub damaged_legs: u8,
    pub speed_scale: Fx,
    pub sway_local_x: Fx,
    pub sway_local_z: Fx,
    pub preload_boost: Fx,
    pub lift_mult: Fx,
}

/// Combined per-tick locomotion controller diagnostic snapshot; never enters save/hash state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MlStepTrace {
    pub mode: modding::walking_ml::LocomotionMode,
    pub nav: NavTrace,
    pub motor: MotorTrace,
    pub foothold: FootholdTrace,
    pub limp: LimpTrace,
}

/// Opt-in diagnostic scratch. It never enters a foot's saved/hashed state.
/// A full buffer drops events instead of allocating an unbounded transcript.
#[derive(Clone, Debug, Default)]
pub struct AnchorTrace {
    pub leg: usize,
    events: Vec<AnchorEvent>,
    pub dropped: u32,
    pub lift_phase_count: u32,
    pub lift_urgent_count: u32,
    pub window_rejected: u32,
    pub window_limited: u32,
    pub window_unready: u32,
    pub window_reason:Option<&'static str>,
    /// Last requested motor input, observation only; absent for passive feet.
    pub motor_command:Option<(Fx,i32,Option<Fx>)>,
    /// Initial terrain/collision admission, captured only when tracing.
    pub motor_terrain:Option<[i64;9]>,
    /// First requested transition; alternatives do not erase its refusal.
    pub transition:Option<nav::vehicle::transition::TransitionProof>,
    /// Requested/support/executed cadence, root admission and contact alternative.
    pub motor_step:Option<[i64;5]>,
    /// Per-tick ML & locomotion decision trace, populated only when tracing is enabled.
    pub ml: MlStepTrace,
    pub(crate) compare_footholds: bool,
}
impl AnchorTrace {
    pub const LIMIT: usize = 32;
    pub fn events(&self) -> &[AnchorEvent] { &self.events }
    pub fn clear(&mut self) { self.events.clear(); self.dropped=0;self.lift_phase_count=0;self.lift_urgent_count=0;self.window_rejected=0;self.window_limited=0;self.window_unready=0;self.window_reason=None;self.motor_command=None;self.motor_terrain=None;self.motor_step=None;self.transition=None;self.ml=MlStepTrace::default(); }
    pub(crate) fn window(&mut self,rejected:u32,limited:bool,unready:bool) {
        self.window_rejected=self.window_rejected.saturating_add(rejected);
        self.window_limited=self.window_limited.saturating_add(u32::from(limited));self.window_unready=self.window_unready.saturating_add(u32::from(unready));
    }
    pub(crate) fn merge_foothold(&mut self, fh: FootholdTrace) {
        if fh.calls == 0 {
            return;
        }
        self.ml.foothold.ml_active |= fh.ml_active;
        self.ml.foothold.calls = self.ml.foothold.calls.saturating_add(fh.calls);
        self.ml.foothold.candidates_scored = self
            .ml
            .foothold
            .candidates_scored
            .saturating_add(fh.candidates_scored);
        if fh.chosen.is_some() || self.ml.foothold.candidate_len == 0 {
            self.ml.foothold.candidate_len = fh.candidate_len;
            self.ml.foothold.candidate_pts = fh.candidate_pts;
            self.ml.foothold.chosen = fh.chosen;
            self.ml.foothold.chosen_rank = fh.chosen_rank;
            self.ml.foothold.comparison = fh.comparison;
            self.ml.foothold.sole_too_wide = fh.sole_too_wide;
        }
    }
    pub(crate) fn append(&mut self,other:Self) {
        self.dropped=self.dropped.saturating_add(other.dropped);
        self.lift_phase_count=self.lift_phase_count.saturating_add(other.lift_phase_count);
        self.lift_urgent_count=self.lift_urgent_count.saturating_add(other.lift_urgent_count);
        self.merge_foothold(other.ml.foothold);
        for e in other.events {
            self.leg=e.leg;
            self.record(e.reason,e.before,e.proposed,e.after,e.planted_before,e.planted_after);
        }
    }

    pub(crate) fn record(&mut self, reason: AnchorReason, before: Option<Contact>, proposed: Contact,
        after: Option<Contact>, planted_before: bool, planted_after: bool) {
        if self.events.len() < Self::LIMIT {
            self.events.push(AnchorEvent {leg:self.leg,reason,before,proposed,after,planted_before,planted_after});
        } else {self.dropped=self.dropped.saturating_add(1);}
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Foot {
    /// Where the ankle is after the last step; `None` before the first.
    pub contact: Option<Contact>,
    pub support:SupportEvidence,
    anchor: Option<Contact>,
    from: Contact,
    goal: Contact,
    /// Last geometrically/source-checked placement, not a Ready vote. Saved so
    /// restore observes exactly the same target-change events during recovery.
    placement_checked:Option<Contact>,
    /// Nonzero only for a failed placement, keyed by its forecast frame.
    placement_frame:u64,
    base: V3,
    swing: bool,
    clearance: Fx,
    progress: Fx,
    /// Fastest driven cadence in this swing. Braking the hull cannot strand
    /// an already raised foot; a new swing starts from the new drive pace.
    cadence: Fx,
    /// Saved mid-swing retarget pivot `(p0, q0)` for C^0-continuous arc continuation.
    pivot: Option<(V3, Fx)>,
    /// Ledge clearance envelope mode latched once at liftoff (`None` only in raw struct tests).
    ledge_mode: Option<bool>,
    /// Consecutive grounded stance ticks since last touchdown (capped at `u16::MAX`).
    pub(crate) stance_age: u16,
    /// Hull-local ankle, heading offset and normal while airborne.
    local: Option<(V3, i32, V3)>,
}

const ALT_BUCKETS: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
struct AltKey {
    lane_head: i32,
    scale: Fx,
    head: i32,
    pos: V3,
    sign_neg: bool,
}

#[derive(Clone, Default)]
struct AltOffsetCache {
    fitted: Option<(Contact, Fx)>,
    fitted_cnt: Option<Option<usize>>,
    flat_cnt: Option<Option<usize>>,
    pass1_built: bool,
    pass1_exhausted: bool,
    pass1: Vec<(V3, Option<Fx>, Option<bool>)>,
}

#[derive(Clone)]
struct AltEntry {
    key: AltKey,
    geometry: Option<(Sole, i32)>,
    offsets: [AltOffsetCache; 7],
}

struct AltTable {
    slots: [[u16; 2]; ALT_BUCKETS],
    next_way: [u64; ALT_BUCKETS / 64],
    entries: Vec<AltEntry>,
}

const RIM_BUCKETS: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
struct RimKey {
    sole_sig: u64,
    scale: Fx,
    foot_head: i32,
    pos_x_q: i64,
    pos_z_q: i64,
    root_x_q: i64,
    root_y_q: i64,
    root_z_q: i64,
    up_x_q: i16,
    up_z_q: i16,
    hip_x_q: i32,
    hip_z_q: i32,
    sign_neg: bool,
    prog_q2: u8,
}

#[derive(Clone, Copy)]
struct RimEntry {
    key: RimKey,
    fine_pos_x: i64,
    fine_pos_z: i64,
    fine_root_x: i64,
    fine_root_y: i64,
    fine_root_z: i64,
    result: Option<Contact>,
}

struct RimTable {
    slots: [[u16; 2]; RIM_BUCKETS],
    next_way: [u64; RIM_BUCKETS / 64],
    entries: Vec<RimEntry>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RimProbeKey {
    sole_sig: u64,
    foot_head: i32,
    at_x: Fx,
    at_z: Fx,
}

#[derive(Clone, Copy)]
struct RimProbeEntry {
    key: RimProbeKey,
    fitted: Contact,
    flat_y: Fx,
    fitted_cnt: Option<Option<usize>>,
    flat_cnt: Option<Option<usize>>,
}

struct RimProbeTable {
    slots: [[u16; 2]; RIM_BUCKETS],
    next_way: [u64; RIM_BUCKETS / 64],
    entries: Vec<RimProbeEntry>,
}

/// Phase-local memoization of terrain-only `ready_alternative` and `rim_alternative`
/// candidates within one immutable motor selection. Compact slot directories avoid
/// allocating unused buckets on every walker tick while sharing expensive 3D sole
/// raycasts across all `support_window` and `braking_support_window` steps.
pub(crate) struct AlternativeMemo {
    table: std::cell::OnceCell<std::cell::RefCell<AltTable>>,
    rim: std::cell::OnceCell<std::cell::RefCell<RimTable>>,
    rim_probes: std::cell::OnceCell<std::cell::RefCell<RimProbeTable>>,
    ml_override: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
    rim_evals: std::cell::Cell<u16>,
    max_rim_evals: u16,
    pub(crate) direct_pilot: bool,
    pub(crate) trace_footholds: bool,
    compare_footholds: bool,
    foothold_trace: std::cell::RefCell<FootholdTrace>,
}

impl Default for AlternativeMemo {
    fn default() -> Self {
        Self {
            table: std::cell::OnceCell::new(),
            rim: std::cell::OnceCell::new(),
            rim_probes: std::cell::OnceCell::new(),
            ml_override: None,
            rim_evals: std::cell::Cell::new(0),
            max_rim_evals: u16::MAX,
            direct_pilot: false,
            trace_footholds: false,
            compare_footholds: false,
            foothold_trace: std::cell::RefCell::new(FootholdTrace::default()),
        }
    }
}

impl AlternativeMemo {
    pub(crate) fn with_ml_and_pilot(
        ml_override: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
        direct_pilot: bool,
    ) -> Self {
        Self {
            ml_override,
            direct_pilot,
            ..Self::default()
        }
    }

    pub(crate) fn with_ml_budget_and_pilot(
        ml_override: Option<std::sync::Arc<modding::walking_ml::Tuning>>,
        max_rim_evals: u16,
        direct_pilot: bool,
    ) -> Self {
        Self {
            ml_override,
            max_rim_evals,
            direct_pilot,
            ..Self::default()
        }
    }

    pub(crate) fn with_foothold_tracing(mut self, trace: Option<&AnchorTrace>) -> Self {
        self.trace_footholds = trace.is_some();
        self.compare_footholds = trace.is_some_and(|trace| trace.compare_footholds);
        self
    }

    pub(crate) fn rim_evals_used(&self) -> u16 {
        self.rim_evals.get()
    }

    pub(crate) fn take_foothold_trace(&self) -> FootholdTrace {
        *self.foothold_trace.borrow()
    }

    pub(crate) fn active_ml(&self) -> &modding::walking_ml::Tuning {
        match self.ml_override.as_deref() {
            Some(ml) => ml,
            None => crate::blast::motion::stock_walking_ml(),
        }
    }
    fn hash_key(k: &AltKey) -> usize {
        use nav::vehicle::support::mix;
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for v in [k.scale, k.pos.x, k.pos.y, k.pos.z] {
            h = mix(h, v.raw() as u64);
        }
        h = mix(mix(h, k.lane_head as u32 as u64), k.head as u32 as u64);
        h = mix(h, u64::from(k.sign_neg));
        (h as usize) & (ALT_BUCKETS - 1)
    }
    fn hash_rim_key(k: &RimKey) -> usize {
        use nav::vehicle::support::mix;
        let mut h = k.sole_sig;
        h = mix(h, k.scale.raw() as u64);
        h = mix(h, k.foot_head as u32 as u64);
        for v in [k.pos_x_q, k.pos_z_q, k.root_x_q, k.root_y_q, k.root_z_q] {
            h = mix(h, v as u64);
        }
        h = mix(h, ((k.hip_x_q as u32 as u64) << 32) | (k.hip_z_q as u32 as u64));
        h = mix(
            h,
            ((k.up_x_q as u16 as u64) << 24)
                | ((k.up_z_q as u16 as u64) << 8)
                | ((k.prog_q2 as u64) << 1)
                | u64::from(k.sign_neg),
        );
        (h as usize) & (RIM_BUCKETS - 1)
    }
    fn hash_rim_probe_key(k: &RimProbeKey) -> usize {
        use nav::vehicle::support::mix;
        let mut h = k.sole_sig;
        h = mix(h, k.foot_head as u32 as u64);
        h = mix(mix(h, k.at_x.raw() as u64), k.at_z.raw() as u64);
        (h as usize) & (RIM_BUCKETS - 1)
    }
    fn rim_sole_sig(rig: &LegRig, profile: modding::walking_terrain::Capability) -> u64 {
        use nav::vehicle::support::mix;
        let mut h = rig.sole.sole_sig();
        h = mix(h, rig.lane.head as u32 as u64);
        h = mix(h, profile.sole_ready_pct as u64);
        h = mix(h, profile.sole_gap_mm as u32 as u64);
        mix(h, profile.min_up_pct as u32 as u64)
    }
}

impl Foot {
    pub fn ready(&self)->bool {self.planted() && self.support.readiness==Readiness::Ready}

    /// Called on landing or a local source/terrain event, never as an army-wide
    /// voxel scan. Touching is geometric; Ready is a separate weight admission.
    pub(crate) fn assess_support(&mut self,rig:&LegRig,root:&Frame,head:i32,
        surface:&dyn nav::vehicle::support::Surface,floor:&dyn Fn(Fx,Fx)->Fx,
        profile:modding::walking_terrain::Capability,lift:Fx,revalidate:bool,trace:Option<&mut AnchorTrace>) {
        self.assess_support_memo(rig,root,head,surface,floor,profile,lift,revalidate,None,trace)
    }

    pub(crate) fn assess_support_memo(&mut self,rig:&LegRig,root:&Frame,head:i32,
        surface:&dyn nav::vehicle::support::Surface,floor:&dyn Fn(Fx,Fx)->Fx,
        profile:modding::walking_terrain::Capability,lift:Fx,revalidate:bool,
        alt_memo:Option<&AlternativeMemo>,mut trace:Option<&mut AnchorTrace>) {
        use nav::vehicle::support::{mix,Validity};
        if !self.planted() {return;}
        let Some(contact)=self.contact else {return;};
        let before=self.support;
        let mut reason=SupportReason::Supported;
        if revalidate {
            if let Some(source)=before.source {
                reason=match surface.validity(source) {
                    Validity::Moving=>SupportReason::Moving,Validity::Removed=>SupportReason::Removed,
                    Validity::Unsupported=>SupportReason::Unsupported,Validity::Supported=>reason,
                };
            }
        }
        let mut next=SupportEvidence {readiness:Readiness::Ready,reason,..Default::default()};
        let axes=contact.axes();let tolerance=Fx::from_ratio(profile.sole_gap_mm,i32::from(voxel::unit::WORLD_MM));
        let mut signature=0xcbf29ce484222325;
        let mut max_supported_y=Fx::MIN;
        let mut step_unclimbable=false;
        if matches!(reason,SupportReason::Supported) {
            let mut any_obstructed = false;
            let mut hard_obstructed = false;
            for (i,p) in rig.sole.probes().iter().enumerate() {
                let at=contact.pos.add(axes[0].scale(p.x)).add(axes[1].scale(p.y)).add(axes[2].scale(p.z));
                let sample=surface.sample(at.x,at.y,at.z);next.samples+=1;
                for v in [u64::from(sample.source.kind),sample.source.id,sample.source.content,sample.source.pose] {signature=mix(signature,v);}
                if sample.validity==Validity::Moving {reason=SupportReason::Moving;}
                let gap=at.y.sub(sample.height);
                if gap<tolerance.neg() {
                    any_obstructed = true;
                    if sample.validity == Validity::Supported
                        && (sample.source.kind == 0
                            || before.source.is_none_or(|b| b.kind == 0 || b.id == sample.source.id))
                    {
                        hard_obstructed = true;
                    }
                }
                if sample.validity==Validity::Supported && gap.abs()<=tolerance {
                    next.supported_mask|=1<<i;
                    max_supported_y=max_supported_y.max(sample.height);
                    if next.source.is_none() {next.source=Some(sample.source);}
                }
            }
            let required_pct = if revalidate && before.readiness == Readiness::Ready {
                (profile.sole_ready_pct * 2 / 3).max(1)
            } else {
                profile.sole_ready_pct
            };
            let enough_sole = next.samples > 0
                && next.supported_mask.count_ones() * 100
                    >= u32::from(next.samples) * required_pct as u32;
            if reason == SupportReason::Supported
                && (hard_obstructed
                    || (any_obstructed
                        && (!revalidate || before.readiness != Readiness::Ready || !enough_sole)))
            {
                reason = SupportReason::Obstructed;
            }
            if contact.normal.y<Fx::from_ratio(profile.min_up_pct,100) && reason==SupportReason::Supported {reason=SupportReason::Normal;}
            if !revalidate && reason==SupportReason::Supported {
                if !rig.contact_reachable(to_local(root,contact.pos)) {
                    reason=SupportReason::Unreachable;
                } else if next.supported_mask!=0 && !rig.step_climbable_to(root,contact.pos,max_supported_y,floor,profile) {
                    reason=SupportReason::Unreachable;
                    step_unclimbable=true;
                }
            }
            if reason==SupportReason::Supported && !enough_sole {
                reason=if next.supported_mask==0 {SupportReason::Unsupported}else{SupportReason::PartialSole};
            }
        } else {
            next.source=before.source;next.samples=before.samples;
        }
        next.signature=mix(signature,u64::from(next.supported_mask));
        if reason==SupportReason::Supported && before.source.is_some() && (before.source!=next.source || before.signature!=next.signature) {
            reason=SupportReason::SourceChanged;
        } else if reason==SupportReason::Supported && before.readiness==Readiness::Ready && before.reason==SupportReason::SourceChanged {
            reason=SupportReason::SourceChanged;
        }
        next.reason=reason;
        let accepted=matches!(reason,SupportReason::Supported|SupportReason::SourceChanged);
        if !accepted {
            next.readiness=Readiness::Rejected;
            let neutral=if step_unclimbable {
                rig.retracted_neutral(root,head.wrapping_add(rig.lane.head),floor,profile)
            } else {
                rig.sole.contact(to_world(root,rig.lane_target(rig.ankle)),head.wrapping_add(rig.lane.head),floor)
            };
            let is_distinct = |c: Contact| {
                c.pos.sub(contact.pos).len_sq()
                    > Fx::from_ratio(1, 16).mul(Fx::from_ratio(1, 16))
                    || c.normal.sub(contact.normal).len_sq() > MILLI.mul(MILLI)
            };
            let trailing_revalidate = revalidate
                && rig.lane.min[0] == Fx::MIN
                && rig.lane.max[0] == Fx::MAX
                && to_local(root, contact.pos).x < rig.ankle.x.sub(rig.sole.width().max(ONE));
            let search_origin = if trailing_revalidate { neutral } else { contact };
            let alternative=if step_unclimbable || matches!(reason,SupportReason::Moving|SupportReason::PartialSole|SupportReason::Unsupported|SupportReason::Obstructed|SupportReason::Normal) {
                trailing_revalidate
                    .then_some(neutral)
                    .filter(|&c| {
                        is_distinct(c)
                            && rig.contact_reachable(to_local(root, c.pos))
                            && rig.step_sole_climbable(root, c, floor, profile)
                            && Self::ready_at(rig, c, surface, profile)
                    })
                    .or_else(|| {
                        self.ready_alternative_memo(rig,root,head,search_origin,surface,floor,profile,alt_memo)
                            .filter(|&c| is_distinct(c) && rig.step_sole_climbable(root,c,floor,profile))
                    })
                    .or_else(|| {
                        self.rim_alternative_memo(rig,root,head,search_origin,surface,floor,profile,alt_memo)
                            .filter(|&c| is_distinct(c) && rig.step_sole_climbable(root,c,floor,profile))
                    })
            }else{None};
            self.recover_to(alternative.unwrap_or(neutral));
            if let Some(goal)=alternative {
                self.cadence = self.cadence.max(Fx::from_ratio(1, 20));
                self.placement_checked=Some(goal);
                self.placement_frame=0;
                self.clearance=rig.sole_clearance_checked(root,self.from,goal,lift,floor,Some(profile));
                if let Some(t)=trace.as_deref_mut(){t.record(AnchorReason::SupportAlternative,Some(contact),goal,self.contact,false,false);}
            }
        }
        self.support=next;
        if before!=next {if let Some(t)=trace.as_deref_mut() {
            let reason=match reason {SupportReason::Moving=>AnchorReason::SupportMoving,SupportReason::Removed=>AnchorReason::SupportRemoved,
                SupportReason::SourceChanged=>AnchorReason::SupportChanged,_ if accepted=>AnchorReason::SupportReady,_=>AnchorReason::SupportRejected};
            t.record(reason,Some(contact),contact,self.contact,true,self.planted());
        }}
    }

    /// Rejecting a tiny contact must not retry the same bad placement forever.
    /// Bounded geometry-derived candidates stay in this leg's lane; the
    /// current/from contact never moves. Ready is earned only at real touchdown.
    #[cfg(test)]
    fn ready_alternative(&self,rig:&LegRig,root:&Frame,head:i32,contact:Contact,
        surface:&dyn nav::vehicle::support::Surface,floor:&dyn Fn(Fx,Fx)->Fx,
        profile:modding::walking_terrain::Capability)->Option<Contact> {
        self.ready_alternative_memo(rig,root,head,contact,surface,floor,profile,None)
    }

    fn ready_alternative_memo(&self,rig:&LegRig,root:&Frame,head:i32,contact:Contact,
        surface:&dyn nav::vehicle::support::Surface,floor:&dyn Fn(Fx,Fx)->Fx,
        profile:modding::walking_terrain::Capability,alt_memo:Option<&AlternativeMemo>)->Option<Contact> {
        let forward=V3::new(angle::cos(head),ZERO,angle::sin(head));
        let sign_neg=self.goal.pos.sub(self.from.pos).dot(forward)<ZERO;
        let key=AltKey{lane_head:rig.lane.head,scale:root.scale,head,pos:contact.pos,sign_neg};
        let eval=|entry:&mut AltEntry| Self::eval_ready_alternative(entry,rig,root,head,contact,sign_neg,surface,floor,profile);
        if let Some(memo)=alt_memo {
            let bucket=AlternativeMemo::hash_key(&key);
            let cell=memo.table.get_or_init(|| {
                std::cell::RefCell::new(AltTable {
                    slots: [[u16::MAX; 2]; ALT_BUCKETS],
                    next_way: [0; ALT_BUCKETS / 64],
                    entries: Vec::with_capacity(16),
                })
            });
            let mut table=cell.borrow_mut();
            for way in 0..2 {
                let idx=table.slots[bucket][way];
                if idx!=u16::MAX {
                    let e=&table.entries[idx as usize];
                    if e.key==key
                        && e.geometry.as_ref().is_some_and(|(sole,lane_head)|sole==&rig.sole && *lane_head==rig.lane.head)
                    {
                        return eval(&mut table.entries[idx as usize]);
                    }
                }
            }
            let way=if table.slots[bucket][0]==u16::MAX {0} else if table.slots[bucket][1]==u16::MAX {1} else {
                let word=&mut table.next_way[bucket>>6];
                let bit=bucket&63;
                let w=((*word>>bit)&1) as usize;
                *word^=1u64<<bit;
                w
            };
            let new_entry=AltEntry{
                key,
                geometry:Some((rig.sole.clone(),rig.lane.head)),
                offsets:std::array::from_fn(|_|AltOffsetCache::default()),
            };
            let idx=if table.slots[bucket][way]!=u16::MAX {
                let idx=table.slots[bucket][way];
                table.entries[idx as usize]=new_entry;
                idx
            } else {
                let idx=table.entries.len() as u16;
                table.entries.push(new_entry);
                table.slots[bucket][way]=idx;
                idx
            };
            eval(&mut table.entries[idx as usize])
        } else {
            let mut local_entry=AltEntry{key,geometry:None,offsets:std::array::from_fn(|_|AltOffsetCache::default())};
            eval(&mut local_entry)
        }
    }

    #[cfg(test)]
    fn legacy20_ready_alternative(entry:&mut Legacy20Entry,rig:&LegRig,root:&Frame,head:i32,contact:Contact,
        sign_neg:bool,surface:&dyn nav::vehicle::support::Surface,floor:&dyn Fn(Fx,Fx)->Fx,
        profile:modding::walking_terrain::Capability)->Option<Contact> {
        let low=rig.sole.probes.iter().map(|p|p.x).min().unwrap_or(ZERO);
        let high=rig.sole.probes.iter().map(|p|p.x).max().unwrap_or(ZERO);
        let span=high.sub(low).max(ONE.div(root.scale));
        let forward=V3::new(angle::cos(head),ZERO,angle::sin(head));
        let across=V3::new(angle::sin(head).neg(),ZERO,angle::cos(head));
        let sign=if sign_neg {ONE.neg()}else{ONE};
        let far=rig.l1.add(rig.l2).mul(Fx::from_ratio(profile.stance_reach_pct,100));
        let min_up=Fx::from_ratio(profile.min_up_pct,100);
        // A least-squares slope over scattered stones can leave only one toe
        // touching. Try the horizontal supporting plane at the same location
        // before moving the requested placement within its own lane.
        let short=rig.sole.width().max(ONE.div(root.scale)).mul(Fx::from_ratio(1,3));
        let offsets=[V3::ZERO,forward.scale(span.mul(Fx::from_ratio(1,4)).mul(sign)),
            forward.scale(span.mul(Fx::from_ratio(1,4)).mul(sign.neg())),
            across.scale(short),across.scale(short.neg()),
            forward.scale(span.mul(Fx::from_ratio(2,3)).mul(sign)),
            forward.scale(span.mul(Fx::from_ratio(2,3)).mul(sign.neg()))];
        // Prefer a nearby ordinary placement to a steep three-point plane on
        // a pebble. Keep both passes finite and deterministic.
        for planes_only in [false,true] {
            let mut best:Option<(usize,Fx,Contact)>=None;
            for (idx,&offset) in offsets.iter().enumerate() {
                let cost=offset.len_sq();
                // A fully supported earlier candidate cannot lose to the same or
                // greater offset cost. Preserve the original first-wins tie rule;
                // partial soles still require the remaining complete candidates.
                if best.as_ref().is_some_and(|(count,old,_)|*count==rig.sole.probes.len() && cost>=*old) {continue;}
                let at=contact.pos.add(offset);
                let slot=&mut entry.offsets[idx];
                let fitted=*slot.fitted.get_or_insert_with(||rig.sole.legacy20_contact(at,head.wrapping_add(rig.lane.head),floor));
                if !planes_only {
                    let flat=*slot.flat.get_or_insert_with(|| if fitted.normal==V3::UP {fitted} else {
                        Contact{pos:V3::new(at.x,rig.sole.legacy20_height(at,fitted.head,V3::UP,floor),at.z),normal:V3::UP,..fitted}
                    });
                    for (pass_flat,goal) in [(false,fitted),(true,flat)] {
                        if pass_flat && fitted.normal==V3::UP {continue;}
                        if best.as_ref().is_some_and(|(count,old,_)|*count==rig.sole.probes.len() && cost>=*old) {continue;}
                        let local=to_local(root,goal.pos);
                        if !rig.contact_reachable(local) || local.sub(rig.hip).len_sq()>far.mul(far)
                            || rig.lane_target(local).sub(local).len_sq()>MILLI.mul(MILLI)
                            || goal.normal.y<min_up {continue;}
                        let cnt_slot=if pass_flat {&mut slot.flat_cnt} else {&mut slot.fitted_cnt};
                        let count=*cnt_slot.get_or_insert_with(||Self::support_count(rig,goal,surface,profile));
                        if let Some(count)=count {
                            if best.as_ref().is_none_or(|(old,d,_)|count>*old || count==*old && cost<*d) {best=Some((count,cost,goal));}
                        }
                    }
                    continue;
                }
                // A rigid sole on scattered stones rests on a supporting plane,
                // rather than the least-squares average through those stones.
                // Enumerate only the <=84 triples of the nine occupied probes.
                if !slot.pass1_built {
                    let probes=rig.sole.probes();let mut points=[V3::ZERO;9];
                    for (i,p) in probes.iter().enumerate() {
                        let world=at.add(turned(*p,fitted.head));
                        points[i]=V3::new(p.x,floor(world.x,world.z).sub(p.y),p.z);
                    }
                    if probes.len()>=3 && points[1..probes.len()].iter().any(|q|q.y!=points[0].y) {
                        let mut normals=[V3::UP;86];normals[0]=fitted.normal;let mut used=2;
                        for i in 0..probes.len() {for j in i+1..probes.len() {for k in j+1..probes.len() {
                            let mut normal=points[j].sub(points[i]).cross(points[k].sub(points[i]));
                            if normal.y<ZERO {normal=normal.scale(ONE.neg());}
                            if normal.y<=MILLI {continue;}
                            normal=unit_or(normal,V3::UP);
                            if normal.y<min_up {continue;}
                            if normals[..used].contains(&normal) {continue;}
                            normals[used]=normal;used+=1;
                            let goal=Contact {pos:V3::new(at.x,rig.sole.legacy20_height(at,fitted.head,normal,floor),at.z),normal,..fitted};
                            slot.pass1.push((goal,None));
                        }}}
                    }
                    slot.pass1_built=true;
                }
                for (goal,ready_slot) in &mut slot.pass1 {
                    let local=to_local(root,goal.pos);
                    if rig.contact_reachable(local) && local.sub(rig.hip).len_sq()<=far.mul(far)
                        && rig.lane_target(local).sub(local).len_sq()<=MILLI.mul(MILLI) {
                        let ready=*ready_slot.get_or_insert_with(||Self::ready_at(rig,*goal,surface,profile));
                        if ready {return Some(*goal);}
                    }
                }
            }
            if let Some((_,_,goal))=best {return Some(goal);}
        }
        None
    }

    fn eval_ready_alternative(entry:&mut AltEntry,rig:&LegRig,root:&Frame,head:i32,contact:Contact,
        sign_neg:bool,surface:&dyn nav::vehicle::support::Surface,floor:&dyn Fn(Fx,Fx)->Fx,
        profile:modding::walking_terrain::Capability)->Option<Contact> {
        let low=rig.sole.min_x();
        let high=rig.sole.max_x();
        let span=high.sub(low).max(ONE.div(root.scale));
        let (ch,sh)=(angle::cos(head),angle::sin(head));
        let forward=V3::new(ch,ZERO,sh);
        let across=V3::new(sh.neg(),ZERO,ch);
        let sign=if sign_neg {ONE.neg()}else{ONE};
        let far=rig.l1.add(rig.l2).mul(Fx::from_ratio(profile.stance_reach_pct,100));
        let far_sq=far.mul(far);
        let link_far=rig.l1.add(rig.l2).mul(Fx::from_ratio(999,1000));
        let link_far_sq=link_far.mul(link_far);
        let milli_sq=MILLI.mul(MILLI);
        let level_root=root.x.y==ZERO && root.z.y==ZERO;
        let world_hip=to_world(root,rig.hip);
        let world_reach_bound=far.min(link_far).add(Fx::from_ratio(1,100));
        let world_reach_bound_sq=world_reach_bound.mul(world_reach_bound);
        let xz_feasible=|at:V3|->bool {
            if level_root {
                let dx=at.x.sub(root.base.x);
                let dz=at.z.sub(root.base.z);
                let lx=dx.mul(root.x.x).add(dz.mul(root.x.z));
                let lz=dx.mul(root.z.x).add(dz.mul(root.z.z));
                let cx=lx.max(rig.lane.min[0]).min(rig.lane.max[0]);
                let cz=lz.max(rig.lane.min[1]).min(rig.lane.max[1]);
                let ex=cx.sub(lx);let ez=cz.sub(lz);
                if ex.mul(ex).add(ez.mul(ez))>milli_sq {return false;}
                let hx=lx.sub(rig.hip.x);let hz=lz.sub(rig.hip.z);
                let h_sq=hx.mul(hx).add(hz.mul(hz));
                h_sq<=far_sq && h_sq<=link_far_sq
            } else {
                let wx=at.x.sub(world_hip.x);
                let wz=at.z.sub(world_hip.z);
                wx.mul(wx).add(wz.mul(wz))<=world_reach_bound_sq
            }
        };
        let min_up=Fx::from_ratio(profile.min_up_pct,100);
        let short=rig.sole.width().max(ONE.div(root.scale)).mul(Fx::from_ratio(1,3));
        let offsets=[V3::ZERO,forward.scale(span.mul(Fx::from_ratio(1,4)).mul(sign)),
            forward.scale(span.mul(Fx::from_ratio(1,4)).mul(sign.neg())),
            across.scale(short),across.scale(short.neg()),
            forward.scale(span.mul(Fx::from_ratio(2,3)).mul(sign)),
            forward.scale(span.mul(Fx::from_ratio(2,3)).mul(sign.neg()))];
        for planes_only in [false,true] {
            let mut best:Option<(usize,Fx,Contact)>=None;
            for (idx,&offset) in offsets.iter().enumerate() {
                let cost=offset.len_sq();
                if best.as_ref().is_some_and(|(count,old,_)|*count==rig.sole.probes.len() && cost>=*old) {continue;}
                let at=contact.pos.add(offset);
                if !xz_feasible(at) {continue;}
                let slot=&mut entry.offsets[idx];
                if planes_only && slot.pass1_exhausted {continue;}
                let (fitted,flat_y)=*slot.fitted.get_or_insert_with(||
                    rig.sole.contact_with_flat(at,head.wrapping_add(rig.lane.head),floor));
                if !planes_only {
                    let flat=if fitted.normal==V3::UP {fitted} else {
                        Contact{pos:V3::new(at.x,flat_y,at.z),normal:V3::UP,..fitted}
                    };
                    for (pass_flat,goal) in [(false,fitted),(true,flat)] {
                        if pass_flat && fitted.normal==V3::UP {continue;}
                        if best.as_ref().is_some_and(|(count,old,_)|*count==rig.sole.probes.len() && cost>=*old) {continue;}
                        let cnt_slot=if pass_flat {&mut slot.flat_cnt} else {&mut slot.fitted_cnt};
                        if *cnt_slot==Some(None) || goal.normal.y<min_up {continue;}
                        let local=to_local(root,goal.pos);
                        if !rig.contact_reachable(local) || local.sub(rig.hip).len_sq()>far_sq
                            || rig.lane_target(local).sub(local).len_sq()>milli_sq
                            || !rig.step_climbable(root,goal,floor,profile) {continue;}
                        let count=*cnt_slot.get_or_insert_with(||Self::support_count(rig,goal,surface,profile));
                        if let Some(count)=count {
                            if best.as_ref().is_none_or(|(old,d,_)|count>*old || count==*old && cost<*d) {best=Some((count,cost,goal));}
                        }
                    }
                    continue;
                }
                if !slot.pass1_built {
                    let probes=rig.sole.probes();let mut points=[V3::ZERO;9];
                    let (fc,fs)=if fitted.head==0 {(ONE,ZERO)} else {(angle::cos(fitted.head),angle::sin(fitted.head))};
                    for (i,p) in probes.iter().enumerate() {
                        let world=at.add(turned_cs(*p,fitted.head,fc,fs));
                        points[i]=V3::new(p.x,floor(world.x,world.z).sub(p.y),p.z);
                    }
                    if probes.len()>=3 && points[1..probes.len()].iter().any(|q|q.y!=points[0].y) {
                        let mut normals=[V3::UP;86];normals[0]=fitted.normal;let mut used=2;
                        for i in 0..probes.len() {for j in i+1..probes.len() {for k in j+1..probes.len() {
                            let mut normal=points[j].sub(points[i]).cross(points[k].sub(points[i]));
                            if normal.y<ZERO {normal=normal.scale(ONE.neg());}
                            if normal.y<=MILLI {continue;}
                            normal=unit_or(normal,V3::UP);
                            if normal.y<min_up {continue;}
                            if normals[..used].contains(&normal) {continue;}
                            normals[used]=normal;used+=1;
                            slot.pass1.push((normal,None,None));
                        }}}
                    }
                    slot.pass1_built=true;
                    if slot.pass1.is_empty() {
                        slot.pass1_exhausted=true;
                        continue;
                    }
                }
                let mut all_rejected=true;
                for (normal,y_slot,ready_slot) in &mut slot.pass1 {
                    if *ready_slot==Some(false) {continue;}
                    let y=*y_slot.get_or_insert_with(||rig.sole.height(at,fitted.head,*normal,floor));
                    let goal=Contact{pos:V3::new(at.x,y,at.z),normal:*normal,..fitted};
                    let local=to_local(root,goal.pos);
                    if rig.contact_reachable(local) && local.sub(rig.hip).len_sq()<=far_sq
                        && rig.lane_target(local).sub(local).len_sq()<=milli_sq
                        && rig.step_climbable(root,goal,floor,profile) {
                        let ready=*ready_slot.get_or_insert_with(||Self::ready_at(rig,goal,surface,profile));
                        if ready {return Some(goal);}
                    } else {
                        all_rejected=false;
                    }
                }
                if all_rejected {slot.pass1_exhausted=true;}
            }
            if let Some((_,_,goal))=best {return Some(goal);}
        }
        None
    }

    pub(crate) fn ready_at(rig:&LegRig,goal:Contact,surface:&dyn nav::vehicle::support::Surface,
        profile:modding::walking_terrain::Capability)->bool {
        Self::support_count(rig,goal,surface,profile).is_some()
    }
    fn support_count(rig:&LegRig,goal:Contact,surface:&dyn nav::vehicle::support::Surface,
        profile:modding::walking_terrain::Capability)->Option<usize> {
        use nav::vehicle::support::Validity;
        if goal.normal.y<Fx::from_ratio(profile.min_up_pct,100) {return None;}
        let tolerance=Fx::from_ratio(profile.sole_gap_mm,i32::from(voxel::unit::WORLD_MM));
        let axes=goal.axes();let mut supported=0;
        for p in rig.sole.probes() {
            let at=goal.pos.add(axes[0].scale(p.x)).add(axes[1].scale(p.y)).add(axes[2].scale(p.z));
            let sample=surface.sample(at.x,at.y,at.z);let gap=at.y.sub(sample.height);
            if sample.validity==Validity::Moving || gap<tolerance.neg() {return None;}
            supported+=usize::from(sample.validity==Validity::Supported && gap.abs()<=tolerance);
        }
        (supported*100>=rig.sole.probes.len()*profile.sole_ready_pct as usize).then_some(supported)
    }

    /// Second-stage multi-scale in-lane foothold search when `ready_alternative_memo`
    /// fails on scattered rock outcrops, crater slag, terraced hill steps, or felled
    /// trunks. Clamping every candidate into `rig.lane` keeps turning inside `ReachLane`.
    #[cfg(test)]
    fn rim_alternative(
        &self,
        rig: &LegRig,
        root: &Frame,
        head: i32,
        contact: Contact,
        surface: &dyn nav::vehicle::support::Surface,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
    ) -> Option<Contact> {
        self.rim_alternative_memo(rig, root, head, contact, surface, floor, profile, None)
    }

    fn rim_hit_fits(
        rig: &LegRig,
        root: &Frame,
        goal: Contact,
        foot_head: i32,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
    ) -> bool {
        if goal.head != foot_head || goal.normal.y < Fx::from_ratio(profile.min_up_pct, 100) {
            return false;
        }
        let goal_local = to_local(root, goal.pos);
        if rig.lane_target(goal_local).sub(goal_local).len_sq() > MILLI.mul(MILLI)
            || !rig.shin_ok_at(goal_local)
        {
            return false;
        }
        let sole_depth = rig.sole.max_y_abs();
        if sole_depth > ONE {
            let mid_x = rig.hip.x.max(rig.lane.min[0]).min(rig.lane.max[0]);
            if !rig.contact_reachable(V3::new(mid_x, goal_local.y, goal_local.z)) {
                return false;
            }
        }
        let reach_pct = profile.stance_reach_pct.min(98);
        let far = rig.l1.add(rig.l2).mul(Fx::from_ratio(reach_pct, 100));
        goal_local.sub(rig.hip).len_sq() <= far.mul(far)
            && rig.step_sole_climbable(root, goal, floor, profile)
    }

    fn rim_alternative_memo(
        &self,
        rig: &LegRig,
        root: &Frame,
        head: i32,
        contact: Contact,
        surface: &dyn nav::vehicle::support::Surface,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
        alt_memo: Option<&AlternativeMemo>,
    ) -> Option<Contact> {
        let (ch, sh) = (angle::cos(head), angle::sin(head));
        let forward = V3::new(ch, ZERO, sh);
        let sign_neg = self.goal.pos.sub(self.from.pos).dot(forward) < ZERO;
        let ml = match alt_memo {
            Some(memo) => memo.active_ml(),
            None => crate::blast::motion::stock_walking_ml(),
        };
        let foot_head = head.wrapping_add(rig.lane.head);
        let sole_sig = AlternativeMemo::rim_sole_sig(rig, profile);
        let prog_q2 = 0u8;
        let rim_key = RimKey {
            sole_sig,
            scale: root.scale,
            foot_head,
            pos_x_q: contact.pos.x.raw() >> 28,
            pos_z_q: contact.pos.z.raw() >> 28,
            root_x_q: root.base.x.raw() >> 30,
            root_y_q: root.base.y.raw() >> 30,
            root_z_q: root.base.z.raw() >> 30,
            up_x_q: (root.y.x.raw() >> 24) as i16,
            up_z_q: (root.y.z.raw() >> 24) as i16,
            hip_x_q: (rig.hip.x.raw() >> 28) as i32,
            hip_z_q: (rig.hip.z.raw() >> 28) as i32,
            sign_neg,
            prog_q2,
        };
        let fine_pos_x = contact.pos.x.raw() >> 29;
        let fine_pos_z = contact.pos.z.raw() >> 29;
        let fine_root_x = root.base.x.raw() >> 31;
        let fine_root_y = root.base.y.raw() >> 31;
        let fine_root_z = root.base.z.raw() >> 31;
        let bucket = AlternativeMemo::hash_rim_key(&rim_key);

        if let Some(memo) = alt_memo {
            if let Some(cell) = memo.rim.get() {
                let cached_hit = {
                    let table = cell.borrow();
                    let mut hit = None;
                    for way in 0..2 {
                        let idx = table.slots[bucket][way];
                        if idx != u16::MAX {
                            let e = &table.entries[idx as usize];
                            if e.key == rim_key {
                                hit = Some(*e);
                                break;
                            }
                        }
                    }
                    hit
                };
                if let Some(entry) = cached_hit {
                    match entry.result {
                        Some(goal)
                            if Self::rim_hit_fits(rig, root, goal, foot_head, floor, profile) =>
                        {
                            return Some(goal);
                        }
                        None if entry.fine_pos_x == fine_pos_x
                            && entry.fine_pos_z == fine_pos_z
                            && entry.fine_root_x == fine_root_x
                            && entry.fine_root_y == fine_root_y
                            && entry.fine_root_z == fine_root_z =>
                        {
                            return None;
                        }
                        _ => {}
                    }
                }
            }
        }

        if let Some(memo) = alt_memo {
            let n = memo.rim_evals.get();
            if n >= memo.max_rim_evals {
                return None;
            }
            memo.rim_evals.set(n.saturating_add(1));
        }

        let result = self.eval_rim_alternative(
            rig, root, head, contact, surface, floor, profile, ml, sole_sig, alt_memo,
        );

        if let Some(memo) = alt_memo {
            let cell = memo.rim.get_or_init(|| {
                std::cell::RefCell::new(RimTable {
                    slots: [[u16::MAX; 2]; RIM_BUCKETS],
                    next_way: [0; RIM_BUCKETS / 64],
                    entries: Vec::with_capacity(32),
                })
            });
            let mut table = cell.borrow_mut();
            let new_entry = RimEntry {
                key: rim_key,
                fine_pos_x,
                fine_pos_z,
                fine_root_x,
                fine_root_y,
                fine_root_z,
                result,
            };
            let mut updated = false;
            for way in 0..2 {
                let idx = table.slots[bucket][way];
                if idx != u16::MAX && table.entries[idx as usize].key == rim_key {
                    table.entries[idx as usize] = new_entry;
                    updated = true;
                    break;
                }
            }
            if !updated {
                let way = if table.slots[bucket][0] == u16::MAX {
                    0
                } else if table.slots[bucket][1] == u16::MAX {
                    1
                } else {
                    let word = &mut table.next_way[bucket >> 6];
                    let bit = bucket & 63;
                    let w = ((*word >> bit) & 1) as usize;
                    *word ^= 1u64 << bit;
                    w
                };
                if table.slots[bucket][way] != u16::MAX {
                    let idx = table.slots[bucket][way];
                    table.entries[idx as usize] = new_entry;
                } else {
                    let idx = table.entries.len() as u16;
                    table.entries.push(new_entry);
                    table.slots[bucket][way] = idx;
                }
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_rim_alternative(
        &self,
        rig: &LegRig,
        root: &Frame,
        head: i32,
        contact: Contact,
        surface: &dyn nav::vehicle::support::Surface,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        profile: modding::walking_terrain::Capability,
        ml: &modding::walking_ml::Tuning,
        sole_sig: u64,
        alt_memo: Option<&AlternativeMemo>,
    ) -> Option<Contact> {
        let probes = rig.sole.probes();
        let probes_len = probes.len();
        if probes_len == 0 {
            return None;
        }
        let unit_scale = root.scale.max(MILLI);
        let two_vox = Fx::from_int(2).div(unit_scale);
        let low = rig.sole.min_x();
        let high = rig.sole.max_x();
        let span = high.sub(low).max(two_vox);
        let w = rig.sole.width().max(two_vox);
        let (ch, sh) = (angle::cos(head), angle::sin(head));
        let forward = V3::new(ch, ZERO, sh);
        let across = V3::new(sh.neg(), ZERO, ch);
        let sign = if self.goal.pos.sub(self.from.pos).dot(forward) < ZERO {
            ONE.neg()
        } else {
            ONE
        };
        let lat_1_12 = w.mul(Fx::from_ratio(1, 12));
        let lat_1_6 = w.mul(Fx::from_ratio(1, 6));
        let lat_1_3 = w.mul(Fx::from_ratio(1, 3));
        let lat_1_2 = w.mul(Fx::from_ratio(1, 2));
        let lat_2_3 = w.mul(Fx::from_ratio(2, 3));
        let lat_1 = w;
        let fwd_1_6 = span.mul(Fx::from_ratio(1, 6)).mul(sign);
        let fwd_1_3 = span.mul(Fx::from_ratio(1, 3)).mul(sign);
        let fwd_1_2 = span.mul(Fx::from_ratio(1, 2)).mul(sign);
        let fwd_2_3 = span.mul(Fx::from_ratio(2, 3)).mul(sign);
        let reach_pct = profile.stance_reach_pct.min(98);
        let far = rig.l1.add(rig.l2).mul(Fx::from_ratio(reach_pct, 100));
        let far_sq = far.mul(far);
        let link_far = rig.l1.add(rig.l2).mul(Fx::from_ratio(999, 1000));
        let max_hip_sq = far_sq.min(link_far.mul(link_far));
        let min_up = Fx::from_ratio(profile.min_up_pct, 100);
        let milli_sq = MILLI.mul(MILLI);
        let foot_head = head.wrapping_add(rig.lane.head);
        let level_root = root.x.y == ZERO && root.z.y == ZERO;

        let fine_sole = w >= Fx::from_int(6);
        let full_ring = [
            contact.pos,
            contact.pos.add(across.scale(lat_1_12)),
            contact.pos.add(across.scale(lat_1_12.neg())),
            contact.pos.add(across.scale(lat_1_6)),
            contact.pos.add(across.scale(lat_1_6.neg())),
            contact.pos.add(across.scale(lat_1_3)),
            contact.pos.add(across.scale(lat_1_3.neg())),
            contact.pos.add(across.scale(lat_1_2)),
            contact.pos.add(across.scale(lat_1_2.neg())),
            contact.pos.add(across.scale(lat_2_3)),
            contact.pos.add(across.scale(lat_2_3.neg())),
            contact.pos.add(across.scale(lat_1)),
            contact.pos.add(across.scale(lat_1.neg())),
            contact.pos.add(forward.scale(fwd_1_6)),
            contact.pos.add(forward.scale(fwd_1_6.neg())),
            contact.pos.add(forward.scale(fwd_1_3)),
            contact.pos.add(forward.scale(fwd_1_3.neg())),
            contact.pos.add(forward.scale(fwd_1_2)),
            contact.pos.add(forward.scale(fwd_1_2.neg())),
            contact.pos.add(forward.scale(fwd_2_3)),
            contact.pos.add(forward.scale(fwd_2_3.neg())),
            contact.pos.add(forward.scale(fwd_1_6)).add(across.scale(lat_1_6)),
            contact.pos.add(forward.scale(fwd_1_6)).add(across.scale(lat_1_6.neg())),
            contact.pos.add(forward.scale(fwd_1_6.neg())).add(across.scale(lat_1_6)),
            contact.pos.add(forward.scale(fwd_1_6.neg())).add(across.scale(lat_1_6.neg())),
            contact.pos.add(forward.scale(fwd_1_3)).add(across.scale(lat_1_2)),
            contact.pos.add(forward.scale(fwd_1_3)).add(across.scale(lat_1_2.neg())),
            contact.pos.add(forward.scale(fwd_1_3.neg())).add(across.scale(lat_1_2)),
            contact.pos.add(forward.scale(fwd_1_3.neg())).add(across.scale(lat_1_2.neg())),
            contact.pos.add(forward.scale(fwd_1_2.neg())).add(across.scale(lat_2_3)),
            contact.pos.add(forward.scale(fwd_1_2.neg())).add(across.scale(lat_2_3.neg())),
            contact.pos.add(forward.scale(fwd_1_2)).add(across.scale(lat_2_3)),
            contact.pos.add(forward.scale(fwd_1_2)).add(across.scale(lat_2_3.neg())),
        ];
        let voxel_ring = [
            contact.pos,
            contact.pos.add(across.scale(lat_1_3)),
            contact.pos.add(across.scale(lat_1_3.neg())),
            contact.pos.add(across.scale(lat_1_2)),
            contact.pos.add(across.scale(lat_1_2.neg())),
            contact.pos.add(across.scale(lat_2_3)),
            contact.pos.add(across.scale(lat_2_3.neg())),
            contact.pos.add(across.scale(lat_1)),
            contact.pos.add(across.scale(lat_1.neg())),
            contact.pos.add(forward.scale(fwd_1_3)),
            contact.pos.add(forward.scale(fwd_1_3.neg())),
            contact.pos.add(forward.scale(fwd_1_2)),
            contact.pos.add(forward.scale(fwd_1_2.neg())),
            contact.pos.add(forward.scale(fwd_2_3)),
            contact.pos.add(forward.scale(fwd_2_3.neg())),
            contact.pos.add(forward.scale(fwd_1_3)).add(across.scale(lat_1_2)),
            contact.pos.add(forward.scale(fwd_1_3)).add(across.scale(lat_1_2.neg())),
            contact.pos.add(forward.scale(fwd_1_3.neg())).add(across.scale(lat_1_2)),
            contact.pos.add(forward.scale(fwd_1_3.neg())).add(across.scale(lat_1_2.neg())),
            contact.pos.add(forward.scale(fwd_1_2.neg())).add(across.scale(lat_2_3)),
            contact.pos.add(forward.scale(fwd_1_2.neg())).add(across.scale(lat_2_3.neg())),
            contact.pos.add(forward.scale(fwd_1_2)).add(across.scale(lat_2_3)),
            contact.pos.add(forward.scale(fwd_1_2)).add(across.scale(lat_2_3.neg())),
        ];
        let multiped_ring = [
            contact.pos,
            contact.pos.add(across.scale(lat_2_3)),
            contact.pos.add(across.scale(lat_2_3.neg())),
            contact.pos.add(across.scale(lat_1)),
            contact.pos.add(across.scale(lat_1.neg())),
            contact.pos.add(forward.scale(fwd_1_2.neg())).add(across.scale(lat_2_3)),
            contact.pos.add(forward.scale(fwd_1_2.neg())).add(across.scale(lat_2_3.neg())),
            contact.pos.add(forward.scale(fwd_1_2)).add(across.scale(lat_2_3)),
            contact.pos.add(forward.scale(fwd_1_2)).add(across.scale(lat_2_3.neg())),
        ];
        let raw_ring: &[V3] = if fine_sole {
            &full_ring
        } else if profile.min_up_pct == 74 {
            &multiped_ring
        } else {
            &voxel_ring
        };
        let (ret_locals, ret_len) = rig.retracted_candidates();
        let mut candidates = [(ZERO, 0usize, V3::ZERO, false); 48];
        let mut cand_count = 0usize;
        let xz_cost = |p: V3| -> Fx {
            let cap = Fx::from_int(16_384);
            let dx = p.x.sub(contact.pos.x).max(cap.neg()).min(cap);
            let dz = p.z.sub(contact.pos.z).max(cap.neg()).min(cap);
            dx.mul(dx).add(dz.mul(dz))
        };
        let cand_cost = |clamped_local: V3, world_pos: V3, is_retracted: bool| -> Fx {
            let base = xz_cost(world_pos);
            crate::walking_ml::score_foothold_candidate(
                ml,
                rig,
                root,
                contact,
                clamped_local,
                world_pos,
                span,
                w,
                forward,
                across,
                sign,
                self.progress,
                is_retracted,
                base,
            )
        };
        let mut push_local = |order: usize, local_in: V3, raw_opt: Option<V3>, is_retracted: bool| {
            let clamped = rig.lane_target(local_in);
            if level_root {
                let hx = clamped.x.sub(rig.hip.x);
                let hz = clamped.z.sub(rig.hip.z);
                if hx.mul(hx).add(hz.mul(hz)) > max_hip_sq {
                    return;
                }
            }
            let at = match raw_opt {
                Some(raw_w) if clamped == local_in => raw_w,
                _ => to_world(root, clamped),
            };
            if let Some(existing) = candidates[..cand_count].iter_mut().find(|(_, _, prev, _)| {
                prev.x.sub(at.x).abs() <= MILLI && prev.z.sub(at.z).abs() <= MILLI
            }) {
                if is_retracted {
                    existing.3 = true;
                }
                return;
            }
            if cand_count < candidates.len() {
                let cost = cand_cost(clamped, at, is_retracted);
                candidates[cand_count] = (cost, order, at, is_retracted);
                cand_count += 1;
            }
        };
        for (idx, &raw) in raw_ring.iter().enumerate() {
            push_local(idx, to_local(root, raw), Some(raw), false);
        }
        push_local(raw_ring.len(), rig.ankle, None, false);
        let mut next_order = raw_ring.len() + 1;
        for &ret in &ret_locals[..ret_len] {
            push_local(next_order, ret, None, true);
            next_order += 1;
        }
        let cliff_mode = self.from.pos.y.sub(contact.pos.y) >= Fx::from_int(6)
            || contact.pos.y.sub(self.from.pos.y) > Fx::from_int(8);
        let contact_local = to_local(root, contact.pos);
        if contact_local.z.abs() > Fx::from_int(2) {
            let sign_z = if rig.ankle.z < ZERO || (rig.ankle.z == ZERO && contact_local.z < ZERO) {
                ONE.neg()
            } else {
                ONE
            };
            if cliff_mode {
                for (num, den) in [(7, 10), (1, 2), (7, 20), (11, 50)] {
                    let k = Fx::from_ratio(num, den);
                    let tucked_z = contact_local.z.mul(k);
                    if rig.ankle.z == ZERO || tucked_z.mul(sign_z) >= ZERO {
                        push_local(
                            next_order,
                            V3::new(contact_local.x, rig.ankle.y, tucked_z),
                            None,
                            true,
                        );
                        next_order += 1;
                    }
                }
            }
            if sign_z < ZERO && rig.lane.max[1] != Fx::MAX {
                push_local(
                    next_order,
                    V3::new(
                        contact_local.x,
                        rig.ankle.y,
                        rig.lane.max[1].min(ZERO.sub(MILLI)),
                    ),
                    None,
                    true,
                );
            } else if sign_z > ZERO && rig.lane.min[1] != Fx::MIN {
                push_local(
                    next_order,
                    V3::new(contact_local.x, rig.ankle.y, rig.lane.min[1].max(MILLI)),
                    None,
                    true,
                );
            }
        }
        candidates[..cand_count].sort_unstable_by_key(|&(cost, order, _, _)| (cost, order));

        let fit_probe = |at_p: V3| -> (Contact, Fx, Option<Option<usize>>, Option<Option<usize>>) {
            let pkey = RimProbeKey {
                sole_sig,
                foot_head,
                at_x: at_p.x,
                at_z: at_p.z,
            };
            let pbucket = AlternativeMemo::hash_rim_probe_key(&pkey);
            if let Some(memo) = alt_memo {
                if let Some(cell) = memo.rim_probes.get() {
                    let table = cell.borrow();
                    for way in 0..2 {
                        let idx = table.slots[pbucket][way];
                        if idx != u16::MAX {
                            let e = &table.entries[idx as usize];
                            if e.key == pkey {
                                return (e.fitted, e.flat_y, e.fitted_cnt, e.flat_cnt);
                            }
                        }
                    }
                }
            }
            let (fitted, flat_y) = rig.sole.contact_with_flat(at_p, foot_head, floor);
            if let Some(memo) = alt_memo {
                let cell = memo.rim_probes.get_or_init(|| {
                    std::cell::RefCell::new(RimProbeTable {
                        slots: [[u16::MAX; 2]; RIM_BUCKETS],
                        next_way: [0; RIM_BUCKETS / 64],
                        entries: Vec::with_capacity(64),
                    })
                });
                let mut table = cell.borrow_mut();
                let way = if table.slots[pbucket][0] == u16::MAX {
                    0
                } else if table.slots[pbucket][1] == u16::MAX {
                    1
                } else {
                    let word = &mut table.next_way[pbucket >> 6];
                    let bit = pbucket & 63;
                    let w_idx = ((*word >> bit) & 1) as usize;
                    *word ^= 1u64 << bit;
                    w_idx
                };
                let entry = RimProbeEntry {
                    key: pkey,
                    fitted,
                    flat_y,
                    fitted_cnt: None,
                    flat_cnt: None,
                };
                if table.slots[pbucket][way] != u16::MAX {
                    let idx = table.slots[pbucket][way];
                    table.entries[idx as usize] = entry;
                } else {
                    let idx = table.entries.len() as u16;
                    table.entries.push(entry);
                    table.slots[pbucket][way] = idx;
                }
            }
            (fitted, flat_y, None, None)
        };
        let store_probe_cnt = |at_p: V3, pass_flat: bool, cnt: Option<usize>| {
            let Some(memo) = alt_memo else {
                return;
            };
            let Some(cell) = memo.rim_probes.get() else {
                return;
            };
            let pkey = RimProbeKey {
                sole_sig,
                foot_head,
                at_x: at_p.x,
                at_z: at_p.z,
            };
            let pbucket = AlternativeMemo::hash_rim_probe_key(&pkey);
            let mut table = cell.borrow_mut();
            for way in 0..2 {
                let idx = table.slots[pbucket][way];
                if idx != u16::MAX && table.entries[idx as usize].key == pkey {
                    if pass_flat {
                        table.entries[idx as usize].flat_cnt = Some(cnt);
                    } else {
                        table.entries[idx as usize].fitted_cnt = Some(cnt);
                    }
                    break;
                }
            }
        };

        let sole_depth = rig.sole.max_y_abs();
        let mid_x = rig.hip.x.max(rig.lane.min[0]).min(rig.lane.max[0]);
        let mut best: Option<(usize, Fx, Contact, u8)> = None;
        for (cand_idx, &(base_cost, _, mut at, is_retracted)) in
            candidates[..cand_count].iter().enumerate()
        {
            let lb_cost = if !ml.is_classical() { base_cost } else { xz_cost(at) };
            if !cliff_mode
                && best.as_ref().is_some_and(|(count, old_cost, _, _)| {
                    *count == probes_len
                        && (level_root && lb_cost >= *old_cost
                            || cand_idx >= 6 && lb_cost >= old_cost.add(Fx::from_int(4)))
                })
            {
                break;
            }
            let (mut fitted, mut flat_y, mut cached_fit_cnt, mut cached_flat_cnt) = fit_probe(at);
            if !level_root {
                let fitted_local = to_local(root, fitted.pos);
                let clamped = rig.lane_target(fitted_local);
                if clamped.sub(fitted_local).len_sq() > milli_sq {
                    at = to_world(root, clamped);
                    (fitted, flat_y, cached_fit_cnt, cached_flat_cnt) = fit_probe(at);
                }
            }
            let flat = if fitted.normal == V3::UP {
                fitted
            } else {
                Contact {
                    pos: V3::new(at.x, flat_y, at.z),
                    normal: V3::UP,
                    ..fitted
                }
            };
            for (pass_flat, mut goal) in [(false, fitted), (true, flat)] {
                if pass_flat && fitted.normal == V3::UP {
                    continue;
                }
                let mut shifted_flat = false;
                if pass_flat && !level_root {
                    let flat_local = to_local(root, goal.pos);
                    let clamped = rig.lane_target(flat_local);
                    if clamped.sub(flat_local).len_sq() > milli_sq {
                        let at_flat = to_world(root, clamped);
                        let y = rig.sole.height(at_flat, foot_head, V3::UP, floor);
                        goal = Contact {
                            pos: V3::new(at_flat.x, y, at_flat.z),
                            normal: V3::UP,
                            ..fitted
                        };
                        shifted_flat = true;
                    }
                }
                let cached_cnt = if shifted_flat {
                    None
                } else if pass_flat {
                    cached_flat_cnt
                } else {
                    cached_fit_cnt
                };
                if cached_cnt == Some(None) {
                    continue;
                }
                let goal_local = to_local(root, goal.pos);
                let cliff_pen = if self.from.pos.y.sub(goal.pos.y) >= Fx::from_int(6)
                    || goal.pos.y.sub(self.from.pos.y) > Fx::from_int(8)
                {
                    Fx::from_int(16_384)
                } else {
                    ZERO
                };
                let cost = cand_cost(goal_local, goal.pos, is_retracted).add(cliff_pen);
                if best
                    .as_ref()
                    .is_some_and(|(count, old_cost, _, _)| *count == probes_len && cost >= *old_cost)
                {
                    continue;
                }
                if goal.normal.y < min_up {
                    continue;
                }
                if rig.lane_target(goal_local).sub(goal_local).len_sq() > milli_sq
                    || !rig.contact_reachable(goal_local)
                    || !rig.shin_ok_at(goal_local)
                    || (sole_depth > ONE
                        && !rig.contact_reachable(V3::new(mid_x, goal_local.y, goal_local.z)))
                    || goal_local.sub(rig.hip).len_sq() > far_sq
                    || !rig.step_sole_climbable(root, goal, floor, profile)
                {
                    continue;
                }
                let count_opt = match cached_cnt {
                    Some(cnt) => cnt,
                    None => {
                        let cnt = Self::support_count(rig, goal, surface, profile);
                        if !shifted_flat {
                            store_probe_cnt(at, pass_flat, cnt);
                        }
                        cnt
                    }
                };
                if let Some(count) = count_opt {
                    if best
                        .as_ref()
                        .is_none_or(|(old_cnt, old_cost, _, _)| count > *old_cnt || count == *old_cnt && cost < *old_cost)
                    {
                        best = Some((count, cost, goal, cand_idx.min(255) as u8));
                    }
                }
            }
        }
        let observe = |result: Option<(Contact, u8)>| {
            if let Some(memo) = alt_memo.filter(|m| m.trace_footholds) {
                let mut ft = memo.foothold_trace.borrow_mut();
                let scored = cand_count > 0 && crate::walking_ml::foothold_ml_scores_width(ml, w);
                ft.ml_active |= scored;
                ft.calls = ft.calls.saturating_add(1);
                ft.candidates_scored = ft.candidates_scored.saturating_add(cand_count as u16);
                let chosen = result.map(|(goal, _)| goal.pos);
                // Keep one coherent observation if this tick contains several searches.
                if chosen.is_some() || ft.chosen.is_none() {
                    let n_vis = cand_count.min(8);
                    ft.candidate_len = n_vis as u8;
                    for (k, &(_, _, at_p, _)) in candidates[..n_vis].iter().enumerate() {
                        ft.candidate_pts[k] = V3::new(at_p.x, floor(at_p.x, at_p.z), at_p.z);
                    }
                    ft.chosen = chosen;
                    ft.chosen_rank = result.map_or(0, |(_, rank)| rank);
                    ft.sole_too_wide = cand_count > 0 && !scored && crate::walking_ml::foothold_ml_active(ml);
                    ft.comparison = (scored && memo.compare_footholds).then(|| {
                        let mut reference = ml.clone();
                        reference.foothold_weight_milli = 0;
                        // Compare the same search input. The reference does not use or fill
                        // the real search cache and does not spend the real search budget.
                        let without_model = self.eval_rim_alternative(
                            rig, root, head, contact, surface, floor, profile, &reference, sole_sig, None,
                        ).map(|goal| goal.pos);
                        if without_model == chosen {
                            FootholdComparison::Same
                        } else {
                            FootholdComparison::Different { without_model }
                        }
                    });
                }
            }
            result.map(|(goal, _)| goal)
        };
        if let Some((_, _, goal, rank)) = best {
            return observe(Some((goal, rank)));
        }

        // Pass 2: 3-point upper supporting plane on the top 8 nearest in-lane
        // candidates when scattered rocks or vitrified slag reject both the
        // least-squares average plane and the horizontal max-height plane.
        if sole_depth <= ONE || probes_len < 3 {
            return observe(None);
        }
        let (fc, fs) = if foot_head == 0 {
            (ONE, ZERO)
        } else {
            (angle::cos(foot_head), angle::sin(foot_head))
        };
        let gap_tol = Fx::from_ratio(profile.sole_gap_mm, i32::from(voxel::unit::WORLD_MM));
        let hull_tol = if sole_depth > ONE {
            gap_tol.add(Fx::from_int(4))
        } else {
            gap_tol.add(Fx::from_ratio(1, 16))
        };
        let max_xz_sq = ONE.sub(min_up.mul(min_up)).max(ZERO);
        let solve_triple = |pa: V3, ha: Fx, pb: V3, hb: Fx, pc: V3, hc: Fx| -> Option<V3> {
            let dx1 = pb.x.sub(pa.x);
            let dz1 = pb.z.sub(pa.z);
            let dx2 = pc.x.sub(pa.x);
            let dz2 = pc.z.sub(pa.z);
            let det = dx1.mul(dz2).sub(dz1.mul(dx2));
            if det.abs() <= Fx::from_ratio(1, 100) {
                return None;
            }
            let mut ny = ONE;
            for pass in 0..2 {
                let ya = ha.sub(ny.mul(pa.y));
                let yb = hb.sub(ny.mul(pb.y));
                let yc = hc.sub(ny.mul(pc.y));
                let dh1 = yb.sub(ya);
                let dh2 = yc.sub(ya);
                if dh1.abs() > Fx::from_int(256) || dh2.abs() > Fx::from_int(256) {
                    return None;
                }
                let nx = dh2.mul(dz1).sub(dh1.mul(dz2)).div(det);
                let nz = dx2.mul(dh1).sub(dx1.mul(dh2)).div(det);
                if nx.abs() >= ONE || nz.abs() >= ONE {
                    return None;
                }
                let xz_sq = nx.mul(nx).add(nz.mul(nz));
                if xz_sq > max_xz_sq {
                    return None;
                }
                ny = ONE.sub(xz_sq).max(ZERO).sqrt();
                if pass == 1 || (pa.y == pb.y && pa.y == pc.y) {
                    let n = unit_or(V3::new(nx, ny, nz), V3::UP);
                    return (n.y >= min_up).then_some(n);
                }
            }
            None
        };
        let eval_plane = |at_cand: V3,
                          rank: u8,
                          is_retracted: bool,
                          n: V3,
                          normals: &mut [V3; 96],
                          used: &mut usize,
                          best_plane: &mut Option<(usize, Fx, Fx, Contact, u8)>|
         -> bool {
            if n.y < min_up {
                return false;
            }
            if normals[..*used].iter().any(|prev| {
                prev.x.sub(n.x).abs() <= MILLI
                    && prev.y.sub(n.y).abs() <= MILLI
                    && prev.z.sub(n.z).abs() <= MILLI
            }) {
                return false;
            }
            if *used < normals.len() {
                normals[*used] = n;
                *used += 1;
            }
            let y = rig.sole.height_cs(at_cand, foot_head, fc, fs, n, floor);
            let mut goal = Contact {
                pos: V3::new(at_cand.x, y, at_cand.z),
                head: foot_head,
                normal: n,
            };
            if !level_root {
                let g_local = to_local(root, goal.pos);
                let clamped = rig.lane_target(g_local);
                if clamped.sub(g_local).len_sq() > milli_sq {
                    let at_adj = to_world(root, clamped);
                    let y_adj = rig.sole.height_cs(at_adj, foot_head, fc, fs, n, floor);
                    goal.pos = V3::new(at_adj.x, y_adj, at_adj.z);
                }
            }
            let goal_local = to_local(root, goal.pos);
            let cost = cand_cost(goal_local, goal.pos, is_retracted);
            if best_plane.as_ref().is_some_and(|&(old_cnt, old_ny, old_cost, _, _)| {
                old_cnt == probes_len && (old_ny > goal.normal.y || (old_ny == goal.normal.y && old_cost <= cost))
            }) {
                return false;
            }
            if rig.lane_target(goal_local).sub(goal_local).len_sq() > milli_sq
                || !rig.shin_ok_at(goal_local)
                || !rig.contact_reachable(V3::new(mid_x, goal_local.y, goal_local.z))
                || goal_local.sub(rig.hip).len_sq() > far_sq
                || !rig.step_sole_climbable(root, goal, floor, profile)
            {
                return false;
            }
            if let Some(count) = Self::support_count(rig, goal, surface, profile) {
                let better = match best_plane.as_ref() {
                    None => true,
                    Some(&(old_cnt, old_ny, old_cost, _, _)) => {
                        count > old_cnt
                            || (count == old_cnt && goal.normal.y > old_ny)
                            || (count == old_cnt && goal.normal.y == old_ny && cost < old_cost)
                    }
                };
                if better {
                    *best_plane = Some((count, goal.normal.y, cost, goal, rank));
                }
                return true;
            }
            false
        };

        let mut best_plane: Option<(usize, Fx, Fx, Contact, u8)> = None;
        let pass2_limit = if profile.min_up_pct == 74 {
            cand_count.min(if cliff_mode { 5 } else { 3 })
        } else {
            cand_count.min(8)
        };
        let max_sole_relief = Fx::from_int(32);
        for (c_idx, &(_, _, at_cand, is_retracted)) in candidates[..cand_count].iter().enumerate() {
            if c_idx >= pass2_limit && !(best_plane.is_none() && is_retracted && profile.min_up_pct != 74) {
                continue;
            }
            if best_plane
                .as_ref()
                .is_some_and(|&(cnt, ny, _, _, _)| cnt == probes_len && ny >= Fx::from_ratio(96, 100))
            {
                break;
            }
            let mut h0 = [ZERO; 9];
            let mut probe_supported = [false; 9];
            let mut supported_probes = 0usize;
            let mut min_h = Fx::MAX;
            let mut max_h = Fx::MIN;
            for (m, p) in probes.iter().enumerate() {
                let w0 = at_cand.add(turned_cs(*p, foot_head, fc, fs));
                let hm = floor(w0.x, w0.z);
                h0[m] = hm;
                min_h = min_h.min(hm);
                max_h = max_h.max(hm);
                if matches!(
                    surface.sample(w0.x, hm, w0.z).validity,
                    nav::vehicle::support::Validity::Supported
                ) {
                    probe_supported[m] = true;
                    supported_probes += 1;
                }
            }
            if supported_probes * 100 < probes_len * profile.sole_ready_pct as usize
                || max_h.sub(min_h) > max_sole_relief
            {
                continue;
            }
            let base_y0 = h0[0].sub(probes[0].y);
            if (1..probes_len).all(|m| h0[m].sub(probes[m].y) == base_y0) {
                continue;
            }
            let mut normals = [V3::UP; 96];
            let mut used = 1usize;
            for i in 0..probes_len {
                if !probe_supported[i] {
                    continue;
                }
                for j in (i + 1)..probes_len {
                    if !probe_supported[j] {
                        continue;
                    }
                    for k in (j + 1)..probes_len {
                        if !probe_supported[k] {
                            continue;
                        }
                        let Some(n0) = solve_triple(
                            probes[i], h0[i], probes[j], h0[j], probes[k], h0[k],
                        ) else {
                            continue;
                        };
                        let y_i = h0[i]
                            .add(n0.x.mul(probes[i].x))
                            .add(n0.z.mul(probes[i].z))
                            .sub(n0.y.mul(probes[i].y));
                        let mut hull_ok = true;
                        let mut near_cnt = 0usize;
                        for m in 0..probes_len {
                            let plane_h = y_i
                                .sub(n0.x.mul(probes[m].x))
                                .sub(n0.z.mul(probes[m].z))
                                .add(n0.y.mul(probes[m].y));
                            let diff = plane_h.sub(h0[m]);
                            if diff.add(hull_tol) < ZERO {
                                hull_ok = false;
                                break;
                            }
                            if sole_depth <= ONE && diff.abs() <= gap_tol.add(Fx::from_ratio(1, 4))
                            {
                                near_cnt += 1;
                            }
                        }
                        if !hull_ok
                            || (sole_depth <= ONE
                                && near_cnt * 100 < probes_len * profile.sole_ready_pct as usize)
                        {
                            continue;
                        }
                        let ok0 = eval_plane(
                            at_cand,
                            c_idx as u8,
                            is_retracted,
                            n0,
                            &mut normals,
                            &mut used,
                            &mut best_plane,
                        );
                        if !ok0 && sole_depth > ONE {
                            let m0 = rotation_arc(V3::UP, n0);
                            let rot_h = |idx: usize| {
                                let off = turned_cs(apply(&m0, probes[idx]), foot_head, fc, fs);
                                floor(at_cand.x.add(off.x), at_cand.z.add(off.z))
                            };
                            let (hra, hrb, hrc) = (rot_h(i), rot_h(j), rot_h(k));
                            if hra != h0[i] || hrb != h0[j] || hrc != h0[k] {
                                if let Some(n1) = solve_triple(
                                    probes[i], hra, probes[j], hrb, probes[k], hrc,
                                ) {
                                    eval_plane(
                                        at_cand,
                                        c_idx as u8,
                                        is_retracted,
                                        n1,
                                        &mut normals,
                                        &mut used,
                                        &mut best_plane,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        observe(best_plane.map(|(_, _, _, goal, rank)| (goal, rank)))
    }

    /// Active airborne swing state `(from, goal, progress, clearance)`, or `None` when planted.
    pub fn swing_state(&self) -> Option<(Contact, Contact, Fx, Fx)> {
        self.swing.then_some((self.from, self.goal, self.progress, self.clearance))
    }

    /// Raw swing flag, normalized progress, and peak swing cadence for diagnostics.
    pub fn swing_progress_raw(&self) -> (bool, Fx, Fx) {
        (self.swing, self.progress, self.cadence)
    }

    /// Consecutive grounded stance ticks since last touchdown (diagnostics only).
    pub fn stance_age_ticks(&self) -> u16 {
        self.stance_age
    }

    pub(crate) fn set_planted_touchdown(&mut self, root: &Frame, head: i32, contact: Contact) {
        self.contact = Some(contact);
        self.anchor = Some(contact);
        self.goal = contact;
        self.pending_support();
        self.local = Some((
            to_local(root, contact.pos),
            angle::diff(contact.head, head),
            contact.normal,
        ));
        self.base = root.base;
    }

    #[allow(dead_code)]
    pub(crate) fn last_step_len_sq(&self) -> Fx {
        self.contact
            .map_or(ZERO, |c| c.pos.sub(self.from.pos).len_sq())
    }

    /// Pure kinematic swing arc evaluation `(horizontal_ease, vertical_bell)` at normalized `progress` in `[0, 1]`.
    /// Matches `swing_contact_checked`'s horizontal ease and vertical clearance bell without world queries.
    pub fn swing_curve(progress: Fx) -> (Fx, Fx) {
        (swing_ease(progress), swing_arc(progress))
    }

    /// Exact airborne 3D swing arc evaluation including saved mid-swing `pivot`
    /// and liftoff-latched `ledge_mode`, or `None` when planted.
    pub fn eval_swing_at(&self, q: Fx) -> Option<V3> {
        self.swing.then(|| self.swing_position(q))
    }

    pub fn swing_pivot(&self) -> Option<(V3, Fx)> {
        self.pivot
    }

    pub fn swing_ledge_mode(&self) -> Option<bool> {
        self.ledge_mode
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn v_swing_max(rig: &LegRig, stride: Fx) -> Fx {
        Self::v_swing_max_mode(rig, stride, false)
    }

    pub(crate) fn v_swing_max_mode(rig: &LegRig, stride: Fx, direct_pilot: bool) -> Fx {
        let l_tot = rig.l1.add(rig.l2);
        let min_ticks = Fx::from_int(rig.min_swing_ticks.max(3) as i32);
        let leg_rate = if rig.lane.head != 0 {
            l_tot.mul(Fx::from_ratio(22, 100))
        } else if direct_pilot && rig.min_swing_ticks <= 4 {
            l_tot.mul(Fx::from_ratio(2, 3))
        } else {
            l_tot.div(min_ticks)
        };
        let stride_rate = if !direct_pilot && rig.lane.head == 0 && rig.min_swing_ticks <= 3 {
            stride.mul(Fx::from_ratio(51, 50))
        } else {
            stride.mul(Fx::from_int(2)).div(min_ticks)
        };
        stride_rate.max(leg_rate)
    }

    fn anchor_held_pivot(&mut self, rig: &LegRig, held_pos: V3, progress_step: Fx, step_cap: Fx) {
        if self.progress > ZERO && self.progress < ONE {
            let step_eff = if progress_step > ZERO {
                progress_step
            } else {
                ONE.div(Fx::from_int(rig.min_swing_ticks.max(3) as i32))
            };
            let rem_dist = self.goal.pos.sub(held_pos).len_sq().sqrt();
            let req_rem_q = rem_dist
                .mul(Fx::from_ratio(14, 10))
                .div(step_cap.max(MILLI))
                .mul(step_eff)
                .min(Fx::from_ratio(85, 100));
            if ONE.sub(self.progress) < req_rem_q {
                self.progress = ONE.sub(req_rem_q).max(MILLI);
            }
            self.pivot = Some((held_pos, self.progress));
        }
    }

    #[inline]
    fn effective_min_swing_ticks(rig: &LegRig, raw_cycles: Fx) -> u32 {
        if rig.lane.head != 0 && rig.min_swing_ticks > 4 && raw_cycles > Fx::from_ratio(1, 4) {
            4
        } else {
            rig.min_swing_ticks
        }
    }

    pub(crate) fn governed_cycles(&self, rig: &LegRig, gait: &Gait, raw_cycles: Fx) -> Fx {
        let span = ONE.sub(gait.duty).max(MILLI);
        let max_ticks = Fx::from_int(rig.max_swing_ticks.max(1) as i32);
        let min_rate = span.div(max_ticks).max(Fx::from_ratio(1, 80));
        let eff_min_ticks = Self::effective_min_swing_ticks(rig, raw_cycles);
        let mut max_rate = if rig.emergency_swing || eff_min_ticks <= 1 {
            ONE
        } else {
            span.div(Fx::from_int(eff_min_ticks as i32))
                .add(Fx(8))
                .max(min_rate)
        };
        if self.swing && !rig.emergency_swing {
            let dy = self.goal.pos.y.sub(self.from.pos.y).abs();
            if dy > gait.stride.mul(Fx::from_ratio(2, 5)) && gait.stride > MILLI {
                let scale = gait.stride.div(gait.stride.add(dy));
                let eff_min = min_rate.mul(scale).max(Fx::from_ratio(1, 80));
                max_rate = max_rate.mul(scale).max(eff_min);
                return raw_cycles.max(eff_min).min(max_rate);
            }
        }
        raw_cycles.max(min_rate).min(max_rate)
    }

    /// Geometry-only callers have no authority to admit weight. Motion calls
    /// assess_support after a newly planted contact before counting supports.
    fn pending_support(&mut self) {self.support.readiness=Readiness::Pending;self.support.reason=SupportReason::Unchecked;}
    fn swing_position(&self,q:Fx)->V3 {
        let moving_recovery = self.support.reason == SupportReason::Moving;
        let base_y = eval_swing_y_mode(
            self.from.pos.y,
            self.goal.pos.y,
            self.clearance,
            moving_recovery,
            self.ledge_mode,
            q,
        );
        if let Some((p0, q0)) = self.pivot {
            if q <= q0 {
                return p0;
            }
            if q >= ONE {
                return self.goal.pos;
            }
            let e0 = swing_ease(q0);
            let denom_e = ONE.sub(e0);
            let u_e = if denom_e <= MILLI {
                ONE
            } else {
                swing_ease(q).sub(e0).div(denom_e).max(ZERO).min(ONE)
            };
            let x = p0.x.add(self.goal.pos.x.sub(p0.x).mul(u_e));
            let z = p0.z.add(self.goal.pos.z.sub(p0.z).mul(u_e));
            let denom_q = ONE.sub(q0);
            let u_q = if denom_q <= MILLI {
                ONE
            } else {
                q.sub(q0).div(denom_q).max(ZERO).min(ONE)
            };
            let om = ONE.sub(u_q);
            let decay = om.mul(om).mul(ONE.add(u_q.mul(Fx::from_int(2))));
            let ref_y0 = eval_swing_y_mode(
                self.from.pos.y,
                self.goal.pos.y,
                self.clearance,
                moving_recovery,
                self.ledge_mode,
                q0,
            );
            let y = base_y.add(p0.y.sub(ref_y0).mul(decay));
            return V3::new(x, y, z);
        }
        let eased = swing_ease(q);
        let mut pos=self.from.pos.add(self.goal.pos.sub(self.from.pos).scale(eased));
        pos.y = base_y;
        pos
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn retarget(
        &mut self,
        rig: &LegRig,
        gait: &Gait,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        prev_progress: Fx,
        progress_step: Fx,
        new_goal: Contact,
        new_clearance: Option<Fx>,
        old_goal_valid: bool,
        reason: Option<AnchorReason>,
        trace: Option<&mut AnchorTrace>,
    ) -> bool {
        self.retarget_mode(
            rig,
            gait,
            floor,
            prev_progress,
            progress_step,
            new_goal,
            new_clearance,
            old_goal_valid,
            false,
            reason,
            trace,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn retarget_mode(
        &mut self,
        rig: &LegRig,
        gait: &Gait,
        floor: &dyn Fn(Fx, Fx) -> Fx,
        prev_progress: Fx,
        progress_step: Fx,
        mut new_goal: Contact,
        new_clearance: Option<Fx>,
        old_goal_valid: bool,
        direct_pilot: bool,
        reason: Option<AnchorReason>,
        mut trace: Option<&mut AnchorTrace>,
    ) -> bool {
        if !self.swing {
            return false;
        }
        if new_goal == self.goal && new_clearance.is_none_or(|c| c == self.clearance) {
            return false;
        }
        let moving_recovery = self.support.reason == SupportReason::Moving;
        let trace_after = |r: AnchorReason, goal: Contact, cur: Option<Contact>| {
            if r == AnchorReason::GoalEnvelope {
                Some(goal)
            } else {
                cur
            }
        };
        if prev_progress <= ZERO && self.pivot.is_none() {
            let before = self.goal;
            self.goal = new_goal;
            if let Some(clr) = new_clearance {
                self.clearance = clr;
            }
            self.ledge_mode = Some(should_use_ledge(
                self.from.pos.y,
                self.goal.pos.y,
                self.clearance,
                moving_recovery,
            ));
            if let Some(r) = reason {
                if let Some(t) = trace.as_deref_mut() {
                    let after = trace_after(r, self.goal, self.contact);
                    t.record(r, Some(before), self.goal, after, false, false);
                }
            }
            return true;
        }
        let arc_p0 = self.swing_position(prev_progress);
        let p0 = match self.contact {
            Some(c)
                if c.pos.sub(arc_p0).len_sq() <= Fx::from_int(16)
                    || arc_p0.y < c.pos.y.sub(Fx::from_int(4)) =>
            {
                c.pos
            }
            _ => arc_p0,
        };
        let dx = new_goal.pos.x.sub(self.goal.pos.x);
        let dz = new_goal.pos.z.sub(self.goal.pos.z);
        let shift_xz_sq = dx.mul(dx).add(dz.mul(dz));
        let tiny_tol = Fx::from_ratio(1, 16);
        if shift_xz_sq <= MILLI.mul(MILLI) {
            let before = self.goal;
            self.goal = new_goal;
            if let Some(clr) = new_clearance {
                self.clearance = clr;
            }
            if (new_goal.pos.y.sub(before.pos.y)).abs() > tiny_tol {
                self.pivot = Some((p0, prev_progress));
            }
            if let Some(r) = reason {
                if let Some(t) = trace.as_deref_mut() {
                    let after = trace_after(r, self.goal, self.contact);
                    t.record(r, Some(before), self.goal, after, false, false);
                }
            }
            return true;
        }
        let half_sole = rig
            .sole
            .width()
            .mul(Fx::from_ratio(1, 2))
            .max(Fx::from_ratio(1, 2));
        if prev_progress >= Fx::from_ratio(60, 100) {
            if old_goal_valid {
                return false;
            }
            let before = self.goal;
            if shift_xz_sq > half_sole.mul(half_sole) {
                let head0 = self.contact.map_or(self.from.head, |c| c.head);
                self.from = Contact {
                    pos: p0,
                    head: head0,
                    normal: V3::UP,
                };
                self.goal = new_goal;
                if let Some(clr) = new_clearance {
                    self.clearance = clr;
                }
                self.ledge_mode = Some(should_use_ledge(
                    p0.y,
                    new_goal.pos.y,
                    self.clearance,
                    moving_recovery,
                ));
                self.pivot = None;
                self.progress = progress_step.min(Fx::from_ratio(1, 4));
                self.invalidate_placement();
                if let Some(r) = reason {
                    if let Some(t) = trace.as_deref_mut() {
                        let after = trace_after(r, self.goal, self.contact);
                        t.record(r, Some(before), self.goal, after, false, false);
                    }
                }
                return true;
            }
        } else if old_goal_valid {
            if shift_xz_sq <= tiny_tol.mul(tiny_tol) {
                return false;
            }
            let max_slew = gait
                .stride
                .div(Fx::from_int(6))
                .max(half_sole)
                .max(ONE);
            if shift_xz_sq > max_slew.mul(max_slew) {
                let dist = shift_xz_sq.sqrt();
                let slewed_pos = V3::new(
                    self.goal.pos.x.add(dx.mul(max_slew).div(dist)),
                    self.goal.pos.y,
                    self.goal.pos.z.add(dz.mul(max_slew).div(dist)),
                );
                new_goal = rig.sole.contact(slewed_pos, new_goal.head, floor);
            }
            if !direct_pilot {
                let orig_dx = self.goal.pos.x.sub(self.from.pos.x);
                let orig_dz = self.goal.pos.z.sub(self.from.pos.z);
                if orig_dx.mul(orig_dx).add(orig_dz.mul(orig_dz)) > Fx::from_ratio(1, 16) {
                    let rem_dx = new_goal.pos.x.sub(p0.x);
                    let rem_dz = new_goal.pos.z.sub(p0.z);
                    if rem_dx.mul(orig_dx).add(rem_dz.mul(orig_dz)) <= ZERO {
                        return false;
                    }
                }
            }
        }
        let before = self.goal;
        let v_max = Self::v_swing_max_mode(rig, gait.stride, direct_pilot);
        let step_eff = if progress_step > ZERO {
            progress_step
        } else {
            ONE.div(Fx::from_int(rig.min_swing_ticks.max(3) as i32))
        };
        let rem_dist = new_goal.pos.sub(p0).len_sq().sqrt();
        let req_rem_q = rem_dist
            .mul(Fx::from_ratio(17, 10))
            .div(v_max.max(MILLI))
            .mul(step_eff)
            .min(ONE);
        let mut q0_new = prev_progress;
        if ONE.sub(q0_new) < req_rem_q {
            q0_new = ONE.sub(req_rem_q).max(ZERO);
        }
        self.goal = new_goal;
        if let Some(clr) = new_clearance {
            self.clearance = clr;
        }
        self.pivot = Some((p0, q0_new));
        if progress_step > ZERO {
            self.progress = q0_new.add(progress_step).min(ONE);
        } else {
            self.progress = q0_new;
        }
        if let Some(r) = reason {
            if let Some(t) = trace.as_deref_mut() {
                let after = trace_after(r, self.goal, self.contact);
                t.record(r, Some(before), self.goal, after, false, false);
            }
        }
        true
    }

    #[cfg(test)]
    fn swing_contact(&self,rig:&LegRig,q:Fx,floor:&dyn Fn(Fx,Fx)->Fx)->(Contact,bool) {
        self.swing_contact_checked(rig,q,floor,None)
    }

    fn swing_contact_checked(&self,rig:&LegRig,q:Fx,floor:&dyn Fn(Fx,Fx)->Fx,
        step_guard:Option<(&Frame,modding::walking_terrain::Capability)>)->(Contact,bool) {
        let eased = swing_ease(q);
        let mut contact=self.from.lerp(self.goal,eased);
        contact.pos=self.swing_position(q);
        // Evaluate the executed sole, including its heading/normal. Climbable
        // risers lift smoothly over the lip instead of freezing XZ; sheer
        // unclimbable walls still hold pre-wall XZ and set `waiting = true`.
        let height=rig.sole.height(contact.pos,contact.head,contact.normal,floor);
        let mut waiting=false;
        if contact.pos.y.add(MILLI)<height {
            let climbable = step_guard.is_none_or(|(root, profile)| {
                let raised = Contact {
                    pos: V3::new(contact.pos.x, height, contact.pos.z),
                    ..contact
                };
                if !rig.step_sole_climbable(root, raised, floor, profile) {
                    return false;
                }
                let raised_local = to_local(root, raised.pos);
                if rig.shin_ok_at(raised_local) {
                    return true;
                }
                if rig.l1.add(rig.l2) > Fx::from_int(45)
                    || rig.lane.min[0] != Fx::MIN
                    || rig.lane.max[0] != Fx::MAX
                    || q > Self::departure_share()
                {
                    return false;
                }
                let prev_c = self.contact.unwrap_or(self.from);
                let prev_local = to_local(root, prev_c.pos);
                let held_local = to_local(root, V3::new(prev_c.pos.x, height, prev_c.pos.z));
                let max_step = Fx::from_ratio(
                    profile.max_step_cm,
                    (i32::from(voxel::unit::WORLD_MM) / 10).max(1),
                );
                let near = rig.l1.sub(rig.l2).abs().max(MILLI);
                let depart_far = rig.l1.add(rig.l2).mul(Fx::from_ratio(21, 20));
                let d_raised = raised_local.sub(rig.hip).len_sq();
                prev_local.x < rig.ankle.x.min(rig.hip.x)
                    && height.sub(self.from.pos.y) <= max_step.mul(Fx::from_ratio(1, 2))
                    && d_raised >= near.mul(near)
                    && d_raised <= depart_far.mul(depart_far)
                    && rig.shin_geometry_ok(raised_local)
                    && d_raised < held_local.sub(rig.hip).len_sq()
            });
            if climbable {
                contact.pos.y = height;
            } else {
                waiting = true;
                let prev_c = self.contact.unwrap_or(self.from);
                let held = V3::new(prev_c.pos.x, contact.pos.y.max(prev_c.pos.y), prev_c.pos.z);
                let under = rig.sole.height(held, prev_c.head, prev_c.normal, floor);
                let under_ok = under <= held.y.add(MILLI)
                    || step_guard.is_some_and(|(root, profile)| {
                        let hc = Contact {
                            pos: V3::new(held.x, under, held.z),
                            ..prev_c
                        };
                        rig.step_sole_climbable(root, hc, floor, profile)
                            && rig.shin_ok_at(to_local(root, hc.pos))
                    });
                contact = Contact {
                    pos: V3::new(
                        held.x,
                        if under_ok { held.y.max(under) } else { held.y },
                        held.z,
                    ),
                    ..prev_c
                };
            }
        }
        (contact,waiting)
    }

    /// Most take-offs retain q=0. If accepted body motion already puts that
    /// point outside the links, admit the earliest reachable sample of the
    /// existing arc within this tick. This changes timing, never the origin.
    fn fit_takeoff(&mut self,rig:&LegRig,root:&Frame,limit:Fx,floor:&dyn Fn(Fx,Fx)->Fx,
        step_guard:Option<(&Frame,modding::walking_terrain::Capability)>) {
        let fits=|q|rig.contact_reachable(to_local(root,self.swing_contact_checked(rig,q,floor,step_guard).0.pos));
        if fits(ZERO) {return;}
        let max_step = if rig.emergency_swing || rig.min_swing_ticks <= 1 {
            Fx::from_ratio(1, 2)
        } else {
            ONE.div(Fx::from_int((rig.min_swing_ticks.saturating_mul(4)) as i32))
        };
        let limit=limit.min(max_step);
        let mut bad=ZERO;
        for i in 1..=8 {
            let mut good=limit.mul(Fx::from_ratio(i,8));
            if fits(good) {
                for _ in 0..8 {
                    let mid=bad.add(good).mul(Fx::from_ratio(1,2));
                    if fits(mid) {good=mid;} else {bad=mid;}
                }
                self.progress=good;
                return;
            }
            bad=good;
        }
    }
    fn recover_to(&mut self, goal: Contact) {
        self.invalidate_placement();
        self.from=self.contact.unwrap_or(goal);
        self.goal=goal;
        self.progress=ZERO;
        self.clearance=ZERO;
        self.pivot = None;
        self.ledge_mode = Some(false);
        self.stance_age = 0;
        self.cadence=self.cadence.max(Fx::from_ratio(1,80));
        self.swing=true;
        if self.support.readiness == Readiness::Ready {
            self.pending_support();
        }
    }
    #[cfg(test)]
    pub(crate) fn set_ready_for_test(&mut self, contact: Contact) {
        self.contact = Some(contact);
        self.anchor = Some(contact);
        self.swing = false;
        self.support.readiness = Readiness::Ready;
    }
    #[cfg(test)]
    pub(crate) fn set_swing_for_test(&mut self, goal: Contact) {
        self.pending_support();
        self.recover_to(goal);
    }
    /// Revalidate only a sole whose supporting columns changed. Losing ground
    /// starts an ordinary saved swing, rather than retaining a fictitious
    /// anchor or snapping the ankle down to the bottom of a new crater.
    #[cfg(test)]
    pub(crate) fn refresh_support(&mut self, rig: &LegRig, root: &Frame, head: i32,
        floor: &dyn Fn(Fx, Fx) -> Fx) {
        if !self.planted() { return; }
        let Some(old) = self.contact else { return; };
        let live = rig.sole.contact(old.pos, old.head, floor);
        if live.pos.y.sub(old.pos.y).abs() <= MILLI && live.normal == old.normal { return; }
        if live.pos.y >= old.pos.y {
            self.contact = Some(live);
            self.anchor = Some(live);
            self.local = Some((to_local(root, live.pos), angle::diff(live.head, head), live.normal));
        } else {
            self.recover_to(rig.sole.contact(to_world(root, rig.lane_target(rig.ankle)),
                head.wrapping_add(rig.lane.head), floor));
        }
    }

    pub(crate) fn needs_reset(&self,rig:&LegRig,root:&Frame)->bool {
        let reach=rig.l1.add(rig.l2);
        (!self.swing && self.anchor.is_none()) || self.base.sub(root.base).len_sq()>reach.mul(reach).mul(Fx::from_int(4))
    }
    /// Standing on its contact: on the ground and not lifted. A swing
    /// begins at the anchor, but is already an active swing.
    pub fn planted(&self) -> bool {
        self.anchor.is_some() && !self.swing
    }
    /// The executed outgoing half still has to be reachable at the admitted
    /// body pose. It carries no planted-support vote during this interval.
    pub(crate) fn departure_share()->Fx {Fx::from_ratio(1,2)}
    pub fn departing(&self)->bool {self.swing && self.progress<=Self::departure_share()}

    /// A buckled leg (ADR-288): it folds on its own foot. The foot stays on
    /// the ground, drawn in under the hip to `share_milli` thousandths of
    /// its rest reach, so the two-link solve bends the knee out; the leg
    /// neither steps nor carries. If `share_milli` would invert the shin
    /// above the knee on a low or tilted hull, widen outward until the knee
    /// remains above the ankle.
    pub fn fold(
        &mut self,
        rig: &LegRig,
        root: &Frame,
        head: i32,
        share_milli: u32,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> Contact {
        let rest = rig.ankle.sub(rig.hip);
        let contact_for_share = |milli: u32| {
            let k = Fx::from_ratio(milli.min(1200) as i32, 1000);
            let local = V3::new(
                rig.hip.x.add(rest.x.mul(k)),
                rig.ankle.y,
                rig.hip.z.add(rest.z.mul(k)),
            );
            rig.sole.contact(to_world(root, local), head, floor)
        };
        let shin_ok = |c: Contact| {
            let loc = to_local(root, c.pos);
            let pose = rig.solve_contact(loc);
            let knee_w = to_world(root, pose.knee);
            let ankle_w = to_world(root, pose.ankle);
            ankle_w.y <= knee_w.y.add(Fx::from_ratio(1, 8))
        };
        let mut c = contact_for_share(share_milli);
        if !shin_ok(c) {
            for alt in [500u32, 650, 800, 950, 1050] {
                if alt <= share_milli {
                    continue;
                }
                let cand = contact_for_share(alt);
                if shin_ok(cand) {
                    c = cand;
                    break;
                }
            }
        }
        self.commit_folded_contact(c)
    }

    /// Collapsed/dead walker leg fold (`!carried`): keeps an already planted,
    /// reachable, non-inverted sole grounded where it stood as the carapace
    /// sinks onto its belly, or splays outward on the surrounding ground so
    /// low hips never cram ankles under the belly and twist shins skyward.
    pub fn fold_collapsed(
        &mut self,
        rig: &LegRig,
        root: &Frame,
        head: i32,
        share_milli: u32,
        floor: &dyn Fn(Fx, Fx) -> Fx,
    ) -> Contact {
        let rest = rig.ankle.sub(rig.hip);
        let min_r = rig.l1.sub(rig.l2).abs().add(ONE);
        let max_r = rig.l1.add(rig.l2).mul(Fx::from_ratio(98, 100));
        let min_r_sq = min_r.mul(min_r);
        let max_r_sq = max_r.mul(max_r);
        let rest_shin = rig.ankle.sub(rig.knee);
        let valid_collapsed = |c: Contact| {
            let loc = to_local(root, c.pos);
            let d_sq = loc.sub(rig.hip).len_sq();
            if d_sq < min_r_sq || d_sq > max_r_sq {
                return false;
            }
            let pose = rig.solve_contact(loc);
            let knee_w = to_world(root, pose.knee);
            let ankle_w = to_world(root, pose.ankle);
            ankle_w.y <= knee_w.y.add(Fx::from_ratio(1, 8))
                && pose.ankle.sub(pose.knee).dot(rest_shin) > ZERO
                && ankle_w.sub(c.pos).len_sq() <= Fx::from_int(4)
        };
        if let Some(prev) = self.contact {
            let projected = rig.sole.contact(prev.pos, prev.head, floor);
            if valid_collapsed(projected) {
                return self.commit_folded_contact(projected);
            }
        }
        let mut chosen = None;
        for milli in [950u32, 1050, 850, 1150, 750, 650, 550, 450, share_milli] {
            let k = Fx::from_ratio(milli.min(1200) as i32, 1000);
            let local = V3::new(
                rig.hip.x.add(rest.x.mul(k)),
                rig.ankle.y,
                rig.hip.z.add(rest.z.mul(k)),
            );
            let cand = rig.sole.contact(to_world(root, local), head, floor);
            if valid_collapsed(cand) {
                chosen = Some(cand);
                break;
            }
        }
        let c = chosen.unwrap_or_else(|| {
            let k = Fx::from_ratio(850, 1000);
            let local = V3::new(
                rig.hip.x.add(rest.x.mul(k)),
                rig.ankle.y,
                rig.hip.z.add(rest.z.mul(k)),
            );
            let mut fallback = rig.sole.contact(to_world(root, local), head, floor);
            let hip_w = to_world(root, rig.hip);
            let max_y = hip_w.y.sub(rig.l2.mul(Fx::from_ratio(2, 5)));
            if fallback.pos.y > max_y {
                fallback.pos.y = max_y;
            }
            fallback
        });
        self.commit_folded_contact(c)
    }

    #[inline]
    fn commit_folded_contact(&mut self, c: Contact) -> Contact {
        self.anchor = Some(c);
        self.pending_support();
        self.swing = false;
        self.progress = ZERO;
        self.pivot = None;
        self.ledge_mode = None;
        self.stance_age = 0;
        self.local = None;
        self.contact = Some(c);
        c
    }

    /// Advance one tick and return the ankle's contact.
    pub fn step(&mut self, rig: &LegRig, s: &Stance<'_>) -> Contact {
        self.step_with_liftoff(rig, s, true)
    }

    /// Shared by sole placement, lift planning and motor admission.
    pub(crate) fn heading_limit()->i32 {angle::FULL/12}
    pub(crate) fn heading_deadline(&self,s:&Stance<'_>)->Fx {
        if !self.planted() || s.angular==0 {return Fx::MAX;}
        let Some(anchor)=self.anchor else {return ZERO;};
        let used=angle::diff(s.head,anchor.head)*s.angular.signum();
        Fx::from_ratio((Self::heading_limit()-used).max(0),s.angular.abs())
    }

    /// Leave before the moving hull exhausts the reserved corridor or reach.
    fn lift_urgent_at(&self,rig:&LegRig,s:&Stance<'_>,reserve:Fx,carrying:Fx)->bool {
        if s.cycles<=ZERO || self.swing {return false;}
        let Some(anchor)=self.anchor else {return false;};
        let gov_rate = self.governed_cycles(rig, s.gait, s.cycles);
        let reach_share = carrying.min(Self::departure_share());
        let time=ONE.sub(s.gait.duty).mul(reach_share).div(gov_rate);
        let future=to_local(s.root,anchor.pos.sub(s.linear.scale(time)));
        let yaw=(i128::from(s.angular)*i128::from(time.raw())>>32)
            .clamp(-i128::from(angle::HALF),i128::from(angle::HALF)) as i32;
        let future=turned(future,-yaw);
        let next_tick = turned(to_local(s.root, anchor.pos.sub(s.linear)), -s.angular);
        let lane_probe = if s.angular != 0 && carrying < ONE {
            future
        } else {
            next_tick
        };
        let p = Fx::from_ratio(
            angle::norm(
                s.phase.wrapping_sub(
                    s.gait.offset[rig.support.min(3)].wrapping_add(rig.phase_shift),
                ),
            ),
            angle::FULL,
        );
        let lane_due_before_phase =
            rig.lane.head == 0 || s.angular != 0 || p.add(s.cycles) < s.gait.duty;
        let reach=rig.l1.add(rig.l2).mul(reserve);
        let lane_tol = Fx::from_ratio(1, 16);
        let shin_probe = V3::new(
            next_tick.x,
            next_tick.y.add(rig.l2.mul(Fx::from_ratio(1, 10))),
            next_tick.z,
        );
        carrying<ONE && self.heading_deadline(s)<=time
            || (lane_due_before_phase
                && rig.lane_target(lane_probe).sub(lane_probe).len_sq() > lane_tol.mul(lane_tol))
            || future.sub(rig.hip).len_sq()>reach.mul(reach)
            || (carrying >= ONE && !rig.stance_shin_ok(shin_probe))
    }
    pub(crate) fn lift_deadline(&self,rig:&LegRig,s:&Stance<'_>,reserve:Fx)->Fx {
        let Some(anchor)=self.anchor else {return ZERO;};
        let now=to_local(s.root,anchor.pos);
        let next=turned(to_local(s.root,anchor.pos.sub(s.linear)),-s.angular);
        let mut deadline=Fx::MAX;
        let ticks=|distance:Fx,rate:Fx| Fx(((i128::from(distance.max(ZERO).raw())<<32)
            /i128::from(rate.raw())).min(i128::from(i64::MAX)) as i64);
        let lane_tol = Fx::from_ratio(1, 16);
        for (i,(at,after)) in [(now.x,next.x),(now.z,next.z)].into_iter().enumerate() {
            let delta=after.sub(at);
            if rig.lane.min[i]!=Fx::MIN {
                if delta < ZERO.sub(MILLI) {
                    deadline=deadline.min(ticks(at.sub(rig.lane.min[i]),delta.neg()));
                } else if at < rig.lane.min[i].sub(lane_tol) && delta <= ZERO {
                    deadline = ZERO;
                }
            }
            if rig.lane.max[i]!=Fx::MAX {
                if delta > MILLI {
                    deadline=deadline.min(ticks(rig.lane.max[i].sub(at),delta));
                } else if at > rig.lane.max[i].add(lane_tol) && delta >= ZERO {
                    deadline = ZERO;
                }
            }
        }
        // An unbounded outer lane still has a link-reach deadline. Sorting
        // only by lane edges can keep the most stretched foot down while
        // admitting a less urgent neighbour, forcing the hull to crouch.
        let reach=rig.l1.add(rig.l2).mul(reserve);
        let offset=now.sub(rig.hip);
        let velocity=next.sub(now);
        let c=offset.len_sq().sub(reach.mul(reach));
        let a=velocity.len_sq();
        if a>MILLI.mul(MILLI) {
            let b=offset.dot(velocity);
            // A just-landed foot can be at the reserve boundary while the
            // hull is approaching it. Its deadline is the later exit, not
            // zero: otherwise index ties repeatedly lift the new pair and
            // starve the trailing pair after a descent.
            if c>=ZERO && b>=ZERO {return ZERO;}
            let discriminant=b.mul(b).sub(a.mul(c));
            if discriminant>=ZERO {
                deadline=deadline.min(discriminant.sqrt().sub(b).div(a).max(ZERO));
            }
        } else if c>=ZERO {return ZERO;}
        deadline
    }

    pub(crate) fn requests_step(&self,rig:&LegRig,s:&Stance<'_>,reserve:Fx)->bool {
        let phase=Fx::from_ratio(angle::norm(s.phase.wrapping_sub(
            s.gait.offset[rig.support.min(3)].wrapping_add(rig.phase_shift))),angle::FULL);
        self.planted() && s.cycles>ZERO &&
            (self.lift_urgent_at(rig,s,reserve,ONE) || phase>=s.gait.duty && self.progress<ONE)
    }

    /// Remaining driven time of the committed swing, in simulation ticks.
    /// An unresolved touchdown gets another tick, never an assumed support.
    fn finish_rate(&self,rig:&LegRig,gait:&Gait,cycles:Fx)->Fx {
        self.governed_cycles(rig, gait, self.cadence.max(cycles))
    }

    fn landing_forecast(&self,rig:&LegRig,root:&Frame,linear:V3,angular:i32,cycles:Fx,gait:&Gait)->(Frame,Fx) {
        let time=ONE.sub(self.progress).mul(ONE.sub(gait.duty).max(MILLI)).div(self.finish_rate(rig,gait,cycles));
        let yaw=(i128::from(angular)*i128::from(time.raw())>>32)
            .clamp(-i128::from(angle::HALF),i128::from(angle::HALF)) as i32;
        let mut landing=*root;
        let travel=[linear.x,linear.z].map(|v|i128::from(v.raw())*i128::from(time.raw())>>32);
        let limit=i128::from(gait.stride.mul(Fx::from_int(2)).raw()).max(0);
        let widest=travel.iter().map(|v|v.abs()).max().unwrap_or(0);
        let travel=travel.map(|v|Fx(if widest>limit {v*limit/widest} else {v} as i64));
        landing.base=landing.base.add(V3::new(travel[0],ZERO,travel[1]));
        landing.x=turned(landing.x,yaw);landing.y=turned(landing.y,yaw);landing.z=turned(landing.z,yaw);
        (landing,time)
    }

    fn placement_stamp(root:&Frame,head:i32)->u64 {
        let mut hash=0xcbf29ce484222325;
        for v in [root.base,root.x,root.y,root.z] {for n in [v.x,v.y,v.z] {hash=nav::vehicle::support::mix(hash,n.raw() as u64);}}
        nav::vehicle::support::mix(nav::vehicle::support::mix(hash,root.scale.raw() as u64),head as u32 as u64).max(1)
    }

    pub(crate) fn placement(&self)->Option<Contact> {self.swing.then_some(self.goal)}
    pub(crate) fn invalidate_placement(&mut self) {self.placement_checked=None;self.placement_frame=0;}

    pub(crate) fn rebase(&mut self,root:&Frame,head:i32) {
        if let Some(c)=self.contact {
            self.local=Some((to_local(root,c.pos),angle::diff(c.head,head),c.normal));
            self.base=root.base;
        }
    }

    /// Re-project an arriving free contact against the final post-constraint
    /// hull frame. Planted anchors and real departing takeoffs stay untouched.
    pub(crate) fn clamp_arriving_reach(
        &mut self,
        rig: &LegRig,
        root: &Frame,
        head: i32,
        prev_pos: Option<V3>,
        mut trace: Option<&mut AnchorTrace>,
    ) {
        if self.planted() || self.departing() {
            return;
        }
        let Some(mut c) = self.contact else {
            return;
        };
        let mut local = to_local(root, c.pos);
        let mut changed = false;
        if !rig.contact_reachable(local) {
            local = rig.contact_ankle(local);
            changed = true;
        }
        if let Some(clamped) = rig.clamp_shin_local(local) {
            local = clamped;
            changed = true;
        }
        if changed {
            let mut next_w = to_world(root, local);
            if let Some(prev) = prev_pos {
                let cap_frac = if rig.sole.probes().len() <= 1 {
                    Fx::from_ratio(16, 100)
                } else {
                    Fx::from_ratio(18, 100)
                };
                let step_cap = rig.l1.add(rig.l2).mul(cap_frac).max(ONE);
                let d = next_w.sub(prev);
                if d.len_sq() > step_cap.mul(step_cap) {
                    let len = d.len_sq().sqrt();
                    next_w = prev.add(d.scale(step_cap.div(len)));
                }
            }
            c.pos = next_w;
            if let Some(t) = trace.as_deref_mut() {
                t.record(AnchorReason::Reproject, self.contact, c, Some(c), false, false);
            }
            self.contact = Some(c);
            self.rebase(root, head);
        }
    }

    pub(crate) fn overstretched_stance(&self, rig: &LegRig) -> bool {
        if !self.planted() {
            return false;
        }
        let Some((local, _, _)) = self.local else {
            return false;
        };
        !rig.shin_geometry_ok(local)
    }

    pub(crate) fn blocked_landing(&self,rig:&LegRig,stance:&Stance<'_>)->bool {
        self.next_landing(rig,stance.gait,stance.cycles).is_some_and(|t|t<=ONE)
            && !rig.contact_reachable(to_local(stance.root,
                rig.sole.contact(self.goal.pos,self.goal.head,stance.floor).pos))
    }

    pub(crate) fn next_landing(&self,rig:&LegRig,gait:&Gait,cycles:Fx)->Option<Fx> {
        self.swing.then(||ONE.sub(self.progress).mul(ONE.sub(gait.duty))
            .div(self.finish_rate(rig,gait,cycles)).max(ONE))
    }

    /// A body coordinator may defer a new lift without interrupting an
    /// already committed swing. The saved phase/progress remain authoritative;
    /// a waiting foot does not construct another landing/clearance path.
    pub(crate) fn step_with_liftoff(&mut self, rig: &LegRig, s: &Stance<'_>, allow_liftoff: bool) -> Contact {
        self.step_coordinated(rig,s,allow_liftoff,false)
    }
    /// A four-leg coordinator starts the diagonal partner in the same
    /// cohort, retaining normal trajectory, cadence and terrain checks.
    pub(crate) fn step_coordinated(&mut self,rig:&LegRig,s:&Stance<'_>,allow_liftoff:bool,paired:bool)->Contact {
        self.step_supported(rig,s,allow_liftoff,paired,false)
    }

    pub(crate) fn step_supported(&mut self,rig:&LegRig,s:&Stance<'_>,allow_liftoff:bool,paired:bool,lock_anchor:bool)->Contact {
        self.step_supported_traced(rig,s,allow_liftoff,paired,lock_anchor,None)
    }

    pub(crate) fn step_supported_traced(&mut self,rig:&LegRig,s:&Stance<'_>,allow_liftoff:bool,paired:bool,lock_anchor:bool,
        trace:Option<&mut AnchorTrace>)->Contact {
        let contact=self.step_supported_inner(rig,s,allow_liftoff,paired,lock_anchor,ONE,None,None,trace);
        if !self.planted() && self.support.readiness==Readiness::Ready {self.pending_support();}
        contact
    }
    #[cfg(test)]
    pub(crate) fn step_ready_traced(&mut self,rig:&LegRig,s:&Stance<'_>,allow_liftoff:bool,paired:bool,lock_anchor:bool,
        carrying:Fx,
        surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability,
        trace:Option<&mut AnchorTrace>)->Contact {
        self.step_ready_traced_memo(rig,s,allow_liftoff,paired,lock_anchor,carrying,surface,profile,None,trace)
    }
    pub(crate) fn step_ready_traced_memo(&mut self,rig:&LegRig,s:&Stance<'_>,allow_liftoff:bool,paired:bool,lock_anchor:bool,
        carrying:Fx,
        surface:&dyn nav::vehicle::support::Surface,profile:modding::walking_terrain::Capability,
        alt_memo:Option<&AlternativeMemo>,
        trace:Option<&mut AnchorTrace>)->Contact {
        let contact=self.step_supported_inner(rig,s,allow_liftoff,paired,lock_anchor,carrying,Some((surface,profile)),alt_memo,trace);
        if !self.planted() && self.support.readiness==Readiness::Ready {self.pending_support();}
        contact
    }
    fn step_supported_inner(&mut self,rig:&LegRig,s:&Stance<'_>,allow_liftoff:bool,paired:bool,lock_anchor:bool,
        carrying:Fx,
        support:Option<(&dyn nav::vehicle::support::Surface,modding::walking_terrain::Capability)>,
        alt_memo:Option<&AlternativeMemo>,
        mut trace:Option<&mut AnchorTrace>)->Contact {
        let root = s.root;
        if !s.grounded {
            // Keep the joints where they were relative to the falling hull
            // instead of reaching for ground that no longer carries it.
            let (mut pos, dhead, normal) = *self.local.get_or_insert((rig.ankle, 0, V3::UP));
            if let Some(clamped) = rig.clamp_shin_local(pos) {
                pos = clamped;
                self.local = Some((pos, dhead, normal));
            }
            self.anchor = None;
            self.swing = false;
            self.base = root.base;
            let c = Contact {
                pos: to_world(root, pos),
                head: s.head.wrapping_add(dhead),
                normal,
            };
            self.contact = Some(c);
            return c;
        }
        let g = s.gait;
        let p = Fx::from_ratio(
            angle::norm(
                s.phase
                    .wrapping_sub(g.offset[rig.support.min(3)].wrapping_add(rig.phase_shift)),
            ),
            angle::FULL,
        );
        let requested_swing = p >= g.duty;
        let reach = rig.l1.add(rig.l2);
        let direct_pilot = alt_memo.is_some_and(|m| m.direct_pilot);
        if self.needs_reset(rig,root) {
            let edge_margin = if carrying < ONE {
                (rig.sole.width().div(Fx::from_int(8))).max(Fx::from_ratio(16, 1000))
            } else {
                Fx::from_ratio(8, 1000)
            };
            let rest = rig.sole.contact(
                to_world(root, rig.lane_target_inset(rig.ankle, edge_margin)),
                s.head.wrapping_add(rig.lane.head),
                s.floor,
            );
            let cap_mul = if rig.sole.probes().len() <= 1 {
                Fx::from_ratio(11, 10)
            } else {
                Fx::from_ratio(31, 25)
            };
            let reset_cap = Self::v_swing_max_mode(rig, g.stride, direct_pilot).mul(cap_mul);
            let ungrounded_reland = self.anchor.is_none()
                && self.local.is_some()
                && self.base.sub(root.base).len_sq() <= reset_cap.mul(reset_cap);
            if ungrounded_reland {
                let (loc_pos, _, _) = self.local.unwrap_or((rig.ankle, 0, V3::UP));
                let seated = rig.sole.contact(
                    to_world(root, loc_pos),
                    s.head.wrapping_add(rig.lane.head),
                    s.floor,
                );
                let seated_local = to_local(root, seated.pos);
                let step_ok = self
                    .contact
                    .is_none_or(|pc| seated.pos.sub(pc.pos).len_sq() <= reset_cap.mul(reset_cap));
                if step_ok
                    && rig.contact_reachable(seated_local)
                    && rig.shin_ok_at(seated_local)
                {
                    if let Some(t) = trace.as_deref_mut() {
                        t.record(AnchorReason::Reset, self.contact, seated, Some(seated), false, true);
                    }
                    self.anchor = Some(seated);
                    self.pending_support();
                    self.from = seated;
                    self.goal = seated;
                    self.swing = false;
                    self.progress = ZERO;
                    self.cadence = ZERO;
                    self.pivot = None;
                    self.ledge_mode = None;
                    self.stance_age = 64;
                } else if let Some(pc) = self.contact {
                    self.contact = Some(pc);
                    self.recover_to(rest);
                    self.clearance = rig
                        .sole_clearance_checked(
                            root,
                            self.from,
                            self.goal,
                            g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),
                            s.floor,
                            support.map(|(_, profile)| profile),
                        )
                        .min(reach)
                        .min(MAX_CLEARANCE);
                    self.ledge_mode = Some(should_use_ledge(
                        self.from.pos.y,
                        self.goal.pos.y,
                        self.clearance,
                        false,
                    ));
                    if let Some(t) = trace.as_deref_mut() {
                        t.record(AnchorReason::Reset, Some(pc), rest, Some(pc), false, false);
                    }
                } else {
                    if let Some(t) = trace.as_deref_mut() {
                        t.record(AnchorReason::Reset, self.contact, rest, Some(rest), false, true);
                    }
                    self.anchor = Some(rest);
                    self.pending_support();
                    self.from = rest;
                    self.goal = rest;
                    self.swing = false;
                    self.progress = ZERO;
                    self.cadence = ZERO;
                    self.pivot = None;
                    self.ledge_mode = None;
                    self.stance_age = 64;
                }
            } else {
                if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::Reset,self.contact,rest,Some(rest),self.planted(),true);}
                self.anchor = Some(rest);
                self.pending_support();
                self.from = rest;
                self.goal = rest;
                self.swing = false;
                self.progress = ZERO;
                self.cadence = ZERO;
                self.pivot = None;
                self.ledge_mode = None;
                self.stance_age = 64;
            }
        }
        // Old snapshots may contain an idle zero-progress synthetic swing.
        // It never left its anchor and can start a real step without a pop.
        if self.swing && self.progress == ZERO && self.cadence == ZERO {
            self.swing = false;
        }
        let was_planted_before = self.planted();
        let anchor = self.anchor.unwrap_or(self.from);
        if !requested_swing && !self.swing { self.progress = ZERO; }
        let multiped_cruise_overdue = rig.lane.head != 0
            && s.linear.len_sq() > Fx::from_ratio(1, 16)
            && s.linear.len_sq() <= Fx::from_int(6)
            && s.angular.abs() < angle::FULL / 72;
        let overdue_phase = (carrying < ONE || multiped_cruise_overdue)
            && !self.swing
            && self.from.pos != self.goal.pos
            && Fx::from_int(i32::from(self.stance_age)).mul(s.cycles) >= g.duty;
        let phase_lift = paired || (requested_swing && self.progress < ONE) || overdue_phase;
        let urgent_lift = !phase_lift
            && allow_liftoff
            && !self.swing
            && s.cycles > ZERO
            && self.lift_urgent_at(
                rig,
                s,
                support.map_or(Fx::from_ratio(98, 100), |(_, p)| {
                    Fx::from_ratio(p.stance_reach_pct, 100)
                }),
                carrying,
            );
        let octo_micro_hold = rig.lane.head != 0
            && !urgent_lift
            && self.ready()
            && s.linear.len_sq() <= Fx::from_ratio(1, 25)
            && s.angular.abs() <= angle::FULL / 360
            && {
                let loc = to_local(root, anchor.pos);
                let dx = loc.x.sub(rig.ankle.x);
                let dz = loc.z.sub(rig.ankle.z);
                dx.mul(dx).add(dz.mul(dz)) <= Fx::from_ratio(64, 25)
            };
        let started = allow_liftoff
            && !self.swing
            && s.cycles > ZERO
            && !octo_micro_hold
            && (phase_lift || urgent_lift);
        if started {
            let gov_cycles = self.governed_cycles(rig, g, s.cycles);
            self.from = anchor;
            self.progress = ZERO;
            self.cadence = gov_cycles;
            self.pivot = None;
            self.stance_age = 0;
            self.swing = true;
            // Predict one complete swing plus half the next stance (Raibert
            // mid-stance linear + yaw preview + bounded centrifugal `v x omega`).
            let swing_frac = ONE.sub(g.duty);
            let stance_half = g.duty.mul(Fx::from_ratio(1, 2));
            let stance_rate = s
                .cycles
                .max(gov_cycles.mul(Fx::from_ratio(1, 2)))
                .max(MILLI);
            let lead_swing =
                |v: i128| v * i128::from(swing_frac.raw()) / i128::from(gov_cycles.raw());
            let lead_stance =
                |v: i128| v * i128::from(stance_half.raw()) / i128::from(stance_rate.raw());
            let lead = |v: i128| lead_swing(v) + lead_stance(v);
            let frac = stance_half.add(swing_frac);
            let far = [s.linear.x, s.linear.y, s.linear.z].map(|c| lead(i128::from(c.raw())));
            let limit = i128::from(frac.mul(g.stride).mul(Fx::from_int(2)).raw()).max(0);
            let widest = far.iter().map(|c| c.abs()).max().unwrap_or(0);
            let ahead = far.map(|c| {
                Fx(if widest > limit {
                    c * limit / widest
                } else {
                    c
                } as i64)
            });
            let half = i128::from(angle::FULL / 2);
            let yaw = (lead(i128::from(s.angular) << 32) >> 32).clamp(-half, half) as i32;
            let omega_rad = Fx::from_int(s.angular.clamp(-angle::QUARTER, angle::QUARTER))
                .mul(Fx::from_ratio(3, 31291));
            let lead_rate = s.cycles.max(gov_cycles);
            let half_ts = g
                .duty
                .div(lead_rate.max(Fx::from_ratio(1, 80)))
                .min(Fx::from_int(20))
                .mul(Fx::from_ratio(1, 2));
            let cent_cap = reach
                .mul(Fx::from_ratio(1, 8))
                .min(g.stride.mul(Fx::from_ratio(1, 4)));
            let v_fwd = s.linear.dot(root.x).max(Fx::from_int(-64)).min(Fx::from_int(64));
            let v_lat = s.linear.dot(root.z).max(Fx::from_int(-64)).min(Fx::from_int(64));
            let cent_x = half_ts.mul(v_lat.mul(omega_rad)).max(cent_cap.neg()).min(cent_cap);
            let cent_z = half_ts
                .mul(v_fwd.mul(omega_rad))
                .neg()
                .max(cent_cap.neg())
                .min(cent_cap);
            let cent_world = if rig.lane.head == 0 {
                root.x.scale(cent_x).add(root.z.scale(cent_z))
            } else {
                V3::ZERO
            };
            let ankle = to_world(root, rig.ankle).sub(root.base);
            let at_base = root
                .base
                .add(V3::new(ahead[0], ahead[1], ahead[2]))
                .add(turned(ankle, yaw));
            let at = at_base.add(cent_world);
            let until_landing = ONE.sub(g.duty);
            let land_lead =
                |v: i128| v * i128::from(until_landing.raw()) / i128::from(gov_cycles.raw());
            let raw_trav = [s.linear.x, s.linear.y, s.linear.z]
                .map(|c| land_lead(i128::from(c.raw())));
            let trav_lim = i128::from(until_landing.mul(g.stride).mul(Fx::from_int(2)).raw()).max(0);
            let trav_wide = raw_trav.iter().map(|c| c.abs()).max().unwrap_or(0);
            let trav = raw_trav.map(|c| {
                Fx(if trav_wide > trav_lim {
                    c * trav_lim / trav_wide
                } else {
                    c
                } as i64)
            });
            let travel = V3::new(trav[0], trav[1], trav[2]);
            let use_yaw_frame = (carrying < ONE
                || (rig.lane.head == 0
                    && (rig.lane.min[0] != Fx::MIN || rig.lane.max[0] != Fx::MAX)))
                && !support.is_some_and(|(_, p)| p.real_foot_supports);
            let yaw_land = if use_yaw_frame {
                (land_lead(i128::from(s.angular) << 32) >> 32).clamp(-half, half) as i32
            } else {
                0
            };
            let mut land_frame = *root;
            land_frame.base = root.base.add(travel);
            if yaw_land != 0 {
                land_frame.x = turned(root.x, yaw_land);
                land_frame.y = turned(root.y, yaw_land);
                land_frame.z = turned(root.z, yaw_land);
            }
            let foot_head = s.head.wrapping_add(rig.lane.head);
            let edge_margin = if carrying < ONE {
                (rig.sole.width().div(Fx::from_int(8))).max(Fx::from_ratio(16, 1000))
            } else {
                Fx::from_ratio(8, 1000)
            };
            let mut cand_at = to_world(
                &land_frame,
                rig.lane_target_inset(to_local(&land_frame, at), edge_margin),
            );
            let (mut goal_cand, _, mut nom_min_h, mut nom_max_h) =
                rig.sole.contact_with_relief(cand_at, foot_head, s.floor);
            let cliff_jump = g.lift.mul(Fx::from_int(3)).max(Fx::from_int(9));
            if cent_world.len_sq() > ZERO
                && goal_cand.pos.y.sub(self.from.pos.y).abs() > cliff_jump
            {
                let landed_base = to_world(
                    &land_frame,
                    rig.lane_target_inset(to_local(&land_frame, at_base), edge_margin),
                );
                let (base_cand, _, b_min_h, b_max_h) =
                    rig.sole.contact_with_relief(landed_base, foot_head, s.floor);
                if base_cand.pos.y.sub(self.from.pos.y).abs()
                    < goal_cand.pos.y.sub(self.from.pos.y).abs()
                {
                    cand_at = landed_base;
                    goal_cand = base_cand;
                    nom_min_h = b_min_h;
                    nom_max_h = b_max_h;
                }
            }
            if let Some(tucked) = rig.tuck_cliff_foothold(
                &land_frame,
                foot_head,
                self.from,
                cand_at,
                goal_cand,
                nom_min_h,
                nom_max_h,
                s.floor,
                support,
            ) {
                goal_cand = tucked;
            }
            self.goal = goal_cand;
            if let Some(t) = trace.as_deref_mut() {
                if urgent_lift {
                    t.lift_urgent_count = t.lift_urgent_count.saturating_add(1);
                    t.record(
                        AnchorReason::LiftUrgent,
                        Some(anchor),
                        self.goal,
                        Some(anchor),
                        true,
                        false,
                    );
                } else {
                    t.lift_phase_count = t.lift_phase_count.saturating_add(1);
                    t.record(
                        AnchorReason::LiftPhase,
                        Some(anchor),
                        self.goal,
                        Some(anchor),
                        true,
                        false,
                    );
                }
            }
            self.clearance = rig.sole_clearance_checked(
                root,
                self.from,
                self.goal,
                g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),
                s.floor,
                support.map(|(_,profile)|profile),
            ).min(reach).min(MAX_CLEARANCE);
            let moving_recovery = self.support.reason == SupportReason::Moving;
            self.ledge_mode = Some(should_use_ledge(
                self.from.pos.y,
                self.goal.pos.y,
                self.clearance,
                moving_recovery,
            ));
        }
        let target = if self.swing {
            let span = ONE.sub(g.duty).max(MILLI);
            let prev_progress = self.progress;
            let prev_airborne_pos = self
                .contact
                .map_or_else(|| self.swing_position(prev_progress), |c| c.pos);
            let progress_step = if !started {
                let level_turn = !rig.emergency_swing
                    && rig.min_swing_ticks == 3
                    && s.angular.abs() >= 384
                    && s.root.y.y >= Fx::from_ratio(995, 1000)
                    && self.goal.pos.y.sub(self.from.pos.y).abs() <= MILLI;
                let step = if level_turn {
                    self.cadence
                        .max(s.cycles)
                        .div(span)
                        .min(Fx::from_ratio(9, 20))
                        .max(Fx::from_ratio(1, 40))
                } else {
                    let rate = self.finish_rate(rig, g, s.cycles);
                    let mut step = rate.div(span);
                    let eff_min_ticks =
                        Self::effective_min_swing_ticks(rig, self.cadence.max(s.cycles));
                    if !rig.emergency_swing && eff_min_ticks > 1 {
                        let max_step = ONE
                            .div(Fx::from_int(eff_min_ticks as i32))
                            .add(Fx(16))
                            .max(MILLI);
                        step = step.min(max_step);
                    }
                    step
                };
                self.progress = self.progress.add(step).min(ONE);
                step
            } else {
                ZERO
            };
            let (landing,_)=self.landing_forecast(rig,root,s.linear,s.angular,s.cycles,g);
            let full_reach = reach;
            let reach=reach.mul(Fx::from_ratio(98,100));
            let step_profile=support.map(|(_,profile)|profile);
            let mid_x=rig.hip.x.max(rig.lane.min[0]).min(rig.lane.max[0]);
            let check_mid_fold=rig.sole.max_y_abs()>ONE;
            let keep_reach = full_reach.mul(Fx::from_ratio(992, 1000));
            let fits_with = |c: Contact, r_lim: Fx| {
                let local = to_local(&landing, c.pos);
                let lane_tol = Fx::from_ratio(1, 16);
                rig.lane_target(local).sub(local).len_sq() <= lane_tol.mul(lane_tol)
                    && rig.contact_reachable(local)
                    && (!check_mid_fold || rig.contact_reachable(V3::new(mid_x, local.y, local.z)))
                    && local.sub(rig.hip).len_sq() <= r_lim.mul(r_lim)
                    && support.is_none_or(|(_, profile)| {
                        rig.step_sole_climbable(&landing, c, s.floor, profile)
                    })
            };
            let fits = |c: Contact| fits_with(c, reach);
            let q0 = self.progress;
            let e0 = swing_ease(q0);
            let allow_mid_refit = prev_progress < Fx::from_ratio(60, 100) && e0 < Fx::from_ratio(95, 100);
            let fits_cur_goal = |g_cand: Contact| {
                if allow_mid_refit {
                    fits_with(g_cand, reach)
                } else {
                    fits_with(g_cand, keep_reach)
                }
            };
            let old_goal = self.goal;
            let foot_head_now = s.head.wrapping_add(rig.lane.head);
            let max_yaw = Self::heading_limit();
            let align_airborne_head = (carrying < ONE
                || (rig.lane.head == 0
                    && (rig.lane.min[0] != Fx::MIN || rig.lane.max[0] != Fx::MAX)))
                && !support.is_some_and(|(_, p)| p.real_foot_supports);
            if !started
                && align_airborne_head
                && angle::diff(self.goal.head, foot_head_now).abs() > max_yaw / 2
            {
                let checked_ready =
                    self.placement_checked == Some(self.goal) && self.placement_frame == 0;
                let aligned_head = angle::norm(foot_head_now);
                let fitted = rig.sole.contact(self.goal.pos, aligned_head, s.floor);
                let head_goal = if checked_ready && self.goal.normal != fitted.normal {
                    let y = rig.sole.height(self.goal.pos, aligned_head, self.goal.normal, s.floor);
                    Contact {
                        pos: V3::new(self.goal.pos.x, y, self.goal.pos.z),
                        head: aligned_head,
                        normal: self.goal.normal,
                    }
                } else {
                    fitted
                };
                if self.retarget_mode(
                    rig,
                    g,
                    s.floor,
                    prev_progress,
                    progress_step,
                    head_goal,
                    None,
                    true,
                    direct_pilot,
                    None,
                    trace.as_deref_mut(),
                ) && checked_ready
                {
                    self.placement_checked = Some(self.goal);
                }
            }
            let goal_step_rejected=support.is_some_and(|(_,profile)|!rig.step_sole_climbable(&landing,self.goal,s.floor,profile));
            if !fits_cur_goal(self.goal) {
                let neutral=rig.sole.contact(to_world(&landing,rig.lane_target(rig.ankle)),self.goal.head,s.floor);
                let bracket=if fits(neutral) {
                    Some((neutral,self.goal))
                } else if support.is_some_and(|(_,profile)|!rig.step_sole_climbable(&landing,neutral,s.floor,profile)) {
                    let (cands,len)=rig.retracted_candidates();
                    cands[..len]
                        .iter()
                        .map(|&local|rig.sole.contact(to_world(&landing,local),self.goal.head,s.floor))
                        .find(|&c|fits(c))
                        .map(|retracted|(retracted,neutral))
                } else {
                    None
                };
                if let Some((mut good,mut bad))=bracket {
                    for _ in 0..8 {
                        let middle=rig.sole.contact(good.pos.add(bad.pos).scale(Fx::from_ratio(1,2)),self.goal.head,s.floor);
                        if fits(middle) {good=middle;} else {bad=middle;}
                    }
                    let new_clr = goal_step_rejected.then(|| {
                        rig.sole_clearance_checked(
                            &landing,
                            self.from,
                            good,
                            g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),
                            s.floor,
                            step_profile,
                        )
                        .min(reach)
                        .min(MAX_CLEARANCE)
                    });
                    self.retarget_mode(
                        rig,
                        g,
                        s.floor,
                        prev_progress,
                        progress_step,
                        good,
                        new_clr,
                        false,
                        direct_pilot,
                        None,
                        trace.as_deref_mut(),
                    );
                }
            }
            let failed_frame_changed=self.placement_frame!=0 && self.placement_frame!=Self::placement_stamp(&landing,s.head);
            let goal_retracted_late=!allow_mid_refit && self.goal!=old_goal;
            if (allow_mid_refit || !fits(self.goal) || goal_retracted_late) && (self.placement_checked!=Some(self.goal) || failed_frame_changed) {
                if let Some((surface,profile))=support {
                    let coverage=Self::support_count(rig,self.goal,surface,profile);
                    let cliff_tuck = if allow_mid_refit || coverage.is_none() || !fits(self.goal) {
                        let (g_min_h, g_max_h) =
                            rig.sole.probe_floor_bounds(self.goal.pos, self.goal.head, s.floor);
                        rig.tuck_cliff_foothold(
                            &landing,
                            self.goal.head,
                            self.from,
                            self.goal.pos,
                            self.goal,
                            g_min_h,
                            g_max_h,
                            s.floor,
                            Some((surface, profile)),
                        )
                        .filter(|&c| fits(c))
                    } else {
                        None
                    };
                    if let Some(goal) = cliff_tuck {
                        if goal != self.goal {
                            let new_clr = rig
                                .sole_clearance_checked(
                                    &landing,
                                    self.from,
                                    goal,
                                    g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),
                                    s.floor,
                                    Some(profile),
                                )
                                .min(reach)
                                .min(MAX_CLEARANCE);
                            self.retarget_mode(
                                rig,
                                g,
                                s.floor,
                                prev_progress,
                                progress_step,
                                goal,
                                Some(new_clr),
                                false,
                                direct_pilot,
                                Some(AnchorReason::SupportAlternative),
                                trace.as_deref_mut(),
                            );
                        }
                    } else if coverage.is_none() || !fits(self.goal) {
                        let goal_step_ok=rig.step_sole_climbable(&landing,self.goal,s.floor,profile);
                        let low_ready_drop=coverage.is_some() && goal_step_ok && {
                            let two_vox=Fx::from_int(2).div(landing.scale.max(MILLI));
                            to_local(&landing,self.goal.pos).y<rig.ankle.y.sub(two_vox)
                        };
                        let goal_fits=fits(self.goal);
                        let alternative=self
                            .ready_alternative_memo(rig,&landing,s.head,self.goal,surface,s.floor,profile,alt_memo)
                            .filter(|&c|fits(c))
                            .or_else(|| {
                                if !allow_mid_refit && goal_fits && !goal_retracted_late {
                                    return None;
                                }
                                let cand=self.rim_alternative_memo(rig,&landing,s.head,self.goal,surface,s.floor,profile,alt_memo)?;
                                if !allow_mid_refit && goal_fits {
                                    let two_vox=Fx::from_int(2).div(landing.scale.max(MILLI));
                                    let dx=cand.pos.x.sub(self.goal.pos.x).abs();
                                    let dz=cand.pos.z.sub(self.goal.pos.z).abs();
                                    if dx>two_vox || dz>two_vox {
                                        return None;
                                    }
                                }
                                if low_ready_drop {
                                    let two_vox=Fx::from_int(2).div(landing.scale.max(MILLI));
                                    (cand.pos.y>self.goal.pos.y.add(two_vox)).then_some(cand)
                                } else {
                                    Some(cand)
                                }
                            });
                        if let Some(goal)=alternative {
                            let old_valid = coverage.is_some() && fits(self.goal);
                            if !old_valid || Self::support_count(rig,goal,surface,profile).is_some_and(|better|coverage.is_some_and(|n|better>n)) {
                                let new_clr=rig.sole_clearance_checked(&landing,self.from,goal,g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),s.floor,Some(profile)).min(reach).min(MAX_CLEARANCE);
                                self.retarget_mode(
                                    rig,
                                    g,
                                    s.floor,
                                    prev_progress,
                                    progress_step,
                                    goal,
                                    Some(new_clr),
                                    old_valid,
                                    direct_pilot,
                                    Some(AnchorReason::SupportAlternative),
                                    trace.as_deref_mut(),
                                );
                            }
                        }
                    }
                    self.placement_checked=Some(self.goal);
                    self.placement_frame=if fits(self.goal) && Self::ready_at(rig,self.goal,surface,profile) {0}else{Self::placement_stamp(&landing,s.head)};
                }
            }
            if lock_anchor {
                let goal_local=to_local(&landing,self.goal.pos);
                if goal_local.y<rig.ankle.y && !rig.contact_reachable(goal_local) {
                    let solved=rig.contact_ankle(rig.lane_target(goal_local));
                    if solved.y.sub(goal_local.y)>g.lift {
                        let mut env_goal = self.goal;
                        env_goal.pos = to_world(&landing, solved);
                        self.retarget_mode(
                            rig,
                            g,
                            s.floor,
                            prev_progress,
                            progress_step,
                            env_goal,
                            None,
                            false,
                            direct_pilot,
                            Some(AnchorReason::GoalEnvelope),
                            trace.as_deref_mut(),
                        );
                    }
                }
            }
            let step_guard=support.map(|(_,profile)|(root,profile));
            if started && lock_anchor {
                let gov_step = self.governed_cycles(rig, g, s.cycles).div(span);
                self.fit_takeoff(rig,root,gov_step,s.floor,step_guard);
            }
            let mut q=self.progress;
            if !started && q < ONE {
                let probe_q = q.add(progress_step.mul(Fx::from_ratio(1, 2))).min(ONE);
                let probe_c = self.from.lerp(self.goal, swing_ease(probe_q));
                let probe_pos = self.swing_position(probe_q);
                let riser_top = rig.sole.height(probe_pos, probe_c.head, probe_c.normal, s.floor);
                if probe_pos.y.add(MILLI) < riser_top {
                    let raised = Contact {
                        pos: V3::new(probe_pos.x, riser_top, probe_pos.z),
                        ..probe_c
                    };
                    if step_guard.is_none_or(|(r, p)| rig.step_sole_climbable(r, raised, s.floor, p)) {
                        let credit = self
                            .from
                            .pos
                            .y
                            .sub(self.goal.pos.y)
                            .max(ZERO)
                            .mul(Fx::from_ratio(1, 2));
                        let margin = g
                            .lift
                            .mul(Fx::from_ratio(1, 2))
                            .max(ONE.div(root.scale.max(MILLI)));
                        let base_top = self.from.pos.y.max(self.goal.pos.y);
                        let target_clr = riser_top
                            .sub(base_top)
                            .max(ZERO)
                            .add(margin)
                            .add(credit)
                            .min(full_reach)
                            .min(MAX_CLEARANCE);
                        if target_clr > self.clearance {
                            let boost_step = g.lift.mul(Fx::from_ratio(3, 4)).max(Fx::from_int(3));
                            self.clearance = self
                                .clearance
                                .add(target_clr.sub(self.clearance).min(boost_step));
                        }
                    }
                }
            }
            let cap_mul = if rig.sole.probes().len() <= 1 {
                Fx::from_ratio(11, 10)
            } else {
                Fx::from_ratio(31, 25)
            };
            let step_cap = Self::v_swing_max_mode(rig, g.stride, direct_pilot).mul(cap_mul);
            let (mut contact,waiting)=self.swing_contact_checked(rig,q,s.floor,step_guard);
            if waiting && !started && q < ONE {
                // Slow progress while waiting behind an unclimbable sheer wall.
                self.progress = prev_progress.add(progress_step.div(Fx::from_int(4))).min(ONE);
                q = self.progress;
                contact = self.swing_contact_checked(rig,q,s.floor,step_guard).0;
            }
            if !started && align_airborne_head && q < ONE {
                let rel_head = angle::diff(contact.head, foot_head_now);
                if rel_head.abs() > max_yaw {
                    contact.head =
                        angle::norm(foot_head_now.wrapping_add(rel_head.clamp(-max_yaw, max_yaw)));
                    let h_adj =
                        rig.sole.height(contact.pos, contact.head, contact.normal, s.floor);
                    contact.pos.y = contact.pos.y.max(h_adj);
                }
            }
            let min_early_q = if !rig.emergency_swing && rig.min_swing_ticks >= 2 {
                ONE.sub(ONE.div(Fx::from_int((rig.min_swing_ticks as i32).saturating_mul(2))))
                    .max(Fx::from_ratio(85, 100))
            } else {
                Fx::from_ratio(85, 100)
            };
            let mut early_planted = false;
            if !started && !waiting && q >= min_early_q && q < ONE {
                if let Some((surface, profile)) = support {
                    let prev_arc_pos = self.swing_position(prev_progress);
                    let raw_arc_pos = self.swing_position(q);
                    let descending = prev_arc_pos.y.add(MILLI) >= raw_arc_pos.y;
                    let sole_gap =
                        Fx::from_ratio(profile.sole_gap_mm, i32::from(voxel::unit::WORLD_MM));
                    let vox_half = ONE.div(root.scale.max(MILLI)).mul(Fx::from_ratio(1, 2));
                    let surface_y =
                        rig.sole.height(contact.pos, contact.head, contact.normal, s.floor);
                    let elevated_shelf = surface_y > self.from.pos.y.add(sole_gap)
                        || surface_y > self.goal.pos.y.add(sole_gap);
                    let rem_dx = contact.pos.x.sub(self.goal.pos.x);
                    let rem_dz = contact.pos.z.sub(self.goal.pos.z);
                    let rem_xz_cap = if elevated_shelf {
                        rig.sole.width().mul(Fx::from_ratio(3, 4)).max(ONE)
                    } else {
                        rig.sole.width().mul(Fx::from_ratio(1, 2)).max(ONE)
                    };
                    let near_goal_xz =
                        rem_dx.mul(rem_dx).add(rem_dz.mul(rem_dz)) <= rem_xz_cap.mul(rem_xz_cap);
                    let allow_early = descending
                        && near_goal_xz
                        && (elevated_shelf || q >= Fx::from_ratio(94, 100));
                    let touch_tol = if elevated_shelf {
                        sole_gap.add(vox_half)
                    } else {
                        sole_gap
                    };
                    if allow_early && raw_arc_pos.y <= surface_y.add(touch_tol) {
                        let mut cand = Contact {
                            pos: V3::new(contact.pos.x, surface_y, contact.pos.z),
                            ..contact
                        };
                        if !Self::ready_at(rig, cand, surface, profile) {
                            cand = rig.sole.contact(contact.pos, contact.head, s.floor);
                        }
                        let cand_local = to_local(root, cand.pos);
                        let biped_side_ok = if rig.lane.min[0] == Fx::MIN
                            && rig.lane.max[0] == Fx::MAX
                            && rig.ankle.z != ZERO
                        {
                            cand_local.z.abs() >= rig.ankle.z.abs()
                                && cand_local.z.raw().signum() == rig.ankle.z.raw().signum()
                        } else {
                            true
                        };
                        let lane_tol = Fx::from_ratio(1, 16);
                        if biped_side_ok
                            && cand.pos.sub(prev_airborne_pos).len_sq() <= step_cap.mul(step_cap)
                            && angle::diff(cand.head, foot_head_now).abs() <= max_yaw
                            && rig.lane_target(cand_local).sub(cand_local).len_sq()
                                <= lane_tol.mul(lane_tol)
                            && rig.contact_reachable(cand_local)
                            && (!check_mid_fold
                                || rig.contact_reachable(V3::new(
                                    mid_x,
                                    cand_local.y,
                                    cand_local.z,
                                )))
                            && cand_local.sub(rig.hip).len_sq() <= reach.mul(reach)
                            && rig.contact_ankle(cand_local).sub(cand_local).len_sq()
                                <= MILLI.mul(MILLI)
                            && rig.step_sole_climbable(root, cand, s.floor, profile)
                            && Self::ready_at(rig, cand, surface, profile)
                        {
                            contact = cand;
                            self.goal = contact;
                            self.anchor = Some(contact);
                            self.pending_support();
                            self.swing = false;
                            self.progress = ONE;
                            self.cadence = ZERO;
                            self.pivot = None;
                            self.ledge_mode = None;
                            self.stance_age = 0;
                            early_planted = true;
                        }
                    }
                }
            }
            if early_planted {
                // Admitted clean early touchdown onto Ready climbable shelf;
                // caller runs `assess_support_memo` on the newly planted foot.
            } else if q >= ONE && waiting {
                let mut goal=self.goal;
                goal.pos.y=rig.sole.height(goal.pos,goal.head,goal.normal,s.floor);
                if let Some((_,profile))=support {
                    if !rig.step_sole_climbable(root,goal,s.floor,profile) {
                        goal=rig.retracted_neutral(root,self.goal.head,s.floor,profile);
                    }
                    if !rig.step_sole_climbable(root,contact,s.floor,profile)
                        || !rig.shin_ok_at(to_local(root, contact.pos))
                    {
                        let base_from = self.contact.unwrap_or(self.from);
                        let from_h = rig.sole.height(
                            base_from.pos,
                            base_from.head,
                            base_from.normal,
                            s.floor,
                        );
                        let safe_from = Contact {
                            pos: V3::new(
                                base_from.pos.x,
                                if from_h.sub(base_from.pos.y) <= step_cap.mul(Fx::from_ratio(1, 2)) {
                                    base_from.pos.y.max(from_h)
                                } else {
                                    base_from.pos.y
                                },
                                base_from.pos.z,
                            ),
                            ..base_from
                        };
                        contact = safe_from;
                    }
                }
                if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::LandingBlocked,self.contact,goal,Some(contact),false,false);}
                self.contact=Some(contact);
                self.recover_to(goal);
                self.clearance=rig.sole_clearance_checked(root,self.from,self.goal,
                    g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),s.floor,step_profile).min(reach).min(MAX_CLEARANCE);
                self.ledge_mode = Some(should_use_ledge(
                    self.from.pos.y,
                    self.goal.pos.y,
                    self.clearance,
                    self.support.reason == SupportReason::Moving,
                ));
            } else if q >= ONE {
                // Keep the selected sole plane. Re-running the least-squares
                // slope here would discard a source-checked horizontal landing.
                contact.pos.y=rig.sole.height(contact.pos,contact.head,contact.normal,s.floor);
                if let Some((_,profile))=support.filter(|(_,profile)|!rig.step_sole_climbable(root,contact,s.floor,*profile)) {
                    let foot_head=s.head.wrapping_add(rig.lane.head);
                    let mut retry_goal=rig.retracted_neutral(root,foot_head,s.floor,profile);
                    let prev_c = self.contact.unwrap_or(self.from);
                    let safe_from = Contact {
                        pos: prev_airborne_pos,
                        ..prev_c
                    };
                    let retry_local=to_local(root,retry_goal.pos);
                    if retry_goal.pos.y<safe_from.pos.y && !rig.contact_reachable(retry_local) {
                        retry_goal.pos=to_world(root,rig.contact_ankle(retry_local));
                    }
                    if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::LandingBlocked,self.contact,retry_goal,Some(safe_from),false,false);}
                    self.contact=Some(safe_from);
                    self.recover_to(retry_goal);
                    self.clearance=rig.sole_clearance_checked(root,self.from,self.goal,
                        g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),s.floor,Some(profile)).min(reach).min(MAX_CLEARANCE);
                    self.ledge_mode = Some(should_use_ledge(
                        self.from.pos.y,
                        self.goal.pos.y,
                        self.clearance,
                        self.support.reason == SupportReason::Moving,
                    ));
                    contact=safe_from;
                } else {
                    let local = to_local(root, contact.pos);
                    let solved = rig.contact_ankle(if lock_anchor {local} else {rig.lane_target(local)});
                    let d_touch = contact.pos.sub(prev_airborne_pos);
                    if solved.sub(local).len_sq() <= MILLI.mul(MILLI)
                        && d_touch.len_sq() <= step_cap.mul(step_cap)
                    {
                        self.goal = contact;
                        self.anchor = Some(contact);
                        self.pending_support();
                        self.swing = false;
                        self.cadence = ZERO;
                        self.pivot = None;
                        self.ledge_mode = None;
                        self.stance_age = 0;
                    } else if solved.sub(local).len_sq() <= MILLI.mul(MILLI) {
                        let len = d_touch.len_sq().sqrt();
                        let stepped_pos = prev_airborne_pos.add(d_touch.scale(step_cap.div(len)));
                        let descend_goal = contact;
                        contact = Contact {
                            pos: stepped_pos,
                            ..descend_goal
                        };
                        self.from = contact;
                        self.goal = descend_goal;
                        self.progress = ZERO;
                        self.pivot = None;
                        self.clearance = ZERO;
                        self.ledge_mode = Some(false);
                        self.cadence = self.governed_cycles(rig, g, self.cadence.max(s.cycles));
                    } else {
                        let proposed=contact;
                        let safe_solved = rig.clamp_shin_local(solved).unwrap_or(solved);
                        contact.pos = to_world(root, safe_solved);
                        let under =
                            rig.sole.height(contact.pos, contact.head, contact.normal, s.floor);
                        if under > contact.pos.y
                            && under.sub(contact.pos.y) <= step_cap.mul(Fx::from_ratio(1, 2))
                        {
                            let raised = V3::new(contact.pos.x, under, contact.pos.z);
                            if rig.shin_ok_at(to_local(root, raised)) {
                                contact.pos = raised;
                            }
                        }
                        let d_step = contact.pos.sub(prev_airborne_pos);
                        if d_step.len_sq() > step_cap.mul(step_cap) {
                            let len = d_step.len_sq().sqrt();
                            contact.pos = prev_airborne_pos.add(d_step.scale(step_cap.div(len)));
                        }
                        if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::LandingRejected,self.contact,proposed,Some(contact),false,false);}
                        self.from = contact;
                        let foot_head = s.head.wrapping_add(rig.lane.head);
                        let mut retry_goal = if let Some((_,profile)) = support {
                            rig.retracted_neutral(root, foot_head, s.floor, profile)
                        } else {
                            rig.sole.contact(to_world(root, rig.lane_target(rig.ankle)), foot_head, s.floor)
                        };
                        let retry_local = to_local(root, retry_goal.pos);
                        if retry_goal.pos.y < contact.pos.y && !rig.contact_reachable(retry_local) {
                            retry_goal.pos = to_world(root, rig.contact_ankle(retry_local));
                        }
                        self.goal = retry_goal;
                        self.progress = ZERO;
                        self.pivot = None;
                        self.clearance = rig.sole_clearance_checked(
                            root,
                            self.from,
                            self.goal,
                            g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),
                            s.floor,
                            support.map(|(_, profile)| profile),
                        ).min(reach).min(MAX_CLEARANCE);
                        self.ledge_mode = Some(should_use_ledge(
                            self.from.pos.y,
                            self.goal.pos.y,
                            self.clearance,
                            self.support.reason == SupportReason::Moving,
                        ));
                        self.cadence = self.governed_cycles(rig, g, self.cadence.max(s.cycles));
                    }
                }
            } else {
                if !self.departing() {
                    let local = to_local(root, contact.pos);
                    if !rig.contact_reachable(local) {
                        let solved_l = rig.contact_ankle(local);
                        contact.pos = to_world(root, solved_l);
                        let under = rig.sole.height(contact.pos, contact.head, contact.normal, s.floor);
                        if under > contact.pos.y
                            && under.sub(contact.pos.y) <= step_cap.mul(Fx::from_ratio(1, 2))
                        {
                            let raised_w = V3::new(contact.pos.x, under, contact.pos.z);
                            if rig.shin_ok_at(to_local(root, raised_w)) {
                                contact.pos = raised_w;
                            }
                        }
                    }
                }
                let local = to_local(root, contact.pos);
                if let Some(clamped_y_local) = rig.clamp_shin_local(local) {
                    let clamped_w = to_world(root, clamped_y_local);
                    let under_clamped =
                        rig.sole.height(clamped_w, contact.head, contact.normal, s.floor);
                    if clamped_w.y.add(MILLI) >= under_clamped {
                        contact.pos = V3::new(
                            clamped_w.x,
                            clamped_w.y.max(under_clamped),
                            clamped_w.z,
                        );
                    } else {
                        let held_prev = self.contact.unwrap_or(self.from);
                        let under_prev = rig.sole.height(
                            held_prev.pos,
                            contact.head,
                            contact.normal,
                            s.floor,
                        );
                        let cand_prev = V3::new(
                            held_prev.pos.x,
                            if under_prev.sub(held_prev.pos.y) <= step_cap.mul(Fx::from_ratio(1, 2)) {
                                under_prev.max(held_prev.pos.y)
                            } else {
                                held_prev.pos.y
                            },
                            held_prev.pos.z,
                        );
                        if rig.shin_geometry_ok(to_local(root, cand_prev)) {
                            contact.pos = cand_prev;
                        } else if let Some(low_prev) = rig.clamp_shin_local(to_local(root, cand_prev)) {
                            contact.pos = to_world(root, low_prev);
                        } else {
                            contact.pos = clamped_w;
                        }
                        if !started && q < ONE {
                            self.progress =
                                prev_progress.add(progress_step.div(Fx::from_int(4))).min(ONE);
                        }
                    }
                }
            }
            let prev_near_hull = to_local(root, prev_airborne_pos).sub(rig.hip).len_sq()
                <= reach.mul(reach).mul(Fx::from_int(4));
            if self.swing && prev_near_hull {
                let d_step = contact.pos.sub(prev_airborne_pos);
                if d_step.len_sq() > step_cap.mul(step_cap) {
                    let len = d_step.len_sq().sqrt();
                    let capped = prev_airborne_pos.add(d_step.scale(step_cap.div(len)));
                    let under_cap =
                        rig.sole.height(capped, contact.head, contact.normal, s.floor);
                    let climb_cap = under_cap <= capped.y.add(MILLI)
                        || (under_cap.sub(capped.y) <= step_cap.mul(Fx::from_ratio(1, 2))
                            && step_guard.is_none_or(|(r_f, prof)| {
                                let hc = Contact {
                                    pos: V3::new(capped.x, under_cap, capped.z),
                                    ..contact
                                };
                                rig.step_sole_climbable(r_f, hc, s.floor, prof)
                                    && rig.shin_ok_at(to_local(r_f, hc.pos))
                            }));
                    contact.pos = V3::new(
                        capped.x,
                        if climb_cap { capped.y.max(under_cap) } else { capped.y },
                        capped.z,
                    );
                    let d_raised = contact.pos.sub(prev_airborne_pos);
                    if d_raised.len_sq() > step_cap.mul(step_cap) {
                        let len_r = d_raised.len_sq().sqrt();
                        contact.pos = prev_airborne_pos.add(d_raised.scale(step_cap.div(len_r)));
                    }
                    self.anchor_held_pivot(rig, contact.pos, progress_step, step_cap);
                }
            }
            contact
        } else {
            if was_planted_before {
                self.stance_age = self.stance_age.saturating_add(1);
            }
            anchor
        };
        let local=to_local(root,target.pos);
        let safe=rig.lane_target(local);
        // Lane fitting belongs to placement. Reprojecting an admitted swing
        // here moves/rotates even its q=0 contact away from the saved take-off
        // point, breaking the clearance path. Legacy recovery retains fitting.
        let foot_head=s.head.wrapping_add(rig.lane.head);
        let active=rig.lane.min!=[Fx::MIN;2] || rig.lane.max!=[Fx::MAX;2];
        if active && !lock_anchor && !self.swing && (safe!=local || target.head!=foot_head) {
            let before=target;
            let planted=self.planted();
            let fitted=rig.sole.contact(if safe==local {target.pos}else{to_world(root,safe)},foot_head,s.floor);
            let ledge=rig.sole.width().mul(Fx::from_ratio(1,4)).max(ONE);
            let delta=fitted.pos.sub(target.pos);
            if delta.x!=ZERO || delta.z!=ZERO || fitted.pos.y.sub(target.pos.y).abs()>ledge {
                // The lane is a placement constraint, not permission to move
                // a planted world anchor. Leave that contact through a real
                // recovery swing even on a flat floor or a non-radial rig.
                self.contact=Some(target);
                self.recover_to(fitted);
                self.clearance=rig.sole.clearance(self.from,self.goal,
                    g.lift.mul(s.lift_scale.max(ZERO).min(ONE)),s.floor).min(reach).min(MAX_CLEARANCE);
                if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::LaneFit,Some(before),fitted,Some(target),planted,self.planted());}
            }
            // A requested heading alone belongs to the next landing. The
            // planted sole must not rotate with the hull in the meantime.
        }
        self.base = root.base;
        self.local = Some((
            to_local(root, target.pos),
            angle::diff(target.head, s.head),
            target.normal,
        ));
        self.contact = Some(target);
        target
    }

    /// Refit a planted contact that left its reachable foot lane, without
    /// advancing a step. A descending landing may need a nearer foothold
    /// while the bounded suspension drop catches up.
    pub(crate) fn reproject_stance_traced(&mut self, rig: &LegRig, root: &Frame,
        head: i32, floor: &dyn Fn(Fx, Fx) -> Fx, smooth: bool,mut trace:Option<&mut AnchorTrace>) {
        if !self.planted() {return;}
        let Some(mut c) = self.contact else {return;};
        let original=c;
        for _ in 0..3 {
            let local = to_local(root, c.pos);
            let mut safe = rig.lane_target(local);
            let d = safe.sub(rig.hip);
            let reach = rig.l1.add(rig.l2).mul(Fx::from_ratio(999, 1000));
            if d.len_sq() > reach.mul(reach) {
                let flat = d.x.mul(d.x).add(d.z.mul(d.z));
                if flat > MILLI.mul(MILLI) {
                    let radius = reach.mul(reach).sub(d.y.mul(d.y)).max(ZERO).sqrt();
                    let scale = radius.div(flat.sqrt()).min(ONE);
                    safe.x = rig.hip.x.add(d.x.mul(scale));
                    safe.z = rig.hip.z.add(d.z.mul(scale));
                    safe = rig.lane_target(safe);
                }
            }
            if !rig.stance_shin_ok(local) {
                safe = rig.lane_target(rig.ankle);
            }
            if safe.sub(local).len_sq() <= MILLI.mul(MILLI) {break;}
            let safe_world = to_world(root, safe);
            let (mut next, _, n_min_h, n_max_h) =
                rig.sole.contact_with_relief(safe_world, c.head, floor);
            let delta=next.pos.sub(c.pos);
            let span=rig.sole.width().mul(Fx::from_ratio(1,4)).max(ONE);
            if delta.x!=ZERO || delta.z!=ZERO || smooth && next.pos.y.add(span)<c.pos.y {
                if let Some(tucked) = rig.tuck_cliff_foothold(
                    root,
                    c.head,
                    c,
                    safe_world,
                    next,
                    n_min_h,
                    n_max_h,
                    floor,
                    None,
                ) {
                    next = tucked;
                }
                self.recover_to(next);
                if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::Reproject,Some(c),next,self.contact,true,false);}
                return;
            }
            if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::Reproject,Some(c),next,Some(next),true,true);}
            c=next;
        }
        self.contact = Some(c);
        self.anchor = Some(c);
        if c!=original {self.pending_support();}
        self.local = Some((to_local(root, c.pos), angle::diff(c.head, head), c.normal));
        self.base = root.base;
    }

    /// Keep biped landing targets on their side of the hull. A locked stance
    /// and take-off point are immutable; legacy recovery may refit them.
    pub(crate) fn fit_walker_landing_side(&mut self, rig:&LegRig, s:&Stance<'_>, spread:Fx,
        guided:bool,mut trace:Option<&mut AnchorTrace>) {
        if !self.swing {return;}
        if self.progress >= Fx::from_ratio(60, 100) {
            return;
        }
        if guided
            && self.progress
                >= Fx::from_ratio(if s.angular != 0 { 85 } else { 45 }, 100)
        {
            return;
        }
        let (landing,time)=self.landing_forecast(rig,s.root,s.linear,s.angular,s.cycles,s.gait);
        if !guided {
            let prev_goal = self.goal;
            if s.angular == 0 {
                let land_local = to_local(&landing, prev_goal.pos);
                let sign = if rig.ankle.z < ZERO { -1 } else { 1 };
                let side = land_local.z.mul(Fx::from_int(sign));
                let min_side = rig.ankle.z.abs().mul(spread);
                if side.add(Fx::from_ratio(1, 16)) >= min_side
                    && angle::diff(prev_goal.head, s.head).abs() <= Self::heading_limit()
                {
                    return;
                }
            }
            let was_ready = self.placement_checked == Some(prev_goal) && self.placement_frame == 0;
            let mut probe = self.clone();
            if was_ready {
                probe.keep_walker_side_traced(
                    rig,
                    &landing,
                    s.head,
                    spread,
                    s.floor,
                    true,
                    false,
                    None,
                );
            } else {
                probe.keep_walker_side_traced(
                    rig,
                    s.root,
                    s.head,
                    spread,
                    s.floor,
                    true,
                    false,
                    None,
                );
            }
            if probe.goal != prev_goal {
                if self.retarget(
                    rig,
                    s.gait,
                    s.floor,
                    self.progress,
                    ZERO,
                    probe.goal,
                    None,
                    true,
                    Some(AnchorReason::SideGuard),
                    trace,
                ) && was_ready
                    && (self.goal.pos.x != prev_goal.pos.x || self.goal.pos.z != prev_goal.pos.z)
                {
                    let dx = self.goal.pos.x.sub(prev_goal.pos.x);
                    let dz = self.goal.pos.z.sub(prev_goal.pos.z);
                    let dy = self.goal.pos.y.sub(prev_goal.pos.y).abs();
                    if self.goal.normal == prev_goal.normal
                        && dx.mul(dx).add(dz.mul(dz)) <= Fx::from_int(4)
                        && dy <= Fx::from_ratio(3, 4)
                    {
                        self.placement_checked = Some(self.goal);
                    } else {
                        self.invalidate_placement();
                    }
                }
            }
            return;
        }
        let yaw=(i128::from(s.angular)*i128::from(time.raw())>>32)
            .clamp(-i128::from(angle::HALF),i128::from(angle::HALF)) as i32;
        let landing_head=angle::norm(s.head.wrapping_add(yaw).wrapping_add(rig.lane.head));
        let checked_ready = self.placement_checked == Some(self.goal) && self.placement_frame == 0;
        let mut cand_goal = self.goal;
        if angle::diff(cand_goal.head, landing_head).abs() > angle::FULL / 128 {
            let fitted = rig.sole.contact(cand_goal.pos, landing_head, s.floor);
            cand_goal = if checked_ready && cand_goal.normal != fitted.normal {
                let y = rig.sole.height(cand_goal.pos, landing_head, cand_goal.normal, s.floor);
                Contact {
                    pos: V3::new(cand_goal.pos.x, y, cand_goal.pos.z),
                    head: landing_head,
                    normal: cand_goal.normal,
                }
            } else {
                fitted
            };
        }
        // Clamp once in the single consistent landing frame with hysteresis margin
        // so micro-oscillations in yaw/strafe never ping-pong between two frames.
        let mut probe = self.clone();
        probe.goal = cand_goal;
        probe.keep_walker_side_traced(
            rig,
            &landing,
            s.head.wrapping_add(yaw),
            spread,
            s.floor,
            true,
            false,
            None,
        );
        if s.angular.abs() >= angle::FULL / 72 {
            probe.keep_walker_side_traced(
                rig,
                s.root,
                s.head,
                spread,
                s.floor,
                true,
                false,
                None,
            );
        }
        if probe.goal != self.goal {
            let prev_goal = self.goal;
            if self.retarget(
                rig,
                s.gait,
                s.floor,
                self.progress,
                ZERO,
                probe.goal,
                None,
                true,
                Some(AnchorReason::SideGuard),
                trace.as_deref_mut(),
            ) && checked_ready
                && (self.goal.pos.x != prev_goal.pos.x || self.goal.pos.z != prev_goal.pos.z)
            {
                self.invalidate_placement();
            }
        }
    }

    pub(crate) fn keep_walker_side_traced(&mut self, rig: &LegRig, root: &Frame,
        head: i32, spread: Fx, floor: &dyn Fn(Fx, Fx) -> Fx, lock_anchor: bool,
        placement:bool,mut trace:Option<&mut AnchorTrace>) {
        if lock_anchor && self.planted() {return;}
        let sign = if rig.ankle.z < ZERO { -1 } else { 1 };
        let checked_ready = lock_anchor
            && !placement
            && self.placement_checked == Some(self.goal)
            && self.placement_frame == 0;
        let edge_margin = (rig.sole.width().div(Fx::from_int(8))).max(Fx::from_ratio(16, 1000));
        let nominal_side = rig.ankle.z.abs().mul(spread);
        let lane_side = if sign < 0 && rig.lane.max[1] != Fx::MAX {
            rig.lane.max[1].neg().sub(MILLI).max(ZERO)
        } else if sign > 0 && rig.lane.min[1] != Fx::MIN {
            rig.lane.min[1].sub(MILLI).max(ZERO)
        } else {
            nominal_side
        };
        let min_side = if checked_ready && spread > ONE {
            lane_side.min(nominal_side)
        } else {
            nominal_side
        };
        let target_side = min_side.add(edge_margin);
        let max_yaw = Self::heading_limit();
        let fix = |mut c: Contact, planted: bool| {
            let mut local = to_local(root, c.pos);
            let original = local;
            let side = local.z.mul(Fx::from_int(sign));
            let relative_head = angle::diff(c.head, head);
            let side_tol = if rig.l1.add(rig.l2) <= Fx::from_int(45) {
                Fx::from_ratio(1, 16)
            } else {
                ZERO
            };
            if placement {
                if side < target_side {
                    local.z = target_side.mul(Fx::from_int(sign));
                }
            } else if side.add(side_tol) < min_side {
                local.z = target_side.mul(Fx::from_int(sign));
            }
            let reach = rig.l1.add(rig.l2).mul(Fx::from_ratio(999, 1000));
            let d = local.sub(rig.hip);
            let mut reach_clamped = false;
            if d.len_sq() > reach.mul(reach) {
                let flat_sq = reach.mul(reach).sub(d.y.mul(d.y)).max(ZERO);
                let radius = flat_sq.sqrt();
                let z = d.z.max(radius.neg()).min(radius);
                let x = flat_sq.sub(z.mul(z)).max(ZERO).sqrt();
                local.z = rig.hip.z.add(z);
                local.x = rig.hip.x.add(d.x.max(x.neg()).min(x));
                reach_clamped = true;
            }
            if local != original || relative_head.abs() > max_yaw {
                let pos = to_world(root, local);
                let limited = head.wrapping_add(relative_head.clamp(-max_yaw, max_yaw));
                let grounded = rig.sole.contact(pos, limited, floor);
                let keep_plane = checked_ready && !reach_clamped && c.normal != grounded.normal;
                let y = if keep_plane {
                    rig.sole.height(pos, limited, c.normal, floor)
                } else if planted {
                    grounded.pos.y
                } else {
                    pos.y.max(grounded.pos.y)
                };
                c.pos = V3::new(pos.x, y, pos.z);
                c.head = limited;
                if !keep_plane {
                    c.normal = grounded.normal;
                }
            }
            c
        };
        if placement {
            let before=self.contact;
            self.anchor=self.anchor.map(|c|fix(c,true));
            self.from=fix(self.from,true);self.goal=fix(self.goal,true);
            self.contact=self.contact.map(|c|fix(c,true));
            if let Some(c)=self.contact {
                self.local=Some((to_local(root,c.pos),angle::diff(c.head,head),c.normal));
                if let Some(t)=trace {t.record(AnchorReason::Reset,before,c,Some(c),false,true);}
            }
            return;
        }
        if lock_anchor {
            let prev_goal = self.goal;
            let next_goal = fix(self.goal, true);
            if self.swing {
                let default_gait = Gait {
                    stride: rig.l1.add(rig.l2),
                    duty: Fx::from_ratio(60, 100),
                    lift: ONE,
                    offset: [0; 4],
                };
                if self.retarget(
                    rig,
                    &default_gait,
                    floor,
                    self.progress,
                    ZERO,
                    next_goal,
                    None,
                    true,
                    None,
                    trace.as_deref_mut(),
                ) && checked_ready
                    && (self.goal.pos.x != prev_goal.pos.x || self.goal.pos.z != prev_goal.pos.z)
                {
                    self.invalidate_placement();
                }
            } else {
                self.goal = next_goal;
                if checked_ready
                    && (self.goal.pos.x != prev_goal.pos.x || self.goal.pos.z != prev_goal.pos.z)
                {
                    self.invalidate_placement();
                }
            }
            return;
        }
        if let Some(old)=self.contact.filter(|_|self.planted()) {
            let next=fix(old,true);
            if next!=old {
                self.recover_to(next);
                if let Some(t)=trace.as_deref_mut() {t.record(AnchorReason::SideGuard,Some(old),next,self.contact,true,false);}
            }
        }
        let next_goal = fix(self.goal, true);
        if self.swing {
            let default_gait = Gait {
                stride: rig.l1.add(rig.l2),
                duty: Fx::from_ratio(60, 100),
                lift: ONE,
                offset: [0; 4],
            };
            self.retarget(
                rig,
                &default_gait,
                floor,
                self.progress,
                ZERO,
                next_goal,
                None,
                true,
                None,
                trace,
            );
        } else {
            self.goal = next_goal;
        }
        if let Some(c) = self.contact {
            self.local = Some((to_local(root, c.pos), angle::diff(c.head, head), c.normal));
        }
    }

    pub fn save(&self, b: &mut blob::Blob) {
        for c in [&self.contact, &self.anchor] {
            b.bool(c.is_some());
            if let Some(c) = c {
                c.save(b);
            }
        }
        self.from.save(b);
        self.goal.save(b);
        b.fx(self.base.x);
        b.fx(self.base.y);
        b.fx(self.base.z);
        b.bool(self.swing);
        b.fx(self.clearance);
        b.fx(self.progress);
        b.fx(self.cadence);
        b.bool(self.local.is_some());
        if let Some((pos, dhead, normal)) = &self.local {
            b.fx(pos.x);
            b.fx(pos.y);
            b.fx(pos.z);
            b.i32(*dhead);
            b.fx(normal.x);
            b.fx(normal.y);
            b.fx(normal.z);
        }
        let proof=self.support;
        b.u8(proof.readiness as u8);b.u8(proof.reason as u8);
        b.bool(proof.source.is_some());
        if let Some(source)=proof.source {b.u8(source.kind);b.u64(source.id);b.u64(source.content);b.u64(source.pose);}
        b.u64(proof.signature);b.u16(proof.supported_mask);b.u8(proof.samples);
        b.bool(self.placement_checked.is_some());
        if let Some(goal)=self.placement_checked {goal.save(b);}
        b.u64(self.placement_frame);
        b.bool(self.pivot.is_some());
        if let Some((p0, q0)) = self.pivot {
            b.fx(p0.x);
            b.fx(p0.y);
            b.fx(p0.z);
            b.fx(q0);
        }
        b.u8(match self.ledge_mode {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        });
        b.u16(self.stance_age);
    }

    pub fn load(s: &mut blob::Scan) -> Option<Foot> {
        Self::load_version(s, true, true)
    }
    pub(crate) fn load_version(
        s: &mut blob::Scan,
        live_support: bool,
        foot_v2: bool,
    ) -> Option<Foot> {
        let contact = if s.bool() {
            Some(Contact::load(s)?)
        } else {
            None
        };
        let anchor = if s.bool() {
            Some(Contact::load(s)?)
        } else {
            None
        };
        let from = Contact::load(s)?;
        let goal = Contact::load(s)?;
        let base = V3::new(s.fx(), s.fx(), s.fx());
        let swing = s.bool();
        let clearance = s.fx();
        let progress = s.fx();
        let cadence = s.fx();
        let local = if s.bool() {
            let pos = V3::new(s.fx(), s.fx(), s.fx());
            let dhead = s.i32();
            let normal = V3::new(s.fx(), s.fx(), s.fx());
            Some((pos, dhead, normal))
        } else {
            None
        };
        let support=if live_support {
            let readiness=match s.u8(){0=>Readiness::Pending,1=>Readiness::Ready,2=>Readiness::Rejected,_=>return None};
            let reason=match s.u8(){0=>SupportReason::Unchecked,1=>SupportReason::Supported,2=>SupportReason::SourceChanged,
                3=>SupportReason::PartialSole,4=>SupportReason::Moving,5=>SupportReason::Removed,6=>SupportReason::Unsupported,
                7=>SupportReason::Obstructed,8=>SupportReason::Unreachable,9=>SupportReason::Normal,_=>return None};
            let source=if s.bool(){let source=nav::vehicle::support::SupportRef{kind:s.u8(),id:s.u64(),content:s.u64(),pose:s.u64()};
                if source.kind>nav::vehicle::support::STRUCTURE_KIND{return None;} Some(source)}else{None};
            let proof=SupportEvidence{readiness,reason,source,signature:s.u64(),supported_mask:s.u16(),samples:s.u8()};
            if proof.samples>9 || u32::from(proof.supported_mask)>=(1u32<<proof.samples)
                || readiness==Readiness::Ready && (source.is_none() || proof.supported_mask==0 || anchor.is_none() || swing) {return None;}
            proof
        } else {SupportEvidence::default()};
        let placement_checked=if live_support && s.bool(){Some(Contact::load(s)?)}else{None};
        let placement_frame=if live_support {s.u64()}else{0};
        if placement_checked.is_none() && placement_frame!=0 {return None;}
        let (pivot, ledge_mode, stance_age) = if live_support && foot_v2 {
            let pivot = if s.bool() {
                let p0 = V3::new(s.fx(), s.fx(), s.fx());
                let q0 = s.fx();
                if !(ZERO..=ONE).contains(&q0) {
                    return None;
                }
                Some((p0, q0))
            } else {
                None
            };
            let ledge_mode = match s.u8() {
                0 => None,
                1 => Some(false),
                2 => Some(true),
                _ => return None,
            };
            let stance_age = s.u16();
            (pivot, ledge_mode, stance_age)
        } else {
            (None, None, if swing { 0 } else { 64 })
        };
        if !s.ok()
            || clearance < ZERO
            || clearance > MAX_CLEARANCE
            || progress < ZERO
            || progress > ONE
            || cadence < ZERO
            || cadence > ONE
            || (swing && contact.is_none())
        {
            return None;
        }
        Some(Foot {
            contact,
            support,
            anchor,
            from,
            goal,
            placement_checked,
            placement_frame,
            base,
            swing,
            clearance,
            progress,
            cadence,
            pivot,
            ledge_mode,
            stance_age,
            local,
        })
    }
}

impl LegRig {
    /// Exact world `(hip, knee, ankle, knee_rest_pole)` solved for `contact` in `root`.
    pub fn world_joints(&self, root: &Frame, contact: &Contact) -> (V3, V3, V3, V3) {
        let pose = self.solve_contact(to_local(root, contact.pos));
        (
            to_world(root, self.hip),
            to_world(root, pose.knee),
            to_world(root, pose.ankle),
            to_world(root, self.knee),
        )
    }

    /// Exact world positions of this leg's representative sole probes for `contact`.
    pub fn sole_world_probes(&self, contact: &Contact) -> Vec<V3> {
        let axes = contact.axes();
        self.sole
            .probes()
            .iter()
            .map(|&p| contact.pos.add(apply(&axes, p)))
            .collect()
    }
}

/// Pose the segments of a leg for an ankle contact, from this tick's rest
/// frames: each link turns from its rest direction by the shortest arc,
/// the balls ride the joints, the foot takes the sole's axes. Frames of
/// the leg's segments in `frames` are replaced; the others are untouched.
pub fn leg_frames(rig: &LegRig, root: &Frame, contact: &Contact, frames: &mut [Frame]) {
    let pose = rig.solve_contact(to_local(root, contact.pos));
    let hip = to_world(root, rig.hip);
    let knee = to_world(root, pose.knee);
    let ankle = to_world(root, pose.ankle);
    let knee_rest = to_world(root, rig.knee);
    let ankle_rest = to_world(root, rig.ankle);
    let turn = |rest: &Frame, from: V3, to: V3, at: V3| -> Frame {
        let quarter = Fx::from_ratio(1, 4);
        let m = if from.len_sq() > quarter && to.len_sq() > quarter {
            rotation_arc(unit_or(from, X), unit_or(to, X))
        } else {
            [X, V3::UP, Z]
        };
        Frame {
            base: at,
            x: apply(&m, rest.x),
            y: apply(&m, rest.y),
            z: apply(&m, rest.z),
            ..*rest
        }
    };
    if let Some(rest) = frames.get(rig.thigh) {
        let f = turn(rest, knee_rest.sub(hip), knee.sub(hip), hip);
        frames[rig.thigh] = f;
    }
    if let Some(rest) = frames.get(rig.shin) {
        let f = turn(rest, ankle_rest.sub(knee_rest), ankle.sub(knee), knee);
        frames[rig.shin] = f;
    }
    for (part, at) in [(rig.knee_ball, knee), (rig.ankle_ball, ankle)] {
        if let Some(i) = part {
            if let Some(f) = frames.get_mut(i) {
                f.base = at;
            }
        }
    }
    if let Some(i) = rig.foot {
        if let Some(f) = frames.get_mut(i) {
            let [x, y, z] = contact.axes();
            f.base = ankle;
            f.x = x;
            f.y = y;
            f.z = z;
        }
    }
}


// Frozen pre-20 scalar oracle: it deliberately has neither lazy planes nor xz rejection.
#[cfg(test)]
#[derive(Default)]
struct Legacy20Offset {
    fitted: Option<Contact>, flat: Option<Contact>,
    fitted_cnt: Option<Option<usize>>, flat_cnt: Option<Option<usize>>,
    pass1_built: bool, pass1: Vec<(Contact, Option<bool>)>,
}
#[cfg(test)]
struct Legacy20Entry { offsets: [Legacy20Offset; 7] }

#[cfg(test)]
mod tests {
    use super::*;

    fn fx(v: f64) -> Fx {
        Fx::from_ratio((v * 10000.0).round() as i32, 10000)
    }
    fn v(x: f64, y: f64, z: f64) -> V3 {
        V3::new(fx(x), fx(y), fx(z))
    }
    fn near(a: V3, b: V3, tol: f64) -> bool {
        a.sub(b).len_sq().to_f64_lossy().sqrt() < tol
    }
    fn hull(base: V3, head: i32) -> Frame {
        let x = V3::new(angle::cos(head), ZERO, angle::sin(head));
        Frame {
            base,
            x,
            y: V3::UP,
            z: x.cross(V3::UP),
            scale: ONE,
            centre: [ZERO; 3],
        }
    }
    /// A leg like the strider's: hip high, knee out, foot under the hull.
    #[test]
    fn swing_endpoints_preserve_the_committed_contact_exactly() {
        let body=voxel::unit::strider();let rig=rigs_of(&body).remove(0);
        let floor=|x:Fx,z:Fx|x.mul(Fx::from_ratio(1,3)).add(z.mul(Fx::from_ratio(1,7)));
        let goal=rig.sole.contact(V3::ZERO,0,&floor);
        let from=Contact{pos:V3::ZERO,head:0,normal:V3::UP};
        assert_eq!(from.lerp(goal,ONE),goal);
        assert_eq!(goal.lerp(from,ZERO),goal);
    }

    fn rig() -> LegRig {
        let hip = v(-0.9, 2.7, -0.9);
        let knee = v(-1.3, 1.5, -1.3);
        let ankle = v(-1.1, 0.4, -1.1);
        LegRig {
            lane: LegLane::default(),
            hip,
            knee,
            ankle,
            l1: knee.sub(hip).len_sq().sqrt(),
            l2: ankle.sub(knee).len_sq().sqrt(),
            bend: unit_or(v(-1.0, 0.0, -1.0), X),
            rest_axis: unit_or(ankle.sub(hip),V3::UP),
            thigh: 0,
            shin: 1,
            knee_ball: None,
            ankle_ball: None,
            foot: None,
            support: 3,
            phase_shift: 0,
            sole: Sole::point(ankle.y),
            min_swing_ticks: 1,
            max_swing_ticks: 80,
            ds_min_ticks: 0,
            emergency_swing: false,
            retracted: ([ankle; 6], 0),
        };
        let mut r = LegRig {
            lane: LegLane::default(),
            hip,
            knee,
            ankle,
            l1: knee.sub(hip).len_sq().sqrt(),
            l2: ankle.sub(knee).len_sq().sqrt(),
            bend: unit_or(v(-1.0, 0.0, -1.0), X),
            rest_axis: unit_or(ankle.sub(hip), V3::UP),
            thigh: 0,
            shin: 1,
            knee_ball: None,
            ankle_ball: None,
            foot: None,
            support: 3,
            phase_shift: 0,
            sole: Sole::point(ankle.y),
            min_swing_ticks: 1,
            max_swing_ticks: 80,
            ds_min_ticks: 0,
            emergency_swing: false,
            retracted: ([ankle; 6], 0),
        };
        r.retracted = r.compute_retracted_candidates();
        r
    }
    fn gait() -> Gait {
        Gait {
            stride: fx(0.4),
            duty: fx(0.7),
            lift: fx(0.15),
            offset: [0; 4],
        }
    }
    fn flat(_: Fx, _: Fx) -> Fx {
        ZERO
    }

    #[test]
    fn support_polygon_handles_large_rings_and_rejects_adjacent_only_support() {
        let root = hull(V3::ZERO, 0);
        let points: Vec<_> = (0..12)
            .map(|i| {
                let head = angle::FULL * i / 12;
                (
                    V3::new(
                        angle::cos(head).mul(Fx::from_int(32)),
                        ZERO,
                        angle::sin(head).mul(Fx::from_int(32)),
                    ),
                    i as usize,
                )
            })
            .collect();
        assert!(support_polygon(&points, &root));
        let mut reversed = points.clone();
        reversed.reverse();
        assert!(support_polygon(&reversed, &root));
        assert!(!support_polygon(&points[..6], &root));
        assert!(!support_polygon(&points[..2], &root));
    }

    struct LiveSurface {
        source:std::cell::Cell<nav::vehicle::support::SupportRef>,
        validity:std::cell::Cell<nav::vehicle::support::Validity>,
        partial:std::cell::Cell<bool>,
        centre:V3,
        queries:std::cell::Cell<usize>,
    }
    impl nav::vehicle::support::Surface for LiveSurface {
        fn sample(&self,x:Fx,_y:Fx,z:Fx)->nav::vehicle::support::Sample {
            self.queries.set(self.queries.get()+1);
            let supported=!self.partial.get() || x==self.centre.x && z==self.centre.z;
            nav::vehicle::support::Sample {height:if supported {ZERO}else{Fx::from_int(-10)},source:self.source.get(),validity:self.validity.get()}
        }
        fn validity(&self,old:nav::vehicle::support::SupportRef)->nav::vehicle::support::Validity {
            use nav::vehicle::support::Validity;
            if old.id!=self.source.get().id {Validity::Removed}
            else if old.pose!=self.source.get().pose {Validity::Moving}else{self.validity.get()}
        }
    }
    fn live_fixture()->(LegRig,Frame,Foot,LiveSurface,modding::walking_terrain::Capability) {
        let mut r=rig();let depth=r.ankle.y;
        r.sole=Sole::from_probes((-1..=1).flat_map(|x|(-1..=1).map(move|z|V3::new(Fx::from_ratio(x,5),depth.neg(),Fx::from_ratio(z,5)))).collect());
        let contact=Contact{pos:r.ankle,head:0,normal:V3::UP};
        let foot=Foot{contact:Some(contact),anchor:Some(contact),from:contact,goal:contact,..Default::default()};
        let surface=LiveSurface{source:std::cell::Cell::new(nav::vehicle::support::SupportRef{kind:1,id:7,content:1,pose:1}),
            validity:std::cell::Cell::new(nav::vehicle::support::Validity::Supported),partial:std::cell::Cell::new(false),centre:r.ankle,queries:std::cell::Cell::new(0)};
        let profile=modding::walking_terrain::Tuning::from_ron(include_str!("../../../data/walking-terrain.ron")).unwrap().biped;
        (r,hull(V3::ZERO,0),foot,surface,profile)
    }
    fn proof_roundtrip(foot:&Foot) {
        let mut bytes=blob::Blob::new();foot.save(&mut bytes);
        let copy=Foot::load(&mut blob::Scan::new(&bytes.v)).unwrap();assert_eq!(&copy,foot);
    }
    #[test]
    fn support_foothold_comparison_preserves_result_and_search_budget() {
        use modding::walking_ml::LocomotionMode;

        let (rig, root, foot, surface, profile) = live_fixture();
        let ml = crate::blast::motion::stock_walking_ml().with_mode(LocomotionMode::Hybrid);
        let mut reference = ml.clone();
        reference.foothold_weight_milli = 0;
        let plain = AlternativeMemo::with_ml_budget_and_pilot(Some(std::sync::Arc::new(ml.clone())), 1, false);
        let trace = AnchorTrace { compare_footholds: true, ..Default::default() };
        let compared = AlternativeMemo::with_ml_budget_and_pilot(Some(std::sync::Arc::new(ml)), 1, false)
            .with_foothold_tracing(Some(&trace));
        let baseline = AlternativeMemo::with_ml_budget_and_pilot(Some(std::sync::Arc::new(reference)), 1, false);
        let find = |memo: &AlternativeMemo| {
            foot.rim_alternative_memo(&rig, &root, 0, foot.goal, &surface, &flat, profile, Some(memo))
                .expect("supported small sole must find a contact")
        };
        let original = find(&plain);
        let without_model = find(&baseline);
        assert_eq!(find(&compared), original);
        assert_eq!(compared.rim_evals_used(), 1);
        let actual = compared.take_foothold_trace();
        assert!(actual.ml_active);
        assert_eq!(actual.chosen, Some(original.pos));
        let expected = if original.pos == without_model.pos {
            FootholdComparison::Same
        } else {
            FootholdComparison::Different { without_model: Some(without_model.pos) }
        };
        assert_eq!(actual.comparison, Some(expected));
    }
    #[test]
    fn support_legacy_geometry_loads_pending_and_earns_fresh_ready() {
        let (rig,root,mut foot,surface,profile)=live_fixture();
        foot.assess_support(&rig,&root,0,&surface,&flat,profile,gait().lift,false,None);
        assert!(foot.ready());
        // The pre-80 wire contract, deliberately without live support fields.
        let mut old=blob::Blob::new();
        for c in [foot.contact,foot.anchor] {old.bool(c.is_some());if let Some(c)=c {c.save(&mut old);}}
        foot.from.save(&mut old);foot.goal.save(&mut old);
        for v in [foot.base.x,foot.base.y,foot.base.z] {old.fx(v);}
        old.bool(foot.swing);old.fx(foot.clearance);old.fx(foot.progress);old.fx(foot.cadence);
        old.bool(foot.local.is_some());
        if let Some((p,h,n))=foot.local {
            for v in [p.x,p.y,p.z] {old.fx(v);}old.i32(h);
            for v in [n.x,n.y,n.z] {old.fx(v);}
        }
        let mut copy=Foot::load_version(&mut blob::Scan::new(&old.v),false,false).unwrap();
        assert_eq!(copy.contact,foot.contact);assert!(copy.planted());assert!(!copy.ready());
        assert_eq!(copy.support,SupportEvidence::default());
        copy.assess_support(&rig,&root,0,&surface,&flat,profile,gait().lift,true,None);
        assert!(copy.ready());proof_roundtrip(&copy);
    }

    #[test]
    fn support_failed_placement_retries_on_forecast_pose_change_and_restores() {
        use nav::vehicle::support::Validity;
        let (rig,root,mut foot,surface,profile)=live_fixture();let g=gait();
        surface.validity.set(Validity::Unsupported);foot.recover_to(foot.contact.unwrap());
        let stance=Stance{grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,linear:V3::ZERO,angular:0,cycles:ZERO,gait:&g,floor:&flat};
        foot.step_ready_traced(&rig,&stance,false,false,true,ONE,&surface,profile,None);
        let queries=surface.queries.get();assert!(queries>0);assert!(!foot.ready());
        foot.step_ready_traced(&rig,&stance,false,false,true,ONE,&surface,profile,None);
        assert_eq!(surface.queries.get(),queries,"unchanged failed placement repeated its source search");
        let mut bytes=blob::Blob::new();foot.save(&mut bytes);
        let mut copy=Foot::load(&mut blob::Scan::new(&bytes.v)).unwrap();assert_eq!(copy,foot);
        let mut moved=root;moved.base.x=moved.base.x.add(Fx::from_ratio(1,100));
        let stance=Stance{root:&moved,..stance};surface.validity.set(Validity::Supported);
        for f in [&mut foot,&mut copy] {f.step_ready_traced(&rig,&stance,false,false,true,ONE,&surface,profile,None);}
        assert!(surface.queries.get()>queries,"new forecast did not retry the failed placement");
        assert_eq!(copy,foot);assert!(!foot.ready(),"a placement forecast voted Ready before touchdown");
        for _ in 0..80 {
            for f in [&mut foot,&mut copy] {
                f.step_ready_traced(&rig,&stance,false,false,true,ONE,&surface,profile,None);
                if f.planted(){f.assess_support(&rig,&moved,0,&surface,&flat,profile,g.lift,false,None);}
            }
            assert_eq!(copy,foot);
            if foot.ready(){break;}
        }
        assert!(foot.ready());
    }

    #[test]
    fn support_a_carrier_waking_mid_swing_never_inherits_predicted_ready() {
        use nav::vehicle::support::Validity;
        let (rig,root,mut foot,surface,profile)=live_fixture();let g=gait();
        foot.assess_support(&rig,&root,0,&surface,&flat,profile,g.lift,false,None);
        foot.recover_to(foot.contact.unwrap());
        let stance=Stance{grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,linear:V3::ZERO,angular:0,cycles:ZERO,gait:&g,floor:&flat};
        foot.step_ready_traced(&rig,&stance,false,false,true,ONE,&surface,profile,None);
        assert!(foot.placement_checked.is_some());assert!(!foot.ready());
        surface.validity.set(Validity::Moving);let mut rejected=false;
        for _ in 0..80 {
            foot.step_ready_traced(&rig,&stance,false,false,true,ONE,&surface,profile,None);
            if foot.planted(){foot.assess_support(&rig,&root,0,&surface,&flat,profile,g.lift,false,None);}
            assert!(!foot.ready());rejected|=foot.support.reason==SupportReason::Moving;
        }
        assert!(rejected);proof_roundtrip(&foot);
        surface.validity.set(Validity::Supported);
        for _ in 0..80 {
            foot.step_ready_traced(&rig,&stance,false,false,true,ONE,&surface,profile,None);
            if foot.planted(){foot.assess_support(&rig,&root,0,&surface,&flat,profile,g.lift,false,None);}
            if foot.ready(){break;}
        }
        assert!(foot.ready());proof_roundtrip(&foot);
    }
    #[test]
    fn support_ready_requires_occupied_sole_coverage_and_survives_restore() {
        let (rig,root,mut foot,surface,profile)=live_fixture();
        assert!(foot.planted());assert!(!foot.ready());proof_roundtrip(&foot);
        foot.assess_support(&rig,&root,0,&surface,&flat,profile,gait().lift,false,None);
        assert!(foot.ready());assert_eq!(foot.support.supported_mask.count_ones(),9);proof_roundtrip(&foot);
        surface.partial.set(true);let before=foot.contact;
        foot.assess_support(&rig,&root,0,&surface,&flat,profile,gait().lift,true,None);
        assert!(!foot.ready());assert!(!foot.planted());assert_eq!(foot.contact,before);
        assert_eq!(foot.support.reason,SupportReason::PartialSole);assert_eq!(foot.support.supported_mask.count_ones(),1);proof_roundtrip(&foot);
    }
    #[test]
    fn support_profile_admits_a_voxel_step_strip_without_inventing_full_coverage() {
        struct Strip {points:Vec<(Fx,Fx)>,source:nav::vehicle::support::SupportRef}
        impl nav::vehicle::support::Surface for Strip {
            fn sample(&self,x:Fx,_:Fx,z:Fx)->nav::vehicle::support::Sample {
                nav::vehicle::support::Sample {height:if self.points.contains(&(x,z)){ZERO}else{Fx::from_int(-10)},source:self.source,
                    validity:nav::vehicle::support::Validity::Supported}
            }
            fn validity(&self,_:nav::vehicle::support::SupportRef)->nav::vehicle::support::Validity {nav::vehicle::support::Validity::Supported}
        }
        for count in [2,3] {
            let (rig,root,mut foot,full,profile)=live_fixture();
            let points=(-1..=1).take(count).map(|z|(rig.ankle.x,rig.ankle.z.add(Fx::from_ratio(z,5)))).collect();
            let strip=Strip{points,source:full.source.get()};
            foot.assess_support(&rig,&root,0,&strip,&flat,profile,gait().lift,false,None);
            assert_eq!(foot.ready(),count==3);assert_eq!(foot.support.supported_mask.count_ones(),count as u32);
            assert_ne!(foot.support.supported_mask,511,"partial evidence must remain partial");proof_roundtrip(&foot);
        }
    }
    #[test]
    fn support_equal_height_revision_wake_and_removed_sources_are_explicit() {
        use nav::vehicle::support::Validity;
        for event in 0..4 {
            let (rig,root,mut foot,surface,profile)=live_fixture();
            foot.assess_support(&rig,&root,0,&surface,&flat,profile,gait().lift,false,None);assert!(foot.ready());
            let before=foot.contact;let mut source=surface.source.get();
            match event {0=>source.content+=1,1=>surface.validity.set(Validity::Moving),2=>source.id+=1,_=>source.pose+=1}
            surface.source.set(source);
            foot.assess_support(&rig,&root,0,&surface,&flat,profile,gait().lift,true,None);
            assert_eq!(foot.contact,before,"event {event} moved an anchor");
            if event==0 {
                assert!(foot.ready());assert_eq!(foot.support.reason,SupportReason::SourceChanged);
                assert_eq!(foot.support.source,Some(source));assert_eq!(surface.queries.get(),18);
            } else {
                assert!(!foot.ready());assert!(!foot.planted());
                assert_eq!(foot.support.reason,if event==2 {SupportReason::Removed}else{SupportReason::Moving});
            }
            proof_roundtrip(&foot);
        }
    }

    #[test]
    fn identity_transforms_preserve_full_sole_probe_coordinates() {
        let original_turn=|p:V3,head| {
            let (c,s)=(angle::cos(head),angle::sin(head));
            V3::new(p.x.mul(c).sub(p.z.mul(s)),p.y,p.x.mul(s).add(p.z.mul(c)))
        };
        let original_arc=|a:V3,b:V3| {
            let v=a.cross(b);let k=ONE.add(a.dot(b));
            if k<=Fx::from_ratio(1,64) {return [X,V3::UP,Z];}
            let inv=ONE.div(k);
            let image=|w:V3|{let vw=v.cross(w);w.add(vw).add(v.cross(vw).scale(inv))};
            [image(X),image(V3::UP),image(Z)]
        };
        for a in [X,V3::UP,Z,V3::UP.scale(ONE.neg())] {
            for b in [a,a.scale(Fx::from_int(2)),a.scale(ONE.neg()),X,V3::UP,Z] {
                assert_eq!(rotation_arc(a,b),original_arc(a,b));
            }
        }
        let terrain=|x:Fx,z:Fx|Fx::from_int(x.to_int_trunc().rem_euclid(3)+z.to_int_trunc().rem_euclid(5));
        for rig in rigs_of(&voxel::unit::spider()) {
            for head in [0,angle::FULL/4,5731] {
                for normal in [V3::UP,unit_or(V3::new(ONE,ONE,ONE),V3::UP)] {
                    let matrix=original_arc(V3::UP,normal);
                    let points:Vec<_>=rig.sole.probes.iter().map(|p| {
                        let offset=original_turn(apply(&matrix,*p),head);
                        (rig.ankle.x.add(offset.x),rig.ankle.z.add(offset.z),offset.y)
                    }).collect();
                    let expected=points.iter().map(|&(x,z,y)|terrain(x,z).sub(y)).max().unwrap();
                    let observed=std::cell::RefCell::new(Vec::new());
                    let floor=|x,z|{observed.borrow_mut().push((x,z));terrain(x,z)};
                    assert_eq!(rig.sole.height(rig.ankle,head,normal,&floor),expected);
                    assert_eq!(*observed.borrow(),points.iter().map(|&(x,z,_)|(x,z)).collect::<Vec<_>>());
                }
            }
        }
    }

    #[test]
    fn alternative_nominal_full_sole_checks_every_probe_once_and_never_admits_moving() {
        let (rig,root,foot,surface,profile)=live_fixture();
        let queries=std::cell::Cell::new(0);
        let floor=|_:Fx,_:Fx|{queries.set(queries.get()+1);ZERO};
        let contact=foot.contact.unwrap();
        let goal=foot.ready_alternative(&rig,&root,0,contact,&surface,&floor,profile).unwrap();
        assert_eq!(goal,contact,"retain the full-search first optimal contact");
        assert_eq!(surface.queries.get(),rig.sole.probes.len(),"every occupied probe must earn support");
        assert_eq!(queries.get(),rig.sole.probes.len(),"do not refit the identical horizontal sole or dominated offsets");
        assert!(!foot.ready(),"a proposal cannot grant Ready before actual touchdown");
        surface.validity.set(nav::vehicle::support::Validity::Moving);
        assert!(foot.ready_alternative(&rig,&root,0,contact,&surface,&floor,profile).is_none());
        surface.validity.set(nav::vehicle::support::Validity::Supported);
        surface.partial.set(true);
        assert!(foot.ready_alternative(&rig,&root,0,contact,&surface,&floor,profile).is_none(),"partial nominal support cannot take the full-sole shortcut");
        let memo=AlternativeMemo::default();
        assert!(foot.ready_alternative_memo(&rig,&root,0,contact,&surface,&floor,profile,Some(&memo)).is_none());
        let (floor_after_first,surf_after_first)=(queries.get(),surface.queries.get());
        let shifted=hull(V3::new(Fx::from_ratio(1,10),Fx::from_ratio(1,10),ZERO),0);
        assert!(foot.ready_alternative_memo(&rig,&shifted,0,contact,&surface,&floor,profile,Some(&memo)).is_none());
        assert_eq!((queries.get(),surface.queries.get()),(floor_after_first,surf_after_first),
            "memoized rejected alternatives must not repeat sole or surface queries across shifted landing frames");
    }

    #[test]
    fn alternative_memo_distinguishes_sole_geometry_and_lane_heading_at_shared_hip() {
        let (rig,root,foot,surface,profile)=live_fixture();
        let floor=|_:Fx,_:Fx|ZERO;let contact=foot.contact.unwrap();
        for different_sole in [true,false] {
            let mut other=rig.clone();
            if different_sole {
                let mut probes = other.sole.probes;
                for p in &mut probes {p.y=p.y.sub(Fx::from_ratio(1,10));}
                other.sole = Sole::from_probes(probes);
            }
            else {other.lane.head=angle::FULL/4;}
            let memo=AlternativeMemo::default();
            let first=foot.ready_alternative_memo(&rig,&root,0,contact,&surface,&floor,profile,Some(&memo));
            let expected=foot.ready_alternative_memo(&other,&root,0,contact,&surface,&floor,profile,None);
            assert!(expected.is_some());assert_ne!(expected,first,"fixture must distinguish the actual candidate");
            let actual=foot.ready_alternative_memo(&other,&root,0,contact,&surface,&floor,profile,Some(&memo));
            assert_eq!(actual,expected,"memo must not share terrain candidates across different soles/lanes");
        }
    }

    #[test]
    fn touchdown_endpoint_matches_full_ik_for_real_rigs_and_reach_limits() {
        for body in [voxel::unit::spider(),voxel::unit::strider(),voxel::unit::walker04(),voxel::unit::commander()] {
            let rigs=rigs_of(&body);assert!(!rigs.is_empty());
            for rig in rigs {
                let reach=rig.l1.add(rig.l2);
                let mut targets=vec![rig.hip,rig.ankle,rig.knee];
                for scale in [Fx::from_ratio(1,1000),Fx::from_ratio(1,2),ONE,Fx::from_int(2)] {
                    for direction in [V3::UP,V3::new(ONE,ZERO,ZERO),V3::new(ZERO,ONE.neg(),ONE)] {
                        targets.push(rig.hip.add(direction.scale(reach.mul(scale))));
                    }
                }
                for target in targets {
                    assert_eq!(rig.contact_ankle(target),rig.solve_contact(target).ankle);
                    assert_eq!(rig.contact_ankle(rig.lane_target(target)),rig.solve(target).ankle);
                }
            }
        }
    }

    #[test]
    fn real_spider_radial_lane_fit_never_moves_a_planted_world_anchor() {
        let body=voxel::unit::spider();
        let rig=rigs_of(&body).remove(1);
        assert_ne!(rig.lane.head,0,"exercise the shipped radial rig");
        let g=gait();let root=hull(V3::ZERO,0);let mut foot=Foot::default();
        let stance=Stance{grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,
            linear:V3::ZERO,angular:0,cycles:ZERO,gait:&g,floor:&flat};
        let original=foot.step_with_liftoff(&rig,&stance,false);
        let mut trace=AnchorTrace::default();trace.leg=1;
        for head in [637,1274,1911,0,-637] {
            let root=hull(V3::ZERO,head);
            let stance=Stance{root:&root,head,..stance};
            let plain=foot.clone();let mut control=plain.clone();
            control.step_supported(&rig,&stance,false,false,false);
            foot.step_supported_traced(&rig,&stance,false,false,false,Some(&mut trace));
            assert_eq!(foot,control,"reason tracing changed physical foot state");
            foot.reproject_stance_traced(&rig,&root,head,&flat,true,Some(&mut trace));
            if head==637 {
                assert!(!foot.planted(),"lane transfer must be an explicit recovery");
                assert_eq!(foot.contact,Some(original),"recovery must depart from the actual old contact");
                assert!(rig.contact_reachable(to_local(&root,original.pos)),"do not retain an unreachable origin");
            }
            if foot.planted() {
                assert_eq!(foot.contact,Some(original),"silent radial stance refit: {:?}",trace.events());
            }
        }
        for _ in 0..64 {
            let mut fresh=Foot::default();fresh.step_with_liftoff(&rig,&stance,false);
            let root=hull(V3::ZERO,637);let turned=Stance{root:&root,head:637,..stance};
            let mut control=fresh.clone();control.step_supported(&rig,&turned,false,false,false);
            fresh.step_supported_traced(&rig,&turned,false,false,false,Some(&mut trace));
            assert_eq!(fresh,control,"a saturated trace changed physical state");
        }
        assert_eq!(trace.events().len(),AnchorTrace::LIMIT);
        assert!(trace.dropped>0,"exercise the fixed diagnostic bound");
    }

    #[test]
    fn real_spider_lift_through_hip_height_keeps_authored_knee_branch() {
        let rig=rigs_of(&voxel::unit::spider()).remove(6);
        // The live explosion continuation raises this free foot through the
        // hip plane. A horizontal pole sends the knee to the opposite side;
        // this is not a reach failure or a planted-contact adjustment.
        let target=V3::new(Fx::from_int(58),Fx::from_int(72),Fx::from_int(-70));
        let rest=rig.ankle.sub(rig.knee);
        let delta=target.sub(rig.hip);let distance=delta.len_sq().sqrt();
        let axis=delta.scale(ONE.div(distance));
        let a=rig.l1.mul(rig.l1).sub(rig.l2.mul(rig.l2)).add(distance.mul(distance)).div(distance.mul(Fx::from_int(2)));
        let h=rig.l1.mul(rig.l1).sub(a.mul(a)).max(ZERO).sqrt();
        let flat=unit_or(V3::new(rig.bend.x,ZERO,rig.bend.z),X);
        let old_knee=rig.hip.add(axis.scale(a)).add(unit_or(flat.sub(axis.scale(flat.dot(axis))),V3::UP).scale(h));
        assert!(target.sub(old_knee).dot(rest)<ZERO,"exercise the old branch reversal");
        let mut previous=None;
        for quarter in 180..=296 {
            let target=V3::new(target.x,Fx::from_ratio(quarter,4),target.z);
            let pose=rig.solve_contact(target);
            assert!(near(pose.ankle,target,0.001),"reachable swing contact moved");
            assert!(pose.ankle.sub(pose.knee).dot(rest)>ZERO,"lower link reversed at {target:?}");
            assert!(pose.ankle.y<pose.knee.y,"foot curled above its knee at {target:?}");
            if let Some(before)=previous {
                assert!(pose.knee.sub(before).len_sq()<ONE,"knee branch jumped at {target:?}");
            }
            previous=Some(pose.knee);
        }
    }

    #[test]
    fn a_high_moving_support_recovery_does_not_add_the_descent_as_a_second_lift() {
        let rig=rigs_of(&voxel::unit::spider()).remove(7);
        // Captured free-foot geometry after rejecting a moving support. The
        // former arc raised the ankle beyond the thigh's maximum height, so
        // changing only the drawn knee could never repair this trajectory.
        let from=Contact{pos:V3::new(Fx::from_int(64),Fx::from_int(80),Fx::from_int(65)),head:0,normal:V3::UP};
        let goal=Contact{pos:rig.ankle,head:0,normal:V3::UP};
        let mut foot=Foot::default();foot.contact=Some(from);foot.recover_to(goal);
        foot.support.readiness=Readiness::Rejected;foot.support.reason=SupportReason::Moving;
        foot.clearance=Fx::from_int(67);
        let q=Fx::from_ratio(3,10);let eased=q.mul(q).mul(Fx::from_int(3).sub(q.mul(Fx::from_int(2))));
        let old_y=from.pos.y.add(goal.pos.y.sub(from.pos.y).mul(eased)).add(swing_arc(q).mul(foot.clearance));
        assert!(old_y>rig.hip.y.add(rig.l1),"negative control must require an impossible downward shin");
        for i in 0..=64 {
            let target=foot.swing_position(Fx::from_ratio(i,64));
            let posed=rig.solve_contact(target);
            assert!(near(posed.ankle,target,0.001),"recovery exceeded the real links");
            assert!(posed.ankle.y<=posed.knee.y,"descending recovery curled its shin upward");
        }
        assert_eq!(foot.swing_position(ZERO),from.pos);assert_eq!(foot.swing_position(ONE),goal.pos);
        assert_eq!(foot.from,from);assert!(!foot.planted());assert!(!foot.ready());
        assert_eq!(foot.support.reason,SupportReason::Moving);
    }

    #[test]
    fn a_locked_liftoff_retains_its_origin_and_lifts_without_a_lane_snap() {
        let mut r=rig();r.lane.min[0]=r.ankle.x;r.lane.max[0]=r.ankle.x.add(ONE);
        let g=gait();let old=hull(V3::ZERO,0);let mut foot=Foot::default();
        let standing=Stance{grounded:true,root:&old,head:0,phase:0,lift_scale:ONE,
            linear:V3::ZERO,angular:0,cycles:ZERO,gait:&g,floor:&flat};
        let contact=foot.step_supported(&r,&standing,false,false,true);
        assert!(foot.planted());
        let head=angle::FULL/180;let root=hull(v(0.2,0.0,0.0),head);
        let walking=Stance{grounded:true,root:&root,head,phase:angle::FULL*4/5,lift_scale:ONE,
            linear:v(0.2,0.0,0.0),angular:head,cycles:fx(0.02),gait:&g,floor:&flat};
        foot.step_supported(&r,&walking,true,false,true);
        assert!(!foot.planted(),"a test that never starts a step proves no handoff");
        assert_eq!(foot.from,contact,"a new swing must retain its exact take-off origin");
        let lifted=foot.contact.unwrap();
        assert_eq!(lifted,contact,"a reachable take-off retains its exact initial contact");
        assert!(angle::diff(lifted.head,contact.head).abs()<head,
            "the sole rotates along its path instead of snapping to the torso");
        let local=to_local(&root,lifted.pos);
        assert_ne!(r.lane_target(local),local,"the departing sole may trail its moving lane while lifting");
    }

    #[test]
    fn an_overextended_takeoff_uses_the_earliest_reachable_arc_sample() {
        let mut r=rig();r.lane.min[0]=r.ankle.x;r.lane.max[0]=r.ankle.x.add(ONE);
        let g=gait();let old=hull(V3::ZERO,0);let mut foot=Foot::default();
        let standing=Stance{grounded:true,root:&old,head:0,phase:0,lift_scale:ONE,
            linear:V3::ZERO,angular:0,cycles:ZERO,gait:&g,floor:&flat};
        let origin=foot.step_supported(&r,&standing,false,false,true);
        let root=hull(v(1.0,0.0,0.0),0);
        assert!(!r.contact_reachable(to_local(&root,origin.pos)));
        let walking=Stance{grounded:true,root:&root,head:0,phase:angle::FULL*4/5,lift_scale:ONE,
            linear:v(1.0,0.0,0.0),angular:0,cycles:fx(0.2),gait:&g,floor:&flat};
        foot.step_supported(&r,&walking,true,false,true);
        assert_eq!(foot.from,origin);
        assert!(!foot.planted());
        assert!(foot.progress>ZERO && foot.progress<Fx::from_ratio(1,2));
        let c=foot.contact.unwrap();
        assert!(c.pos.y>origin.pos.y);
        assert!(r.contact_reachable(to_local(&root,c.pos)));
        let local=to_local(&root,c.pos);
        assert!(r.solve_contact(local).ankle.sub(local).len_sq()<=MILLI.mul(MILLI));
    }
    fn radians(r: f64) -> i32 {
        (r / std::f64::consts::TAU * f64::from(angle::FULL)).round() as i32
    }
    fn phase(cycles: f64) -> i32 {
        angle::norm((cycles * f64::from(angle::FULL)).round() as i32)
    }

    #[test]
    fn the_shortest_arc_takes_the_first_vector_onto_the_second() {
        let a = unit_or(v(0.2, 1.0, -0.3), V3::UP);
        let b = unit_or(v(-0.5, 0.6, 0.4), V3::UP);
        let m = rotation_arc(a, b);
        assert!(near(apply(&m, a), b, 1e-4));
        // Orthonormal: the images of the axes stay unit and perpendicular.
        for i in 0..3 {
            assert!((m[i].len_sq().to_f64_lossy() - 1.0).abs() < 1e-4);
            assert!(m[i].dot(m[(i + 1) % 3]).to_f64_lossy().abs() < 1e-4);
        }
        assert!(near(apply(&rotation_arc(a, a), X), X, 1e-6));
    }

    #[test]
    fn the_two_link_solve_reproduces_the_rest_knee_of_every_shipped_leg() {
        let mut checked = 0;
        for (_, b) in voxel::roster::walking() {
            for rig in rigs_of(&b) {
                let pose = rig.solve(rig.ankle);
                assert!(
                    near(pose.knee, rig.knee, 0.02),
                    "{:?} vs {:?}",
                    pose.knee,
                    rig.knee
                );
                assert!(near(pose.ankle, rig.ankle, 0.001));
                // A target beyond the reach is pulled onto it.
                let far = rig.solve(rig.hip.add(v(0.0, -90.0, 0.0)));
                let l = far.ankle.sub(rig.hip).len_sq().sqrt();
                let reach = rig.l1.add(rig.l2);
                assert!(l <= reach && l > reach.mul(fx(0.99)), "{l:?} of {reach:?}");
                checked += 1;
            }
        }
        assert!(checked >= 4);
    }

    #[test]
    fn shipped_soles_use_occupied_cells_and_reproduce_the_rest_height() {
        let mut checked = 0;
        for (_, b) in voxel::roster::walking() {
            for (leg, rig) in b.legs.iter().zip(rigs_of(&b)) {
                let Some(i) = leg.foot else {
                    continue;
                };
                let part = &b.segments[usize::from(i)];
                assert!((4..=9).contains(&rig.sole.probes().len()));
                let k = Fx::from_ratio(i32::from(part.body.mm), i32::from(voxel::unit::WORLD_MM));
                for p in rig.sole.probes() {
                    let q = [
                        p.x.div(k).add(Fx::from_int(i32::from(part.attach.pivot.0))),
                        p.y.div(k).add(Fx::from_int(i32::from(part.attach.pivot.1))),
                        p.z.div(k).add(Fx::from_int(i32::from(part.attach.pivot.2))),
                    ];
                    assert!(part.body.vol.get(
                        q[0].to_int_trunc() as usize,
                        q[1].add(Fx::from_ratio(1, 2)).to_int_trunc() as usize,
                        q[2].to_int_trunc() as usize
                    ));
                }
                let c = rig.sole.contact(V3::ZERO, 0, &flat);
                let want = Fx::from_int(i32::from(leg.ankle.1)).mul(k);
                assert!(
                    (c.pos.y.sub(want)).abs() < Fx::from_ratio(1, 1000),
                    "{:?}",
                    c
                );
                assert_eq!(c.normal, V3::UP);
                checked += 1;
            }
        }
        assert!(checked >= 4);
    }

    #[test]
    fn a_sloping_sole_matches_the_plane_without_penetration() {
        let sole = Sole::from_probes(
            [-0.4, 0.0, 0.4]
                .into_iter()
                .flat_map(|x| [-0.25, 0.0, 0.25].map(|z| v(x, -0.15, z)))
                .collect(),
        );
        let floor = |x: Fx, z: Fx| fx(0.3).mul(x).sub(fx(0.2).mul(z));
        for head in [0, radians(0.7), radians(2.8)] {
            let c = sole.contact(v(2.0, 0.0, 4.0), head, &floor);
            let [_, up, _] = c.axes();
            let want = unit_or(v(-0.3, 1.0, 0.2), V3::UP);
            assert!(near(up, want, 1e-3), "{up:?} vs {want:?}");
            let m = rotation_arc(V3::UP, c.normal);
            for p in sole.probes() {
                let w = c.pos.add(turned(apply(&m, *p), head));
                let gap = w.y.sub(floor(w.x, w.z)).to_f64_lossy();
                assert!(gap.abs() < 2e-3, "probe {w:?} off the plane by {gap}");
            }
        }
    }

    #[test]
    fn a_planted_foot_keeps_its_world_contact_during_turns() {
        let r = rig();
        let g = gait();
        let mut foot = Foot::default();
        let mut first = None;
        for k in 0..24 {
            let base = v(f64::from(k) * 0.004, 0.0, 0.0);
            let head = radians(f64::from(k) * 0.008);
            let root = hull(base, head);
            let s = Stance {
                grounded: true,
                root: &root,
                head,
                phase: phase(f64::from(k) * 0.02),
                lift_scale: ONE,
                linear: V3::ZERO,
                angular: 0,
                cycles: ZERO,
                gait: &g,
                floor: &flat,
            };
            let c = foot.step(&r, &s);
            let want = *first.get_or_insert(c);
            assert_eq!(c, want, "planted foot slid at tick {k}");
            assert_eq!(c.head, 0);
            assert!(foot.planted());
        }
    }

    #[test]
    fn lost_support_recovers_without_a_pop_or_an_unreachable_plant_and_restores() {
        let r = rig(); let g = gait(); let root = hull(V3::ZERO, 0);
        let mut foot = Foot::default();
        let stance = |root, floor| Stance { grounded: true, root, head: 0, phase: 0,
            lift_scale: ZERO, linear: V3::ZERO, angular: 0, cycles: ZERO, gait: &g, floor };
        let original = foot.step(&r, &stance(&root, &flat));
        let unchanged = foot.clone();
        foot.refresh_support(&r, &root, 0, &flat);
        assert_eq!(foot, unchanged, "an unchanged surface changed saved foot state");
        let deep = |_: Fx, _: Fx| Fx::from_int(-1);
        foot.refresh_support(&r, &root, 0, &deep);
        assert_eq!(foot.contact, Some(original), "dirty support teleported the ankle");
        assert!(!foot.planted(), "removed ground remained a support");
        let mut copy = None;
        let lowered = hull(v(0.0, -1.0, 0.0), 0);
        for tick in 0..100 {
            let root = if tick < 50 {&root} else {&lowered};
            foot.step(&r, &stance(root, &deep));
            if tick < 50 { assert!(!foot.planted(), "planted below the leg's reachable envelope"); }
            if let Some(other) = copy.as_mut() {
                let other: &mut Foot = other;
                other.step(&r, &stance(root, &deep));
                assert_eq!(&foot, other, "recovery restore tick {tick}");
            } else if tick == 31 {
                let mut b = blob::Blob::new(); foot.save(&mut b);
                copy = Some(Foot::load(&mut blob::Scan::new(&b.v)).unwrap());
            }
        }
        assert!(foot.planted(), "reachable ground was never recovered");
        assert!(foot.contact.unwrap().pos.y.sub(fx(-0.6)).abs() <= MILLI);
    }

    #[test]
    fn a_swinging_foot_clears_the_ground_and_replants_without_a_jump() {
        let r = rig();
        let g = gait();
        let mut foot = Foot::default();
        let mut last: Option<V3> = None;
        let mut highest = ZERO;
        let step = fx(0.002);
        for k in 0..110 {
            let root = hull(V3::new(step.mul(Fx::from_int(k)), ZERO, ZERO), 0);
            let s = Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: phase(f64::from(k) * 0.01),
                lift_scale: ONE,
                linear: V3::new(step, ZERO, ZERO),
                angular: 0,
                cycles: fx(0.01),
                gait: &g,
                floor: &flat,
            };
            let c = foot.step(&r, &s);
            highest = highest.max(c.pos.y.sub(r.ankle.y));
            if let Some(old) = last {
                assert!(near(old, c.pos, 0.035), "foot teleported at tick {k}");
            }
            last = Some(c.pos);
        }
        assert!(highest > g.lift.mul(fx(0.95)), "lift {highest:?}");
        assert!((last.unwrap().y.sub(r.ankle.y)).abs() < MILLI);
        assert!(foot.planted());
    }

    /// **A shoved walker aims its foot within reach** (ADR-451). The lead
    /// to touchdown is the drive's; the motion it scaled included the
    /// shove, and a walker barely stepping while pushed aimed its foot
    /// eighty thousand units away — where the square of the distance
    /// wraps and the root of it fails.
    #[test]
    fn a_shoved_walker_aims_its_foot_within_reach() {
        let r = rig();
        let g = gait();
        let mut foot = Foot::default();
        let root = hull(V3::ZERO, 0);
        let s = Stance {
            grounded: true,
            root: &root,
            head: 0,
            phase: phase(0.95),
            lift_scale: ONE,
            linear: V3::new(fx(2.0), ZERO, ZERO),
            angular: 900,
            cycles: Fx::from_ratio(1, 100_000),
            gait: &g,
            floor: &flat,
        };
        let c = foot.step(&r, &s);
        let reach = r.l1.add(r.l2).add(g.stride.mul(Fx::from_int(4)));
        let d = foot.goal.pos.sub(root.base);
        assert!(
            d.x.abs() <= reach && d.z.abs() <= reach,
            "the foot is aimed {:?} away",
            (d.x, d.z)
        );
        assert!(c.pos.y.abs() < Fx::from_int(1000));
    }

    #[test]
    fn a_stopped_hull_finishes_a_lifted_step_at_the_lift_off_pace() {
        let r = rig();
        let g = gait();
        let mut foot = Foot::default();
        let step = fx(0.004);
        let mut k = 0;
        let mut lifted = None;
        // Walk into the swing.
        while lifted.is_none() {
            let root = hull(V3::new(step.mul(Fx::from_int(k)), ZERO, ZERO), 0);
            let s = Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: phase(f64::from(k) * 0.02),
                lift_scale: ONE,
                linear: V3::new(step, ZERO, ZERO),
                angular: 0,
                cycles: fx(0.02),
                gait: &g,
                floor: &flat,
            };
            let c = foot.step(&r, &s);
            if c.pos.y.sub(r.ankle.y) > fx(0.02) {
                lifted = Some((k, root));
            }
            k += 1;
            assert!(k < 200, "never lifted");
        }
        let (at, root) = lifted.unwrap();
        // Stop: the phase and the hull stand still, the foot still lands.
        let mut landed = None;
        for n in 0..60 {
            let s = Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: phase(f64::from(at) * 0.02),
                lift_scale: ONE,
                linear: V3::ZERO,
                angular: 0,
                cycles: ZERO,
                gait: &g,
                floor: &flat,
            };
            let c = foot.step(&r, &s);
            if (c.pos.y.sub(r.ankle.y)).abs() < MILLI && landed.is_none() {
                landed = Some((n, c));
            }
        }
        let (n, c) = landed.expect("the lifted foot never landed");
        assert!(n > 0 && n < 40, "landed after {n} ticks");
        // The landing point is the goal frozen at lift-off, ahead of the hull.
        assert!(
            near(c.pos, foot.goal.pos, 1e-4) && c.head == foot.goal.head,
            "{c:?}"
        );
        assert!(c.pos.x > root.base.x.add(r.ankle.x), "{c:?}");
        assert!(foot.planted(), "the landed foot remained marked airborne after stopping");
        let still = foot.contact.unwrap();
        for _ in 0..10 {
            let s = Stance { grounded: true, root: &root, head: 0,
                phase: phase(f64::from(at) * 0.02), lift_scale: ONE, linear: V3::ZERO,
                angular: 0, cycles: ZERO, gait: &g, floor: &flat };
            assert!(near(foot.step(&r, &s).pos, still.pos, 1e-4));
            assert!(foot.planted());
        }
        let mut bytes = blob::Blob::new();
        foot.save(&mut bytes);
        let mut restored = Foot::load(&mut blob::Scan::new(&bytes.v)).expect("stopped foot restores");
        let resumed_root = hull(root.base.add(V3::new(step, ZERO, ZERO)), 0);
        let resumed = Stance { grounded: true, root: &resumed_root, head: 0,
            phase: phase((f64::from(at) + 1.0) * 0.02), lift_scale: ONE,
            linear: V3::new(step, ZERO, ZERO), angular: 0, cycles: fx(0.02),
            gait: &g, floor: &flat };
        let next = foot.step(&r, &resumed);
        assert_eq!(next, restored.step(&r, &resumed));
        assert!(near(still.pos, next.pos, 0.035),
            "foot jumps when motion resumes: {:?} -> {:?}", still.pos, next.pos);
        let mut previous = next;
        let mut moved_again = false;
        for j in 2..80 {
            let next_root = hull(root.base.add(V3::new(step.mul(Fx::from_int(j)), ZERO, ZERO)), 0);
            let s = Stance { grounded: true, root: &next_root, head: 0,
                phase: phase((f64::from(at) + f64::from(j)) * 0.02), lift_scale: ONE,
                linear: V3::new(step, ZERO, ZERO), angular: 0, cycles: fx(0.02),
                gait: &g, floor: &flat };
            let contact = foot.step(&r, &s);
            assert_eq!(contact, restored.step(&r, &s), "restored foot diverged at {j}");
            assert!(near(previous.pos, contact.pos, 0.035), "foot jumped on resumed tick {j}");
            moved_again |= !foot.planted();
            previous = contact;
        }
        assert!(moved_again, "the foot did not resume its gait");
    }

    #[test]
    fn a_buckled_leg_folds_on_its_foot_with_the_knee_out() {
        let r = rig();
        let mut foot = Foot::default();
        let root = hull(v(3.0, 0.0, -2.0), radians(0.4));
        let c = foot.fold(&r, &root, radians(0.4), 350, &flat);
        // On the ground, where the rest foot would stand at this height.
        assert!((c.pos.y.sub(r.ankle.y)).abs() < MILLI, "{c:?}");
        // Drawn in under the hip to a third of the rest reach.
        let hip = to_world(&root, r.hip);
        let rest = to_world(&root, r.ankle);
        let reach = |p: V3| {
            V3::new(p.x.sub(hip.x), ZERO, p.z.sub(hip.z))
                .len_sq()
                .sqrt()
        };
        let want = reach(rest).mul(fx(0.35));
        assert!(
            (reach(c.pos).sub(want)).abs() < fx(0.01),
            "{:?} vs {want:?}",
            reach(c.pos)
        );
        assert!(foot.planted());
        // The leg still reaches its foot: the solve puts the ankle there.
        let pose = r.solve(to_local(&root, c.pos));
        assert!(near(to_world(&root, pose.ankle), c.pos, 1e-3), "{pose:?}");
    }

    #[test]
    fn flight_keeps_the_legs_with_the_hull_and_landing_replants() {
        let r = rig();
        let g = gait();
        let mut foot = Foot::default();
        let ground = hull(V3::ZERO, 0);
        let s = Stance {
            grounded: true,
            root: &ground,
            head: 0,
            phase: 0,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: ZERO,
            gait: &g,
            floor: &flat,
        };
        let planted = foot.step(&r, &s);
        let air = hull(v(0.0, 3.0, 0.0), radians(0.5));
        let s = Stance {
            grounded: false,
            root: &air,
            ..s
        };
        let flying = foot.step(&r, &s);
        assert!(near(
            flying.pos,
            to_world(&air, to_local(&ground, planted.pos)),
            1e-3
        ));
        assert!(!foot.planted());
        let s = Stance {
            grounded: true,
            root: &ground,
            ..s
        };
        assert_eq!(foot.step(&r, &s), planted);
    }
    #[test]
    fn rolling_probes_cover_only_the_grounded_tread() {
        let mut root = UnitBody::new(8, 8, 8, 1);
        let mut tire = UnitBody::new(7, 5, 3, 1);
        for z in 0..3 {
            for x in 0..7 {
                let y = if (2..=4).contains(&x) { 0 } else { 1 };
                tire.set(x, y, z, voxel::Part::Armour);
            }
        }
        root.push_segment(voxel::unit::Attach::flat((3, 2, 1), (3, 2, 1)), tire);
        let part = &root.segments[0];
        let wheel = Sole::from_segment(part, true);
        assert_eq!(wheel.probes().len(), 9);
        assert!(wheel.probes().iter().all(|p| p.y == wheel.min_y()));
        assert!(Sole::of(part).probes().iter().any(|p| p.y > wheel.min_y()));
    }

    #[test]
    fn starting_inside_swing_does_not_pop_the_foot_into_the_air() {
        let r = rig(); let g = gait(); let root = hull(V3::ZERO, 0);
        let mut foot = Foot::default();
        let mut s = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: ZERO,
            gait: &g, floor: &flat };
        let planted = foot.step(&r, &s);
        s.phase = angle::FULL * 9 / 10;
        s.cycles = Fx::from_ratio(1, 100);
        s.linear = V3::new(Fx::from_ratio(1, 250), ZERO, ZERO);
        let first = foot.step(&r, &s);
        assert_eq!(first, planted, "a phase offset skipped the beginning of the foot's swing");
        assert!(!foot.planted(), "lift-off must release the stance before moving the foot");
        let next = foot.step(&r, &s);
        assert!(next.pos.y > first.pos.y, "the active foot never lifted");
    }

    #[test]
    fn a_phase_wrap_cannot_instantly_land_an_unfinished_foot() {
        let r = rig(); let g = gait(); let root = hull(V3::ZERO, 0);
        let mut foot = Foot::default();
        let mut s = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: ZERO,
            gait: &g, floor: &flat };
        foot.step(&r, &s);
        s.cycles = Fx::from_ratio(1, 100);
        s.linear = V3::new(Fx::from_ratio(1, 250), ZERO, ZERO);
        s.phase = angle::FULL * 3 / 4;
        foot.step(&r, &s);
        s.phase += angle::FULL / 100;
        let previous = foot.step(&r, &s);
        s.phase = angle::FULL / 20;
        let next = foot.step(&r, &s);
        assert!(!foot.planted(), "the global phase teleported a raised foot onto its goal");
        assert!(next.pos.sub(previous.pos).len_sq() < g.lift.mul(g.lift), "foot jumped at wrap");
        let mut bytes = blob::Blob::new(); foot.save(&mut bytes);
        let mut copy = Foot::load(&mut blob::Scan::new(&bytes.v)).unwrap();
        for _ in 0..50 { assert_eq!(foot.step(&r, &s), copy.step(&r, &s)); }
        assert!(foot.planted(), "the wrap stranded the foot in mid-air");
    }

    #[test]
    fn swing_lifts_and_lands_with_smaller_vertical_steps_at_the_endpoints() {
        let r = rig(); let g = gait(); let root = hull(V3::ZERO, 0);
        let mut foot = Foot::default();
        let mut s = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: ZERO,
            gait: &g, floor: &flat };
        let rest = foot.step(&r, &s);
        s.phase = angle::FULL * 3 / 4;
        s.cycles = Fx::from_ratio(1, 100);
        let mut heights = vec![rest.pos.y];
        foot.step(&r, &s);
        for _ in 0..40 {
            s.phase = angle::norm(s.phase + angle::FULL / 100);
            heights.push(foot.step(&r, &s).pos.y);
            if foot.planted() { break; }
        }
        let deltas: Vec<_> = heights.windows(2).map(|v| v[1].sub(v[0])).collect();
        assert!(deltas.len() > 4);
        assert!(deltas[0] > ZERO && deltas[0] < deltas[1], "abrupt lift: {deltas:?}");
        let n = deltas.len();
        assert!(deltas[n-1].abs() < deltas[n-2].abs(), "abrupt landing: {deltas:?}");
        assert!(foot.planted());
    }

    #[test]
    fn a_raised_foot_clears_terrain_that_changes_during_its_swing() {
        let r = rig(); let g = gait(); let root = hull(V3::ZERO, 0);
        let height = std::cell::Cell::new(ZERO);
        let floor = |_: Fx, _: Fx| height.get();
        let mut foot = Foot::default();
        let mut s = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: ZERO,
            gait: &g, floor: &floor };
        foot.step(&r, &s);
        s.phase = angle::FULL * 3 / 4; s.cycles = Fx::from_ratio(1, 100);
        foot.step(&r, &s);
        height.set(g.lift.mul(Fx::from_int(3)));
        let c = foot.step(&r, &s);
        for p in r.sole.probes() {
            let [x, y, z] = c.axes();
            let world = c.pos.add(x.scale(p.x)).add(y.scale(p.y)).add(z.scale(p.z));
            assert!(world.y >= height.get(), "the swinging sole entered newly raised ground");
        }
    }

    #[test]
    fn a_crawl_started_swing_honours_its_forecast_landing_bound() {
        let r=rig();let g=gait();let root=hull(V3::ZERO,0);
        let mut foot=Foot::default();
        let mut s=Stance {grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,
            linear:V3::ZERO,angular:0,cycles:ZERO,gait:&g,floor:&flat};
        foot.step(&r,&s);
        s.phase=angle::FULL*3/4;s.cycles=Fx::from_ratio(1,100_000);
        foot.step(&r,&s);assert!(!foot.planted());
        let time=foot.next_landing(&r,&g,s.cycles).unwrap();
        let ticks=time.to_int_trunc()+i32::from(time.raw()&0xffff_ffff!=0);
        assert!(ticks<=40,"unbounded crawl landing forecast");
        for _ in 0..=ticks {foot.step(&r,&s);}
        assert!(foot.planted(),"positive crawl input left the foot hovering beyond its promised landing");
    }

    #[test]
    fn braking_to_a_crawl_finishes_the_raised_foot_at_its_committed_pace() {
        let r = rig(); let g = gait(); let root = hull(V3::ZERO, 0);
        let mut foot = Foot::default();
        let mut s = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: ZERO,
            gait: &g, floor: &flat };
        foot.step(&r, &s);
        s.phase = angle::FULL * 3 / 4; s.cycles = Fx::from_ratio(1, 100);
        foot.step(&r, &s);
        for _ in 0..8 { foot.step(&r, &s); }
        assert!(!foot.planted());
        s.cycles = Fx::from_ratio(1, 100_000);
        for _ in 0..30 { foot.step(&r, &s); }
        assert!(foot.planted(), "braking left a raised foot hovering at crawl cadence");
        let landed = foot.contact.unwrap();
        for _ in 0..10 { assert_eq!(foot.step(&r, &s), landed); }
    }

    #[test]
    fn raised_ground_at_liftoff_cannot_launch_the_foot_beyond_its_links_or_break_a_save() {
        let r = rig(); let g = gait(); let root = hull(V3::ZERO, 0);
        let height = std::cell::Cell::new(ZERO);
        let floor = |_: Fx, _: Fx| height.get();
        let mut foot = Foot::default();
        let mut s = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: ZERO,
            gait: &g, floor: &floor };
        foot.step(&r, &s);
        height.set(Fx::from_int(200));
        s.phase = angle::FULL * 3 / 4; s.cycles = Fx::from_ratio(1, 100);
        foot.step(&r, &s);
        assert!(foot.clearance <= r.l1.add(r.l2), "unreachable lift {:?}", foot.clearance);
        let mut bytes = blob::Blob::new(); foot.save(&mut bytes);
        assert!(Foot::load(&mut blob::Scan::new(&bytes.v)).is_some(), "an ordinary step made an unloadable snapshot");
    }

    #[test]
    fn a_small_ledge_does_not_amplify_the_entire_swing_to_leg_height() {
        let sole = Sole::point(ZERO);
        let floor = |x: Fx, _: Fx| if x > Fx::from_ratio(1, 100) {Fx::from_int(3)} else {ZERO};
        let from = sole.contact(V3::ZERO, 0, &floor);
        let to = sole.contact(V3::new(Fx::from_int(20), ZERO, ZERO), 0, &floor);
        let lift = Fx::from_int(4);
        let clearance = sole.clearance(from, to, lift, &floor);
        assert!(clearance <= Fx::from_int(7), "30 cm ledge amplified swing: {clearance:?}");
    }

    #[test]
    fn a_level_sole_reuses_samples_without_losing_a_high_centre_probe() {
        let sole = Sole::from_probes((-1..=1).flat_map(|x| (-1..=1).map(move |z|
            V3::new(Fx::from_int(x), Fx::from_ratio(-1, 4), Fx::from_int(z)))).collect());
        let calls = std::cell::Cell::new(0usize);
        let floor = |x: Fx, z: Fx| {
            calls.set(calls.get() + 1);
            if x == ZERO && z == ZERO { Fx::from_int(2) } else { ZERO }
        };
        let c = sole.contact(V3::ZERO, 0, &floor);
        assert_eq!(c.normal, V3::UP);
        assert_eq!(c.pos.y, Fx::from_ratio(9, 4));
        assert_eq!(calls.get(), 9, "the unchanged footprint was queried twice");
        let slope = |x: Fx, _: Fx| x.mul(Fx::from_ratio(1, 5));
        let c = sole.contact(V3::ZERO, 0, &slope);
        assert_ne!(c.normal, V3::UP);
        let [x, y, z] = c.axes();
        for p in sole.probes() {
            let world = c.pos.add(x.scale(p.x)).add(y.scale(p.y)).add(z.scale(p.z));
            assert!(world.y.add(Fx::from_ratio(1, 1000)) >= slope(world.x, world.z));
        }
    }

    #[test]
    fn climbing_onto_a_high_riser_does_not_double_count_step_rise_above_the_knee() {
        let body = voxel::unit::spider();
        let rig = rigs_of(&body).remove(1);
        let root = hull(V3::new(ZERO, Fx::from_ratio(1309, 100), ZERO), 0);
        let width = rig.sole.width();
        let edge = rig.ankle.x.add(width).add(ONE);
        let floor = |x: Fx, _: Fx| if x > edge { Fx::from_int(60) } else { Fx::from_int(16) };
        let from = rig.sole.contact(to_world(&root, V3::new(rig.ankle.x, rig.ankle.y, rig.ankle.z)), 0, &floor);
        let to = rig.sole.contact(to_world(&root, V3::new(rig.ankle.x.add(width.mul(Fx::from_int(4))), Fx::from_int(47), rig.ankle.z)), 0, &floor);
        assert_eq!(to.pos.y.sub(from.pos.y), Fx::from_int(44),
            "the full sole must start below and land above the ledge");
        let lift = Fx::from_int(10);
        let clearance = rig.sole.clearance(from, to, lift, &floor);
        let mut foot = Foot {
            contact: Some(from),
            anchor: None,
            from,
            goal: to,
            swing: true,
            clearance,
            progress: Fx::from_ratio(1, 2),
            cadence: Fx::from_ratio(1, 8),
            ..Foot::default()
        };
        let (mid, _) = foot.swing_contact(&rig, Fx::from_ratio(1, 2), &floor);
        assert!(mid.pos.y <= to.pos.y.add(lift).add(MILLI),
            "step-up apex {:?} overshot plateau+lift {:?}", mid.pos.y, to.pos.y.add(lift));
        let pose = rig.solve_contact(to_local(&root, mid.pos));
        assert!(pose.ankle.y < pose.knee.y,
            "mid-swing ankle {:?} rose above knee {:?}", pose.ankle.y, pose.knee.y);
        // Arriving half keeps an overstretched airborne contact inside physical link reach.
        foot.from = Contact { pos: to_world(&root, V3::new(rig.hip.x, Fx::from_int(-120), rig.hip.z)), head: 0, normal: V3::UP };
        foot.goal = to;
        foot.progress = Fx::from_ratio(3, 5);
        let g = Gait { stride: Fx::from_int(44), duty: Fx::from_ratio(3, 4), lift, offset: [0; 4] };
        let stance = Stance { grounded: true, root: &root, head: 0, phase: angle::FULL * 4 / 5,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: Fx::from_ratio(1, 20), gait: &g, floor: &floor };
        let stepped = foot.step(&rig, &stance);
        assert!(rig.contact_reachable(to_local(&root, stepped.pos)),
            "arriving airborne contact {:?} left physical reach", stepped.pos);
    }

    #[test]
    fn arriving_free_swing_matches_physical_reach_without_admitting_support() {
        let body = voxel::unit::spider();
        let rig = rigs_of(&body).remove(1);
        let root = hull(V3::new(ZERO, Fx::from_ratio(1309, 100), ZERO), 0);
        let floor = |_: Fx, _: Fx| Fx::from_int(16);
        let goal = rig.sole.contact(to_world(&root, rig.ankle), 0, &floor);
        let from = Contact { pos: goal.pos.add(V3::new(Fx::from_int(500), ZERO, ZERO)), ..goal };
        let gait = Gait { stride: Fx::from_int(44), duty: Fx::from_ratio(3, 4), lift: Fx::from_int(10), offset: [0; 4] };
        let stance = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: ZERO, gait: &gait, floor: &floor };
        for (progress, arriving) in [(Fx::from_ratio(3, 5), true), (Fx::from_ratio(1, 4), false)] {
            let mut foot = Foot { contact: Some(from), anchor: Some(from), base: root.base, from, goal, swing: true,
                progress, clearance: gait.lift, cadence: Fx::from_ratio(1, 80), ..Foot::default() };
            let next = progress.add(Fx::from_ratio(1, 80).div(ONE.sub(gait.duty)));
            let (raw, _) = foot.swing_contact(&rig, next, &floor);
            assert!(!rig.contact_reachable(to_local(&root, raw.pos)), "fixture must exceed reach");
            let contact = foot.step(&rig, &stance);
            if arriving {
                assert!(rig.contact_reachable(to_local(&root, contact.pos)), "executed arriving contact stayed beyond the links");
            } else {
                assert_eq!(contact, raw, "departing contact must remain visible to TransitionReason::Reach");
            }
            assert!(foot.swing && !foot.planted() && !foot.ready(),
                "an airborne reach correction cannot admit support");
            assert_eq!(foot.anchor, Some(from), "reach fitting cannot move the takeoff anchor");
        }
    }

    #[test]
    fn final_frame_projection_preserves_planted_and_departing_and_traces_only_free_contacts() {
        let (rig,root,original,_,_)=live_fixture();
        let far=rig.hip.add(V3::new(rig.l1.add(rig.l2).mul(Fx::from_int(2)),ZERO,ZERO));
        for (swing,progress) in [(false,ZERO),(true,Fx::from_ratio(1,4)),(true,Fx::from_ratio(3,4))] {
            let mut foot=original.clone();foot.swing=swing;foot.progress=progress;
            foot.contact=Some(Contact{pos:to_world(&root,far),..original.contact.unwrap()});
            let before=foot.clone();let mut trace=AnchorTrace::default();
            foot.clamp_arriving_reach(&rig,&root,0,None,Some(&mut trace));
            if swing && progress>Fx::from_ratio(1,2) {
                assert!(rig.contact_reachable(to_local(&root,foot.contact.unwrap().pos)));
                assert_eq!((foot.anchor,foot.from,foot.goal,foot.progress,foot.support),(before.anchor,before.from,before.goal,before.progress,before.support));
                assert!(!foot.ready());assert_eq!(trace.events().len(),1);
                let e=trace.events()[0];assert_eq!(e.reason,AnchorReason::Reproject);
                assert!(!e.planted_before && !e.planted_after);assert_eq!(e.before,before.contact);assert_eq!(e.after,foot.contact);
            } else {assert_eq!(foot,before);assert!(trace.events().is_empty());}
            proof_roundtrip(&foot);
        }
    }

    #[test]
    fn failed_touchdown_retry_only_bounds_unreachable_lower_targets_without_granting_ready() {
        let (rig,root,original,_,_)=live_fixture();
        let gait=Gait{stride:Fx::from_int(8),duty:Fx::from_ratio(3,4),lift:Fx::ONE,offset:[0;4]};
        for depth in [-100,100] {
            let floor=|_:Fx,_:Fx|Fx::from_int(depth);
            let from=original.contact.unwrap();let goal=Contact{pos:V3::new(from.pos.x,Fx::from_int(-100),from.pos.z),..from};
            let mut foot=Foot{contact:Some(from),anchor:Some(from),base:root.base,from,goal,swing:true,progress:Fx::from_ratio(99,100),cadence:Fx::from_ratio(1,10),..Foot::default()};
            let stance=Stance{grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,linear:V3::ZERO,angular:0,cycles:ONE,gait:&gait,floor:&floor};
            let mut trace=AnchorTrace::default();foot.step_supported_traced(&rig,&stance,false,false,true,Some(&mut trace));
            assert!(trace.events().iter().any(|e|e.reason==AnchorReason::LandingRejected));
            assert!(foot.swing && foot.departing() && !foot.planted() && !foot.ready());assert_eq!(foot.anchor,Some(from));
            assert!(rig.contact_reachable(to_local(&root,foot.contact.unwrap().pos)));
            if depth<0 {assert!(rig.contact_reachable(to_local(&root,foot.goal.pos)),"retry over a pit must stay in physical reach");}
            else {assert!(!rig.contact_reachable(to_local(&root,foot.goal.pos)),"an upper obstruction cannot be hidden as a lower retry");}
            proof_roundtrip(&foot);
        }
    }

    #[test]
    fn locked_swing_over_deep_cliff_bounds_abyss_goal_without_moving_anchor_or_admitting_support() {
        let body = voxel::unit::spider();
        let rig = rigs_of(&body).remove(6);
        let root = hull(V3::new(ZERO, Fx::from_ratio(6609, 100), ZERO), 0);
        let ramp_floor = |_: Fx, _: Fx| Fx::from_int(66);
        let abyss_floor = |_: Fx, _: Fx| Fx::from_int(16);
        let from = rig.sole.contact(to_world(&root, rig.ankle), 0, &ramp_floor);
        let abyss_goal = rig.sole.contact(to_world(&root, rig.ankle), 0, &abyss_floor);
        assert!(!rig.contact_reachable(to_local(&root, abyss_goal.pos)));
        let gait = Gait { stride: Fx::from_int(44), duty: Fx::from_ratio(3, 4), lift: Fx::from_int(10), offset: [0; 4] };
        let stance = Stance { grounded: true, root: &root, head: 0, phase: 0,
            lift_scale: ONE, linear: V3::ZERO, angular: 0, cycles: Fx::from_ratio(1, 40), gait: &gait, floor: &abyss_floor };
        let mut foot = Foot { contact: Some(from), anchor: Some(from), base: root.base, from, goal: abyss_goal,
            swing: true, progress: Fx::from_ratio(38, 100), clearance: ZERO, cadence: Fx::from_ratio(1, 40), ..Foot::default() };
        let contact = foot.step_supported(&rig, &stance, true, false, true);
        assert!(foot.departing(), "fixture must stay in the departing half");
        assert!(rig.contact_reachable(to_local(&root, contact.pos)),
            "abyss goal pulled departing foot outside physical reach: {:?}", contact.pos);
        assert!(foot.swing && !foot.planted() && !foot.ready(),
            "cliff swing must not admit support");
        assert_eq!(foot.anchor, Some(from), "abyss goal bound must not alter takeoff anchor");
        assert_eq!(foot.from,from,"abyss goal bound must not replace the departing trajectory origin");
        proof_roundtrip(&foot);
    }



    #[test]
    fn abyss_goal_envelope_respects_lock_lift_direction_and_keeps_takeoff_evidence() {
        let body=voxel::unit::spider();let rig=rigs_of(&body).remove(6);
        let root=hull(V3::new(ZERO,Fx::from_ratio(6609,100),ZERO),0);
        let start_floor=|_:Fx,_:Fx|Fx::from_int(66);
        let from=rig.sole.contact(to_world(&root,rig.ankle),0,&start_floor);
        for (lock,y,lift,bounded) in [(true,16,10,true),(false,16,10,false),(true,16,1000,false),(true,116,10,false)] {
            let floor=|_:Fx,_:Fx|Fx::from_int(y);
            let goal=rig.sole.contact(to_world(&root,rig.ankle),0,&floor);
            let gait=Gait{stride:Fx::from_int(44),duty:Fx::from_ratio(3,4),lift:Fx::from_int(lift),offset:[0;4]};
            let stance=Stance{grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,linear:V3::ZERO,angular:0,cycles:Fx::from_ratio(1,40),gait:&gait,floor:&floor};
            let mut foot=Foot{contact:Some(from),anchor:Some(from),base:root.base,from,goal,swing:true,progress:Fx::from_ratio(38,100),clearance:ZERO,cadence:Fx::from_ratio(1,40),..Foot::default()};
            let mut trace=AnchorTrace::default();let contact=foot.step_supported_traced(&rig,&stance,true,false,lock,Some(&mut trace));
            let events:Vec<_>=trace.events().iter().filter(|e|e.reason==AnchorReason::GoalEnvelope).collect();
            assert_eq!(!events.is_empty(),bounded,"lock={lock} y={y} lift={lift}");
            assert_eq!(foot.anchor,Some(from));assert_eq!(foot.from,from);
            assert!(foot.swing && foot.departing() && !foot.ready() && !foot.planted());
            if bounded {
                assert!(rig.contact_reachable(to_local(&root,contact.pos)));
                assert_eq!(events.len(),1);let e=events[0];assert_eq!(e.before,Some(goal));assert_eq!(e.after,Some(foot.goal));assert!(!e.planted_before && !e.planted_after);
            }
            proof_roundtrip(&foot);
        }
    }

    #[test]
    fn abyss_goal_envelope_does_not_hide_an_unreachable_actual_departing_origin() {
        let body=voxel::unit::spider();let rig=rigs_of(&body).remove(6);
        let root=hull(V3::new(ZERO,Fx::from_ratio(6609,100),ZERO),0);
        let start_floor=|_:Fx,_:Fx|Fx::from_int(66);let floor=|_:Fx,_:Fx|Fx::from_int(16);
        let mut from=rig.sole.contact(to_world(&root,rig.ankle),0,&start_floor);from.pos.x=from.pos.x.add(Fx::from_int(500));
        let goal=rig.sole.contact(to_world(&root,rig.ankle),0,&floor);
        let gait=Gait{stride:Fx::from_int(44),duty:Fx::from_ratio(3,4),lift:Fx::from_int(10),offset:[0;4]};
        let stance=Stance{grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,linear:V3::ZERO,angular:0,cycles:Fx::from_ratio(1,40),gait:&gait,floor:&floor};
        let mut foot=Foot{contact:Some(from),anchor:Some(from),base:root.base,from,goal,swing:true,progress:Fx::from_ratio(38,100),clearance:ZERO,cadence:Fx::from_ratio(1,40),..Foot::default()};
        let contact=foot.step_supported(&rig,&stance,true,false,true);
        assert!(foot.departing());assert_eq!(foot.from,from);assert_eq!(foot.anchor,Some(from));
        assert!(!rig.contact_reachable(to_local(&root,from.pos)));
        assert!(!rig.contact_reachable(to_local(&root,contact.pos)),"actual departing error must remain visible to the motor's Reach check");
        assert!(!foot.ready() && !foot.planted());proof_roundtrip(&foot);
    }

    #[test]
    fn ready_alternative_memo_indexed_table_and_lazy_planes_match_unmemoized_with_zero_repeat_reads() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct StoneSurface<'a> {
            samples: &'a AtomicUsize,
            armed: &'a AtomicBool,
            reject_all: bool,
        }
        impl StoneSurface<'_> {
            fn terrain_y(x: Fx, z: Fx) -> Fx {
                let ix = (x.raw() >> 32) as i32;
                let iz = (z.raw() >> 32) as i32;
                let bump = ((ix.wrapping_mul(17) ^ iz.wrapping_mul(31)).rem_euclid(5)) - 2;
                Fx::from_int(32 + bump)
            }
        }
        impl Surface for StoneSurface<'_> {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                if self.armed.load(Ordering::Relaxed) {
                    self.samples.fetch_add(1, Ordering::Relaxed);
                }
                let h = Self::terrain_y(x, z);
                let ix = (x.raw() >> 32) as i32;
                let iz = (z.raw() >> 32) as i32;
                let valid = if self.reject_all || (ix + iz).rem_euclid(3) == 0 {
                    Validity::Unsupported
                } else {
                    Validity::Supported
                };
                Sample {
                    height: h,
                    source: SupportRef { kind: 0, id: 0, content: h.raw() as u64, pose: 0 },
                    validity: valid,
                }
            }
            fn validity(&self, _source: SupportRef) -> Validity {
                Validity::Supported
            }
        }

        let body = voxel::unit::spider();
        let rigs = rigs_of(&body);
        let profile = modding::walking_terrain::Capability {
            min_support_pct: 50,
            sole_ready_pct: 60,
            sole_gap_mm: 120,
            min_up_pct: 70,
            stance_reach_pct: 98,
            stance_drop_pct: 100,
            ..live_fixture().4
        };
        let floor_reads = AtomicUsize::new(0);
        let sample_reads = AtomicUsize::new(0);
        let armed = AtomicBool::new(false);
        let floor = |x: Fx, z: Fx| {
            if armed.load(Ordering::Relaxed) {
                floor_reads.fetch_add(1, Ordering::Relaxed);
            }
            StoneSurface::terrain_y(x, z)
        };

        for reject_all in [false, true] {
            let surface = StoneSurface { samples: &sample_reads, armed: &armed, reject_all };
            let memo = AlternativeMemo::default();
            for up in [
                V3::UP,
                unit_or(V3::new(Fx::from_ratio(18, 100), ONE, Fx::from_ratio(-14, 100)), V3::UP),
            ] {
                for head in [-511, 0, 733, angle::FULL / 6] {
                    let base = V3::new(Fx::from_int(128), Fx::from_int(32), Fx::from_int(128));
                    let root = Frame::new(&body, base, head, up);
                    for rig in &rigs {
                        let world_ankle = to_world(&root, rig.lane_target(rig.ankle));
                        let contact = rig.sole.contact(world_ankle, head.wrapping_add(rig.lane.head), &floor);
                        let foot = Foot {
                            from: Contact { pos: contact.pos.sub(V3::new(ONE, ZERO, ZERO)), ..contact },
                            goal: contact,
                            ..Foot::default()
                        };
                        let fast = foot.ready_alternative_memo(rig, &root, head, contact, &surface, &floor, profile, Some(&memo));
                        let exact = foot.ready_alternative_memo(rig, &root, head, contact, &surface, &floor, profile, None);
                        assert_eq!(fast, exact, "reject_all={reject_all} head={head} up={up:?}");
                        let mut legacy=Legacy20Entry{offsets:std::array::from_fn(|_|Legacy20Offset::default())};
                        assert_eq!(fast,Foot::legacy20_ready_alternative(&mut legacy,rig,&root,head,contact,false,&surface,&floor,profile),
                            "pre20 scalar: reject_all={reject_all} head={head} up={up:?}");
                    }
                }
            }
            if reject_all {
                let base2 = V3::new(Fx::from_ratio(12805, 100), Fx::from_int(32), Fx::from_ratio(12803, 100));
                let root2 = Frame::new(&body, base2, 0, V3::UP);
                let rig = &rigs[0];
                let base0 = V3::new(Fx::from_int(128), Fx::from_int(32), Fx::from_int(128));
                let root0 = Frame::new(&body, base0, 0, V3::UP);
                let contact = rig.sole.contact(to_world(&root0, rig.lane_target(rig.ankle)), rig.lane.head, &floor);
                let foot = Foot {
                    from: Contact { pos: contact.pos.sub(V3::new(ONE, ZERO, ZERO)), ..contact },
                    goal: contact,
                    ..Foot::default()
                };
                let _ = foot.ready_alternative_memo(rig, &root0, 0, contact, &surface, &floor, profile, Some(&memo));
                floor_reads.store(0, Ordering::Relaxed);
                sample_reads.store(0, Ordering::Relaxed);
                armed.store(true, Ordering::Relaxed);
                let again = foot.ready_alternative_memo(rig, &root2, 0, contact, &surface, &floor, profile, Some(&memo));
                armed.store(false, Ordering::Relaxed);
                assert_eq!(again, None);
                assert_eq!(floor_reads.load(Ordering::Relaxed), 0);
                assert_eq!(sample_reads.load(Ordering::Relaxed), 0);
            }
        }
    }
    #[test]
    fn indexed_alt_memo_matches_pre20_geometry_after_eviction_and_rig_changes() {
        let (base_rig,base_root,foot,surface,profile)=live_fixture();
        let memo=AlternativeMemo::default(); let mut accepted=0;
        // The same terrain key is reused after changing root, hip, ankle, sole and lane.
        for pass in 0..3 {
            for change in 0..9 {
                let mut rig=base_rig.clone();let mut root=base_root;
                match change {
                    1=>root.base.x=Fx::from_ratio(1,5),
                    2=>root.base.y=Fx::from_ratio(1,2),
                    3=>rig.hip.x=rig.hip.x.add(Fx::from_ratio(1,3)),
                    4=>rig.ankle.z=rig.ankle.z.sub(Fx::from_ratio(1,3)),
                    5=>{
                        let mut probes = rig.sole.probes;
                        probes[0].y=probes[0].y.sub(Fx::from_ratio(1,4));
                        rig.sole = Sole::from_probes(probes);
                    }
                    6=>rig.lane.head=733,
                    7=>{root.y=unit_or(v(0.18,1.0,-0.14),V3::UP);root.x=unit_or(X.sub(root.y.scale(X.dot(root.y))),X);root.z=root.x.cross(root.y);},
                    8=>root.base.x=Fx::from_int(20),_=>{}
                }
                let contact=foot.goal;
                let mut entry=Legacy20Entry{offsets:std::array::from_fn(|_|Legacy20Offset::default())};
                let expected=Foot::legacy20_ready_alternative(&mut entry,&rig,&root,0,contact,false,&surface,&flat,profile);
                let actual=foot.ready_alternative_memo(&rig,&root,0,contact,&surface,&flat,profile,Some(&memo));
                assert_eq!(actual,expected,"pass={pass} change={change}");accepted+=usize::from(actual.is_some());
            }
        }
        assert!(accepted>0,"oracle must exercise accepted placements");
        // Force round-robin replacement at the last bit of the last way word.
        let mut colliding=Vec::new();
        for i in 0..100_000 {
            let pos=foot.goal.pos.add(V3::new(Fx::from_ratio(i,10000),ZERO,ZERO));
            let key=AltKey{lane_head:base_rig.lane.head,scale:base_root.scale,head:0,pos,sign_neg:false};
            if AlternativeMemo::hash_key(&key)==ALT_BUCKETS-1 {colliding.push(pos);if colliding.len()==7 {break;}}
        }
        assert_eq!(colliding.len(),7);
        for &pos in colliding.iter().chain(colliding.iter().rev()) {
            let contact=Contact{pos,..foot.goal};
            let mut entry=Legacy20Entry{offsets:std::array::from_fn(|_|Legacy20Offset::default())};
            let expected=Foot::legacy20_ready_alternative(&mut entry,&base_rig,&base_root,0,contact,false,&surface,&flat,profile);
            assert_eq!(foot.ready_alternative_memo(&base_rig,&base_root,0,contact,&surface,&flat,profile,Some(&memo)),expected);
        }
        // Grow beyond the initial 16 entries, fill/evict throughout the directory,
        // then revisit the colliding keys after Vec relocation.
        for i in 0..1024 {
            let contact=Contact{pos:foot.goal.pos.add(V3::new(Fx::from_ratio(i,100),ZERO,ZERO)),..foot.goal};
            let mut entry=Legacy20Entry{offsets:std::array::from_fn(|_|Legacy20Offset::default())};
            let expected=Foot::legacy20_ready_alternative(&mut entry,&base_rig,&base_root,0,contact,false,&surface,&flat,profile);
            assert_eq!(foot.ready_alternative_memo(&base_rig,&base_root,0,contact,&surface,&flat,profile,Some(&memo)),expected);
        }
        let table=memo.table.get().unwrap().borrow();
        assert!(table.entries.len()>16 && table.entries.len()<=2*ALT_BUCKETS);
        for slots in &table.slots {for &idx in slots {assert!(idx==u16::MAX || usize::from(idx)<table.entries.len());}}
    }

    #[test]
    fn sole_fast_paths_match_pre20_fixed_point_contacts_and_axes() {
        let body=voxel::unit::spider();let rigs=rigs_of(&body);
        for head in [0,-733,511,angle::FULL,angle::FULL/3] {
            for normal in [V3::UP,unit_or(v(0.18,1.0,-0.14),V3::UP),unit_or(v(-0.7,1.0,0.3),V3::UP)] {
                let contact=Contact{pos:V3::ZERO,head,normal};assert_eq!(contact.axes(),contact.legacy20_axes());
            }
            for rig in &rigs {for mode in 0..3 {
                let floor=|x:Fx,z:Fx|match mode {0=>Fx::from_int(24),1=>x.mul(Fx::from_ratio(1,3)).add(z.mul(Fx::from_ratio(1,7))),_=>Fx::from_int(((x.raw()>>32) as i32 ^ (z.raw()>>32) as i32).rem_euclid(4))};
                let at=rig.ankle;
                assert_eq!(rig.sole.contact(at,head,&floor),rig.sole.legacy20_contact(at,head,&floor));
                for n in [V3::UP,unit_or(v(0.3,1.0,-0.2),V3::UP)] {assert_eq!(rig.sole.height(at,head,n,&floor),rig.sole.legacy20_height(at,head,n,&floor));}
            }}
        }
    }

    #[test]
    fn unclimbable_sheer_wall_refuses_perch_and_holds_swing_while_climbable_step_and_ramp_pass() {
        let body = voxel::unit::spider();
        let rigs = rigs_of(&body);
        let profile = modding::walking_terrain::Tuning::from_ron(include_str!("../../../data/walking-terrain.ron")).unwrap().spider;
        let root_level = Frame::new(
            &body,
            V3::new(Fx::from_int(1150), Fx::from_int(16), Fx::from_int(1024)),
            0,
            V3::UP,
        );
        let root_pitched = Frame::new(
            &body,
            V3::new(Fx::from_int(1150), Fx::from_int(16), Fx::from_int(1024)),
            0,
            unit_or(V3::new(Fx::from_ratio(-25, 100), ONE, ZERO), V3::UP),
        );
        let rig = rigs.iter().max_by_key(|r| r.ankle.x.raw()).unwrap();
        let foot_head = rig.lane.head;
        let at_ahead = to_world(&root_level, rig.lane_target(rig.ankle));
        let (fc, fs) = (angle::cos(foot_head), angle::sin(foot_head));
        let tip_dx = rig.sole.probes.iter().map(|p| turned_cs(*p, foot_head, fc, fs).x).max().unwrap_or(ZERO);
        let wall_x = at_ahead.x.add(tip_dx).sub(Fx::from_int(2));

        // 1. Climbable step (h = 28 == max_step) and gradual ramp (h = 50) both pass.
        let step28 = |x: Fx, _z: Fx| {
            if x >= wall_x { Fx::from_int(44) } else { Fx::from_int(16) }
        };
        let ramp50 = |x: Fx, _z: Fx| {
            if x <= Fx::from_int(1150) {
                Fx::from_int(16)
            } else if x >= Fx::from_int(1270) {
                Fx::from_int(66)
            } else {
                Fx::from_int(16).add(x.sub(Fx::from_int(1150)).mul(Fx::from_ratio(50, 120)))
            }
        };
        assert!(rig.step_climbable(&root_level, rig.sole.contact(at_ahead, foot_head, &step28), &step28, profile));
        assert!(rig.step_climbable(&root_level, rig.sole.contact(at_ahead, foot_head, &ramp50), &ramp50, profile));

        // 2. Unclimbable sheer wall (h = 44 > max_step) is refused even under nose-up pitch.
        let wall44 = |x: Fx, _z: Fx| {
            if x >= wall_x { Fx::from_int(60) } else { Fx::from_int(16) }
        };
        let perched = rig.sole.contact(at_ahead, foot_head, &wall44);
        assert!(perched.pos.y >= Fx::from_int(60));
        assert!(!rig.step_climbable(&root_level, perched, &wall44, profile));
        assert!(!rig.step_climbable(&root_pitched, perched, &wall44, profile));

        // 3. Retracted neutral lands cleanly on the flat ground in front of the wall with forward shin.
        let retracted = rig.retracted_neutral(&root_level, foot_head, &wall44, profile);
        assert!(rig.step_sole_climbable(&root_level, retracted, &wall44, profile));
        assert!(retracted.pos.y <= Fx::from_int(26), "expected ground sole height, got {:?}", retracted.pos);
        assert!(
            rig.sole.height(retracted.pos, retracted.head, retracted.normal, &wall44) <= Fx::from_int(26),
            "retracted sole probes must clear unclimbable wall face, got pos={:?}",
            retracted.pos,
        );
        let local_ret = to_local(&root_level, retracted.pos);
        let pose = rig.solve_contact(local_ret);
        assert!(pose.ankle.sub(pose.knee).dot(rig.rest_axis) > ZERO);

        // 4. Clearance and swing_contact_checked do not vault or teleport onto the wall roof.
        let pre_x = wall_x.sub(Fx::from_int(12));
        let from = rig.sole.contact(V3::new(pre_x, Fx::from_int(16), at_ahead.z.sub(Fx::from_int(16))), foot_head, &wall44);
        let graze_to = Contact { pos: V3::new(wall_x.add(Fx::from_int(2)), from.pos.y, at_ahead.z.add(Fx::from_int(16))), head: foot_head, normal: V3::UP };
        let lift = Fx::from_int(8);
        assert!(rig.sole.clearance(from, graze_to, lift, &wall44) > lift);
        let checked_clr = rig.sole_clearance_checked(&root_level, from, graze_to, lift, &wall44, Some(profile));
        assert_eq!(checked_clr, lift, "unclimbable wall graze must not inflate vertical arc");

        let foot = Foot {
            from,
            goal: Contact { pos: V3::new(wall_x.add(Fx::from_int(8)), from.pos.y, from.pos.z), head: foot_head + angle::FULL / 8, ..from },
            contact: Some(from),
            clearance: lift,
            swing: true,
            ..Foot::default()
        };
        let (held, waiting) = foot.swing_contact_checked(rig, Fx::from_ratio(1, 2), &wall44, Some((&root_level, profile)));
        assert!(waiting, "sole grazing unclimbable wall must hold pre-wall contact");
        assert!(held.pos.y < Fx::from_int(40), "sole must not teleport onto y=60 wall roof: {:?}", held.pos);
    }

    #[test]
    fn step_height_boundary_is_exact_and_independent_of_hull_pitch() {
        let body=voxel::unit::spider();let rig=rigs_of(&body).remove(0);
        let profile=modding::walking_terrain::Tuning::from_ron(include_str!("../../../data/walking-terrain.ron")).unwrap().spider;
        let base=V3::new(Fx::from_int(128),Fx::from_int(16),Fx::from_int(128));
        let depth=rig.sole.probes.iter().map(|p|p.y.neg()).max().unwrap();
        let low=base.y.add(rig.ankle.y).sub(depth);
        let limit=Fx::from_ratio(profile.max_step_cm,i32::from(voxel::unit::WORLD_MM)/10);
        let at=base.add(V3::new(Fx::from_int(50),ZERO,ZERO));
        for delta in [Fx(-1),ZERO,Fx(1)] {
            let high=low.add(limit).add(delta);
            let floor=|x:Fx,_z:Fx|if x>=base.x.add(Fx::from_int(25)){high}else{low};
            for up in [V3::UP,unit_or(v(-0.25,1.0,0.0),V3::UP),unit_or(v(0.25,1.0,0.0),V3::UP)] {
                let root=Frame::new(&body,base,0,up);
                assert_eq!(rig.step_climbable_to(&root,at,high,&floor,profile),delta<=ZERO,"delta={delta:?} up={up:?}");
                assert!(rig.step_climbable_to(&root,at,low.sub(Fx::from_int(100)),&floor,profile),"drop must keep its separate reach/Ready checks");
            }
        }
    }

    #[test]
    fn wall_finish_and_retry_restore_without_roof_ready_or_anchor_drift() {
        use nav::vehicle::support::{Sample,SupportRef,Surface,Validity};
        struct Ground<'a>(&'a dyn Fn(Fx,Fx)->Fx);
        impl Surface for Ground<'_> {
            fn sample(&self,x:Fx,_y:Fx,z:Fx)->Sample {
                let h=(self.0)(x,z);Sample{height:h,source:SupportRef{kind:0,id:0,content:h.raw() as u64,pose:0},validity:Validity::Supported}
            }
            fn validity(&self,_:SupportRef)->Validity {Validity::Supported}
        }
        let body=voxel::unit::spider();let rigs=rigs_of(&body);let rig=rigs.iter().max_by_key(|r|r.ankle.x).unwrap();
        let profile=modding::walking_terrain::Tuning::from_ron(include_str!("../../../data/walking-terrain.ron")).unwrap().spider;
        let root=Frame::new(&body,V3::new(Fx::from_int(1150),Fx::from_int(16),Fx::from_int(1024)),0,V3::UP);
        let at=to_world(&root,rig.lane_target(rig.ankle));let head=rig.lane.head;
        let tip=rig.sole.probes.iter().map(|p|turned(*p,head).x).max().unwrap();let edge=at.x.add(tip).sub(Fx::from_int(2));
        let floor=|x:Fx,_z:Fx|if x>=edge {Fx::from_int(60)}else{Fx::from_int(16)};
        let from=rig.retracted_neutral(&root,head,&floor,profile);
        let goal=rig.sole.contact(at,head.wrapping_add(angle::FULL/8),&floor);
        let mut foot=Foot{contact:Some(from),anchor:Some(from),from,goal,base:root.base,
            progress:ONE,swing:true,cadence:Fx::from_ratio(1,20),clearance:Fx::from_int(8),..Foot::default()};
        let mut bytes=blob::Blob::new();foot.save(&mut bytes);let mut copy=Foot::load(&mut blob::Scan::new(&bytes.v)).unwrap();
        let g=gait();let surface=Ground(&floor);
        let stance=Stance{grounded:true,root:&root,head:0,phase:0,lift_scale:ONE,linear:V3::ZERO,angular:0,cycles:Fx::from_ratio(1,20),gait:&g,floor:&floor};
        for _ in 0..12 {
            for f in [&mut foot,&mut copy] {
                let old_anchor=f.anchor;
                f.step_ready_traced(rig,&stance,false,false,true,ONE,&surface,profile,None);
                if f.planted() {f.assess_support(rig,&root,0,&surface,&floor,profile,g.lift,false,None);}
                if f.swing {assert_eq!(f.anchor,old_anchor,"retry cannot move the committed anchor");}
                let c=f.contact.unwrap();assert!(c.pos.y<Fx::from_int(40),"unclimbable roof contact {c:?}");
                if f.ready(){assert!(f.planted() && rig.step_sole_climbable(&root,c,&floor,profile));}
                proof_roundtrip(f);
            }
            assert_eq!(foot,copy);
        }
        assert!(
            foot.planted() && foot.ready(),
            "retracted goal clear of wall must settle into planted Ready contact instead of oscillating: {foot:?}",
        );
    }

    #[test]
    fn wall_toe_overlap_retracts_without_two_tick_progress_oscillation() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};
        struct Ground<'a>(&'a dyn Fn(Fx, Fx) -> Fx);
        impl Surface for Ground<'_> {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                let h = (self.0)(x, z);
                Sample {
                    height: h,
                    source: SupportRef { kind: 0, id: 0, content: h.raw() as u64, pose: 0 },
                    validity: Validity::Supported,
                }
            }
            fn validity(&self, _: SupportRef) -> Validity {
                Validity::Supported
            }
        }
        let body = voxel::unit::spider();
        let rigs = rigs_of(&body);
        let rig = rigs.iter().max_by_key(|r| r.ankle.x).unwrap();
        let profile = modding::walking_terrain::Tuning::from_ron(include_str!("../../../data/walking-terrain.ron"))
            .unwrap()
            .spider;
        let root = Frame::new(&body, V3::new(Fx::from_int(1150), Fx::from_int(16), Fx::from_int(1024)), 0, V3::UP);
        let head = rig.lane.head;
        let at = to_world(&root, rig.lane_target(rig.ankle));
        let corner = rig
            .sole
            .probes
            .iter()
            .map(|p| turned(*p, head))
            .max_by_key(|v| v.x.add(v.z))
            .unwrap();
        // Place a diagonal 44-high sheer wall so only the single outermost corner
        // probe crosses it: tilted Sole::contact pulls back below max_step
        // (step_climbable == true), while un-tilted flat_y hits y=60
        // (step_sole_climbable == false).
        let diag_edge = at.x.add(at.z).add(corner.x).add(corner.z).sub(Fx::from_ratio(1, 8));
        let floor = |x: Fx, z: Fx| if x.add(z) >= diag_edge { Fx::from_int(60) } else { Fx::from_int(16) };
        let toe_clip = rig.sole.contact(at, head, &floor);
        assert!(rig.step_climbable(&root, toe_clip, &floor, profile));
        assert!(!rig.step_sole_climbable(&root, toe_clip, &floor, profile));

        let from = rig.retracted_neutral(&root, head, &floor, profile);
        assert!(rig.step_sole_climbable(&root, from, &floor, profile));
        let mut foot = Foot {
            contact: Some(from),
            anchor: Some(from),
            from,
            goal: toe_clip,
            base: root.base,
            progress: ZERO,
            swing: true,
            cadence: Fx::from_ratio(1, 4),
            clearance: Fx::from_int(6),
            ..Foot::default()
        };
        let g = gait();
        let surface = Ground(&floor);
        let stance = Stance {
            grounded: true,
            root: &root,
            head: 0,
            phase: 0,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(1, 4),
            gait: &g,
            floor: &floor,
        };
        let mut resets = 0;
        let mut prev_q = ZERO;
        for _ in 0..8 {
            foot.step_ready_traced(rig, &stance, false, false, true, ONE, &surface, profile, None);
            if foot.planted() {
                foot.assess_support(rig, &root, 0, &surface, &floor, profile, g.lift, false, None);
            }
            if foot.swing && foot.progress < prev_q {
                resets += 1;
            }
            prev_q = foot.progress;
        }
        assert_eq!(resets, 0, "toe-overlapping goal must retract before touchdown without progress resets");
        assert!(foot.planted() && foot.ready(), "foot must land and become Ready: {foot:?}");
    }

    #[test]
    fn close_sheer_wall_beyond_two_fifths_lane_retracts_to_inner_corridor_and_plants() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};
        struct Ground<'a>(&'a dyn Fn(Fx, Fx) -> Fx);
        impl Surface for Ground<'_> {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                let h = (self.0)(x, z);
                Sample {
                    height: h,
                    source: SupportRef { kind: 0, id: 0, content: h.raw() as u64, pose: 0 },
                    validity: Validity::Supported,
                }
            }
            fn validity(&self, _: SupportRef) -> Validity {
                Validity::Supported
            }
        }
        let body = voxel::unit::spider();
        let rigs = rigs_of(&body);
        let rig = &rigs[0];
        let profile = modding::walking_terrain::Tuning::from_ron(include_str!("../../../data/walking-terrain.ron"))
            .unwrap()
            .spider;
        // Exact scene-16 oblique geometry (hull at x=1121.5, z=999.25, head=24461)
        // facing an 8-unit-thick 44-high sheer wall at x in [1200, 1208]:
        // neutral (x~1212.8) straddles the far edge of the wall, and 2/5 still
        // clips x=1200, while inner lane candidates (1/4, 0/1) clear x<1200.
        let root = Frame::new(&body, V3::new(Fx::from_ratio(11215, 10), Fx::from_int(16), Fx::from_ratio(99925, 100)), 24461, V3::UP);
        let floor = |x: Fx, _z: Fx| {
            if x >= Fx::from_int(1200) && x <= Fx::from_int(1208) {
                Fx::from_int(60)
            } else {
                Fx::from_int(16)
            }
        };
        let foot_head = 24461i32.wrapping_add(rig.lane.head);
        let neutral = rig.sole.contact(to_world(&root, rig.lane_target(rig.ankle)), foot_head, &floor);
        assert!(
            !rig.step_sole_climbable(&root, neutral, &floor, profile),
            "thin sheer wall straddled by neutral must fail step_sole_climbable: {neutral:?}",
        );
        let retracted = rig.retracted_neutral(&root, foot_head, &floor, profile);
        assert!(
            rig.step_sole_climbable(&root, retracted, &floor, profile),
            "inner lane retraction must land in front of x=1200 clear of wall: {retracted:?}",
        );
        assert!(retracted.pos.x < Fx::from_int(1200), "retracted ankle must stay on near side of wall: {retracted:?}");

        let mut foot = Foot {
            contact: Some(retracted),
            anchor: Some(retracted),
            from: retracted,
            goal: neutral,
            base: root.base,
            progress: ZERO,
            swing: true,
            cadence: Fx::from_ratio(1, 3),
            clearance: Fx::from_int(8),
            ..Foot::default()
        };
        let g = gait();
        let surface = Ground(&floor);
        let stance = Stance {
            grounded: true,
            root: &root,
            head: 24461,
            phase: 0,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(1, 3),
            gait: &g,
            floor: &floor,
        };
        for _ in 0..6 {
            foot.step_ready_traced(rig, &stance, false, false, true, ONE, &surface, profile, None);
            if foot.planted() {
                foot.assess_support(rig, &root, 24461, &surface, &floor, profile, g.lift, false, None);
            }
        }
        assert!(
            foot.planted() && foot.ready(),
            "rig 0 near thin sheer wall must retract to inner corridor and become Ready: {foot:?}",
        );
    }

    #[test]
    fn mid_swing_goal_refit_keeps_contact_continuous_without_teleport() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};
        struct FlatSurface<'a>(&'a dyn Fn(Fx, Fx) -> Fx);
        impl Surface for FlatSurface<'_> {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                let h = (self.0)(x, z);
                Sample {
                    height: h,
                    source: SupportRef { kind: 0, id: 0, content: h.raw() as u64, pose: 0 },
                    validity: Validity::Supported,
                }
            }
            fn validity(&self, _: SupportRef) -> Validity {
                Validity::Supported
            }
        }
        let body = voxel::unit::commander();
        let rigs = rigs_of(&body);
        let rig = &rigs[0];
        let floor = |x: Fx, _: Fx| if x >= Fx::from_int(26) { Fx::from_int(22) } else { Fx::from_int(16) };
        let profile = modding::walking_terrain::Tuning::from_ron(
            include_str!("../../../data/walking-terrain.ron"),
        )
        .unwrap()
        .biped;
        let g = gait();
        let root = hull(V3::new(ZERO, Fx::from_int(16), ZERO), 0);
        let from = rig.sole.contact(to_world(&root, rig.ankle), 0, &floor);
        // Initial goal sits on a reachable step edge so mid-swing refit retracts it
        // without exceeding leg reach.
        let far_goal = rig.sole.contact(V3::new(Fx::from_int(28), Fx::from_int(22), from.pos.z), 0, &floor);
        let mut foot = Foot {
            contact: Some(from),
            anchor: Some(from),
            from,
            goal: far_goal,
            base: root.base,
            progress: Fx::from_ratio(3, 5),
            swing: true,
            cadence: Fx::from_ratio(1, 40),
            clearance: Fx::from_int(8),
            ..Foot::default()
        };
        let prev = foot.swing_contact(&rig, foot.progress, &floor).0;
        foot.contact = Some(prev);
        let surface = FlatSurface(&floor);
        let stance = Stance {
            grounded: true,
            root: &root,
            head: 0,
            phase: 0,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(1, 40),
            gait: &g,
            floor: &floor,
        };
        let next = foot.step_ready_traced(rig, &stance, false, false, true, ONE, &surface, profile, None);
        let jump_xz = next.pos.x.sub(prev.pos.x).abs().max(next.pos.z.sub(prev.pos.z).abs());
        assert!(
            jump_xz <= Fx::from_int(4),
            "mid-swing refit teleported foot by {jump_xz:?} (prev={:?}, next={:?}, goal={:?})",
            prev.pos,
            next.pos,
            foot.goal.pos
        );
    }

    #[test]
    fn rim_alternative_steps_around_crater_lip_inside_leg_lane_and_earns_ready() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};

        struct CraterSurface {
            center_x: Fx,
            center_z: Fx,
            radius_sq: Fx,
            moving: std::cell::Cell<bool>,
        }
        impl CraterSurface {
            fn floor_at(&self, x: Fx, z: Fx) -> Fx {
                let dx = x.sub(self.center_x);
                let dz = z.sub(self.center_z);
                if dx.mul(dx).add(dz.mul(dz)) < self.radius_sq {
                    Fx::from_int(2)
                } else {
                    Fx::from_int(16)
                }
            }
        }
        impl Surface for CraterSurface {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                let dx = x.sub(self.center_x);
                let dz = z.sub(self.center_z);
                let in_hole = dx.mul(dx).add(dz.mul(dz)) < self.radius_sq;
                let h = if in_hole { Fx::from_int(2) } else { Fx::from_int(16) };
                let validity = if self.moving.get() {
                    Validity::Moving
                } else if in_hole {
                    Validity::Unsupported
                } else {
                    Validity::Supported
                };
                Sample {
                    height: h,
                    source: SupportRef {
                        kind: 0,
                        id: 1,
                        content: h.raw() as u64,
                        pose: 0,
                    },
                    validity,
                }
            }
            fn validity(&self, _source: SupportRef) -> Validity {
                if self.moving.get() {
                    Validity::Moving
                } else {
                    Validity::Supported
                }
            }
        }

        let body = voxel::unit::spider();
        let rigs = rigs_of(&body);
        let rig = &rigs[7];
        let profile = modding::walking_terrain::Tuning::from_ron(
            include_str!("../../../data/walking-terrain.ron"),
        )
        .unwrap()
        .spider;

        for up in [
            V3::UP,
            unit_or(V3::new(Fx::from_ratio(12, 100), ONE, Fx::from_ratio(-8, 100)), V3::UP),
        ] {
            let root = Frame::new(
                &body,
                V3::new(Fx::from_int(512), Fx::from_int(16), Fx::from_int(512)),
                0,
                up,
            );
            let foot_head = rig.lane.head;
            let nominal_world = to_world(&root, rig.lane_target(rig.ankle));
            let low_x = rig.sole.probes.iter().map(|p| p.x).min().unwrap_or(ZERO);
            let high_x = rig.sole.probes.iter().map(|p| p.x).max().unwrap_or(ZERO);
            let span = high_x.sub(low_x).max(ONE.div(root.scale));
            let short = rig.sole.width().max(ONE.div(root.scale)).mul(Fx::from_ratio(1, 3));
            let probe_r = rig
                .sole
                .probes
                .iter()
                .map(|p| p.x.mul(p.x).add(p.z.mul(p.z)).sqrt())
                .max()
                .unwrap_or(ONE);
            let hole_r = span
                .mul(Fx::from_ratio(2, 3))
                .max(short)
                .add(probe_r)
                .add(Fx::from_ratio(1, 2));
            let crater = CraterSurface {
                center_x: nominal_world.x,
                center_z: nominal_world.z,
                radius_sq: hole_r.mul(hole_r),
                moving: std::cell::Cell::new(false),
            };
            let floor = |x: Fx, z: Fx| crater.floor_at(x, z);
            let nominal = rig.sole.contact(nominal_world, foot_head, &floor);
            let safe_origin = rig.sole.contact(
                to_world(&root, rig.lane_target(V3::new(rig.ankle.x, rig.ankle.y, rig.hip.z))),
                foot_head,
                &floor,
            );
            let mut foot = Foot {
                contact: Some(safe_origin),
                anchor: Some(safe_origin),
                from: safe_origin,
                goal: nominal,
                base: root.base,
                progress: ZERO,
                swing: true,
                cadence: Fx::from_ratio(1, 20),
                clearance: Fx::from_int(8),
                ..Foot::default()
            };

            assert!(
                foot.ready_alternative_memo(rig, &root, 0, nominal, &crater, &floor, profile, None)
                    .is_none(),
                "crater lip fixture must exhaust tight ready_alternative_memo offsets"
            );
            let alt = foot
                .rim_alternative(rig, &root, 0, nominal, &crater, &floor, profile)
                .expect("rim_alternative must find solid in-lane ground beside crater");
            let alt_local = to_local(&root, alt.pos);
            assert!(
                rig.lane_target(alt_local).sub(alt_local).len_sq() <= MILLI.mul(MILLI),
                "rim_alternative violated leg lane (ReachLane): local={alt_local:?} lane={:?}",
                rig.lane
            );
            assert!(rig.contact_reachable(alt_local));
            assert!(rig.step_sole_climbable(&root, alt, &floor, profile));
            assert!(Foot::ready_at(rig, alt, &crater, profile));

            crater.moving.set(true);
            assert!(
                foot.rim_alternative(rig, &root, 0, nominal, &crater, &floor, profile)
                    .is_none(),
                "rim_alternative must never admit Moving fragments"
            );
            crater.moving.set(false);

            let g = Gait {
                stride: Fx::from_int(44),
                duty: Fx::from_ratio(3, 4),
                lift: Fx::from_int(10),
                offset: [0; 4],
            };
            let stance = Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: 0,
                lift_scale: ONE,
                linear: V3::ZERO,
                angular: 0,
                cycles: Fx::from_ratio(1, 20),
                gait: &g,
                floor: &floor,
            };
            let mut trace = AnchorTrace::default();
            for _ in 0..12 {
                let prev_anchor = foot.anchor;
                foot.step_ready_traced(
                    rig,
                    &stance,
                    false,
                    false,
                    true,
                    ONE,
                    &crater,
                    profile,
                    Some(&mut trace),
                );
                if foot.swing {
                    assert_eq!(foot.anchor, prev_anchor, "swing retargeting slid planted anchor");
                }
                if foot.planted() {
                    foot.assess_support(rig, &root, 0, &crater, &floor, profile, g.lift, false, None);
                    break;
                }
            }
            assert!(
                trace
                    .events()
                    .iter()
                    .any(|e| e.reason == AnchorReason::SupportAlternative),
                "swing over crater lip must record SupportAlternative"
            );
            assert!(
                foot.planted() && foot.ready(),
                "swing foot must settle Ready on solid crater rim: {foot:?}"
            );
            let planted_local = to_local(&root, foot.contact.unwrap().pos);
            assert!(
                rig.lane_target(planted_local).sub(planted_local).len_sq() <= MILLI.mul(MILLI),
                "landed crater-rim contact drifted outside leg lane"
            );
            proof_roundtrip(&foot);
        }
    }

    #[test]
    fn swing_state_and_swing_curve_match_executed_arc_and_boundary_invariants() {
        assert_eq!(Foot::swing_curve(Fx::from_int(-1)), (ZERO, ZERO));
        assert_eq!(Foot::swing_curve(ZERO), (ZERO, ZERO));
        assert_eq!(Foot::swing_curve(SWING_APEX).1, ONE);
        assert!(Foot::swing_curve(Fx::from_ratio(1, 5)).1 >= Fx::from_ratio(35, 100));
        assert!(Foot::swing_curve(Fx::from_ratio(2, 25)).0 < Fx::from_ratio(1, 50));
        assert!(ONE.sub(Foot::swing_curve(Fx::from_ratio(95, 100)).0) < Fx::from_ratio(1, 200));
        assert_eq!(Foot::swing_curve(ONE), (ONE, ZERO));
        assert_eq!(Foot::swing_curve(Fx::from_int(2)), (ONE, ZERO));

        let r = rig();
        let g = gait();
        let root = hull(V3::ZERO, 0);
        let mut foot = Foot::default();
        assert_eq!(foot.swing_state(), None);

        let standing = Stance {
            grounded: true,
            root: &root,
            head: 0,
            phase: 0,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: ZERO,
            gait: &g,
            floor: &flat,
        };
        let from = foot.step(&r, &standing);
        assert!(foot.planted());
        assert_eq!(foot.swing_state(), None);

        let walking = Stance {
            phase: angle::FULL * 4 / 5,
            linear: V3::new(Fx::from_ratio(1, 25), ZERO, ZERO),
            cycles: Fx::from_ratio(1, 10),
            ..standing
        };
        foot.step(&r, &walking);
        assert!(!foot.planted());
        let (state_from, state_goal, state_p, state_clr) =
            foot.swing_state().expect("airborne foot must expose swing_state");
        assert_eq!(state_from, from);
        assert_eq!(state_goal, foot.goal);
        assert_eq!(state_p, foot.progress);
        assert_eq!(state_clr, foot.clearance);

        let mut prev_ease = ZERO;
        let mut prev_bell = ZERO;
        for i in 0..=64 {
            let q = Fx::from_ratio(i, 64);
            let (ease, bell) = Foot::swing_curve(q);
            if i > 0 {
                assert!(ease > prev_ease && ease <= ONE);
            } else {
                assert_eq!(ease, ZERO);
            }
            assert!(bell >= ZERO && bell <= ONE);
            if q <= SWING_APEX {
                assert!(bell >= prev_bell);
            } else if i > 0 && Fx::from_ratio(i - 1, 64) >= SWING_APEX {
                assert!(bell <= prev_bell);
            }
            let expected = state_from
                .pos
                .add(state_goal.pos.sub(state_from.pos).scale(ease))
                .add(V3::new(ZERO, bell.mul(state_clr), ZERO));
            assert_eq!(foot.swing_position(q), expected);
            prev_ease = ease;
            prev_bell = bell;
        }

        for _ in 0..20 {
            foot.step(&r, &walking);
            if foot.planted() {
                break;
            }
        }
        assert!(foot.planted());
        assert_eq!(foot.swing_state(), None);
    }

    #[test]
    fn walker04_and_spider_land_ready_inside_lane_on_jagged_rocky_boulders_and_slag() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};

        struct ThreeBoulderSurface {
            boulders: [(Fx, Fx, Fx); 3],
            moving: std::cell::Cell<bool>,
        }
        impl ThreeBoulderSurface {
            fn cell(&self, x: Fx, z: Fx) -> (Fx, Validity) {
                if self.moving.get() {
                    return (Fx::from_int(14), Validity::Moving);
                }
                let radius = Fx::from_int(4);
                for &(bx, bz, bh) in &self.boulders {
                    if x.sub(bx).abs() <= radius && z.sub(bz).abs() <= radius {
                        return (bh, Validity::Supported);
                    }
                }
                (Fx::from_int(14), Validity::Unsupported)
            }
        }
        impl Surface for ThreeBoulderSurface {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                let (h, validity) = self.cell(x, z);
                Sample {
                    height: h,
                    source: SupportRef {
                        kind: 0,
                        id: 1,
                        content: h.raw() as u64,
                        pose: 0,
                    },
                    validity,
                }
            }
            fn validity(&self, _source: SupportRef) -> Validity {
                if self.moving.get() {
                    Validity::Moving
                } else {
                    Validity::Supported
                }
            }
        }

        struct RockyOutcropSurface;
        impl RockyOutcropSurface {
            fn floor_at(x: Fx, z: Fx) -> Fx {
                let ix = x.to_int_trunc();
                let iz = z.to_int_trunc();
                let gx = ix.div_euclid(20);
                let gz = iz.div_euclid(20);
                let lx = ix.rem_euclid(20);
                let lz = iz.rem_euclid(20);
                let hash = (gx as u32)
                    .wrapping_mul(73856093)
                    .wrapping_add((gz as u32).wrapping_mul(19349663));
                let cx = 6 + (hash % 8) as i32;
                let cz = 6 + ((hash >> 5) % 8) as i32;
                let dist = (lx - cx).abs().max((lz - cz).abs());
                let bump = match hash % 5 {
                    0 if dist <= 4 => {
                        if dist <= 1 {
                            4
                        } else if dist <= 3 {
                            2
                        } else {
                            1
                        }
                    }
                    1 if dist <= 3 => {
                        if dist <= 1 {
                            3
                        } else {
                            2
                        }
                    }
                    2 if dist <= 4 => {
                        if dist <= 2 {
                            2
                        } else {
                            1
                        }
                    }
                    3 if dist <= 2 => 1,
                    _ => 0,
                };
                Fx::from_int(16 + bump)
            }
        }
        impl Surface for RockyOutcropSurface {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                let h = Self::floor_at(x, z);
                Sample {
                    height: h,
                    source: SupportRef {
                        kind: 0,
                        id: 2,
                        content: h.raw() as u64,
                        pose: 0,
                    },
                    validity: Validity::Supported,
                }
            }
            fn validity(&self, _source: SupportRef) -> Validity {
                Validity::Supported
            }
        }

        let tuning = modding::walking_terrain::Tuning::from_ron(
            include_str!("../../../data/walking-terrain.ron"),
        )
        .unwrap();
        let biped_profile = tuning.biped;
        let spider_profile = tuning.spider;

        // 1. Walker04 (mm == 500) Pass 2 3-point upper supporting plane on 3 uneven boulders,
        // including fit_walker_landing_side preservation of in-lane 3-point normal.
        let w04 = voxel::unit::walker04();
        assert_eq!(w04.mm, 500);
        let w04_rigs = rigs_of(&w04);
        assert_eq!(w04_rigs.len(), 2);
        let rig0 = &w04_rigs[0];
        let root0 = Frame::new(
            &w04,
            V3::new(Fx::from_int(512), Fx::from_int(16), Fx::from_int(512)),
            0,
            V3::UP,
        );
        let in_lane_local = V3::new(rig0.ankle.x, rig0.ankle.y, rig0.lane.max[1]);
        let at0 = to_world(&root0, in_lane_local);
        let probes0 = rig0.sole.probes();
        assert_eq!(probes0.len(), 9);
        let b0 = at0.add(probes0[0]);
        let b2 = at0.add(probes0[2]);
        let b7 = at0.add(probes0[7]);
        let three_boulders = ThreeBoulderSurface {
            boulders: [
                (b0.x, b0.z, Fx::from_int(19)),
                (b2.x, b2.z, Fx::from_int(20)),
                (b7.x, b7.z, Fx::from_int(18)),
            ],
            moving: std::cell::Cell::new(false),
        };
        let boulder_floor = |x: Fx, z: Fx| three_boulders.cell(x, z).0;
        let out_of_lane_world = to_world(
            &root0,
            V3::new(rig0.ankle.x, rig0.ankle.y, rig0.lane.max[1].add(Fx::from_int(10))),
        );
        let bad_goal = rig0.sole.contact(out_of_lane_world, 0, &boulder_floor);
        let origin0 = Contact {
            pos: V3::new(at0.x.sub(Fx::from_int(20)), at0.y, at0.z),
            head: 0,
            normal: V3::UP,
        };
        let mut foot0 = Foot {
            contact: Some(origin0),
            anchor: Some(origin0),
            from: origin0,
            goal: bad_goal,
            base: root0.base,
            progress: ZERO,
            swing: true,
            cadence: Fx::from_ratio(1, 10),
            clearance: Fx::from_int(12),
            ..Foot::default()
        };
        assert!(
            foot0
                .ready_alternative_memo(rig0, &root0, 0, bad_goal, &three_boulders, &boulder_floor, biped_profile, None)
                .is_none(),
            "out-of-lane 3-boulder fixture must require rim_alternative Pass 2"
        );
        let plane_alt = foot0
            .rim_alternative(rig0, &root0, 0, bad_goal, &three_boulders, &boulder_floor, biped_profile)
            .expect("rim_alternative Pass 2 must fit a 3-point upper supporting plane");
        assert_ne!(plane_alt.normal, V3::UP, "3 uneven boulders require tilted 3-point plane");
        assert!(plane_alt.normal.y >= Fx::from_ratio(biped_profile.min_up_pct, 100));
        assert!(Foot::ready_at(rig0, plane_alt, &three_boulders, biped_profile));
        let plane_local = to_local(&root0, plane_alt.pos);
        assert!(rig0.lane_target(plane_local).sub(plane_local).len_sq() <= MILLI.mul(MILLI));
        assert!(rig0.contact_reachable(plane_local));

        three_boulders.moving.set(true);
        assert!(
            foot0
                .rim_alternative(rig0, &root0, 0, bad_goal, &three_boulders, &boulder_floor, biped_profile)
                .is_none(),
            "Pass 2 must never admit Moving boulders"
        );
        three_boulders.moving.set(false);

        let w04_gait = Gait {
            stride: Fx::from_int(40),
            duty: Fx::from_ratio(3, 5),
            lift: Fx::from_int(12),
            offset: [0; 4],
        };
        let stance0 = Stance {
            grounded: true,
            root: &root0,
            head: 0,
            phase: 0,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(1, 10),
            gait: &w04_gait,
            floor: &boulder_floor,
        };
        let spread = Fx::from_ratio(6, 5);
        for _ in 0..10 {
            let prev_anchor = foot0.anchor;
            foot0.fit_walker_landing_side(rig0, &stance0, spread, false, None);
            foot0.step_ready_traced(rig0, &stance0, false, false, true, ONE, &three_boulders, biped_profile, None);
            foot0.fit_walker_landing_side(rig0, &stance0, spread, false, None);
            if foot0.swing {
                assert_eq!(foot0.anchor, prev_anchor, "locked anchor moved during Walker04 swing");
            }
            if foot0.planted() {
                foot0.assess_support(rig0, &root0, 0, &three_boulders, &boulder_floor, biped_profile, w04_gait.lift, false, None);
                break;
            }
        }
        assert!(
            foot0.planted() && foot0.ready(),
            "Walker04 must land Ready on 3-boulder supporting plane without keep_walker_side clobber: {foot0:?}"
        );
        let landed0_local = to_local(&root0, foot0.contact.unwrap().pos);
        assert!(rig0.lane_target(landed0_local).sub(landed0_local).len_sq() <= MILLI.mul(MILLI));
        proof_roundtrip(&foot0);

        // 2. Walker04 and Spider across authentic jagged 1..4-voxel RockyBoulders outcrop grid.
        let rocky = RockyOutcropSurface;
        let rocky_floor = |x: Fx, z: Fx| RockyOutcropSurface::floor_at(x, z);
        for &(bx, bz, head) in &[
            (296 + 128, 265 + 128, 0),
            (265 + 128, 240 + 128, angle::FULL / 16),
            (340 + 128, 252 + 128, -angle::FULL / 20),
        ] {
            let root = Frame::new(
                &w04,
                V3::new(Fx::from_int(bx), Fx::from_int(16), Fx::from_int(bz)),
                head,
                V3::UP,
            );
            for rig in &w04_rigs {
                let foot_head = head.wrapping_add(rig.lane.head);
                let nominal = rig.sole.contact(to_world(&root, rig.lane_target(rig.ankle)), foot_head, &rocky_floor);
                let from = Contact {
                    pos: nominal.pos.sub(V3::new(Fx::from_int(15), ZERO, ZERO)),
                    ..nominal
                };
                let mut foot = Foot {
                    contact: Some(from),
                    anchor: Some(from),
                    from,
                    goal: nominal,
                    base: root.base,
                    progress: ZERO,
                    swing: true,
                    cadence: Fx::from_ratio(1, 8),
                    clearance: Fx::from_int(12),
                    ..Foot::default()
                };
                let stance = Stance {
                    grounded: true,
                    root: &root,
                    head,
                    phase: 0,
                    lift_scale: ONE,
                    linear: V3::ZERO,
                    angular: 0,
                    cycles: Fx::from_ratio(1, 8),
                    gait: &w04_gait,
                    floor: &rocky_floor,
                };
                for _ in 0..10 {
                    let prev_anchor = foot.anchor;
                    foot.fit_walker_landing_side(rig, &stance, spread, false, None);
                    foot.step_ready_traced(rig, &stance, false, false, true, ONE, &rocky, biped_profile, None);
                    foot.fit_walker_landing_side(rig, &stance, spread, false, None);
                    if foot.swing {
                        assert_eq!(foot.anchor, prev_anchor);
                    }
                    if foot.planted() {
                        foot.assess_support(rig, &root, head, &rocky, &rocky_floor, biped_profile, w04_gait.lift, false, None);
                        break;
                    }
                }
                assert!(
                    foot.planted() && foot.ready(),
                    "Walker04 failed to land Ready on RockyBoulders at ({bx},{bz}) head={head}: {foot:?}"
                );
                let local = to_local(&root, foot.contact.unwrap().pos);
                assert!(rig.lane_target(local).sub(local).len_sq() <= MILLI.mul(MILLI));
                assert!(rig.contact_reachable(local));
                proof_roundtrip(&foot);
            }
        }

        let spider = voxel::unit::spider();
        let spider_rigs = rigs_of(&spider);
        let spider_gait = Gait {
            stride: Fx::from_int(44),
            duty: Fx::from_ratio(3, 4),
            lift: Fx::from_int(10),
            offset: [0; 4],
        };
        for &(bx, bz, head) in &[
            (308 + 128, 247 + 128, 0),
            (263 + 128, 210 + 128, angle::FULL / 14),
        ] {
            let root = Frame::new(
                &spider,
                V3::new(Fx::from_int(bx), Fx::from_int(16), Fx::from_int(bz)),
                head,
                V3::UP,
            );
            for &leg_idx in &[0usize, 2, 5, 7] {
                let rig = &spider_rigs[leg_idx];
                let foot_head = head.wrapping_add(rig.lane.head);
                let nominal = rig.sole.contact(to_world(&root, rig.lane_target(rig.ankle)), foot_head, &rocky_floor);
                let from = Contact {
                    pos: nominal.pos.sub(V3::new(Fx::from_int(8), ZERO, ZERO)),
                    ..nominal
                };
                let mut foot = Foot {
                    contact: Some(from),
                    anchor: Some(from),
                    from,
                    goal: nominal,
                    base: root.base,
                    progress: ZERO,
                    swing: true,
                    cadence: Fx::from_ratio(1, 10),
                    clearance: Fx::from_int(10),
                    ..Foot::default()
                };
                let stance = Stance {
                    grounded: true,
                    root: &root,
                    head,
                    phase: 0,
                    lift_scale: ONE,
                    linear: V3::ZERO,
                    angular: 0,
                    cycles: Fx::from_ratio(1, 10),
                    gait: &spider_gait,
                    floor: &rocky_floor,
                };
                for _ in 0..10 {
                    let prev_anchor = foot.anchor;
                    foot.step_ready_traced(rig, &stance, false, false, true, ONE, &rocky, spider_profile, None);
                    if foot.swing {
                        assert_eq!(foot.anchor, prev_anchor);
                    }
                    if foot.planted() {
                        foot.assess_support(rig, &root, head, &rocky, &rocky_floor, spider_profile, spider_gait.lift, false, None);
                        break;
                    }
                }
                assert!(
                    foot.planted() && foot.ready(),
                    "Spider leg {leg_idx} failed to land Ready on RockyBoulders at ({bx},{bz}): {foot:?}"
                );
                let local = to_local(&root, foot.contact.unwrap().pos);
                assert!(rig.lane_target(local).sub(local).len_sq() <= MILLI.mul(MILLI));
                assert!(rig.contact_reachable(local));
                proof_roundtrip(&foot);
            }
        }
    }

    #[test]
    fn soft_ik_world_rim_memo_and_early_touchdown_invariants() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        // 1. Soft-IK preserves exact reachable ankle (`< 0.001` < `0.04`) while damping near-lock knee jump.
        for body in [
            voxel::unit::spider(),
            voxel::unit::strider(),
            voxel::unit::walker04(),
            voxel::unit::commander(),
        ] {
            for rig in rigs_of(&body) {
                let max_len = rig.l1.add(rig.l2);
                let dir = unit_or(rig.ankle.sub(rig.hip), V3::new(ZERO, ONE.neg(), ZERO));
                for permille in [600, 800, 920, 960, 985, 999] {
                    let target = rig.hip.add(dir.scale(max_len.mul(Fx::from_ratio(permille, 1000))));
                    assert!(rig.contact_reachable(target));
                    let pose = rig.solve_contact(target);
                    assert_eq!(pose.ankle, rig.contact_ankle(target));
                    let err = pose.ankle.sub(target).len_sq().sqrt();
                    assert!(
                        err <= MILLI && err <= Fx::from_ratio(1, 25),
                        "Soft-IK ankle error exceeded bound at {permille}: {err:?}"
                    );
                }
                let p95 = rig.solve_contact(rig.hip.add(dir.scale(max_len.mul(Fx::from_ratio(950, 1000)))));
                let p999 = rig.solve_contact(rig.hip.add(dir.scale(max_len.mul(Fx::from_ratio(999, 1000)))));
                let knee_ang = |p: LegPose| -> f64 {
                    let u1 = p.knee.sub(rig.hip);
                    let u2 = p.ankle.sub(p.knee);
                    let c = u1.dot(u2).to_f64_lossy()
                        / (u1.len_sq().to_f64_lossy().sqrt() * u2.len_sq().to_f64_lossy().sqrt()).max(1e-9);
                    c.clamp(-1.0, 1.0).acos().to_degrees()
                };
                assert!(
                    (knee_ang(p999) - knee_ang(p95)).abs() < 14.5,
                    "Soft-IK knee jump 95%->99.9% stayed too sharp: {} -> {}",
                    knee_ang(p95),
                    knee_ang(p999)
                );
            }
        }

        // 2. World-keyed O(1) RimTable + RimProbeTable share raycasts across shifted forecast frames.
        struct ShelfRimSurface<'a> {
            floor_reads: &'a AtomicUsize,
            sample_reads: &'a AtomicUsize,
            armed: &'a AtomicBool,
            hole_x: Fx,
            hole_z: Fx,
            hole_r_sq: Fx,
        }
        impl ShelfRimSurface<'_> {
            fn floor_y(&self, x: Fx, z: Fx) -> Fx {
                if self.armed.load(Ordering::Relaxed) {
                    self.floor_reads.fetch_add(1, Ordering::Relaxed);
                }
                let dx = x.sub(self.hole_x);
                let dz = z.sub(self.hole_z);
                if dx.mul(dx).add(dz.mul(dz)) < self.hole_r_sq {
                    Fx::from_int(2)
                } else {
                    Fx::from_int(16)
                }
            }
        }
        impl Surface for ShelfRimSurface<'_> {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                if self.armed.load(Ordering::Relaxed) {
                    self.sample_reads.fetch_add(1, Ordering::Relaxed);
                }
                let dx = x.sub(self.hole_x);
                let dz = z.sub(self.hole_z);
                let in_hole = dx.mul(dx).add(dz.mul(dz)) < self.hole_r_sq;
                let h = if in_hole { Fx::from_int(2) } else { Fx::from_int(16) };
                Sample {
                    height: h,
                    source: SupportRef {
                        kind: 0,
                        id: 3,
                        content: h.raw() as u64,
                        pose: 0,
                    },
                    validity: if in_hole {
                        Validity::Unsupported
                    } else {
                        Validity::Supported
                    },
                }
            }
            fn validity(&self, _source: SupportRef) -> Validity {
                Validity::Supported
            }
        }

        let strider = voxel::unit::strider();
        let s_rigs = rigs_of(&strider);
        let s_rig = &s_rigs[0];
        let multiped_profile = modding::walking_terrain::Tuning::from_ron(
            include_str!("../../../data/walking-terrain.ron"),
        )
        .unwrap()
        .multiped;
        let root_a = Frame::new(
            &strider,
            V3::new(Fx::from_int(256), Fx::from_int(16), Fx::from_int(256)),
            0,
            V3::UP,
        );
        let nom_w = to_world(&root_a, s_rig.lane_target(s_rig.ankle));
        let floor_reads = AtomicUsize::new(0);
        let sample_reads = AtomicUsize::new(0);
        let armed = AtomicBool::new(false);
        let rim_surf = ShelfRimSurface {
            floor_reads: &floor_reads,
            sample_reads: &sample_reads,
            armed: &armed,
            hole_x: nom_w.x,
            hole_z: nom_w.z,
            hole_r_sq: Fx::from_int(9),
        };
        let rim_floor = |x: Fx, z: Fx| rim_surf.floor_y(x, z);
        let nom_c = s_rig.sole.contact(nom_w, s_rig.lane.head, &rim_floor);
        let mut s_foot = Foot {
            from: Contact {
                pos: nom_c.pos.sub(V3::new(Fx::from_int(4), ZERO, ZERO)),
                ..nom_c
            },
            goal: nom_c,
            progress: Fx::from_ratio(1, 5),
            swing: true,
            ..Foot::default()
        };
        let memo = AlternativeMemo::default();
        let first = s_foot
            .rim_alternative_memo(s_rig, &root_a, 0, nom_c, &rim_surf, &rim_floor, multiped_profile, Some(&memo))
            .expect("first rim lookup must find Ready foothold");
        // Advance progress and shift landing root slightly as in braking_support_window:
        s_foot.progress = Fx::from_ratio(3, 5);
        let root_b = Frame::new(
            &strider,
            V3::new(Fx::from_ratio(2561, 10), Fx::from_int(16), Fx::from_ratio(25605, 100)),
            0,
            V3::UP,
        );
        floor_reads.store(0, Ordering::Relaxed);
        sample_reads.store(0, Ordering::Relaxed);
        armed.store(true, Ordering::Relaxed);
        let second = s_foot
            .rim_alternative_memo(s_rig, &root_b, 0, nom_c, &rim_surf, &rim_floor, multiped_profile, Some(&memo))
            .expect("cached rim lookup must hit across progress and sub-quarter-unit root shift");
        armed.store(false, Ordering::Relaxed);
        assert_eq!(second, first);
        assert_eq!(sample_reads.load(Ordering::Relaxed), 0, "RimTable hit must not re-sample surface");

        // 3. Event-based early touchdown (`q >= 0.68`) latches onto an elevated climbable Ready shelf.
        struct ElevatedShelf;
        impl ElevatedShelf {
            fn h(x: Fx) -> Fx {
                if x >= Fx::from_int(265) {
                    Fx::from_int(19)
                } else {
                    Fx::from_int(16)
                }
            }
        }
        impl Surface for ElevatedShelf {
            fn sample(&self, x: Fx, _y: Fx, _z: Fx) -> Sample {
                let h = Self::h(x);
                Sample {
                    height: h,
                    source: SupportRef {
                        kind: 0,
                        id: 4,
                        content: h.raw() as u64,
                        pose: 0,
                    },
                    validity: Validity::Supported,
                }
            }
            fn validity(&self, _source: SupportRef) -> Validity {
                Validity::Supported
            }
        }
        let shelf = ElevatedShelf;
        let shelf_floor = |x: Fx, _z: Fx| ElevatedShelf::h(x);
        let root_shelf = Frame::new(
            &strider,
            V3::new(Fx::from_int(280), Fx::from_int(19), Fx::from_int(256)),
            0,
            V3::UP,
        );
        let goal_shelf = s_rig.sole.contact(
            to_world(&root_shelf, s_rig.lane_target(s_rig.ankle)),
            s_rig.lane.head,
            &shelf_floor,
        );
        let from_low = Contact {
            pos: V3::new(goal_shelf.pos.x.sub(Fx::from_int(6)), Fx::from_int(20), goal_shelf.pos.z),
            ..goal_shelf
        };
        let prev_air = Contact {
            pos: V3::new(goal_shelf.pos.x.sub(ONE), Fx::from_int(24), goal_shelf.pos.z),
            ..goal_shelf
        };
        let mut early_foot = Foot {
            contact: Some(prev_air),
            anchor: Some(from_low),
            from: from_low,
            goal: goal_shelf,
            base: root_shelf.base,
            progress: Fx::from_ratio(82, 100),
            swing: true,
            cadence: Fx::from_ratio(1, 20),
            clearance: Fx::from_int(2),
            ..Foot::default()
        };
        let s_gait = Gait {
            stride: Fx::from_int(16),
            duty: Fx::from_ratio(3, 5),
            lift: Fx::from_int(2),
            offset: [0; 4],
        };
        let s_stance = Stance {
            grounded: true,
            root: &root_shelf,
            head: 0,
            phase: 0,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(1, 25),
            gait: &s_gait,
            floor: &shelf_floor,
        };
        early_foot.step_ready_traced(s_rig, &s_stance, false, false, true, ONE, &shelf, multiped_profile, None);
        assert!(
            early_foot.planted(),
            "descending swing foot meeting elevated climbable shelf at q>=0.68 must touch down early: foot={early_foot:?} goal_shelf={goal_shelf:?}"
        );
        early_foot.assess_support(s_rig, &root_shelf, 0, &shelf, &shelf_floor, multiped_profile, s_gait.lift, false, None);
        assert!(early_foot.ready());
        proof_roundtrip(&early_foot);
    }

    #[test]
    fn cliff_ledge_inward_foothold_tuck_keeps_causeway_and_stair_soles_on_deck() {
        use nav::vehicle::support::{Sample, SupportRef, Surface, Validity};

        struct CausewaySurface;
        impl CausewaySurface {
            fn floor_y(_x: Fx, z: Fx) -> Fx {
                let zi = z.to_int_trunc();
                if (132..188).contains(&zi) {
                    Fx::from_int(24)
                } else {
                    Fx::from_int(16)
                }
            }
        }
        impl Surface for CausewaySurface {
            fn sample(&self, x: Fx, _y: Fx, z: Fx) -> Sample {
                let h = Self::floor_y(x, z);
                Sample {
                    height: h,
                    source: SupportRef {
                        kind: 0,
                        id: 11,
                        content: h.raw() as u64,
                        pose: 0,
                    },
                    validity: Validity::Supported,
                }
            }
            fn validity(&self, _source: SupportRef) -> Validity {
                Validity::Supported
            }
        }

        let tuning = modding::walking_terrain::Tuning::from_ron(
            include_str!("../../../data/walking-terrain.ron"),
        )
        .unwrap();
        let spider = voxel::unit::spider();
        let spider_rigs = rigs_of(&spider);
        let spider_profile = tuning.spider;
        let causeway = CausewaySurface;
        let floor = |x: Fx, z: Fx| CausewaySurface::floor_y(x, z);
        let root = Frame::new(
            &spider,
            V3::new(Fx::from_int(480), Fx::from_int(24), Fx::from_int(160)),
            0,
            V3::UP,
        );
        let spider_gait = Gait {
            stride: Fx::from_int(44),
            duty: Fx::from_ratio(3, 4),
            lift: Fx::from_int(10),
            offset: [0; 4],
        };

        for (leg_idx, rig) in spider_rigs.iter().enumerate() {
            let foot_head = rig.lane.head;
            let start_local = rig.lane_target(V3::new(
                rig.ankle.x,
                rig.ankle.y,
                rig.ankle.z.mul(Fx::from_ratio(11, 50)),
            ));
            let from = rig.sole.contact(to_world(&root, start_local), foot_head, &floor);
            let mut foot = Foot {
                contact: Some(from),
                anchor: Some(from),
                from,
                goal: from,
                base: root.base,
                ..Foot::default()
            };
            let stance = Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: (angle::FULL * 4 / 5).wrapping_add(rig.phase_shift),
                lift_scale: ONE,
                linear: V3::new(Fx::from_int(1), ZERO, ZERO),
                angular: 0,
                cycles: Fx::from_ratio(1, 16),
                gait: &spider_gait,
                floor: &floor,
            };
            foot.step_ready_traced(rig, &stance, true, false, true, ONE, &causeway, spider_profile, None);
            assert!(foot.swing, "leg {leg_idx} must start swing");
            let (g_min, g_max) = rig.sole.probe_floor_bounds(foot.goal.pos, foot.goal.head, &floor);
            assert_eq!(
                (g_min, g_max),
                (Fx::from_int(24), Fx::from_int(24)),
                "Spider leg {leg_idx} goal overhung causeway cliff instead of tucking onto deck: goal={:?}",
                foot.goal
            );
            let (landing, _) = foot.landing_forecast(
                rig,
                &root,
                stance.linear,
                stance.angular,
                stance.cycles,
                &spider_gait,
            );
            let goal_local = to_local(&landing, foot.goal.pos);
            assert!(rig.lane_target(goal_local).sub(goal_local).len_sq() <= MILLI.mul(MILLI));
            assert!(rig.contact_reachable(goal_local));
            assert!(Foot::ready_at(rig, foot.goal, &causeway, spider_profile));
            proof_roundtrip(&foot);
        }
    }

    #[test]
    fn ledge_safe_swing_arc_stays_above_upper_deck_across_mid_cruise_with_c1_endpoints() {
        let strider = voxel::unit::strider();
        let rig = &rigs_of(&strider)[0];
        let floor_up = |x: Fx, _z: Fx| {
            if x >= Fx::from_int(104) {
                Fx::from_int(24)
            } else {
                Fx::from_int(16)
            }
        };
        let from_low = rig.sole.contact(V3::new(Fx::from_int(98), ZERO, ZERO), 0, &floor_up);
        let to_high = rig.sole.contact(V3::new(Fx::from_int(112), ZERO, ZERO), 0, &floor_up);
        assert!(to_high.pos.y.sub(from_low.pos.y).abs() > Fx::from_int(2));
        let lift = Fx::from_int(4);

        for (from, goal) in [(from_low, to_high), (to_high, from_low)] {
            let clr = rig.sole.clearance(from, goal, lift, &floor_up);
            let foot = Foot {
                contact: Some(from),
                anchor: Some(from),
                from,
                goal,
                swing: true,
                clearance: clr,
                cadence: Fx::from_ratio(1, 20),
                ..Foot::default()
            };
            assert_eq!(foot.swing_position(ZERO), from.pos, "exact start endpoint");
            assert_eq!(foot.swing_position(ONE), goal.pos, "exact target endpoint");

            let eps = Fx::from_ratio(1, 500);
            let dy_start = foot.swing_position(eps).y.sub(from.pos.y).abs();
            let dy_mid_step = foot
                .swing_position(Fx::from_ratio(1, 10).add(eps))
                .y
                .sub(foot.swing_position(Fx::from_ratio(1, 10)).y)
                .abs();
            assert!(dy_start < dy_mid_step, "C1 zero vertical slope at liftoff");
            let dy_end = goal.pos.y.sub(foot.swing_position(ONE.sub(eps)).y).abs();
            let dy_desc = foot
                .swing_position(Fx::from_ratio(9, 10).add(eps))
                .y
                .sub(foot.swing_position(Fx::from_ratio(9, 10)).y)
                .abs();
            assert!(dy_end < dy_desc, "C1 zero vertical slope at touchdown");

            let high_y = from.pos.y.max(goal.pos.y);
            for pct in 22..=78 {
                let q = Fx::from_ratio(pct, 100);
                let p = foot.swing_position(q);
                assert!(
                    p.y > high_y,
                    "swing arc dipped to {:?} <= upper deck {:?} at q={pct}% (from={:?}, goal={:?})",
                    p.y,
                    high_y,
                    from.pos,
                    goal.pos
                );
            }
        }
    }

    struct FlatTestWorld;
    impl voxel::Generator for FlatTestWorld {
        fn material(&self, _: u32, y: u32, _: u32) -> u16 {
            u16::from(y < 16)
        }
        fn batches_columns(&self) -> bool {
            true
        }
        fn uniform_box(&self, min: [u32; 3], max: [u32; 3]) -> Option<u16> {
            if max[1] <= 16 {
                Some(1)
            } else if min[1] >= 16 {
                Some(0)
            } else {
                None
            }
        }
        fn column(&self, _: u32, _: u32, y0: u32, out: &mut [u16]) {
            out.fill(0);
            let end = (16u32.saturating_sub(y0) as usize).min(out.len());
            out[..end].fill(1);
        }
    }

    #[test]
    fn biped_metronome_is_phase_driven_symmetric_and_double_supported() {
        use crate::blast::motion::Motion;
        use modding::range::RangeUnitKind;

        let world = voxel::World::new(2048, 256, 2048, 65536, Box::new(FlatTestWorld));
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();

        for (kind, body, min_swing, min_ds) in [
            (RangeUnitKind::Commander, voxel::unit::commander(), 8u32, 2u32),
            (RangeUnitKind::Walker04, voxel::unit::walker04(), 10u32, 3u32),
        ] {
            let mut m = Motion::new([512, 16, 1024], kind, &body);
            m.trace_anchors(true);
            m.enabled = true;
            m.pilot = Some([1, 0]);

            let mut cur_swing = [0u32; 2];
            let mut from_planted = [false; 2];
            let mut cur_stance = [0u32; 2];
            let mut from_swing = [false; 2];
            let mut swings = Vec::new();
            let mut stances = [Vec::new(), Vec::new()];
            let mut prev_planted = [true; 2];
            let mut ds_state: Option<(bool, u32)> = None;
            let mut ds_counts = Vec::new();
            let mut lift_phase = 0u32;
            let mut lift_urgent = 0u32;

            for tick in 0..520u32 {
                m.clear_anchor_trace();
                m.step(
                    &world,
                    &body,
                    true,
                    true,
                    crate::mobility::Mobility::intact(true),
                    &[],
                    tick,
                    98,
                    &rubble,
                    &changed,
                );
                if let Some(tr) = m.anchor_trace() {
                    if tick >= 90 {
                        lift_phase += tr.lift_phase_count;
                        lift_urgent += tr.lift_urgent_count;
                    }
                }
                let p = [m.feet[0].planted(), m.feet[1].planted()];
                assert!(
                    p[0] || p[1],
                    "{kind:?} lost both feet on flat metronome at tick {tick}"
                );
                if tick >= 90 {
                    for i in 0..2 {
                        if !p[i] {
                            if prev_planted[i] {
                                if from_swing[i] && cur_stance[i] > 0 {
                                    stances[i].push(cur_stance[i]);
                                }
                                cur_stance[i] = 0;
                                from_swing[i] = false;
                                cur_swing[i] = 1;
                                from_planted[i] = true;
                            } else {
                                cur_swing[i] += 1;
                            }
                        } else if !prev_planted[i] {
                            if from_planted[i] && cur_swing[i] > 0 {
                                swings.push(cur_swing[i]);
                            }
                            cur_swing[i] = 0;
                            from_planted[i] = false;
                            cur_stance[i] = 1;
                            from_swing[i] = true;
                        } else {
                            cur_stance[i] += 1;
                        }
                    }
                    ds_state = match (ds_state, p[0], p[1]) {
                        (None, false, true) | (None, true, false) => Some((false, 0)),
                        (None, _, _) => None,
                        (Some((false, _)), true, true) => Some((true, 1)),
                        (Some((false, _)), p0, p1) if p0 != prev_planted[0] && p1 != prev_planted[1] => {
                            ds_counts.push(0);
                            Some((false, 0))
                        }
                        (Some((false, _)), _, _) => Some((false, 0)),
                        (Some((true, c)), true, true) => Some((true, c + 1)),
                        (Some((true, c)), _, _) => {
                            ds_counts.push(c);
                            Some((false, 0))
                        }
                    };
                }
                prev_planted = p;
            }

            assert!(!swings.is_empty(), "{kind:?} completed no swings");
            for &sw in &swings {
                assert!(
                    sw >= min_swing,
                    "{kind:?} swing duration {sw} < min_swing_ticks {min_swing}: {swings:?}"
                );
            }
            for leg_st in &stances {
                assert!(!leg_st.is_empty(), "{kind:?} completed no stances");
                for &st in leg_st {
                    assert!(st > 2, "{kind:?} short stance {st} ticks: {stances:?}");
                }
            }
            assert!(!ds_counts.is_empty(), "{kind:?} had no double-support handoffs");
            for &ds in &ds_counts {
                assert!(
                    ds >= min_ds,
                    "{kind:?} double-support handoff {ds} < min_ds {min_ds}: {ds_counts:?}"
                );
            }
            let m0 = stances[0].iter().sum::<u32>() as f64 / stances[0].len() as f64;
            let m1 = stances[1].iter().sum::<u32>() as f64 / stances[1].len() as f64;
            let asym = ((m0 - m1).abs() / (0.5 * (m0 + m1))) * 100.0;
            assert!(asym <= 10.0, "{kind:?} stance asymmetry {asym:.2}% > 10%");
            let total_lifts = lift_phase + lift_urgent;
            assert!(total_lifts > 0);
            let urgent_pct = (lift_urgent as f64 / total_lifts as f64) * 100.0;
            assert!(
                urgent_pct <= 10.0,
                "{kind:?} urgent lift share {urgent_pct:.2}% > 10% (phase={lift_phase}, urgent={lift_urgent})"
            );
        }
    }

    #[test]
    fn lane_edge_rounding_never_triggers_urgent_lift() {
        let cmd = voxel::unit::commander();
        let mut rigs = rigs_of(&cmd);
        for r in &mut rigs {
            r.min_swing_ticks = 8;
            r.max_swing_ticks = 20;
            let side = r.ankle.z.abs();
            if r.ankle.z < ZERO {
                r.lane.max[1] = side.neg();
            } else {
                r.lane.min[1] = side;
            }
        }
        let g = Gait {
            stride: Fx::from_ratio(320, 10),
            duty: Fx::from_ratio(62, 100),
            lift: Fx::from_ratio(65, 10),
            offset: [0, angle::HALF, 0, angle::HALF],
        };
        let floor_16 = |_: Fx, _: Fx| Fx::from_int(16);
        for head in (0..32).map(|k| k * (angle::FULL / 32) + 17) {
            let root = Frame::new(
                &cmd,
                V3::new(Fx::from_int(256), Fx::from_ratio(104, 10), Fx::from_int(256)),
                head,
                V3::UP,
            );
            for rig in &rigs {
                let mut foot = Foot::default();
                let s0 = Stance {
                    grounded: true,
                    root: &root,
                    head,
                    phase: 0,
                    lift_scale: ONE,
                    linear: V3::ZERO,
                    angular: 0,
                    cycles: ZERO,
                    gait: &g,
                    floor: &floor_16,
                };
                foot.step_supported(rig, &s0, false, false, true);
                foot.keep_walker_side_traced(rig, &root, head, ONE, &floor_16, false, true, None);
                // Perturb root by sub-millimetre ULPs and advance gently along heading.
                let nudged_base = V3::new(
                    root.base.x.add(Fx(7)),
                    root.base.y,
                    root.base.z.sub(Fx(11)),
                );
                let nudged_root = Frame::new(&cmd, nudged_base, head, V3::UP);
                let lin = nudged_root.x.scale(Fx::from_ratio(5, 4));
                let s_walk = Stance {
                    grounded: true,
                    root: &nudged_root,
                    head,
                    phase: 0,
                    lift_scale: ONE,
                    linear: lin,
                    angular: 0,
                    cycles: Fx::from_ratio(1, 26),
                    gait: &g,
                    floor: &floor_16,
                };
                assert!(
                    !foot.lift_urgent_at(rig, &s_walk, Fx::from_ratio(96, 100), Fx::from_ratio(1, 2)),
                    "lane-edge ULP rounding triggered false urgent lift at head={head}"
                );
                let dl = foot.lift_deadline(rig, &s_walk, Fx::from_ratio(96, 100));
                assert!(
                    dl > Fx::from_int(4),
                    "lane-edge ULP rounding collapsed lift_deadline to {dl:?} at head={head}"
                );
            }
        }
    }

    #[test]
    fn guided_biped_turn_cadence_respects_min_swing_ticks() {
        use crate::blast::motion::Motion;
        use modding::range::RangeUnitKind;

        let world = voxel::World::new(2048, 256, 2048, 65536, Box::new(FlatTestWorld));
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();

        for (kind, body, min_swing) in [
            (RangeUnitKind::Commander, voxel::unit::commander(), 8u32),
            (RangeUnitKind::Walker04, voxel::unit::walker04(), 10u32),
        ] {
            for pilot in [[0, 1], [1, 1]] {
                let mut m = Motion::new([1024, 16, 1024], kind, &body);
                m.enabled = true;
                m.pilot = Some(pilot);
                let mut cur_swing = [0u32; 2];
                let mut from_planted = [false; 2];
                let mut prev_planted = [true; 2];
                let mut swings = Vec::new();
                for tick in 0..220u32 {
                    m.step(
                        &world,
                        &body,
                        true,
                        true,
                        crate::mobility::Mobility::intact(true),
                        &[],
                        tick,
                        98,
                        &rubble,
                        &changed,
                    );
                    let p = [m.feet[0].planted(), m.feet[1].planted()];
                    for i in 0..2 {
                        if !p[i] {
                            if prev_planted[i] {
                                cur_swing[i] = 1;
                                from_planted[i] = true;
                            } else {
                                cur_swing[i] += 1;
                            }
                        } else if !prev_planted[i] {
                            if from_planted[i] && cur_swing[i] > 0 {
                                swings.push(cur_swing[i]);
                            }
                            cur_swing[i] = 0;
                            from_planted[i] = false;
                        }
                    }
                    prev_planted = p;
                }
                assert!(!swings.is_empty(), "{kind:?} pilot={pilot:?} took no turn swings");
                for &sw in &swings {
                    assert!(
                        sw >= min_swing,
                        "{kind:?} pilot={pilot:?} swing {sw} < min_swing_ticks {min_swing}: {swings:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_swing_goal_write_is_c0_and_speed_bounded() {
        let cmd = voxel::unit::commander();
        let mut rig = rigs_of(&cmd).remove(0);
        rig.min_swing_ticks = 8;
        rig.max_swing_ticks = 20;
        let root = Frame::new(&cmd, V3::new(Fx::from_int(200), Fx::from_int(11), Fx::from_int(200)), 0, V3::UP);
        let floor = |_: Fx, _: Fx| Fx::from_int(16);
        let g = Gait {
            stride: Fx::from_int(32),
            duty: Fx::from_ratio(62, 100),
            lift: Fx::from_ratio(65, 10),
            offset: [0, angle::HALF, 0, angle::HALF],
        };
        let v_max = Foot::v_swing_max(&rig, g.stride);

        for (q_init, old_valid, shift_x) in [
            (Fx::from_ratio(18, 100), true, Fx::from_int(14)),
            (Fx::from_ratio(45, 100), false, Fx::from_int(24)),
            (Fx::from_ratio(72, 100), true, Fx::from_int(10)),
            (Fx::from_ratio(75, 100), false, Fx::from_int(28)),
        ] {
            let from = rig.sole.contact(to_world(&root, rig.ankle.sub(V3::new(Fx::from_int(10), ZERO, ZERO))), 0, &floor);
            let goal0 = rig.sole.contact(to_world(&root, rig.ankle.add(V3::new(Fx::from_int(10), ZERO, ZERO))), 0, &floor);
            let mut foot = Foot {
                contact: None,
                anchor: Some(from),
                from,
                goal: goal0,
                base: root.base,
                swing: true,
                progress: q_init,
                clearance: g.lift,
                cadence: Fx::from_ratio(38, 1000),
                ledge_mode: Some(false),
                ..Foot::default()
            };
            let pos_before = foot.swing_position(q_init);
            foot.contact = Some(Contact { pos: pos_before, ..goal0 });

            let shifted_goal = rig.sole.contact(
                V3::new(goal0.pos.x.sub(shift_x), goal0.pos.y, goal0.pos.z),
                0,
                &floor,
            );
            let changed = foot.retarget(
                &rig,
                &g,
                &floor,
                q_init,
                ZERO,
                shifted_goal,
                Some(g.lift),
                old_valid,
                Some(AnchorReason::SupportAlternative),
                None,
            );
            if q_init >= Fx::from_ratio(60, 100) && old_valid {
                assert!(!changed, "optional late-swing refit at q={q_init:?} must be frozen");
                assert_eq!(foot.goal, goal0);
            } else {
                assert!(changed, "retarget should accept mandatory or early refit");
            }
            let pos_after = foot.eval_swing_at(foot.progress).unwrap();
            let c0_err = pos_after.sub(pos_before).len_sq().sqrt();
            assert!(
                c0_err <= Fx::from_ratio(2, 100),
                "retarget broke C^0 continuity: before={pos_before:?} after={pos_after:?} err={c0_err:?}"
            );
            proof_roundtrip(&foot);

            let mut prev = pos_before;
            let stance = Stance {
                grounded: true,
                root: &root,
                head: 0,
                phase: angle::FULL * 3 / 4,
                lift_scale: ONE,
                linear: V3::ZERO,
                angular: 0,
                cycles: Fx::from_ratio(38, 1000),
                gait: &g,
                floor: &floor,
            };
            for tick in 0..30 {
                let c = foot.step_supported(&rig, &stance, false, false, true);
                let step_d = c.pos.sub(prev).len_sq().sqrt();
                assert!(
                    step_d <= v_max.add(Fx::from_ratio(1, 20)),
                    "post-retarget step {step_d:?} > v_max {v_max:?} at tick {tick} (q_init={q_init:?}, old_valid={old_valid})"
                );
                prev = c.pos;
                if foot.planted() {
                    break;
                }
            }
            assert!(foot.planted(), "retargeted swing must complete and plant");
        }
    }

    #[test]
    fn airborne_shin_guard_never_moves_foot_beyond_swing_speed() {
        let w04 = voxel::unit::walker04();
        let mut rig = rigs_of(&w04).remove(0);
        rig.min_swing_ticks = 10;
        rig.max_swing_ticks = 22;

        // 1. Digitigrade trailing leg above rest ankle height is NOT shin-inverted.
        let trailing_local = V3::new(
            Fx::from_int(-35),
            rig.ankle.y.add(Fx::from_int(8)),
            rig.ankle.z,
        );
        assert!(
            rig.shin_ok_at(trailing_local),
            "digitigrade trailing leg was falsely flagged as shin-inverted: {trailing_local:?}"
        );

        // 2. Genuine high-rock airborne shin collision stays speed-bounded (never teleports 7.4 m under hip).
        let root = Frame::new(&w04, V3::new(Fx::from_int(300), Fx::from_int(10), Fx::from_int(300)), 0, V3::UP);
        let low_floor = |_: Fx, _: Fx| Fx::from_int(16);
        let high_rock_floor = |x: Fx, _: Fx| {
            if x > Fx::from_int(275) {
                Fx::from_int(78)
            } else {
                Fx::from_int(16)
            }
        };
        let from = rig.sole.contact(
            to_world(&root, V3::new(Fx::from_int(-42), rig.ankle.y, rig.ankle.z)),
            0,
            &low_floor,
        );
        let goal = rig.sole.contact(
            to_world(&root, V3::new(Fx::from_int(30), rig.ankle.y, rig.ankle.z)),
            0,
            &low_floor,
        );
        let g = Gait {
            stride: Fx::from_int(108),
            duty: Fx::from_ratio(62, 100),
            lift: Fx::from_int(11),
            offset: [0, angle::HALF, 0, angle::HALF],
        };
        let mut foot = Foot {
            contact: Some(from),
            anchor: Some(from),
            from,
            goal,
            base: root.base,
            swing: true,
            progress: Fx::from_ratio(55, 100),
            clearance: g.lift,
            cadence: Fx::from_ratio(38, 1000),
            ledge_mode: Some(false),
            ..Foot::default()
        };
        let p_prev = foot.swing_position(foot.progress);
        foot.contact = Some(Contact { pos: p_prev, ..from });
        let stance = Stance {
            grounded: true,
            root: &root,
            head: 0,
            phase: angle::FULL * 3 / 4,
            lift_scale: ONE,
            linear: V3::ZERO,
            angular: 0,
            cycles: Fx::from_ratio(38, 1000),
            gait: &g,
            floor: &high_rock_floor,
        };
        let next_c = foot.step_supported(&rig, &stance, false, false, true);
        let v_max = Foot::v_swing_max(&rig, g.stride);
        let dist = next_c.pos.sub(p_prev).len_sq().sqrt();
        assert!(
            dist <= v_max.add(Fx::from_ratio(1, 10)),
            "airborne shin guard teleported foot by {dist:?} > v_max {v_max:?}"
        );
    }

    #[test]
    fn fit_takeoff_never_skips_more_than_one_governed_step() {
        for (body, min_ticks) in [
            (voxel::unit::commander(), 8u32),
            (voxel::unit::walker04(), 10u32),
            (voxel::unit::strider(), 4u32),
        ] {
            let mut rig = rigs_of(&body).remove(0);
            rig.min_swing_ticks = min_ticks;
            rig.max_swing_ticks = 22;
            let root = Frame::new(&body, V3::new(Fx::from_int(200), Fx::from_int(16), Fx::from_int(200)), 0, V3::UP);
            let max_l = rig.l1.add(rig.l2);
            let overextended_from = Contact {
                pos: to_world(
                    &root,
                    V3::new(rig.hip.x.sub(max_l.mul(Fx::from_ratio(101, 100))), rig.ankle.y, rig.ankle.z),
                ),
                head: 0,
                normal: V3::UP,
            };
            let goal = rig.sole.contact(to_world(&root, rig.ankle), 0, &flat);
            let mut foot = Foot {
                contact: Some(overextended_from),
                anchor: Some(overextended_from),
                from: overextended_from,
                goal,
                base: root.base,
                swing: true,
                progress: ZERO,
                clearance: Fx::from_int(4),
                cadence: Fx::from_ratio(1, 20),
                ledge_mode: Some(false),
                ..Foot::default()
            };
            // Pass a huge raw limit (0.90) and verify fit_takeoff caps to <= 1 / min_swing_ticks.
            foot.fit_takeoff(&rig, &root, Fx::from_ratio(9, 10), &flat, None);
            let max_allowed = ONE.div(Fx::from_int(min_ticks as i32));
            assert!(
                foot.progress <= max_allowed,
                "fit_takeoff jumped progress to {:?} > 1/{min_ticks} ({max_allowed:?})",
                foot.progress
            );
        }
    }

    #[test]
    fn biped_rest_extension_leaves_reach_budget() {
        use crate::blast::motion::Motion;
        use modding::range::RangeUnitKind;

        let world = voxel::World::new(1024, 256, 1024, 65536, Box::new(FlatTestWorld));
        let rubble = nav::vehicle::Rubble::new();
        let changed = nav::vehicle::Changed::default();

        for (kind, body) in [
            (RangeUnitKind::Commander, voxel::unit::commander()),
            (RangeUnitKind::Walker04, voxel::unit::walker04()),
        ] {
            let mut m = Motion::new([512, 16, 512], kind, &body);
            m.enabled = true;
            for tick in 0..10 {
                m.step(
                    &world,
                    &body,
                    true,
                    true,
                    crate::mobility::Mobility::intact(true),
                    &[],
                    tick,
                    98,
                    &rubble,
                    &changed,
                );
            }
            let root = m.frame(&body);
            let gait = Gait::of(m.chassis.gait.as_ref().unwrap());
            let req_stance = gait.stride.mul(gait.duty).mul(Fx::from_ratio(11, 10));
            for (i, (rig, foot)) in m.rigs().iter().zip(&m.feet).enumerate() {
                let c = foot.contact.expect("standing foot must have contact");
                let local = to_local(&root, c.pos);
                let max_len = rig.l1.add(rig.l2);
                let rest_dist = local.sub(rig.hip).len_sq().sqrt();
                let ext_pct = rest_dist.div(max_len).mul(Fx::from_int(100));
                assert!(
                    ext_pct <= Fx::from_int(86),
                    "{kind:?} leg {i} standing rest extension {ext_pct:?}% > 86%"
                );
                let r96 = max_len.mul(Fx::from_ratio(96, 100));
                let dy = local.y.sub(rig.hip.y);
                let dz = local.z.sub(rig.hip.z);
                let dx_max = r96
                    .mul(r96)
                    .sub(dy.mul(dy))
                    .sub(dz.mul(dz))
                    .max(ZERO)
                    .sqrt();
                let budget = dx_max.mul(Fx::from_int(2));
                assert!(
                    budget >= req_stance,
                    "{kind:?} leg {i} fore/aft reach budget {budget:?} < 1.1 * stride * duty ({req_stance:?})"
                );
            }
        }
    }

}
