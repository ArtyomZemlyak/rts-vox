//! Turned metal on the wheelsets, fan guards and cutting head. The
//! destructible housings live in voxel::unit::rail::stock. A sector is
//! owned by its actual mounting cell and follows it into a detached chunk.
//! Coordinates in the drawings below are decimetres, including wide decks.
use super::{look, Cell, MeshBuf, RangeUnitKind, UnitBody};
use bevy::prelude::{UVec3, Vec3};
use look::Finish::{self, Alloy, Copper, Gun, Rubber, Slate, Steel};
use std::f32::consts::TAU;

struct Trim<'a> {
    hull: &'a UnitBody,
    scale: f32,
    pivot: Vec3,
    palette: [[f32; 4]; look::FINISHES],
    buffers: &'a mut [MeshBuf; look::FINISHES],
    present: &'a dyn Fn(Cell) -> bool,
    dent: &'a dyn Fn(Cell) -> f32,
}

#[derive(Clone, Copy)]
struct Axis {
    centre: Vec3,
    u: Vec3,
    v: Vec3,
}

impl Axis {
    fn at(self, angle: f32, radius: f32, height: f32) -> Vec3 {
        let (s, c) = angle.sin_cos();
        self.centre + (self.u * c + self.v * s) * radius + self.u.cross(self.v) * height
    }
}

impl Trim<'_> {
    fn anchored(&self, point: Vec3) -> Option<Cell> {
        let p = (point / self.scale).floor();
        let body = &self.hull.vol;
        let size = UVec3::new(body.nx.into(), body.ny.into(), body.nz.into());
        if !p.cmpge(Vec3::ZERO).all() || !p.cmplt(size.as_vec3()).all() {
            return None;
        }
        let cell = p.to_array().map(|n| n as u8);
        let [x, y, z] = cell.map(usize::from);
        (body.get(x, y, z) && (self.present)(cell)).then_some(cell)
    }

    fn face(&mut self, mount: Cell, pts: [Vec3; 4], finish: Finish) {
        let tangent = (pts[1] - pts[0]).normalize();
        let normal = tangent.cross(pts[2] - pts[0]).normalize();
        let bitangent = normal.cross(tangent);
        let b = &mut self.buffers[finish as usize];
        let first = b.pos.len();
        let n = if pts[2] == pts[3] { 3 } else { 4 };
        for point in &pts[..n] {
            b.pos.push((*point / self.scale - self.pivot).to_array());
            b.nrm.push(normal.to_array());
            b.tan.push(tangent.extend(1.).to_array());
            b.uv.push([point.dot(tangent) / 8., point.dot(bitangent) / 8.]);
            b.col.push(self.palette[finish as usize]);
        }
        let base = first as u32;
        b.idx.extend([base, base + 1, base + 2]);
        if n == 4 {
            b.idx.extend([base, base + 2, base + 3]);
        }
        let depth = (self.dent)(mount);
        if depth > 0. {
            b.scars.push((first..first + n, depth));
        }
    }

    /// The two radii describe a turned profile. The last pair locates
    /// the substrate, just inside the original shell under each sector.
    fn turn(
        &mut self,
        axis: Axis,
        sides: usize,
        start: [f32; 2],
        profile: &[(f32, f32, Finish, [f32; 2])],
    ) {
        self.turn_profile(axis, sides, start, profile, std::convert::identity);
    }

    fn turn_profile(
        &mut self,
        axis: Axis,
        sides: usize,
        start: [f32; 2],
        profile: &[(f32, f32, Finish, [f32; 2])],
        project: impl Fn(Vec3) -> Vec3,
    ) {
        for i in 0..sides {
            let a = TAU * i as f32 / sides as f32;
            let b = TAU * ((i + 1) % sides) as f32 / sides as f32;
            let mid = TAU * (i as f32 + 0.5) / sides as f32;
            let mut last = start;
            for &(r, h, finish, [mr, mh]) in profile {
                if let Some(owner) = self.anchored(axis.at(mid, mr, mh)) {
                    self.face(
                        owner,
                        [
                            axis.at(a, last[0], last[1]),
                            axis.at(b, last[0], last[1]),
                            axis.at(b, r, h),
                            axis.at(a, r, h),
                        ]
                        .map(&project),
                        finish,
                    );
                }
                last = [r, h];
            }
        }
    }

    fn wheels(&mut self, x: f32, z: f32, roof: f32) {
        let wide = roof == 6.;
        // A wide transport has 200 mm cells and a lower journal axis.
        for dx in [-6., 6.] {
            for sign in [-1., 1.] {
                let axle = Axis {
                    centre: Vec3::new(x + dx, if wide { 3. } else { 4.5 }, z),
                    u: Vec3::X * sign,
                    v: Vec3::Y,
                };
                // Project the visible profile after choosing each physical
                // owner. Uniform radial scale keeps the revolved face round.
                let rim = |mut p: Vec3| {
                    let k = 1. - super::RAIL_HEAD_Y / roof;
                    p.x = axle.centre.x + (p.x - axle.centre.x) * k;
                    p.y = super::RAIL_HEAD_Y + p.y * k;
                    p
                };
                if wide {
                    self.turn_profile(
                        axle,
                        12,
                        [2.92, 13.7],
                        &[
                            (2.92, 14.18, Gun, [2.1, 13.]),
                            (2.51, 14.42, Steel, [2.1, 13.]),
                            (1.7, 14.43, Slate, [1.5, 13.]),
                            (1.34, 14.7, Copper, [0.65, 13.]),
                            (0., 14.7, Steel, [0., 13.]),
                        ],
                        rim,
                    );
                } else {
                    self.turn_profile(
                        axle,
                        16,
                        [4.48, 11.67],
                        &[
                            (4.48, 12.23, Gun, [3.64, 11.5]),
                            (3.99, 12.47, Steel, [3.64, 11.5]),
                            (3.68, 12.47, Steel, [3.64, 11.5]),
                            (3.37, 12.23, Rubber, [3.20, 11.5]),
                            (2.65, 12.27, Slate, [2.69, 11.5]),
                            (2.37, 13.39, Gun, [1.8, 12.5]),
                            (2.01, 13.50, Alloy, [1.8, 12.5]),
                            (2.18, 14.12, Gun, [1.8, 12.5]),
                            (1.63, 14.18, Gun, [1., 13.5]),
                            (1.32, 14.36, Copper, [1., 13.5]),
                            (0.73, 14.36, Copper, [0.55, 13.5]),
                            (0.57, 14.50, Alloy, [0., 13.5]),
                            (0., 14.50, Steel, [0., 13.5]),
                        ],
                        rim,
                    );
                }
            }
        }
    }

    fn guards(&mut self, z: f32) {
        for x in [46.5, 67.5] {
            let fan = Axis {
                centre: Vec3::new(x, 0., z + 0.5),
                u: Vec3::X,
                v: Vec3::NEG_Z,
            };
            self.turn(
                fan,
                28,
                [9.94, 37.78],
                &[
                    (9.94, 38.32, Steel, [8.72, 37.5]),
                    (9.15, 39.16, Gun, [8.0, 37.5]),
                    (8.85, 39.54, Copper, [7.8, 37.5]),
                    (8.12, 39.54, Copper, [7.8, 37.5]),
                    (7.14, 39.43, Steel, [7.69, 37.5]),
                    (6.86, 39.05, Gun, [7.15, 37.5]),
                    (6.82, 37.86, Gun, [6.72, 37.5]),
                ],
            );
            for i in 0..12 {
                let angle = TAU * i as f32 / 12.;
                if let Some(cell) = self.anchored(fan.at(angle, 4.7, 37.5)) {
                    self.face(
                        cell,
                        [
                            fan.at(angle, 6.65, 38.49),
                            fan.at(angle + 0.34, 6.65, 38.05),
                            fan.at(angle + 0.67, 2.1, 38.12),
                            fan.at(angle + 0.22, 2.1, 38.69),
                        ],
                        Slate,
                    );
                }
            }
            self.turn(
                fan,
                16,
                [2.47, 38.81],
                &[
                    (2.0, 39.35, Gun, [1.79, 38.5]),
                    (1.68, 39.58, Steel, [1.6, 38.5]),
                    (0., 39.58, Slate, [0.8, 38.5]),
                ],
            );
        }
    }

    fn cutter(&mut self) {
        let drum = Axis {
            centre: Vec3::new(0., 23.5, 19.5),
            u: Vec3::Y,
            v: Vec3::Z,
        };
        self.turn(
            drum,
            48,
            [16.58, 122.97],
            &[
                (16.58, 126.53, Gun, [15., 125.5]),
                (16.10, 127.34, Steel, [15., 125.5]),
                (15.70, 127.34, Steel, [15., 125.5]),
                (15.30, 127.16, Gun, [15., 125.5]),
                (13.58, 127.16, Gun, [14., 125.5]),
                (13.20, 127.45, Steel, [14., 125.5]),
                (12.95, 126.77, Gun, [14., 125.5]),
            ],
        );
        for (dy, dz) in [
            (0., -14.),
            (0., 14.),
            (-14., 0.),
            (14., 0.),
            (-10., -10.),
            (10., -10.),
            (-10., 10.),
            (10., 10.),
        ] {
            let head = Axis {
                centre: drum.centre + Vec3::new(0., dy, dz),
                ..drum
            };
            self.turn(
                head,
                12,
                [2.46, 128.6],
                &[
                    (2.18, 129.36, Copper, [1.65, 128.5]),
                    (1.58, 129.61, Steel, [1.45, 128.5]),
                    (1.21, 130.23, Gun, [0.7, 129.5]),
                    (0.84, 130.59, Alloy, [0.53, 129.5]),
                    (0., 130.59, Steel, [0., 129.5]),
                ],
            );
        }
        self.turn(
            drum,
            24,
            [5.42, 127.7],
            &[
                (5.18, 128.36, Gun, [4.47, 127.5]),
                (3.91, 128.45, Copper, [4.32, 127.5]),
                (3.37, 130.13, Steel, [2.65, 129.5]),
                (2.85, 130.44, Alloy, [2.2, 129.5]),
                (0., 130.44, Gun, [1.83, 129.5]),
            ],
        );
    }
}

// Bogie centres, first lane centre and the underside of the actual
// underframe, in dm. Only the running gear below that plane can move.
fn gear(kind: RangeUnitKind, body: &UnitBody) -> Option<(f32, f32, f32, f32)> {
    use RangeUnitKind::*;
    let scale = body.mm / 100;
    Some(match kind {
        RailLoco => (31.5, 97.5, 18., 8.),
        RailWagon => (26.5, 94.5, 18., 8.),
        RailDeck => {
            let length = f32::from(body.vol.nx) * f32::from(scale);
            if scale == 1 {
                (17.5, length - 16.5, 18., 7.)
            } else {
                (17., length - 17., 18., 6.)
            }
        }
        RailBorer => (27.5, 87.5, 19., 8.),
        _ => return None,
    })
}

/// The physical grid starts at path level, but there is ballast, a sleeper
/// and a rail above it. Fit just the lower wheel castings between the rail
/// and the frame. Never displace the hull, pilot, mounted units or sockets.
/// Mesh units are native cells on a live train, world dm on a loose chunk.
pub(crate) fn seat_rail_treads(
    kind: RangeUnitKind,
    body: &UnitBody,
    pivot: [f32; 3],
    mesh_scale: f32,
    buffers: &mut [MeshBuf; look::FINISHES],
) {
    let Some((a, b, z, roof)) = gear(kind, body) else {
        return;
    };
    let native = f32::from(body.mm) / 100.;
    let dm = native / mesh_scale;
    let origin = Vec3::from_array(pivot) * native;
    for buf in buffers {
        for (i, p) in buf.pos.iter_mut().enumerate() {
            let y = p[1] * dm + origin.y;
            if y >= roof {
                continue;
            }
            let x = p[0] * dm + origin.x;
            let w = p[2] * dm + origin.z;
            let lateral = (w - z + 20.).rem_euclid(40.) - 20.;
            // The very edge of a tyre can share the boundary plane
            // of a recessed deck sill. Leave its lower flange fixed.
            let stop = if kind == RangeUnitKind::RailDeck
                && w.min(f32::from(body.vol.nz) * native - w) <= 4.
            {
                roof - native
            } else {
                roof
            };
            if y >= stop || (x - a).abs().min((x - b).abs()) > 11.1 || lateral.abs() > 14. {
                continue;
            }
            let slope = 1. - super::RAIL_HEAD_Y / stop;
            p[1] += (stop - y) * (1. - slope) / dm;
            // Under a vertical scale the inverse transpose acts on the
            // normals, while the tangent follows the vertex transform.
            let n = &mut buf.nrm[i];
            n[1] /= slope;
            *n = Vec3::from_array(*n).normalize_or_zero().to_array();
            if let Some(t) = buf.tan.get_mut(i) {
                let v = Vec3::new(t[0], t[1] * slope, t[2]).normalize_or_zero();
                *t = v.extend(t[3]).to_array();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    kind: RangeUnitKind,
    body: &UnitBody,
    pivot: [f32; 3],
    tint: [f32; 3],
    buffers: &mut [MeshBuf; look::FINISHES],
    present: impl Fn(Cell) -> bool,
    dent: impl Fn(Cell) -> f32,
    selected: Option<&[Cell]>,
) {
    use RangeUnitKind::*;
    // The series adapter already matched the exact carrier and pitch.
    let scale = body.mm / 100;
    let lanes = (u16::from(body.vol.nz) * scale + 4) / 40;
    let Some((a, b, z, roof)) = gear(kind, body) else {
        return;
    };
    seat_rail_treads(kind, body, pivot, 1., buffers);
    let clip = selected.map(|cells| {
        let mut lo = [u8::MAX; 3];
        let mut hi = [0; 3];
        for c in cells {
            for j in 0..3 {
                lo[j] = lo[j].min(c[j]);
                hi[j] = hi[j].max(c[j]);
            }
        }
        (lo, hi)
    });
    // Reject whole revolved parts before generating sectors for a small chip.
    let overlaps = |low: [f32; 3], high: [f32; 3]| {
        clip.is_none_or(|(lo, hi)| {
            (0..3).all(|a| {
                (f32::from(hi[a]) + 1.) * f32::from(scale) >= low[a]
                    && f32::from(lo[a]) * f32::from(scale) <= high[a]
            })
        })
    };
    let keep = |p: Cell| {
        clip.is_none_or(|(lo, hi)| (0..3).all(|j| lo[j] <= p[j] && p[j] <= hi[j])) && present(p)
    };
    let palette = look::FINISH_ALL.map(|f| look::to_linear(look::finish_srgb(f, tint)));
    let mut trim = Trim {
        hull: body,
        scale: f32::from(scale),
        pivot: Vec3::from_array(pivot),
        palette,
        buffers,
        present: &keep,
        dent: &dent,
    };
    if kind == RailBorer && overlaps([123., 0., 0.], [132., 42., 38.]) {
        trim.cutter();
    }
    for lane in 0..lanes {
        let at = z + 40. * f32::from(lane);
        if kind == RailLoco && overlaps([36., 36., at - 10.], [78., 40., at + 11.]) {
            trim.guards(at);
        }
        // Inner trucks on a broad deck are hidden between lanes.
        if lane == 0 || lane + 1 == lanes {
            for x in [a, b] {
                if overlaps([x - 11., 0., at - 15.], [x + 11., 9., at + 15.]) {
                    trim.wheels(x, at, roof);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RangeUnitKind::*;

    #[test]
    fn rail_projection_keeps_pilot_sills_and_underside_fixed() {
        for (kind, body, points) in [
            (
                RailLoco,
                voxel::unit::rail_loco(),
                [
                    [25.5, 0., 8.],
                    [25.5, 8., 8.],
                    [133., 3., 18.],
                    [68., 6., 18.],
                ],
            ),
            (
                RailWagon,
                voxel::unit::rail_wagon(),
                [
                    [20.5, 0., 28.],
                    [20.5, 8., 28.],
                    [45., 6., 10.],
                    [0., 10., 18.],
                ],
            ),
            (
                RailBorer,
                voxel::unit::rail_borer(),
                [
                    [21.5, 0., 29.],
                    [21.5, 8., 29.],
                    [123., 7., 19.],
                    [4., 9., 19.],
                ],
            ),
            (
                RailDeck,
                voxel::unit::rail_deck(3, 3),
                [
                    [11.5, 0., 8.],
                    [11.5, 7., 8.],
                    [11., 6., 4.],
                    [11., 6., 112.],
                ],
            ),
            (
                RailDeck,
                voxel::unit::rail_deck(8, 1),
                [
                    [11., 0., 288.],
                    [11., 6., 288.],
                    [11., 4., 4.],
                    [11., 4., 312.],
                ],
            ),
        ] {
            let mut bufs = std::array::from_fn(|_| MeshBuf::default());
            let buf = &mut bufs[0];
            buf.pos.extend(points);
            let n = Vec3::new(1., 1., 0.).normalize();
            let t = Vec3::new(-1., 1., 0.).normalize();
            buf.nrm.resize(4, n.to_array());
            buf.tan.resize(4, t.extend(-1.).to_array());
            seat_rail_treads(kind, &body, [0.; 3], f32::from(body.mm) / 100., &mut bufs);
            let buf = &bufs[0];
            assert!((buf.pos[0][1] - super::super::RAIL_HEAD_Y).abs() < 1e-5);
            assert_eq!(buf.pos[1..], points[1..]);
            let [x, y, z, sign] = buf.tan[0];
            let t = Vec3::new(x, y, z);
            let n = Vec3::from_array(buf.nrm[0]);
            assert!(n.is_normalized() && t.is_normalized() && n.dot(t).abs() < 1e-6);
            assert_eq!(sign, -1.);
        }
    }
}
