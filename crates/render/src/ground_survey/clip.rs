//! Bounds of the authored heightfield for oblique orthographic cameras.
//! No simulation data, mutable visibility cache or per-frame allocation.
use super::{GroundSurvey, PITCH, RETURN_LAYERS, RIDGE_LAYERS};

#[derive(Debug, Copy, Clone)]
struct Column {
    x: f32,
    z: f32,
    rx: f32,
    rz: f32,
    top: f32,
}

impl Column {
    fn bounds(lo: [f32; 2], hi: [f32; 2], top: f32, pad: f32) -> Self {
        Self {
            x: (lo[0] + hi[0]) * 0.5,
            z: (lo[1] + hi[1]) * 0.5,
            rx: (hi[0] - lo[0]) * 0.5 + pad,
            rz: (hi[1] - lo[1]) * 0.5 + pad,
            top,
        }
    }

    fn envelope(points: impl Iterator<Item = Self>) -> Self {
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        let mut top = 0_f32;
        for Self {
            x,
            z,
            rx,
            rz,
            top: y,
        } in points
        {
            lo = [lo[0].min(x - rx), lo[1].min(z - rz)];
            hi = [hi[0].max(x + rx), hi[1].max(z + rz)];
            top = top.max(y);
        }
        Self::bounds(lo, hi, top, 0.)
    }
}

#[derive(Default, Debug)]
pub(super) struct TerrainBounds {
    blocks: Vec<(Column, usize)>,
    tiles: Vec<Column>,
}

impl TerrainBounds {
    pub(super) fn build(s: &GroundSurvey) -> Self {
        let [nx, nz] = s.grid().map(|n| n as usize);
        // The ridge format uses square strips. Retain the old altitude
        // limits for other formats and for the small validation fixtures.
        if s.layers() < RIDGE_LAYERS || s.exterior.is_none() || nx != nz || nx < 48 {
            return Self::default();
        }
        let samples = s.pixels();
        let height = |x: usize, z: usize, layer: usize, channel: usize| {
            let k = ((layer * nz + z) * nx + x) * 4 + channel;
            u16::from_le_bytes([samples[k], samples[k + 1]])
        };
        let mut bounds = Self::default();
        let pitch = PITCH as f32;
        let span = nx as f32 * pitch;
        let rows = s.fine_rings() as usize + 1;
        // A texel influences the adjacent triangle AND its bilinear
        // interpolation footprint. The inner join also spreads edge taps.
        bounds.add(
            nx,
            nz,
            4.5 * pitch,
            |x, z| [(x as f32 + 0.5) * pitch, (z as f32 + 0.5) * pitch],
            |x, z| height(x, z, 0, 2),
            |_| true,
        );
        for side in 0..4 {
            bounds.add(
                nx,
                rows,
                4.5 * pitch,
                |i, j| {
                    let r = j as f32 * pitch;
                    let u = i as f32 * (span + 2. * r) / (nx - 1) as f32 - r;
                    let v = if side & 1 == 0 { -r } else { span + r };
                    if side < 2 {
                        [u, v]
                    } else {
                        [v, u]
                    }
                },
                |x, z| height(x, side * rows + z, 13, 0),
                |_| true,
            );
        }
        // Two by two overlapping planes with 4 m spacing. The coarse
        // join is the even subset. Skip the unused interior of the atlas.
        let dim = nx - 1;
        let step = 2.5 * pitch;
        let at = |i: usize| (i + 1) as f32 * step - 2. * span;
        bounds.add(
            2 * dim + 1,
            2 * dim + 1,
            4. * step,
            |i, j| [at(i), at(j)],
            |i, j| {
                let a = usize::from(i >= dim);
                let b = usize::from(j >= dim);
                height(
                    i - a * dim,
                    j - b * dim,
                    RETURN_LAYERS as usize + a + 2 * b,
                    0,
                )
            },
            |t| {
                let c = span * 0.5;
                ((t.x - c).abs() + t.rx).max((t.z - c).abs() + t.rz)
                    >= c + (rows - 1) as f32 * pitch
            },
        );
        bounds
    }

    fn add(
        &mut self,
        nx: usize,
        nz: usize,
        pad: f32,
        at: impl Fn(usize, usize) -> [f32; 2],
        height: impl Fn(usize, usize) -> u16,
        keep: impl Fn(&Column) -> bool,
    ) {
        // A 32x32 block groups sixteen 8x8 tiles. Strip coordinates
        // are bilinear, so extrema occur at one of the four corners.
        for j in (0..nz).step_by(32) {
            for i in (0..nx).step_by(32) {
                let first = self.tiles.len();
                for b in (j..(j + 32).min(nz)).step_by(8) {
                    for a in (i..(i + 32).min(nx)).step_by(8) {
                        let (u, v) = ((a + 7).min(nx - 1), (b + 7).min(nz - 1));
                        let mut tile = Column::envelope(
                            [at(a, b), at(a, v), at(u, b), at(u, v)]
                                .into_iter()
                                .map(|[x, z]| Column {
                                    x,
                                    z,
                                    rx: pad,
                                    rz: pad,
                                    top: 0.,
                                }),
                        );
                        if !keep(&tile) {
                            continue;
                        }
                        let mut high = 0;
                        for z in b..=v {
                            for x in a..=u {
                                high = high.max(height(x, z));
                            }
                        }
                        tile.top = f32::from(high);
                        self.tiles.push(tile);
                    }
                }
                if self.tiles.len() > first {
                    let block = Column::envelope(self.tiles[first..].iter().copied());
                    self.blocks.push((block, self.tiles.len()));
                }
            }
        }
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

struct Frustum {
    eye: [f32; 3],
    axis: [f32; 2],
    level: f32,
    down: f32,
    width: f32,
    half: f32,
    // The tactical camera may already intersect the foothill next to
    // its lower edge, even while distant summits should stay behind it.
    local: f32,
    distant: f32,
}

impl Frustum {
    /// Largest possible distance behind the eye inside the projected
    /// column. The cliff face may cross the frame even if its top is above it.
    fn extension(&self, t: Column, best: f32) -> f32 {
        let [ex, ey, ez] = self.eye;
        let [nx, nz] = self.axis;
        let x = t.x - ex;
        let z = t.z - ez;
        let h = x * nx + z * nz;
        let r = t.rx * nx.abs() + t.rz * nz.abs();
        let y = t.top + 16. - ey;
        let side = (x * nz - z * nx).abs() - t.rx * nz.abs() - t.rz * nx.abs() - self.width;
        let below = (h - r) * self.down - y * self.level - self.half;
        let gap = side.max(below);
        // Blend on the outside only. Any intersecting tile gets full weight.
        if gap >= 132. {
            return best;
        }
        // Maximise s=h*cos+y*sin subject to the roof, rear edge
        // and |y*cos-h*sin|<=half. Ignoring lateral correlation can
        // only increase this distance, never clip an oblique corner.
        let roof = (y + self.half * self.level) / self.down;
        let rear = (h + r + self.half * self.down) / self.level;
        let upper = roof.min(rear).min((h + r) * self.level + y * self.down);
        // The near plane occupies [-half*down, half*down] along the
        // ground. Keep a second downhill half-width to get out of the
        // adjacent face. Fade only beyond that reach, so a remote ridge
        // cannot pull the plane back through the selected unit. The rear
        // bound decreases for enclosing blocks, as do side and below.
        let rear_gap = h - r - 2. * self.half * self.down;
        let local = self.local * smooth(1. - rear_gap / 132.);
        best.max((1. + upper) * smooth(1. - gap / 132.) * local.max(self.distant))
    }
}

// At a tactical pitch, including high peaks behind the camera can
// obscure the selected unit. On the strategic map the bottom edge of
// the image itself can be below ground. Start clearing its actual
// terrain bounds earlier as the projection expands to the whole map.
fn clearance_blend(down: f32, span: f32, field: u32) -> f32 {
    let wide = smooth((span / field.max(1) as f32 - 0.39) / 0.28);
    let start = 0.46 - 0.13 * wide;
    smooth((down - start) / 0.055)
}

impl GroundSurvey {
    /// Near distance for a downward orthographic view with world Y up.
    /// The caller supplies the unit backwards vector and half sizes in dm.
    pub fn terrain_near(
        &self,
        eye: [f32; 3],
        back: [f32; 3],
        half_width: f32,
        half_height: f32,
    ) -> Option<f32> {
        if self.bounds.blocks.is_empty() {
            return None;
        }
        let down = back[1];
        let clearance = clearance_blend(down, 2. * half_height, self.size[0].max(self.size[1]));
        let local = smooth((down - 0.16) / 0.14);
        if local <= 0. {
            return Some(1.);
        }
        let level = back[0].hypot(back[2]);
        if level < 1.0e-6 {
            return Some((eye[1] - f32::from(self.exterior?[1]) - 16.).min(1.));
        }
        let view = Frustum {
            eye,
            axis: [back[0] / level, back[2] / level],
            level,
            down,
            width: half_width,
            half: half_height,
            local,
            distant: clearance,
        };
        let mut best = 0_f32;
        let mut first = 0;
        for &(block, end) in &self.bounds.blocks {
            if view.extension(block, best) > best {
                for &tile in &self.bounds.tiles[first..end] {
                    best = view.extension(tile, best);
                }
            }
            first = end;
        }
        Some(1. - best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_of_a_cliff_above_the_picture_can_enter_the_bottom_ray() {
        let v = Frustum {
            eye: [0.; 3],
            axis: [0., 1.],
            level: 0.8,
            down: 0.6,
            width: 150.,
            half: 100.,
            local: 1.,
            distant: 1.,
        };
        let cliff = Column {
            x: 0.,
            z: 250.,
            rx: 20.,
            rz: 10.,
            top: 900.,
        };
        assert!(cliff.top * v.level - cliff.z * v.down > v.half);
        // z=260 at top screen edge. y=(100+260*0.6)/0.8 and
        // s=(260+100*0.6)/0.8. The summit itself is off screen.
        assert!((v.extension(cliff, 0.) - 401.).abs() < 1e-3);
        assert_eq!(v.extension(Column { x: 410., ..cliff }, 0.), 0.);
        assert_eq!(
            v.extension(
                Column {
                    z: 900.,
                    top: 0.,
                    ..cliff
                },
                0.
            ),
            0.
        );
        let outside = v.extension(Column { x: 236., ..cliff }, 0.);
        assert!((outside - 200.5).abs() < 1e-3);
    }

    #[test]
    fn low_orbit_clears_the_near_bank_without_revealing_an_opposite_peak() {
        let v = Frustum {
            eye: [0., 949., 0.],
            axis: [0., 1.],
            level: 2. / 5_f32.sqrt(),
            down: 1. / 5_f32.sqrt(),
            width: 1402.,
            half: 788.5,
            local: 1.,
            distant: 0.,
        };
        let edge = Column::bounds([1340., 470.], [1400., 500.], 519., 0.);
        let peak = Column::bounds([-200., 3200.], [0., 3600.], 7200., 0.);
        let bank = v.extension(edge, 0.);
        assert!(bank > 240.);
        assert_eq!(v.extension(peak, bank), bank);
        assert!(v.extension(Column::envelope([edge, peak].into_iter()), 0.) >= bank);
        let strategic = Frustum { distant: 1., ..v };
        assert!(strategic.extension(peak, bank) > 4000.);
    }

    #[test]
    fn survey_frame_clears_the_downhill_edge_without_shifting_the_commander() {
        // Looking down a 510:1110 slope at the kilometre field, the
        // bottom of the view plane is only 201 dm above the origin.
        let down = 510_f32 / 510_f32.hypot(1110.);
        let level = (1. - down * down).sqrt();
        let bottom = 3762.918 - 7839.032 * 0.5 * level;
        assert!(bottom < 272.);
        assert_eq!(clearance_blend(down, 7839., 10000), 1.);
        assert_eq!(clearance_blend(down, 1417., 10000), 0.);
        assert_eq!(clearance_blend(0.16, 20000., 10000), 0.);
        assert_eq!(clearance_blend(0.53, 590., 10000), 1.);
        for i in 1..=200 {
            let span = i as f32 * 50.;
            let w = clearance_blend(down, span, 10000);
            let d = w - clearance_blend(down, span - 50., 10000);
            assert!((0.0..0.11).contains(&d));
        }
    }

    #[test]
    fn block_rejection_cannot_discard_a_projected_slope() {
        let v = Frustum {
            eye: [4100., 1300., 1853.],
            axis: [0.8, -0.6],
            level: 0.8,
            down: 0.6,
            width: 1880.,
            half: 1010.,
            local: 1.,
            distant: 1.,
        };
        let mut tiles = Vec::new();
        for j in -5..5 {
            for i in -5..5 {
                tiles.push(Column {
                    x: 4450. + 148. * i as f32,
                    z: 700. + 199. * j as f32,
                    rx: 80.,
                    rz: 115.,
                    top: 747. + 85. * j as f32 + 24. * i as f32,
                });
            }
        }
        let max = tiles.iter().map(|t| v.extension(*t, 0.)).fold(0., f32::max);
        assert!(max > 0.);
        assert!(v.extension(Column::envelope(tiles.into_iter()), 0.) >= max);
    }
}
