//! Indexed, Y-up tissue geometry. Colours below are linear reflectances.
use super::*;

pub(super) const IVORY: Vec3 = Vec3::new(0.91, 0.74, 0.42);
pub(super) const GOLD: Vec3 = Vec3::new(1.0, 0.57, 0.10);
pub(super) const HONEY: Vec3 = Vec3::new(0.70, 0.245, 0.029);
pub(super) const BARK: Vec3 = Vec3::new(0.23, 0.086, 0.044);
pub(super) const UMBER: Vec3 = Vec3::new(0.087, 0.034, 0.02);
pub(super) const LIGHT: Vec3 = Vec3::new(1.0, 0.89, 0.46);
const TAU: f32 = std::f32::consts::TAU;

// Height of the existing mantle at its crest. The soft lip and the
// transported load share this datum. Account for the steeper apparent
// profile of a tilted ring but stay close to the skin at a grade break.
pub(super) fn sap_level(p: Vec3, r: f32, axis: Vec3) -> f32 {
    let fed = ((r-0.74)/0.64).clamp(0., 1.);
    let fold = (p.x*0.43+p.z*0.27).sin();
    let lift = (1.-axis.y*axis.y).max(0.48).sqrt().recip();
    r*(0.68 + 0.19*fed + 0.061*fold)*lift
}

#[derive(Default)]
pub(super) struct Skin {
    pub(super) xyz: Vec<[f32; 3]>,
    pub(super) normals: Vec<[f32; 3]>,
    pub(super) colors: Vec<[f32; 4]>,
    // Distance from the crown and local radius. Other surfaces stay neutral.
    pub(super) section: Vec<[f32; 2]>,
    pub(super) indices: Vec<u32>,
}

impl Skin {
    fn vertex(&mut self, p: Vec3, normal: Vec3, c: Vec3) -> u32 {
        let i = self.xyz.len() as u32;
        self.xyz.push(p.to_array());
        self.section.push([0., 0.]);
        self.normals.push(normal.to_array());
        self.colors.push([c.x, c.y, c.z, 1.0]);
        i
    }

    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.indices.extend_from_slice(&[a, b, c, a, c, d]);
    }

    pub(super) fn finish(self) -> (Mesh, Aabb) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for p in &self.xyz {
            min = min.min(Vec3::from(*p));
            max = max.max(Vec3::from(*p));
        }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.xyz);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.section);
        mesh.insert_indices(Indices::U32(self.indices));
        (mesh, Aabb::from_min_max(min, max))
    }

    /// Project the previous frame onto the local normal plane. The ribbon
    /// of light stays on one flank when a tapered strand turns or climbs.
    pub(super) fn strand(&mut self, points: &[(Vec3, f32)], sides: u32, a: Vec3, b: Vec3) {
        self.sweep(points, sides, a, b, [None, None]);
    }

    /// Shared endpoint frames on through-routes give identical border rings
    /// in adjacent mesh batches, even when their index directions disagree.
    pub(super) fn sweep(&mut self, points: &[(Vec3, f32)], sides: u32, a: Vec3, b: Vec3,
                        joints: [Option<Vec3>; 2]) {
        if points.len() < 2 || points.windows(2).any(|p| p[0].0.distance_squared(p[1].0) < 0.000001) {
            return;
        }
        let base = self.xyz.len() as u32;
        let last = points.len()-1;
        let mut across = Vec3::Y;
        let mut axis = Vec3::Y;
        let mut first = axis;
        for (k, &(pos, radius)) in points.iter().enumerate() {
            let (p, before) = points[k.saturating_sub(1)];
            let (q, after) = points[(k+1).min(last)];
            let chord = q-p;
            let joint = if k == 0 { joints[0] } else if k == last { joints[1] } else { None };
            axis = joint.or_else(|| chord.try_normalize()).unwrap_or(axis);
            if joint.is_some() { across = if axis.y.abs() > 0.92 { Vec3::X } else { Vec3::Y }; }
            if k == 0 {
                first = axis;
            }
            let lateral = across-axis*axis.dot(across);
            // At a vertical start a one-ulp length error can leave a
            // nonzero residual parallel to the axis. Normalizing it
            // collapses the whole ring and its proxy into a line.
            across = if lateral.length_squared() < 1e-8 {
                axis.any_orthonormal_vector()
            } else {
                lateral.normalize()
            };
            let side = axis.cross(across);
            let cone = if joint.is_some() { 0. } else {
                ((after-before)/chord.length().max(0.001)).clamp(-2.0, 2.0)
            };
            let tint = a.lerp(b, k as f32/last as f32);
            for j in 0..sides {
                let (sin, cos) = (j as f32*TAU/sides as f32).sin_cos();
                let n = across*cos + side*sin;
                let r = radius * (1.0 + 0.06*(3.0*cos - 4.0*cos*cos*cos));
                self.vertex(pos+n*r, (n-axis*cone).normalize(), tint*(0.83+0.17*cos));
            }
        }
        let low = joints[0].is_none().then(|| self.vertex(points[0].0, -first, a));
        let high = joints[1].is_none().then(|| self.vertex(points[last].0, axis, b));
        let end = base+last as u32*sides;
        for i in 0..sides {
            let j = (i+1)%sides;
            if let Some(index) = low { self.indices.extend_from_slice(&[index, base+j, base+i]); }
            if let Some(index) = high { self.indices.extend_from_slice(&[index, end+i, end+j]); }
            for k in 0..last as u32 {
                let o = base+k*sides;
                self.quad(o+i, o+j, o+j+sides, o+i+sides);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn mantle(
        &mut self, ends: [(Vec3, f32, Vec3); 2], joints: [Option<Vec3>; 2],
    ) {
        self.mantle_profile(ends, joints, [false; 2]);
    }

    /// Same ring layout for the low search film and the keeled carrier.
    /// Each endpoint chooses its own profile, including at a transition.
    pub(super) fn mantle_profile(
        &mut self,
        ends: [(Vec3, f32, Vec3); 2],
        joints: [Option<Vec3>; 2],
        scout: [bool; 2],
    ) {
        let Some(axis) = (ends[1].0-ends[0].0).try_normalize() else { return };
        let base = self.xyz.len() as u32;
        // (distance from axis, height, normal lateral component, normal
        // vertical component, proportion of the living colour)
        const HALF: [(f32, f32, f32, f32, f32); 7] = [
            (0.,    0.68,  0.,   1.,   1.),
            (0.28,  0.51,  0.58, 0.82, 0.91),
            (0.57,  0.42,  0.57, 0.82, 0.88),
            (0.93, -0.04,  0.42, 0.91, 0.31),
            (1.15, -0.075, 0.39, 0.92, 0.65),
            (1.50, -0.49,  1., -0.15, 0.09),
            (0.,   -0.65,  0., -1.,   0.),
        ];
        // An unpaid sheet gathers into a shallow off-centre fold.
        // Keep its light dorsal pigment continuous to the rolled lip.
        // The dark outermost points and sole retain their exact positions.
        const FILM: [(f32, f32, f32, f32, f32); 7] = [
            (0.,    0.61,  0.,   1.,   1.),
            (0.34,  0.54,  0.23, 0.97, 0.99),
            (0.71,  0.41,  0.43, 0.90, 0.97),
            (1.03,  0.20,  0.60, 0.80, 0.91),
            (1.26, -0.04,  0.82, 0.57, 0.58),
            (1.50, -0.49,  1.,  -0.15, 0.04),
            (0.,   -0.65,  0.,  -1.,   0.),
        ];
        const N: u32 = 2 * (HALF.len() as u32 - 1);
        for (k, (p, r, tint)) in ends.into_iter().enumerate() {
            let axis = joints[k].unwrap_or(axis);
            let side = axis.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
            let up = side.cross(axis);
            // Replace the separately capped cord on every short link with
            // one continuous raised keel. Only paid channels reach this size.
            let fed = ((r-0.74)/0.64).clamp(0., 1.);
            let fold = (p.x*0.43+p.z*0.27).sin();
            let crest = tint.lerp(LIGHT, fed*0.60);
            let profile = if scout[k] { &FILM } else { &HALF };
            // Reverse both lean and side when this ring is traversed in
            // reverse. Neighbouring pages then share the exact same seam.
            let lean = if scout[k] {
                (side.x*fold + side.z*(r-0.59)*8.).clamp(-1., 1.)
            } else { 0. };
            for j in 0..N {
                let (d, y, nx, ny, blend) = profile[j.min(N-j) as usize];
                let x = if j <= N/2 { 1. } else { -1. };
                let n = (side*(nx*x)+up*ny).normalize();
                let height = if ny > 0. {
                    y + (1.-d*2.2).max(0.)*0.19*fed + fold*0.061*(1.-d)
                        + lean*x*0.065*d*(1.50-d)
                } else { y };
                let shift = if ny > 0. { lean*0.15*(1.50-d) } else { 0. };
                let width = d*(1.+0.078*d*fold);
                let color = if d == 0. { crest } else { tint };
                let i = self.vertex(p+(side*(width*x + shift)+up*height)*r, n, UMBER.lerp(color, blend));
                self.section[i as usize] = [d/1.5, r];
            }
        }
        let end = base+N;
        let start_cap = joints[0].is_none().then(|| self.vertex(ends[0].0, -axis, ends[0].2));
        let end_cap = joints[1].is_none().then(|| self.vertex(ends[1].0, axis, ends[1].2));
        for j in 0..N {
            let k = (j+1)%N;
            self.quad(base+j, base+k, end+k, end+j);
            if let Some(i) = start_cap { self.indices.extend_from_slice(&[i, base+k, base+j]); }
            if let Some(i) = end_cap { self.indices.extend_from_slice(&[i, end+j, end+k]); }
        }
    }


    /// A low, broad, wet shoulder on a link that actually carried sap.
    /// The lower vertices penetrate the mantle. A seam uses exactly the
    /// same geometry and normals on both legs, including across static pages.
    pub(super) fn sap(
        &mut self, ends: [(Vec3, f32); 2], joints: [Option<(Vec3, f32)>; 2],
    ) {
        let Some(chord) = (ends[1].0-ends[0].0).try_normalize() else { return };
        let base = self.xyz.len() as u32;
        const N: u32 = 7;
        for (i, (p, r)) in ends.into_iter().enumerate() {
            let (axis, width) = joints[i].unwrap_or((chord, 0.39*r));
            let side = axis.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
            let up = side.cross(axis);
            let height = sap_level(p, r, axis);
            let crest = height + if joints[i].is_some() { 0.10*r } else { 0.045*r };
            let warmth = ((r-0.60)*0.6).clamp(0., 1.);
            let core = LIGHT.lerp(IVORY, warmth*0.28);
            // As flow stops the raised lip narrows to meet the underlying
            // ridge. The last section still has volume on a one-hop route.
            for j in 0..N {
                let sign = if j <= N/2 { 1. } else { -1. };
                let (x, y, nx, ny, color) = match j.min(N-j) {
                    0 => (0., crest, 0., 1., core),
                    1 => (0.49, crest*0.86, 0.57, 0.82, GOLD.lerp(core, 0.54)),
                    2 => (1., crest*0.55, 0.94, 0.34, HONEY.lerp(GOLD, 0.41)),
                    _ => (0.58, 0.18*r, 0.56, -0.83, HONEY*0.67),
                };
                self.vertex(
                    p + side*(x*sign*width) + Vec3::Y*y,
                    (up*ny + side*(nx*sign)).normalize(),
                    color,
                );
            }
        }
        let end = base + N;
        for i in 0..N {
            let j = (i+1)%N;
            self.quad(base+i, base+j, end+j, end+i);
        }
        for (k, (p, r)) in ends.into_iter().enumerate() {
            if joints[k].is_some() { continue; }
            let center = self.vertex(p + Vec3::Y*(0.51*r),
                if k == 0 { -chord } else { chord }, GOLD);
            for i in 0..N {
                let j = (i+1)%N;
                let triangle = if k == 0 {
                    [center, base+j, base+i]
                } else {
                    [center, end+i, end+j]
                };
                self.indices.extend_from_slice(&triangle);
            }
        }
    }

    /// Closed, fluted fold of the leading membrane. One continuous surface
    /// carries the ribs, the scalloped margin and its rolled underside.
    /// Forward and lateral lie in the support plane. No floating tip beads.
    pub(super) fn margin(&mut self, p: Vec3, forward: Vec3, spread: impl Fn(Vec3, f32) -> (f32, f32), angle: f32, wave: f32) {
        const N: usize = 30;
        // Radial station, height above the strand centre, rib height, colour.
        const SECTION: [(f32, f32, f32, Vec3); 5] = [
            (0.32,  0.43, 0.065, GOLD),
            (0.66,  0.31, 0.128, Vec3::new(1., 0.73, 0.046)),
            (0.91,  0.21, 0.092, Vec3::new(1., 0.94, 0.28)),
            (1.00,  0.03, 0.049, Vec3::new(1., 0.78, 0.07)),
            (0.91, -0.15, 0.023, HONEY),
        ];
        let side = forward.cross(Vec3::Y);
        let base = self.xyz.len() as u32;
        let top = p + Vec3::Y*0.51;
        let bottom = p - Vec3::Y*0.21;
        for j in 0..N {
            let a = TAU*j as f32/N as f32;
            let (s, c) = a.sin_cos();
            let radial = forward*c + side*s;
            let fold = (6.*a + angle + 0.74*(3.*a-angle).sin()).cos();
            let rib = (12.*a + 2.*angle + 1.48*(3.*a-angle).sin()).cos();
            let curl = (wave + 2.*a).sin();
            let width = 1.04 + 0.62*c + 0.63*s.abs();
            let scallop = 0.115*fold + 0.037*rib + 0.061*curl + 0.072*(3.*a+angle).sin();
            // Clip a whole flute with one scale, preserving the turned
            // underside. r*(1+r*scallop) increases up to the outer ring.
            let (scale, drop) = spread(radial, (width*(1.+scallop)).min(2.06));
            for (r, y, depth, tint) in SECTION {
                let reach = (width*(1.+r*scallop)).min(2.06)*scale;
                let skirt = ((r-0.32)/0.59).clamp(0., 1.);
                let lift = y + depth*(0.69*fold + 0.31*rib + 0.31*curl) - drop*skirt*skirt;
                let tint = tint*(0.89 + 0.085*fold + 0.025*rib);
                self.vertex(p+radial*(r*reach)+Vec3::Y*lift, Vec3::Y, tint);
            }
        }
        let crown = self.vertex(top, Vec3::Y, LIGHT);
        let foot = self.vertex(bottom, Vec3::NEG_Y, BARK);
        let row = SECTION.len() as u32;
        for j in 0..N as u32 {
            let i = base+j*row;
            let prev = base+(j+N as u32-1)%N as u32*row;
            let next = base+(j+1)%N as u32*row;
            self.indices.extend_from_slice(&[crown, next, i, foot, i+row-1, next+row-1]);
            for k in 0..row {
                let at = |id: u32| Vec3::from(self.xyz[id as usize]);
                let along = at(next+k)-at(prev+k);
                let inner = if k == 0 { top } else { at(i+k-1) };
                let outer = if k+1 == row { bottom } else { at(i+k+1) };
                self.normals[(i+k) as usize] = along.cross(outer-inner).normalize().to_array();
                if k+1 < row {
                    self.quad(i+k, next+k, next+k+1, i+k+1);
                }
            }
        }
    }

    /// A knot embedded in two adjacent triangles of scouting film.
    /// Keep the six-sided foot, equator and vertex order for the ray proxy.
    /// Let the upper shoulder merge below the film's passing crest.
    pub(super) fn sheet_knot(&mut self, p: Vec3, r: f32, tint: Vec3) {
        let foot = Vec3::Y*r*0.74;
        let fold = (p.x*0.43+p.z*0.27).sin();
        self.strand(&[
            (p-foot, r*0.22), (p-foot*0.63, r*0.78), (p, r),
            (p+Vec3::Y*(0.41*r), r*0.88),
            (p+Vec3::Y*((0.515+0.025*fold)*r), r*0.19),
        ], 6, tint*0.65, tint);
    }

    /// Capsule-like living knots with a round shoulder and tapered tips.
    pub(super) fn bud(&mut self, center: Vec3, axis: Vec3, r: f32, tint: Vec3, sides: u32) {
        self.strand(&[
            (center-axis, r*0.22), (center-axis*0.63, r*0.78),
            (center, r), (center+axis*0.61, r*0.84), (center+axis, r*0.19),
        ], sides, tint*0.65, tint);
    }
}

fn radial(a: f32) -> Vec3 {
    let (s, c) = a.sin_cos();
    Vec3::new(c, 0., s)
}

// Cross section from the underside out to a rolled lip, then back over the crown.
const FOLDS: [(f32, f32, Vec3); 11] = [
    (0.065, -0.24, UMBER), (0.28, -0.22, BARK), (0.65, -0.18, HONEY),
    (0.89, -0.085, IVORY), (0.99, -0.038, IVORY), (1.0, 0.013, GOLD),
    (0.975, 0.047, HONEY), (0.85, 0.104, GOLD), (0.61, 0.231, HONEY),
    (0.36, 0.313, HONEY), (0.13, 0.37, BARK),
];

struct Cap {
    hub: Vec3,
    radius: f32,
    phase: f32,
}

impl Cap {
    fn point(&self, a: f32, r: f32, y: f32) -> Vec3 {
        let t = a+self.phase;
        let ripple = 0.102*(3.*t).sin() + 0.055*(5.*a-self.phase).cos() + 0.025*(11.*t).cos();
        let rim = radial(a)*r*(1.+r*ripple);
        let curl = r*(0.096*t.cos() + r*(0.069*(4.*t).sin() + 0.032*(9.*t).sin()));
        self.hub + self.radius*(rim + Vec3::Y*(y+curl) + radial(self.phase)*y*0.24)
    }

    fn canopy(&self, skin: &mut Skin, sides: u32) {
        let base = skin.xyz.len() as u32;
        let last = FOLDS.len()-1;
        let step = TAU/sides as f32;
        for (k, &(r, y, tint)) in FOLDS.iter().enumerate() {
            let (r0, y0, _) = FOLDS[k.saturating_sub(1)];
            let (r1, y1, _) = FOLDS[(k+1).min(last)];
            for j in 0..sides {
                let a = j as f32*step;
                let meridian = self.point(a, r1, y1)-self.point(a, r0, y0);
                let tangent = self.point(a+0.5*step, r, y)-self.point(a-0.5*step, r, y);
                let tone = 0.89 + 0.08*(13.*a+2.5*r).cos() + 0.03*(7.*a-y).sin();
                skin.vertex(self.point(a, r, y), meridian.cross(tangent).normalize(), tint*tone);
            }
        }
        let low = skin.vertex(self.point(0., 0., -0.24), -Vec3::Y, UMBER);
        let high = skin.vertex(self.point(0., 0., 0.375), Vec3::Y, BARK);
        let end = base+sides*last as u32;
        for i in 0..sides {
            let j = (i+1)%sides;
            skin.indices.extend_from_slice(&[low, base+i, base+j, high, end+j, end+i]);
            for k in 0..last as u32 {
                let o = base+k*sides;
                skin.quad(o+i, o+i+sides, o+j+sides, o+j);
            }
        }
    }

    fn tissue(&self, skin: &mut Skin, veins: &mut Skin, main: bool) {
        let count = if main { 40 } else { 17 };
        self.canopy(skin, if main { 64 } else { 32 });
        let r = self.radius;
        for i in 0..count {
            let a = TAU*i as f32/count as f32 + self.phase;
            let shift = 0.12*(7.*a).cos();
            // Radial gills are closed flutes with alternating lengths.
            let gill = if i%3 == 1 { 0.44 } else { 0.19 };
            skin.strand(&[
                (self.point(a, gill, -0.211), 0.015*r),
                (self.point(a+shift*0.27, 0.60, -0.192), 0.026*r),
                (self.point(a, 0.86, -0.095), 0.009*r)
            ], 5, BARK, IVORY);
            if i%3 != 0 { continue; }
            let p = self.point(a, 0.36, 0.316);
            let q = self.point(a+shift, 0.61, 0.236);
            let t = self.point(a+shift*0.81, 0.85, 0.105);
            veins.strand(&[(p, r*0.024), (q, r*0.016), (t, r*0.008)], 6, HONEY, LIGHT);
            if main {
                veins.strand(&[(q, 0.068), (self.point(a+shift+0.14, 0.85, 0.109), 0.023)], 5, GOLD, IVORY);
                veins.bud(t, Vec3::Y*0.108, 0.127, LIGHT, 7);
            }
        }
    }
}

pub(super) fn fruit(origin: Vec3) -> (Skin, Skin) {
    let mut skin = Skin::default();
    let mut veins = Skin::default();
    // Clustered fruit bodies share a fluted foot. Offset the cap axes to
    // expose the undersides and leave readable gaps between shelves.
    for (i, (angle, reach, height, radius)) in [
        (0.8, 1.0, 10.6, 5.85), (3.9, 4.2, 5.4, 3.05),
        (1.7, 4.3, 4.45, 2.33), (5.92, 4.0, 3.95, 2.54),
    ].into_iter().enumerate() {
        let offset = radial(angle)*reach;
        let hub = origin+offset+Vec3::Y*height;
        let base = origin+offset*0.27;
        let neck = hub-Vec3::Y*(radius*0.16);
        let bend = base.lerp(neck, 0.44)+radial(angle-1.2)*0.52;
        let w = 0.205*radius;
        skin.strand(&[(base, w*1.8), (base.lerp(bend, 0.37), w*1.24),
                     (bend, w*0.94), (bend.lerp(neck, 0.67), w*0.81), (neck, w*1.25)],
                    14, BARK, IVORY);
        for j in 0..8 {
            let dir = radial(angle+TAU*j as f32/8.);
            veins.strand(&[(base+dir*w*1.72, w*0.13),
                          (bend+dir*w*0.92, w*0.085),
                          (neck+dir*w*1.10, w*0.046)], 5, HONEY, IVORY);
        }
        Cap { hub, radius, phase: angle }.tissue(&mut skin, &mut veins, i==0);
    }
    for i in 0..12 {
        let a = i as f32*TAU/12.;
        let d = radial(a);
        let bend = origin+d*1.75+Vec3::Y*0.53;
        skin.strand(&[(origin+Vec3::Y*1.35, 0.74), (bend, 0.42),
                      (origin+radial(a+0.23)*2.62+Vec3::Y*0.08, 0.079)], 7, BARK, IVORY);
    }
    (skin, veins)
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn check_closed(skin: &Skin) {
        assert!(!skin.xyz.is_empty());
        assert_eq!(skin.xyz.len(), skin.normals.len());
        assert_eq!(skin.xyz.len(), skin.colors.len());
        assert_eq!(skin.xyz.len(), skin.section.len());
        assert_eq!(skin.indices.len()%3, 0);
        let mut edges = BTreeMap::<(u32, u32), i32>::new();
        for t in skin.indices.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from(skin.xyz[i as usize]));
            let face = (b-a).cross(c-a);
            assert!(face.is_finite() && face.length_squared() > 1e-15);
            for &(i, j) in &[(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((i.min(j), i.max(j))).or_default() += if i < j { 1 } else { -1 };
            }
        }
        assert!(edges.values().all(|n| *n == 0));
        for &normal in &skin.normals {
            assert!((Vec3::from(normal).length_squared()-1.).abs() < 0.001);
        }
        assert!(skin.colors.iter().flatten().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
    }

    #[test]
    fn mycelium_sap_has_closed_ends_and_matching_through_rings() {
        let a = (Vec3::new(320.5, 17., 128.5), 0.59);
        let b = (a.0+Vec3::X+Vec3::Y, 1.62);
        let c = (b.0+Vec3::X+Vec3::Z, 1.91);
        let mut isolated = Skin::default();
        isolated.sap([a, b], [None, None]);
        check_closed(&isolated);
        assert_eq!((isolated.xyz.len(), isolated.indices.len()/3), (16, 28));
        let axis = Vec3::new(2., 1., 1.).normalize();
        let seam = Some((axis, 0.64));
        let mut path = Skin::default();
        path.sap([a, b], [None, seam]);
        let next = path.xyz.len();
        path.sap([b, c], [seam, None]);
        assert_eq!((path.xyz.len(), path.indices.len()/3), (30, 42));
        for i in 0..7 {
            assert_eq!(path.xyz[7+i], path.xyz[next+i]);
            assert_eq!(path.normals[7+i], path.normals[next+i]);
            assert_eq!(path.colors[7+i], path.colors[next+i]);
        }
    }

    #[test]
    fn mycelium_sap_keeps_the_crest_exposed_without_a_hovering_underside() {
        for r in [0.48, 0.90, 1.74, 2.18] {
            for slope in [-1., 0., 1.] {
                let p = Vec3::new(201.5, 14., 328.5);
                let q = p+Vec3::new(1., slope, 0.);
                let axis = (q-p).normalize();
                let mut dry = Skin::default();
                dry.mantle([(p, r, GOLD), (q, r, GOLD)], [None; 2]);
                let mut wet = Skin::default();
                wet.sap([(p, r), (q, r)], [Some((axis, r*0.62)); 2]);
                for k in 0..2 {
                    let top = wet.xyz[7*k][1];
                    let bottom = wet.xyz[7*k+3][1];
                    let deck = dry.xyz[12*k][1];
                    let y = [p,q][k].y;
                    // The mantle is perpendicular to the link. Project its
                    // crest onto the vertical through the transport node.
                    let projected = y + (deck-y)/(1.-axis.y*axis.y);
                    assert!(bottom < deck && projected < top);
                    assert_eq!(wet.xyz[7*k][0], [p, q][k].x);
                }
                // The top strip faces out even down a one-cell step.
                for face in wet.indices.chunks_exact(3) {
                    let [a, b, c] = [face[0],face[1],face[2]].map(|i| Vec3::from(wet.xyz[i as usize]));
                    let normal = (b-a).cross(c-a);
                    assert!(normal.is_finite() && normal.length_squared() > 1e-10);
                    if face[0] % 7 == 0 { assert!(normal.y > 0.); }
                }
            }
        }
    }

    #[test]
    fn mycelium_folds_close_both_sides_and_face_outward() {
        for (dir, spread, angle) in [(Vec3::X, 1., 0.), (-Vec3::Z, 0.38, 3.7)] {
            let mut skin = Skin::default();
            let p = Vec3::new(320.5, 48.34, 216.5);
            skin.margin(p, dir, |_, _| (spread, 0.), angle, 0.47);
            check_closed(&skin);
            assert_eq!(skin.xyz.len(), 152);
            assert_eq!(skin.indices.len()/3, 300);
            let at = |i: u32| Vec3::from(skin.xyz[i as usize]);
            for face in skin.indices.chunks_exact(3) {
                let [a,b,c] = [at(face[0]), at(face[1]), at(face[2])];
                let normal = (b-a).cross(c-a);
                if face[0] == 150 { assert!(normal.y > 0.); }
                if face[0] == 151 { assert!(normal.y < 0.); }
            }
        }
    }

    #[test]
    fn mycelium_sheet_knot_keeps_the_support_and_ray_layout() {
        for r in [0.48, 0.61, 0.75] {
            let p = Vec3::new(73.5, 4.3, 12.5);
            let mut old = Skin::default();
            old.bud(p, Vec3::Y*r*0.74, r, GOLD, 6);
            let mut skin = Skin::default();
            skin.sheet_knot(p, r, GOLD);
            check_closed(&skin);
            assert_eq!(skin.indices, old.indices);
            assert_eq!(skin.xyz[..18], old.xyz[..18]);
            assert_eq!(skin.xyz[30], old.xyz[30]);
            let tip = Vec3::from(skin.xyz[31]);
            assert_eq!((tip.x, tip.z), (p.x, p.z));
            assert!((tip.y-p.y) < 0.55*r && (tip.y-p.y) > 0.48*r);
            let mut plan = ray_proxy::Plan::default();
            plan.record(ray_proxy::Piece::Bud, skin.xyz.len());
            assert_eq!(plan.faces(), 8);
            let proxy = plan.build(&skin.finish().0).unwrap();
            assert_eq!(proxy.count_vertices(), 6);
            assert_eq!(proxy.indices().unwrap().len(), 24);
        }
    }

    #[test]
    fn mycelium_scout_film_reverses_without_a_seam_or_wider_edges() {
        let base = Vec3::new(432.5, 8.4, 65.5);
        for dir in [Vec3::X, Vec3::Z, Vec3::new(1., 1., -1.), Vec3::new(-1., -1., 0.)] {
            let axis = dir.normalize();
            let side = axis.cross(Vec3::Y).normalize();
            let up = side.cross(axis);
            let a = (base, 0.59, IVORY);
            let b = (base + dir, 0.93, GOLD);
            let mut old = Skin::default();
            let mut wet = Skin::default();
            old.mantle([a, b], [None; 2]);
            wet.mantle_profile([a, b], [None; 2], [true, false]);
            check_closed(&wet);
            assert_eq!(old.indices, wet.indices);
            assert_eq!(old.xyz.len(), wet.xyz.len());
            for j in [5, 6, 7] {
                assert_eq!(old.xyz[j], wet.xyz[j]);
            }
            assert_eq!(old.xyz[12..], wet.xyz[12..]);
            assert_eq!(old.normals[12..], wet.normals[12..]);
            assert_eq!(old.colors[12..], wet.colors[12..]);
            let lateral = |j: usize| (Vec3::from(wet.xyz[j]) - base).dot(side);
            let roof = (Vec3::from(old.xyz[0]) - base).dot(up);
            for j in 0..12 {
                assert!((lateral(7)..=lateral(5)).contains(&lateral(j)));
                assert!((Vec3::from(wet.xyz[j]) - base).dot(up) < roof);
            }
            assert!(wet.colors[3][1] > old.colors[3][1]);
            let mut both = Skin::default();
            both.mantle_profile([a, b], [Some(axis); 2], [true, false]);
            both.mantle_profile([b, a], [Some(-axis); 2], [false, true]);
            for j in 0..12 {
                let opposite = 36 + (12 - j) % 12;
                assert_eq!(both.xyz[j], both.xyz[opposite]);
                assert_eq!(both.normals[j], both.normals[opposite]);
                assert_eq!(both.colors[j], both.colors[opposite]);
                assert_eq!(both.section[j], both.section[opposite]);
            }
        }
    }

    #[test]
    fn mycelium_mantles_share_seams_and_stay_within_the_link_budget() {
        let p = Vec3::new(431.5, 8.42, 63.5);
        let q = p+Vec3::X;
        let a = (p, 0.55, IVORY);
        let b = (q, 0.83, GOLD);
        let mut skin = Skin::default();
        skin.mantle([a, b], [None; 2]);
        check_closed(&skin);
        assert_eq!(skin.xyz.len(), 26);
        assert_eq!(skin.indices.len()/3, 48);
        let axis = Vec3::new(1., 0.38, 0.08).normalize();
        let mut s = Skin::default();
        s.mantle([a, b], [Some(axis); 2]);
        s.mantle([b, a], [Some(-axis); 2]);
        for j in 0..12 {
            let k = 36+(12-j)%12;
            assert_eq!(s.xyz[j], s.xyz[k]);
            assert_eq!(s.normals[j], s.normals[k]);
            assert_eq!(s.colors[j], s.colors[k]);
            assert_eq!(s.section[j], s.section[k]);
            assert_eq!(s.section[j][1], a.1);
            assert!((0.0..=1.).contains(&s.section[j][0]));
        }
        assert_eq!(s.indices.len()/3, 48);
    }

    #[test]
    fn mycelium_fruit_has_closed_folds_and_a_grounded_silhouette() {
        let root = Vec3::new(3810.5, 96., 2940.5);
        let (dry, wet) = fruit(root);
        check_closed(&dry);
        check_closed(&wet);
        let triangles = (dry.indices.len()+wet.indices.len())/3;
        assert!((6_000..20_000).contains(&triangles), "{triangles}");
        let mut low = 100.;
        let mut high = 0.;
        let mut radius = 0.;
        for &p in &dry.xyz {
            let d = Vec3::from(p)-root;
            low = f32::min(low, d.y);
            high = f32::max(high, d.y);
            radius = f32::max(radius, d.with_y(0.).length());
        }
        assert!(low <= 0.15 && (11.0..14.0).contains(&high));
        assert!((6.0..9.0).contains(&radius));
    }

    #[test]
    fn mycelium_vertical_sweep_does_not_normalize_a_parallel_residual() {
        // Actual f32 rise of a short knot shoulder at y=80.
        let a = Vec3::new(833.5, 79.90618, 215.5);
        let b = Vec3::new(a.x, 80.05102, a.z);
        for (start, end) in [(a, b), (b, a)] {
            let mut skin = Skin::default();
            skin.strand(&[(start, 0.11), (end, 0.41)], 6, IVORY, GOLD);
            check_closed(&skin);
            for (k, (p, r)) in [(start, 0.11), (end, 0.41)].into_iter().enumerate() {
                for v in &skin.xyz[k*6..k*6+6] {
                    let delta = Vec3::from(*v) - p;
                    assert!(delta.y.abs() < 1e-5);
                    assert!((delta.length()/r-1.).abs() < 0.061);
                }
            }
        }
    }

    #[test]
    fn mycelium_sweeps_are_outward_and_share_reversed_joint_rings() {
        let mut skin = Skin::default();
        skin.strand(&[(Vec3::ZERO, 0.2), (Vec3::X, 0.14)], 6, IVORY, GOLD);
        check_closed(&skin);
        for t in skin.indices.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from(skin.xyz[i as usize]));
            let n = t.iter().fold(Vec3::ZERO, |acc, &i| acc+Vec3::from(skin.normals[i as usize]));
            assert!((b-a).cross(c-a).dot(n) > 0.);
        }
        let axis = Vec3::new(1., 1., 0.6).normalize();
        let ring = |dir: Vec3| {
            let mut f = Skin::default();
            f.sweep(&[(Vec3::ZERO, 0.25), (dir, 0.2)], 6, GOLD, IVORY, [Some(dir), None]);
            f.xyz
        };
        let a = ring(axis);
        let b = ring(-axis);
        for i in 0..6 {
            assert!(Vec3::from(a[i]).distance(Vec3::from(b[(6-i)%6])) < 0.0001);
        }
    }

    #[test]
    fn mycelium_bulk_link_budget_has_no_hidden_disk_at_a_joint() {
        let mut skin = Skin::default();
        skin.strand(&[(Vec3::ZERO, 0.1), (Vec3::ZERO, 0.3)], 6, IVORY, GOLD);
        assert!(skin.xyz.is_empty());
        for i in 0..2048 {
            let p = Vec3::X*i as f32;
            skin.sweep(&[(p, 0.22), (p+Vec3::X*0.5+Vec3::Z*0.05, 0.23), (p+Vec3::X, 0.22)],
                       6, IVORY, IVORY, [Some(Vec3::X); 2]);
        }
        assert_eq!(skin.xyz.len(), 2048*18);
        assert_eq!(skin.indices.len()/3, 2048*24);
    }
}
